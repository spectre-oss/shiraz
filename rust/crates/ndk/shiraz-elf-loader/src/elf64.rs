// SPDX-License-Identifier: GPL-3.0-only
//! Read-only Android shared-object metadata, from native/darwin/guest/elf.cpp.
//! No section headers are required. Addresses are numbers in the input file's
//! virtual address space. Nothing is mapped, executed or linked.
use crate::reloc::{self, Relocation};
use std::collections::BTreeMap;

mod versions;
pub const MAX_FILE: u64 = 256 << 20;
const MAX_SPAN: u64 = 512 << 20;
const MAX_SYMBOLS: u64 = 1 << 20;
const MAX_STRINGS: u64 = 64 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    Invalid(&'static str),
    Unsupported(&'static str),
    Limit(&'static str),
    Bounds,
}
use Error::*;
pub type Result<T> = std::result::Result<T, Error>;

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Invalid(s) => write!(f, "invalid ELF {s}"),
            Unsupported(s) => write!(f, "unsupported ELF {s}"),
            Limit(s) => write!(f, "ELF {s} exceeds limit"),
            Bounds => f.write_str("ELF range out of bounds"),
        }
    }
}
impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Machine {
    Aarch64,
    X86_64,
}

#[derive(Debug, Clone, Copy)]
pub struct Segment {
    pub offset: u64,
    pub address: u64,
    pub file_size: u64,
    pub memory_size: u64,
    pub flags: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Version<'a> {
    pub name: &'a str,
    pub library: Option<&'a str>,
    pub hidden: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Symbol<'a> {
    pub name: &'a str,
    pub address: u64,
    pub size: u64,
    pub section: u16,
    pub info: u8,
    pub visibility: u8,
    pub version: Option<Version<'a>>,
}
impl Symbol<'_> {
    pub fn is_import(&self) -> bool {
        self.section == 0 && !self.name.is_empty()
    }
    pub fn is_weak(&self) -> bool {
        self.info >> 4 == 2
    }
}

/// Borrowed names keep the result bounded even with many repeated references.
#[derive(Debug)]
pub struct Elf<'a> {
    pub machine: Machine,
    pub first_page: u64,
    pub span: u64,
    pub segments: Vec<Segment>,
    pub soname: Option<&'a str>,
    pub needed: Vec<&'a str>,
    pub symbols: Vec<Symbol<'a>>,
    pub relocations: Vec<Relocation>,
}

// Callers slice a complete fixed-size record first. Offsets below only
// describe fields within that record, never unchecked offsets from the file.
pub(crate) fn u16_at(r: &[u8], p: usize) -> u16 {
    u16::from_le_bytes(r[p..p + 2].try_into().unwrap())
}
pub(crate) fn u32_at(r: &[u8], p: usize) -> u32 {
    u32::from_le_bytes(r[p..p + 4].try_into().unwrap())
}
pub(crate) fn u64_at(r: &[u8], p: usize) -> u64 {
    u64::from_le_bytes(r[p..p + 8].try_into().unwrap())
}
fn range(data: &[u8], start: u64, len: u64) -> Result<&[u8]> {
    let end = start.checked_add(len).ok_or(Bounds)?;
    if end > data.len() as u64 {
        return Err(Bounds);
    }
    Ok(&data[start as usize..end as usize])
}

pub(crate) struct Image<'a> {
    bytes: &'a [u8],
    segments: Vec<Segment>,
}
impl<'a> Image<'a> {
    // Loads are sorted and disjoint. Never read uninitialized bytes from
    // the zero-filled tail when a tag claims to describe a file table.
    fn segment(&self, address: u64) -> Result<&Segment> {
        let i = self.segments.partition_point(|s| s.address <= address);
        self.segments
            .get(i.checked_sub(1).ok_or(Bounds)?)
            .ok_or(Bounds)
    }
    pub(crate) fn table(&self, address: u64, size: u64) -> Result<&'a [u8]> {
        let s = self.segment(address)?;
        let offset = address - s.address;
        if offset > s.file_size || size > s.file_size - offset {
            return Err(Bounds);
        }
        range(self.bytes, s.offset + offset, size)
    }
    pub(crate) fn check(&self, address: u64, size: u64, required: u32) -> Result<()> {
        let s = self.segment(address)?;
        let offset = address - s.address;
        if s.flags & required != required || offset > s.memory_size || size > s.memory_size - offset
        {
            return Err(Invalid("segment range or permissions"));
        }
        Ok(())
    }
}

