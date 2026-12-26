// SPDX-License-Identifier: GPL-3.0-only
//! `SHIRAZ01` footer inspection, SHA-256 verification, and atomic overlay extraction.
//!
//! Footer wire format (48 bytes at EOF, shared by the Rust and browser builders):
//! - `[0..32]`: SHA-256 digest of the raw gzip-compressed tar payload bytes
//! - `[32..40]`: little-endian `u64` payload byte length (`1..=1 GiB`)
//! - `[40..48]`: ASCII magic `SHIRAZ01`

use std::collections::BTreeSet;
use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use flate2::read::GzDecoder;
use serde::Serialize;
use sha2::{Digest, Sha256};
use shiraz_platform::lock::ensure_private_dir;
use tar::{Archive, EntryType};

pub const FOOTER_LEN: usize = 48;
pub const FOOTER_MAGIC: &[u8; 8] = b"SHIRAZ01";
pub const MAX_PAYLOAD_SIZE: u64 = 1 << 30;
pub const MAX_ENTRY_SIZE: u64 = 512 << 20;
const MAX_EXTRACTED_BYTES: u64 = 1 << 30;
const MAX_NATIVE_COUNT: usize = 64;

const REQUIRED_ENTRIES: [&str; 3] = [
    "usr/share/shiraz/original.apk",
    "usr/share/shiraz/launch.properties",
    "usr/share/shiraz/application.properties",
];

pub type Result<T> = std::result::Result<T, OverlayError>;

#[derive(Debug)]
pub enum OverlayError {
    InvalidFooter(String),
    ChecksumMismatch { expected: String, actual: String },
    InvalidArchive(String),
    PathRejected(String),
    MissingEntry(String),
    SizeLimit(String),
    Io(std::io::Error),
}

impl fmt::Display for OverlayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFooter(msg) => write!(f, "invalid SHIRAZ01 footer: {msg}"),
            Self::ChecksumMismatch { expected, actual } => {
                write!(
                    f,
                    "SHIRAZ01 payload SHA-256 mismatch (expected {expected}, got {actual})"
                )
            }
            Self::InvalidArchive(msg) => write!(f, "invalid SHIRAZ01 overlay archive: {msg}"),
            Self::PathRejected(msg) => write!(f, "rejected SHIRAZ01 overlay path: {msg}"),
            Self::MissingEntry(msg) => write!(f, "missing required SHIRAZ01 overlay file: {msg}"),
            Self::SizeLimit(msg) => write!(f, "SHIRAZ01 size limit exceeded: {msg}"),
            Self::Io(err) => write!(f, "SHIRAZ01 I/O error: {err}"),
        }
    }
}

impl std::error::Error for OverlayError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for OverlayError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

/// Parsed metadata from a 48-byte `SHIRAZ01` footer appended to an AppImage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ShirazFooter {
    pub sha256: String,
    #[serde(skip_serializing)]
    pub sha256_bytes: [u8; 32],
    pub payload_size: u64,
    pub payload_offset: u64,
    pub file_size: u64,
}

