// SPDX-License-Identifier: GPL-3.0-only
//! Unfragmented ISO Base Media File Format (MP4 and 3GP). The extractor
//! bounds each table to its enclosing box and reads media payloads on demand.
use crate::{
    Error, Result,
    extractor::{MAX_TRACKS, Track},
    format::MediaFormat,
    source::DataSource,
};
use std::ops::Range;

mod muxer;
mod pcm;
mod sample_table;
pub use muxer::{Muxer, OutputFormat};

type Tag = [u8; 4];
// Preserve optional display and channel information when remuxing samples.
// Only carry known leaf boxes, never arbitrary nested boxes or file offsets.
const METADATA: &[(Tag, &str)] = &[
    (*b"colr", "mp4-color"),
    (*b"clap", "mp4-clean-aperture"),
    (*b"fiel", "mp4-field-order"),
    (*b"clli", "mp4-light-level"),
    (*b"mdcv", "mp4-mastering-display"),
    (*b"chan", "mp4-channel-layout"),
    (*b"chnl", "mp4-channel-structure"),
];
const MAX_MOOV: usize = 64 * 1024 * 1024;
const MAX_BOXES: usize = 65_536;
type MediaRange = Range<u64>;

trait BigEndian {
    fn bytes<const N: usize>(&self, pos: usize) -> Result<[u8; N]>;
    fn word(&self, pos: usize) -> Result<u16> {
        Ok(u16::from_be_bytes(self.bytes(pos)?))
    }
    fn dword(&self, pos: usize) -> Result<u32> {
        Ok(u32::from_be_bytes(self.bytes(pos)?))
    }
    fn qword(&self, pos: usize) -> Result<u64> {
        Ok(u64::from_be_bytes(self.bytes(pos)?))
    }
    fn tail(&self, pos: usize) -> Result<&[u8]>;
}
impl BigEndian for [u8] {
    fn bytes<const N: usize>(&self, pos: usize) -> Result<[u8; N]> {
        self.tail(pos)?
            .first_chunk()
            .copied()
            .ok_or(Error::Malformed)
    }
    fn tail(&self, pos: usize) -> Result<&[u8]> {
        self.get(pos..).ok_or(Error::Malformed)
    }
}

fn box_size(header: &[u8], remaining: u64) -> Result<(u64, u64)> {
    let (header_size, size) = match header.dword(0)? {
        0 => (8, remaining),
        1 => (16, header.qword(8)?),
        n => (8, u64::from(n)),
    };
    if size < header_size || size > remaining {
        return Err(Error::Malformed);
    }
    Ok((header_size, size))
}

fn children(mut bytes: &[u8]) -> Result<Vec<(Tag, &[u8])>> {
    let mut boxes = Vec::new();
    while !bytes.is_empty() {
        if boxes.len() == MAX_BOXES {
            return Err(Error::TooLarge);
        }
        let (header, size) = box_size(bytes, bytes.len() as u64)?;
        let (item, rest) = bytes.split_at(size as usize);
        boxes.push((item.bytes(4)?, &item[header as usize..]));
        bytes = rest;
    }
    Ok(boxes)
}
fn find<'a>(boxes: &[(Tag, &'a [u8])], key: &Tag) -> Option<&'a [u8]> {
    boxes
        .iter()
        .find(|(kind, _)| kind == key)
        .map(|(_, data)| *data)
}
fn required<'a>(boxes: &[(Tag, &'a [u8])], key: &Tag) -> Result<&'a [u8]> {
    find(boxes, key).ok_or(Error::Malformed)
}