pub(crate) struct Tags(BTreeMap<u64, u64>);
impl Tags {
    pub(crate) fn get(&self, tag: u64) -> u64 {
        self.0.get(&tag).copied().unwrap_or_default()
    }
    pub(crate) fn require(&self, tag: u64) -> Result<u64> {
        self.0
            .get(&tag)
            .copied()
            .ok_or(Invalid("missing dynamic tag"))
    }
    fn parse(table: &[u8]) -> Result<(Self, Vec<u64>)> {
        let mut tags = BTreeMap::new();
        let mut needed = Vec::new();
        for row in table.as_chunks::<16>().0 {
            let (tag, value) = (u64_at(row, 0), u64_at(row, 8));
            match tag {
                0 => return Ok((Self(tags), needed)),
                1 if needed.len() < 128 => needed.push(value),
                1 => return Err(Limit("dependencies")),
                15 | 29 => return Err(Unsupported("library search path")),
                22 => return Err(Unsupported("text relocations")),
                30 if value & !10 != 0 => return Err(Unsupported("dynamic flags")),
                0x6fff_fffb if value & !11 != 0 => return Err(Unsupported("dynamic flags")),
                17..=19
                | 35..=37
                | 0x6000_000f..=0x6000_0012
                | 0x6fff_e000
                | 0x6fff_e001
                | 0x6fff_e003
                | 0x6fff_e005 => return Err(Unsupported("relocation encoding")),
                _ if tags.insert(tag, value).is_some() => {
                    return Err(Invalid("duplicate dynamic tag"));
                }
                _ => {}
            }
        }
        Err(Invalid("unterminated dynamic table"))
    }
}

fn string(table: &[u8], index: u64) -> Result<&str> {
    let s = table
        .get(usize::try_from(index).map_err(|_| Bounds)?..)
        .ok_or(Bounds)?;
    let len = s
        .iter()
        .take(4096)
        .position(|&b| b == 0)
        .ok_or(Invalid("unterminated string"))?;
    std::str::from_utf8(&s[..len]).map_err(|_| Invalid("string encoding"))
}
fn library_name(table: &[u8], index: u64) -> Result<&str> {
    let s = string(table, index)?;
    if matches!(s, "" | "." | "..") || s.contains(['/', '\\']) || s.chars().any(char::is_control) {
        return Err(Invalid("library name"));
    }
    Ok(s)
}

