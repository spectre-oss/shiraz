// SPDX-License-Identifier: GPL-3.0-only
//! Bounded ZIP archive reader and fast targeted EOCD/Central-Directory lookup (`wasm32`-safe).

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Seek, SeekFrom};

use flate2::read::DeflateDecoder;
use zip::ZipArchive;

use crate::error::{ApkError, Result};

pub const MAX_ENTRIES: usize = 100_000;
pub const MAX_TOTAL: u64 = 768 * 1024 * 1024;
pub const MAX_ENTRY: u64 = 128 * 1024 * 1024;
pub const MAX_NATIVE_ENTRY: u64 = 256 * 1024 * 1024;
pub const MAX_ASSET_ENTRY: u64 = 384 * 1024 * 1024;

const MAX_TAIL_WINDOW: usize = 22 + 65_535;
const MAX_CD_READ: u64 = 64 * 1024 * 1024;

/// Check whether a ZIP entry path is safe (no leading `/`, no `..` POSIX segment, no `\`, no `\0`).
pub fn is_safe_entry_name(name: &str) -> bool {
    !name.starts_with('/')
        && !name.contains('\\')
        && !name.contains('\0')
        && !name.split('/').any(|part| part == "..")
}

/// Match `^lib/[^/]+/[^/]+\.so$`.
pub fn is_native_so_path(name: &str) -> bool {
    let mut parts = name.split('/');
    let Some(p0) = parts.next() else {
        return false;
    };
    let Some(p1) = parts.next() else {
        return false;
    };
    let Some(p2) = parts.next() else {
        return false;
    };
    if parts.next().is_some() {
        return false;
    }
    p0 == "lib" && !p1.is_empty() && p2.len() > 3 && p2.ends_with(".so")
}

/// Compute per-entry uncompressed size limit matching `src/shiraz/apk.py:173-175`.
pub fn entry_limit(name: &str) -> u64 {
    if is_native_so_path(name) {
        MAX_NATIVE_ENTRY
    } else if name.starts_with("assets/") {
        MAX_ASSET_ENTRY
    } else {
        MAX_ENTRY
    }
}

/// Metadata for a validated entry in a bounded ZIP archive.
#[derive(Debug, Clone)]
pub struct ZipEntryMeta {
    pub name: String,
    pub index: usize,
    pub size: u64,
    pub limit: u64,
}

/// Bounded ZIP reader enforcing entry count, total size, per-entry limits, path safety,
/// duplicate rejection, encryption rejection, and decompression read caps.
pub struct BoundedZip<R: Read + Seek> {
    archive: ZipArchive<R>,
    entries: Vec<ZipEntryMeta>,
    by_name: BTreeMap<String, usize>,
}

/// Large multi-ABI packages may exceed the ordinary expanded size budget.
/// Keep small archives at the original limit and cap all packages at 1.25 GiB.
/// This does not change individual entry limits or explicit caller budgets.
pub(crate) fn apk_budget(file_bytes: u64) -> u64 {
    file_bytes
        .saturating_mul(3)
        .clamp(MAX_TOTAL, 1280 * 1024 * 1024)
}

impl<R: Read + Seek> BoundedZip<R> {
    /// Open and validate a ZIP archive with default Shiraz limits.
    pub fn open(mut reader: R, require_manifest: bool) -> Result<Self> {
        let budget = apk_budget(reader.seek(SeekFrom::End(0))?);
        Self::open_with_limits(
            reader,
            require_manifest,
            budget,
            MAX_ENTRY,
            MAX_NATIVE_ENTRY,
            MAX_ASSET_ENTRY,
        )
    }

    /// Open and validate a ZIP archive with explicit limits (useful for testing).
    pub fn open_with_limits(
        mut reader: R,
        require_manifest: bool,
        max_total: u64,
        max_entry: u64,
        max_native_entry: u64,
        max_asset_entry: u64,
    ) -> Result<Self> {
        let (raw_count, raw_cd_start) = preflight_central_directory(
            &mut reader,
            require_manifest,
            max_total,
            max_entry,
            max_native_entry,
            max_asset_entry,
        )?;
        reader.seek(SeekFrom::Start(0))?;
        let mut archive = ZipArchive::new(reader)
            .map_err(|_| ApkError::Format("not an APK/ZIP archive".to_owned()))?;
        if archive.len() != raw_count || archive.central_directory_start() != raw_cd_start {
            return Err(ApkError::Format("not an APK/ZIP archive".to_owned()));
        }
        let count = archive.len();
        if count > MAX_ENTRIES {
            return Err(ApkError::Format(
                "archive exceeds processing limits".to_owned(),
            ));
        }

        let mut total: u64 = 0;
        let mut entries = Vec::with_capacity(count);
        let mut by_name = BTreeMap::new();
        let mut seen = HashSet::with_capacity(count);

        for idx in 0..count {
            let file = archive
                .by_index_raw(idx)
                .map_err(|_| ApkError::Format("not an APK/ZIP archive".to_owned()))?;
            let name = file.name().to_owned();
            if !is_safe_entry_name(&name) || !seen.insert(name.clone()) {
                return Err(ApkError::Format(
                    "duplicate or unsafe archive entry".to_owned(),
                ));
            }
            let limit = if is_native_so_path(&name) {
                max_native_entry
            } else if name.starts_with("assets/") {
                max_asset_entry
            } else {
                max_entry
            };
            let size = file.size();
            if file.encrypted() || size > limit {
                return Err(ApkError::Format(
                    "encrypted or oversized archive entry".to_owned(),
                ));
            }
            total = total
                .checked_add(size)
                .ok_or_else(|| ApkError::Format("archive exceeds processing limits".to_owned()))?;
            if total > max_total {
                return Err(ApkError::Format(
                    "archive exceeds processing limits".to_owned(),
                ));
            }
            let meta_idx = entries.len();
            by_name.insert(name.clone(), meta_idx);
            entries.push(ZipEntryMeta {
                name,
                index: idx,
                size,
                limit,
            });
        }

        if require_manifest && !by_name.contains_key("AndroidManifest.xml") {
            return Err(ApkError::Format(
                "APK has no AndroidManifest.xml".to_owned(),
            ));
        }

        Ok(Self {
            archive,
            entries,
            by_name,
        })
    }

