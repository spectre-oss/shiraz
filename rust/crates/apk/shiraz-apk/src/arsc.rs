// SPDX-License-Identifier: GPL-3.0-only
//! Bounded `resources.arsc` parser and `<5 ms` targeted `resolve_label` (`src/shiraz/app_icon.py`).

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Seek, SeekFrom};

use crate::axml::{MAX_STRING_POOL_COUNT, StringPoolIndex, decode_utf16_le_strict, read_length8};
use crate::error::{ApkError, Result};
use crate::manifest::inspect_manifest;
use crate::zip_bounds::{
    BoundedZip, TargetedPayload, TargetedScan, find_target_entries, read_targeted_entry,
};

pub const MAX_TABLE: usize = 64 * 1024 * 1024;
pub const MAX_MANIFEST: usize = 4 * 1024 * 1024;
pub const MAX_DEPTH: usize = 8;
pub const NO_ENTRY: u32 = 0xFFFF_FFFF;
pub const DENSITY_ANY: u16 = 0xFFFE;
pub const DENSITY_NONE: u16 = 0xFFFF;
pub const TYPE_REFERENCE: u8 = 0x01;
pub const TYPE_STRING: u8 = 0x03;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceValue {
    pub density: u16,
    pub data_type: u8,
    pub data: u32,
    pub language: u32,
    pub config: Vec<u8>,
}

#[derive(Debug, Clone, Copy)]
struct TypeChunkSpan {
    start: usize,
    header: usize,
    end: usize,
}

/// Parsed `resources.arsc` table with upfront string-pool and chunk validation.
#[derive(Debug, Clone)]
pub struct ResourceTable {
    data: Vec<u8>,
    pool: Option<StringPoolIndex>,
    chunks: BTreeMap<(u8, u8), Vec<TypeChunkSpan>>,
}

#[inline]
fn arsc_need(data: &[u8], off: usize, len: usize, end: usize) -> Result<()> {
    let stop = off.checked_add(len).ok_or_else(|| {
        ApkError::Format("resources.arsc: binary XML offset outside chunk".to_owned())
    })?;
    if stop > end || stop > data.len() {
        return Err(ApkError::Format(
            "resources.arsc: binary XML offset outside chunk".to_owned(),
        ));
    }
    Ok(())
}

#[inline]
fn arsc_u16(data: &[u8], off: usize, end: usize) -> Result<u16> {
    arsc_need(data, off, 2, end)?;
    Ok(u16::from_le_bytes([data[off], data[off + 1]]))
}

#[inline]
fn arsc_u32(data: &[u8], off: usize, end: usize) -> Result<u32> {
    arsc_need(data, off, 4, end)?;
    Ok(u32::from_le_bytes([
        data[off],
        data[off + 1],
        data[off + 2],
        data[off + 3],
    ]))
}

fn arsc_chunk(data: &[u8], pos: usize, end: usize) -> Result<(u16, usize, usize)> {
    let kind = arsc_u16(data, pos, end)?;
    let size = usize::from(arsc_u16(data, pos + 2, end)?);
    let length = arsc_u32(data, pos + 4, end)? as usize;
    let chunk_end = pos
        .checked_add(length)
        .ok_or_else(|| ApkError::Format("resources.arsc chunk outside parent".to_owned()))?;
    if size < 8 || length < size || chunk_end > end || !length.is_multiple_of(4) {
        return Err(ApkError::Format(
            "resources.arsc chunk outside parent".to_owned(),
        ));
    }
    Ok((kind, size, length))
}

