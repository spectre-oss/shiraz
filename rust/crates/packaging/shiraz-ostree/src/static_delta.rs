// SPDX-License-Identifier: GPL-3.0-only
//! OSTree object builders (`dirmeta`, `dirtree`, `commit`), static-delta part builder,
//! pure-Rust XZ/LZMA2 CRC64-XZ framing, and Flatpak `.flatpak` superblock serializer.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;

use crate::gvariant::{
    GvValue, gv_array, gv_byte, gv_bytes, gv_dict_entry, gv_string, gv_tuple, gv_u32_be, gv_u32_le,
    gv_u64_be, gv_u64_le, gv_variant, ostree_varuint64,
};
use crate::{
    DEFAULT_RUNTIME_REPO, FLATPAK_MAGIC_U32, OSTREE_DELTAPART_VERSION, OSTREE_OBJECT_DIR_META,
    OSTREE_OBJECT_FILE, OSTREE_OP_OPEN_SPLICE_AND_CLOSE, OstreeError, Result,
    ostree_delta_part_key, sha256_bytes,
};

/// POSIX file type mask.
pub const S_IFMT: u32 = 0o170_000;
/// POSIX regular file mode bit.
pub const S_IFREG: u32 = 0o100_000;
/// POSIX symbolic link mode bit.
pub const S_IFLNK: u32 = 0o120_000;
/// POSIX directory mode bit.
pub const S_IFDIR: u32 = 0o040_000;
/// Default directory mode `040755`.
pub const DEFAULT_DIR_MODE: u32 = S_IFDIR | 0o755;

const XZ_MAGIC_HEADER: &[u8; 6] = b"\xfd7zXZ\x00";
const XZ_MAGIC_FOOTER: &[u8; 2] = b"YZ";
const XZ_STREAM_FLAGS_CRC64: [u8; 2] = [0x00, 0x04];
const LZMA2_MAX_UNCOMPRESSED_CHUNK: usize = 0x10000;

/// Compute CRC-32 (ISO-HDLC / IEEE 802.3 reflected, polynomial `0xEDB88320`).
pub fn crc32_iso_hdlc(data: &[u8]) -> u32 {
    const fn make_table() -> [u32; 256] {
        let mut table = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut c = i as u32;
            let mut j = 0;
            while j < 8 {
                if (c & 1) != 0 {
                    c = 0xEDB8_8320 ^ (c >> 1);
                } else {
                    c >>= 1;
                }
                j += 1;
            }
            table[i] = c;
            i += 1;
        }
        table
    }
    const TABLE: [u32; 256] = make_table();

    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        let idx = ((crc ^ (byte as u32)) & 0xFF) as usize;
        crc = TABLE[idx] ^ (crc >> 8);
    }
    !crc
}

/// Compute CRC-64-XZ (ECMA-182 reflected, polynomial `0xC96C5795D7870F42`).
pub fn crc64_xz(data: &[u8]) -> u64 {
    const fn make_table() -> [u64; 256] {
        let mut table = [0u64; 256];
        let mut i = 0;
        while i < 256 {
            let mut c = i as u64;
            let mut j = 0;
            while j < 8 {
                if (c & 1) != 0 {
                    c = 0xC96C_5795_D787_0F42 ^ (c >> 1);
                } else {
                    c >>= 1;
                }
                j += 1;
            }
            table[i] = c;
            i += 1;
        }
        table
    }
    const TABLE: [u64; 256] = make_table();

    let mut crc = 0xFFFF_FFFF_FFFF_FFFFu64;
    for &byte in data {
        let idx = ((crc ^ (byte as u64)) & 0xFF) as usize;
        crc = TABLE[idx] ^ (crc >> 8);
    }
    !crc
}