    pub fn entries(&self) -> &[ZipEntryMeta] {
        &self.entries
    }

    pub fn contains(&self, name: &str) -> bool {
        self.by_name.contains_key(name)
    }

    pub fn entry(&self, name: &str) -> Option<&ZipEntryMeta> {
        self.by_name.get(name).map(|&idx| &self.entries[idx])
    }

    /// Read an entry's full decompressed contents, enforcing both header and actual stream caps.
    pub fn read_entry(&mut self, name: &str, custom_limit: Option<u64>) -> Result<Vec<u8>> {
        let meta = self
            .by_name
            .get(name)
            .map(|&idx| self.entries[idx].clone())
            .ok_or_else(|| ApkError::Format(format!("APK is missing {name}")))?;
        let effective_limit = custom_limit.map_or(meta.limit, |lim| lim.min(meta.limit));
        if meta.size > effective_limit {
            return Err(ApkError::Format(format!("{name} exceeds size limit")));
        }
        self.read_by_meta(&meta, effective_limit)
    }

    /// Read an entry by index metadata, enforcing `limit` on actual decompressed bytes.
    pub fn read_by_meta(&mut self, meta: &ZipEntryMeta, limit: u64) -> Result<Vec<u8>> {
        let mut file = self
            .archive
            .by_index(meta.index)
            .map_err(|e| ApkError::Zip(format!("failed to open {}: {e}", meta.name)))?;
        let cap = limit.saturating_add(1);
        let mut out = Vec::with_capacity(usize::try_from(meta.size.min(limit)).unwrap_or(0));
        (&mut file)
            .take(cap)
            .read_to_end(&mut out)
            .map_err(|e| ApkError::Format(format!("failed to read {}: {e}", meta.name)))?;
        if out.len() as u64 > limit {
            return Err(ApkError::Format(format!(
                "{} exceeds size limit",
                meta.name
            )));
        }
        Ok(out)
    }
}

/// Entry descriptor parsed directly from a ZIP Central Directory header.
#[derive(Debug, Clone, Copy)]
pub struct TargetedEntry {
    pub flags: u16,
    pub method: u16,
    pub crc32: u32,
    pub comp_size: u64,
    pub uncomp_size: u64,
    pub local_header_offset: u64,
}

/// Result of targeted Central Directory scan for specific entry names.
pub enum TargetedScan {
    Found {
        cd_offset: u64,
        entries: Vec<Option<TargetedEntry>>,
    },
    /// Zip64 or multi-disk archive; caller should fall back to `BoundedZip`.
    NeedsFallback,
}

/// Payload read from a `TargetedEntry`.
pub enum TargetedPayload {
    Stored { offset: u64, size: u64 },
    Bytes(Vec<u8>),
}

#[inline]
fn le_u16(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

#[inline]
fn le_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

#[inline]
fn le_u64(buf: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        buf[off],
        buf[off + 1],
        buf[off + 2],
        buf[off + 3],
        buf[off + 4],
        buf[off + 5],
        buf[off + 6],
        buf[off + 7],
    ])
}