impl ResourceTable {
    /// Parse and validate a `resources.arsc` payload (validates entire string pool + chunks).
    pub fn parse(data: Vec<u8>) -> Result<Self> {
        if data.len() > MAX_TABLE {
            return Err(ApkError::Format(
                "resources.arsc exceeds size limit".to_owned(),
            ));
        }
        let total_len = data.len();
        let kind = arsc_u16(&data, 0, total_len)?;
        let header = usize::from(arsc_u16(&data, 2, total_len)?);
        let total = arsc_u32(&data, 4, total_len)? as usize;
        if kind != 0x0002 || header < 12 || total != total_len {
            return Err(ApkError::Format("invalid resources.arsc header".to_owned()));
        }

        let mut pos = header;
        let mut pool: Option<StringPoolIndex> = None;
        let mut chunks: BTreeMap<(u8, u8), Vec<TypeChunkSpan>> = BTreeMap::new();

        while pos < total {
            let (ckind, csize, clen) = arsc_chunk(&data, pos, total)?;
            let cend = pos + clen;
            if ckind == 0x0001 && pool.is_none() {
                let parsed = StringPoolIndex::parse(&data, pos, csize, cend, true)
                    .map_err(|e| ApkError::Format(format!("resources.arsc string pool: {e}")))?;
                pool = Some(parsed);
            } else if ckind == 0x0200 {
                if csize < 284 {
                    return Err(ApkError::Format(
                        "short resources.arsc package header".to_owned(),
                    ));
                }
                let package = arsc_u32(&data, pos + 8, cend)?;
                if (1..256).contains(&package) {
                    let pkg = package as u8;
                    let mut sub = pos + csize;
                    while sub < cend {
                        let (skind, ssize, slen) = arsc_chunk(&data, sub, cend)?;
                        if skind == 0x0201 {
                            if ssize < 24 {
                                return Err(ApkError::Format(
                                    "short resources.arsc type header".to_owned(),
                                ));
                            }
                            arsc_need(&data, sub + 8, 1, cend)?;
                            let type_id = data[sub + 8];
                            let list = chunks.entry((pkg, type_id)).or_default();
                            if list.len() >= 4096 {
                                return Err(ApkError::Format(
                                    "too many resources.arsc type configurations".to_owned(),
                                ));
                            }
                            list.push(TypeChunkSpan {
                                start: sub,
                                header: ssize,
                                end: sub + slen,
                            });
                        }
                        sub += slen;
                    }
                }
            }
            pos = cend;
        }

        Ok(Self { data, pool, chunks })
    }

    pub fn values(&self, res_id: u32) -> Result<Vec<ResourceValue>> {
        let pkg = ((res_id >> 24) & 0xFF) as u8;
        let type_id = ((res_id >> 16) & 0xFF) as u8;
        let entry = (res_id & 0xFFFF) as usize;
        let mut result = Vec::new();
        let Some(spans) = self.chunks.get(&(pkg, type_id)) else {
            return Ok(result);
        };
        for &span in spans {
            arsc_need(&self.data, span.start + 8, 16, span.end)?;
            let flags = self.data[span.start + 9];
            let count = arsc_u32(&self.data, span.start + 12, span.end)? as usize;
            let entries_start = arsc_u32(&self.data, span.start + 16, span.end)? as usize;
            let config_size = arsc_u32(&self.data, span.start + 20, span.end)? as usize;
            if config_size < 4 || config_size > span.header - 20 {
                return Err(ApkError::Format(
                    "Invalid resource configuration size".to_owned(),
                ));
            }
            arsc_need(&self.data, span.start + 20, config_size, span.end)?;
            let config = self.data[span.start + 20..span.start + 20 + config_size].to_vec();
            let mut density = 0u16;
            let mut language = 0u32;
            if config_size >= 16 && span.header >= 36 {
                language = arsc_u32(&self.data, span.start + 28, span.end)?;
                density = arsc_u16(&self.data, span.start + 34, span.end)?;
            }
            let Some(offset) =
                self.entry_offset(span.start + span.header, flags, count, entry, span.end)?
            else {
                continue;
            };
            let val_pos = span
                .start
                .checked_add(entries_start)
                .and_then(|v| v.checked_add(offset))
                .ok_or_else(|| {
                    ApkError::Format("resources.arsc: binary XML offset outside chunk".to_owned())
                })?;
            if let Some((data_type, data)) = self.entry_value(val_pos, span.end)? {
                result.push(ResourceValue {
                    density,
                    data_type,
                    data,
                    language,
                    config,
                });
            }
        }
        Ok(result)
    }

