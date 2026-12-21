// SPDX-License-Identifier: GPL-3.0-only
//! Streaming MP4 writer. Samples are written immediately. Only their index
//! and codec configuration are kept in memory until finalization.
use super::{Error, MAX_MOOV, Result, Tag, pcm::Layout};
use crate::{
    extractor::{MAX_SAMPLES, MAX_TRACKS},
    format::{BufferInfo, MediaFormat, SYNC},
};
use std::io::{Seek, SeekFrom, Write};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    Mp4,
    ThreeGpp,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Configuring,
    Writing,
    Failed,
    Finished,
}

struct Sample {
    offset: u64,
    size: u32,
    dts: u64,
    composition_offset: i32,
    sync: bool,
}
struct Track {
    mime: String,
    codec: Tag,
    config_tag: Tag,
    pcm: Option<Layout>,
    frames: u32,
    metadata: Vec<(Tag, Vec<u8>)>,
    video: bool,
    width: u16,
    height: u16,
    rate: u32,
    channels: u16,
    csd: Vec<u8>,
    duration_us: Option<u64>,
    edits: Vec<crate::format::Edit>,
    samples: Vec<Sample>,
}
impl Track {
    fn new(format: &MediaFormat) -> Result<Self> {
        let mime = format.mime().ok_or(Error::Invalid)?;
        if mime.len() > 1024 {
            return Err(Error::TooLarge);
        }
        let video = mime.starts_with("video/");
        if !video && !mime.starts_with("audio/") {
            return Err(Error::Unsupported);
        }
        let field = |key, default| {
            u16::try_from(format.i32(key).unwrap_or(default)).map_err(|_| Error::OutOfRange)
        };
        let width = field("width", 0)?;
        let height = field("height", 0)?;
        let rate = u32::try_from(format.i32("sample-rate").unwrap_or(48_000))
            .map_err(|_| Error::OutOfRange)?;
        let channels = field("channel-count", 2)?;
        if (video && (width == 0 || height == 0)) || (!video && (rate == 0 || channels == 0)) {
            return Err(Error::Invalid);
        }
        let pcm = if mime == "audio/raw" {
            if rate > 1_000_000 {
                return Err(Error::OutOfRange);
            }
            Some(Layout::from_format(format)?)
        } else {
            None
        };
        let mut metadata = Vec::new();
        if video {
            match (format.i32("sar-width"), format.i32("sar-height")) {
                (Some(w), Some(h)) if w > 0 && h > 0 => {
                    metadata.push((*b"pasp", [w.to_be_bytes(), h.to_be_bytes()].concat()))
                }
                (None, None) => (),
                _ => return Err(Error::Invalid),
            }
        }
        let mut bytes = 0;
        for &(tag, key) in super::METADATA {
            if let Some(data) = format.buffer(key) {
                bytes += data.len() + 8;
                if bytes > MAX_MOOV {
                    return Err(Error::TooLarge);
                }
                metadata.push((tag, data.to_vec()));
            }
        }
        let original = format.buffer("mp4-sample-entry");
        if pcm.is_some() && original.is_some() && format.i32("pcm-encoding").is_none() {
            return Err(Error::Unsupported);
        }
        let (codec, config_tag) = match mime {
            "video/avc" if original == Some(b"avc3") => (*b"avc3", *b"avcC"),
            "video/avc" => (*b"avc1", *b"avcC"),
            "video/hevc" if original == Some(b"hev1") => (*b"hev1", *b"hvcC"),
            "video/hevc" => (*b"hvc1", *b"hvcC"),
            "video/x-vnd.on2.vp9" => (*b"vp09", *b"vpcC"),
            "video/av01" => (*b"av01", *b"av1C"),
            "video/mp4v-es" => (*b"mp4v", *b"esds"),
            "audio/mp4a-latm" => (*b"mp4a", *b"esds"),
            "audio/opus" => (*b"Opus", *b"dOps"),
            "audio/flac" => (*b"fLaC", *b"dfLa"),
            "audio/raw" => (pcm.ok_or(Error::Invalid)?.tag, *b"pcmC"),
            _ => return Err(Error::Unsupported),
        };
        Ok(Self {
            mime: mime.into(),
            codec,
            config_tag,
            pcm,
            frames: 0,
            metadata,
            video,
            width,
            height,
            rate,
            channels,
            csd: format.buffer("csd-0").unwrap_or_default().into(),
            duration_us: format.i64("durationUs").and_then(|d| d.try_into().ok()),
            edits: format.edits().to_vec(),
            samples: Vec::new(),
        })
    }
    fn delta(&self, i: usize) -> u32 {
        // The last encoded audio packet can include padding. Repeating the
        // previous delta in that case would lengthen the decoded recording.
        if i + 1 == self.samples.len()
            && let Some(duration) = self.duration_us
            && let Some(delta) = duration.checked_sub(self.samples[i].dts)
            && let Ok(delta) = u32::try_from(delta)
            && delta != 0
        {
            return delta;
        }
        if self.samples.len() < 2 {
            return 33_333;
        }
        let first = i.min(self.samples.len() - 2);
        (self.samples[first + 1].dts - self.samples[first].dts) as u32
    }
    // Audio edit offsets describe encoder priming. Decoders expect those
    // offsets in sample frames, so use the native audio clock in that case.
    fn timescale(&self) -> u32 {
        if self.video || (self.edits.is_empty() && self.pcm.is_none()) || self.rate > 1_000_000 {
            1_000_000
        } else {
            self.rate
        }
    }
    fn ticks(&self, us: u64) -> u64 {
        ((u128::from(us) * u128::from(self.timescale()) + 500_000) / 1_000_000) as u64
    }
    fn movie_duration(&self) -> u64 {
        if self.edits.is_empty() {
            self.duration()
        } else {
            self.edits.iter().map(|edit| edit.duration_us).sum()
        }
    }
    fn duration(&self) -> u64 {
        if self.pcm.is_some() {
            return u64::from(self.frames) * 1_000_000 / u64::from(self.rate);
        }
        let Some(last) = self.samples.last() else {
            return 0;
        };
        let end = last.dts + u64::from(self.delta(self.samples.len() - 1).max(1));
        if self.duration_us == Some(end) {
            return end;
        }
        end.max(end.saturating_add_signed(i64::from(last.composition_offset)))
    }
}

