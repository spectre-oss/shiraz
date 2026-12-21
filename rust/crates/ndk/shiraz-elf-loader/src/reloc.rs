// SPDX-License-Identifier: GPL-3.0-only
//! Inspect ELF64 RELA records without applying them.
use crate::elf64::{Error::*, Image, Machine, Result, Tags, u64_at};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Relative,
    Absolute,
    GlobalData,
    JumpSlot,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Relocation {
    pub address: u64,
    pub symbol: u32,
    pub addend: i64,
    pub kind: Kind,
}

pub(crate) fn read(
    image: &Image<'_>,
    machine: Machine,
    tags: &Tags,
    symbol_count: u64,
) -> Result<Vec<Relocation>> {
    let mut records = Vec::new();
    if tags.get(8) != 0 && tags.get(9) != 24 {
        return Err(Invalid("RELA entry size"));
    }
    if tags.get(2) != 0 && tags.get(20) != 7 {
        return Err(Unsupported("PLT encoding"));
    }
    for (tag, len) in [(7, tags.get(8)), (23, tags.get(2))] {
        if len == 0 {
            continue;
        }
        if len % 24 != 0 || len / 24 > (2 << 20) - records.len() as u64 {
            return Err(Limit("relocations"));
        }
        let table = image.table(tags.require(tag)?, len)?;
        for row in table.as_chunks::<24>().0 {
            let address = u64_at(row, 0);
            let info = u64_at(row, 8);
            let symbol = (info >> 32) as u32;
            let kind = match (machine, info as u32) {
                (Machine::Aarch64, 1027) | (Machine::X86_64, 8) => Kind::Relative,
                (Machine::Aarch64, 257) | (Machine::X86_64, 1) => Kind::Absolute,
                (Machine::Aarch64, 1025) | (Machine::X86_64, 6) => Kind::GlobalData,
                (Machine::Aarch64, 1026) | (Machine::X86_64, 7) => Kind::JumpSlot,
                _ => return Err(Unsupported("relocation")),
            };
            if u64::from(symbol) >= symbol_count || (kind == Kind::Relative && symbol != 0) {
                return Err(Invalid("relocation symbol"));
            }
            if address & 7 != 0 {
                return Err(Invalid("relocation alignment"));
            }
            image.check(address, 8, 2)?;
            records.push(Relocation {
                address,
                symbol,
                kind,
                addend: u64_at(row, 16) as i64,
            });
        }
    }
    let mut destinations: Vec<_> = records.iter().map(|r| r.address).collect();
    destinations.sort_unstable();
    if destinations.windows(2).any(|s| s[0] == s[1]) {
        return Err(Invalid("duplicate relocation"));
    }
    Ok(records)
}