pub(crate) fn parse(source: &mut DataSource<'_>) -> Result<(MediaFormat, Vec<Track>)> {
    let mut moov = None;
    let mut media = Vec::new();
    let mut pos = 0;
    let mut count = 0;
    while pos < source.size() {
        count += 1;
        if count > MAX_BOXES {
            return Err(Error::TooLarge);
        }
        let mut h = [0; 16];
        source.read_exact_at(pos, &mut h[..8])?;
        if h.dword(0)? == 1 {
            source.read_exact_at(pos.checked_add(8).ok_or(Error::Malformed)?, &mut h[8..])?;
        }
        let (header, len) = box_size(&h, source.size() - pos)?;
        let body = pos + header..pos + len;
        match &h[4..8] {
            b"moov" => {
                let len = len - header;
                if moov.is_some() {
                    return Err(Error::Malformed);
                }
                if len > MAX_MOOV as u64 {
                    return Err(Error::TooLarge);
                }
                let mut bytes = vec![0; len as usize];
                source.read_exact_at(body.start, &mut bytes)?;
                moov = Some(bytes);
            }
            b"mdat" => media.push(body),
            b"moof" => return Err(Error::Unsupported),
            _ => (),
        }
        pos += len;
    }
    let movie = moov.ok_or(Error::Unsupported)?;
    let fields = children(&movie)?;
    let movie_scale = match find(&fields, b"mvhd") {
        Some(header) => header.dword(if header.first() == Some(&1) { 20 } else { 12 })?,
        None => 0,
    };
    if find(&fields, b"mvex").is_some() {
        return Err(Error::Unsupported);
    }
    let mut file_format = MediaFormat::new("video/mp4");
    if let Some(udta) = find(&fields, b"udta")
        && let Ok(info) = children(udta)
        && let Some(xyz) = find(&info, b"\xa9xyz")
        && let Ok(n) = xyz.word(0)
        && let Some(data) = xyz.get(4..4 + n as usize)
        && let Ok(loc) = std::str::from_utf8(data)
    {
        file_format.set_string("location", loc);
    }
    let mut tracks = Vec::new();
    let mut remaining = crate::extractor::MAX_SAMPLES;
    for (_, trak) in fields.iter().filter(|(kind, _)| kind == b"trak") {
        if tracks.len() == MAX_TRACKS {
            return Err(Error::TooLarge);
        }
        tracks.push(parse_track(trak, &media, &mut remaining, movie_scale)?);
    }
    if tracks.is_empty() {
        return Err(Error::Malformed);
    }
    Ok((file_format, tracks))
}

fn to_micros(time: i128, scale: u32) -> Result<i64> {
    if scale == 0 {
        return Err(Error::Malformed);
    }
    (time * 1_000_000 / i128::from(scale))
        .try_into()
        .map_err(|_| Error::OutOfRange)
}

