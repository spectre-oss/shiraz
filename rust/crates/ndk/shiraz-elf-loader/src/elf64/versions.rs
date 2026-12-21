// SPDX-License-Identifier: GPL-3.0-only
//! Version requirements associate imports with their DT_NEEDED library.
use super::*;

fn name_hash(name: &str) -> u32 {
    let mut hash = 0u32;
    for b in name.bytes() {
        hash = (hash << 4).wrapping_add(u32::from(b));
        let high = hash & 0xf000_0000;
        hash = (hash ^ (high >> 24)) & !high;
    }
    hash
}

fn next(base: u64, offset: u32, minimum: u32, last: bool) -> Result<u64> {
    if (last && offset != 0) || (!last && offset < minimum) {
        return Err(Invalid("version chain"));
    }
    base.checked_add(u64::from(offset)).ok_or(Bounds)
}

pub(super) fn read<'a>(
    image: &Image<'a>,
    tags: &Tags,
    strings: &'a [u8],
    needed: &[&'a str],
    symbols: &mut [Symbol<'a>],
) -> Result<()> {
    let mut versions = BTreeMap::new();
    let mut remaining = 65536usize;
    let mut record = |addr, len| {
        remaining = remaining.checked_sub(1).ok_or(Limit("version records"))?;
        image.table(addr, len)
    };
    let mut add = |index: u16, name: &'a str, hash, library: Option<&'a str>| {
        if index == 0
            || index >= 0x8000
            || (library.is_some() && index < 2)
            || name.is_empty()
            || name_hash(name) != hash
            || versions
                .insert(
                    index,
                    Version {
                        name,
                        library,
                        hidden: false,
                    },
                )
                .is_some()
        {
            return Err(Invalid("symbol version"));
        }
        Ok(())
    };
    for (tag, limit) in [(0x6fff_fffc, 4096), (0x6fff_fffe, 128)] {
        let mut addr = tags.get(tag);
        let count = tags.get(tag + 1);
        if count > limit || (count == 0) != (addr == 0) {
            return Err(Invalid("version record count"));
        }
        for i in 0..count {
            let last = i + 1 == count;
            if tag == 0x6fff_fffc {
                let def = record(addr, 20)?;
                let n = u16_at(def, 6);
                if u16_at(def, 0) != 1 || u16_at(def, 2) & !3 != 0 || !(1..=4096).contains(&n) {
                    return Err(Invalid("version definition"));
                }
                let mut aux = next(addr, u32_at(def, 12), 20, false)?;
                for j in 0..n {
                    let a = record(aux, 8)?;
                    let name = string(strings, u64::from(u32_at(a, 0)))?;
                    if name.is_empty() {
                        return Err(Invalid("empty version name"));
                    }
                    if j == 0 {
                        add(u16_at(def, 4), name, u32_at(def, 8), None)?;
                    }
                    aux = next(aux, u32_at(a, 4), 8, j + 1 == n)?;
                }
                addr = next(addr, u32_at(def, 16), 20, last)?;
            } else {
                let need = record(addr, 16)?;
                let n = u16_at(need, 2);
                let library = string(strings, u64::from(u32_at(need, 4)))?;
                if u16_at(need, 0) != 1 || !(1..=4096).contains(&n) || !needed.contains(&library) {
                    return Err(Invalid("version requirement"));
                }
                let mut aux = next(addr, u32_at(need, 8), 16, false)?;
                for j in 0..n {
                    let a = record(aux, 16)?;
                    if u16_at(a, 4) & !2 != 0 {
                        return Err(Invalid("version requirement flags"));
                    }
                    let name = string(strings, u64::from(u32_at(a, 8)))?;
                    add(u16_at(a, 6) & 0x7fff, name, u32_at(a, 0), Some(library))?;
                    aux = next(aux, u32_at(a, 12), 16, j + 1 == n)?;
                }
                addr = next(addr, u32_at(need, 12), 16, last)?;
            }
        }
    }
    let Some(&addr) = tags.0.get(&0x6fff_fff0) else {
        return if versions.is_empty() {
            Ok(())
        } else {
            Err(Invalid("missing version indices"))
        };
    };
    if addr == 0 {
        return Err(Invalid("version index address"));
    }
    let indices = image.table(addr, symbols.len() as u64 * 2)?;
    let mut total = 0u64;
    for (sym, entry) in symbols.iter_mut().zip(indices.as_chunks::<2>().0) {
        let raw = u16_at(entry, 0);
        let index = raw & 0x7fff;
        if index < 2 {
            continue;
        }
        let mut version = *versions.get(&index).ok_or(Invalid("version index"))?;
        if (sym.section == 0) != version.library.is_some() {
            return Err(Invalid("version binding"));
        }
        version.hidden = raw & 0x8000 != 0;
        total += (version.name.len() + version.library.unwrap_or_default().len()) as u64;
        if total > MAX_STRINGS {
            return Err(Limit("aggregate version names"));
        }
        sym.version = Some(version);
    }
    Ok(())
}
