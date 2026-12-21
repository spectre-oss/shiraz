// SPDX-License-Identifier: GPL-3.0-only
//! Package session `flock` admission (`.launch.lock`, `.session.lock`, `.running-generation`,
//! `.process-<sha256>.lock`) and `.package-install.json` timestamps (`runtime.py:775-873`).

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};
use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_platform::PlatformError;
use shiraz_platform::lock::{AdvisoryLock, LockMode, atomic_write_file};

use crate::error::{ArtError, Result};

const MAX_TIMESTAMP_BYTES: u64 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackageTimestamps {
    pub first_install_time: i64,
    pub last_update_time: i64,
}

/// RAII guard holding `.session.lock` and optional `.process-<sha256>.lock` across a process run.
#[derive(Debug)]
pub struct PackageSessionGuard {
    _session_lock: AdvisoryLock,
    _process_lock: Option<AdvisoryLock>,
    timestamps: PackageTimestamps,
}

impl PackageSessionGuard {
    pub fn timestamps(&self) -> PackageTimestamps {
        self.timestamps
    }
}

fn is_lower_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn format_lower_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[derive(Debug)]
struct ParsedTimestampRecord {
    sha256: String,
    first_install_time: i64,
    last_update_time: i64,
}

fn parse_existing_timestamps(path: &Path) -> Result<Option<ParsedTimestampRecord>> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(ArtError::Io(err)),
    };
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_TIMESTAMP_BYTES {
        return Err(ArtError::Format(
            "Invalid host package timestamp record".to_owned(),
        ));
    }
    let raw = std::fs::read_to_string(path)
        .map_err(|_| ArtError::Format("Invalid host package timestamp record".to_owned()))?;
    let val: Value = serde_json::from_str(&raw)
        .map_err(|_| ArtError::Format("Invalid host package timestamp record".to_owned()))?;
    let obj = val
        .as_object()
        .ok_or_else(|| ArtError::Format("Invalid host package timestamp record".to_owned()))?;

    let version_ok = obj
        .get("version")
        .and_then(Value::as_u64)
        .is_some_and(|v| v == 1);
    let sha256 = obj
        .get("sha256")
        .and_then(Value::as_str)
        .filter(|s| is_lower_sha256(s))
        .ok_or_else(|| ArtError::Format("Invalid host package timestamp record".to_owned()))?;
    let first = obj
        .get("firstInstallTime")
        .and_then(Value::as_i64)
        .ok_or_else(|| ArtError::Format("Invalid host package timestamp record".to_owned()))?;
    let last = obj
        .get("lastUpdateTime")
        .and_then(Value::as_i64)
        .ok_or_else(|| ArtError::Format("Invalid host package timestamp record".to_owned()))?;

    if !version_ok || first <= 0 || first > last || last == i64::MAX {
        return Err(ArtError::Format(
            "Invalid host package timestamp record".to_owned(),
        ));
    }
    Ok(Some(ParsedTimestampRecord {
        sha256: sha256.to_owned(),
        first_install_time: first,
        last_update_time: last,
    }))
}

