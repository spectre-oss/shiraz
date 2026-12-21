// SPDX-License-Identifier: GPL-3.0-only
//! Counterparts of tests/ndk_mediandk.cpp and additional boundary conditions.
use shiraz_media::{
    Error, Result,
    extractor::{Extractor, SeekMode},
    format::{BufferInfo, Edit, MediaFormat, Rect, SYNC},
    mp4::{Muxer, OutputFormat},
    source::{DataSource, ReadAt},
    wav::{Encoding, Pcm},
};
use std::{cell::Cell, io::Cursor};

#[test]
fn format_getters_are_type_strict_and_copy_is_independent() {
    let mut f = MediaFormat::new("video/avc");
    f.set_double("frame-rate-precise", 59.94);
    f.set_size("max-input-size", 65536);
    f.set_rect("crop", Rect::full(1920, 1080));
    f.set_float("rate", 1.25);
    f.set_buffer("csd-0", &[1, 2, 3]).unwrap();
    f.set_i64("durationUs", i64::MAX);
    f.set_i32("width", 1920);
    assert_eq!(f.double("rate"), None);
    assert_eq!(f.float("rate"), Some(1.25));
    assert_eq!(f.i32("durationUs"), None);
    assert_eq!(f.i64("durationUs"), Some(i64::MAX));
    assert_eq!(f.i32("width"), Some(1920));
    assert_eq!(f.double("frame-rate-precise"), Some(59.94));
    assert_eq!(f.rect("crop"), Some(Rect::full(1920, 1080)));
    assert!(f.to_string().contains("rect(0,0,1920,1080)"));
    let copy = f.clone();
    f.clear();
    assert_eq!(copy.size("max-input-size"), Some(65536));
    assert_eq!(copy.buffer("csd-0"), Some(&[1, 2, 3][..]));
    assert_eq!(f.size("max-input-size"), None);
    assert_eq!(f.to_string(), "{}");
}

fn video() -> MediaFormat {
    let mut f = MediaFormat::new("video/avc");
    f.set_i32("width", 1280);
    f.set_i32("height", 720);
    f.set_buffer("csd-0", &[1, 0x64, 0, 0x1f, 0xff, 0xe1])
        .unwrap();
    f
}
fn audio() -> MediaFormat {
    let mut f = MediaFormat::new("audio/mp4a-latm");
    f.set_i32("channel-count", 2);
    f.set_i32("sample-rate", 48000);
    f
}
fn info(size: usize, time_us: i64, flags: u32) -> BufferInfo {
    BufferInfo {
        offset: 0,
        size,
        time_us,
        flags,
    }
}
const FRAMES: [&[u8]; 4] = [
    &[0xaa, 0xbb, 0xcc, 0xdd],
    &[0x55, 0x66, 0x77, 0x88],
    &[0x11, 0x22, 0x33],
    &[0xde, 0xad, 0xbe, 0xef, 0x42],
];

fn movie() -> Vec<u8> {
    let mut m = Muxer::new(Cursor::new(Vec::new()), OutputFormat::Mp4);
    assert_eq!(m.start(), Err(Error::InvalidState));
    assert_eq!(m.set_orientation(89), Err(Error::Invalid));
    assert_eq!(m.set_location(f64::NAN, 0.), Err(Error::Invalid));
    m.set_orientation(90).unwrap();
    m.set_location(37.4220, -122.0841).unwrap();
    assert_eq!(m.add_track(&video()), Ok(0));
    assert_eq!(m.add_track(&audio()), Ok(1));
    m.start().unwrap();
    assert_eq!(m.set_orientation(180), Err(Error::InvalidState));
    assert_eq!(m.add_track(&audio()), Err(Error::InvalidState));
    assert_eq!(
        m.write_sample(2, &[], info(0, 0, 0)),
        Err(Error::OutOfRange)
    );
    assert_eq!(
        m.write_sample(0, &[], info(1, 0, 0)),
        Err(Error::OutOfRange)
    );
    let mut first = vec![42];
    first.extend(FRAMES[0]);
    m.write_sample(
        0,
        &first,
        BufferInfo {
            offset: 1,
            ..info(4, 0, SYNC)
        },
    )
    .unwrap();
    m.write_sample(0, FRAMES[2], info(3, 33333, 0)).unwrap();
    m.write_sample(0, FRAMES[3], info(5, 66666, SYNC)).unwrap();
    m.write_sample(1, FRAMES[1], info(4, 20000, SYNC)).unwrap();
    m.stop().unwrap();
    assert_eq!(m.stop(), Err(Error::InvalidState));
    m.finish().unwrap().into_inner()
}

