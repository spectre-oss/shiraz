// SPDX-License-Identifier: GPL-3.0-only
use shiraz_media::{
    Error,
    codec::{Codec, Event, Release, State},
    crypto::{CryptoInfo, Mode},
    format::{BufferInfo, END_OF_STREAM, MediaFormat},
};
use shiraz_window::NativeWindow;
use std::sync::mpsc;

fn format(mime: &str) -> MediaFormat {
    let mut format = MediaFormat::new(mime);
    format.set_i32("width", 4);
    format.set_i32("height", 3);
    format
}

#[test]
fn software_codec_surface_to_surface() {
    let rgba = [112, 99, 36, 255].repeat(12);
    for mime in ["image/png", "image/webp", "image/jpeg"] {
        let mut encoder = Codec::encoder(mime).unwrap();
        encoder.configure(&format(mime)).unwrap();
        assert_eq!(encoder.input_format().unwrap().mime(), Some("image/rgba"));
        let src = encoder.create_input_surface().unwrap();
        src.post_rgba(4, 3, &rgba).unwrap();
        encoder.start().unwrap();
        assert_eq!(encoder.dequeue_input(), Err(Error::InvalidState));
        encoder.queue_surface(12500).unwrap();
        assert_eq!(encoder.queue_surface(12600), Err(Error::WouldBlock));
        let info = encoder.dequeue_output().unwrap();
        assert_eq!(info.time_us, 12500);
        let mut decoder = Codec::decoder(mime).unwrap();
        let mut f = MediaFormat::new(mime);
        f.set_size("max-input-size", info.size);
        let (send, events) = mpsc::channel();
        decoder.set_notifications(Some(send));
        decoder.configure(&f).unwrap();
        let dst = NativeWindow::new(4, 3).unwrap();
        decoder.set_output_surface(dst.clone()).unwrap();
        decoder.start().unwrap();
        decoder
            .dequeue_input()
            .unwrap()
            .copy_from_slice(encoder.output_buffer().unwrap());
        assert_eq!(decoder.dequeue_input(), Err(Error::WouldBlock));
        decoder.queue_input(info).unwrap();
        encoder.release_output(Release::Discard).unwrap();
        let out = decoder.dequeue_output().unwrap();
        assert_eq!(out.time_us, 12500);
        assert_eq!(out.size, rgba.len());
        assert_eq!(decoder.output_format().unwrap().i32("height"), Some(3));
        assert_eq!(decoder.output_format().unwrap().i32("width"), Some(4));
        decoder
            .release_output(Release::RenderAt(9_000_000_000_000))
            .unwrap();
        assert_eq!(dst.snapshot().timestamp(), 9_000_000_000_000);
        if mime == "image/jpeg" {
            assert!(
                dst.snapshot()
                    .rgba()
                    .iter()
                    .zip(&rgba)
                    .all(|(a, b)| a.abs_diff(*b) < 5)
            );
        } else {
            assert_eq!(dst.snapshot().rgba(), rgba);
        }
        assert_eq!(
            events.try_iter().collect::<Vec<_>>(),
            [
                Event::FormatChanged,
                Event::InputAvailable,
                Event::FormatChanged,
                Event::OutputAvailable(out),
                Event::InputAvailable
            ]
        );
        decoder.signal_end_of_input().unwrap();
        assert_eq!(decoder.dequeue_output().unwrap().flags, END_OF_STREAM);
        assert_eq!(decoder.state(), State::Ended);
        decoder.release_output(Release::Discard).unwrap();
        assert_eq!(decoder.dequeue_output(), Err(Error::EndOfStream));
        decoder.flush().unwrap();
        assert_eq!(decoder.state(), State::Started);
        decoder.stop().unwrap();
        assert_eq!(decoder.state(), State::Initialized);
    }
}