const CP437_HIGH: [char; 128] = [
    '\u{00c7}', '\u{00fc}', '\u{00e9}', '\u{00e2}', '\u{00e4}', '\u{00e0}', '\u{00e5}', '\u{00e7}',
    '\u{00ea}', '\u{00eb}', '\u{00e8}', '\u{00ef}', '\u{00ee}', '\u{00ec}', '\u{00c4}', '\u{00c5}',
    '\u{00c9}', '\u{00e6}', '\u{00c6}', '\u{00f4}', '\u{00f6}', '\u{00f2}', '\u{00fb}', '\u{00f9}',
    '\u{00ff}', '\u{00d6}', '\u{00dc}', '\u{00a2}', '\u{00a3}', '\u{00a5}', '\u{20a7}', '\u{0192}',
    '\u{00e1}', '\u{00ed}', '\u{00f3}', '\u{00fa}', '\u{00f1}', '\u{00d1}', '\u{00aa}', '\u{00ba}',
    '\u{00bf}', '\u{2310}', '\u{00ac}', '\u{00bd}', '\u{00bc}', '\u{00a1}', '\u{00ab}', '\u{00bb}',
    '\u{2591}', '\u{2592}', '\u{2593}', '\u{2502}', '\u{2524}', '\u{2561}', '\u{2562}', '\u{2556}',
    '\u{2555}', '\u{2563}', '\u{2551}', '\u{2557}', '\u{255d}', '\u{255c}', '\u{255b}', '\u{2510}',
    '\u{2514}', '\u{2534}', '\u{252c}', '\u{251c}', '\u{2500}', '\u{253c}', '\u{255e}', '\u{255f}',
    '\u{255a}', '\u{2554}', '\u{2569}', '\u{2566}', '\u{2560}', '\u{2550}', '\u{256c}', '\u{2567}',
    '\u{2568}', '\u{2564}', '\u{2565}', '\u{2559}', '\u{2558}', '\u{2552}', '\u{2553}', '\u{256b}',
    '\u{256a}', '\u{2518}', '\u{250c}', '\u{2588}', '\u{2584}', '\u{258c}', '\u{2590}', '\u{2580}',
    '\u{03b1}', '\u{00df}', '\u{0393}', '\u{03c0}', '\u{03a3}', '\u{03c3}', '\u{00b5}', '\u{03c4}',
    '\u{03a6}', '\u{0398}', '\u{03a9}', '\u{03b4}', '\u{221e}', '\u{03c6}', '\u{03b5}', '\u{2229}',
    '\u{2261}', '\u{00b1}', '\u{2265}', '\u{2264}', '\u{2320}', '\u{2321}', '\u{00f7}', '\u{2248}',
    '\u{00b0}', '\u{2219}', '\u{00b7}', '\u{221a}', '\u{207f}', '\u{00b2}', '\u{25a0}', '\u{00a0}',
];

fn decode_cd_name(name_bytes: &[u8], flags: u16) -> String {
    if name_bytes.iter().all(|&b| b < 0x80)
        && let Ok(ascii) = std::str::from_utf8(name_bytes)
    {
        return ascii.to_owned();
    }
    if flags & (1 << 11) != 0 {
        String::from_utf8_lossy(name_bytes).into_owned()
    } else {
        name_bytes
            .iter()
            .map(|&b| {
                if b < 0x80 {
                    char::from(b)
                } else {
                    CP437_HIGH[usize::from(b - 0x80)]
                }
            })
            .collect()
    }
}

fn parse_cd_extra_fields(
    name_bytes: &[u8],
    extra: &[u8],
    uncomp_size: &mut u64,
    comp_size: &mut u64,
    local_header_offset: &mut u64,
) -> Result<Option<String>> {
    let mut pos = 0usize;
    let mut current_raw: Cow<'_, [u8]> = Cow::Borrowed(name_bytes);
    let mut override_name: Option<String> = None;

    while pos < extra.len() {
        let header_end = pos
            .checked_add(4)
            .ok_or_else(|| ApkError::Format("not an APK/ZIP archive".to_owned()))?;
        if header_end > extra.len() {
            return Err(ApkError::Format("not an APK/ZIP archive".to_owned()));
        }
        let tag = le_u16(extra, pos);
        let len = usize::from(le_u16(extra, pos + 2));
        let data_end = header_end
            .checked_add(len)
            .ok_or_else(|| ApkError::Format("not an APK/ZIP archive".to_owned()))?;
        if data_end > extra.len() {
            return Err(ApkError::Format("not an APK/ZIP archive".to_owned()));
        }
        let data = &extra[header_end..data_end];
        match tag {
            0x0001 => {
                let mut cursor = 0usize;
                if len >= 24 || *uncomp_size == 0xFFFF_FFFF {
                    if cursor + 8 > data.len() {
                        return Err(ApkError::Format("not an APK/ZIP archive".to_owned()));
                    }
                    *uncomp_size = le_u64(data, cursor);
                    cursor += 8;
                }
                if len >= 24 || *comp_size == 0xFFFF_FFFF {
                    if cursor + 8 > data.len() {
                        return Err(ApkError::Format("not an APK/ZIP archive".to_owned()));
                    }
                    *comp_size = le_u64(data, cursor);
                    cursor += 8;
                }
                if len >= 24 || *local_header_offset == 0xFFFF_FFFF {
                    if cursor + 8 > data.len() {
                        return Err(ApkError::Format("not an APK/ZIP archive".to_owned()));
                    }
                    *local_header_offset = le_u64(data, cursor);
                }
            }
            0x7075 => {
                if data.len() < 5 {
                    return Err(ApkError::Format("not an APK/ZIP archive".to_owned()));
                }
                let expected_crc = le_u32(data, 1);
                if crc32fast::hash(&current_raw) != expected_crc {
                    return Err(ApkError::Format("not an APK/ZIP archive".to_owned()));
                }
                let raw_utf8 = &data[5..];
                let decoded = std::str::from_utf8(raw_utf8)
                    .map_err(|_| ApkError::Format("not an APK/ZIP archive".to_owned()))?
                    .to_owned();
                current_raw = Cow::Owned(raw_utf8.to_vec());
                override_name = Some(decoded);
            }
            _ => {}
        }
        pos = data_end;
    }

    Ok(override_name)
}

