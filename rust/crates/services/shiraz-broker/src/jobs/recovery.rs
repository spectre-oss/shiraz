// SPDX-License-Identifier: GPL-3.0-only
//! Private inherited `flock` locks (`job-lifetimes/<token>.lock`), crash recovery,
//! and incremental `LockCollector` (`job_lifetime.py`, `job_recovery.py`).

use std::fs::{self, ReadDir};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use rusqlite::OptionalExtension;
use rustix::fs::{
    AtFlags, FileType, FlockOperation, Mode, OFlags, flock, fstat, open, openat, statat, unlinkat,
};
use rustix::process::getuid;
use shiraz_registry::PackageRegistry;

use crate::error::{BrokerError, Result, errno_to_io};
use crate::ipc::dup_cloexec;
use crate::jobs::store::{GLOBAL_LIMIT, JobClaim, JobStore, validate_token};

/// Inherited exclusive `flock` guard. Dropping closes the FD WITHOUT `LOCK_UN`
/// so spawned descendants retain the lock until every process exits (`job_lifetime.py`).
#[derive(Debug)]
pub struct JobLifetime {
    fd: Option<OwnedFd>,
}

impl JobLifetime {
    pub fn as_fd(&self) -> Result<std::os::fd::BorrowedFd<'_>> {
        self.fd
            .as_ref()
            .map(AsFd::as_fd)
            .ok_or_else(|| BrokerError::InvalidArgument("Job lifetime lock is closed".to_owned()))
    }

    pub fn dup_fd(&self) -> Result<OwnedFd> {
        dup_cloexec(self.as_fd()?)
    }

    pub fn close(&mut self) {
        // Never LOCK_UN: closing only this holder leaves descendants holding the lock.
        let _ = self.fd.take();
    }
}

fn ensure_lifetime_dir(root: &Path) -> Result<PathBuf> {
    let dir = root.join("job-lifetimes");
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&dir)?;
    let meta = fs::symlink_metadata(&dir)?;
    if !meta.file_type().is_dir() || (meta.mode() & 0o077) != 0 || meta.uid() != getuid().as_raw() {
        return Err(BrokerError::Permission(
            "Unsafe job lifetime directory".to_owned(),
        ));
    }
    Ok(dir)
}

fn open_lifetime_dir_fd(root: &Path) -> Result<OwnedFd> {
    let dir = ensure_lifetime_dir(root)?;
    let dir_fd = open(
        &dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(errno_to_io)?;
    let stat = fstat(&dir_fd).map_err(errno_to_io)?;
    if (stat.st_mode & 0o077) != 0 || stat.st_uid != getuid().as_raw() {
        return Err(BrokerError::Permission(
            "Unsafe opened job lifetime directory".to_owned(),
        ));
    }
    Ok(dir_fd)
}

fn open_lifetime(root: &Path, token: &str, create: bool) -> Result<Option<JobLifetime>> {
    validate_token(token)?;
    let dir_fd = open_lifetime_dir_fd(root)?;
    let mut flags = OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    if create {
        flags |= OFlags::CREATE | OFlags::EXCL;
    }
    let name = format!("{token}.lock");
    let fd = match openat(&dir_fd, &name, flags, Mode::from_raw_mode(0o600)) {
        Ok(fd) => fd,
        Err(errno) => return Err(BrokerError::Io(errno_to_io(errno))),
    };
    drop(dir_fd);

    let stat = fstat(&fd).map_err(errno_to_io)?;
    if stat.st_nlink == 0 {
        return Err(BrokerError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "Job lifetime lock was retired concurrently",
        )));
    }
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
        || (stat.st_mode & 0o077) != 0
        || stat.st_uid != getuid().as_raw()
        || stat.st_nlink != 1
    {
        return Err(BrokerError::Permission(
            "Unsafe job lifetime lock".to_owned(),
        ));
    }

    match flock(&fd, FlockOperation::NonBlockingLockExclusive) {
        Ok(()) => Ok(Some(JobLifetime { fd: Some(fd) })),
        Err(errno)
            if errno == rustix::io::Errno::WOULDBLOCK || errno == rustix::io::Errno::AGAIN =>
        {
            Ok(None)
        }
        Err(errno) => Err(BrokerError::Io(errno_to_io(errno))),
    }
}