#[test]
fn multiplexed_tracks_metadata_payload_sync_and_seeking() {
    let bytes = movie();
    let mut x = Extractor::from_bytes(&bytes).unwrap();
    assert_eq!(x.track_count(), 2);
    assert_eq!(x.file_format().mime(), Some("video/mp4"));
    assert_eq!(
        x.file_format().string("location"),
        Some("+37.4220-122.0841/")
    );
    let v = x.track_format(0).unwrap();
    assert_eq!(v.mime(), Some("video/avc"));
    assert_eq!(v.buffer("csd-0"), video().buffer("csd-0"));
    assert_eq!(
        (v.i32("width"), v.i32("height"), v.i32("rotation-degrees")),
        (Some(1280), Some(720), Some(90))
    );
    let a = x.track_format(1).unwrap();
    assert_eq!(a.mime(), Some("audio/mp4a-latm"));
    assert_eq!(
        (a.i32("sample-rate"), a.i32("channel-count")),
        (Some(48000), Some(2))
    );
    assert_eq!(x.cached_duration_us(), 99999);
    assert_eq!(x.sample(), None);
    assert_eq!(x.select_track(2, true), Err(Error::OutOfRange));
    x.select_track(0, true).unwrap();
    x.select_track(1, true).unwrap();
    let mut data = [0; 10];
    for (i, (track, time, flags)) in [
        (0, 0, SYNC),
        (1, 20000, SYNC),
        (0, 33333, 0),
        (0, 66666, SYNC),
    ]
    .into_iter()
    .enumerate()
    {
        let s = x.sample().unwrap();
        assert_eq!(
            (s.track, s.time_us, s.flags, s.size),
            (track, time, flags, FRAMES[i].len())
        );
        assert_eq!(x.read_sample(&mut data[..2]), Err(Error::OutOfRange));
        let n = x.read_sample(&mut data).unwrap();
        assert_eq!(&data[..n], FRAMES[i]);
        assert_eq!(x.advance(), i < 3);
    }
    assert_eq!(x.read_sample(&mut data), Err(Error::EndOfStream));
    x.select_track(1, false).unwrap();
    for (pos, mode, time) in [
        (50000, SeekMode::Previous, 0),
        (50000, SeekMode::Next, 66666),
        (50000, SeekMode::Closest, 66666),
        (33333, SeekMode::Closest, 0),
        (i64::MIN, SeekMode::Previous, 0),
        (i64::MAX, SeekMode::Next, 66666),
    ] {
        x.seek(pos, mode);
        assert_eq!(x.sample().unwrap().time_us, time);
    }
}

#[test]
fn reordered_frames_and_negative_composition_time() {
    let mut m = Muxer::new(Cursor::new(Vec::new()), OutputFormat::ThreeGpp);
    m.add_track(&video()).unwrap();
    m.start().unwrap();
    for (dts, pts) in [(0, 0), (30000, 60000), (60000, 30000)] {
        m.write_sample_at_dts(0, b"abc", info(3, pts, SYNC), dts)
            .unwrap();
    }
    let bytes = m.finish().unwrap().into_inner();
    assert_eq!(&bytes[8..12], b"3gp4");
    let mut x = Extractor::from_bytes(&bytes).unwrap();
    x.select_track(0, true).unwrap();
    for (dts, pts) in [(0, 0), (30000, 60000), (60000, 30000)] {
        let s = x.sample().unwrap();
        assert_eq!((s.decode_time_us, s.time_us), (dts, pts));
        x.advance();
    }
    x.seek(50000, SeekMode::Previous);
    assert_eq!(x.sample().unwrap().time_us, 30000);
}