    fn entry_offset(
        &self,
        table: usize,
        flags: u8,
        count: usize,
        entry: usize,
        end: usize,
    ) -> Result<Option<usize>> {
        if count > 65_536 {
            return Err(ApkError::Format(
                "resources.arsc entry count exceeds limit".to_owned(),
            ));
        }
        if flags & 0x01 != 0 {
            let mut low = 0usize;
            let mut high = count;
            while low < high {
                let mid = (low + high) / 2;
                let idx = usize::from(arsc_u16(&self.data, table + mid * 4, end)?);
                let off16 = usize::from(arsc_u16(&self.data, table + mid * 4 + 2, end)?);
                if idx == entry {
                    return Ok(Some(off16 * 4));
                }
                if idx < entry {
                    low = mid + 1;
                } else {
                    high = mid;
                }
            }
            return Ok(None);
        }
        if entry >= count {
            return Ok(None);
        }
        if flags & 0x02 != 0 {
            let off16 = arsc_u16(&self.data, table + entry * 2, end)?;
            return Ok(if off16 == 0xFFFF {
                None
            } else {
                Some(usize::from(off16) * 4)
            });
        }
        let off = arsc_u32(&self.data, table + entry * 4, end)?;
        Ok(if off == NO_ENTRY {
            None
        } else {
            Some(off as usize)
        })
    }

    fn entry_value(&self, pos: usize, end: usize) -> Result<Option<(u8, u32)>> {
        let size = usize::from(arsc_u16(&self.data, pos, end)?);
        let flags = arsc_u16(&self.data, pos + 2, end)?;
        if flags & 0x0008 != 0 {
            let data = arsc_u32(&self.data, pos + 4, end)?;
            return Ok(Some(((flags >> 8) as u8, data)));
        }
        if flags & 0x0001 != 0 {
            return Ok(None);
        }
        let val_pos = pos
            .checked_add(size)
            .ok_or_else(|| ApkError::Format("resources.arsc offset overflow".to_owned()))?;
        arsc_need(&self.data, val_pos, 8, end)?;
        let data_type = self.data[val_pos + 3];
        let data = arsc_u32(&self.data, val_pos + 4, end)?;
        Ok(Some((data_type, data)))
    }

    pub fn string(&self, index: u32) -> Result<String> {
        let Some(ref pool) = self.pool else {
            return Err(ApkError::Format(
                "resources.arsc string index outside pool".to_owned(),
            ));
        };
        pool.decode_at(&self.data, index)
            .map(|c| c.into_owned())
            .map_err(|_| ApkError::Format("resources.arsc string index outside pool".to_owned()))
    }
}

#[derive(Clone, Copy)]
struct SparsePoolSpan {
    chunk_start: u64,
    header: u64,
    count: u32,
    is_utf8: bool,
    string_start: u64,
    string_end: u64,
}

#[derive(Clone, Copy)]
struct SparseTypeSpan {
    start: u64,
    header: u64,
    end: u64,
}

fn read_exact_at<R: Read + Seek>(reader: &mut R, offset: u64, buf: &mut [u8]) -> Result<()> {
    reader.seek(SeekFrom::Start(offset))?;
    reader.read_exact(buf)?;
    Ok(())
}

fn read_chunk_hdr<R: Read + Seek>(reader: &mut R, pos: u64, end: u64) -> Result<(u16, u64, u64)> {
    if pos + 8 > end {
        return Err(ApkError::Format(
            "resources.arsc chunk outside parent".to_owned(),
        ));
    }
    let mut hdr = [0u8; 8];
    read_exact_at(reader, pos, &mut hdr)?;
    let kind = u16::from_le_bytes([hdr[0], hdr[1]]);
    let size = u64::from(u16::from_le_bytes([hdr[2], hdr[3]]));
    let length = u64::from(u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]));
    if size < 8
        || length < size
        || pos.checked_add(length).is_none_or(|e| e > end)
        || !length.is_multiple_of(4)
    {
        return Err(ApkError::Format(
            "resources.arsc chunk outside parent".to_owned(),
        ));
    }
    Ok((kind, size, length))
}

