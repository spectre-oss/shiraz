// SPDX-License-Identifier: GPL-3.0-only
//! Generation leases (`flock` on `leases/<sha256(pkg)>.lock`), package identity,
//! process authentication, and `launch_apk` with `SHIRAZ_FAST_INSPECT=1` caching.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsStr;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_platform::PlatformError;
use shiraz_platform::lock::{AdvisoryLock, LockMode, atomic_write_private, ensure_private_dir};
use shiraz_platform::paths::xdg_cache_home;
use shiraz_types::is_valid_java_name;

use crate::error::{RegistryError, Result};
use crate::schema::{PackageRegistry, fetch_package_by_name, is_app_enabled};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageIdentity {
    pub package: String,
    pub uid: u32,
    pub sha256: String,
}

/// RAII shared generation lease pinning an enrolled package generation via `flock`.
#[derive(Debug)]
pub struct PackageLease {
    _lock: AdvisoryLock,
    identity: PackageIdentity,
}

impl PackageLease {
    pub fn identity(&self) -> &PackageIdentity {
        &self.identity
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct VerifiedApkCacheRecord {
    path: String,
    sha256: String,
    stamp: [i128; 5],
}

type StatStamp = [i128; 5];
type VerifiedApkCacheMap = HashMap<(String, String), StatStamp>;

static VERIFIED_APK_CACHE: OnceLock<Mutex<VerifiedApkCacheMap>> = OnceLock::new();

fn mem_cache() -> &'static Mutex<VerifiedApkCacheMap> {
    VERIFIED_APK_CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Clears the in-process `SHIRAZ_FAST_INSPECT=1` verified APK stat cache (useful in tests).
pub fn clear_verified_apk_cache() {
    if let Ok(mut guard) = mem_cache().lock() {
        guard.clear();
    }
}

fn verified_apk_cache_path_with_env(
    expected_sha256: &str,
    env: &BTreeMap<String, String>,
) -> Option<PathBuf> {
    let fast_on = env
        .get("SHIRAZ_FAST_INSPECT")
        .map(String::as_str)
        .map(|v| v == "1")
        .unwrap_or_else(|| {
            std::env::var_os("SHIRAZ_FAST_INSPECT").as_deref() == Some(OsStr::new("1"))
        });
    if !fast_on {
        return None;
    }
    let cache_root = xdg_cache_home(env)
        .or_else(|_| xdg_cache_home(&shiraz_platform::paths::current_env()))
        .ok()?;
    Some(
        cache_root
            .join("shiraz")
            .join("verified")
            .join(format!("{expected_sha256}.json")),
    )
}

#[cfg(unix)]
fn stat_stamp(meta: &std::fs::Metadata) -> [i128; 5] {
    use std::os::unix::fs::MetadataExt;
    [
        i128::from(meta.dev()),
        i128::from(meta.ino()),
        i128::from(meta.size()),
        i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec()),
        i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec()),
    ]
}

#[cfg(not(unix))]
fn stat_stamp(meta: &std::fs::Metadata) -> [i128; 5] {
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos() as i128);
    [0, 0, i128::from(meta.len()), mtime, mtime]
}

pub(crate) fn sha256_file_hex(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256Hasher::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format_lower_hex(&hasher.finalize()))
}

pub(crate) fn format_lower_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

impl PackageRegistry {
    /// Acquires a non-blocking shared or exclusive generation lock on `leases/<sha256(pkg)>.lock`.
    pub(crate) fn generation_lock(&self, package: &str, exclusive: bool) -> Result<AdvisoryLock> {
        if !is_valid_java_name(package) {
            return Err(RegistryError::Format("Invalid package identity".to_owned()));
        }
        ensure_private_dir(self.leases_dir()).map_err(|err| match err {
            PlatformError::InsecureDirectory(_) => {
                RegistryError::Format("Package leases require a private directory".to_owned())
            }
            other => RegistryError::Platform(other),
        })?;

        let mut hasher = Sha256Hasher::new();
        hasher.update(package.as_bytes());
        let digest = format_lower_hex(&hasher.finalize());
        let lock_path = self.leases_dir().join(format!("{digest}.lock"));
        let mode = if exclusive {
            LockMode::Exclusive
        } else {
            LockMode::Shared
        };
        AdvisoryLock::acquire(&lock_path, mode, false).map_err(|err| match err {
            PlatformError::LockBusy(_) => {
                RegistryError::LockBusy("Package generation is in use or being replaced".to_owned())
            }
            PlatformError::NotRegularFile(_) => {
                RegistryError::Format("Package lease must be a regular file".to_owned())
            }
            other => RegistryError::Platform(other),
        })
    }

