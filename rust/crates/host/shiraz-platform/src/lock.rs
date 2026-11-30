// SPDX-License-Identifier: GPL-3.0-only
//! Advisory `flock` leases, private directory validation, and atomic file/symlink writes.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_types::PackageName;

use crate::error::{PlatformError, Result};
use crate::paths::resolve_non_strict;

static SYMLINK_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockMode {
    Shared,
    Exclusive,
}

/// RAII advisory `flock` guard holding an open `File` descriptor (`Drop` releases lock).
#[derive(Debug)]
pub struct AdvisoryLock {
    file: File,
    path: PathBuf,
}

impl AdvisoryLock {
    /// Opens/creates `path` (`O_NOFOLLOW | O_CLOEXEC`, mode `0o600` on Unix) and acquires `flock`.
    pub fn acquire(path: &Path, mode: LockMode, blocking: bool) -> Result<Self> {
        let file = open_lock_file(path)?;
        let meta = file
            .metadata()
            .map_err(|err| PlatformError::io(path, err))?;
        if !meta.file_type().is_file() {
            return Err(PlatformError::NotRegularFile(path.to_path_buf()));
        }
        flock_file(&file, path, mode, blocking)?;
        Ok(Self {
            file,
            path: path.to_path_buf(),
        })
    }

    /// Changes lock mode on an already-held lock (e.g., `Exclusive -> Shared` downgrade).
    pub fn relock(&self, mode: LockMode, blocking: bool) -> Result<()> {
        flock_file(&self.file, &self.path, mode, blocking)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(unix)]
fn open_lock_file(path: &Path) -> Result<File> {
    use rustix::fs::{Mode, OFlags, open};
    let flags = OFlags::CREATE | OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOFOLLOW;
    let mode = Mode::from_raw_mode(0o600);
    let owned_fd = open(path, flags, mode).map_err(|errno| {
        PlatformError::io(
            path,
            std::io::Error::from_raw_os_error(errno.raw_os_error()),
        )
    })?;
    Ok(File::from(owned_fd))
}

#[cfg(not(unix))]
fn open_lock_file(path: &Path) -> Result<File> {
    OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(path)
        .map_err(|err| PlatformError::io(path, err))
}

#[cfg(unix)]
fn flock_file(file: &File, path: &Path, mode: LockMode, blocking: bool) -> Result<()> {
    use rustix::fs::{FlockOperation, flock};
    let op = match (mode, blocking) {
        (LockMode::Shared, true) => FlockOperation::LockShared,
        (LockMode::Shared, false) => FlockOperation::NonBlockingLockShared,
        (LockMode::Exclusive, true) => FlockOperation::LockExclusive,
        (LockMode::Exclusive, false) => FlockOperation::NonBlockingLockExclusive,
    };
    flock(file, op).map_err(|errno| {
        if errno == rustix::io::Errno::WOULDBLOCK || errno == rustix::io::Errno::AGAIN {
            PlatformError::LockBusy(path.to_path_buf())
        } else {
            PlatformError::io(
                path,
                std::io::Error::from_raw_os_error(errno.raw_os_error()),
            )
        }
    })
}

#[cfg(not(unix))]
fn flock_file(_file: &File, _path: &Path, _mode: LockMode, _blocking: bool) -> Result<()> {
    Ok(())
}

/// Ensures `path` exists as a private `0o700` non-symlink directory (`package_registry.py:64-68`).
pub fn ensure_private_dir(path: &Path) -> Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(path)
        .map_err(|err| PlatformError::io(path, err))?;

    let meta = std::fs::symlink_metadata(path).map_err(|err| PlatformError::io(path, err))?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(PlatformError::InsecureDirectory(path.to_path_buf()));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (meta.mode() & 0o077) != 0 {
            return Err(PlatformError::InsecureDirectory(path.to_path_buf()));
        }
    }
    Ok(())
}

/// Acquires a non-blocking package generation lease (`leases/<sha256(package)>.lock`).
pub fn generation_lock(
    leases_dir: &Path,
    package: &PackageName,
    exclusive: bool,
) -> Result<AdvisoryLock> {
    ensure_private_dir(leases_dir)?;
    let mut hasher = Sha256Hasher::new();
    hasher.update(package.as_str().as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64 + 5);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex.push_str(".lock");
    let lock_path = leases_dir.join(hex);
    let mode = if exclusive {
        LockMode::Exclusive
    } else {
        LockMode::Shared
    };
    AdvisoryLock::acquire(&lock_path, mode, false)
}

/// Atomically writes `data` to `path` via temp file + `fsync` + `rename` (+ optional dir `fsync`).
pub fn atomic_write_file(path: &Path, data: &[u8], mode: u32, sync_parent: bool) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::Builder::new()
        .prefix(".")
        .suffix(".tmp")
        .tempfile_in(parent)
        .map_err(|err| PlatformError::io(path, err))?;

    tmp.write_all(data)
        .and_then(|()| tmp.flush())
        .and_then(|()| tmp.as_file().sync_all())
        .map_err(|err| PlatformError::io(path, err))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(mode);
        tmp.as_file()
            .set_permissions(perms)
            .map_err(|err| PlatformError::io(path, err))?;
    }
    #[cfg(not(unix))]
    let _ = mode;

    tmp.persist(path)
        .map_err(|err| PlatformError::io(path, err.error))?;

    if sync_parent && let Ok(dir_file) = OpenOptions::new().read(true).open(parent) {
        let _ = dir_file.sync_all();
    }
    Ok(())
}

/// Atomically writes `data` to `path` with private `0o600` permissions.
pub fn atomic_write_private(path: &Path, data: &[u8]) -> Result<()> {
    atomic_write_file(path, data, 0o600, false)
}

/// Atomically replaces `link_path` with a symlink pointing to `resolve_non_strict(target)`.
pub fn atomic_symlink(link_path: &Path, target: &Path) -> Result<()> {
    let resolved_target = resolve_non_strict(target)?;
    let parent = link_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let name = link_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("link");
    let pid = std::process::id();

    #[cfg(unix)]
    {
        for _ in 0..8 {
            let seq = SYMLINK_SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp = parent.join(format!(".{name}.tmp.{pid}.{seq}"));
            match std::os::unix::fs::symlink(&resolved_target, &tmp) {
                Ok(()) => {
                    if let Err(err) = std::fs::rename(&tmp, link_path) {
                        let _ = std::fs::remove_file(&tmp);
                        return Err(PlatformError::io(link_path, err));
                    }
                    return Ok(());
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(PlatformError::io(link_path, err)),
            }
        }
        Err(PlatformError::io(
            link_path,
            std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                "Failed to allocate temporary symlink path",
            ),
        ))
    }

    #[cfg(not(unix))]
    {
        let _ = (resolved_target, parent, name, pid);
        Err(PlatformError::io(
            link_path,
            std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "atomic_symlink is only supported on Unix",
            ),
        ))
    }
}