fn read_sparse_pool_string<R: Read + Seek>(
    reader: &mut R,
    pool: &SparsePoolSpan,
    index: u32,
) -> Result<String> {
    if index >= pool.count {
        return Err(ApkError::Format(
            "resources.arsc string index outside pool".to_owned(),
        ));
    }
    let idx_off = pool.chunk_start + pool.header + u64::from(index) * 4;
    let mut off_buf = [0u8; 4];
    read_exact_at(reader, idx_off, &mut off_buf)?;
    let rel_off = u64::from(u32::from_le_bytes(off_buf));
    let str_pos = pool
        .string_start
        .checked_add(rel_off)
        .ok_or_else(|| ApkError::Format("resources.arsc string pool: invalid offset".to_owned()))?;
    if str_pos >= pool.string_end {
        return Err(ApkError::Format(
            "resources.arsc string pool: offset outside data range".to_owned(),
        ));
    }

    let max_avail =
        usize::try_from((pool.string_end - str_pos).min(64 * 1024)).unwrap_or(64 * 1024);
    let mut buf = vec![0u8; max_avail];
    read_exact_at(reader, str_pos, &mut buf)?;

    if pool.is_utf8 {
        let (_, p1) = read_length8(&buf, 0, buf.len())
            .map_err(|e| ApkError::Format(format!("resources.arsc string pool: {e}")))?;
        let (byte_len, p2) = read_length8(&buf, p1, buf.len())
            .map_err(|e| ApkError::Format(format!("resources.arsc string pool: {e}")))?;
        if p2 + byte_len < buf.len() {
            if buf[p2 + byte_len] != 0 {
                return Err(ApkError::Format(
                    "resources.arsc string pool: unterminated UTF-8 string".to_owned(),
                ));
            }
            return Ok(String::from_utf8_lossy(&buf[p2..p2 + byte_len]).into_owned());
        }
        // Fallback for very long (>64 KiB) UTF-8 strings.
        let need_total = p2 + byte_len + 1;
        if str_pos + need_total as u64 > pool.string_end {
            return Err(ApkError::Format(
                "resources.arsc string pool: unterminated UTF-8 string".to_owned(),
            ));
        }
        let mut full = vec![0u8; need_total];
        read_exact_at(reader, str_pos, &mut full)?;
        if full[p2 + byte_len] != 0 {
            return Err(ApkError::Format(
                "resources.arsc string pool: unterminated UTF-8 string".to_owned(),
            ));
        }
        Ok(String::from_utf8_lossy(&full[p2..p2 + byte_len]).into_owned())
    } else {
        if buf.len() < 4 {
            return Err(ApkError::Format(
                "resources.arsc string pool: truncated UTF-16 string".to_owned(),
            ));
        }
        let mut char_len = usize::from(u16::from_le_bytes([buf[0], buf[1]]));
        let mut p = 2usize;
        if char_len & 0x8000 != 0 {
            let low = usize::from(u16::from_le_bytes([buf[2], buf[3]]));
            char_len = ((char_len & 0x7FFF) << 16) | low;
            p = 4;
        }
        let byte_len = char_len.checked_mul(2).ok_or_else(|| {
            ApkError::Format("resources.arsc string pool: UTF-16 length overflow".to_owned())
        })?;
        let need_total = p
            .checked_add(byte_len)
            .and_then(|v| v.checked_add(2))
            .ok_or_else(|| {
                ApkError::Format("resources.arsc string pool: UTF-16 length overflow".to_owned())
            })?;
        if need_total <= buf.len() {
            if buf[p + byte_len] != 0 || buf[p + byte_len + 1] != 0 {
                return Err(ApkError::Format(
                    "resources.arsc string pool: unterminated UTF-16 string".to_owned(),
                ));
            }
            decode_utf16_le_strict(&buf[p..p + byte_len])
        } else {
            if str_pos + need_total as u64 > pool.string_end {
                return Err(ApkError::Format(
                    "resources.arsc string pool: unterminated UTF-16 string".to_owned(),
                ));
            }
            let mut full = vec![0u8; need_total];
            read_exact_at(reader, str_pos, &mut full)?;
            if full[p + byte_len] != 0 || full[p + byte_len + 1] != 0 {
                return Err(ApkError::Format(
                    "resources.arsc string pool: unterminated UTF-16 string".to_owned(),
                ));
            }
            decode_utf16_le_strict(&full[p..p + byte_len])
        }
    }
}