fn hex_lower(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn constant_time_eq(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Parses a 48-byte trailer buffer relative to `file_size`.
///
/// Returns `Ok(None)` when the `SHIRAZ01` magic is absent, and `Err` when the
/// magic is present but the recorded payload size is invalid or truncated.
pub fn parse_footer_bytes(
    footer: &[u8; FOOTER_LEN],
    file_size: u64,
) -> Result<Option<ShirazFooter>> {
    if &footer[40..48] != FOOTER_MAGIC {
        return Ok(None);
    }
    let footer_len = FOOTER_LEN as u64;
    if file_size < footer_len {
        return Err(OverlayError::InvalidFooter(
            "file smaller than 48-byte footer".to_owned(),
        ));
    }
    let mut size_bytes = [0u8; 8];
    size_bytes.copy_from_slice(&footer[32..40]);
    let payload_size = u64::from_le_bytes(size_bytes);
    let max_in_file = file_size - footer_len;
    if payload_size == 0 || payload_size > MAX_PAYLOAD_SIZE || payload_size > max_in_file {
        return Err(OverlayError::InvalidFooter(format!(
            "invalid payload size {payload_size} for file of {file_size} bytes"
        )));
    }
    let mut sha256_bytes = [0u8; 32];
    sha256_bytes.copy_from_slice(&footer[0..32]);
    let payload_offset = max_in_file - payload_size;
    Ok(Some(ShirazFooter {
        sha256: hex_lower(&sha256_bytes),
        sha256_bytes,
        payload_size,
        payload_offset,
        file_size,
    }))
}

/// Encodes a 48-byte `SHIRAZ01` footer for `payload`.
#[cfg(test)]
pub fn encode_footer(payload: &[u8]) -> Result<[u8; FOOTER_LEN]> {
    let payload_len = u64::try_from(payload.len())
        .map_err(|_| OverlayError::SizeLimit("payload length overflow".to_owned()))?;
    if payload_len == 0 || payload_len > MAX_PAYLOAD_SIZE {
        return Err(OverlayError::SizeLimit(format!(
            "payload size {payload_len} outside 1..={MAX_PAYLOAD_SIZE}"
        )));
    }
    let digest = Sha256::digest(payload);
    let mut footer = [0u8; FOOTER_LEN];
    footer[0..32].copy_from_slice(&digest);
    footer[32..40].copy_from_slice(&payload_len.to_le_bytes());
    footer[40..48].copy_from_slice(FOOTER_MAGIC);
    Ok(footer)
}

/// Inspects `path` for an appended 48-byte `SHIRAZ01` footer without reading the payload.
///
/// Returns `Ok(None)` if the file is shorter than 48 bytes or lacks the `SHIRAZ01` magic.
pub fn inspect_footer(path: &Path) -> Result<Option<ShirazFooter>> {
    let mut file = File::open(path)?;
    let file_size = file.metadata()?.len();
    if file_size < FOOTER_LEN as u64 {
        return Ok(None);
    }
    file.seek(SeekFrom::End(-(FOOTER_LEN as i64)))?;
    let mut footer = [0u8; FOOTER_LEN];
    file.read_exact(&mut footer)?;
    parse_footer_bytes(&footer, file_size)
}

/// Reads and SHA-256-verifies the `SHIRAZ01` overlay payload attached to `path`.
pub fn read_verified_payload(path: &Path) -> Result<Option<(ShirazFooter, Vec<u8>)>> {
    let Some(footer) = inspect_footer(path)? else {
        return Ok(None);
    };
    let len = usize::try_from(footer.payload_size)
        .map_err(|_| OverlayError::SizeLimit("payload exceeds addressable memory".to_owned()))?;
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(footer.payload_offset))?;
    let mut payload = vec![0u8; len];
    file.read_exact(&mut payload)?;

    let computed = Sha256::digest(&payload);
    let mut actual_bytes = [0u8; 32];
    actual_bytes.copy_from_slice(&computed);
    if !constant_time_eq(&actual_bytes, &footer.sha256_bytes) {
        return Err(OverlayError::ChecksumMismatch {
            expected: footer.sha256,
            actual: hex_lower(&actual_bytes),
        });
    }
    Ok(Some((footer, payload)))
}

/// Normalizes a tar entry path and rejects absolute paths, backslashes, NUL bytes,
/// empty paths, or `..` traversal components.
pub fn sanitize_overlay_path(raw: &str) -> Result<String> {
    if raw.is_empty() || raw.contains('\0') || raw.contains('\\') || raw.starts_with('/') {
        return Err(OverlayError::PathRejected(raw.to_owned()));
    }
    let mut parts = Vec::new();
    for comp in Path::new(raw).components() {
        match comp {
            Component::CurDir => {}
            Component::Normal(seg) => {
                let s = seg
                    .to_str()
                    .ok_or_else(|| OverlayError::PathRejected(raw.to_owned()))?;
                if s.is_empty() || s == "." || s == ".." {
                    return Err(OverlayError::PathRejected(raw.to_owned()));
                }
                parts.push(s);
            }
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(OverlayError::PathRejected(raw.to_owned()));
            }
        }
    }
    if parts.is_empty() {
        return Err(OverlayError::PathRejected(raw.to_owned()));
    }
    Ok(parts.join("/"))
}

