// SPDX-License-Identifier: GPL-3.0-only
//! Canonical GVariant, OSTree static-delta, and SHIRAZFP Flatpak builder (`wasm32`-safe).
//!
//! Rust port of `scripts/ostree_bundle.py`, producing byte-identical GLib GVariant
//! encodings, OSTree commit/dirtree/dirmeta objects, static-delta superblocks with
//! `inline-parts`, and `SHIRAZFP` browser Flatpak base archives.

#![forbid(unsafe_code)]

pub mod flatpak_header;
pub mod gvariant;
pub mod static_delta;

use sha2::{Digest, Sha256};

/// Magic uint32 placed in the leading `"flatpak"` dict entry of a `.flatpak` bundle.
pub const FLATPAK_MAGIC_U32: u32 = 0xE589_0001;
/// Default Freedesktop Platform runtime branch used in generated metadata.
pub const DEFAULT_RUNTIME_BRANCH: &str = "24.08";
/// Default Flathub `.flatpakrepo` URL embedded in bundle superblocks.
pub const DEFAULT_RUNTIME_REPO: &str = "https://flathub.org/repo/flathub.flatpakrepo";
/// Magic header bytes for `SHIRAZFP` prebuilt browser Flatpak base archives.
pub const FLATPAK_BASE_MAGIC: &[u8; 8] = b"SHIRAZFP";
/// Format version for `SHIRAZFP` archives.
pub const FLATPAK_BASE_VERSION: u32 = 1;
/// Reverse-DNS prefix for generated Flatpak application IDs.
pub const APP_ID_PREFIX: &str = "io.github.spectre_oss.shiraz";

/// OSTree regular file / symlink object type tag.
pub const OSTREE_OBJECT_FILE: u8 = 1;
/// OSTree directory tree object type tag.
pub const OSTREE_OBJECT_DIR_TREE: u8 = 2;
/// OSTree directory metadata object type tag.
pub const OSTREE_OBJECT_DIR_META: u8 = 3;
/// OSTree commit object type tag.
pub const OSTREE_OBJECT_COMMIT: u8 = 4;

/// OSTree static-delta opcode `open-splice-and-close` (`'S'`).
pub const OSTREE_OP_OPEN_SPLICE_AND_CLOSE: u8 = b'S';
/// OSTree static-delta part metadata format version.
pub const OSTREE_DELTAPART_VERSION: u32 = 0;

/// Errors returned by `shiraz-ostree` encoders, decoders, and bundle builders.
#[derive(Debug, thiserror::Error)]
pub enum OstreeError {
    #[error("integer overflow: {0}")]
    Overflow(&'static str),
    #[error("invalid digest length: expected {expected}, got {actual}")]
    InvalidDigestLength { expected: usize, actual: usize },
    #[error("invalid hex string: {0}")]
    InvalidHex(String),
    #[error("invalid base64 string: {0}")]
    InvalidBase64(String),
    #[error("invalid SHIRAZFP magic header")]
    InvalidMagic,
    #[error("unsupported SHIRAZFP version: {0}")]
    UnsupportedVersion(u32),
    #[error("truncated input: {0}")]
    Truncated(&'static str),
    #[error("invalid {field}: {detail}")]
    InvalidLength { field: &'static str, detail: String },
    #[error("checksum mismatch for {field}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        field: &'static str,
        expected: String,
        actual: String,
    },
    #[error("invalid UTF-8: {0}")]
    InvalidUtf8(#[from] std::string::FromUtf8Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("compression error: {0}")]
    Compression(String),
    #[error("unsupported file type in Flatpak tree: {0}")]
    UnsupportedFileType(String),
    #[error("missing required file: {0}")]
    MissingFile(String),
    #[error("I/O error: {0}")]
    Io(String),
}

pub type Result<T> = std::result::Result<T, OstreeError>;

/// Compute the SHA-256 digest of `data`.
pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(data);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Lowercase hexadecimal encoding of `bytes`.
pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0F) as usize] as char);
    }
    out
}

