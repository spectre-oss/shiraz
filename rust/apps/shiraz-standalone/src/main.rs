// SPDX-License-Identifier: GPL-3.0-only
//! Static Linux entry point for the self-extracting Shiraz release.
//! The appended runtime is created by scripts/build_standalone_cli.py.

#![forbid(unsafe_code)]

use std::env;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode};

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};

const MAGIC: &[u8; 16] = b"SHIRAZ-LINUX-01!";
const FOOTER: u64 = 8 + 32 + MAGIC.len() as u64;
const MAX_ARCHIVE: u64 = 1024 * 1024 * 1024;
const MAX_UNPACKED: u64 = 2 * MAX_ARCHIVE;
const MAX_ENTRIES: usize = 16384;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

struct Bundle {
    file: File,
    offset: u64,
    length: u64,
    digest: [u8; 32],
}

impl Bundle {
    fn open(mut file: File) -> io::Result<Self> {
        let end = file.seek(SeekFrom::End(-(FOOTER as i64)))?;
        let mut length = [0; 8];
        let mut digest = [0; 32];
        let mut magic = [0; MAGIC.len()];
        file.read_exact(&mut length)?;
        file.read_exact(&mut digest)?;
        file.read_exact(&mut magic)?;
        let length = u64::from_le_bytes(length);
        if &magic != MAGIC || length == 0 || length > MAX_ARCHIVE || length >= end {
            return Err(invalid("missing or damaged embedded runtime"));
        }
        Ok(Self {
            file,
            offset: end - length,
            length,
            digest,
        })
    }

    fn install(mut self, parent: &Path) -> io::Result<PathBuf> {
        let key = self
            .digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let root = parent.join(&key);
        if ready(&root, &key) {
            return Ok(root);
        }
        // Serialize cold starts. Never expose a half-written runtime to a second CLI.
        let lock = File::open(parent)?;
        lock.lock()?;
        if ready(&root, &key) {
            return Ok(root);
        }
        self.file.seek(SeekFrom::Start(self.offset))?;
        let mut hash = Sha256::new();
        io::copy(&mut self.file.by_ref().take(self.length), &mut hash)?;
        if hash.finalize()[..] != self.digest {
            return Err(invalid("embedded runtime checksum mismatch"));
        }
        self.file.seek(SeekFrom::Start(self.offset))?;
        let stage = tempfile::Builder::new()
            .prefix(".install-")
            .tempdir_in(parent)?;
        let compressed = self.file.take(self.length);
        unpack(GzDecoder::new(compressed), stage.path(), &key)?;
        if !ready(stage.path(), &key) {
            return Err(invalid("incomplete embedded runtime"));
        }
        if root.try_exists()? {
            // The cache holds only generated runtime files. User data lives under
            // XDG_DATA_HOME. Keep the old tree intact until the replacement is ready.
            let old = tempfile::Builder::new()
                .prefix(".stale-")
                .tempdir_in(parent)?;
            let previous = old.path().join("runtime");
            fs::rename(&root, &previous)?;
            if let Err(err) = fs::rename(stage.path(), &root) {
                fs::rename(previous, &root)?;
                return Err(err);
            }
        } else {
            fs::rename(stage.path(), &root)?;
        }
        Ok(root)
    }
}

fn checked_name(path: &Path) -> io::Result<&str> {
    let name = path
        .to_str()
        .ok_or_else(|| invalid("invalid runtime filename"))?;
    if name.is_empty()
        || name.len() > 1024
        || name.contains(['\n', '\r', '\0'])
        || !path.components().all(|c| matches!(c, Component::Normal(_)))
        || !matches!(
            name.split('/').next(),
            Some("VERSION" | "bin" | "build" | "context" | "config" | ".local")
        )
    {
        return Err(invalid("invalid runtime path"));
    }
    Ok(name)
}

// Only regular files and hard links to earlier files in this new, private tree.
// Never restore archive ownership, links to external paths, or special modes.
fn unpack(reader: impl Read, root: &Path, key: &str) -> io::Result<()> {
    let mut archive = tar::Archive::new(reader);
    let mut remaining = MAX_UNPACKED;
    let mut manifest = format!("{key}\n");
    for (index, item) in archive.entries()?.enumerate() {
        let mut entry = item?;
        if index >= MAX_ENTRIES || entry.size() > remaining {
            return Err(invalid("embedded runtime exceeds size limits"));
        }
        remaining -= entry.size();
        let path = entry.path()?.into_owned();
        let name = checked_name(&path)?;
        let target = root.join(name);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let kind = entry.header().entry_type();
        let size = if kind.is_file() {
            let mode = if entry.header().mode()? & 0o111 != 0 {
                0o700
            } else {
                0o600
            };
            let mut out = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(&target)?;
            let written = io::copy(&mut entry, &mut out)?;
            if written != entry.size() {
                return Err(invalid("truncated runtime file"));
            }
            written
        } else if kind.is_hard_link() && entry.size() == 0 {
            let link = entry
                .link_name()?
                .ok_or_else(|| invalid("missing link target"))?;
            let src = root.join(checked_name(&link)?);
            let meta = fs::symlink_metadata(&src)?;
            if !meta.is_file() {
                return Err(invalid("invalid runtime link"));
            }
            fs::hard_link(src, target)?;
            meta.len()
        } else {
            return Err(invalid("unsupported embedded runtime entry"));
        };
        // Keep the warm path independent of the number of licenses and voice files.
        if name.starts_with("bin/")
            || name.starts_with("build/")
            || name.starts_with("context/")
            || name.starts_with(".local/lib/")
            || name.starts_with(".local/share/shiraz/fonts/")
            || name.ends_with("/phondata")
            || name == "VERSION"
        {
            manifest.push_str(&format!("{size} {name}\n"));
        }
    }
    fs::write(root.join(".complete"), manifest)
}