/// Wrap `input` in a canonical XZ stream using LZMA2 uncompressed chunks and CRC64-XZ check.
///
/// Pure Rust and `wasm32`-safe. Produces streams accepted by `liblzma`, Python's
/// `lzma.decompress(..., format=lzma.FORMAT_XZ)`, and `lzma_rs::xz_decompress`.
pub fn xz_encode_crc64(input: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() + 64 + (input.len() / 0x10000) * 3);

    // 1. Stream header (12 bytes)
    out.extend_from_slice(XZ_MAGIC_HEADER);
    out.extend_from_slice(&XZ_STREAM_FLAGS_CRC64);
    out.extend_from_slice(&crc32_iso_hdlc(&XZ_STREAM_FLAGS_CRC64).to_le_bytes());

    // 2. Block header (12 bytes: 8-byte body + 4-byte CRC32)
    let block_header_body: [u8; 8] = [
        2,    // (block_header_size / 4) - 1 => 12 bytes total
        0x00, // flags: 1 filter, no compressed/uncompressed size fields
        0x21, // filter ID: LZMA2
        0x01, // properties length: 1 byte
        22,   // LZMA2 dictionary size property (2 MiB)
        0x00, 0x00, 0x00, // padding
    ];
    out.extend_from_slice(&block_header_body);
    out.extend_from_slice(&crc32_iso_hdlc(&block_header_body).to_le_bytes());

    // 3. LZMA2 compressed body (uncompressed reset-dict chunks + EOF byte)
    let lzma2_start = out.len();
    for chunk in input.chunks(LZMA2_MAX_UNCOMPRESSED_CHUNK) {
        let len_minus_one = (chunk.len() - 1) as u16;
        out.push(0x01); // uncompressed chunk, reset dictionary
        out.extend_from_slice(&len_minus_one.to_be_bytes());
        out.extend_from_slice(chunk);
    }
    out.push(0x00); // LZMA2 end-of-payload marker
    let lzma2_len = out.len() - lzma2_start;

    // 4. Block padding (0..3 bytes to align compressed data to 4 bytes)
    let block_pad = (4 - (lzma2_len % 4)) % 4;
    out.resize(out.len() + block_pad, 0);

    // 5. Block check: CRC64-XZ (8 bytes, little-endian)
    out.extend_from_slice(&crc64_xz(input).to_le_bytes());

    // Unpadded size includes block header (12) + LZMA2 data + CRC64 check (8), excluding padding.
    let unpadded_size = (12 + lzma2_len + 8) as u64;
    let unpacked_size = input.len() as u64;

    // 6. Index
    let mut index_body = Vec::with_capacity(24);
    index_body.push(0x00); // index indicator
    index_body.extend_from_slice(&ostree_varuint64(1)); // 1 block record
    index_body.extend_from_slice(&ostree_varuint64(unpadded_size));
    index_body.extend_from_slice(&ostree_varuint64(unpacked_size));
    let index_pad = (4 - (index_body.len() % 4)) % 4;
    index_body.resize(index_body.len() + index_pad, 0);
    let index_crc = crc32_iso_hdlc(&index_body);
    let index_size = index_body.len() + 4;
    out.extend_from_slice(&index_body);
    out.extend_from_slice(&index_crc.to_le_bytes());

    // 7. Stream footer (12 bytes)
    let backward_size = ((index_size >> 2) - 1) as u32;
    let mut footer_body = [0u8; 6];
    footer_body[..4].copy_from_slice(&backward_size.to_le_bytes());
    footer_body[4..6].copy_from_slice(&XZ_STREAM_FLAGS_CRC64);
    out.extend_from_slice(&crc32_iso_hdlc(&footer_body).to_le_bytes());
    out.extend_from_slice(&footer_body);
    out.extend_from_slice(XZ_MAGIC_FOOTER);

    out
}

/// Decompress an XZ stream (including real LZMA2-compressed CRC64-XZ streams from `liblzma`/Python).
pub fn xz_decode(input: &[u8]) -> Result<Vec<u8>> {
    let mut cursor = Cursor::new(input);
    let mut out = Vec::new();
    lzma_rs::xz_decompress(&mut cursor, &mut out)
        .map_err(|err| OstreeError::Compression(err.to_string()))?;
    Ok(out)
}

/// True if `mode` describes a regular file.
pub const fn s_isreg(mode: u32) -> bool {
    (mode & S_IFMT) == S_IFREG
}

/// True if `mode` describes a symbolic link.
pub const fn s_islnk(mode: u32) -> bool {
    (mode & S_IFMT) == S_IFLNK
}

/// True if `mode` describes a directory.
pub const fn s_isdir(mode: u32) -> bool {
    (mode & S_IFMT) == S_IFDIR
}