/// Accept the application data produced by both builders. No runtime, launcher
/// or framework file can be replaced by an application payload.
pub fn is_permitted_overlay_path(clean_path: &str) -> bool {
    if matches!(
        clean_path,
        "usr/share/shiraz/original.apk"
            | "usr/share/shiraz/launch.properties"
            | "usr/share/shiraz/application.properties"
            | "usr/share/shiraz/bundle.json"
            | "usr/share/shiraz/files.sha256.json"
            | "shiraz.desktop"
            | ".DirIcon"
    ) {
        return true;
    }
    if let Some(rest) = clean_path
        .strip_prefix("usr/android-lib/")
        .or_else(|| clean_path.strip_prefix("usr/android-lib-arm64/"))
    {
        return !rest.is_empty()
            && !rest.contains('/')
            && !rest.contains('\\')
            && rest.ends_with(".so");
    }
    false
}

fn ensure_no_symlink_parents(root: &Path, rel: &str) -> Result<()> {
    let mut cur = root.to_path_buf();
    let parts: Vec<&str> = rel.split('/').collect();
    if parts.len() <= 1 {
        return Ok(());
    }
    for segment in &parts[..parts.len() - 1] {
        cur.push(segment);
        match std::fs::symlink_metadata(&cur) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(OverlayError::PathRejected(format!(
                        "parent component is not a real directory: {}",
                        cur.display()
                    )));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let mut builder = std::fs::DirBuilder::new();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    builder.mode(0o700);
                }
                builder.create(&cur)?;
            }
            Err(err) => return Err(OverlayError::Io(err)),
        }
    }
    Ok(())
}

fn open_exclusive_private_file(path: &Path) -> Result<File> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    Ok(opts.open(path)?)
}

fn validate_symlink_target_within_root(root: &Path, name: &str, target: &str) -> Result<()> {
    if name != ".DirIcon" || target != "shiraz-icon.svg" {
        return Err(OverlayError::PathRejected(format!(
            "disallowed overlay symlink {name:?} -> {target:?}"
        )));
    }
    let target_path = Path::new(target);
    if target_path.is_absolute()
        || target.contains('\0')
        || target.contains('\\')
        || target_path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(OverlayError::PathRejected(format!(
            "symlink escapes overlay cache: {target:?}"
        )));
    }
    let joined = root.join(target_path);
    if !joined.starts_with(root) {
        return Err(OverlayError::PathRejected(format!(
            "symlink resolves outside overlay root: {target:?}"
        )));
    }
    Ok(())
}