/// Reads or atomically updates `<data>/.package-install.json` while holding the session lock.
pub fn package_timestamps(data: &Path, digest: &str) -> Result<PackageTimestamps> {
    if !is_lower_sha256(digest) {
        return Err(ArtError::Format("Invalid package fingerprint".to_owned()));
    }
    let path = data.join(".package-install.json");
    let existing = parse_existing_timestamps(&path)?;

    if let Some(ref rec) = existing
        && rec.sha256 == digest
    {
        return Ok(PackageTimestamps {
            first_install_time: rec.first_install_time,
            last_update_time: rec.last_update_time,
        });
    }

    let epoch_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(1i64, |d| {
            i64::try_from(d.as_millis()).unwrap_or(i64::MAX - 1)
        });
    let now = epoch_ms.max(1);
    let (first, last) = match existing {
        Some(ref rec) => (
            rec.first_install_time,
            now.max(rec.last_update_time.saturating_add(1)),
        ),
        None => (now, now),
    };
    if last == i64::MAX {
        return Err(ArtError::Format("Package timestamp range".to_owned()));
    }

    // Sorted keys matching Python `json.dump(record, stream, sort_keys=True)`:
    // firstInstallTime, lastUpdateTime, sha256, version
    let mut map = Map::new();
    map.insert("firstInstallTime".to_owned(), Value::from(first));
    map.insert("lastUpdateTime".to_owned(), Value::from(last));
    map.insert("sha256".to_owned(), Value::String(digest.to_owned()));
    map.insert("version".to_owned(), Value::from(1));
    let encoded = serde_json::to_vec(&Value::Object(map))?;

    atomic_write_file(&path, &encoded, 0o600, false)?;
    Ok(PackageTimestamps {
        first_install_time: first,
        last_update_time: last,
    })
}

/// Acquires generation and optional per-process locks matching `runtime.py:package_session`.
pub fn package_session(
    data: &Path,
    digest: &str,
    process: Option<&str>,
) -> Result<PackageSessionGuard> {
    if !is_lower_sha256(digest) {
        return Err(ArtError::Format("Invalid package fingerprint".to_owned()));
    }
    if !cfg!(unix) {
        return Err(ArtError::Format(
            "Host session file locking requires POSIX fcntl support".to_owned(),
        ));
    }

    // Serialize admission/generation updates only; drop `_guard` once admitted.
    let _guard = AdvisoryLock::acquire(&data.join(".launch.lock"), LockMode::Exclusive, true)?;
    let session_lock_path = data.join(".session.lock");
    let (session_lock, exclusive) =
        match AdvisoryLock::acquire(&session_lock_path, LockMode::Exclusive, false) {
            Ok(lock) => (lock, true),
            Err(PlatformError::LockBusy(_)) => {
                if process.is_none() {
                    return Err(ArtError::Format(
                        "This application package already has a running host session".to_owned(),
                    ));
                }
                let shared = AdvisoryLock::acquire(&session_lock_path, LockMode::Shared, false)
                    .map_err(|err| match err {
                        PlatformError::LockBusy(_) => ArtError::Format(
                            "This application package has an exclusive host session".to_owned(),
                        ),
                        other => ArtError::Platform(other),
                    })?;
                (shared, false)
            }
            Err(other) => return Err(ArtError::Platform(other)),
        };

    let process_lock = if let Some(proc_name) = process {
        let generation = data.join(".running-generation");
        if exclusive {
            atomic_write_file(&generation, digest.as_bytes(), 0o600, false)?;
            session_lock.relock(LockMode::Shared, true)?;
        } else {
            let valid_gen = std::fs::symlink_metadata(&generation)
                .ok()
                .filter(|m| !m.file_type().is_symlink() && m.is_file() && m.len() == 64)
                .and_then(|_| std::fs::read_to_string(&generation).ok())
                .is_some_and(|txt| txt == digest);
            if !valid_gen {
                return Err(ArtError::Format(
                    "Another APK generation is still running".to_owned(),
                ));
            }
        }
        let mut hasher = Sha256Hasher::new();
        hasher.update(proc_name.as_bytes());
        let proc_key = format_lower_hex(&hasher.finalize());
        let proc_lock_path = data.join(format!(".process-{proc_key}.lock"));
        let lock =
            AdvisoryLock::acquire(&proc_lock_path, LockMode::Exclusive, false).map_err(|err| {
                match err {
                    PlatformError::LockBusy(_) => ArtError::Format(
                        "This application process already has a running host session".to_owned(),
                    ),
                    other => ArtError::Platform(other),
                }
            })?;
        Some(lock)
    } else {
        None
    };

    let timestamps = package_timestamps(data, digest)?;
    drop(_guard);

    Ok(PackageSessionGuard {
        _session_lock: session_lock,
        _process_lock: process_lock,
        timestamps,
    })
}
