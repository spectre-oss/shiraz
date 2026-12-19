// SPDX-License-Identifier: GPL-3.0-only
//! Bounded HTTPS downloader, atomic catalog sync, and SHA-256-verified APK fetcher.

#![forbid(unsafe_code)]

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_verify::format_lower_hex;

use crate::index_v1::{
    Catalog, build_catalog, is_lower_hex_sha256, is_valid_package_name, verify_index_jar,
};
use crate::{FDroidError, MAX_APK, MAX_INDEX_JAR, REPO, REPO_FINGERPRINT, Result, USER_AGENT};

const HTTP_TIMEOUT: Duration = Duration::from_secs(60);
const DOWNLOAD_CHUNK_BYTES: usize = 64 * 1024;
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Result metadata returned by [`fetch_apk`] after SHA-256 verification and atomic install.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FetchResult {
    #[serde(rename = "packageName")]
    pub package_name: String,
    pub path: String,
    pub sha256: String,
    pub size: u64,
    #[serde(rename = "versionName")]
    pub version_name: Option<Value>,
}

struct TempGuard {
    path: PathBuf,
    armed: bool,
}

impl TempGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn defuse(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn build_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .user_agent(USER_AGENT)
        .timeout(HTTP_TIMEOUT)
        .build()
}

fn create_temp_file(dir: &Path, prefix: &str) -> Result<(PathBuf, File)> {
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    for _ in 0..64 {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = dir.join(format!("{prefix}{pid}-{nanos}-{seq}"));
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        match opts.open(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(FDroidError::Io(err)),
        }
    }
    Err(FDroidError::Format(
        "Could not create unique temporary download file".to_owned(),
    ))
}

fn open_https_response(url: &str, limit: u64) -> Result<ureq::Response> {
    if !url.starts_with("https://") {
        return Err(FDroidError::Format(
            "F-Droid downloads must use HTTPS".to_owned(),
        ));
    }
    let response = build_agent()
        .get(url)
        .call()
        .map_err(|err| FDroidError::Format(format!("Cannot download {url}: {err}")))?;
    if !response.get_url().starts_with("https://") {
        return Err(FDroidError::Format(
            "F-Droid downloads must use HTTPS".to_owned(),
        ));
    }
    if let Some(declared_str) = response.header("Content-Length")
        && let Ok(declared) = declared_str.trim().parse::<u64>()
        && declared > limit
    {
        return Err(FDroidError::Format(format!("{url} exceeds {limit} bytes")));
    }
    Ok(response)
}

/// Bounded HTTPS download into memory.
pub fn download_bytes(url: &str, limit: u64) -> Result<Vec<u8>> {
    let response = open_https_response(url, limit)?;
    let mut data = Vec::new();
    response
        .into_reader()
        .take(limit.saturating_add(1))
        .read_to_end(&mut data)?;
    if data.len() as u64 > limit {
        return Err(FDroidError::Format(format!("{url} exceeds {limit} bytes")));
    }
    Ok(data)
}

/// Bounded HTTPS streaming download into a temporary file inside `dest_parent`.
///
/// Returns `(temp_path, sha256_hex, bytes_written)`. On any error the temporary file is removed.
pub fn download_to_temp(
    url: &str,
    limit: u64,
    dest_parent: &Path,
    expected_size: Option<u64>,
) -> Result<(PathBuf, String, u64)> {
    let response = open_https_response(url, limit)?;
    fs::create_dir_all(dest_parent)?;
    let (temp_path, mut out) = create_temp_file(dest_parent, ".download-")?;
    let mut guard = TempGuard::new(temp_path.clone());

    let mut reader = response.into_reader();
    let mut hasher = Sha256Hasher::new();
    let mut buf = vec![0u8; DOWNLOAD_CHUNK_BYTES];
    let mut total = 0u64;

    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total
            .checked_add(n as u64)
            .ok_or_else(|| FDroidError::Format(format!("{url} size overflow")))?;
        if total > limit || expected_size.is_some_and(|exp| total > exp) {
            return Err(FDroidError::Format(format!(
                "{url} is larger than the index states"
            )));
        }
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])?;
    }
    out.flush()?;
    drop(out);

    if let Some(exp) = expected_size
        && total != exp
    {
        return Err(FDroidError::Format(format!(
            "{url} size {total} does not match the index ({exp})"
        )));
    }

    let digest = format_lower_hex(&hasher.finalize());
    guard.defuse();
    Ok((temp_path, digest, total))
}