/// Serialize an OSTree `dirmeta` GVariant object `(uuua(ayay))`.
pub fn ostree_dirmeta_bytes(mode: u32, uid: u32, gid: u32) -> Result<Vec<u8>> {
    let empty_xattrs = gv_array("(ayay)", 1, false, &[])?;
    Ok(gv_tuple(
        &[
            gv_u32_be(uid),
            gv_u32_be(gid),
            gv_u32_be(mode),
            empty_xattrs,
        ],
        None,
    )?
    .data)
}

/// Compute the OSTree SHA-256 content checksum of a regular file or symbolic link.
pub fn ostree_file_checksum(
    mode: u32,
    content: &[u8],
    symlink_target: &str,
    uid: u32,
    gid: u32,
) -> Result<[u8; 32]> {
    use sha2::{Digest, Sha256};

    let empty_xattrs = gv_array("(ayay)", 1, false, &[])?;
    let header = gv_tuple(
        &[
            gv_u32_be(uid),
            gv_u32_be(gid),
            gv_u32_be(mode),
            gv_u32_be(0),
            gv_string(symlink_target),
            empty_xattrs,
        ],
        None,
    )?
    .data;
    let header_len = u32::try_from(header.len())
        .map_err(|_| OstreeError::Overflow("OSTree file header exceeds u32"))?;

    let mut hasher = Sha256::new();
    hasher.update(header_len.to_be_bytes());
    hasher.update([0u8; 4]);
    hasher.update(&header);
    if s_isreg(mode) {
        hasher.update(content);
    }
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    Ok(out)
}

/// Serialize an OSTree `dirtree` GVariant object `(a(say)a(sayay))`.
///
/// Entries are sorted by UTF-8 byte order to match canonical libostree / `ostree_bundle.py`.
pub fn ostree_dirtree_bytes(
    files: &[(&str, [u8; 32])],
    dirs: &[(&str, [u8; 32], [u8; 32])],
) -> Result<Vec<u8>> {
    let mut sorted_files = files.to_vec();
    sorted_files.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut sorted_dirs = dirs.to_vec();
    sorted_dirs.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));

    let mut gv_file_items = Vec::with_capacity(sorted_files.len());
    for (name, csum) in sorted_files {
        gv_file_items.push(gv_tuple(&[gv_string(name), gv_bytes(&csum)], None)?);
    }
    let gv_files = gv_array("(say)", 1, false, &gv_file_items)?;

    let mut gv_dir_items = Vec::with_capacity(sorted_dirs.len());
    for (name, tree_csum, meta_csum) in sorted_dirs {
        gv_dir_items.push(gv_tuple(
            &[gv_string(name), gv_bytes(&tree_csum), gv_bytes(&meta_csum)],
            None,
        )?);
    }
    let gv_dirs = gv_array("(sayay)", 1, false, &gv_dir_items)?;

    Ok(gv_tuple(&[gv_files, gv_dirs], None)?.data)
}

/// Build an OSTree `commit` GVariant value for a Flatpak application export.
#[allow(clippy::too_many_arguments)]
pub fn ostree_commit_value(
    root_tree: &[u8; 32],
    root_meta: &[u8; 32],
    ref_name: &str,
    metadata_ini: &str,
    installed_size: u64,
    download_size: u64,
    subject: &str,
    timestamp: u64,
) -> Result<GvValue> {
    let entries = vec![
        gv_dict_entry(
            &gv_string("ostree.collection-binding"),
            &gv_variant(&gv_string("")),
        )?,
        gv_dict_entry(
            &gv_string("ostree.ref-binding"),
            &gv_variant(&gv_array("s", 1, false, &[gv_string(ref_name)])?),
        )?,
        gv_dict_entry(&gv_string("xa.ref"), &gv_variant(&gv_string(ref_name)))?,
        gv_dict_entry(
            &gv_string("xa.metadata"),
            &gv_variant(&gv_string(metadata_ini)),
        )?,
        gv_dict_entry(
            &gv_string("xa.installed-size"),
            &gv_variant(&gv_u64_be(installed_size)),
        )?,
        gv_dict_entry(
            &gv_string("xa.download-size"),
            &gv_variant(&gv_u64_be(download_size)),
        )?,
    ];
    let meta_dict = gv_array("{sv}", 8, false, &entries)?;
    let related = gv_array("(say)", 1, false, &[])?;
    gv_tuple(
        &[
            meta_dict,
            gv_bytes(&[]),
            related,
            gv_string(subject),
            gv_string(""),
            gv_u64_be(timestamp),
            gv_bytes(root_tree),
            gv_bytes(root_meta),
        ],
        None,
    )
}