#[test]
fn audio_priming_and_partial_final_packet() {
    for primed in [false, true] {
        let mut f = audio();
        f.set_i64("durationUs", 61_333);
        if primed {
            f.set_edits(vec![Edit {
                duration_us: 40_000,
                media_start_us: Some(21_333),
                rate: 65536,
            }])
            .unwrap();
        }
        let mut m = Muxer::new(Cursor::new(Vec::new()), OutputFormat::Mp4);
        m.add_track(&f).unwrap();
        m.start().unwrap();
        for time in [0, 21_333, 42_666] {
            m.write_sample(0, &[0], info(1, time, SYNC)).unwrap();
        }
        let bytes = m.finish().unwrap().into_inner();
        let x = Extractor::from_bytes(&bytes).unwrap();
        assert_eq!(x.track_format(0).unwrap().edits(), f.edits());
        assert_eq!(x.cached_duration_us(), 61_333);
        let offset = |tag: &[u8]| bytes.windows(4).position(|k| k == tag).unwrap();
        let int = |i: usize| u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap());
        assert_eq!(int(offset(b"stts") + 32), if primed { 896 } else { 18_667 });
        if primed {
            assert_eq!(int(offset(b"mdhd") + 24), 48_000);
            assert_eq!(int(offset(b"elst") + 24), 1024);
        }
    }
}

struct Memory<'a> {
    bytes: &'a [u8],
    closed: &'a Cell<u32>,
}
impl ReadAt for Memory<'_> {
    fn size(&self) -> Result<u64> {
        Ok(self.bytes.len() as u64)
    }
    fn read_at(&mut self, offset: u64, dst: &mut [u8]) -> Result<usize> {
        // The API permits short reads from a data source.
        let n = dst.len().min(7);
        dst[..n].copy_from_slice(&self.bytes[offset as usize..offset as usize + n]);
        Ok(n)
    }
    fn close(&mut self) {
        self.closed.set(self.closed.get() + 1);
    }
}

#[test]
fn wav_custom_source_packetization_and_close() {
    let mut wav = Vec::new();
    let raw: Vec<u8> = (0..4410_u16).flat_map(u16::to_le_bytes).collect();
    Pcm {
        channels: 1,
        sample_rate: 44100,
        encoding: Encoding::I16,
    }
    .write(&mut wav, &raw)
    .unwrap();
    let closed = Cell::new(0);
    let source = DataSource::new(Memory {
        bytes: &wav,
        closed: &closed,
    })
    .unwrap();
    assert_eq!(source.available_size(44), Ok(raw.len() as u64));
    let mut x = Extractor::new(source).unwrap();
    assert_eq!(x.file_format().mime(), Some("audio/wav"));
    assert_eq!(x.track_count(), 1);
    let f = x.track_format(0).unwrap();
    assert_eq!(f.mime(), Some("audio/raw"));
    assert_eq!(f.i32("pcm-encoding"), Some(2));
    assert_eq!(f.i32("sample-rate"), Some(44100));
    assert_eq!(f.i32("channel-count"), Some(1));
    assert_eq!(x.cached_duration_us(), 100_000);
    x.select_track(0, true).unwrap();
    for (i, payload) in raw.chunks(1764).enumerate() {
        let mut data = [0; 1764];
        assert_eq!(x.sample().unwrap().time_us, i as i64 * 20_000);
        assert_eq!(x.read_sample(&mut data), Ok(1764));
        assert_eq!(data, payload);
        assert_eq!(x.advance(), i < 4);
    }
    assert_eq!(closed.get(), 0);
    drop(x);
    assert_eq!(closed.get(), 1);
    let mut s = DataSource::new(Memory {
        bytes: &wav,
        closed: &closed,
    })
    .unwrap();
    s.close();
    s.close();
    assert_eq!(s.read_at(0, &mut [0]), Err(Error::Closed));
    drop(s);
    assert_eq!(closed.get(), 2);
}

#[test]
fn wav_padding_formats_and_bounded_streams() {
    for (enc, width, code) in [
        (Encoding::U8, 1, 3),
        (Encoding::I16, 2, 2),
        (Encoding::I24, 3, 21),
        (Encoding::I32, 4, 22),
        (Encoding::Float, 4, 4),
    ] {
        let mut data = vec![0; 7];
        Pcm {
            channels: 1,
            sample_rate: 48000,
            encoding: enc,
        }
        .write(&mut data, &vec![0xab; width * 3])
        .unwrap();
        let size = data.len() - 7;
        data.extend_from_slice(b"trailing");
        let mut x = Extractor::from_reader(Cursor::new(&data), 7, Some(size as u64)).unwrap();
        assert_eq!(x.track_format(0).unwrap().i32("pcm-encoding"), Some(code));
        x.select_track(0, true).unwrap();
        assert_eq!(x.sample().unwrap().size, 3 * width);
    }
    assert_eq!(
        Extractor::open("https://example.invalid/video").err(),
        Some(Error::Unsupported)
    );
    assert_eq!(
        DataSource::from_reader(Cursor::new([0; 5]), 3, Some(3)).err(),
        Some(Error::OutOfRange)
    );
}