/// Verify the downloaded temp file digest against the signed index and atomically move it into place.
///
/// Removes `temp_path` on digest mismatch.
pub fn finalize_verified_apk(
    temp_path: &Path,
    destination: &Path,
    actual_sha256: &str,
    expected_sha256: &str,
    apk_name: &str,
) -> Result<()> {
    if actual_sha256 != expected_sha256 {
        let _ = fs::remove_file(temp_path);
        return Err(FDroidError::Format(format!(
            "{apk_name} SHA-256 {actual_sha256} does not match the signed index"
        )));
    }
    fs::rename(temp_path, destination)?;
    Ok(())
}

/// Download and verify `index-v1.jar`, atomically write `<cache>/catalog.json`, and return the catalog.
///
/// When `max_age_secs > 0` and `<cache>/catalog.json` is newer than `max_age_secs`, reuses it.
pub fn sync_repo(cache: &Path, max_age_secs: i64) -> Result<Catalog> {
    fs::create_dir_all(cache)?;
    let target = cache.join("catalog.json");
    if max_age_secs > 0
        && target.is_file()
        && let Ok(meta) = fs::metadata(&target)
        && let Ok(modified) = meta.modified()
        && let Ok(elapsed) = SystemTime::now().duration_since(modified)
        && elapsed < Duration::from_secs(max_age_secs as u64)
    {
        let raw = fs::read(&target)?;
        let catalog: Catalog = serde_json::from_slice(&raw)?;
        return Ok(catalog);
    }

    let jar = download_bytes(&format!("{REPO}/index-v1.jar"), MAX_INDEX_JAR)?;
    let index = verify_index_jar(&jar, REPO_FINGERPRINT)?;
    let catalog = build_catalog(&index, REPO)?;
    let encoded = serde_json::to_vec(&catalog)?;

    let (temp_path, mut out) = create_temp_file(cache, ".catalog-")?;
    let mut guard = TempGuard::new(temp_path.clone());
    out.write_all(&encoded)?;
    out.flush()?;
    drop(out);
    fs::rename(&temp_path, &target)?;
    guard.defuse();
    Ok(catalog)
}

/// Download the catalog's APK for `package_name` into `output`, verified by SHA-256 and size.
pub fn fetch_apk(cache: &Path, package_name: &str, output: &Path) -> Result<FetchResult> {
    if !is_valid_package_name(package_name) {
        return Err(FDroidError::Format("Invalid package name".to_owned()));
    }
    let catalog_file = cache.join("catalog.json");
    if !catalog_file.is_file() {
        return Err(FDroidError::Format(
            "No F-Droid catalog; run shiraz fdroid sync first".to_owned(),
        ));
    }
    let raw = fs::read(&catalog_file)?;
    let catalog: Catalog = serde_json::from_slice(&raw)?;
    let entry = catalog
        .apps
        .iter()
        .find(|a| a.package_name == package_name)
        .ok_or_else(|| {
            FDroidError::Format(format!("{package_name} is not in the F-Droid catalog"))
        })?;
    if !entry.compatible {
        let reason = entry
            .reason
            .as_deref()
            .unwrap_or("Incompatible with Shiraz");
        return Err(FDroidError::Format(format!(
            "{package_name} cannot run in Shiraz: {reason}"
        )));
    }
    let apk = entry
        .apk_name
        .as_deref()
        .filter(|s| {
            !s.is_empty()
                && !s.contains('/')
                && !s.contains('\\')
                && !s.starts_with('.')
                && s.ends_with(".apk")
        })
        .ok_or_else(|| FDroidError::Format("Catalog APK name is unsafe".to_owned()))?;
    let size = entry
        .size
        .filter(|&s| s > 0 && s <= MAX_APK)
        .ok_or_else(|| {
            FDroidError::Format("Catalog APK size is missing or too large".to_owned())
        })?;
    let expected_sha256 = entry
        .sha256
        .as_deref()
        .filter(|h| is_lower_hex_sha256(h))
        .ok_or_else(|| {
            FDroidError::Format("Catalog APK SHA-256 is missing or invalid".to_owned())
        })?;

    let destination = output.join(apk);
    let (temp_path, digest, _written) =
        download_to_temp(&format!("{REPO}/{apk}"), MAX_APK, output, Some(size))?;
    finalize_verified_apk(&temp_path, &destination, &digest, expected_sha256, apk)?;

    Ok(FetchResult {
        package_name: package_name.to_owned(),
        path: destination.to_string_lossy().into_owned(),
        sha256: digest,
        size,
        version_name: entry.version_name.clone(),
    })
}