fn find_eocd64_offset<R: Read + Seek>(
    reader: &mut R,
    eocd64_rel_offset: u64,
    locator64_offset: u64,
    loc_cd_disk: u32,
) -> Result<Option<(u64, [u8; 56])>> {
    let check_at = |reader: &mut R, cand: u64| -> Result<Option<[u8; 56]>> {
        if cand
            .checked_add(56)
            .is_none_or(|end| end > locator64_offset)
        {
            return Ok(None);
        }
        reader.seek(SeekFrom::Start(cand))?;
        let mut hdr = [0u8; 56];
        reader.read_exact(&mut hdr)?;
        if &hdr[0..4] != b"PK\x06\x06" {
            return Ok(None);
        }
        let record_size = le_u64(&hdr, 4);
        let cd_disk = le_u32(&hdr, 20);
        if record_size < 44
            || record_size.checked_add(12) != Some(locator64_offset - cand)
            || cd_disk != loc_cd_disk
        {
            return Ok(None);
        }
        Ok(Some(hdr))
    };

    if let Some(hdr) = check_at(reader, eocd64_rel_offset)? {
        return Ok(Some((eocd64_rel_offset, hdr)));
    }
    if let Some(typical) = locator64_offset.checked_sub(56)
        && typical >= eocd64_rel_offset
        && let Some(hdr) = check_at(reader, typical)?
    {
        return Ok(Some((typical, hdr)));
    }

    // Bounded forward scan in case prepended bytes shifted the archive and extensible data exists.
    let scan_span = locator64_offset.saturating_sub(eocd64_rel_offset);
    if scan_span > MAX_CD_READ {
        return Ok(None);
    }
    let mut offset = eocd64_rel_offset;
    let mut buf = vec![0u8; 64 * 1024];
    while offset + 56 <= locator64_offset {
        let to_read =
            usize::try_from((locator64_offset - offset).min(buf.len() as u64)).unwrap_or(buf.len());
        reader.seek(SeekFrom::Start(offset))?;
        reader.read_exact(&mut buf[..to_read])?;
        for rel in 0..=to_read.saturating_sub(4) {
            if &buf[rel..rel + 4] == b"PK\x06\x06" {
                let cand = offset + rel as u64;
                if let Some(hdr) = check_at(reader, cand)? {
                    return Ok(Some((cand, hdr)));
                }
            }
        }
        if to_read < buf.len() {
            break;
        }
        offset += (to_read - 3) as u64;
    }
    Ok(None)
}