#[test]
fn invalid_offsets_counts_and_truncations_are_rejected() {
    let bytes = movie();
    for i in 0..bytes.len() {
        assert!(
            Extractor::from_bytes(&bytes[..i]).is_err(),
            "accepted truncated MP4 at {i}"
        )
    }
    for (tag, delta) in [
        (b"co64", 12),
        (b"stsz", 12),
        (b"stsc", 16),
        (b"stts", 12),
        (b"stss", 12),
        (b"ctts", 12),
    ] {
        let mut broken = bytes.clone();
        let pos = bytes.windows(4).position(|k| k == tag).unwrap() + delta;
        broken[pos..pos + 4].fill(0xff);
        assert!(
            Extractor::from_bytes(&broken).is_err(),
            "accepted bad {tag:?}"
        );
    }
    let mut wav = Vec::new();
    Pcm {
        channels: 2,
        sample_rate: 8000,
        encoding: Encoding::I16,
    }
    .write(&mut wav, &[0; 16])
    .unwrap();
    for i in 0..wav.len() {
        assert!(Extractor::from_bytes(&wav[..i]).is_err())
    }
    for pos in [4, 16, 22, 32, 34, 40] {
        let mut broken = wav.clone();
        broken[pos..pos + 2].fill(0xff);
        assert!(
            Extractor::from_bytes(&broken).is_err(),
            "accepted bad WAV field at {pos}"
        );
    }
}

#[test]
fn raw_pcm_is_indexed_per_frame_and_exposed_in_packets() -> Result<()> {
    for (code, width, tag) in [
        (2, 2, b"ipcm"),
        (3, 1, b"raw "),
        (4, 4, b"fpcm"),
        (21, 3, b"ipcm"),
        (22, 4, b"ipcm"),
    ] {
        let mut f = MediaFormat::new("audio/raw");
        f.set_i32("pcm-encoding", code);
        f.set_i32("channel-count", 2);
        f.set_i32("sample-rate", 96_000);
        let mut m = Muxer::new(Cursor::new(Vec::new()), OutputFormat::Mp4);
        m.add_track(&f)?;
        m.start()?;
        let data: Vec<u8> = (0..(1920 * 2 + 5) * 2 * width).map(|i| i as u8).collect();
        assert_eq!(
            m.write_sample(0, &data, info(3, 0, SYNC)),
            Err(Error::Invalid)
        );
        let packet = 1920 * 2 * width;
        for (i, p) in data.chunks(packet).enumerate() {
            if i == 1 {
                assert_eq!(
                    m.write_sample(0, p, info(p.len(), 20123, SYNC)),
                    Err(Error::Invalid)
                );
            }
            m.write_sample(0, p, info(p.len(), i as i64 * 20000, SYNC))?;
        }
        let bytes = m.finish()?.into_inner();
        let size_box = bytes.windows(4).position(|k| k == b"stsz").unwrap();
        let int = |i| u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap());
        assert_eq!(int(size_box + 8), 2 * width as u32);
        assert_eq!(int(size_box + 12), 3845);
        let mut x = Extractor::from_bytes(&bytes)?;
        let track = x.track_format(0)?;
        assert_eq!(track.buffer("mp4-sample-entry"), Some(&tag[..]));
        assert_eq!(track.i32("sample-rate"), Some(96_000));
        assert_eq!(track.i32("pcm-encoding"), Some(code));
        assert_eq!(track.i64("durationUs"), Some(40052));
        x.select_track(0, true)?;
        for (i, p) in data.chunks(packet).enumerate() {
            let s = x.sample().unwrap();
            assert_eq!(s.time_us, i as i64 * 20000);
            assert_eq!(s.size, p.len());
            let mut actual = vec![0; p.len()];
            x.read_sample(&mut actual)?;
            assert_eq!(actual, p);
            x.advance();
        }
        assert!(x.sample().is_none());
        if code != 3 {
            let pos = bytes.windows(4).position(|k| k == b"pcmC").unwrap();
            let mut damaged = bytes.clone();
            damaged[pos + 8] = 2;
            assert_eq!(
                Extractor::from_bytes(&damaged).err(),
                Some(Error::Malformed)
            );
            damaged[pos + 8] = 0;
            assert_eq!(
                Extractor::from_bytes(&damaged)?
                    .track_format(0)?
                    .i32("pcm-big-endian"),
                Some(1)
            );
        }
    }
    Ok(())
}