/// Completed OSTree static-delta part `(yay)` and its superblock metadata entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeltaPart {
    pub part_bytes: Vec<u8>,
    pub sha256: [u8; 32],
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub objects: Vec<u8>,
}

/// Builds a single OSTree static delta part `(y@ay)` using opcode `'S'`.
#[derive(Debug, Default)]
pub struct DeltaPartBuilder {
    modes: Vec<(u32, u32, u32)>,
    mode_index: BTreeMap<(u32, u32, u32), u64>,
    payload: Vec<u8>,
    ops: Vec<u8>,
    objects: Vec<u8>,
    seen: BTreeSet<(u8, [u8; 32])>,
    uncompressed_size: u64,
}

impl DeltaPartBuilder {
    /// Create an empty static-delta part builder.
    pub fn new() -> Self {
        Self::default()
    }

    /// Total uncompressed payload size accumulated so far.
    pub fn uncompressed_size(&self) -> u64 {
        self.uncompressed_size
    }

    fn intern_mode(&mut self, uid: u32, gid: u32, mode: u32) -> u64 {
        let key = (uid, gid, mode);
        if let Some(&idx) = self.mode_index.get(&key) {
            return idx;
        }
        let idx = self.modes.len() as u64;
        self.mode_index.insert(key, idx);
        self.modes.push(key);
        idx
    }

    /// Add a metadata object (`OSTREE_OBJECT_DIR_TREE`, `OSTREE_OBJECT_DIR_META`, or `OSTREE_OBJECT_COMMIT`).
    pub fn add_meta(&mut self, objtype: u8, data: &[u8]) -> [u8; 32] {
        let digest = sha256_bytes(data);
        if !self.seen.insert((objtype, digest)) {
            return digest;
        }
        let offset = self.payload.len() as u64;
        self.payload.extend_from_slice(data);
        self.ops.push(OSTREE_OP_OPEN_SPLICE_AND_CLOSE);
        self.ops
            .extend_from_slice(&ostree_varuint64(data.len() as u64));
        self.ops.extend_from_slice(&ostree_varuint64(offset));
        self.objects.push(objtype);
        self.objects.extend_from_slice(&digest);
        self.uncompressed_size += data.len() as u64;
        digest
    }

    /// Add a regular file object to the delta part.
    pub fn add_file(&mut self, mode: u32, content: &[u8], uid: u32, gid: u32) -> Result<[u8; 32]> {
        let digest = ostree_file_checksum(mode, content, "", uid, gid)?;
        if !self.seen.insert((OSTREE_OBJECT_FILE, digest)) {
            return Ok(digest);
        }
        let mode_idx = self.intern_mode(uid, gid, mode);
        let offset = self.payload.len() as u64;
        self.payload.extend_from_slice(content);
        self.ops.push(OSTREE_OP_OPEN_SPLICE_AND_CLOSE);
        self.ops.extend_from_slice(&ostree_varuint64(mode_idx));
        self.ops.extend_from_slice(&ostree_varuint64(0)); // empty xattrs index 0
        self.ops
            .extend_from_slice(&ostree_varuint64(content.len() as u64));
        self.ops.extend_from_slice(&ostree_varuint64(offset));
        self.objects.push(OSTREE_OBJECT_FILE);
        self.objects.extend_from_slice(&digest);
        self.uncompressed_size += content.len() as u64;
        Ok(digest)
    }

    /// Add a symbolic link object to the delta part.
    pub fn add_symlink(&mut self, target: &str, uid: u32, gid: u32) -> Result<[u8; 32]> {
        let mode = S_IFLNK | 0o777;
        let digest = ostree_file_checksum(mode, &[], target, uid, gid)?;
        if !self.seen.insert((OSTREE_OBJECT_FILE, digest)) {
            return Ok(digest);
        }
        let mode_idx = self.intern_mode(uid, gid, mode);
        let raw = target.as_bytes();
        let offset = self.payload.len() as u64;
        self.payload.extend_from_slice(raw);
        self.ops.push(OSTREE_OP_OPEN_SPLICE_AND_CLOSE);
        self.ops.extend_from_slice(&ostree_varuint64(mode_idx));
        self.ops.extend_from_slice(&ostree_varuint64(0));
        self.ops
            .extend_from_slice(&ostree_varuint64(raw.len() as u64));
        self.ops.extend_from_slice(&ostree_varuint64(offset));
        self.objects.push(OSTREE_OBJECT_FILE);
        self.objects.extend_from_slice(&digest);
        self.uncompressed_size += raw.len() as u64;
        Ok(digest)
    }