fn sparse_entry_offset<R: Read + Seek>(
    reader: &mut R,
    table: u64,
    flags: u8,
    count: u32,
    entry: u32,
    end: u64,
) -> Result<Option<u64>> {
    if count > 65_536 {
        return Err(ApkError::Format(
            "resources.arsc entry count exceeds limit".to_owned(),
        ));
    }
    if flags & 0x01 != 0 {
        let mut low = 0u32;
        let mut high = count;
        let mut pair = [0u8; 4];
        while low < high {
            let mid = (low + high) / 2;
            let pos = table + u64::from(mid) * 4;
            if pos + 4 > end {
                return Err(ApkError::Format(
                    "resources.arsc: binary XML offset outside chunk".to_owned(),
                ));
            }
            read_exact_at(reader, pos, &mut pair)?;
            let idx = u32::from(u16::from_le_bytes([pair[0], pair[1]]));
            let off16 = u64::from(u16::from_le_bytes([pair[2], pair[3]]));
            if idx == entry {
                return Ok(Some(off16 * 4));
            }
            if idx < entry {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        return Ok(None);
    }
    if entry >= count {
        return Ok(None);
    }
    if flags & 0x02 != 0 {
        let pos = table + u64::from(entry) * 2;
        if pos + 2 > end {
            return Err(ApkError::Format(
                "resources.arsc: binary XML offset outside chunk".to_owned(),
            ));
        }
        let mut buf = [0u8; 2];
        read_exact_at(reader, pos, &mut buf)?;
        let off16 = u16::from_le_bytes(buf);
        return Ok(if off16 == 0xFFFF {
            None
        } else {
            Some(u64::from(off16) * 4)
        });
    }
    let pos = table + u64::from(entry) * 4;
    if pos + 4 > end {
        return Err(ApkError::Format(
            "resources.arsc: binary XML offset outside chunk".to_owned(),
        ));
    }
    let mut buf = [0u8; 4];
    read_exact_at(reader, pos, &mut buf)?;
    let off = u32::from_le_bytes(buf);
    Ok(if off == NO_ENTRY {
        None
    } else {
        Some(u64::from(off))
    })
}

fn sparse_entry_value<R: Read + Seek>(
    reader: &mut R,
    pos: u64,
    end: u64,
) -> Result<Option<(u8, u32)>> {
    if pos + 8 > end {
        return Err(ApkError::Format(
            "resources.arsc: binary XML offset outside chunk".to_owned(),
        ));
    }
    let mut buf = [0u8; 8];
    read_exact_at(reader, pos, &mut buf)?;
    let size = u64::from(u16::from_le_bytes([buf[0], buf[1]]));
    let flags = u16::from_le_bytes([buf[2], buf[3]]);
    if flags & 0x0008 != 0 {
        let data = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
        return Ok(Some(((flags >> 8) as u8, data)));
    }
    if flags & 0x0001 != 0 {
        return Ok(None);
    }
    let val_pos = pos + size;
    if val_pos + 8 > end {
        return Err(ApkError::Format(
            "resources.arsc: binary XML offset outside chunk".to_owned(),
        ));
    }
    let mut vbuf = [0u8; 8];
    read_exact_at(reader, val_pos, &mut vbuf)?;
    let data_type = vbuf[3];
    let data = u32::from_le_bytes([vbuf[4], vbuf[5], vbuf[6], vbuf[7]]);
    Ok(Some((data_type, data)))
}

fn resolve_label_from_arsc_reader<R: Read + Seek>(
    reader: &mut R,
    base: u64,
    len: u64,
    mut res_id: u32,
) -> Result<String> {
    if len < 12 || len > MAX_TABLE as u64 {
        return Err(ApkError::Format("invalid resources.arsc header".to_owned()));
    }
    let mut top_hdr = [0u8; 12];
    read_exact_at(reader, base, &mut top_hdr)?;
    let kind = u16::from_le_bytes([top_hdr[0], top_hdr[1]]);
    let header = u64::from(u16::from_le_bytes([top_hdr[2], top_hdr[3]]));
    let total = u64::from(u32::from_le_bytes([
        top_hdr[4], top_hdr[5], top_hdr[6], top_hdr[7],
    ]));
    if kind != 0x0002 || header < 12 || total != len {
        return Err(ApkError::Format("invalid resources.arsc header".to_owned()));
    }

    let mut pool_span: Option<SparsePoolSpan> = None;
    let mut chunks: BTreeMap<(u8, u8), Vec<SparseTypeSpan>> = BTreeMap::new();
    let mut pos = header;

    while pos < total {
        let (ckind, csize, clen) = read_chunk_hdr(reader, base + pos, base + total)?;
        let cend = pos + clen;
        if ckind == 0x0001 && pool_span.is_none() {
            if csize < 28 {
                return Err(ApkError::Format(
                    "resources.arsc string pool: short string-pool header".to_owned(),
                ));
            }
            let mut sp = [0u8; 20];
            read_exact_at(reader, base + pos + 8, &mut sp)?;
            let count = u32::from_le_bytes([sp[0], sp[1], sp[2], sp[3]]);
            let styles = u32::from_le_bytes([sp[4], sp[5], sp[6], sp[7]]);
            let flags = u32::from_le_bytes([sp[8], sp[9], sp[10], sp[11]]);
            let string_start_rel = u64::from(u32::from_le_bytes([sp[12], sp[13], sp[14], sp[15]]));
            let style_start_rel = u64::from(u32::from_le_bytes([sp[16], sp[17], sp[18], sp[19]]));
            let index_end = csize + (u64::from(count) + u64::from(styles)) * 4;
            if count as usize > MAX_STRING_POOL_COUNT
                || index_end > clen
                || string_start_rel < index_end
            {
                return Err(ApkError::Format(
                    "resources.arsc string pool: invalid string-pool offsets".to_owned(),
                ));
            }
            let string_end_rel = if style_start_rel != 0 {
                style_start_rel
            } else {
                clen
            };
            if string_end_rel > clen || string_end_rel < string_start_rel {
                return Err(ApkError::Format(
                    "resources.arsc string pool: invalid string-pool data range".to_owned(),
                ));
            }
            pool_span = Some(SparsePoolSpan {
                chunk_start: base + pos,
                header: csize,
                count,
                is_utf8: (flags & 0x100) != 0,
                string_start: base + pos + string_start_rel,
                string_end: base + pos + string_end_rel,
            });
        } else if ckind == 0x0200 {
            if csize < 284 {
                return Err(ApkError::Format(
                    "short resources.arsc package header".to_owned(),
                ));
            }
            let mut pbuf = [0u8; 4];
            read_exact_at(reader, base + pos + 8, &mut pbuf)?;
            let package = u32::from_le_bytes(pbuf);
            if (1..256).contains(&package) {
                let pkg = package as u8;
                let mut sub = pos + csize;
                while sub < cend {
                    let abs = base + sub;
                    let lim = base + cend;
                    let (skind, ssize, slen, maybe_type_id) = if abs + 12 <= lim {
                        let mut hdr12 = [0u8; 12];
                        read_exact_at(reader, abs, &mut hdr12)?;
                        let skind = u16::from_le_bytes([hdr12[0], hdr12[1]]);
                        let ssize = u64::from(u16::from_le_bytes([hdr12[2], hdr12[3]]));
                        let slen =
                            u64::from(u32::from_le_bytes([hdr12[4], hdr12[5], hdr12[6], hdr12[7]]));
                        if ssize < 8
                            || slen < ssize
                            || sub.checked_add(slen).is_none_or(|e| e > cend)
                            || !slen.is_multiple_of(4)
                        {
                            return Err(ApkError::Format(
                                "resources.arsc chunk outside parent".to_owned(),
                            ));
                        }
                        (skind, ssize, slen, Some(hdr12[8]))
                    } else {
                        let (skind, ssize, slen) = read_chunk_hdr(reader, abs, lim)?;
                        (skind, ssize, slen, None)
                    };
                    if skind == 0x0201 {
                        if ssize < 24 {
                            return Err(ApkError::Format(
                                "short resources.arsc type header".to_owned(),
                            ));
                        }
                        let type_id = match maybe_type_id {
                            Some(t) => t,
                            None => {
                                let mut tbuf = [0u8; 1];
                                read_exact_at(reader, abs + 8, &mut tbuf)?;
                                tbuf[0]
                            }
                        };
                        let list = chunks.entry((pkg, type_id)).or_default();
                        if list.len() >= 4096 {
                            return Err(ApkError::Format(
                                "too many resources.arsc type configurations".to_owned(),
                            ));
                        }
                        list.push(SparseTypeSpan {
                            start: abs,
                            header: ssize,
                            end: abs + slen,
                        });
                    }
                    sub += slen;
                }
            }
        }
        pos = cend;
    }

    for _ in 0..MAX_DEPTH {
        let pkg = ((res_id >> 24) & 0xFF) as u8;
        let type_id = ((res_id >> 16) & 0xFF) as u8;
        let entry = res_id & 0xFFFF;
        let Some(spans) = chunks.get(&(pkg, type_id)) else {
            break;
        };

        let mut first_default: Option<(u8, u32)> = None;
        let mut first_any: Option<(u8, u32)> = None;

        for &span in spans {
            let mut hdr_buf = [0u8; 28];
            let read_len = usize::try_from((span.header - 8).min(28)).unwrap_or(28);
            if read_len < 16 || span.start + 8 + read_len as u64 > span.end {
                return Err(ApkError::Format(
                    "resources.arsc chunk outside parent".to_owned(),
                ));
            }
            read_exact_at(reader, span.start + 8, &mut hdr_buf[..read_len])?;
            let flags = hdr_buf[1];
            let count = u32::from_le_bytes([hdr_buf[4], hdr_buf[5], hdr_buf[6], hdr_buf[7]]);
            let entries_start = u64::from(u32::from_le_bytes([
                hdr_buf[8],
                hdr_buf[9],
                hdr_buf[10],
                hdr_buf[11],
            ]));
            let config_size = u64::from(u32::from_le_bytes([
                hdr_buf[12],
                hdr_buf[13],
                hdr_buf[14],
                hdr_buf[15],
            ]));
            if config_size < 4 || config_size > span.header - 20 {
                return Err(ApkError::Format(
                    "Invalid resource configuration size".to_owned(),
                ));
            }
            let language = if config_size >= 16 && span.header >= 36 && read_len >= 24 {
                u32::from_le_bytes([hdr_buf[20], hdr_buf[21], hdr_buf[22], hdr_buf[23]])
            } else {
                0
            };

            let Some(offset) = sparse_entry_offset(
                reader,
                span.start + span.header,
                flags,
                count,
                entry,
                span.end,
            )?
            else {
                continue;
            };
            let Some((data_type, data)) =
                sparse_entry_value(reader, span.start + entries_start + offset, span.end)?
            else {
                continue;
            };
            if first_any.is_none() {
                first_any = Some((data_type, data));
            }
            if language == 0 && first_default.is_none() {
                first_default = Some((data_type, data));
            }
        }

        let Some((data_type, data)) = first_default.or(first_any) else {
            break;
        };
        if data_type == TYPE_STRING {
            let Some(ref pool) = pool_span else {
                return Err(ApkError::Format(
                    "resources.arsc string index outside pool".to_owned(),
                ));
            };
            let raw = read_sparse_pool_string(reader, pool, data)?;
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.chars().take(200).collect());
            }
            break;
        }
        if data_type != TYPE_REFERENCE || data == 0 {
            break;
        }
        res_id = data;
    }

    Err(ApkError::Format(
        "application label has no string value".to_owned(),
    ))
}