    /// Pins a registered package generation via a shared non-blocking `flock` lease.
    pub fn lease(&self, package: &str, expected_sha256: &str) -> Result<PackageLease> {
        let lock = self.generation_lock(package, false)?;
        let identity = self.identity(package)?;
        if identity.sha256 != expected_sha256 {
            return Err(RegistryError::Format(
                "Lease APK does not match enrolled package".to_owned(),
            ));
        }
        Ok(PackageLease {
            _lock: lock,
            identity,
        })
    }

    /// Returns the enrolled `{package, uid, sha256}` identity for `package`.
    pub fn identity(&self, package: &str) -> Result<PackageIdentity> {
        self.with_tx(|tx| {
            let row = fetch_package_by_name(tx, package)?;
            let Some(row) = row else {
                return Err(RegistryError::Permission("Unknown package".to_owned()));
            };
            Ok(PackageIdentity {
                package: row.package,
                uid: row.uid as u32,
                sha256: row.sha256,
            })
        })
    }

    /// Validates a host-issued process identity without re-reading its APK.
    pub fn authenticate_process(&self, package: &str, uid: u32, sha256: &str) -> Result<()> {
        self.with_tx(|tx| {
            let row = fetch_package_by_name(tx, package)?;
            let Some(row) = row else {
                return Err(RegistryError::Permission(
                    "Process package generation changed".to_owned(),
                ));
            };
            if row.uid != i64::from(uid) || row.sha256 != sha256 {
                return Err(RegistryError::Permission(
                    "Process package generation changed".to_owned(),
                ));
            }
            if !is_app_enabled(&row.manifest)? {
                return Err(RegistryError::Permission(
                    "Process package disabled".to_owned(),
                ));
            }
            Ok(())
        })
    }

    /// Verifies the enrolled APK for `package` against `expected_sha256` and returns its canonical path.
    /// Honors `SHIRAZ_FAST_INSPECT=1` memory + `$XDG_CACHE_HOME/shiraz/verified/<sha256>.json` stat cache.
    pub fn launch_apk(&self, package: &str, expected_sha256: &str) -> Result<PathBuf> {
        let env = shiraz_platform::paths::current_env();
        self.launch_apk_with_env(package, expected_sha256, &env)
    }

    /// Like [`Self::launch_apk`], honoring `SHIRAZ_FAST_INSPECT=1` and `XDG_CACHE_HOME`/`HOME` from `env`.
    pub fn launch_apk_with_env(
        &self,
        package: &str,
        expected_sha256: &str,
        env: &BTreeMap<String, String>,
    ) -> Result<PathBuf> {
        let identity = self.identity(package)?;
        if identity.sha256 != expected_sha256 {
            return Err(RegistryError::Format(
                "Launch APK does not match enrolled package".to_owned(),
            ));
        }
        let path = self.objects_dir().join(format!("{expected_sha256}.apk"));
        let meta = std::fs::symlink_metadata(&path).map_err(|_| {
            RegistryError::Format("Registered APK missing or not a regular file".to_owned())
        })?;
        if meta.file_type().is_symlink() || !meta.file_type().is_file() {
            return Err(RegistryError::Format(
                "Registered APK missing or not a regular file".to_owned(),
            ));
        }
        let resolved = std::fs::canonicalize(&path)?;
        let resolved_str = resolved.to_string_lossy().into_owned();
        let stamp = stat_stamp(&meta);
        let cache_path = verified_apk_cache_path_with_env(expected_sha256, env);
        let mem_key = (resolved_str.clone(), expected_sha256.to_owned());

        if let Some(ref cp) = cache_path {
            if let Ok(guard) = mem_cache().lock()
                && guard.get(&mem_key) == Some(&stamp)
            {
                return Ok(resolved);
            }
            if let Ok(cmeta) = std::fs::symlink_metadata(cp)
                && !cmeta.file_type().is_symlink()
                && cmeta.file_type().is_file()
                && let Ok(raw) = std::fs::read_to_string(cp)
                && let Ok(cached) = serde_json::from_str::<VerifiedApkCacheRecord>(&raw)
                && cached.path == resolved_str
                && cached.sha256 == expected_sha256
                && cached.stamp == stamp
            {
                if let Ok(mut guard) = mem_cache().lock() {
                    guard.insert(mem_key, stamp);
                }
                return Ok(resolved);
            }
        }

        let actual = sha256_file_hex(&path)?;
        if actual != expected_sha256 {
            return Err(RegistryError::Format(
                "Registered APK content mismatch".to_owned(),
            ));
        }

        if let Some(ref cp) = cache_path {
            if let Ok(mut guard) = mem_cache().lock() {
                guard.insert(mem_key, stamp);
            }
            if let Some(parent) = cp.parent()
                && std::fs::create_dir_all(parent).is_ok()
                && let Ok(payload) = serde_json::to_vec(&VerifiedApkCacheRecord {
                    path: resolved_str,
                    sha256: expected_sha256.to_owned(),
                    stamp,
                })
            {
                let _ = atomic_write_private(cp, &payload);
            }
        }

        Ok(resolved)
    }
}