fn preflight_central_directory<R: Read + Seek>(
    reader: &mut R,
    require_manifest: bool,
    max_total: u64,
    max_entry: u64,
    max_native_entry: u64,
    max_asset_entry: u64,
) -> Result<(usize, u64)> {
    let file_len = reader.seek(SeekFrom::End(0))?;
    if file_len < 22 {
        return Err(ApkError::Format("not an APK/ZIP archive".to_owned()));
    }
    let tail_len = usize::try_from(file_len.min(MAX_TAIL_WINDOW as u64)).unwrap_or(MAX_TAIL_WINDOW);
    let tail_start = file_len - tail_len as u64;
    reader.seek(SeekFrom::Start(tail_start))?;
    let mut tail = vec![0u8; tail_len];
    reader.read_exact(&mut tail)?;

    let mut last_err: Option<ApkError> = None;
    let mut i = tail.len() - 22;
    loop {
        if &tail[i..i + 4] == b"PK\x05\x06" {
            let comment_len = usize::from(le_u16(&tail, i + 20));
            if i + 22 + comment_len <= tail.len() {
                let eocd = &tail[i..];
                let eocd_file_offset = tail_start + i as u64;
                let disk_num32 = u32::from(le_u16(eocd, 4));
                let cd_disk32 = u32::from(le_u16(eocd, 6));
                let disk_entries32 = u64::from(le_u16(eocd, 8));
                let total_entries32 = u64::from(le_u16(eocd, 10));
                let cd_size32 = u64::from(le_u32(eocd, 12));
                let cd_offset32 = u64::from(le_u32(eocd, 16));

                struct CdMeta {
                    is_zip64: bool,
                    disk_num: u32,
                    cd_disk: u32,
                    disk_entries: u64,
                    total_entries: u64,
                    cd_size: u64,
                    rel_cd_offset: u64,
                    archive_offset: u64,
                    cd_limit_end: u64,
                }

                let mut zip64_parsed: Option<CdMeta> = None;
                if (total_entries32 == 0xFFFF
                    || cd_size32 == 0xFFFF_FFFF
                    || cd_offset32 == 0xFFFF_FFFF)
                    && eocd_file_offset >= 20
                {
                    let locator64_offset = eocd_file_offset - 20;
                    reader.seek(SeekFrom::Start(locator64_offset))?;
                    let mut loc = [0u8; 20];
                    reader.read_exact(&mut loc)?;
                    if &loc[0..4] == b"PK\x06\x07" {
                        let loc_cd_disk = le_u32(&loc, 4);
                        let eocd64_rel_offset = le_u64(&loc, 8);
                        let total_disks = le_u32(&loc, 16);
                        if total_disks > 1 {
                            last_err = Some(ApkError::Format("not an APK/ZIP archive".to_owned()));
                            if i == 0 {
                                break;
                            }
                            i -= 1;
                            continue;
                        }
                        if eocd64_rel_offset < locator64_offset
                            && let Some((eocd64_file_offset, hdr)) = find_eocd64_offset(
                                reader,
                                eocd64_rel_offset,
                                locator64_offset,
                                loc_cd_disk,
                            )?
                        {
                            zip64_parsed = Some(CdMeta {
                                is_zip64: true,
                                disk_num: le_u32(&hdr, 16),
                                cd_disk: le_u32(&hdr, 20),
                                disk_entries: le_u64(&hdr, 24),
                                total_entries: le_u64(&hdr, 32),
                                cd_size: le_u64(&hdr, 40),
                                rel_cd_offset: le_u64(&hdr, 48),
                                archive_offset: eocd64_file_offset - eocd64_rel_offset,
                                cd_limit_end: eocd64_file_offset,
                            });
                        }
                    }
                }

                let CdMeta {
                    is_zip64,
                    disk_num,
                    cd_disk,
                    disk_entries,
                    total_entries,
                    cd_size,
                    rel_cd_offset,
                    archive_offset,
                    cd_limit_end,
                } = zip64_parsed.unwrap_or(CdMeta {
                    is_zip64: false,
                    disk_num: disk_num32,
                    cd_disk: cd_disk32,
                    disk_entries: disk_entries32,
                    total_entries: total_entries32,
                    cd_size: cd_size32,
                    rel_cd_offset: cd_offset32,
                    archive_offset: 0,
                    cd_limit_end: eocd_file_offset,
                });

                if disk_num != 0 || cd_disk != 0 || disk_entries != total_entries {
                    last_err = Some(ApkError::Format("not an APK/ZIP archive".to_owned()));
                } else if total_entries > MAX_ENTRIES as u64 || cd_size > MAX_CD_READ {
                    last_err = Some(ApkError::Format(
                        "archive exceeds processing limits".to_owned(),
                    ));
                } else {
                    let count = usize::try_from(total_entries).map_err(|_| {
                        ApkError::Format("archive exceeds processing limits".to_owned())
                    })?;
                    let cd_len = usize::try_from(cd_size).map_err(|_| {
                        ApkError::Format("archive exceeds processing limits".to_owned())
                    })?;

                    let actual_cd_offset = if is_zip64 {
                        rel_cd_offset
                            .checked_add(archive_offset)
                            .ok_or_else(|| ApkError::Format("not an APK/ZIP archive".to_owned()))?
                    } else if count == 0 {
                        rel_cd_offset.saturating_add(eocd_file_offset.saturating_sub(rel_cd_offset))
                    } else {
                        let direct_ok = rel_cd_offset
                            .checked_add(cd_size)
                            .is_some_and(|end| end <= cd_limit_end)
                            && {
                                reader.seek(SeekFrom::Start(rel_cd_offset))?;
                                let mut sig = [0u8; 4];
                                reader.read_exact(&mut sig).is_ok() && &sig == b"PK\x01\x02"
                            };
                        if direct_ok {
                            rel_cd_offset
                        } else if let Some(shifted) = cd_limit_end.checked_sub(cd_size)
                            && shifted >= rel_cd_offset
                        {
                            shifted
                        } else {
                            u64::MAX
                        }
                    };

                    let valid_range = actual_cd_offset != u64::MAX
                        && actual_cd_offset
                            .checked_add(cd_size)
                            .is_some_and(|end| end <= cd_limit_end);
                    if !valid_range {
                        last_err = Some(ApkError::Format("not an APK/ZIP archive".to_owned()));
                    } else {
                        let mut cd = vec![0u8; cd_len];
                        if cd_len > 0 {
                            reader.seek(SeekFrom::Start(actual_cd_offset))?;
                            reader.read_exact(&mut cd)?;
                        }
                        if count > 0 && (cd.len() < 4 || &cd[0..4] != b"PK\x01\x02") {
                            last_err = Some(ApkError::Format("not an APK/ZIP archive".to_owned()));
                        } else {
                            let mut pos = 0usize;
                            let mut total: u64 = 0;
                            let mut seen = HashSet::with_capacity(count);
                            for _ in 0..count {
                                if pos + 46 > cd.len() || &cd[pos..pos + 4] != b"PK\x01\x02" {
                                    return Err(ApkError::Format(
                                        "not an APK/ZIP archive".to_owned(),
                                    ));
                                }
                                let flags = le_u16(&cd, pos + 8);
                                let mut comp_size = u64::from(le_u32(&cd, pos + 20));
                                let mut uncomp_size = u64::from(le_u32(&cd, pos + 24));
                                let name_len = usize::from(le_u16(&cd, pos + 28));
                                let extra_len = usize::from(le_u16(&cd, pos + 30));
                                let comment_len = usize::from(le_u16(&cd, pos + 32));
                                let mut local_header_offset = u64::from(le_u32(&cd, pos + 42));

                                let name_start = pos + 46;
                                let name_end =
                                    name_start.checked_add(name_len).ok_or_else(|| {
                                        ApkError::Format("not an APK/ZIP archive".to_owned())
                                    })?;
                                let extra_end =
                                    name_end.checked_add(extra_len).ok_or_else(|| {
                                        ApkError::Format("not an APK/ZIP archive".to_owned())
                                    })?;
                                let next_pos =
                                    extra_end.checked_add(comment_len).ok_or_else(|| {
                                        ApkError::Format("not an APK/ZIP archive".to_owned())
                                    })?;
                                if next_pos > cd.len() {
                                    return Err(ApkError::Format(
                                        "not an APK/ZIP archive".to_owned(),
                                    ));
                                }

                                let name_bytes = &cd[name_start..name_end];
                                let extra_bytes = &cd[name_end..extra_end];
                                let override_name = parse_cd_extra_fields(
                                    name_bytes,
                                    extra_bytes,
                                    &mut uncomp_size,
                                    &mut comp_size,
                                    &mut local_header_offset,
                                )?;
                                let name = override_name
                                    .unwrap_or_else(|| decode_cd_name(name_bytes, flags));

                                if !is_safe_entry_name(&name) || !seen.insert(name.clone()) {
                                    return Err(ApkError::Format(
                                        "duplicate or unsafe archive entry".to_owned(),
                                    ));
                                }
                                let limit = if is_native_so_path(&name) {
                                    max_native_entry
                                } else if name.starts_with("assets/") {
                                    max_asset_entry
                                } else {
                                    max_entry
                                };
                                if flags & 1 != 0 || uncomp_size > limit {
                                    return Err(ApkError::Format(
                                        "encrypted or oversized archive entry".to_owned(),
                                    ));
                                }
                                total = total.checked_add(uncomp_size).ok_or_else(|| {
                                    ApkError::Format("archive exceeds processing limits".to_owned())
                                })?;
                                if total > max_total {
                                    return Err(ApkError::Format(
                                        "archive exceeds processing limits".to_owned(),
                                    ));
                                }
                                pos = next_pos;
                            }
                            if pos != cd.len() {
                                return Err(ApkError::Format("not an APK/ZIP archive".to_owned()));
                            }
                            if require_manifest && !seen.contains("AndroidManifest.xml") {
                                return Err(ApkError::Format(
                                    "APK has no AndroidManifest.xml".to_owned(),
                                ));
                            }
                            return Ok((count, actual_cd_offset));
                        }
                    }
                }
            }
        }
        if i == 0 {
            break;
        }
        i -= 1;
    }

    Err(last_err.unwrap_or_else(|| ApkError::Format("not an APK/ZIP archive".to_owned())))
}