#[test]
fn bad_data_and_unsupported_services_do_not_publish_output() {
    assert_eq!(Codec::decoder("video/avc").err(), Some(Error::Unsupported));
    assert_eq!(
        Codec::encoder("audio/mp4a-latm").err(),
        Some(Error::Unsupported)
    );
    assert_eq!(
        Codec::persistent_input_surface(0, 3).err(),
        Some(Error::Invalid)
    );
    assert_eq!(
        Codec::by_name("platform.proprietary").err(),
        Some(Error::Unsupported)
    );
    let mut decoder = Codec::by_name("shiraz.png.decoder").unwrap();
    assert_eq!(decoder.name(), "shiraz.png.decoder");
    assert_eq!(decoder.start(), Err(Error::InvalidState));
    decoder.configure(&format("image/png")).unwrap();
    decoder.start().unwrap();
    let info = BufferInfo {
        size: 16,
        ..BufferInfo::default()
    };
    decoder.dequeue_input().unwrap()[..16].fill(42);
    assert_eq!(
        decoder.queue_input(BufferInfo {
            offset: usize::MAX,
            ..info
        }),
        Err(Error::OutOfRange)
    );
    let encrypted = CryptoInfo::new([0; 16], [1; 16], Mode::AesCtr, None, &[16]).unwrap();
    assert_eq!(
        decoder.queue_secure_input(info, &encrypted),
        Err(Error::Unsupported)
    );
    assert_eq!(decoder.queue_input(info), Err(Error::Malformed));
    assert_eq!(decoder.dequeue_output(), Err(Error::WouldBlock));
    assert_eq!(decoder.input_buffer().unwrap()[0], 42);
    decoder.flush().unwrap();
    assert_eq!(decoder.input_buffer(), Err(Error::InvalidState));
}

#[test]
fn encode_clear_buffer_with_parameters() {
    let mut codec = Codec::encoder("image/png").unwrap();
    codec.configure(&format("image/png")).unwrap();
    let mut p = MediaFormat::default();
    p.set_i32("quality", 101);
    assert_eq!(codec.set_parameters(&p), Err(Error::OutOfRange));
    p.set_i32("quality", 75);
    codec.set_parameters(&p).unwrap();
    codec.start().unwrap();
    codec.dequeue_input().unwrap().fill(255);
    let meta = CryptoInfo::new([0; 16], [0; 16], Mode::Clear, Some(&[48]), &[0]).unwrap();
    let info = BufferInfo {
        size: 48,
        time_us: 51,
        flags: END_OF_STREAM,
        offset: 0,
    };
    codec.queue_secure_input(info, &meta).unwrap();
    assert_eq!(codec.dequeue_output().unwrap().time_us, 51);
    assert!(codec.output_buffer().unwrap().starts_with(b"\x89PNG"));
}

#[test]
fn persistent_producer_survives_encoder_changes_and_rejects_double_attachment() {
    let source = Codec::persistent_input_surface(4, 3).unwrap();
    let rgba = [77, 12, 88, 255].repeat(12);
    source.post_rgba(4, 3, &rgba).unwrap();
    let encoder = || {
        let mut codec = Codec::encoder("image/png").unwrap();
        codec.configure(&format("image/png")).unwrap();
        codec
    };
    let mut first = encoder();
    let mut second = encoder();
    first.set_input_surface(source.clone()).unwrap();
    first.set_input_surface(source.clone()).unwrap();
    assert_eq!(second.set_input_surface(source.clone()), Err(Error::Busy));
    first.start().unwrap();
    first.queue_surface(12).unwrap();
    let encoded = first.output_buffer().unwrap().to_vec();
    first.stop().unwrap();

    second.set_input_surface(source.clone()).unwrap();
    second.start().unwrap();
    second.queue_surface(55).unwrap();
    assert_eq!(second.output_buffer().unwrap(), encoded);
    assert_eq!(second.dequeue_output().unwrap().time_us, 55);
    drop(second);
    source.resize(3, 4).unwrap();
    let mut third = encoder();
    assert_eq!(third.set_input_surface(source.clone()), Err(Error::Invalid));
    source.resize(4, 3).unwrap();
    third.set_input_surface(source).unwrap();
}

