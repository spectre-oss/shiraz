// SPDX-License-Identifier: GPL-3.0-only
//! Flatpak `.flatpak` GVariant bundle header helpers and `SHIRAZFP` archive reader/writer.

use serde::{Deserialize, Serialize};

use crate::gvariant::{GvValue, gv_dict_entry, gv_string, gv_u32_le, gv_variant};
use crate::{
    FLATPAK_BASE_MAGIC, FLATPAK_BASE_VERSION, FLATPAK_MAGIC_U32, OstreeError, Result,
    base64_decode, hex_decode_32, hex_encode, sha256_bytes,
};

/// Byte length of the fixed `SHIRAZFP` header (`magic[8] + version u32le + index_len u32le`).
pub const FLATPAK_BASE_HEADER_LEN: usize = 8 + 4 + 4;

fn is_false(v: &bool) -> bool {
    !*v
}

/// OSTree directory tree + dirmeta SHA-256 hex references inside a `SHIRAZFP` index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlatpakDirRef {
    pub tree: String,
    pub meta: String,
}

/// Part 0 metadata embedded in a `SHIRAZFP` JSON index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlatpakPart0Index {
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub sha256: String,
    pub objects_b64: String,
}

/// Prebuilt `/files` subtree digests inside a `SHIRAZFP` JSON index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlatpakFilesRootIndex {
    pub bin: FlatpakDirRef,
    pub usr_bin: FlatpakDirRef,
    pub usr_lib: FlatpakDirRef,
    pub usr_art: FlatpakDirRef,
    pub usr_share_shiraz_static_files: Vec<Vec<String>>,
    pub usr_share_shiraz_static_dirs: Vec<Vec<String>>,
    pub usr_share_other_dirs: Vec<Vec<String>>,
}

/// JSON index stored immediately after the 16-byte `SHIRAZFP` header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlatpakBaseIndex {
    pub version: String,
    pub architecture: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub digitalis: bool,
    pub runtime_branch: String,
    pub runtime_repo: String,
    pub dirmeta_0755_sha256: String,
    pub installed_size: u64,
    pub part0: FlatpakPart0Index,
    pub files_root: FlatpakFilesRootIndex,
}

/// Parsed `SHIRAZFP` archive containing validated header metadata and raw Part 0 bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShirazFpArchive {
    pub version: u32,
    pub index: FlatpakBaseIndex,
    pub part0_bytes: Vec<u8>,
}

/// Build the mandatory leading `"flatpak"` dict entry carrying `FLATPAK_MAGIC_U32`.
pub fn flatpak_magic_header_entry() -> Result<GvValue> {
    gv_dict_entry(
        &gv_string("flatpak"),
        &gv_variant(&gv_u32_le(FLATPAK_MAGIC_U32)),
    )
}

/// Build the standard leading `.flatpak` bundle metadata entries.
pub fn flatpak_bundle_header_entries(
    ref_name: &str,
    metadata_ini: &str,
    runtime_repo: &str,
) -> Result<Vec<GvValue>> {
    let mut entries = vec![
        flatpak_magic_header_entry()?,
        gv_dict_entry(&gv_string("ref"), &gv_variant(&gv_string(ref_name)))?,
        gv_dict_entry(
            &gv_string("metadata"),
            &gv_variant(&gv_string(metadata_ini)),
        )?,
    ];
    if !runtime_repo.is_empty() {
        entries.push(gv_dict_entry(
            &gv_string("runtime-repo"),
            &gv_variant(&gv_string(runtime_repo)),
        )?);
    }
    Ok(entries)
}

/// Check whether `bundle` begins with the canonical GVariant `"flatpak"` magic entry.
///
/// The first dictionary entry in a `.flatpak` superblock (`a{sv}` aligned to 8) starts at
/// byte offset `0`: `"flatpak\0"` (8 bytes, naturally aligned) followed immediately by the
/// variant payload `u32_le(0xE5890001)` + `"\0u"`.
pub fn has_flatpak_magic(bundle: &[u8]) -> bool {
    const PREFIX: [u8; 14] = [
        b'f', b'l', b'a', b't', b'p', b'a', b'k', 0, // key "flatpak\0" (8 bytes)
        0x01, 0x00, 0x89, 0xE5, // FLATPAK_MAGIC_U32 little-endian
        0, b'u', // variant terminator + signature "u"
    ];
    bundle.len() >= PREFIX.len() && bundle[..PREFIX.len()] == PREFIX
}