pub struct Muxer<W> {
    out: W,
    format: OutputFormat,
    state: State,
    tracks: Vec<Track>,
    rotation: u16,
    location: Option<String>,
    mdat: u64,
    offset: u64,
    index_bytes: usize,
    count: usize,
}

impl<W: Write + Seek> Muxer<W> {
    /// Supply an empty file or cursor. Finishing the muxer returns this writer.
    pub fn new(out: W, format: OutputFormat) -> Self {
        Self {
            out,
            format,
            state: State::Configuring,
            tracks: Vec::new(),
            rotation: 0,
            location: None,
            mdat: 0,
            offset: 0,
            index_bytes: 256,
            count: 0,
        }
    }
    fn require(&self, state: State) -> Result<()> {
        if self.state != state {
            return Err(Error::InvalidState);
        }
        Ok(())
    }
    pub fn set_orientation(&mut self, degrees: u16) -> Result<()> {
        self.require(State::Configuring)?;
        if !matches!(degrees, 0 | 90 | 180 | 270) {
            return Err(Error::Invalid);
        }
        self.rotation = degrees;
        Ok(())
    }
    pub fn set_location(&mut self, latitude: f64, longitude: f64) -> Result<()> {
        self.require(State::Configuring)?;
        if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
            return Err(Error::Invalid);
        }
        self.location = Some(format!("{latitude:+08.4}{longitude:+09.4}/"));
        Ok(())
    }
    pub fn add_track(&mut self, format: &MediaFormat) -> Result<usize> {
        self.require(State::Configuring)?;
        let index = self.tracks.len();
        if index >= MAX_TRACKS {
            return Err(Error::TooLarge);
        }
        let track = Track::new(format)?;
        let estimate = self.index_bytes
            + 1024
            + track.mime.len()
            + track.csd.len()
            + 20 * track.edits.len()
            + track
                .metadata
                .iter()
                .map(|(_, data)| data.len() + 8)
                .sum::<usize>();
        if estimate > MAX_MOOV {
            return Err(Error::TooLarge);
        }
        self.index_bytes = estimate;
        self.tracks.push(track);
        Ok(index)
    }
    pub fn start(&mut self) -> Result<()> {
        self.require(State::Configuring)?;
        if self.tracks.is_empty() {
            return Err(Error::InvalidState);
        }
        if self.out.seek(SeekFrom::End(0))? != 0 {
            return Err(Error::Invalid);
        }
        let mut header = Boxes::default();
        header.atom(b"ftyp", |w| {
            let brand = match self.format {
                OutputFormat::Mp4 => b"isom",
                OutputFormat::ThreeGpp => b"3gp4",
            };
            w.bytes(brand);
            w.u32(512);
            w.bytes(brand);
            match self.format {
                OutputFormat::Mp4 => w.bytes(b"iso2mp41"),
                OutputFormat::ThreeGpp => w.bytes(b"isom"),
            }
        });
        self.mdat = header.0.len() as u64;
        header.u32(1);
        header.bytes(b"mdat");
        header.u64(0);
        self.offset = header.0.len() as u64;
        self.state = State::Failed;
        self.out.write_all(&header.0)?;
        self.state = State::Writing;
        Ok(())
    }
    /// For streams with monotonically increasing presentation times. For
    /// reordered video, use [Self::write_sample_at_dts] with explicit decode times.
    pub fn write_sample(&mut self, track: usize, data: &[u8], info: BufferInfo) -> Result<()> {
        let start = self
            .tracks
            .get(track)
            .and_then(|t| t.samples.first())
            .map_or(info.time_us, |s| i64::from(s.composition_offset));
        let dts = info
            .time_us
            .checked_sub(start)
            .and_then(|t| u64::try_from(t).ok())
            .ok_or(Error::OutOfRange)?;
        self.write_sample_at_dts(track, data, info, dts)
    }
    pub fn write_sample_at_dts(
        &mut self,
        track: usize,
        data: &[u8],
        info: BufferInfo,
        dts_us: u64,
    ) -> Result<()> {
        self.require(State::Writing)?;
        if self.count == MAX_SAMPLES || self.index_bytes + 32 > MAX_MOOV {
            return Err(Error::TooLarge);
        }
        let tr = self.tracks.get_mut(track).ok_or(Error::OutOfRange)?;
        if let Some(last) = tr.samples.last() {
            dts_us
                .checked_sub(last.dts)
                .and_then(|v| u32::try_from(v).ok())
                .ok_or(Error::OutOfRange)?;
        } else if dts_us != 0 {
            return Err(Error::Invalid);
        }
        let composition_offset = i32::try_from(i128::from(info.time_us) - i128::from(dts_us))
            .map_err(|_| Error::OutOfRange)?;
        let payload = info.slice(data)?;
        let size = u32::try_from(payload.len()).map_err(|_| Error::TooLarge)?;
        let mut frames = tr.frames;
        if let Some(layout) = tr.pcm {
            // A PCM sample is a frame, not an encoded packet. A gap or a
            // priming offset must be expressed using an edit list.
            if size == 0
                || !size.is_multiple_of(layout.frame_bytes)
                || tr.ticks(dts_us) != u64::from(frames)
                || composition_offset != 0
            {
                return Err(Error::Invalid);
            }
            frames = frames
                .checked_add(size / layout.frame_bytes)
                .ok_or(Error::TooLarge)?;
        }
        let next = self
            .offset
            .checked_add(u64::from(size))
            .ok_or(Error::TooLarge)?;
        if let Err(e) = self.out.write_all(payload) {
            self.state = State::Failed;
            return Err(e.into());
        }
        tr.frames = frames;
        tr.samples.push(Sample {
            offset: self.offset,
            size,
            dts: dts_us,
            composition_offset,
            sync: info.flags & SYNC != 0,
        });
        self.offset = next;
        self.count += 1;
        self.index_bytes += 32;
        Ok(())
    }
    pub fn stop(&mut self) -> Result<()> {
        self.require(State::Writing)?;
        self.state = State::Failed;
        let mut movie = Boxes::default();
        movie.movie(&self.tracks, self.rotation, self.location.as_deref());
        if movie.0.len() > MAX_MOOV {
            return Err(Error::TooLarge);
        }
        self.out.seek(SeekFrom::Start(self.mdat + 8))?;
        self.out
            .write_all(&(self.offset - self.mdat).to_be_bytes())?;
        self.out.seek(SeekFrom::Start(self.offset))?;
        self.out.write_all(&movie.0)?;
        self.out.flush()?;
        self.state = State::Finished;
        Ok(())
    }
    pub fn finish(mut self) -> Result<W> {
        if self.state == State::Writing {
            self.stop()?
        }
        self.require(State::Finished)?;
        Ok(self.out)
    }
}

