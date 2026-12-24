// SPDX-License-Identifier: GPL-3.0-only
//! Rust counterpart of tests/ndk_aaudio.cpp and tests of the Rust endpoint.
use shiraz_media::{Error, audio::*};
use std::{sync::mpsc, time::Duration};

const WAIT: Duration = Duration::from_secs(2);

#[test]
fn blocking_write_and_lifecycle() {
    assert_eq!(result_to_text(0), "AAUDIO_OK");
    assert_eq!(State::Started.as_str(), "AAUDIO_STREAM_STATE_STARTED");
    let mut b = StreamBuilder::default();
    b.config = Config {
        device_id: 7,
        sample_rate: 48000,
        channel_mask: 3,
        format: Format::I16,
        capacity: 4096,
        performance: Performance::LowLatency,
        content_spatialized: true,
        session_id: 0,
        privacy_sensitive: true,
        package_name: "com.shiraz.test".into(),
        attribution_tag: "audio".into(),
        ..Config::default()
    };
    let (tx, rx) = mpsc::channel();
    b.endpoint(move |_, bytes| {
        tx.send(bytes.to_vec()).unwrap();
        Ok(())
    });
    let s = b.open().unwrap();
    let cfg = s.config();
    assert_eq!(
        (
            cfg.device_id,
            cfg.sample_rate,
            cfg.channels,
            cfg.channel_mask
        ),
        (7, 48000, 2, 3)
    );
    assert_eq!(
        (cfg.format, cfg.direction, cfg.sharing),
        (Format::I16, Direction::Output, Sharing::Shared)
    );
    assert_eq!(
        (
            cfg.usage,
            cfg.content_type,
            cfg.input_preset,
            cfg.spatialization_behavior,
            cfg.allowed_capture_policy
        ),
        (1, 2, 1, 1, 1)
    );
    assert!(cfg.content_spatialized && cfg.privacy_sensitive && cfg.session_id >= 100);
    assert_eq!((cfg.capacity, cfg.frames_per_burst()), (4096, 128));
    assert_eq!(s.set_buffer_size(1024), Ok(1024));
    assert_eq!(s.buffer_size(), 1024);
    assert_eq!(s.state(), State::Open);
    assert_eq!(s.timestamp(), Err(Error::InvalidState));
    s.start().unwrap();
    let pcm = 1234_i16.to_le_bytes().repeat(1024);
    assert_eq!(s.write(&pcm, WAIT), Ok(512));
    assert_eq!(s.stats().frames_written, 512);
    for expected in pcm.chunks(128 * 4) {
        assert_eq!(rx.recv_timeout(WAIT).unwrap(), expected);
    }
    assert!(s.timestamp().unwrap().1 > 0);
    s.pause().unwrap();
    assert_eq!(s.state(), State::Paused);
    s.flush().unwrap();
    assert_eq!(s.state(), State::Flushed);
    s.stop().unwrap();
    assert_eq!(s.state(), State::Stopped);
    s.close();
    s.close();
    assert_eq!(s.start(), Err(Error::Closed));
}

#[test]
fn callback_pump_stops_after_three_blocks() {
    let mut builder = StreamBuilder::default();
    builder.config.frames_per_callback = 128;
    let mut calls = 0;
    builder.data_callback(move |cfg, data| {
        assert_eq!(cfg.format, Format::Float);
        assert_eq!(data.len(), 128 * 2 * 4);
        for (i, sample) in data.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *sample = ((i as f32 * 0.05).sin() * 0.25).to_le_bytes();
        }
        calls += 1;
        if calls == 3 {
            CallbackResult::Stop
        } else {
            CallbackResult::Continue
        }
    });
    let (tx, rx) = mpsc::channel();
    builder.endpoint(move |_, data| {
        tx.send(data.to_vec()).unwrap();
        Ok(())
    });
    let s = builder.open().unwrap();
    assert_eq!(s.write(&[0; 8], WAIT), Err(Error::InvalidState));
    s.start().unwrap();
    assert_eq!(
        s.wait_for_state_change(State::Started, WAIT),
        Ok(State::Stopped)
    );
    assert_eq!(
        s.stats(),
        Stats {
            frames_read: 384,
            frames_written: 384,
            xruns: 0
        }
    );
    s.close();
    assert_eq!(s.state(), State::Closed);
    assert_eq!(
        rx.try_iter().filter(|v| v.iter().any(|b| *b != 0)).count(),
        3
    );
}