fn symbol_count(image: &Image<'_>, tags: &Tags) -> Result<u64> {
    let bound = |v: u32| {
        let n = u64::from(v);
        (1..=MAX_SYMBOLS)
            .contains(&n)
            .then_some(n)
            .ok_or(Limit("symbol hash"))
    };
    if let Some(&addr) = tags.0.get(&4) {
        if addr == 0 {
            return Err(Invalid("symbol hash address"));
        }
        let h = image.table(addr, 8)?;
        let buckets = bound(u32_at(h, 0))?;
        let n = bound(u32_at(h, 4))?;
        image.table(addr, 8 + 4 * (buckets + n))?;
        return Ok(n);
    }
    let base = tags.require(0x6fff_fef5)?;
    if base == 0 {
        return Err(Invalid("GNU hash address"));
    }
    let header = image.table(base, 16)?;
    let buckets = bound(u32_at(header, 0))?;
    let first = bound(u32_at(header, 4))?;
    let bloom = bound(u32_at(header, 8))?;
    if !bloom.is_power_of_two() || u32_at(header, 12) >= 32 {
        return Err(Invalid("GNU hash header"));
    }
    let start = 16 + bloom * 8;
    let prefix = start + buckets * 4;
    let table = image.table(base, prefix)?;
    let chains = base.checked_add(prefix).ok_or(Bounds)?;
    let mut count = first;
    let mut visits = 0;
    for b in table[start as usize..].as_chunks::<4>().0 {
        let mut index = u64::from(u32_at(b, 0));
        if index == 0 {
            continue;
        }
        if index < first {
            return Err(Invalid("GNU hash bucket"));
        }
        loop {
            visits += 1;
            if index >= MAX_SYMBOLS || visits > MAX_SYMBOLS {
                return Err(Limit("GNU hash chain"));
            }
            let addr = chains.checked_add(4 * (index - first)).ok_or(Bounds)?;
            let word = u32_at(image.table(addr, 4)?, 0);
            index += 1;
            count = count.max(index);
            if word & 1 == 1 {
                break;
            }
        }
    }
    Ok(count)
}

