// SPDX-License-Identifier: GPL-3.0-only
//! Unified packager for AppImage (`SHIRAZ01`), Flatpak, macOS `.app`, Windows portable/MSIX, and `.deb`.
//!
//! All core archive builders and manifest generators are pure Rust and `wasm32`-safe when built
//! with `--no-default-features` (which disables optional `shiraz-platform` / `shiraz-desktop`
//! host dependencies).

#![forbid(unsafe_code)]

pub mod appimage;
pub mod deb;
pub mod flatpak;
pub mod macos_bundle;
pub mod windows_msix;

use sha2::{Digest, Sha256};

/// Reserved Android NDK / host SONAMEs that must never be bundled from an untrusted APK.
pub const RESERVED_NATIVE_LIBS: &[&str] = &[
    "libc.so",
    "libdl.so",
    "libm.so",
    "liblog.so",
    "libandroid.so",
    "libjnigraphics.so",
    "libEGL.so",
    "libGLESv2.so",
    "libGLESv3.so",
    "libstdc++.so",
];

/// Errors returned by `shiraz-pkg` archive builders, codecs, and manifest generators.
#[derive(Debug, thiserror::Error)]
pub enum PkgError {
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("invalid SHIRAZ01 footer: {0}")]
    InvalidFooter(String),
    #[error("checksum mismatch for {field}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        field: &'static str,
        expected: String,
        actual: String,
    },
    #[error("size limit exceeded: {0}")]
    SizeLimit(String),
    #[error("unsupported architecture: {0}")]
    UnsupportedArchitecture(String),
    #[error("invalid archive: {0}")]
    InvalidArchive(String),
    #[error("unsafe archive path: {0}")]
    UnsafePath(String),
    #[error(transparent)]
    Apk(#[from] shiraz_apk::ApkError),
    #[error(transparent)]
    Ostree(#[from] shiraz_ostree::OstreeError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Zip(#[from] zip::result::ZipError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, PkgError>;

/// Compute the SHA-256 digest of `bytes`.
pub fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Encode `bytes` as lowercase hexadecimal.
pub fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

/// Compute the lowercase hexadecimal SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex_lower(&sha256_bytes(bytes))
}

/// Constant-time comparison for 32-byte SHA-256 digests.
pub(crate) fn constant_time_eq_32(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Escape backslashes and newlines for Java-style `.properties` files.
pub fn property_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

/// Escape XML special characters for plist and manifest generation.
pub fn xml_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// True when `name` matches `^lib[A-Za-z0-9_+.-]+\.so$` and is not a reserved NDK/host library.
pub fn is_valid_native_so_name(name: &str) -> bool {
    if !name.starts_with("lib") || !name.ends_with(".so") || name.len() <= 6 {
        return false;
    }
    if RESERVED_NATIVE_LIBS.contains(&name) {
        return false;
    }
    name[3..name.len() - 3]
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'.' | b'-'))
}

/// True when `data` begins with a valid 64-bit little-endian ELF shared-object header for `machine`.
pub fn is_valid_elf_so(data: &[u8], expected_machine: u16) -> bool {
    if data.len() < 20 || &data[..6] != b"\x7fELF\x02\x01" {
        return false;
    }
    let e_type = u16::from_le_bytes([data[16], data[17]]);
    let e_machine = u16::from_le_bytes([data[18], data[19]]);
    e_type == 3 && e_machine == expected_machine
}

/// Validate a simple `X.Y.Z` semantic version string.
pub fn is_valid_semver(version: &str) -> bool {
    let mut parts = version.split('.');
    let (Some(a), Some(b), Some(c), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    !a.is_empty()
        && !b.is_empty()
        && !c.is_empty()
        && a.bytes().all(|x| x.is_ascii_digit())
        && b.bytes().all(|x| x.is_ascii_digit())
        && c.bytes().all(|x| x.is_ascii_digit())
}

/// Normalize a relative archive path, rejecting absolute paths and `..` traversal components.
pub(crate) fn clean_relative_path(raw: &str) -> Result<String> {
    let normalized = raw.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(PkgError::UnsafePath(raw.to_owned()));
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in normalized.split('/') {
        match seg {
            "" | "." => continue,
            ".." => return Err(PkgError::UnsafePath(raw.to_owned())),
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        return Err(PkgError::UnsafePath(raw.to_owned()));
    }
    Ok(parts.join("/"))
}

/// Convert a package name to a human-friendly display title.
pub fn default_app_title(package: &str) -> String {
    if package.starts_with("net.osmand") {
        return "OsmAnd".to_owned();
    }
    let tail = package.rsplit('.').next().unwrap_or(package);
    let mut words = Vec::new();
    for word in tail.split('_').filter(|w| !w.is_empty()) {
        let mut chars = word.chars();
        if let Some(first) = chars.next() {
            let mut title_word = String::with_capacity(word.len());
            title_word.extend(first.to_uppercase());
            title_word.push_str(chars.as_str());
            words.push(title_word);
        }
    }
    if words.is_empty() {
        package.to_owned()
    } else {
        words.join(" ")
    }
}