#[test]
fn input_and_invalid_formats() {
    assert_eq!(Format::try_from(999), Err(Error::Unsupported));
    for (channels, rate, capacity, err) in [
        (9, 48000, 0, Error::OutOfRange),
        (2, 999, 0, Error::OutOfRange),
        (1, 0, usize::MAX, Error::TooLarge),
    ] {
        let mut b = StreamBuilder::default();
        b.config.channels = channels;
        b.config.sample_rate = rate;
        b.config.capacity = capacity;
        assert_eq!(b.open().err(), Some(err));
    }
    for value in [0, 42] {
        let mut b = StreamBuilder::default();
        b.config.direction = Direction::Input;
        b.config.format = Format::I16;
        b.config.set_channels(1);
        if value != 0 {
            b.endpoint(move |_, block| {
                block.fill(value);
                Ok(())
            });
        }
        let input = b.open().unwrap();
        let mut buf = [1; 128 * 2];
        assert_eq!(input.read(&mut buf, Duration::ZERO), Ok(0));
        input.start().unwrap();
        assert_eq!(input.read(&mut buf, WAIT), Ok(128));
        assert_eq!(input.stats().frames_read, 128);
        assert_eq!(buf, [value; 256]);
        assert_eq!(input.pause(), Err(Error::Unsupported));
        assert_eq!(input.flush(), Err(Error::Unsupported));
    }
}

#[test]
fn bounded_nonblocking_io_and_wait_timeout() {
    let s = StreamBuilder::default().open().unwrap();
    assert_eq!(s.set_buffer_size(usize::MAX), Ok(s.config().capacity));
    assert_eq!(s.set_buffer_size(1), Ok(192));
    assert_eq!(s.write(&[1; 7], Duration::ZERO), Err(Error::Invalid));
    assert_eq!(s.write(&[1; 200 * 8], Duration::ZERO), Ok(192));
    assert_eq!(s.write(&[1; 8], Duration::from_millis(1)), Ok(0));
    assert_eq!(
        s.wait_for_state_change(State::Open, Duration::ZERO),
        Err(Error::Timeout)
    );
    s.flush().unwrap();
    assert_eq!(s.write(&[1; 8], Duration::ZERO), Ok(1));
}

#[test]
fn endpoint_disconnection_is_observable() {
    let mut b = StreamBuilder::default();
    let (tx, rx) = mpsc::channel();
    b.config.direction = Direction::Input;
    b.endpoint(|_, _| Err(Error::Disconnected));
    b.error_callback(move |e| tx.send(e).unwrap());
    let s = b.open().unwrap();
    s.start().unwrap();
    assert_eq!(s.read(&mut [0; 16], WAIT), Err(Error::Disconnected));
    assert_eq!(rx.recv_timeout(WAIT), Ok(Error::Disconnected));
    assert_eq!(s.state(), State::Disconnected);
    assert_eq!(s.start(), Err(Error::Disconnected));
}

#[test]
fn format_widths_channel_masks_and_result_codes() {
    for (id, format, width) in [
        (0, Format::Float, 4),
        (1, Format::I16, 2),
        (2, Format::Float, 4),
        (3, Format::I24Packed, 3),
        (4, Format::I32, 4),
    ] {
        assert_eq!(Format::try_from(id), Ok(format));
        let mut b = StreamBuilder::default();
        b.config.format = format;
        b.config.set_channel_mask(0b10101);
        let s = b.open().unwrap();
        assert_eq!(s.config().channels, 3);
        assert_eq!(s.config().channel_mask, 21);
        assert_eq!(s.config().frame_bytes(), 3 * width);
        assert_eq!(s.set_buffer_size(0), Err(Error::Invalid));
    }
    for (code, name) in [
        (-899, "DISCONNECTED"),
        (-898, "ILLEGAL_ARGUMENT"),
        (-896, "INTERNAL"),
        (-895, "INVALID_STATE"),
        (-892, "INVALID_HANDLE"),
        (-890, "UNIMPLEMENTED"),
        (-889, "UNAVAILABLE"),
        (-888, "NO_FREE_HANDLES"),
        (-887, "NO_MEMORY"),
        (-886, "NULL"),
        (-885, "TIMEOUT"),
        (-884, "WOULD_BLOCK"),
        (-883, "INVALID_FORMAT"),
        (-882, "OUT_OF_RANGE"),
        (-881, "NO_SERVICE"),
        (-880, "INVALID_RATE"),
        (-1, "UNKNOWN"),
    ] {
        assert_eq!(result_to_text(code), format!("AAUDIO_ERROR_{name}"));
    }
}

