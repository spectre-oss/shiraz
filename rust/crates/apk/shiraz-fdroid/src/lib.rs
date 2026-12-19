// SPDX-License-Identifier: GPL-3.0-only
//! F-Droid repository client: signed `index-v1.jar`, catalog selection, and verified APK download.
//!
//! The repository index (`index-v1.jar`) is trusted only when its signing certificate matches the
//! pinned repository fingerprint, the detached PKCS#7 RSA PKCS#1 v1.5 signature over the `.SF`
//! file verifies, the `.SF` manifest digest matches `MANIFEST.MF`, and the manifest digest matches
//! `index-v1.json`. f-droid.org signs `index-v1.jar` with SHA-1; SHA-256 is preferred when offered.
//! APKs are trusted only when their SHA-256 equals the hash in the signed index.
//!
//! With `--no-default-features` (disabling the `http` feature), the verifier and catalog builder
//! remain pure-Rust and `wasm32-unknown-unknown` compatible.

#![forbid(unsafe_code)]

use thiserror::Error;

#[cfg(feature = "http")]
pub mod fetch;
pub mod index_v1;
pub mod pkcs7;

#[cfg(test)]
mod tests;

#[cfg(feature = "http")]
pub use fetch::{
    FetchResult, download_bytes, download_to_temp, fetch_apk, finalize_verified_apk, sync_repo,
};
pub use index_v1::{
    Catalog, CatalogApp, CatalogRelease, CatalogRepo, MAX_RELEASES, build_catalog, choose_package,
    https_url, is_lower_hex_sha256, is_valid_package_name, plain_text, releases, verify_apk_bytes,
    verify_index_jar, verify_index_jar_with_default_pin,
};
pub use pkcs7::verify_pkcs7;

/// Canonical f-droid.org repository URL.
pub const REPO: &str = "https://f-droid.org/repo";
/// SHA-256 of the f-droid.org repository signing certificate (DER).
pub const REPO_FINGERPRINT: &str =
    "43238d512c1e5eb2d6569f4a3afbf5523418b82e0a3ed1552770abb9a9c9ccab";
/// Name of the JSON index entry inside `index-v1.jar`.
pub const INDEX_NAME: &str = "index-v1.json";
/// Maximum allowed `index-v1.jar` size (64 MiB).
pub const MAX_INDEX_JAR: u64 = 64 * 1024 * 1024;
/// Maximum allowed uncompressed `index-v1.json` size (256 MiB).
pub const MAX_INDEX_JSON: u64 = 256 * 1024 * 1024;
/// Maximum allowed `MANIFEST.MF`, `.SF`, or `.RSA` size (64 KiB).
pub const MAX_SIGNATURE_FILE: u64 = 64 * 1024;
/// Maximum allowed downloaded APK size (512 MiB).
pub const MAX_APK: u64 = 512 * 1024 * 1024;
/// Shiraz's current Android API profile.
pub const API_LEVEL: i64 = 27;
/// Target host ABI for native compatibility selection.
pub const HOST_ABI: &str = "arm64-v8a";
/// HTTP User-Agent sent for F-Droid downloads.
pub const USER_AGENT: &str = "Shiraz-FDroid/1";

/// Errors returned by `shiraz-fdroid`.
#[derive(Debug, Error)]
pub enum FDroidError {
    #[error("{0}")]
    Format(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error(transparent)]
    Verify(#[from] shiraz_verify::VerifyError),

    #[error(transparent)]
    Types(#[from] shiraz_types::Error),
}

pub type Result<T> = std::result::Result<T, FDroidError>;