/// Scan EOCD + Central Directory directly for `targets`, allocating zero per-entry `String`s.
pub fn find_target_entries<R: Read + Seek>(
    reader: &mut R,
    targets: &[(&[u8], u64)],
) -> Result<TargetedScan> {
    let file_len = reader.seek(SeekFrom::End(0))?;
    if file_len < 22 {
        return Err(ApkError::Format("not an APK/ZIP archive".to_owned()));
    }
    let tail_len = usize::try_from(file_len.min(MAX_TAIL_WINDOW as u64)).unwrap_or(MAX_TAIL_WINDOW);
    let tail_start = file_len - tail_len as u64;
    reader.seek(SeekFrom::Start(tail_start))?;
    let mut tail = vec![0u8; tail_len];
    reader.read_exact(&mut tail)?;

    let mut last_err: Option<ApkError> = None;
    let mut i = tail.len() - 22;
    loop {
        if &tail[i..i + 4] == b"PK\x05\x06" {
            let comment_len = usize::from(le_u16(&tail, i + 20));
            if i + 22 + comment_len <= tail.len() {
                let eocd = &tail[i..];
                let eocd_file_offset = tail_start + i as u64;
                let disk_num = le_u16(eocd, 4);
                let cd_disk = le_u16(eocd, 6);
                let disk_entries = le_u16(eocd, 8);
                let total_entries = le_u16(eocd, 10);
                let cd_size = u64::from(le_u32(eocd, 12));
                let cd_offset = u64::from(le_u32(eocd, 16));

                if disk_num != 0
                    || cd_disk != 0
                    || disk_entries != total_entries
                    || total_entries == 0xFFFF
                    || cd_size == 0xFFFF_FFFF
                    || cd_offset == 0xFFFF_FFFF
                {
                    return Ok(TargetedScan::NeedsFallback);
                }
                if cd_size > MAX_CD_READ {
                    last_err = Some(ApkError::Format(
                        "archive exceeds processing limits".to_owned(),
                    ));
                } else {
                    let cd_len = usize::try_from(cd_size).map_err(|_| {
                        ApkError::Format("archive exceeds processing limits".to_owned())
                    })?;
                    let mut buf = vec![0u8; cd_len];
                    let mut matched_cd: Option<(u64, u64)> = None;

                    // Fast path: normal unshifted archive (zero extra I/O).
                    if cd_offset
                        .checked_add(cd_size)
                        .is_some_and(|end| end <= eocd_file_offset)
                    {
                        if cd_len > 0 {
                            reader.seek(SeekFrom::Start(cd_offset))?;
                            reader.read_exact(&mut buf)?;
                        }
                        if total_entries == 0 || (buf.len() >= 4 && &buf[0..4] == b"PK\x01\x02") {
                            matched_cd = Some((cd_offset, 0));
                        }
                    }

                    // Prepended stub path (archive_offset > 0), matching preflight_central_directory.
                    if matched_cd.is_none()
                        && let Some(actual_cd_offset) = eocd_file_offset.checked_sub(cd_size)
                        && actual_cd_offset >= cd_offset
                    {
                        let archive_offset = actual_cd_offset - cd_offset;
                        if cd_len > 0 {
                            reader.seek(SeekFrom::Start(actual_cd_offset))?;
                            reader.read_exact(&mut buf)?;
                        }
                        if total_entries == 0 || (buf.len() >= 4 && &buf[0..4] == b"PK\x01\x02") {
                            matched_cd = Some((actual_cd_offset, archive_offset));
                        }
                    }

                    if let Some((actual_cd_offset, archive_offset)) = matched_cd {
                        let cd = buf;
                        let mut found: Vec<Option<TargetedEntry>> = vec![None; targets.len()];
                        let mut pos = 0usize;
                        for _ in 0..total_entries {
                            if pos + 46 > cd.len() || &cd[pos..pos + 4] != b"PK\x01\x02" {
                                return Err(ApkError::Format("not an APK/ZIP archive".to_owned()));
                            }
                            let flags = le_u16(&cd, pos + 8);
                            let method = le_u16(&cd, pos + 10);
                            let crc32 = le_u32(&cd, pos + 16);
                            let comp_size = u64::from(le_u32(&cd, pos + 20));
                            let uncomp_size = u64::from(le_u32(&cd, pos + 24));
                            let name_len = usize::from(le_u16(&cd, pos + 28));
                            let extra_len = usize::from(le_u16(&cd, pos + 30));
                            let comment_len = usize::from(le_u16(&cd, pos + 32));
                            let local_header_offset = u64::from(le_u32(&cd, pos + 42));

                            let name_start = pos + 46;
                            let name_end = name_start.checked_add(name_len).ok_or_else(|| {
                                ApkError::Format("not an APK/ZIP archive".to_owned())
                            })?;
                            let extra_end = name_end.checked_add(extra_len).ok_or_else(|| {
                                ApkError::Format("not an APK/ZIP archive".to_owned())
                            })?;
                            let next_pos = extra_end.checked_add(comment_len).ok_or_else(|| {
                                ApkError::Format("not an APK/ZIP archive".to_owned())
                            })?;
                            if next_pos > cd.len() {
                                return Err(ApkError::Format("not an APK/ZIP archive".to_owned()));
                            }

                            let name_bytes = &cd[name_start..name_end];
                            let mut effective_name = name_bytes;
                            if extra_len >= 9 {
                                let extra = &cd[name_end..extra_end];
                                let mut epos = 0usize;
                                let mut current_raw = name_bytes;
                                while epos < extra.len() {
                                    let hdr_end = epos.checked_add(4).ok_or_else(|| {
                                        ApkError::Format("not an APK/ZIP archive".to_owned())
                                    })?;
                                    if hdr_end > extra.len() {
                                        return Err(ApkError::Format(
                                            "not an APK/ZIP archive".to_owned(),
                                        ));
                                    }
                                    let tag = le_u16(extra, epos);
                                    let len = usize::from(le_u16(extra, epos + 2));
                                    let data_end = hdr_end.checked_add(len).ok_or_else(|| {
                                        ApkError::Format("not an APK/ZIP archive".to_owned())
                                    })?;
                                    if data_end > extra.len() {
                                        return Err(ApkError::Format(
                                            "not an APK/ZIP archive".to_owned(),
                                        ));
                                    }
                                    if tag == 0x7075 {
                                        let data = &extra[hdr_end..data_end];
                                        if data.len() < 5 {
                                            return Err(ApkError::Format(
                                                "not an APK/ZIP archive".to_owned(),
                                            ));
                                        }
                                        let expected_crc = le_u32(data, 1);
                                        if crc32fast::hash(current_raw) != expected_crc {
                                            return Err(ApkError::Format(
                                                "not an APK/ZIP archive".to_owned(),
                                            ));
                                        }
                                        let raw_utf8 = &data[5..];
                                        if std::str::from_utf8(raw_utf8).is_err() {
                                            return Err(ApkError::Format(
                                                "not an APK/ZIP archive".to_owned(),
                                            ));
                                        }
                                        current_raw = raw_utf8;
                                        effective_name = raw_utf8;
                                    }
                                    epos = data_end;
                                }
                            }

                            if effective_name.starts_with(b"/")
                                || effective_name.contains(&b'\\')
                                || effective_name.contains(&0)
                                || effective_name.split(|&b| b == b'/').any(|seg| seg == b"..")
                            {
                                return Err(ApkError::Format(
                                    "duplicate or unsafe archive entry".to_owned(),
                                ));
                            }

                            for (idx, &(target_name, target_limit)) in targets.iter().enumerate() {
                                if effective_name == target_name {
                                    if found[idx].is_some() {
                                        return Err(ApkError::Format(
                                            "duplicate or unsafe archive entry".to_owned(),
                                        ));
                                    }
                                    if flags & 1 != 0 {
                                        return Err(ApkError::Format(
                                            "encrypted or oversized archive entry".to_owned(),
                                        ));
                                    }
                                    if comp_size == 0xFFFF_FFFF
                                        || uncomp_size == 0xFFFF_FFFF
                                        || local_header_offset == 0xFFFF_FFFF
                                    {
                                        return Ok(TargetedScan::NeedsFallback);
                                    }
                                    if uncomp_size > target_limit {
                                        return Err(ApkError::Format(
                                            "encrypted or oversized archive entry".to_owned(),
                                        ));
                                    }
                                    let abs_lfh_offset = local_header_offset
                                        .checked_add(archive_offset)
                                        .ok_or_else(|| {
                                            ApkError::Format("not an APK/ZIP archive".to_owned())
                                        })?;
                                    found[idx] = Some(TargetedEntry {
                                        flags,
                                        method,
                                        crc32,
                                        comp_size,
                                        uncomp_size,
                                        local_header_offset: abs_lfh_offset,
                                    });
                                }
                            }
                            pos = next_pos;
                        }
                        if pos != cd.len() {
                            return Err(ApkError::Format("not an APK/ZIP archive".to_owned()));
                        }

                        return Ok(TargetedScan::Found {
                            cd_offset: actual_cd_offset,
                            entries: found,
                        });
                    }
                    last_err = Some(ApkError::Format("not an APK/ZIP archive".to_owned()));
                }
            }
        }
        if i == 0 {
            break;
        }
        i -= 1;
    }

    Err(last_err.unwrap_or_else(|| ApkError::Format("not an APK/ZIP archive".to_owned())))
}