/// Decode a hexadecimal string into raw bytes.
pub fn hex_decode(input: &str) -> Result<Vec<u8>> {
    if !input.len().is_multiple_of(2) {
        return Err(OstreeError::InvalidHex(format!(
            "odd length {}",
            input.len()
        )));
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0;
    while i < bytes.len() {
        let hi = hex_nibble(bytes[i])?;
        let lo = hex_nibble(bytes[i + 1])?;
        out.push((hi << 4) | lo);
        i += 2;
    }
    Ok(out)
}

/// Decode a 64-character hexadecimal string into a 32-byte digest.
pub fn hex_decode_32(input: &str) -> Result<[u8; 32]> {
    let raw = hex_decode(input)?;
    if raw.len() != 32 {
        return Err(OstreeError::InvalidDigestLength {
            expected: 32,
            actual: raw.len(),
        });
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(&raw);
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(OstreeError::InvalidHex(format!(
            "invalid hex byte 0x{b:02x}"
        ))),
    }
}

/// Standard Base64 encoding with `'='` padding.
pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | (input[i + 2] as u32);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        out.push(TABLE[(n & 0x3F) as usize] as char);
        i += 3;
    }
    let rem = input.len() - i;
    if rem == 1 {
        let n = (input[i] as u32) << 16;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push('=');
        out.push('=');
    } else if rem == 2 {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        out.push('=');
    }
    out
}

/// Standard Base64 decoding (requires padded length multiple of 4).
pub fn base64_decode(input: &str) -> Result<Vec<u8>> {
    let bytes = input.as_bytes();
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if !bytes.len().is_multiple_of(4) {
        return Err(OstreeError::InvalidBase64(format!(
            "length {} is not a multiple of 4",
            bytes.len()
        )));
    }
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);
    let mut i = 0;
    while i < bytes.len() {
        let chunk = &bytes[i..i + 4];
        let is_last = i + 4 == bytes.len();
        let a = b64_val(chunk[0])?;
        let b = b64_val(chunk[1])?;
        if chunk[2] == b'=' {
            if !is_last || chunk[3] != b'=' {
                return Err(OstreeError::InvalidBase64("invalid padding".to_string()));
            }
            let n = ((a as u32) << 18) | ((b as u32) << 12);
            out.push(((n >> 16) & 0xFF) as u8);
        } else if chunk[3] == b'=' {
            if !is_last {
                return Err(OstreeError::InvalidBase64("invalid padding".to_string()));
            }
            let c = b64_val(chunk[2])?;
            let n = ((a as u32) << 18) | ((b as u32) << 12) | ((c as u32) << 6);
            out.push(((n >> 16) & 0xFF) as u8);
            out.push(((n >> 8) & 0xFF) as u8);
        } else {
            let c = b64_val(chunk[2])?;
            let d = b64_val(chunk[3])?;
            let n = ((a as u32) << 18) | ((b as u32) << 12) | ((c as u32) << 6) | (d as u32);
            out.push(((n >> 16) & 0xFF) as u8);
            out.push(((n >> 8) & 0xFF) as u8);
            out.push((n & 0xFF) as u8);
        }
        i += 4;
    }
    Ok(out)
}

fn b64_val(b: u8) -> Result<u8> {
    match b {
        b'A'..=b'Z' => Ok(b - b'A'),
        b'a'..=b'z' => Ok(b - b'a' + 26),
        b'0'..=b'9' => Ok(b - b'0' + 52),
        b'+' => Ok(62),
        b'/' => Ok(63),
        _ => Err(OstreeError::InvalidBase64(format!(
            "invalid base64 byte 0x{b:02x}"
        ))),
    }
}

/// OSTree modified base64 of a 32-byte SHA-256 digest (43 chars, `'='` stripped, `'/'` -> `'_'`).
pub fn modified_base64(digest: &[u8; 32]) -> String {
    base64_encode(digest)
        .trim_end_matches('=')
        .replace('/', "_")
}

/// Alias matching Python's `ostree_checksum_b64`.
pub fn ostree_checksum_b64(digest: &[u8; 32]) -> String {
    modified_base64(digest)
}