#[test]
fn codec_labels_pixel_aspect_ratio_color_and_rotation_survive_remux() -> Result<()> {
    for (mime, entry, rotation) in [
        ("video/avc", b"avc3", 180),
        ("video/hevc", b"hev1", 270),
        ("video/mp4v-es", b"mp4v", 0),
        ("video/x-vnd.on2.vp9", b"vp09", 90),
        ("video/av01", b"av01", 0),
    ] {
        let mut f = video();
        let mut m = Muxer::new(Cursor::new(Vec::new()), OutputFormat::Mp4);
        f.set_string("mime", "video/unknown");
        assert_eq!(m.add_track(&f), Err(Error::Unsupported));
        f.set_string("mime", mime);
        f.set_buffer("mp4-sample-entry", entry)?;
        f.set_i32("sar-width", 4);
        assert_eq!(m.add_track(&f), Err(Error::Invalid));
        f.set_i32("sar-height", 3);
        f.set_buffer("mp4-color", b"nclx\0\x01\0\x01\0\x01\0")?;
        m.set_orientation(rotation)?;
        m.add_track(&f)?;
        m.start()?;
        m.write_sample(0, &[1], info(1, 0, SYNC))?;
        let bytes = m.finish()?.into_inner();
        let x = Extractor::from_bytes(&bytes)?;
        let read = x.track_format(0)?;
        assert_eq!(read.mime(), Some(mime));
        assert_eq!(read.i32("rotation-degrees"), Some(rotation.into()));
        assert_eq!(read.i32("sar-width"), Some(4));
        assert_eq!(read.i32("sar-height"), Some(3));
        assert_eq!(read.buffer("mp4-color"), f.buffer("mp4-color"));
        assert_eq!(
            read.buffer("mp4-sample-entry"),
            f.buffer("mp4-sample-entry")
        );
        let i = bytes.windows(4).position(|k| k == b"pasp").unwrap();
        let mut damaged = bytes.clone();
        damaged[i + 4..i + 8].fill(0);
        assert_eq!(
            Extractor::from_bytes(&damaged).err(),
            Some(Error::Malformed)
        );
    }
    Ok(())
}

#[test]
fn extensible_wav_checks_subtype_alignment_and_rate() -> Result<()> {
    for (enc, tag, code) in [(Encoding::I32, 1u16, 22), (Encoding::Float, 3u16, 4)] {
        let mut bytes = Vec::new();
        let pcm = Pcm {
            sample_rate: 44100,
            channels: 2,
            encoding: enc,
        };
        pcm.write(&mut bytes, &[0; 16])?;
        bytes[16..20].copy_from_slice(&40u32.to_le_bytes());
        bytes[20..22].copy_from_slice(&0xfffeu16.to_le_bytes());
        let mut extra = vec![22, 0, 32, 0, 3, 0, 0, 0];
        extra.extend_from_slice(&tag.to_le_bytes());
        extra.extend_from_slice(&[0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xaa, 0, 0x38, 0x9b, 0x71]);
        bytes.splice(36..36, extra);
        let riff_len = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&riff_len.to_le_bytes());
        let x = Extractor::from_bytes(&bytes)?;
        assert_eq!(x.track_format(0)?.i32("pcm-encoding"), Some(code));
        for (index, new, expected) in [
            (36, 21, Error::Malformed),
            (36, 23, Error::Malformed),
            (38, 33, Error::Malformed),
            (32, 7, Error::Malformed),
            (28, 1, Error::Malformed),
            (59, 4, Error::Unsupported),
            (44, 9, Error::Unsupported),
            (8, 0, Error::Unsupported),
        ] {
            let mut damaged = bytes.clone();
            damaged[index] = new;
            assert_eq!(
                Extractor::from_bytes(&damaged).err(),
                Some(expected),
                "{index}"
            );
        }
        assert_eq!(pcm.write(Vec::new(), &[0; 7]), Err(Error::Invalid));
        assert_eq!(
            Pcm { channels: 0, ..pcm }.write(Vec::new(), &[]),
            Err(Error::Invalid)
        );
    }
    Ok(())
}

