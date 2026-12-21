// SPDX-License-Identifier: GPL-3.0-only
//! Track selection and sample traversal in decode order. When several tracks
//! are selected their next samples are merged by PTS, then by track index.
use crate::{
    Error, Result,
    format::{MediaFormat, SYNC},
    mp4,
    source::DataSource,
    wav,
};
use std::{
    fs::File,
    io::{Read, Seek},
    path::Path,
};

pub(crate) const MAX_SAMPLES: usize = 2_000_000;
pub(crate) const MAX_TRACKS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    pub track: usize,
    pub size: usize,
    pub time_us: i64,
    pub decode_time_us: u64,
    pub flags: u32,
}
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub offset: u64,
    pub size: u32,
    pub time_us: i64,
    pub decode_time_us: u64,
    pub flags: u32,
}
pub(crate) struct Track {
    format: MediaFormat,
    samples: Vec<Entry>,
    cursor: usize,
    selected: bool,
}
impl Track {
    pub fn new(format: MediaFormat, samples: Vec<Entry>) -> Self {
        Self {
            format,
            samples,
            cursor: 0,
            selected: false,
        }
    }
    fn seek(&mut self, pos: i64, mode: SeekMode) {
        // B-frames may not be sorted by PTS. Resolve ties toward the earlier sync sample.
        let has_sync = self.samples.iter().any(|e| e.flags & SYNC != 0);
        let candidates = self
            .samples
            .iter()
            .enumerate()
            .filter(|(_, e)| !has_sync || e.flags & SYNC != 0);
        self.cursor = candidates
            .min_by_key(|(_, e)| {
                let wrong_side = match mode {
                    SeekMode::Previous => e.time_us > pos,
                    SeekMode::Next => e.time_us < pos,
                    SeekMode::Closest => false,
                };
                (wrong_side, pos.abs_diff(e.time_us), e.time_us)
            })
            .map_or(0, |(idx, _)| idx);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeekMode {
    Previous,
    Next,
    Closest,
}

pub struct Extractor<'a> {
    source: DataSource<'a>,
    format: MediaFormat,
    tracks: Vec<Track>,
}

impl<'a> Extractor<'a> {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let path = match path.to_str() {
            Some(p) if p.starts_with("file://") => Path::new(&p[7..]),
            Some(p) if p.contains("://") => return Err(Error::Unsupported),
            _ => path,
        };
        Self::from_reader(File::open(path)?, 0, None)
    }
    pub fn from_reader(
        reader: impl Read + Seek + 'a,
        offset: u64,
        length: Option<u64>,
    ) -> Result<Self> {
        Self::new(DataSource::from_reader(reader, offset, length)?)
    }
    pub fn from_bytes(data: &'a [u8]) -> Result<Self> {
        Self::new(DataSource::from_bytes(data))
    }
    pub fn new(mut source: DataSource<'a>) -> Result<Self> {
        let mut head = [0; 8];
        source.read_exact_at(0, &mut head)?;
        let (format, tracks) = if &head[..4] == b"RIFF" {
            (
                MediaFormat::new("audio/wav"),
                vec![wav::parse(&mut source)?],
            )
        } else {
            mp4::parse(&mut source)?
        };
        Ok(Self {
            source,
            format,
            tracks,
        })
    }
    pub fn file_format(&self) -> &MediaFormat {
        &self.format
    }
    pub fn track_count(&self) -> usize {
        self.tracks.len()
    }
    pub fn track_format(&self, index: usize) -> Result<&MediaFormat> {
        self.tracks
            .get(index)
            .map(|t| &t.format)
            .ok_or(Error::OutOfRange)
    }
    pub fn select_track(&mut self, index: usize, enabled: bool) -> Result<()> {
        self.tracks
            .get_mut(index)
            .ok_or(Error::OutOfRange)?
            .selected = enabled;
        Ok(())
    }
    fn current(&self) -> Option<(usize, &Entry)> {
        self.tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.selected)
            .filter_map(|(i, t)| Some((i, t.samples.get(t.cursor)?)))
            .min_by_key(|(_, s)| s.time_us)
    }
    pub fn sample(&self) -> Option<Sample> {
        self.current().map(|(track, e)| Sample {
            track,
            size: e.size as usize,
            time_us: e.time_us,
            decode_time_us: e.decode_time_us,
            flags: e.flags,
        })
    }
    pub fn read_sample(&mut self, dst: &mut [u8]) -> Result<usize> {
        let (_, entry) = self.current().ok_or(Error::EndOfStream)?;
        let (start, len) = (entry.offset, entry.size as usize);
        self.source
            .read_exact_at(start, dst.get_mut(..len).ok_or(Error::OutOfRange)?)?;
        Ok(len)
    }
    pub fn advance(&mut self) -> bool {
        if let Some((i, _)) = self.current() {
            self.tracks[i].cursor += 1;
        }
        self.current().is_some()
    }
    pub fn seek(&mut self, pos_us: i64, mode: SeekMode) {
        for track in self.tracks.iter_mut().filter(|t| t.selected) {
            track.seek(pos_us, mode)
        }
    }
    pub fn cached_duration_us(&self) -> i64 {
        self.tracks
            .iter()
            .filter_map(|t| {
                t.format
                    .i64("durationUs")
                    .or_else(|| t.samples.last().map(|e| e.time_us))
            })
            .max()
            .unwrap_or(0)
    }
}
