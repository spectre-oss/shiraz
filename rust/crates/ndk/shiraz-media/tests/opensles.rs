// SPDX-License-Identifier: GPL-3.0-only
//! The marker and queue timing test mirrors tests/opensles.cpp.
use shiraz_media::{Error, audio::Format, opensles::*};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};

#[test]
fn pcm_playback_queue_marker_and_clock() {
    assert_eq!(ENGINE_INTERFACES, [Interface::Engine]);
    let engine = Engine::new();
    let mix = engine.create_output_mix();
    let mut builder = engine
        .player(
            &mix,
            Pcm {
                channels: 1,
                ..Pcm::default()
            },
            &[Interface::AndroidSimpleBufferQueue],
        )
        .unwrap();
    let (send, events) = mpsc::channel();
    builder.on_event(move |_, event| send.send(event).unwrap());
    let stream = builder.realize().unwrap();
    let q = stream.queue();
    q.set_marker(Some(Duration::from_millis(10)));
    q.set_event_mask(EventMask {
        marker: true,
        end: true,
    });
    let samples = (0..960)
        .flat_map(|i| {
            ((12_000.0 * (i as f32 * std::f32::consts::TAU * 440. / 48000.).sin()) as i16)
                .to_le_bytes()
        })
        .collect::<Vec<_>>();
    for _ in 0..4 {
        q.enqueue(samples.clone()).unwrap();
    }
    assert_eq!(q.enqueue(samples.clone()), Err(Error::WouldBlock));
    assert_eq!(
        events.recv_timeout(Duration::from_millis(20)),
        Err(mpsc::RecvTimeoutError::Timeout)
    );
    let start = Instant::now();
    stream.set_state(State::Running).unwrap();
    let next = || events.recv_timeout(Duration::from_secs(2)).unwrap();
    for index in 1..=4 {
        assert_eq!(
            next(),
            Event::Complete {
                index,
                buffer: samples.clone()
            }
        );
        if index == 1 {
            assert_eq!(next(), Event::Marker);
        }
    }
    assert!(start.elapsed() >= Duration::from_millis(75));
    assert_eq!(next(), Event::End);
    stream.set_state(State::Paused).unwrap();
    assert_eq!(q.position(), Duration::from_millis(80));
    q.clear();
    assert_eq!(
        q.state(),
        QueueState {
            count: 0,
            index: 0,
            frames: 3840,
            state: State::Paused
        }
    );
}

#[test]
fn capture_can_refill_or_clear_from_callback() {
    let engine = Engine::new();
    let mut builder = engine
        .recorder(
            Pcm {
                channels: 1,
                capacity: 1,
                ..Pcm::default()
            },
            &[Interface::Record],
        )
        .unwrap();
    builder.endpoint(|_, block| {
        block.fill(23);
        Ok(())
    });
    let (send, events) = mpsc::channel();
    builder.on_event(move |queue, event| {
        if let Event::Complete { index, buffer } = event {
            if index == 1 {
                queue.enqueue(vec![0; 128]).unwrap();
            } else {
                queue.clear();
            }
            send.send(buffer).unwrap();
        }
    });
    let stream = builder.realize().unwrap();
    let queue = stream.queue().clone();
    queue.enqueue(vec![0; 640]).unwrap();
    stream.set_state(State::Running).unwrap();
    assert_eq!(
        events.recv_timeout(Duration::from_secs(2)).unwrap(),
        vec![23; 640]
    );
    assert_eq!(
        events.recv_timeout(Duration::from_secs(2)).unwrap(),
        vec![23; 128]
    );
    assert_eq!(queue.state().index, 0);
    drop(stream);
    assert_eq!(queue.enqueue(vec![0; 64]), Err(Error::Disconnected));
}

#[test]
fn mixer_identity_format_and_gain() {
    let e = Engine::new();
    let mix = e.create_output_mix();
    assert_eq!(
        Engine::new().player(&mix, Pcm::default(), &[]).err(),
        Some(Error::Invalid)
    );
    assert_eq!(
        e.player(&mix, Pcm::default(), &[Interface::Record]).err(),
        Some(Error::Unsupported)
    );
    assert_eq!(
        e.recorder(
            Pcm {
                format: Format::I24Packed,
                ..Pcm::default()
            },
            &[]
        )
        .err(),
        Some(Error::Invalid)
    );
    for (fmt, muted) in [
        (Format::I16, false),
        (Format::Float, false),
        (Format::Float, true),
    ] {
        let mut b = e
            .player(
                &mix,
                Pcm {
                    format: fmt,
                    ..Pcm::default()
                },
                &[Interface::Volume],
            )
            .unwrap();
        let (send, rx) = mpsc::channel();
        b.endpoint(move |_, block| {
            let _ = send.send(block.to_vec());
            Ok(())
        });
        let s = b.realize().unwrap();
        let q = s.queue();
        assert_eq!(q.set_volume(1), Err(Error::OutOfRange));
        q.set_volume(-600).unwrap();
        q.set_muted(muted);
        assert_eq!(q.enqueue(vec![0]), Err(Error::Invalid));
        let input = if fmt == Format::I16 {
            10000i16.to_le_bytes().repeat(480)
        } else {
            0.5f32.to_le_bytes().repeat(480)
        };
        q.enqueue(input).unwrap();
        s.set_state(State::Running).unwrap();
        let block = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        if fmt == Format::I16 {
            assert_eq!(block, 5012i16.to_le_bytes().repeat(480));
        } else if muted {
            assert!(block.iter().all(|n| *n == 0));
        } else {
            assert!((f32::from_le_bytes(block[0..4].try_into().unwrap()) - 0.25059).abs() < 0.0001);
        }
    }
}

#[test]
fn queue_properties_and_capture_disconnect() {
    let engine = Engine::new();
    let format = Pcm::default();
    assert!(matches!(
        engine.recorder(format, &[Interface::Record; 33]),
        Err(Error::Invalid)
    ));
    assert!(matches!(
        engine.recorder(format, &[Interface::Engine]),
        Err(Error::Unsupported)
    ));
    let mut builder = engine
        .recorder(
            format,
            &[Interface::Record, Interface::AndroidConfiguration],
        )
        .unwrap();
    let (tx, rx) = mpsc::channel();
    builder.on_event(move |_, e| tx.send(e).unwrap());
    builder.endpoint(|_, _| Err(Error::Io));
    let stream = builder.realize().unwrap();
    let queue = stream.queue();
    assert_eq!(queue.format(), format);
    assert_eq!(queue.direction(), shiraz_media::audio::Direction::Input);
    let marker = Some(Duration::from_millis(10));
    let mask = EventMask {
        marker: true,
        end: false,
    };
    queue.set_marker(marker);
    queue.set_event_mask(mask);
    assert_eq!(queue.marker(), marker);
    assert_eq!(queue.event_mask(), mask);
    assert_eq!(queue.volume(), 0);
    assert!(!queue.muted());
    assert_eq!(stream.set_state(State::Disconnected), Err(Error::Invalid));
    stream.set_state(State::Stopped).unwrap();
    stream.set_state(State::Running).unwrap();
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(2)).unwrap(),
        Event::Disconnected(Error::Io)
    );
    assert_eq!(queue.state().state, State::Disconnected);
    assert_eq!(stream.set_state(State::Running), Err(Error::Disconnected));
}