#[test]
fn file_sources_and_io_errors() -> Result<()> {
    use std::{
        fs::File,
        io::{ErrorKind, Write},
    };
    let path = std::env::temp_dir().join(format!(
        "shiraz-movie-{}-{}.mp4",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    File::create_new(&path)?.write_all(&movie())?;
    let ordinary = Extractor::open(&path);
    let scheme = Extractor::open(format!("file://{}", path.display()));
    std::fs::remove_file(&path)?;
    assert_eq!(ordinary?.track_count(), 2);
    assert_eq!(scheme?.track_count(), 2);
    assert_eq!(Extractor::open(&path).err(), Some(Error::NotFound));
    for (kind, expected) in [
        (ErrorKind::UnexpectedEof, Error::Malformed),
        (ErrorKind::OutOfMemory, Error::TooLarge),
        (ErrorKind::WouldBlock, Error::WouldBlock),
        (ErrorKind::InvalidInput, Error::Invalid),
        (ErrorKind::PermissionDenied, Error::Io),
    ] {
        assert_eq!(Error::from(std::io::Error::from(kind)), expected);
    }
    Ok(())
}

#[test]
fn failing_or_inconsistent_reader_is_closed_exactly_once() {
    struct Faulty<'a> {
        size: Result<u64>,
        read: usize,
        closed: &'a Cell<u32>,
    }
    impl ReadAt for Faulty<'_> {
        fn size(&self) -> Result<u64> {
            self.size
        }
        fn read_at(&mut self, _: u64, _: &mut [u8]) -> Result<usize> {
            Ok(self.read)
        }
        fn close(&mut self) {
            self.closed.set(self.closed.get() + 1);
        }
    }
    let count = Cell::new(0);
    assert_eq!(
        DataSource::new(Faulty {
            size: Err(Error::Disconnected),
            read: 0,
            closed: &count
        })
        .err(),
        Some(Error::Disconnected)
    );
    assert_eq!(count.get(), 1);
    for read in [0, 20] {
        let mut source = DataSource::new(Faulty {
            size: Ok(16),
            read,
            closed: &count,
        })
        .unwrap();
        assert_eq!(source.read_at(16, &mut [0]), Ok(0));
        assert_eq!(source.read_exact_at(0, &mut [0; 16]), Err(Error::Malformed));
        source.close();
        source.close();
    }
    assert_eq!(count.get(), 3);
}

#[test]
fn metadata_limits_and_unwriteable_muxer() -> Result<()> {
    use std::io::{self, Seek, SeekFrom, Write};
    let mut f = video();
    let mut edit = Edit {
        duration_us: 123,
        media_start_us: Some(0),
        rate: 65536,
    };
    f.set_edits(vec![edit])?;
    assert!(f.to_string().contains("edits(1)"));
    assert_eq!(f.set_edits(vec![edit; 65_537]), Err(Error::TooLarge));
    edit.media_start_us = Some(u64::MAX);
    assert_eq!(f.set_edits(vec![edit]), Err(Error::OutOfRange));
    assert_eq!(
        f.set_buffer("oversized", &vec![0; 16 * 1024 * 1024 + 1]),
        Err(Error::TooLarge)
    );
    assert!(f.buffer("oversized").is_none());
    assert!(f.string("height").is_none());
    struct Broken(Cursor<Vec<u8>>);
    impl Seek for Broken {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            self.0.seek(pos)
        }
    }
    impl Write for Broken {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if self.0.position() > 0 {
                return Err(io::Error::other("failed storage"));
            }
            self.0.write(data)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut m = Muxer::new(Broken(Cursor::new(Vec::new())), OutputFormat::Mp4);
    m.add_track(&f)?;
    m.start()?;
    assert_eq!(m.write_sample(0, &[0], info(1, 0, SYNC)), Err(Error::Io));
    assert_eq!(m.stop(), Err(Error::InvalidState));
    assert_eq!(m.finish().err(), Some(Error::InvalidState));
    Ok(())
}
