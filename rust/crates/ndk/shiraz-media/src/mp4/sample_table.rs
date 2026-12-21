// SPDX-License-Identifier: GPL-3.0-only
//! Expand stsc, stsz, stco/co64, stts, ctts and stss with a shared sample budget.
use super::{BigEndian, Error, MediaRange, Result, Tag, find, required, to_micros};
use crate::{extractor::Entry, format::SYNC};

fn rows<const WIDTH: usize>(table: &[u8]) -> Result<&[[u8; WIDTH]]> {
    let count = table.dword(4)? as usize;
    let (entries, rest) = table.tail(8)?.as_chunks::<WIDTH>();
    if !rest.is_empty() || entries.len() != count {
        return Err(Error::Malformed);
    }
    Ok(entries)
}

struct Chunks<'a> {
    runs: &'a [[u8; 12]],
    offsets: &'a [u8],
    wide: bool,
    count: usize,
}
impl<'a> Chunks<'a> {
    fn parse(tables: &[(Tag, &'a [u8])], samples: usize) -> Result<Self> {
        let runs = rows::<12>(required(tables, b"stsc")?)?;
        let (offsets, wide) = if let Some(co64) = find(tables, b"co64") {
            (co64, true)
        } else {
            (required(tables, b"stco")?, false)
        };
        let count = offsets.dword(4)? as usize;
        let offsets = offsets.tail(8)?;
        if count > samples || offsets.len() != count * if wide { 8 } else { 4 } {
            return Err(Error::Malformed);
        }
        let mut last = 0;
        let mut total = 0usize;
        for run in runs.iter().rev() {
            let first = run.dword(0)? as usize;
            let n = run.dword(4)? as usize;
            if first == 0 || first > count || n == 0 || n > samples || run.dword(8)? != 1 {
                return Err(Error::Malformed);
            }
            let end = if last == 0 { count + 1 } else { last };
            if first >= end {
                return Err(Error::Malformed);
            }
            let added = (end - first).checked_mul(n).ok_or(Error::TooLarge)?;
            total = total.checked_add(added).ok_or(Error::TooLarge)?;
            if total > samples {
                return Err(Error::Malformed);
            }
            last = first;
        }
        if total != samples || (samples > 0 && last != 1) {
            return Err(Error::Malformed);
        }
        Ok(Self {
            runs,
            offsets,
            wide,
            count,
        })
    }
    fn offset(&self, i: usize) -> Result<u64> {
        if self.wide {
            self.offsets.qword(i * 8)
        } else {
            self.offsets.dword(i * 4).map(u64::from)
        }
    }
}

fn timestamps(entries: &mut [Entry], stts: &[u8], ctts: Option<&[u8]>, scale: u32) -> Result<()> {
    let mut time = 0u64;
    let mut rest = &mut *entries;
    for run in rows::<8>(stts)? {
        let n = run.dword(0)? as usize;
        let delta = u64::from(run.dword(4)?);
        if n == 0 || n > rest.len() {
            return Err(Error::Malformed);
        }
        let (batch, tail) = rest.split_at_mut(n);
        rest = tail;
        for entry in batch {
            entry.time_us = to_micros(i128::from(time), scale)?;
            entry.decode_time_us = entry.time_us as u64;
            time = time.checked_add(delta).ok_or(Error::OutOfRange)?;
        }
    }
    if !rest.is_empty() {
        return Err(Error::Malformed);
    }
    if let Some(ctts) = ctts {
        let mut rest = entries;
        for run in rows::<8>(ctts)? {
            let n = run.dword(0)? as usize;
            let offset = run.dword(4)?;
            let ticks = match ctts[0] {
                0 => i128::from(offset),
                1 => i128::from(offset as i32),
                _ => return Err(Error::Malformed),
            };
            let delta = to_micros(ticks, scale)?;
            if n == 0 || n > rest.len() {
                return Err(Error::Malformed);
            }
            let (batch, tail) = rest.split_at_mut(n);
            rest = tail;
            for entry in batch {
                entry.time_us = entry.time_us.checked_add(delta).ok_or(Error::OutOfRange)?;
            }
        }
        if !rest.is_empty() {
            return Err(Error::Malformed);
        }
    }
    Ok(())
}

pub(super) fn build(
    tables: &[(Tag, &[u8])],
    scale: u32,
    media: &[MediaRange],
    budget: &mut usize,
    format: &super::MediaFormat,
) -> Result<Vec<Entry>> {
    let stsz = required(tables, b"stsz")?;
    let fixed = stsz.dword(4)?;
    let count = stsz.dword(8)? as usize;
    let size_bytes = if fixed == 0 {
        count.checked_mul(4).ok_or(Error::TooLarge)?
    } else {
        0
    };
    if stsz.tail(12)?.len() != size_bytes {
        return Err(Error::Malformed);
    }
    let chunks = Chunks::parse(tables, count)?;
    // Avoid expanding long PCM recordings into millions of tiny entries.
    // The compressed run also keeps a malformed count from forcing allocation.
    if fixed != 0
        && format.i32("pcm-encoding").is_some()
        && format
            .i32("sample-rate")
            .and_then(|v| u32::try_from(v).ok())
            == Some(scale)
        && find(tables, b"stss").is_none()
        && find(tables, b"ctts").is_none()
        && super::pcm::Layout::from_format(format)?.frame_bytes == fixed
        && let [run] = rows::<8>(required(tables, b"stts")?)?
        && run.dword(0)? as usize == count
        && run.dword(4)? == 1
    {
        return pcm_packets(chunks, media, budget, scale, fixed);
    }
    *budget = budget.checked_sub(count).ok_or(Error::TooLarge)?;
    let syncs = find(tables, b"stss");
    let flags = if syncs.is_some() { 0 } else { SYNC };
    let mut entries = Vec::new();
    entries
        .try_reserve_exact(count)
        .map_err(|_| Error::TooLarge)?;
    let mut run = 0;
    for i in 0..chunks.count {
        if run + 1 < chunks.runs.len() && chunks.runs[run + 1].dword(0)? as usize == i + 1 {
            run += 1
        }
        let mut pos = chunks.offset(i)?;
        let idx = media
            .partition_point(|r| r.start <= pos)
            .checked_sub(1)
            .ok_or(Error::Malformed)?;
        let limit = media[idx].end;
        for _ in 0..chunks.runs[run].dword(4)? {
            let size = if fixed == 0 {
                stsz.dword(12 + 4 * entries.len())?
            } else {
                fixed
            };
            let next = pos.checked_add(u64::from(size)).ok_or(Error::Malformed)?;
            if next > limit {
                return Err(Error::Malformed);
            }
            entries.push(Entry {
                offset: pos,
                size,
                time_us: 0,
                decode_time_us: 0,
                flags,
            });
            pos = next;
        }
    }
    if let Some(stss) = syncs {
        for sync in rows::<4>(stss)? {
            let i = sync.dword(0)?.checked_sub(1).ok_or(Error::Malformed)? as usize;
            entries.get_mut(i).ok_or(Error::Malformed)?.flags = SYNC;
        }
    }
    timestamps(
        &mut entries,
        required(tables, b"stts")?,
        find(tables, b"ctts"),
        scale,
    )?;
    Ok(entries)
}

fn pcm_packets(
    chunks: Chunks<'_>,
    media: &[MediaRange],
    budget: &mut usize,
    rate: u32,
    frame_bytes: u32,
) -> Result<Vec<Entry>> {
    let packet = (rate / 50).max(1).min(u32::MAX / frame_bytes);
    let mut entries = Vec::new();
    let mut run = 0;
    let mut frame = 0u64;
    for i in 0..chunks.count {
        if run + 1 < chunks.runs.len() && chunks.runs[run + 1].dword(0)? as usize == i + 1 {
            run += 1;
        }
        let mut pos = chunks.offset(i)?;
        let idx = media
            .partition_point(|r| r.start <= pos)
            .checked_sub(1)
            .ok_or(Error::Malformed)?;
        let mut left = chunks.runs[run].dword(4)?;
        *budget = budget
            .checked_sub(left.div_ceil(packet) as usize)
            .ok_or(Error::TooLarge)?;
        let length = u64::from(left) * u64::from(frame_bytes);
        if pos
            .checked_add(length)
            .is_none_or(|end| end > media[idx].end)
        {
            return Err(Error::Malformed);
        }
        while left > 0 {
            let time_us = to_micros(i128::from(frame), rate)?;
            let n = left.min(packet);
            let size = n * frame_bytes;
            entries.push(Entry {
                offset: pos,
                size,
                time_us,
                decode_time_us: time_us as u64,
                flags: SYNC,
            });
            frame += u64::from(n);
            pos += u64::from(size);
            left -= n;
        }
    }
    Ok(entries)
}
