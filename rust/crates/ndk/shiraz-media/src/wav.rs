// SPDX-License-Identifier: GPL-3.0-only
//! Little-endian RIFF/WAVE PCM parsing and encoding.
use crate::{
    Error, Result,
    extractor::{Entry, MAX_SAMPLES, Track},
    format::{MediaFormat, SYNC},
    source::DataSource,
};
use std::io::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    U8,
    I16,
    I24,
    I32,
    Float,
}
impl Encoding {
    fn properties(self) -> (u16, u16, i32) {
        // WAVE tag, bits per sample, Android AudioFormat encoding.
        match self {
            Self::U8 => (1, 8, 3),
            Self::I16 => (1, 16, 2),
            Self::I24 => (1, 24, 21),
            Self::I32 => (1, 32, 22),
            Self::Float => (3, 32, 4),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pcm {
    pub channels: u16,
    pub sample_rate: u32,
    pub encoding: Encoding,
}
impl Pcm {
    fn block_align(self) -> Result<u16> {
        if self.channels == 0 || self.sample_rate == 0 || self.sample_rate > i32::MAX as u32 {
            return Err(Error::Invalid);
        }
        self.channels
            .checked_mul(self.encoding.properties().1 / 8)
            .ok_or(Error::OutOfRange)
    }
    /// Serialize a single interleaved, frame-aligned PCM payload.
    pub fn write(self, mut to: impl Write, data: &[u8]) -> Result<()> {
        let align = self.block_align()?;
        if !data.len().is_multiple_of(align as usize) {
            return Err(Error::Invalid);
        }
        let rate = self
            .sample_rate
            .checked_mul(align.into())
            .ok_or(Error::OutOfRange)?;
        let len = u32::try_from(data.len()).map_err(|_| Error::TooLarge)?;
        let riff_len = len.checked_add(36 + (len & 1)).ok_or(Error::TooLarge)?;
        let (tag, bits, _) = self.encoding.properties();
        to.write_all(b"RIFF")?;
        to.write_all(&riff_len.to_le_bytes())?;
        to.write_all(b"WAVEfmt \x10\0\0\0")?;
        to.write_all(&tag.to_le_bytes())?;
        to.write_all(&self.channels.to_le_bytes())?;
        to.write_all(&self.sample_rate.to_le_bytes())?;
        to.write_all(&rate.to_le_bytes())?;
        to.write_all(&align.to_le_bytes())?;
        to.write_all(&bits.to_le_bytes())?;
        to.write_all(b"data")?;
        to.write_all(&len.to_le_bytes())?;
        to.write_all(data)?;
        if len & 1 != 0 {
            to.write_all(&[0])?;
        }
        Ok(())
    }
}

fn read_fmt(source: &mut DataSource<'_>, offset: u64, len: u32) -> Result<Pcm> {
    if len < 16 {
        return Err(Error::Malformed);
    }
    let mut bytes = [0; 40];
    source.read_exact_at(offset, &mut bytes[..(len as usize).min(40)])?;
    let word = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
    let mut tag = word(0);
    if tag == 0xfffe {
        // WAVE_FORMAT_EXTENSIBLE with a standard PCM or float subtype GUID.
        if len < 40 || word(16) < 22 || u32::from(word(16)) + 18 > len || word(18) > word(14) {
            return Err(Error::Malformed);
        }
        if bytes[26..] != [0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71] {
            return Err(Error::Unsupported);
        }
        tag = word(24);
    }
    let encoding = match (tag, word(14)) {
        (1, 8) => Encoding::U8,
        (1, 16) => Encoding::I16,
        (1, 24) => Encoding::I24,
        (1, 32) => Encoding::I32,
        (3, 32) => Encoding::Float,
        _ => return Err(Error::Unsupported),
    };
    let pcm = Pcm {
        channels: word(2),
        sample_rate: u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
        encoding,
    };
    let align = pcm.block_align().map_err(|_| Error::Malformed)?;
    let bytes_per_sec = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
    // Some writers leave the rate or block alignment unset.
    if (word(12) != 0 && word(12) != align)
        || (bytes_per_sec != 0 && pcm.sample_rate.checked_mul(align.into()) != Some(bytes_per_sec))
    {
        return Err(Error::Malformed);
    }
    Ok(pcm)
}

pub(crate) fn parse(source: &mut DataSource<'_>) -> Result<Track> {
    let mut header = [0; 12];
    source.read_exact_at(0, &mut header)?;
    if &header[8..] != b"WAVE" {
        return Err(Error::Unsupported);
    }
    let end = 8 + u32::from_le_bytes(header[4..8].try_into().unwrap()) as u64;
    if end > source.size() || end < 12 {
        return Err(Error::Malformed);
    }
    let (mut format, mut payload) = (None, None);
    let mut pos = 12;
    let mut chunks = 0;
    while pos < end {
        chunks += 1;
        if chunks > 65_536 {
            return Err(Error::TooLarge);
        }
        let mut h = [0; 8];
        source.read_exact_at(pos, &mut h)?;
        pos += 8;
        let size = u32::from_le_bytes(h[4..8].try_into().unwrap());
        if pos + u64::from(size) > end {
            return Err(Error::Malformed);
        }
        match &h[..4] {
            b"fmt " if format.is_none() => format = Some(read_fmt(source, pos, size)?),
            b"data" if payload.is_none() => payload = Some((pos, size)),
            b"data" | b"fmt " => return Err(Error::Unsupported),
            _ => (),
        }
        pos += u64::from(size) + u64::from(size & 1);
    }
    let pcm = format.ok_or(Error::Malformed)?;
    let (offset, size) = payload.ok_or(Error::Malformed)?;
    let align = u32::from(pcm.block_align()?);
    if !size.is_multiple_of(align) {
        return Err(Error::Malformed);
    }
    let frames = size / align;
    let frame_time = |i: u32| i64::from(i) * 1_000_000 / i64::from(pcm.sample_rate);
    let mut format = MediaFormat::new("audio/raw");
    format.set_i32("channel-count", pcm.channels.into());
    format.set_i32("sample-rate", pcm.sample_rate as i32);
    format.set_i32("pcm-encoding", pcm.encoding.properties().2);
    format.set_i64("durationUs", frame_time(frames));

    // The native extractor emits frame-aligned packets of about 20 ms each.
    let packet = if pcm.sample_rate < 50 {
        1024
    } else {
        pcm.sample_rate / 50
    };
    let count = frames.div_ceil(packet) as usize;
    if count > MAX_SAMPLES {
        return Err(Error::TooLarge);
    }
    let samples = (0..frames)
        .step_by(packet as usize)
        .map(|from| Entry {
            offset: offset + u64::from(from * align),
            size: (frames - from).min(packet) * align,
            time_us: frame_time(from),
            decode_time_us: frame_time(from) as u64,
            flags: SYNC,
        })
        .collect();
    Ok(Track::new(format, samples))
}