/// Open a targeted entry payload (returning zero-copy offset+size for STORED, or inflated bytes).
pub fn read_targeted_entry<R: Read + Seek>(
    reader: &mut R,
    entry: &TargetedEntry,
    cd_offset: u64,
    limit: u64,
    name: &str,
) -> Result<TargetedPayload> {
    if entry.flags & 1 != 0 {
        return Err(ApkError::Format(
            "encrypted or oversized archive entry".to_owned(),
        ));
    }
    if entry.uncomp_size > limit {
        return Err(ApkError::Format(format!("{name} exceeds size limit")));
    }
    let lfh_end = entry
        .local_header_offset
        .checked_add(30)
        .ok_or_else(|| ApkError::Format("not an APK/ZIP archive".to_owned()))?;
    if lfh_end > cd_offset {
        return Err(ApkError::Format("not an APK/ZIP archive".to_owned()));
    }
    reader.seek(SeekFrom::Start(entry.local_header_offset))?;
    let mut lfh = [0u8; 30];
    reader.read_exact(&mut lfh)?;
    if &lfh[0..4] != b"PK\x03\x04" {
        return Err(ApkError::Format("not an APK/ZIP archive".to_owned()));
    }
    let lfh_name_len = u64::from(le_u16(&lfh, 26));
    let lfh_extra_len = u64::from(le_u16(&lfh, 28));
    let data_offset = entry
        .local_header_offset
        .checked_add(30)
        .and_then(|v| v.checked_add(lfh_name_len))
        .and_then(|v| v.checked_add(lfh_extra_len))
        .ok_or_else(|| ApkError::Format("not an APK/ZIP archive".to_owned()))?;
    let data_end = data_offset
        .checked_add(entry.comp_size)
        .ok_or_else(|| ApkError::Format("not an APK/ZIP archive".to_owned()))?;
    if data_end > cd_offset {
        return Err(ApkError::Format("not an APK/ZIP archive".to_owned()));
    }

    match entry.method {
        0 => {
            if entry.comp_size != entry.uncomp_size {
                return Err(ApkError::Format(format!(
                    "corrupt stored entry {name} size mismatch"
                )));
            }
            Ok(TargetedPayload::Stored {
                offset: data_offset,
                size: entry.uncomp_size,
            })
        }
        8 => {
            reader.seek(SeekFrom::Start(data_offset))?;
            let compressed = reader.take(entry.comp_size);
            let mut decoder = DeflateDecoder::new(compressed).take(limit.saturating_add(1));
            let mut out =
                Vec::with_capacity(usize::try_from(entry.uncomp_size.min(limit)).unwrap_or(0));
            decoder
                .read_to_end(&mut out)
                .map_err(|e| ApkError::Format(format!("failed to inflate {name}: {e}")))?;
            if out.len() as u64 > limit {
                return Err(ApkError::Format(format!("{name} exceeds size limit")));
            }
            if out.len() as u64 != entry.uncomp_size {
                return Err(ApkError::Format(format!(
                    "corrupt compressed entry {name} length mismatch"
                )));
            }
            if crc32fast::hash(&out) != entry.crc32 {
                return Err(ApkError::Format(format!(
                    "corrupt compressed entry {name} CRC32 mismatch"
                )));
            }
            Ok(TargetedPayload::Bytes(out))
        }
        _ => Err(ApkError::Format(format!(
            "unsupported compression method {} for {name}",
            entry.method
        ))),
    }
}

#[cfg(test)]
mod budget_tests {
    use super::*;
    #[test]
    fn large_package_budget_is_bounded() {
        assert_eq!(apk_budget(1), MAX_TOTAL);
        assert_eq!(apk_budget(256 << 20), MAX_TOTAL);
        assert_eq!(apk_budget(300 << 20), 900 << 20);
        assert_eq!(apk_budget(u64::MAX), 1280 << 20);
    }
}
