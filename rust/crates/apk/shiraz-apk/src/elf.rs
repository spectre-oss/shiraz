// SPDX-License-Identifier: GPL-3.0-only
//! Section-based native ELF import inventory (`src/shiraz/elf.py`).
//! Never loads or executes the library.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::error::{ApkError, Result};

const INVENTORY_KIND: &str =
    "section-based imports; symbol resolution and Bionic ABI compatibility unverified";

/// Section-based import report for a 32-bit or 64-bit little-endian ELF shared object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElfReport {
    pub bits: u8,
    pub machine: u16,
    pub needed: Vec<String>,
    pub undefined_symbols: Vec<String>,
    pub has_dynamic_symbol_table: bool,
    pub inventory_kind: String,
}

fn region(data: &[u8], off: usize, size: usize) -> Result<&[u8]> {
    let end = off
        .checked_add(size)
        .ok_or_else(|| ApkError::Elf("ELF section outside file".to_owned()))?;
    if end > data.len() {
        return Err(ApkError::Elf("ELF section outside file".to_owned()));
    }
    Ok(&data[off..end])
}

fn read_u16(data: &[u8], off: usize) -> Result<u16> {
    let bytes = data
        .get(off..off + 2)
        .ok_or_else(|| ApkError::Elf("ELF structure outside file".to_owned()))?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn read_u32(data: &[u8], off: usize) -> Result<u32> {
    let bytes = data
        .get(off..off + 4)
        .ok_or_else(|| ApkError::Elf("ELF structure outside file".to_owned()))?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_i32(data: &[u8], off: usize) -> Result<i32> {
    let bytes = data
        .get(off..off + 4)
        .ok_or_else(|| ApkError::Elf("ELF structure outside file".to_owned()))?;
    Ok(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_u64(data: &[u8], off: usize) -> Result<u64> {
    let bytes = data
        .get(off..off + 8)
        .ok_or_else(|| ApkError::Elf("ELF structure outside file".to_owned()))?;
    Ok(u64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]))
}

fn read_i64(data: &[u8], off: usize) -> Result<i64> {
    let bytes = data
        .get(off..off + 8)
        .ok_or_else(|| ApkError::Elf("ELF structure outside file".to_owned()))?;
    Ok(i64::from_le_bytes([
        bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    ]))
}

fn usize_from_u64(val: u64) -> Result<usize> {
    usize::try_from(val).map_err(|_| ApkError::Elf("ELF section outside file".to_owned()))
}

fn read_strtab_string(table: &[u8], idx: usize) -> Result<String> {
    if idx >= table.len() {
        return Err(ApkError::Elf("ELF string index outside table".to_owned()));
    }
    let rel_end = table[idx..]
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| ApkError::Elf("unterminated ELF string".to_owned()))?;
    Ok(String::from_utf8_lossy(&table[idx..idx + rel_end]).into_owned())
}

struct SectionHeader {
    kind: u32,
    offset: usize,
    size: usize,
    link: usize,
    entsize: usize,
}

/// Inspect a 32-bit or 64-bit little-endian ELF shared library.
pub fn inspect_elf(data: &[u8]) -> Result<ElfReport> {
    inspect_elf_with_path(data, None)
}

/// Read a host library's dynamic search path without loading any of its code.
/// Keep host paths out of the APK inventory and its serialized format.
pub fn dynamic_search_path(data: &[u8]) -> Result<Option<String>> {
    let mut path = None;
    inspect_elf_with_path(data, Some(&mut path))?;
    Ok(path)
}

fn inspect_elf_with_path(
    data: &[u8],
    mut search: Option<&mut Option<String>>,
) -> Result<ElfReport> {
    if data.len() < 20
        || &data[..4] != b"\x7fELF"
        || !matches!(data[4], 1 | 2)
        || &data[5..7] != b"\x01\x01"
    {
        return Err(ApkError::Elf(
            "unsupported ELF identification (requires 32/64-bit little endian)".to_owned(),
        ));
    }
    let bits: u8 = if data[4] == 2 { 64 } else { 32 };
    let (shoff, shentsize, shnum, section_min, symbol_size, dynamic_size) = if bits == 64 {
        region(data, 0, 64)?;
        let off = usize_from_u64(read_u64(data, 40)?)?;
        let stride = usize::from(read_u16(data, 58)?);
        let count = usize::from(read_u16(data, 60)?);
        (off, stride, count, 64usize, 24usize, 16usize)
    } else {
        region(data, 0, 52)?;
        let off = read_u32(data, 32)? as usize;
        let stride = usize::from(read_u16(data, 46)?);
        let count = usize::from(read_u16(data, 48)?);
        (off, stride, count, 40usize, 16usize, 8usize)
    };

    if shnum > 0 && (shoff == 0 || shentsize < section_min) {
        return Err(ApkError::Elf(
            "invalid ELF section-header layout".to_owned(),
        ));
    }
    let table_bytes = shnum
        .checked_mul(shentsize)
        .ok_or_else(|| ApkError::Elf("ELF section outside file".to_owned()))?;
    region(data, shoff, table_bytes)?;

    let mut sections = Vec::with_capacity(shnum);
    for i in 0..shnum {
        let base = shoff + i * shentsize;
        if bits == 64 {
            sections.push(SectionHeader {
                kind: read_u32(data, base + 4)?,
                offset: usize_from_u64(read_u64(data, base + 24)?)?,
                size: usize_from_u64(read_u64(data, base + 32)?)?,
                link: read_u32(data, base + 40)? as usize,
                entsize: usize_from_u64(read_u64(data, base + 56)?)?,
            });
        } else {
            sections.push(SectionHeader {
                kind: read_u32(data, base + 4)?,
                offset: read_u32(data, base + 16)? as usize,
                size: read_u32(data, base + 20)? as usize,
                link: read_u32(data, base + 24)? as usize,
                entsize: read_u32(data, base + 36)? as usize,
            });
        }
    }

    let mut needed = BTreeSet::new();
    let mut undefined_symbols = BTreeSet::new();
    let mut has_dynamic_symbol_table = false;

    for sec in &sections {
        if sec.kind != 6 && sec.kind != 11 {
            continue;
        }
        let link_sec = sections
            .get(sec.link)
            .filter(|s| s.kind == 3)
            .ok_or_else(|| {
                ApkError::Elf("ELF symbol/dynamic table has no string table".to_owned())
            })?;
        let strings = region(data, link_sec.offset, link_sec.size)?;
        region(data, sec.offset, sec.size)?;
        let minimum = if sec.kind == 11 {
            symbol_size
        } else {
            dynamic_size
        };
        if sec.entsize < minimum || sec.size % sec.entsize != 0 {
            return Err(ApkError::Elf("invalid ELF entry stride".to_owned()));
        }
        let mut entry = sec.offset;
        let sec_end = sec.offset + sec.size;
        while entry < sec_end {
            if sec.kind == 11 {
                has_dynamic_symbol_table = true;
                let st_name = read_u32(data, entry)? as usize;
                let info_off = entry + if bits == 64 { 4 } else { 12 };
                let info = *data
                    .get(info_off)
                    .ok_or_else(|| ApkError::Elf("ELF structure outside file".to_owned()))?;
                let shndx = read_u16(data, info_off + 2)?;
                let bind = info >> 4;
                if shndx == 0 && (bind == 1 || bind == 2) && st_name != 0 {
                    undefined_symbols.insert(read_strtab_string(strings, st_name)?);
                }
            } else {
                let (tag, val) = if bits == 64 {
                    (read_i64(data, entry)?, read_u64(data, entry + 8)?)
                } else {
                    (
                        i64::from(read_i32(data, entry)?),
                        u64::from(read_u32(data, entry + 4)?),
                    )
                };
                if tag == 0 {
                    break;
                }
                if tag == 1 {
                    needed.insert(read_strtab_string(strings, usize_from_u64(val)?)?);
                } else if matches!(tag, 15 | 29)
                    && let Some(path) = search.as_deref_mut()
                    && (tag == 29 || path.is_none())
                {
                    // DT_RUNPATH supersedes DT_RPATH, independent of tag order.
                    *path = Some(read_strtab_string(strings, usize_from_u64(val)?)?);
                }
            }
            entry += sec.entsize;
        }
    }

    Ok(ElfReport {
        bits,
        machine: read_u16(data, 18)?,
        needed: needed.into_iter().collect(),
        undefined_symbols: undefined_symbols.into_iter().collect(),
        has_dynamic_symbol_table,
        inventory_kind: INVENTORY_KIND.to_owned(),
    })
}