pub fn create_lifetime(root: &Path, token: &str) -> Result<JobLifetime> {
    open_lifetime(root, token, true)?
        .ok_or_else(|| BrokerError::Runtime("Newly created job lifetime lock was busy".to_owned()))
}

pub fn probe_lifetime(root: &Path, token: &str) -> Result<Option<JobLifetime>> {
    open_lifetime(root, token, false)
}

pub fn unlink_owned_lifetime(root: &Path, token: &str, lifetime: &JobLifetime) -> Result<()> {
    validate_token(token)?;
    let dir_fd = open_lifetime_dir_fd(root)?;
    let name = format!("{token}.lock");
    let current = statat(&dir_fd, &name, AtFlags::SYMLINK_NOFOLLOW).map_err(errno_to_io)?;
    let held = fstat(lifetime.as_fd()?).map_err(errno_to_io)?;
    if (current.st_dev, current.st_ino) != (held.st_dev, held.st_ino)
        || FileType::from_raw_mode(current.st_mode) != FileType::RegularFile
    {
        return Err(BrokerError::Runtime(
            "Job lifetime path changed during retirement".to_owned(),
        ));
    }
    unlinkat(&dir_fd, &name, AtFlags::empty()).map_err(errno_to_io)?;
    Ok(())
}

#[derive(Debug, Clone)]
pub struct RecoveryCandidate {
    pub owner_uid: i64,
    pub job_id: i32,
    pub token: String,
}

/// Registers `(token, st_dev, st_ino)` in `job_recovery` (`job_recovery.py:9-21`).
pub fn register_recovery(
    registry: &PackageRegistry,
    claim: &JobClaim,
    lifetime: &JobLifetime,
) -> Result<()> {
    let stat = fstat(lifetime.as_fd()?).map_err(errno_to_io)?;
    let dev = i64::try_from(stat.st_dev)
        .map_err(|_| BrokerError::Runtime("Device ID overflow".to_owned()))?;
    let ino = i64::try_from(stat.st_ino)
        .map_err(|_| BrokerError::Runtime("Inode overflow".to_owned()))?;

    registry
        .with_immediate_tx(|tx| {
            let owned: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM persisted_job_claims WHERE owner_uid=? AND job_id=? AND token=?",
                    rusqlite::params![claim.owner_uid, i64::from(claim.id), &claim.token],
                    |r| r.get(0),
                )
                .optional()?;
            if owned.is_none() {
                return Err(shiraz_registry::RegistryError::Format(
                    "Job claim disappeared before lifetime registration".to_owned(),
                ));
            }
            tx.execute(
                "INSERT INTO job_recovery VALUES(?,?,?)",
                rusqlite::params![&claim.token, dev, ino],
            )?;
            Ok(())
        })
        .map_err(BrokerError::from)
}

pub fn recovery_candidates(registry: &PackageRegistry) -> Result<Vec<RecoveryCandidate>> {
    registry
        .with_tx(|tx| {
            let mut stmt = tx.prepare(
                "SELECT c.owner_uid, c.job_id, c.token FROM persisted_job_claims c
                 JOIN job_recovery r ON r.token=c.token ORDER BY c.token LIMIT ?",
            )?;
            let mut rows = stmt.query([GLOBAL_LIMIT])?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                let job_id_i64: i64 = row.get(1)?;
                let job_id = i32::try_from(job_id_i64).map_err(|_| {
                    shiraz_registry::RegistryError::InvalidArgument("Invalid job_id".to_owned())
                })?;
                out.push(RecoveryCandidate {
                    owner_uid: row.get(0)?,
                    job_id,
                    token: row.get(2)?,
                });
            }
            Ok(out)
        })
        .map_err(BrokerError::from)
}