impl<'a> Elf<'a> {
    /// Parse a bounded shared object. The page size describes the target
    /// address layout, independent of the current machine.
    pub fn parse(bytes: &'a [u8], page_size: u64) -> Result<Self> {
        if bytes.len() as u64 > MAX_FILE {
            return Err(Limit("file size"));
        }
        if !(4096..=65536).contains(&page_size) || !page_size.is_power_of_two() {
            return Err(Invalid("page size"));
        }
        let h = range(bytes, 0, 64)?;
        if &h[..7] != b"\x7fELF\x02\x01\x01" || u16_at(h, 16) != 3 || u32_at(h, 20) != 1 {
            return Err(Unsupported("type, class or encoding"));
        }
        let machine = match u16_at(h, 18) {
            183 => Machine::Aarch64,
            62 => Machine::X86_64,
            _ => return Err(Unsupported("architecture")),
        };
        if u16_at(h, 52) != 64 || u16_at(h, 54) != 56 {
            return Err(Invalid("header size"));
        }
        let count = u64::from(u16_at(h, 56));
        if !(1..=128).contains(&count) {
            return Err(Limit("program headers"));
        }
        let phdr = range(bytes, u64_at(h, 32), count * 56)?;
        let mut segments = vec![];
        let mut dynamic = None;
        let mut relro = None;
        let mut unwind = None;
        for row in phdr.as_chunks::<56>().0 {
            let kind = u32_at(row, 0);
            let flags = u32_at(row, 4);
            let offset = u64_at(row, 8);
            let address = u64_at(row, 16);
            let file_size = u64_at(row, 32);
            let memory_size = u64_at(row, 40);
            let align = u64_at(row, 48);
            match kind {
                1 => {
                    if file_size > memory_size {
                        return Err(Invalid("load size"));
                    }
                    range(bytes, offset, file_size)?;
                    address.checked_add(memory_size).ok_or(Bounds)?;
                    if align > 1 && (!align.is_power_of_two() || offset % align != address % align)
                    {
                        return Err(Invalid("load alignment"));
                    }
                    if !matches!(flags, 4..=6) {
                        return Err(Unsupported("load permissions"));
                    }
                    if memory_size != 0 {
                        segments.push(Segment {
                            offset,
                            address,
                            file_size,
                            memory_size,
                            flags,
                        });
                    }
                }
                2 => {
                    if dynamic.is_some()
                        || file_size == 0
                        || !file_size.is_multiple_of(16)
                        || file_size > 65536
                        || file_size > memory_size
                    {
                        return Err(Invalid("dynamic table"));
                    }
                    dynamic = Some((address, file_size, offset));
                }
                3 => return Err(Unsupported("interpreter")),
                7 => return Err(Unsupported("thread-local storage")),
                0x6474_e550 => {
                    if unwind.is_some() || !(12..=16 << 20).contains(&file_size) {
                        return Err(Invalid("unwind header"));
                    }
                    unwind = Some((address, file_size));
                }
                0x6474_e551 if flags & 1 != 0 => return Err(Unsupported("executable stack")),
                0x6474_e552 => {
                    if relro.is_some() {
                        return Err(Invalid("duplicate RELRO"));
                    }
                    relro = Some((address, address.checked_add(memory_size).ok_or(Bounds)?));
                }
                _ => {}
            }
        }
        segments.sort_unstable_by_key(|s| s.address);
        let mask = page_size - 1;
        let first_page = segments
            .first()
            .ok_or(Invalid("missing load segment"))?
            .address
            & !mask;
        let last = segments.last().unwrap();
        let top = (last.address + last.memory_size)
            .checked_add(mask)
            .ok_or(Bounds)?
            & !mask;
        let span = top - first_page;
        if span > MAX_SPAN {
            return Err(Limit("image span"));
        }
        for pair in segments.windows(2) {
            if pair[0].address + pair[0].memory_size > pair[1].address {
                return Err(Invalid("overlapping load segments"));
            }
        }
        let image = Image { bytes, segments };
        if let Some((addr, size)) = unwind {
            image.table(addr, size)?;
        }
        if let Some((addr, end)) = relro
            && (addr < first_page || end > top)
        {
            return Err(Invalid("RELRO range"));
        }
        let (addr, size, offset) = dynamic.ok_or(Invalid("missing dynamic table"))?;
        let table = image.table(addr, size)?;
        if !std::ptr::eq(table, range(bytes, offset, size)?) {
            return Err(Invalid("dynamic table offset"));
        }
        let (tags, dependencies) = Tags::parse(table)?;
        let length = tags.require(10)?;
        if !(1..=MAX_STRINGS).contains(&length) {
            return Err(Limit("string table"));
        }
        let strings = image.table(tags.require(5)?, length)?;
        if strings[0] != 0 {
            return Err(Invalid("string table"));
        }
        let needed = dependencies
            .into_iter()
            .map(|n| library_name(strings, n))
            .collect::<Result<Vec<_>>>()?;
        let soname = tags
            .0
            .get(&14)
            .map(|&n| library_name(strings, n))
            .transpose()?;
        let count = symbol_count(&image, &tags)?;
        if tags.require(11)? != 24 {
            return Err(Invalid("symbol size"));
        }
        let symtab = image.table(tags.require(6)?, count * 24)?;
        let mut symbols = Vec::with_capacity(count as usize);
        let mut name_bytes = 0;
        for record in symtab.as_chunks::<24>().0 {
            let name = string(strings, u64::from(u32_at(record, 0)))?;
            name_bytes += name.len() as u64;
            if name_bytes > MAX_STRINGS {
                return Err(Limit("aggregate symbol names"));
            }
            let section = u16_at(record, 6);
            let address = u64_at(record, 8);
            let size = u64_at(record, 16);
            let info = record[4];
            let ty = info & 15;
            if matches!(ty, 6 | 10) {
                return Err(Unsupported("TLS or indirect function"));
            }
            if section >= 0xff00 && section != 0xfff1 {
                return Err(Unsupported("symbol section"));
            }
            if !matches!(section, 0 | 0xfff1) {
                let min_code = if machine == Machine::Aarch64 { 4 } else { 1 };
                if ty == 2 {
                    image.check(address, size.max(min_code), 1)?;
                } else {
                    image.check(address, size, 0)?;
                }
            }
            symbols.push(Symbol {
                name,
                address,
                size,
                section,
                info,
                visibility: record[5],
                version: None,
            });
        }
        versions::read(&image, &tags, strings, &needed, &mut symbols)?;
        let relocations = reloc::read(&image, machine, &tags, count)?;
        Ok(Self {
            machine,
            first_page,
            span,
            segments: image.segments,
            soname,
            needed,
            symbols,
            relocations,
        })
    }
}