/// Extracts a verified gzip-compressed tar overlay payload into `dest`.
///
/// Enforces allowlisted paths, rejects path traversal, duplicate entries,
/// escaping/unexpected symlinks, non-regular entries, and files larger than 512 MiB.
pub fn extract_overlay_into(payload: &[u8], dest: &Path) -> Result<Vec<String>> {
    ensure_private_dir(dest)
        .map_err(|err| OverlayError::InvalidArchive(format!("private dir failed: {err}")))?;
    let canonical_root = std::fs::canonicalize(dest)?;

    let decoder = GzDecoder::new(payload);
    let mut archive = Archive::new(decoder);
    let entries = archive
        .entries()
        .map_err(|err| OverlayError::InvalidArchive(err.to_string()))?;

    let mut seen = BTreeSet::new();
    let mut extracted = Vec::new();
    let mut remaining = MAX_EXTRACTED_BYTES;
    let mut libraries = 0;

    for entry_res in entries {
        let entry = entry_res.map_err(|err| OverlayError::InvalidArchive(err.to_string()))?;
        let raw_path = entry
            .path()
            .map_err(|err| OverlayError::InvalidArchive(err.to_string()))?
            .to_str()
            .ok_or_else(|| OverlayError::PathRejected("non-UTF-8 archive path".to_owned()))?
            .to_owned();
        let name = sanitize_overlay_path(&raw_path)?;
        if !is_permitted_overlay_path(&name) {
            return Err(OverlayError::PathRejected(name));
        }
        if !seen.insert(name.clone()) {
            return Err(OverlayError::PathRejected(format!(
                "duplicate entry: {name}"
            )));
        }

        ensure_no_symlink_parents(&canonical_root, &name)?;
        let dst = canonical_root.join(&name);
        if !dst.starts_with(&canonical_root) {
            return Err(OverlayError::PathRejected(name));
        }
        if std::fs::symlink_metadata(&dst).is_ok() {
            return Err(OverlayError::PathRejected(format!(
                "destination already exists: {name}"
            )));
        }

        let entry_type = entry.header().entry_type();
        match entry_type {
            EntryType::Regular | EntryType::GNUSparse => {
                if entry_type == EntryType::GNUSparse {
                    return Err(OverlayError::InvalidArchive(
                        "sparse tar entries are not supported".to_owned(),
                    ));
                }
                let declared_size = entry
                    .header()
                    .size()
                    .map_err(|err| OverlayError::InvalidArchive(err.to_string()))?;
                let limit = match name.as_str() {
                    "usr/share/shiraz/original.apk" => MAX_ENTRY_SIZE,
                    "usr/share/shiraz/application.properties" => 4 << 20,
                    "usr/share/shiraz/launch.properties" => 16_384,
                    "usr/share/shiraz/bundle.json" | "usr/share/shiraz/files.sha256.json" => {
                        1 << 20
                    }
                    "shiraz.desktop" => 65_536,
                    ".DirIcon" => return Err(OverlayError::PathRejected(name)),
                    _ => {
                        libraries += 1;
                        if libraries > MAX_NATIVE_COUNT {
                            return Err(OverlayError::SizeLimit(
                                "too many native libraries".to_owned(),
                            ));
                        }
                        256 << 20
                    }
                };
                if declared_size > limit || declared_size > remaining {
                    return Err(OverlayError::SizeLimit(format!(
                        "{name} is {declared_size} bytes (max {})",
                        limit.min(remaining)
                    )));
                }
                remaining -= declared_size;
                let mut out = open_exclusive_private_file(&dst)?;
                let mut limited = entry.take(declared_size + 1);
                let written = std::io::copy(&mut limited, &mut out)?;
                if written != declared_size {
                    let _ = std::fs::remove_file(&dst);
                    return Err(OverlayError::SizeLimit(format!(
                        "{name} length changed during extraction"
                    )));
                }
                out.flush()?;
                out.sync_all()?;
                extracted.push(name);
            }
            EntryType::Symlink => {
                let link_target = entry
                    .link_name()
                    .map_err(|err| OverlayError::InvalidArchive(err.to_string()))?
                    .ok_or_else(|| OverlayError::PathRejected("missing symlink target".to_owned()))?
                    .to_str()
                    .ok_or_else(|| {
                        OverlayError::PathRejected("non-UTF-8 symlink target".to_owned())
                    })?
                    .to_owned();
                validate_symlink_target_within_root(&canonical_root, &name, &link_target)?;
                #[cfg(unix)]
                std::os::unix::fs::symlink(&link_target, &dst)?;
                #[cfg(not(unix))]
                return Err(OverlayError::InvalidArchive(
                    "overlay symlinks are unsupported on this platform".to_owned(),
                ));
                extracted.push(name);
            }
            _ => {
                return Err(OverlayError::PathRejected(format!(
                    "unsupported tar entry type {entry_type:?} for {name}"
                )));
            }
        }
    }

    for required in REQUIRED_ENTRIES {
        if !seen.contains(required) {
            return Err(OverlayError::MissingEntry(required.to_owned()));
        }
    }

    Ok(extracted)
}

fn dir_has_required_entries(dir: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(dir) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return false;
    }
    REQUIRED_ENTRIES.iter().all(|rel| {
        ensure_no_symlink_parents(dir, rel).is_ok()
            && dir.join(rel).symlink_metadata().is_ok_and(|m| m.is_file())
    })
}

/// Materialize the APK only for an explicit desktop installation. An installed
/// AppDir has to remain usable after the AppImage is unmounted or evicted.
pub fn install_payload(payload: &Path, stage: &Path) -> Result<()> {
    for subdir in [
        "",
        "usr/share/shiraz",
        "usr/android-lib",
        "usr/android-lib-arm64",
    ] {
        let parent = payload.join(subdir);
        if !parent.exists() {
            continue;
        }
        if !subdir.is_empty() {
            ensure_no_symlink_parents(payload, &format!("{subdir}/item"))?;
        }
        for item in std::fs::read_dir(&parent)? {
            let item = item?;
            let name = Path::new(subdir).join(item.file_name());
            let relative = name.to_str().ok_or_else(|| {
                OverlayError::PathRejected("non-UTF-8 application filename".to_owned())
            })?;
            // The base already supplies its own .DirIcon symlink.
            if relative == ".DirIcon" || relative == "usr" {
                continue;
            }
            if !is_permitted_overlay_path(relative) || !item.file_type()?.is_file() {
                return Err(OverlayError::PathRejected(relative.to_owned()));
            }
            ensure_no_symlink_parents(stage, relative)?;
            let dest = stage.join(&name);
            if dest.symlink_metadata().is_ok() {
                if relative != "shiraz.desktop" || !dest.symlink_metadata()?.is_file() {
                    return Err(OverlayError::PathRejected(relative.to_owned()));
                }
                std::fs::remove_file(&dest)?;
            }
            let mut out = open_exclusive_private_file(&dest)?;
            std::io::copy(&mut File::open(item.path())?, &mut out)?;
        }
    }
    Ok(())
}