/// Static-delta inline part dictionary key: `deltas/<2-char>/<41-char>/<part_index>`.
pub fn ostree_delta_part_key(to_digest: &[u8; 32], part_index: usize) -> String {
    let b64 = ostree_checksum_b64(to_digest);
    format!("deltas/{}/{}/{part_index}", &b64[..2], &b64[2..])
}

/// Derive a valid Flatpak reverse-DNS App ID from an Android package name.
pub fn flatpak_app_id(package: &str) -> String {
    let mut cleaned = String::with_capacity(package.len());
    let mut in_bad_run = false;
    for ch in package.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            if in_bad_run && !cleaned.is_empty() {
                cleaned.push('_');
            }
            cleaned.push(ch);
            in_bad_run = false;
        } else {
            in_bad_run = true;
        }
    }
    let trimmed = cleaned.trim_matches('_');
    let mut body = if trimmed.is_empty() {
        "app".to_string()
    } else {
        trimmed.to_string()
    };
    if body.as_bytes()[0].is_ascii_digit() {
        body.insert(0, 'p');
    }
    let candidate = format!("{APP_ID_PREFIX}.{body}");
    if candidate.len() > 255 {
        let digest_hex = hex_encode(&sha256_bytes(package.as_bytes()));
        let digest = &digest_hex[..12];
        let max_body = 255 - APP_ID_PREFIX.len() - 1 - 1 - digest.len();
        format!("{APP_ID_PREFIX}.{}_{digest}", &body[..max_body])
    } else {
        candidate
    }
}

/// Return the canonical Flatpak `/metadata` INI text.
pub fn flatpak_metadata_ini(
    app_id: &str,
    architecture: &str,
    runtime_branch: &str,
    allow_network: bool,
) -> String {
    let shared = if allow_network {
        "ipc;network;"
    } else {
        "ipc;"
    };
    format!(
        "[Application]\n\
         name={app_id}\n\
         runtime=org.freedesktop.Platform/{architecture}/{runtime_branch}\n\
         command=shiraz-flatpak-run\n\
         \n\
         [Context]\n\
         shared={shared}\n\
         sockets=wayland;fallback-x11;pulseaudio;\n\
         devices=dri;\n\
         filesystems=xdg-run/pipewire-0:ro;\n\
         \n\
         [Session Bus Policy]\n\
         org.freedesktop.Notifications=talk\n\
         org.freedesktop.portal.Desktop=talk\n"
    )
}

/// Escape special characters for Freedesktop `.desktop` entry values.
pub fn desktop_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out
}

/// Return the canonical Flatpak `.desktop` entry text.
pub fn flatpak_desktop_entry(app_id: &str, title: &str) -> String {
    let escaped_title = desktop_escape(title);
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.5\n\
         Name={escaped_title} (Shiraz)\n\
         Exec=shiraz-flatpak-run\n\
         Icon={app_id}\n\
         Categories=Utility;\n\
         Terminal=false\n\
         X-Purism-FormFactor=Workstation;Mobile;\n"
    )
}

/// Escape XML special characters for AppStream metainfo generation.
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

/// Return the canonical Flatpak AppStream `.metainfo.xml` document.
pub fn flatpak_metainfo_xml(app_id: &str, title: &str, package: &str, version: &str) -> String {
    let safe_id = xml_escape(app_id);
    let safe_title = xml_escape(title);
    let safe_pkg = xml_escape(package);
    let safe_ver = xml_escape(version);
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <component type=\"desktop-application\">\n\
         \x20 <id>{safe_id}</id>\n\
         \x20 <metadata_license>CC0-1.0</metadata_license>\n\
         \x20 <project_license>GPL-3.0-only</project_license>\n\
         \x20 <name>{safe_title} (Shiraz)</name>\n\
         \x20 <summary>Android app ({safe_pkg}) packaged with Shiraz</summary>\n\
         \x20 <launchable type=\"desktop-id\">{safe_id}.desktop</launchable>\n\
         \x20 <releases>\n\
         \x20   <release version=\"{safe_ver}\" />\n\
         \x20 </releases>\n\
         </component>\n"
    )
}