/// Encode a `FlatpakBaseIndex` and raw Part 0 bytes into a `SHIRAZFP` archive.
///
/// Serializes JSON keys in sorted canonical order (matching Python's
/// `json.dumps(..., separators=(',', ':'), sort_keys=True)`).
pub fn encode_shirazfp(index: &FlatpakBaseIndex, part0_bytes: &[u8]) -> Result<Vec<u8>> {
    let value = serde_json::to_value(index)?;
    let index_bytes = serde_json::to_vec(&value)?;
    let index_len = u32::try_from(index_bytes.len())
        .map_err(|_| OstreeError::Overflow("SHIRAZFP index exceeds u32"))?;

    let total_len = FLATPAK_BASE_HEADER_LEN
        .checked_add(index_bytes.len())
        .and_then(|n| n.checked_add(part0_bytes.len()))
        .ok_or(OstreeError::Overflow("SHIRAZFP archive size overflow"))?;

    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(FLATPAK_BASE_MAGIC);
    out.extend_from_slice(&FLATPAK_BASE_VERSION.to_le_bytes());
    out.extend_from_slice(&index_len.to_le_bytes());
    out.extend_from_slice(&index_bytes);
    out.extend_from_slice(part0_bytes);
    Ok(out)
}

/// Decode and validate a `SHIRAZFP` archive without panicking on malformed input.
pub fn decode_shirazfp(data: &[u8]) -> Result<ShirazFpArchive> {
    if data.len() < FLATPAK_BASE_HEADER_LEN {
        return Err(OstreeError::Truncated("SHIRAZFP header"));
    }
    if &data[..8] != FLATPAK_BASE_MAGIC {
        return Err(OstreeError::InvalidMagic);
    }
    let version = u32::from_le_bytes([data[8], data[9], data[10], data[11]]);
    if version != FLATPAK_BASE_VERSION {
        return Err(OstreeError::UnsupportedVersion(version));
    }
    let index_len = u32::from_le_bytes([data[12], data[13], data[14], data[15]]) as usize;
    let index_end = FLATPAK_BASE_HEADER_LEN
        .checked_add(index_len)
        .ok_or(OstreeError::Overflow("SHIRAZFP index length overflow"))?;
    if index_end > data.len() {
        return Err(OstreeError::Truncated("SHIRAZFP JSON index"));
    }

    let index: FlatpakBaseIndex =
        serde_json::from_slice(&data[FLATPAK_BASE_HEADER_LEN..index_end])?;
    let part0_bytes = data[index_end..].to_vec();

    // Validate header index digests and Part 0 bounds/checksum.
    let _ = hex_decode_32(&index.dirmeta_0755_sha256)?;
    let _ = hex_decode_32(&index.files_root.bin.tree)?;
    let _ = hex_decode_32(&index.files_root.bin.meta)?;
    let _ = hex_decode_32(&index.files_root.usr_bin.tree)?;
    let _ = hex_decode_32(&index.files_root.usr_bin.meta)?;
    let _ = hex_decode_32(&index.files_root.usr_lib.tree)?;
    let _ = hex_decode_32(&index.files_root.usr_lib.meta)?;
    let _ = hex_decode_32(&index.files_root.usr_art.tree)?;
    let _ = hex_decode_32(&index.files_root.usr_art.meta)?;

    if part0_bytes.len() as u64 != index.part0.compressed_size {
        return Err(OstreeError::InvalidLength {
            field: "SHIRAZFP part0",
            detail: format!(
                "index compressed_size {} != trailing bytes {}",
                index.part0.compressed_size,
                part0_bytes.len()
            ),
        });
    }
    let expected_sha = hex_decode_32(&index.part0.sha256)?;
    let actual_sha = sha256_bytes(&part0_bytes);
    if actual_sha != expected_sha {
        return Err(OstreeError::ChecksumMismatch {
            field: "SHIRAZFP part0 sha256",
            expected: hex_encode(&expected_sha),
            actual: hex_encode(&actual_sha),
        });
    }
    let objects_raw = base64_decode(&index.part0.objects_b64)?;
    if objects_raw.len() % 33 != 0 {
        return Err(OstreeError::InvalidLength {
            field: "SHIRAZFP part0.objects_b64",
            detail: format!(
                "decoded length {} is not a multiple of 33",
                objects_raw.len()
            ),
        });
    }

    Ok(ShirazFpArchive {
        version,
        index,
        part0_bytes,
    })
}