/// Atomically extracts `payload` into a private `0o700` directory under `cache_parent`,
/// keyed by the verified SHA-256 digest (`overlay-<sha256>`).
pub fn extract_overlay_atomic(
    payload: &[u8],
    cache_parent: &Path,
    sha256_hex: &str,
) -> Result<PathBuf> {
    if !is_valid_sha256_hex(sha256_hex) {
        return Err(OverlayError::InvalidFooter(
            "expected 64-character lowercase hex SHA-256 digest".to_owned(),
        ));
    }
    ensure_private_dir(cache_parent)
        .map_err(|err| OverlayError::InvalidArchive(format!("cache dir failed: {err}")))?;

    let target = cache_parent.join(format!("overlay-{sha256_hex}"));
    if let Ok(meta) = std::fs::symlink_metadata(&target) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return Err(OverlayError::PathRejected(format!(
                "cached overlay path is not a regular directory: {}",
                target.display()
            )));
        }
        if dir_has_required_entries(&target) {
            return Ok(target);
        }
        return Err(OverlayError::InvalidArchive(format!(
            "existing overlay cache directory is incomplete: {}",
            target.display()
        )));
    }

    let stage = tempfile::Builder::new()
        .prefix(".overlay-stage-")
        .tempdir_in(cache_parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(stage.path(), std::fs::Permissions::from_mode(0o700))?;
    }

    extract_overlay_into(payload, stage.path())?;

    if let Err(err) = std::fs::rename(stage.path(), &target) {
        if dir_has_required_entries(&target) {
            return Ok(target);
        }
        return Err(OverlayError::Io(err));
    }
    let _ = stage.keep();
    if let Ok(parent_file) = OpenOptions::new().read(true).open(cache_parent) {
        let _ = parent_file.sync_all();
    }
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;

    fn build_tar_gz(entries: &[(&str, EntryType, &[u8], Option<&str>)]) -> Vec<u8> {
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        {
            let mut builder = tar::Builder::new(&mut gz);
            for (name, kind, data, link) in entries {
                let mut header = tar::Header::new_gnu();
                header.set_entry_type(*kind);
                header.set_mode(0o644);
                header.set_cksum();
                match kind {
                    EntryType::Regular => {
                        header.set_size(data.len() as u64);
                        builder
                            .append_data(&mut header, *name, *data)
                            .expect("append regular");
                    }
                    EntryType::Symlink => {
                        header.set_size(0);
                        let target = link.expect("symlink target");
                        builder
                            .append_link(&mut header, *name, target)
                            .expect("append symlink");
                    }
                    _ => {
                        header.set_size(0);
                        builder
                            .append_data(&mut header, *name, std::io::empty())
                            .expect("append other");
                    }
                }
            }
            builder.finish().expect("finish tar");
        }
        gz.finish().expect("finish gz")
    }

    fn minimal_valid_overlay() -> Vec<u8> {
        build_tar_gz(&[
            (
                "usr/share/shiraz/original.apk",
                EntryType::Regular,
                b"PK\x03\x04fakeapk",
                None,
            ),
            (
                "usr/share/shiraz/launch.properties",
                EntryType::Regular,
                b"package=com.example.app\n",
                None,
            ),
            (
                "usr/share/shiraz/application.properties",
                EntryType::Regular,
                b"package=com.example.app\n",
                None,
            ),
            (
                "usr/android-lib/libnative.so",
                EntryType::Regular,
                b"\x7fELF",
                None,
            ),
            (".DirIcon", EntryType::Symlink, b"", Some("shiraz-icon.svg")),
        ])
    }

    #[test]
    fn footer_round_trip_and_verified_extraction() {
        let payload = minimal_valid_overlay();
        let footer_bytes = encode_footer(&payload).expect("encode footer");
        let tmp = tempfile::NamedTempFile::new().expect("temp file");
        let mut content = b"FAKE-APPIMAGE-BASE-DATA".to_vec();
        content.extend_from_slice(&payload);
        content.extend_from_slice(&footer_bytes);
        std::fs::write(tmp.path(), &content).expect("write image");

        let inspected = inspect_footer(tmp.path())
            .expect("inspect")
            .expect("footer present");
        assert_eq!(inspected.payload_size, payload.len() as u64);
        assert_eq!(
            inspected.payload_offset,
            b"FAKE-APPIMAGE-BASE-DATA".len() as u64
        );
        assert_eq!(inspected.file_size, content.len() as u64);

        let (verified_footer, read_payload) = read_verified_payload(tmp.path())
            .expect("read verified")
            .expect("payload present");
        assert_eq!(verified_footer, inspected);
        assert_eq!(read_payload, payload);

        let cache = tempfile::tempdir().expect("temp cache dir");
        let private_cache = cache.path().join("overlays");
        let extracted_dir =
            extract_overlay_atomic(&read_payload, &private_cache, &verified_footer.sha256)
                .expect("extract atomic");
        assert!(
            extracted_dir
                .join("usr/share/shiraz/original.apk")
                .is_file()
        );
        assert!(
            extracted_dir
                .join("usr/share/shiraz/launch.properties")
                .is_file()
        );
        assert!(
            extracted_dir
                .join("usr/share/shiraz/application.properties")
                .is_file()
        );
        assert!(extracted_dir.join("usr/android-lib/libnative.so").is_file());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&extracted_dir)
                .expect("meta")
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "overlay cache dir must be private 0o700");
        }

        // Second call reuses existing verified cache directory.
        let reused = extract_overlay_atomic(&read_payload, &private_cache, &verified_footer.sha256)
            .expect("reuse atomic");
        assert_eq!(reused, extracted_dir);
    }

    #[test]
    fn footer_rejects_short_corrupt_magic_truncated_and_bad_checksum() {
        // Short file returns Ok(None).
        let short = tempfile::NamedTempFile::new().expect("temp");
        std::fs::write(short.path(), b"tiny").expect("write");
        assert_eq!(inspect_footer(short.path()).expect("short ok"), None);

        // Wrong magic returns Ok(None).
        let bad_magic = tempfile::NamedTempFile::new().expect("temp");
        let mut buf = vec![0u8; 64];
        buf[56..64].copy_from_slice(b"NOPE0000");
        std::fs::write(bad_magic.path(), &buf).expect("write");
        assert_eq!(
            inspect_footer(bad_magic.path()).expect("bad magic ok"),
            None
        );

        // Valid magic with zero size fails.
        let zero_size = tempfile::NamedTempFile::new().expect("temp");
        let mut buf = vec![0u8; 48];
        buf[40..48].copy_from_slice(FOOTER_MAGIC);
        std::fs::write(zero_size.path(), &buf).expect("write");
        assert!(inspect_footer(zero_size.path()).is_err());

        // Valid magic with size exceeding file fails.
        let truncated = tempfile::NamedTempFile::new().expect("temp");
        let mut buf = vec![0u8; 64];
        buf[48..56].copy_from_slice(&100u64.to_le_bytes());
        buf[56..64].copy_from_slice(FOOTER_MAGIC);
        std::fs::write(truncated.path(), &buf).expect("write");
        assert!(inspect_footer(truncated.path()).is_err());

        // Corrupt payload byte triggers SHA-256 mismatch.
        let payload = minimal_valid_overlay();
        let footer = encode_footer(&payload).expect("encode");
        let mut tampered = payload;
        tampered[0] ^= 0xff;
        let mut image = tampered;
        image.extend_from_slice(&footer);
        let corrupt = tempfile::NamedTempFile::new().expect("temp");
        std::fs::write(corrupt.path(), &image).expect("write");
        let err = read_verified_payload(corrupt.path()).expect_err("must detect mismatch");
        assert!(matches!(err, OverlayError::ChecksumMismatch { .. }));
    }

    #[test]
    fn sanitize_and_extract_reject_path_traversal_and_escaping_symlinks() {
        for bad in [
            "../evil",
            "usr/share/../../../etc/passwd",
            "/etc/passwd",
            "usr/android-lib/sub/libx.so",
            "usr\\share\\shiraz\\original.apk",
            "usr/share/shiraz/bad.txt",
        ] {
            let sanitized = sanitize_overlay_path(bad);
            assert!(
                sanitized.is_err() || sanitized.is_ok_and(|p| !is_permitted_overlay_path(&p)),
                "path should be rejected: {bad}"
            );
        }

        // Tar containing an escaping symlink must be rejected.
        let evil_link = build_tar_gz(&[
            (
                "usr/share/shiraz/original.apk",
                EntryType::Regular,
                b"a",
                None,
            ),
            (
                "usr/share/shiraz/launch.properties",
                EntryType::Regular,
                b"a",
                None,
            ),
            (
                "usr/share/shiraz/application.properties",
                EntryType::Regular,
                b"a",
                None,
            ),
            (
                ".DirIcon",
                EntryType::Symlink,
                b"",
                Some("../../../etc/passwd"),
            ),
        ]);
        let dst = tempfile::tempdir().expect("temp dst");
        let dst_priv = dst.path().join("stage");
        let err = extract_overlay_into(&evil_link, &dst_priv).expect_err("must reject symlink");
        assert!(matches!(err, OverlayError::PathRejected(_)));

        // Non-allowlisted symlink target must also be rejected.
        let bad_link = build_tar_gz(&[
            (
                "usr/share/shiraz/original.apk",
                EntryType::Regular,
                b"a",
                None,
            ),
            (
                "usr/share/shiraz/launch.properties",
                EntryType::Regular,
                b"a",
                None,
            ),
            (
                "usr/share/shiraz/application.properties",
                EntryType::Regular,
                b"a",
                None,
            ),
            (
                "usr/android-lib/libevil.so",
                EntryType::Symlink,
                b"",
                Some("shiraz-icon.svg"),
            ),
        ]);
        let dst2 = tempfile::tempdir().expect("temp dst2");
        assert!(extract_overlay_into(&bad_link, &dst2.path().join("stage")).is_err());

        // Tar with raw `..` header path via manual Header bypass.
        let mut gz = GzEncoder::new(Vec::new(), Compression::fast());
        {
            let mut builder = tar::Builder::new(&mut gz);
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(EntryType::Regular);
            header.set_mode(0o644);
            header.set_size(4);
            let raw_name = b"../escape.txt";
            header.as_old_mut().name[..raw_name.len()].copy_from_slice(raw_name);
            header.set_cksum();
            builder
                .append(&header, &b"evil"[..])
                .expect("append traversal header");
            builder.finish().expect("finish");
        }
        let traversal_payload = gz.finish().expect("finish gz");
        let dst3 = tempfile::tempdir().expect("temp dst3");
        assert!(extract_overlay_into(&traversal_payload, &dst3.path().join("stage")).is_err());
    }

    #[test]
    fn extract_rejects_missing_required_entries_and_duplicates() {
        let incomplete = build_tar_gz(&[(
            "usr/share/shiraz/original.apk",
            EntryType::Regular,
            b"only-apk",
            None,
        )]);
        let dst = tempfile::tempdir().expect("dst");
        let err = extract_overlay_into(&incomplete, &dst.path().join("stage"))
            .expect_err("missing entries");
        assert!(matches!(err, OverlayError::MissingEntry(_)));

        let dup = build_tar_gz(&[
            (
                "usr/share/shiraz/original.apk",
                EntryType::Regular,
                b"a",
                None,
            ),
            (
                "usr/share/shiraz/original.apk",
                EntryType::Regular,
                b"b",
                None,
            ),
            (
                "usr/share/shiraz/launch.properties",
                EntryType::Regular,
                b"a",
                None,
            ),
            (
                "usr/share/shiraz/application.properties",
                EntryType::Regular,
                b"a",
                None,
            ),
        ]);
        let dst2 = tempfile::tempdir().expect("dst2");
        let err =
            extract_overlay_into(&dup, &dst2.path().join("stage")).expect_err("duplicate entry");
        assert!(matches!(err, OverlayError::PathRejected(_)));
    }
}