pub fn recover_claim(
    registry: &PackageRegistry,
    uid: i64,
    job_id: i32,
    token: &str,
) -> Result<bool> {
    validate_token(token)?;
    let registered: Option<(i64, i64)> = registry
        .with_tx(|tx| {
            tx.query_row(
                "SELECT r.device, r.inode FROM job_recovery r
                 JOIN persisted_job_claims c ON c.token=r.token
                 WHERE c.owner_uid=? AND c.job_id=? AND c.token=?",
                rusqlite::params![uid, i64::from(job_id), token],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(shiraz_registry::RegistryError::from)
        })
        .map_err(BrokerError::from)?;

    let Some((reg_dev, reg_ino)) = registered else {
        return Ok(false);
    };
    let Some(mut lifetime) = probe_lifetime(registry.root(), token)? else {
        return Ok(false);
    };

    let stat = fstat(lifetime.as_fd()?).map_err(errno_to_io)?;
    if stat.st_dev as i64 != reg_dev || stat.st_ino as i64 != reg_ino {
        lifetime.close();
        return Err(BrokerError::Runtime(
            "Job lifetime identity changed".to_owned(),
        ));
    }
    let res = JobStore::new(registry).complete_claim(uid, job_id, token, true);
    lifetime.close();
    res
}

pub fn retire_lock(registry: &PackageRegistry, token: &str) -> Result<bool> {
    let mut lifetime = match probe_lifetime(registry.root(), token) {
        Ok(Some(lt)) => lt,
        Ok(None) => return Ok(false),
        Err(BrokerError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };

    let should_unlink = registry
        .with_immediate_tx(|tx| {
            let in_claims: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM persisted_job_claims WHERE token=?",
                    [token],
                    |r| r.get(0),
                )
                .optional()?;
            if in_claims.is_some() {
                return Ok(false);
            }
            let in_recovery: Option<i64> = tx
                .query_row("SELECT 1 FROM job_recovery WHERE token=?", [token], |r| {
                    r.get(0)
                })
                .optional()?;
            if in_recovery.is_some() {
                return Ok(false);
            }
            Ok(true)
        })
        .map_err(BrokerError::from)?;

    if !should_unlink {
        lifetime.close();
        return Ok(false);
    }

    let res = match unlink_owned_lifetime(registry.root(), token, &lifetime) {
        Ok(()) => Ok(true),
        Err(BrokerError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    };
    lifetime.close();
    res
}

/// Incremental directory scan; at most 64 entries inspected per host tick (`job_recovery.py:79-108`).
pub struct LockCollector {
    registry: PackageRegistry,
    entries: Option<ReadDir>,
}

impl LockCollector {
    pub fn new(registry: PackageRegistry) -> Self {
        Self {
            registry,
            entries: None,
        }
    }

    pub fn tick(&mut self) -> Result<()> {
        if self.entries.is_none() {
            let dir = ensure_lifetime_dir(self.registry.root())?;
            self.entries = Some(fs::read_dir(dir)?);
        }
        for _ in 0..64 {
            let Some(ref mut iter) = self.entries else {
                return Ok(());
            };
            match iter.next() {
                None => {
                    self.close();
                    return Ok(());
                }
                Some(Err(_)) => continue,
                Some(Ok(entry)) => {
                    let name_os = entry.file_name();
                    let Some(name) = name_os.to_str() else {
                        continue;
                    };
                    if name.len() != 37 || !name.ends_with(".lock") {
                        continue;
                    }
                    let token = &name[..32];
                    if validate_token(token).is_err() {
                        continue;
                    }
                    let _ = retire_lock(&self.registry, token);
                }
            }
        }
        Ok(())
    }

    pub fn close(&mut self) {
        self.entries = None;
    }
}