    /// Finalize the delta part as either uncompressed (`comp_byte = 0`) or XZ/CRC64 (`comp_byte = b'x'`).
    pub fn finish(self, compress: bool) -> Result<DeltaPart> {
        let mut mode_items = Vec::with_capacity(self.modes.len());
        for (uid, gid, mode) in self.modes {
            mode_items.push(gv_tuple(
                &[gv_u32_be(uid), gv_u32_be(gid), gv_u32_be(mode)],
                None,
            )?);
        }
        let gv_modes = gv_array("(uuu)", 4, true, &mode_items)?;
        let empty_xattrs = gv_array("(ayay)", 1, false, &[])?;
        let gv_xattrs = gv_array("a(ayay)", 1, false, &[empty_xattrs])?;
        let part_payload = gv_tuple(
            &[
                gv_modes,
                gv_xattrs,
                gv_bytes(&self.payload),
                gv_bytes(&self.ops),
            ],
            None,
        )?
        .data;

        let (comp_byte, body) = if compress {
            (b'x', xz_encode_crc64(&part_payload))
        } else {
            (0u8, part_payload)
        };

        let mut part_bytes = Vec::with_capacity(1 + body.len());
        part_bytes.push(comp_byte);
        part_bytes.extend_from_slice(&body);
        let sha256 = sha256_bytes(&part_bytes);
        let compressed_size = part_bytes.len() as u64;
        Ok(DeltaPart {
            part_bytes,
            sha256,
            compressed_size,
            uncompressed_size: self.uncompressed_size,
            objects: self.objects,
        })
    }
}

/// Serialize a canonical Flatpak single-file `.flatpak` static-delta superblock.
pub fn build_superblock(
    ref_name: &str,
    metadata_ini: &str,
    commit_val: &GvValue,
    parts: &[DeltaPart],
    timestamp: u64,
    runtime_repo: &str,
) -> Result<Vec<u8>> {
    let to_digest = sha256_bytes(&commit_val.data);
    let mut dict_entries = vec![
        // Flatpak MIME header must come first in metadata a{sv}.
        gv_dict_entry(
            &gv_string("flatpak"),
            &gv_variant(&gv_u32_le(FLATPAK_MAGIC_U32)),
        )?,
        gv_dict_entry(&gv_string("ref"), &gv_variant(&gv_string(ref_name)))?,
        gv_dict_entry(
            &gv_string("metadata"),
            &gv_variant(&gv_string(metadata_ini)),
        )?,
    ];
    if !runtime_repo.is_empty() {
        dict_entries.push(gv_dict_entry(
            &gv_string("runtime-repo"),
            &gv_variant(&gv_string(runtime_repo)),
        )?);
    }
    dict_entries.push(gv_dict_entry(
        &gv_string("collection-id"),
        &gv_variant(&gv_string("")),
    )?);
    dict_entries.push(gv_dict_entry(
        &gv_string("ostree.endianness"),
        &gv_variant(&gv_byte(b'l')),
    )?);

    let mut part_metas = Vec::with_capacity(parts.len());
    for (index, part) in parts.iter().enumerate() {
        let part_key = ostree_delta_part_key(&to_digest, index);
        let part_gv = GvValue::raw("(yay)", 1, false, part.part_bytes.clone());
        dict_entries.push(gv_dict_entry(&gv_string(&part_key), &gv_variant(&part_gv))?);
        part_metas.push(gv_tuple(
            &[
                gv_u32_le(OSTREE_DELTAPART_VERSION),
                gv_bytes(&part.sha256),
                gv_u64_le(part.compressed_size),
                gv_u64_le(part.uncompressed_size),
                gv_bytes(&part.objects),
            ],
            None,
        )?);
    }

    let superblock = gv_tuple(
        &[
            gv_array("{sv}", 8, false, &dict_entries)?,
            gv_u64_be(timestamp),
            gv_bytes(&[]),
            gv_bytes(&to_digest),
            commit_val.clone(),
            gv_bytes(&[]),
            gv_array("(uayttay)", 8, false, &part_metas)?,
            gv_array("(yaytt)", 8, false, &[])?,
        ],
        None,
    )?;
    Ok(superblock.data)
}