fn ready(root: &Path, key: &str) -> bool {
    if !fs::symlink_metadata(root).is_ok_and(|m| m.is_dir())
        || !root.join("bin/shiraz-cli").is_file()
    {
        return false;
    }
    let Ok(manifest) = fs::read_to_string(root.join(".complete")) else {
        return false;
    };
    let mut lines = manifest.lines();
    lines.next() == Some(key)
        && lines.all(|line| {
            let Some((size, name)) = line.split_once(' ') else {
                return false;
            };
            checked_name(Path::new(name)).is_ok()
                && fs::symlink_metadata(root.join(name))
                    .is_ok_and(|m| m.is_file() && size.parse() == Ok(m.len()))
        })
}

fn xdg(key: &str, fallback: &str) -> io::Result<PathBuf> {
    if let Some(base) = env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        return Ok(base);
    }
    env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|home| home.join(fallback))
        .ok_or_else(|| invalid(&format!("set HOME or {key} to an absolute directory")))
}

fn private_dir(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != fs::metadata("/proc/self")?.uid()
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!(
                "expected a private, user-owned directory at {}",
                path.display()
            ),
        ));
    }
    Ok(())
}

fn launch() -> io::Result<()> {
    let bundle = Bundle::open(File::open("/proc/self/exe")?)?;
    let cache = xdg("XDG_CACHE_HOME", ".cache")?.join("shiraz/standalone");
    private_dir(&cache)?;
    let root = bundle.install(&cache.canonicalize()?)?;
    let data = env::var_os("SHIRAZ_DATA_ROOT")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or(xdg("XDG_DATA_HOME", ".local/share")?.join("shiraz"));
    let mut argv = env::args_os();
    let arg0 = argv.next();
    let tool = match arg0
        .as_ref()
        .and_then(|a| Path::new(a).file_name())
        .and_then(|a| a.to_str())
    {
        Some("shiraz-sandbox-exec") => "shiraz-sandbox-exec",
        Some("shiraz-daemon") => "shiraz-daemon",
        _ => "shiraz-cli",
    };
    let mut cmd = Command::new(root.join("bin").join(tool));
    if let Some(arg0) = arg0 {
        cmd.arg0(arg0);
    }
    cmd.args(argv)
        .env("SHIRAZ_HOME", &root)
        .env("SHIRAZ_STANDALONE_EXE", env::current_exe()?)
        .env("SHIRAZ_DATA_ROOT", data)
        .env(
            "SHIRAZ_RUNTIME_LOADER",
            root.join(if cfg!(target_arch = "aarch64") {
                ".local/lib/ld-linux-aarch64.so.1"
            } else {
                ".local/lib/ld-linux-x86-64.so.2"
            }),
        )
        .env("SHIRAZ_LOCAL_LIB_DIR", root.join(".local/lib"))
        .env("SHIRAZ_PREPEND_LIBRARY_PATH", root.join(".local/lib"))
        .env(
            "SHIRAZ_JAVA_TRUST_STORE",
            root.join(".local/share/shiraz/cacerts.jks"),
        )
        .env("SHIRAZ_EGL_LIBRARY", root.join(".local/lib/libEGL.so.1"))
        .env(
            "FONTCONFIG_FILE",
            root.join(".local/share/shiraz/fonts.conf"),
        );
    // The Linux standalone includes ART's compiler, like the AppImage.
    // Keep an explicit interpreter override for diagnostics.
    if env::var_os("SHIRAZ_ART_MODE").is_none() {
        cmd.env("SHIRAZ_ART_MODE", "jit");
    }
    for (key, path) in [
        ("XKB_CONFIG_ROOT", ".local/share/X11/xkb"),
        ("ALSA_CONFIG_DIR", ".local/share/alsa"),
        ("ALSA_CONFIG_PATH", ".local/share/alsa/alsa.conf"),
        ("ALSA_PLUGIN_DIR", ".local/lib/alsa-lib"),
        ("PIPEWIRE_CONFIG_DIR", ".local/share/pipewire"),
        ("PIPEWIRE_MODULE_DIR", ".local/lib/pipewire-0.3"),
        ("SPA_PLUGIN_DIR", ".local/lib/spa-0.2"),
    ] {
        if env::var_os(key).is_none() && root.join(path).exists() {
            cmd.env(key, root.join(path));
        }
    }
    if env::var_os("SHIRAZ_FORCE_SOFTWARE_GL").as_deref() == Some("1".as_ref())
        || !Path::new("/usr/share/glvnd/egl_vendor.d").is_dir()
    {
        cmd.env(
            "__EGL_VENDOR_LIBRARY_FILENAMES",
            root.join(".local/share/glvnd/egl_vendor.d/50_mesa.json"),
        )
        .env("LIBGL_DRIVERS_PATH", root.join(".local/lib"))
        .env("LIBGL_ALWAYS_SOFTWARE", "1");
    }
    Err(cmd.exec())
}

fn main() -> ExitCode {
    if let Err(err) = launch() {
        eprintln!("shiraz: cannot start standalone runtime: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests;