fn parse_track(
    trak: &[u8],
    media: &[MediaRange],
    budget: &mut usize,
    movie_scale: u32,
) -> Result<Track> {
    let fields = children(trak)?;
    let mdia = children(required(&fields, b"mdia")?)?;
    let mdhd = required(&mdia, b"mdhd")?;
    let (scale, duration) = match mdhd.first() {
        Some(0) => (mdhd.dword(12)?, u64::from(mdhd.dword(16)?)),
        Some(1) => (mdhd.dword(20)?, mdhd.qword(24)?),
        _ => return Err(Error::Malformed),
    };
    let handler = required(&mdia, b"hdlr")?.bytes::<4>(8)?;
    let minf = children(required(&mdia, b"minf")?)?;
    let tables = children(required(&minf, b"stbl")?)?;
    let mut format = description(required(&tables, b"stsd")?, &handler)?;
    if let Some(tkhd) = find(&fields, b"tkhd")
        && &handler == b"vide"
    {
        let start = match tkhd.first() {
            Some(0) => 40,
            Some(1) => 52,
            _ => return Err(Error::Malformed),
        };
        let rotation = match (tkhd.dword(start)? as i32, tkhd.dword(start + 4)? as i32) {
            (0, 65536) => 90,
            (-65536, 0) => 180,
            (0, -65536) => 270,
            _ => 0,
        };
        format.set_i32("rotation-degrees", rotation);
    }
    format.set_i64("durationUs", to_micros(i128::from(duration), scale)?);
    if let Some(edts) = find(&fields, b"edts")
        && let Some(elst) = find(&children(edts)?, b"elst")
    {
        format.set_edits(parse_edits(elst, movie_scale, scale)?)?;
    }
    let entries = sample_table::build(&tables, scale, media, budget, &format)?;
    Ok(Track::new(format, entries))
}
fn description(stsd: &[u8], handler: &Tag) -> Result<MediaFormat> {
    if stsd.dword(4)? != 1 {
        return Err(Error::Unsupported);
    }
    let descriptions = children(stsd.tail(8)?)?;
    let [(tag, body)] = descriptions.as_slice() else {
        return Err(Error::Malformed);
    };
    let mime = match tag {
        b"avc1" | b"avc3" => "video/avc",
        b"hvc1" | b"hev1" => "video/hevc",
        b"mp4v" => "video/mp4v-es",
        b"vp09" => "video/x-vnd.on2.vp9",
        b"av01" => "video/av01",
        b"mp4a" => "audio/mp4a-latm",
        b"Opus" => "audio/opus",
        b"fLaC" => "audio/flac",
        b"ipcm" | b"fpcm" | b"raw " | b"sowt" | b"twos" | b"lpcm" => "audio/raw",
        b"encv" | b"enca" => return Err(Error::Unsupported),
        _ if handler == b"vide" => "video/mp4",
        _ if handler == b"soun" => "audio/mp4",
        _ => "application/octet-stream",
    };
    let mut format = MediaFormat::new(mime);
    format.set_buffer("mp4-sample-entry", tag)?;
    let child_start = match handler {
        b"vide" => {
            format.set_i32("width", body.word(24)?.into());
            format.set_i32("height", body.word(26)?.into());
            78
        }
        b"soun" => {
            format.set_i32("channel-count", body.word(16)?.into());
            format.set_i32("sample-rate", body.word(24)?.into());
            match body.word(8)? {
                0 => 28,
                1 => 44,
                _ => return Err(Error::Unsupported),
            }
        }
        _ => return Ok(format),
    };
    let mut pcm_config = None;
    for (kind, data) in children(body.tail(child_start)?)? {
        match &kind {
            b"avcC" | b"hvcC" | b"esds" | b"av1C" | b"vpcC" | b"dOps" | b"dfLa" => {
                format.set_buffer("csd-0", data)?
            }
            b"pasp" if handler == b"vide" => {
                if data.len() != 8 {
                    return Err(Error::Malformed);
                }
                for (key, pos) in [("sar-width", 0), ("sar-height", 4)] {
                    let n = i32::try_from(data.dword(pos)?).map_err(|_| Error::OutOfRange)?;
                    if n == 0 {
                        return Err(Error::Malformed);
                    }
                    format.set_i32(key, n);
                }
            }
            b"pcmC" => pcm_config = Some(data),
            b"shrz" => {
                if data.len() > 1024 {
                    return Err(Error::TooLarge);
                }
                format.set_string(
                    "mime",
                    std::str::from_utf8(data).map_err(|_| Error::Malformed)?,
                );
            }
            b"srat" => format.set_i32(
                "sample-rate",
                i32::try_from(data.dword(4)?).map_err(|_| Error::OutOfRange)?,
            ),
            _ => {
                if let Some((_, key)) = METADATA.iter().find(|(tag, _)| tag == &kind) {
                    format.set_buffer(*key, data)?;
                }
            }
        }
    }
    if handler == b"soun" && format.mime() == Some("audio/raw") {
        pcm::Layout::read(&mut format, tag, body.word(18)?, pcm_config)?;
    }
    Ok(format)
}

fn parse_edits(elst: &[u8], movie_scale: u32, scale: u32) -> Result<Vec<crate::format::Edit>> {
    let count = elst.dword(4)? as usize;
    if count > MAX_BOXES {
        return Err(Error::TooLarge);
    }
    let width = match elst[0] {
        0 => 12,
        1 => 20,
        _ => return Err(Error::Malformed),
    };
    let bytes = elst.tail(8)?;
    if bytes.len() != count * width {
        return Err(Error::Malformed);
    }
    bytes
        .chunks_exact(width)
        .map(|row| {
            let (duration, time) = if width == 12 {
                (u64::from(row.dword(0)?), i64::from(row.dword(4)? as i32))
            } else {
                (row.qword(0)?, row.qword(8)? as i64)
            };
            let media_start_us = match time {
                -1 => None,
                0.. => Some(to_micros(i128::from(time), scale)? as u64),
                _ => return Err(Error::Malformed),
            };
            Ok(crate::format::Edit {
                duration_us: to_micros(i128::from(duration), movie_scale)? as u64,
                media_start_us,
                rate: row.dword(width - 4)? as i32,
            })
        })
        .collect()
}