/// Default `DEFAULT_RUNTIME_REPO` helper for callers that omit the URL.
pub fn default_runtime_repo() -> &'static str {
    DEFAULT_RUNTIME_REPO
}

/// Build an OSTree `dirmeta` object for standard directory mode `0o040755`.
pub fn ostree_dirmeta_0755() -> Result<Vec<u8>> {
    ostree_dirmeta_bytes(DEFAULT_DIR_MODE, 0, 0)
}

/// Add the default `0o040755` `dirmeta` object to `part` and return its digest.
pub fn add_default_dirmeta(part: &mut DeltaPartBuilder) -> Result<[u8; 32]> {
    let bytes = ostree_dirmeta_0755()?;
    Ok(part.add_meta(OSTREE_OBJECT_DIR_META, &bytes))
}

#[cfg(not(target_arch = "wasm32"))]
mod fs_helpers {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::flatpak_header::{
        FlatpakBaseIndex, FlatpakDirRef, FlatpakFilesRootIndex, FlatpakPart0Index, encode_shirazfp,
    };
    use crate::{OSTREE_OBJECT_DIR_TREE, base64_encode, hex_encode};

    fn sorted_entries(dir: &Path) -> Result<Vec<PathBuf>> {
        let mut paths = Vec::new();
        let entries = fs::read_dir(dir).map_err(|e| OstreeError::Io(e.to_string()))?;
        for entry in entries {
            let entry = entry.map_err(|e| OstreeError::Io(e.to_string()))?;
            paths.push(entry.path());
        }
        paths.sort_by(|a, b| {
            let an = a.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            let bn = b.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            an.as_bytes().cmp(bn.as_bytes())
        });
        Ok(paths)
    }

    fn ingest_directory(
        directory: &Path,
        part: &mut DeltaPartBuilder,
        dirmeta_digest: [u8; 32],
        skip_rel: Option<&BTreeSet<String>>,
        base_dir: &Path,
    ) -> Result<([u8; 32], [u8; 32], u64)> {
        let mut files: Vec<(String, [u8; 32])> = Vec::new();
        let mut dirs: Vec<(String, [u8; 32], [u8; 32])> = Vec::new();
        let mut installed = 0u64;

        for entry in sorted_entries(directory)? {
            let name = entry
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| OstreeError::InvalidLength {
                    field: "filename",
                    detail: format!("non-UTF-8 path: {}", entry.display()),
                })?
                .to_string();
            if let Some(skip) = skip_rel
                && let Ok(rel) = entry.strip_prefix(base_dir)
                && skip.contains(&rel.to_string_lossy().replace('\\', "/"))
            {
                continue;
            }
            let meta = fs::symlink_metadata(&entry).map_err(|e| OstreeError::Io(e.to_string()))?;
            let ft = meta.file_type();
            if ft.is_symlink() {
                let target = fs::read_link(&entry).map_err(|e| OstreeError::Io(e.to_string()))?;
                let target_str = target.to_str().ok_or_else(|| OstreeError::InvalidLength {
                    field: "symlink target",
                    detail: format!("non-UTF-8 symlink target at {}", entry.display()),
                })?;
                let csum = part.add_symlink(target_str, 0, 0)?;
                files.push((name, csum));
                installed += target_str.len() as u64;
            } else if ft.is_dir() {
                let (sub_tree, sub_meta, sub_bytes) =
                    ingest_directory(&entry, part, dirmeta_digest, skip_rel, base_dir)?;
                dirs.push((name, sub_tree, sub_meta));
                installed += sub_bytes;
            } else if ft.is_file() {
                let raw = fs::read(&entry).map_err(|e| OstreeError::Io(e.to_string()))?;
                let perm = if (meta.permissions().mode() & 0o111) != 0 {
                    0o755
                } else {
                    0o644
                };
                let csum = part.add_file(S_IFREG | perm, &raw, 0, 0)?;
                files.push((name, csum));
                installed += raw.len() as u64;
            } else {
                return Err(OstreeError::UnsupportedFileType(
                    entry.display().to_string(),
                ));
            }
        }