fn resolve_label_from_table(table: &ResourceTable, mut res_id: u32) -> Result<String> {
    for _ in 0..MAX_DEPTH {
        let mut values = table.values(res_id)?;
        values.sort_by_key(|v| v.language != 0);
        let Some(first) = values.first() else {
            break;
        };
        if first.data_type == TYPE_STRING {
            let raw = table.string(first.data)?;
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.chars().take(200).collect());
            }
            break;
        }
        if first.data_type != TYPE_REFERENCE || first.data == 0 {
            break;
        }
        res_id = first.data;
    }
    Err(ApkError::Format(
        "application label has no string value".to_owned(),
    ))
}

/// Fast `<5 ms` `resolve_label` on any `Read + Seek` APK stream (`wasm32`-safe).
pub fn fast_resolve_label_from_reader<R: Read + Seek>(reader: &mut R) -> Result<String> {
    let scan = find_target_entries(
        reader,
        &[
            (b"AndroidManifest.xml", MAX_MANIFEST as u64),
            (b"resources.arsc", MAX_TABLE as u64),
        ],
    )?;

    let (manifest_bytes, arsc_payload_opt) = match scan {
        TargetedScan::Found { cd_offset, entries } => {
            let manifest_entry = entries[0]
                .ok_or_else(|| ApkError::Format("APK is missing AndroidManifest.xml".to_owned()))?;
            let m_payload = read_targeted_entry(
                reader,
                &manifest_entry,
                cd_offset,
                MAX_MANIFEST as u64,
                "AndroidManifest.xml",
            )?;
            let manifest_bytes = match m_payload {
                TargetedPayload::Stored { offset, size } => {
                    let mut buf = vec![0u8; size as usize];
                    read_exact_at(reader, offset, &mut buf)?;
                    buf
                }
                TargetedPayload::Bytes(b) => b,
            };
            let manifest = inspect_manifest(&manifest_bytes).map_err(|e| match e {
                ApkError::Manifest(msg) => ApkError::Format(format!("manifest: {msg}")),
                other => other,
            })?;
            let res_id = manifest.application_label_resource.unwrap_or(0);
            if res_id == 0 {
                if let Some(lit) = manifest.application_label
                    && !lit.is_empty()
                    && !lit.starts_with('@')
                {
                    return Ok(lit);
                }
                return Err(ApkError::Format(
                    "APK declares no application label".to_owned(),
                ));
            }
            let arsc_entry = entries[1]
                .ok_or_else(|| ApkError::Format("APK is missing resources.arsc".to_owned()))?;
            let a_payload = read_targeted_entry(
                reader,
                &arsc_entry,
                cd_offset,
                MAX_TABLE as u64,
                "resources.arsc",
            )?;
            (res_id, a_payload)
        }
        TargetedScan::NeedsFallback => {
            reader.seek(SeekFrom::Start(0))?;
            let mut zip = BoundedZip::open(reader, false)?;
            let manifest_bytes = zip
                .read_entry("AndroidManifest.xml", Some(MAX_MANIFEST as u64))
                .map_err(|e| match e {
                    ApkError::Format(msg) if msg.contains("missing") => {
                        ApkError::Format("APK is missing AndroidManifest.xml".to_owned())
                    }
                    other => other,
                })?;
            let manifest = inspect_manifest(&manifest_bytes).map_err(|e| match e {
                ApkError::Manifest(msg) => ApkError::Format(format!("manifest: {msg}")),
                other => other,
            })?;
            let res_id = manifest.application_label_resource.unwrap_or(0);
            if res_id == 0 {
                if let Some(lit) = manifest.application_label
                    && !lit.is_empty()
                    && !lit.starts_with('@')
                {
                    return Ok(lit);
                }
                return Err(ApkError::Format(
                    "APK declares no application label".to_owned(),
                ));
            }
            let arsc_bytes = zip.read_entry("resources.arsc", Some(MAX_TABLE as u64))?;
            let table = ResourceTable::parse(arsc_bytes)?;
            return resolve_label_from_table(&table, res_id);
        }
    };

    let res_id = manifest_bytes;
    match arsc_payload_opt {
        TargetedPayload::Stored { offset, size } => {
            resolve_label_from_arsc_reader(reader, offset, size, res_id)
        }
        TargetedPayload::Bytes(bytes) => {
            let len = bytes.len() as u64;
            let mut cursor = Cursor::new(bytes);
            resolve_label_from_arsc_reader(&mut cursor, 0, len, res_id)
        }
    }
}

/// Resolve the application label in the default locale for an APK file path (`<5 ms`).
#[cfg(not(target_arch = "wasm32"))]
pub fn resolve_label(apk_path: &std::path::Path) -> Result<String> {
    let mut file = std::fs::File::open(apk_path)?;
    fast_resolve_label_from_reader(&mut file)
}