#[derive(Default)]
struct Boxes(Vec<u8>);
impl Boxes {
    fn bytes(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes)
    }
    fn pad(&mut self, count: usize) {
        self.0.resize(self.0.len() + count, 0)
    }
    fn u16(&mut self, value: u16) {
        self.bytes(&value.to_be_bytes())
    }
    fn u32(&mut self, value: u32) {
        self.bytes(&value.to_be_bytes())
    }
    fn u64(&mut self, value: u64) {
        self.bytes(&value.to_be_bytes())
    }
    fn atom(&mut self, name: &Tag, body: impl FnOnce(&mut Self)) {
        let start = self.0.len();
        self.u32(0);
        self.bytes(name);
        body(self);
        let size = (self.0.len() - start) as u32;
        self.0[start..start + 4].copy_from_slice(&size.to_be_bytes());
    }
    fn full(&mut self, name: &Tag, version_flags: u32, body: impl FnOnce(&mut Self)) {
        self.atom(name, |w| {
            w.u32(version_flags);
            body(w)
        })
    }
    fn matrix(&mut self, rotation: u16) {
        let (a, b) = match rotation {
            90 => (0, 1i32),
            180 => (-1, 0),
            270 => (0, -1),
            _ => (1, 0),
        };
        for x in [a, b, 0, -b, a, 0, 0, 0] {
            self.u32((x << 16) as u32)
        }
        self.u32(0x40000000);
    }
    fn movie(&mut self, tracks: &[Track], rotation: u16, location: Option<&str>) {
        let duration = tracks
            .iter()
            .map(Track::movie_duration)
            .max()
            .unwrap_or_default();
        self.atom(b"moov", |w| {
            // Version 1 headers let long recordings keep microsecond precision.
            w.full(b"mvhd", 1 << 24, |w| {
                w.pad(16);
                w.u32(1_000_000);
                w.u64(duration);
                w.u32(1 << 16);
                w.u16(1 << 8);
                w.pad(10);
                w.matrix(0);
                w.pad(24);
                w.u32(tracks.len() as u32 + 1);
            });
            for (i, t) in tracks.iter().enumerate() {
                w.track(i as u32 + 1, t, rotation);
            }
            if let Some(loc) = location {
                w.atom(b"udta", |w| {
                    w.atom(b"\xa9xyz", |w| {
                        w.u16(loc.len() as u16);
                        w.u16(0x15c7);
                        w.bytes(loc.as_bytes());
                    })
                });
            }
        });
    }
    fn track(&mut self, id: u32, t: &Track, rotation: u16) {
        let duration = t.duration();
        self.atom(b"trak", |w| {
            w.full(b"tkhd", (1 << 24) | 7, |w| {
                w.pad(16);
                w.u32(id);
                w.pad(4);
                w.u64(t.movie_duration());
                w.pad(12);
                w.u16(if t.video { 0 } else { 256 });
                w.pad(2);
                w.matrix(if t.video { rotation } else { 0 });
                w.u32(u32::from(t.width) << 16);
                w.u32(u32::from(t.height) << 16);
            });
            if !t.edits.is_empty() {
                w.atom(b"edts", |w| {
                    w.full(b"elst", 1 << 24, |w| {
                        w.u32(t.edits.len() as u32);
                        for edit in &t.edits {
                            w.u64(edit.duration_us);
                            w.u64(
                                edit.media_start_us
                                    .map(|us| t.ticks(us))
                                    .unwrap_or(u64::MAX),
                            );
                            w.u32(edit.rate as u32);
                        }
                    })
                });
            }
            w.atom(b"mdia", |w| {
                w.full(b"mdhd", 1 << 24, |w| {
                    w.pad(16);
                    w.u32(t.timescale());
                    w.u64(if t.pcm.is_some() {
                        u64::from(t.frames)
                    } else {
                        t.ticks(duration)
                    });
                    w.u16(0x55c4);
                    w.pad(2)
                });
                w.full(b"hdlr", 0, |w| {
                    w.pad(4);
                    w.bytes(if t.video { b"vide" } else { b"soun" });
                    w.pad(12);
                    w.bytes(b"Shiraz\0");
                });
                w.atom(b"minf", |w| {
                    if t.video {
                        w.full(b"vmhd", 1, |w| w.pad(8));
                    } else {
                        w.full(b"smhd", 0, |w| w.pad(4));
                    }
                    w.atom(b"dinf", |w| {
                        w.full(b"dref", 0, |w| {
                            w.u32(1);
                            w.full(b"url ", 1, |_| {});
                        })
                    });
                    w.atom(b"stbl", |w| w.sample_table(t));
                });
            });
        });
    }
    fn description(&mut self, t: &Track) {
        self.full(b"stsd", 0, |w| {
            w.u32(1);
            w.atom(&t.codec, |w| {
                w.pad(6);
                w.u16(1);
                if t.video {
                    w.pad(16);
                    w.u16(t.width);
                    w.u16(t.height);
                    w.u32(72 << 16);
                    w.u32(72 << 16);
                    w.pad(4);
                    w.u16(1);
                    w.pad(32);
                    w.u16(24);
                    w.u16(0xffff);
                } else {
                    w.pad(8);
                    w.u16(t.channels);
                    w.u16(if &t.codec == b"raw " { 8 } else { 16 });
                    w.pad(4);
                    if t.rate <= u16::MAX as u32 {
                        w.u32(t.rate << 16)
                    } else {
                        w.u32(0);
                        w.full(b"srat", 0, |w| w.u32(t.rate))
                    }
                }
                if let Some(layout) = t.pcm {
                    if layout.bits != 8 {
                        w.full(b"pcmC", 0, |w| {
                            w.bytes(&[u8::from(layout.little_endian), layout.bits])
                        });
                    }
                } else if !t.csd.is_empty() {
                    w.atom(&t.config_tag, |w| w.bytes(&t.csd))
                }
                for (kind, data) in &t.metadata {
                    w.atom(kind, |w| w.bytes(data));
                }
                // The native muxer uses this extension to preserve a custom MIME.
                w.atom(b"shrz", |w| w.bytes(t.mime.as_bytes()));
            });
        });
    }
    fn sample_table(&mut self, t: &Track) {
        let count = t.samples.len() as u32;
        self.description(t);
        if let Some(pcm) = t.pcm {
            self.pcm_table(t, pcm.frame_bytes);
            self.chunk_offsets(t);
            return;
        }
        self.full(b"stts", 0, |w| {
            w.u32(count);
            for i in 0..t.samples.len() {
                w.u32(1);
                let start = t.samples[i].dts;
                w.u32((t.ticks(start + u64::from(t.delta(i))) - t.ticks(start)) as u32);
            }
        });
        if t.samples.iter().any(|s| s.composition_offset != 0) {
            self.full(b"ctts", 1 << 24, |w| {
                w.u32(count);
                for s in &t.samples {
                    w.u32(1);
                    let offset = t.ticks(u64::from(s.composition_offset.unsigned_abs())) as i64;
                    w.u32((offset * i64::from(s.composition_offset.signum())) as u32);
                }
            });
        }
        let sync = t.samples.iter().filter(|s| s.sync).count() as u32;
        if sync > 0 && sync < count {
            self.full(b"stss", 0, |w| {
                w.u32(sync);
                for (i, s) in t.samples.iter().enumerate() {
                    if s.sync {
                        w.u32(i as u32 + 1)
                    }
                }
            });
        }
        self.full(b"stsc", 0, |w| {
            if count == 0 {
                w.u32(0)
            } else {
                for _ in 0..4 {
                    w.u32(1)
                }
            }
        });
        self.full(b"stsz", 0, |w| {
            w.u32(0);
            w.u32(count);
            for s in &t.samples {
                w.u32(s.size)
            }
        });
        self.chunk_offsets(t);
    }
    fn pcm_table(&mut self, t: &Track, frame_bytes: u32) {
        self.full(b"stts", 0, |w| {
            w.u32(u32::from(t.frames > 0));
            if t.frames > 0 {
                w.u32(t.frames);
                w.u32(1);
            }
        });
        self.full(b"stsc", 0, |w| {
            // A new chunk run is needed only when the packet size changes.
            let runs = t
                .samples
                .iter()
                .enumerate()
                .filter(|(index, s)| *index == 0 || t.samples[index - 1].size != s.size);
            w.u32(runs.clone().count() as u32);
            for (index, s) in runs {
                w.u32(index as u32 + 1);
                w.u32(s.size / frame_bytes);
                w.u32(1);
            }
        });
        self.full(b"stsz", 0, |w| {
            w.u32(frame_bytes);
            w.u32(t.frames);
        });
    }
    fn chunk_offsets(&mut self, t: &Track) {
        let count = t.samples.len() as u32;
        self.full(b"co64", 0, |w| {
            w.u32(count);
            for s in &t.samples {
                w.u64(s.offset)
            }
        });
    }
}