        let file_refs: Vec<(&str, [u8; 32])> =
            files.iter().map(|(n, c)| (n.as_str(), *c)).collect();
        let dir_refs: Vec<(&str, [u8; 32], [u8; 32])> =
            dirs.iter().map(|(n, t, m)| (n.as_str(), *t, *m)).collect();
        let tree_bytes = ostree_dirtree_bytes(&file_refs, &dir_refs)?;
        let tree_digest = part.add_meta(OSTREE_OBJECT_DIR_TREE, &tree_bytes);
        Ok((tree_digest, dirmeta_digest, installed))
    }

    /// Build a standalone `.flatpak` bundle from a staging directory (`metadata`, `files/`, `export/`).
    pub fn build_flatpak_bundle_from_tree(
        stage_dir: &Path,
        app_id: &str,
        architecture: &str,
        branch: &str,
        runtime_repo: &str,
        compress: bool,
        timestamp: Option<u64>,
    ) -> Result<Vec<u8>> {
        let metadata_path = stage_dir.join("metadata");
        if !metadata_path.is_file() {
            return Err(OstreeError::MissingFile(
                "Flatpak staging directory missing metadata file".to_string(),
            ));
        }
        let metadata_ini =
            fs::read_to_string(&metadata_path).map_err(|e| OstreeError::Io(e.to_string()))?;
        let mut part = DeltaPartBuilder::new();
        let dirmeta = add_default_dirmeta(&mut part)?;
        let (root_tree, root_meta, installed) =
            ingest_directory(stage_dir, &mut part, dirmeta, None, stage_dir)?;
        let part_info = part.finish(compress)?;
        let ts = match timestamp {
            Some(t) => t,
            None => SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
        };
        let ref_name = format!("app/{app_id}/{architecture}/{branch}");
        let commit_val = ostree_commit_value(
            &root_tree,
            &root_meta,
            &ref_name,
            &metadata_ini,
            installed,
            part_info.compressed_size,
            &format!("Export {app_id}"),
            ts,
        )?;
        build_superblock(
            &ref_name,
            &metadata_ini,
            &commit_val,
            &[part_info],
            ts,
            runtime_repo,
        )
    }

    /// Build a reusable `SHIRAZFP` browser Flatpak base from a no-AOT `/files` directory.
    pub fn build_flatpak_base_from_files_dir(
        files_dir: &Path,
        version: &str,
        architecture: &str,
        runtime_branch: &str,
        runtime_repo: &str,
        compress: bool,
    ) -> Result<Vec<u8>> {
        let required = [
            "bin/shiraz-flatpak-run",
            "usr/bin/shiraz-app",
            "usr/lib",
            "usr/art",
            "usr/share/shiraz",
        ];
        for rel in required {
            let p = files_dir.join(rel);
            if !p.exists() {
                return Err(OstreeError::MissingFile(format!(
                    "Flatpak base staging missing {}",
                    p.display()
                )));
            }
        }

        let skip_shiraz: BTreeSet<&str> = [
            "original.apk",
            "launch.properties",
            "application.properties",
            "bundle.json",
            "files.sha256.json",
            "installer",
        ]
        .into_iter()
        .collect();

        let mut part = DeltaPartBuilder::new();
        let dirmeta = add_default_dirmeta(&mut part)?;
        let bin_dir = files_dir.join("bin");
        let usr_bin_dir = files_dir.join("usr/bin");
        let usr_lib_dir = files_dir.join("usr/lib");
        let usr_art_dir = files_dir.join("usr/art");

        let (bin_tree, bin_meta, bin_size) =
            ingest_directory(&bin_dir, &mut part, dirmeta, None, &bin_dir)?;
        let (usr_bin_tree, usr_bin_meta, usr_bin_size) =
            ingest_directory(&usr_bin_dir, &mut part, dirmeta, None, &usr_bin_dir)?;
        let (usr_lib_tree, usr_lib_meta, usr_lib_size) =
            ingest_directory(&usr_lib_dir, &mut part, dirmeta, None, &usr_lib_dir)?;
        let (usr_art_tree, usr_art_meta, usr_art_size) =
            ingest_directory(&usr_art_dir, &mut part, dirmeta, None, &usr_art_dir)?;

        let shiraz_dir = files_dir.join("usr/share/shiraz");
        let mut shiraz_static_files = Vec::new();
        let mut shiraz_static_dirs = Vec::new();
        let mut shiraz_size = 0u64;
        for entry in sorted_entries(&shiraz_dir)? {
            let name = match entry.file_name().and_then(|n| n.to_str()) {
                Some(n) => n.to_string(),
                None => continue,
            };
            if skip_shiraz.contains(name.as_str()) {
                continue;
            }
            let meta = fs::symlink_metadata(&entry).map_err(|e| OstreeError::Io(e.to_string()))?;
            let ft = meta.file_type();
            if ft.is_symlink() {
                let target = fs::read_link(&entry).map_err(|e| OstreeError::Io(e.to_string()))?;
                let target_str = target.to_str().ok_or_else(|| OstreeError::InvalidLength {
                    field: "symlink target",
                    detail: format!("non-UTF-8 symlink target at {}", entry.display()),
                })?;
                let csum = part.add_symlink(target_str, 0, 0)?;
                shiraz_static_files.push(vec![name, hex_encode(&csum)]);
                shiraz_size += target_str.len() as u64;
            } else if ft.is_dir() {
                let (sub_tree, sub_meta, sub_bytes) =
                    ingest_directory(&entry, &mut part, dirmeta, None, &entry)?;
                shiraz_static_dirs.push(vec![name, hex_encode(&sub_tree), hex_encode(&sub_meta)]);
                shiraz_size += sub_bytes;
            } else if ft.is_file() {
                let raw = fs::read(&entry).map_err(|e| OstreeError::Io(e.to_string()))?;
                let perm = if (meta.permissions().mode() & 0o111) != 0 {
                    0o755
                } else {
                    0o644
                };
                let csum = part.add_file(S_IFREG | perm, &raw, 0, 0)?;
                shiraz_static_files.push(vec![name, hex_encode(&csum)]);
                shiraz_size += raw.len() as u64;
            }
        }

        let mut usr_share_other_dirs = Vec::new();
        let mut other_share_size = 0u64;
        for entry in sorted_entries(&files_dir.join("usr/share"))? {
            let name = match entry.file_name().and_then(|n| n.to_str()) {
                Some(n) => n.to_string(),
                None => continue,
            };
            if name == "shiraz" {
                continue;
            }
            let meta = fs::symlink_metadata(&entry).map_err(|e| OstreeError::Io(e.to_string()))?;
            if meta.file_type().is_dir() {
                let (sub_tree, sub_meta, sub_bytes) =
                    ingest_directory(&entry, &mut part, dirmeta, None, &entry)?;
                usr_share_other_dirs.push(vec![name, hex_encode(&sub_tree), hex_encode(&sub_meta)]);
                other_share_size += sub_bytes;
            }
        }

        let part_info = part.finish(compress)?;
        let installed_size =
            bin_size + usr_bin_size + usr_lib_size + usr_art_size + shiraz_size + other_share_size;

        let index = FlatpakBaseIndex {
            version: version.to_string(),
            architecture: architecture.to_string(),
            digitalis: false,
            runtime_branch: runtime_branch.to_string(),
            runtime_repo: runtime_repo.to_string(),
            dirmeta_0755_sha256: hex_encode(&dirmeta),
            installed_size,
            part0: FlatpakPart0Index {
                compressed_size: part_info.compressed_size,
                uncompressed_size: part_info.uncompressed_size,
                sha256: hex_encode(&part_info.sha256),
                objects_b64: base64_encode(&part_info.objects),
            },
            files_root: FlatpakFilesRootIndex {
                bin: FlatpakDirRef {
                    tree: hex_encode(&bin_tree),
                    meta: hex_encode(&bin_meta),
                },
                usr_bin: FlatpakDirRef {
                    tree: hex_encode(&usr_bin_tree),
                    meta: hex_encode(&usr_bin_meta),
                },
                usr_lib: FlatpakDirRef {
                    tree: hex_encode(&usr_lib_tree),
                    meta: hex_encode(&usr_lib_meta),
                },
                usr_art: FlatpakDirRef {
                    tree: hex_encode(&usr_art_tree),
                    meta: hex_encode(&usr_art_meta),
                },
                usr_share_shiraz_static_files: shiraz_static_files,
                usr_share_shiraz_static_dirs: shiraz_static_dirs,
                usr_share_other_dirs,
            },
        };
        encode_shirazfp(&index, &part_info.part_bytes)
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use fs_helpers::{build_flatpak_base_from_files_dir, build_flatpak_bundle_from_tree};