#[test]
fn discarded_input_after_stop_never_leaks_into_restarted_capture() {
    let (begin, started) = mpsc::channel();
    let (resume, go) = mpsc::channel();
    let mut b = StreamBuilder::default();
    b.config.direction = Direction::Input;
    b.config.set_channels(1);
    b.config.format = Format::I16;
    let mut pending = true;
    b.endpoint(move |_, block| {
        if pending {
            pending = false;
            block.fill(1);
            begin.send(()).unwrap();
            go.recv_timeout(WAIT).unwrap();
        } else {
            block.fill(2);
        }
        Ok(())
    });
    let s = b.open().unwrap();
    s.start().unwrap();
    started.recv_timeout(WAIT).unwrap();
    s.stop().unwrap();
    s.start().unwrap();
    resume.send(()).unwrap();
    let mut pcm = [0; 128];
    assert_eq!(s.read(&mut pcm, WAIT), Ok(64));
    assert_eq!(pcm, [2; 128]);
    assert!(s.timestamp().unwrap().0 >= 64);
}

#[test]
fn an_interrupted_callback_never_passes_its_block_to_the_next_stage() {
    for direction in [Direction::Input, Direction::Output] {
        let (entered, started) = mpsc::channel();
        let (resume, go) = mpsc::channel();
        let (send, receive) = mpsc::channel();
        let mut b = StreamBuilder::default();
        b.config.direction = direction;
        let mut first = true;
        let mut produce = move |block: &mut [u8]| {
            if first {
                first = false;
                block.fill(101);
                entered.send(()).unwrap();
                go.recv_timeout(WAIT).unwrap();
            } else {
                block.fill(202);
            }
        };
        if direction == Direction::Input {
            b.endpoint(move |_, bytes| {
                produce(bytes);
                Ok(())
            });
            b.data_callback(move |_, bytes| {
                send.send(bytes[0]).unwrap();
                CallbackResult::Stop
            });
        } else {
            b.data_callback(move |_, bytes| {
                produce(bytes);
                CallbackResult::Stop
            });
            b.endpoint(move |_, bytes| {
                send.send(bytes[0]).unwrap();
                Ok(())
            });
        }
        let stream = b.open().unwrap();
        stream.start().unwrap();
        started.recv_timeout(WAIT).unwrap();
        stream.stop().unwrap();
        stream.start().unwrap();
        resume.send(()).unwrap();
        assert_eq!(receive.recv_timeout(WAIT).unwrap(), 202);
        assert_eq!(
            stream.wait_for_state_change(State::Started, WAIT),
            Ok(State::Stopped)
        );
        assert!(receive.try_recv().is_err());
    }
}

#[test]
fn spatialization_policy_survives_stream_creation() {
    for behavior in [SPATIALIZATION_BEHAVIOR_AUTO, SPATIALIZATION_BEHAVIOR_NEVER] {
        let mut builder = StreamBuilder::default();
        builder.config.spatialization_behavior = behavior;
        builder.config.content_spatialized = true;
        let stream = builder.open().unwrap();
        assert_eq!(stream.config().spatialization_behavior, behavior);
        assert!(stream.config().content_spatialized);
    }
    for (behavior, policy) in [(0, 1), (3, 1), (1, 0), (1, 4)] {
        let mut builder = StreamBuilder::default();
        builder.config.spatialization_behavior = behavior;
        builder.config.allowed_capture_policy = policy;
        assert!(matches!(builder.open(), Err(Error::Invalid)));
    }
}