#[test]
fn invalid_states_sizes_and_retry_after_failed_submissions() -> shiraz_media::Result<()> {
    let mut dec = Codec::decoder("image/png")?;
    let mut cfg = format("image/png");
    let source = NativeWindow::new(4, 3).unwrap();
    assert_eq!(dec.input_format().err(), Some(Error::InvalidState));
    assert_eq!(dec.output_format().err(), Some(Error::InvalidState));
    assert_eq!(dec.configure(&format("image/jpeg")), Err(Error::Invalid));
    assert_eq!(dec.set_parameters(&cfg), Err(Error::InvalidState));
    assert_eq!(
        dec.set_input_surface(source.clone()),
        Err(Error::InvalidState)
    );
    assert_eq!(
        dec.set_output_surface(source.clone()),
        Err(Error::InvalidState)
    );
    assert_eq!(dec.dequeue_output(), Err(Error::InvalidState));
    assert_eq!(dec.dequeue_input(), Err(Error::InvalidState));
    assert_eq!(dec.stop(), Err(Error::InvalidState));
    assert_eq!(dec.flush(), Err(Error::InvalidState));
    for size in [-1, 0, 64 * 1024 * 1024 + 1] {
        cfg.set_i32("max-input-size", size);
        assert!(dec.configure(&cfg).is_err());
    }
    cfg.set_i32("max-input-size", 64);
    dec.configure(&cfg)?;
    assert_eq!(dec.configure(&cfg), Err(Error::InvalidState));
    assert_eq!(dec.set_parameters(&cfg), Err(Error::Unsupported));
    assert_eq!(dec.create_input_surface().err(), Some(Error::InvalidState));
    dec.start()?;
    assert_eq!(
        dec.queue_input(BufferInfo::default()),
        Err(Error::InvalidState)
    );
    assert_eq!(dec.dequeue_input()?.len(), 64);
    assert_eq!(dec.signal_end_of_input(), Err(Error::InvalidState));
    dec.queue_input(BufferInfo {
        flags: END_OF_STREAM,
        ..BufferInfo::default()
    })?;
    assert_eq!(dec.dequeue_output()?.size, 0);
    dec.release_output(Release::Render)?;
    dec.stop()?;

    let mut enc = Codec::by_name("shiraz.png.encoder")?;
    enc.configure(&cfg)?;
    enc.start()?;
    enc.dequeue_input()?.fill(11);
    let mut info = BufferInfo {
        size: 47,
        ..BufferInfo::default()
    };
    assert_eq!(enc.queue_input(info), Err(Error::Invalid));
    info.size = 48;
    info.flags = shiraz_media::format::CODEC_CONFIG;
    assert_eq!(enc.queue_input(info), Err(Error::Unsupported));
    info.flags = 0;
    let crypto = CryptoInfo::new([0; 16], [0; 16], Mode::Clear, Some(&[47]), &[0])?;
    assert_eq!(enc.queue_secure_input(info, &crypto), Err(Error::Invalid));
    enc.queue_input(info)?;
    enc.stop()?;
    enc.configure(&cfg)?;
    enc.set_input_surface(source.clone())?;
    enc.start()?;
    source.resize(3, 4).unwrap();
    assert_eq!(enc.queue_surface(0), Err(Error::Invalid));
    source.resize(4, 3).unwrap();
    enc.queue_surface(0)
}

#[test]
fn failed_render_is_retryable_and_never_partially_posts() -> shiraz_media::Result<()> {
    let mut encoder = Codec::encoder("image/png")?;
    encoder.configure(&format("image/png"))?;
    encoder.start()?;
    encoder.dequeue_input()?.fill(0xff);
    encoder.queue_input(BufferInfo {
        size: 48,
        ..BufferInfo::default()
    })?;
    let info = encoder.dequeue_output()?;
    for mime in ["image/jpeg", "image/png"] {
        let mut decoder = Codec::decoder(mime)?;
        let mut cfg = format(mime);
        cfg.set_size("max-input-size", info.size);
        decoder.configure(&cfg)?;
        decoder.start()?;
        decoder
            .dequeue_input()?
            .copy_from_slice(encoder.output_buffer()?);
        if mime == "image/jpeg" {
            assert_eq!(decoder.queue_input(info), Err(Error::Invalid));
            continue;
        }
        decoder.queue_input(info)?;
        assert_eq!(
            decoder.release_output(Release::Render),
            Err(Error::InvalidState)
        );
        let target = NativeWindow::new(3, 4).unwrap();
        decoder.set_output_surface(target.clone())?;
        assert_eq!(decoder.release_output(Release::Render), Err(Error::Invalid));
        assert_eq!(decoder.output_buffer()?, [255; 48]);
        target.resize(4, 3).unwrap();
        let lock = target.lock().unwrap();
        assert_eq!(decoder.release_output(Release::Render), Err(Error::Busy));
        assert_eq!(target.snapshot().rgba(), [0; 48]);
        drop(lock);
        decoder.release_output(Release::Render)?;
        assert_eq!(target.snapshot().rgba(), [255; 48]);
        assert_eq!(decoder.output_buffer(), Err(Error::WouldBlock));
    }
    Ok(())
}
