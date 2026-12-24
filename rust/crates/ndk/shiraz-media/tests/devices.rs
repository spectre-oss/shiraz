// SPDX-License-Identifier: GPL-3.0-only
use shiraz_media::{Error, Result, camera::*, crypto::*, midi, openmax::*};
use shiraz_window::{NativeWindow, reader::ImageReader};
use std::sync::{Arc, Mutex};

#[test]
fn midi_loopback_flush_and_timestamp() -> Result<()> {
    let dev = midi::Device::default();
    assert_eq!(midi::Device::INPUT_PORTS, 1);
    assert_eq!(midi::Device::OUTPUT_PORTS, 1);
    assert_eq!(midi::Device::DEVICE_TYPE_VIRTUAL, 2);
    assert_eq!(midi::Device::DEFAULT_PROTOCOL, 1);
    assert!(dev.input(1).is_err());
    let input = dev.input(0)?;
    let output = dev.output(0)?;
    drop(dev);
    let note = [0x90, 0x3c, 0x7f];
    assert_eq!(input.send_at(&note, 123456789)?, 3);
    let mut buffer = [0; 16];
    assert_eq!(
        output.receive_into(&mut buffer),
        Some((midi::Opcode::Data, 123456789, 3))
    );
    assert_eq!(buffer[..3], note);
    let sender = std::thread::spawn(move || {
        input.send(&note).unwrap();
        input.flush();
    });
    sender.join().unwrap();
    let flush = output.receive().unwrap();
    assert!(flush.timestamp > 0 && flush.opcode == midi::Opcode::Flush && flush.data.is_empty());
    assert!(output.receive().is_none());
    Ok(())
}

#[test]
fn typed_camera_metadata_and_targets() -> Result<()> {
    let mut manager = Manager::default();
    assert_eq!(manager.ids().len(), 0);
    assert!(matches!(manager.open("0"), Err(Error::Disconnected)));
    assert_eq!(manager.characteristics("0"), Err(Error::Disconnected));
    let cb: Availability = Arc::new(|_, _| {});
    manager.register(cb.clone())?;
    manager.unregister(&cb)?;
    let mut request = CaptureRequest::default();
    for (tag, entry) in [
        Entry::Byte(vec![1, 2]),
        Entry::I32(vec![60]),
        Entry::Float(vec![1.5]),
        Entry::I64(vec![33_333_333]),
        Entry::Double(vec![2.5]),
        Entry::Rational(vec![Rational {
            numerator: 30,
            denominator: 1,
        }]),
    ]
    .into_iter()
    .enumerate()
    {
        request.metadata.set(tag as u32 + 100, entry);
    }
    let copy = request.clone();
    request.metadata.set(103, Entry::I64(vec![0]));
    assert_eq!(
        copy.metadata.tags().collect::<Vec<_>>(),
        [100, 101, 102, 103, 104, 105]
    );
    assert_eq!(copy.metadata.get(103)?, &Entry::I64(vec![33_333_333]));
    assert!(matches!(copy.metadata.get(105)?,Entry::Rational(v) if v[0].numerator==30));
    assert!(!copy.metadata.is_logical_multi_camera());
    let w = NativeWindow::new(1, 1).unwrap();
    request.targets.add(&w);
    request.targets.add(&w.clone());
    assert_eq!(request.targets.windows().len(), 1);
    request.targets.remove(&w);
    assert!(!request.targets.contains(&w));
    Ok(())
}

#[test]
fn capture_to_reader_and_disconnection() -> Result<()> {
    let mut mgr = Manager::default();
    let events = Arc::new(Mutex::new(Vec::new()));
    let record = events.clone();
    mgr.register(Arc::new(move |id, on| {
        record.lock().unwrap().push((id.to_string(), on))
    }))?;
    mgr.connect(
        "rust",
        Metadata::default(),
        Arc::new(|request| {
            assert_eq!(request.metadata.get(5)?, &Entry::Byte(vec![5]));
            Ok(CaptureFrame {
                width: 2,
                height: 1,
                rgba: vec![0, 20, 40, 255, 1, 2, 3, 255],
            })
        }),
    )?;
    let camera = mgr.open("rust")?;
    let reader = ImageReader::new(2, 1, 2).unwrap();
    let mut request = camera.request(1)?;
    request.targets.add(&reader.window());
    let mut params = Metadata::default();
    params.set(5, Entry::Byte(vec![5]));
    let mut session = camera.session(request.targets.clone(), Some(params))?;
    assert_eq!(session.capture(std::slice::from_ref(&request))?, 1);
    let img = reader.acquire_next().unwrap();
    assert_eq!(img.plane(0).unwrap().data[1], 20);
    assert_eq!(session.set_repeating(request.clone())?, 2);
    assert_eq!(session.tick()?, 2);
    session.stop_repeating()?;
    assert_eq!(session.tick(), Err(Error::InvalidState));
    session.set_repeating(request)?;
    session.abort_captures()?;
    mgr.disconnect("rust")?;
    assert_eq!(session.tick(), Err(Error::Disconnected));
    assert_eq!(
        *events.lock().unwrap(),
        [("rust".to_owned(), true), ("rust".to_owned(), false)]
    );
    session.close();
    assert!(matches!(session.device(), Err(Error::Closed)));
    Ok(())
}

#[test]
fn engine_lifetime_and_unsupported_interfaces() -> Result<()> {
    assert_eq!(ENGINE_INTERFACES, [Interface::Object, Interface::Engine]);
    assert!(matches!(
        Object::create_engine(&[Interface::Play]),
        Err(Error::Unsupported)
    ));
    let mut engine = Object::create_engine(&[])?;
    assert_eq!(engine.state(), State::Unrealized);
    assert!(engine.interface(Interface::Engine).is_err());
    engine.realize();
    let mut mix = engine
        .interface(Interface::Engine)?
        .create_output_mix(&[Interface::OutputMix])?;
    mix.realize();
    mix.interface(Interface::OutputMix)?;
    assert!(matches!(
        engine.create_media_player(),
        Err(Error::Unsupported)
    ));
    engine.suspend()?;
    engine.resume()?;
    assert_eq!(engine.state(), State::Realized);
    Ok(())
}

#[test]
fn crypto_metadata_without_fabricated_provider() -> Result<()> {
    let uuid = [0; 16];
    assert!(!NoProvider.supports(&uuid, None));
    assert!(!NoProvider.requires_secure_decoder("audio/raw"));
    assert!(matches!(
        NoProvider.create_crypto(&uuid, &[]),
        Err(Error::Unsupported)
    ));
    assert!(matches!(
        NoProvider.create_drm(&uuid),
        Err(Error::Unsupported)
    ));
    let mut info = CryptoInfo::new([1; 16], [2; 16], Mode::AesCtr, None, &[3, 4])?;
    info.pattern = Pattern {
        encrypt_blocks: 3,
        skip_blocks: 1,
    };
    assert_eq!(info.subsamples(), 2);
    assert_eq!(info.clear_bytes(), [0, 0]);
    assert_eq!(info.encrypted_bytes(), [3, 4]);
    assert_eq!(info.mode(), Mode::AesCtr);
    assert_eq!(info.key(), &[1; 16]);
    assert_eq!(info.iv(), &[2; 16]);
    assert!(CryptoInfo::new(uuid, uuid, Mode::Clear, None, &[]).is_err());
    assert!(CryptoInfo::new(uuid, uuid, Mode::Clear, Some(&[1]), &[usize::MAX]).is_err());
    assert!(CryptoInfo::new(uuid, uuid, Mode::Clear, Some(&[]), &[1]).is_err());
    Ok(())
}

#[test]
fn one_capture_reaches_all_outputs_or_none() -> Result<()> {
    let source: Source = Arc::new(|_| {
        Ok(CaptureFrame {
            width: 1,
            height: 1,
            rgba: vec![10, 20, 30, 255],
        })
    });
    let mut m = Manager::default();
    m.connect("camera0", Metadata::default(), source.clone())?;
    assert_eq!(
        m.connect("camera0", Metadata::default(), source),
        Err(Error::Invalid)
    );
    let available: Availability = Arc::new(|id, ready| {
        assert_eq!(id, "camera0");
        assert!(ready);
    });
    m.register(available.clone())?;
    assert_eq!(m.register(available.clone()), Err(Error::Invalid));
    m.unregister(&available)?;
    let camera = m.open("camera0")?;
    assert_eq!(camera.id(), "camera0");
    assert!(matches!(
        camera.session(Targets::default(), None),
        Err(Error::Unsupported)
    ));
    let first = ImageReader::new(1, 1, 1).unwrap();
    let second = ImageReader::new(1, 1, 1).unwrap();
    let a = first.window();
    let b = second.window();
    let c = b.clone();
    first.set_listener(Some(Arc::new(move |reader| {
        assert_eq!(
            reader.window().snapshot().timestamp(),
            c.snapshot().timestamp()
        );
        assert_eq!(c.snapshot().rgba(), [10, 20, 30, 255]);
    })));
    let mut request = camera.request(1)?;
    request.targets.add(&a);
    request.targets.add(&b);
    let mut session = camera.session(request.targets.clone(), None)?;
    assert_eq!(session.capture(&[]), Err(Error::Invalid));
    assert_eq!(session.capture(&[camera.request(1)?]), Err(Error::Invalid));
    let revision = a.revision();
    let lock = b.lock().unwrap();
    assert_eq!(
        session.capture(std::slice::from_ref(&request)),
        Err(Error::WouldBlock)
    );
    drop(lock);
    b.post_rgba(1, 1, &[1; 4]).unwrap();
    b.post_rgba(1, 1, &[2; 4]).unwrap();
    assert_eq!(
        session.capture(std::slice::from_ref(&request)),
        Err(Error::WouldBlock)
    );
    assert_eq!(a.revision(), revision);
    assert!(matches!(
        first.acquire_next(),
        Err(shiraz_window::Error::NoBuffer)
    ));
    drop(second.acquire_next().unwrap());
    session.capture(std::slice::from_ref(&request))?;
    assert_eq!(
        first.acquire_next().unwrap().timestamp(),
        b.snapshot().timestamp()
    );
    b.resize(2, 2).unwrap();
    assert_eq!(
        session.capture(std::slice::from_ref(&request)),
        Err(Error::Invalid)
    );
    drop(second);
    b.resize(1, 1).unwrap();
    assert_eq!(session.capture(&[request]), Err(Error::Closed));
    camera.close();
    assert!(matches!(session.device(), Err(Error::Closed)));
    Ok(())
}

#[test]
fn openmax_state_notifications_are_ordered() -> Result<()> {
    let mut engine = Object::create_engine(&[Interface::Engine])?;
    let states = Arc::new(Mutex::new(Vec::new()));
    let record = states.clone();
    engine.on_state(move |s| record.lock().unwrap().push(s));
    assert_eq!(engine.suspend(), Err(Error::InvalidState));
    assert_eq!(engine.resume(), Err(Error::InvalidState));
    engine.realize();
    assert!(matches!(
        engine.interface(Interface::Volume),
        Err(Error::Unsupported)
    ));
    engine.suspend()?;
    engine.resume()?;
    assert_eq!(
        *states.lock().unwrap(),
        [State::Realized, State::Suspended, State::Realized]
    );
    Ok(())
}

#[test]
fn camera_orientation_follows_fold_state() -> Result<()> {
    let mut metadata = Metadata::default();
    metadata.set(SENSOR_ORIENTATION, Entry::I32(vec![90]));
    assert_eq!(metadata.sensor_orientation(DEVICE_STATE_FOLDED)?, 90);
    let mut manager = Manager::default();
    let source: Source = Arc::new(|_| Err(Error::Unsupported));
    for malformed in [
        Entry::I32(vec![0, 90]),
        Entry::I64(vec![]),
        Entry::I64(vec![0, 90, 4]),
        Entry::I64(vec![0, 45]),
    ] {
        metadata.set(INFO_DEVICE_STATE_ORIENTATIONS, malformed);
        assert_eq!(
            manager.connect("test", metadata.clone(), source.clone()),
            Err(Error::Malformed)
        );
        assert_eq!(manager.ids().len(), 0);
    }
    metadata.set(
        INFO_DEVICE_STATE_ORIENTATIONS,
        Entry::I64(vec![0, 90, 4, 270]),
    );
    manager.connect("test", metadata, source)?;
    let c = manager.characteristics("test")?;
    assert_eq!(c.sensor_orientation(DEVICE_STATE_NORMAL)?, 90);
    assert_eq!(c.sensor_orientation(DEVICE_STATE_FOLDED)?, 270);
    assert_eq!(c.sensor_orientation(2), Err(Error::NotFound));
    Ok(())
}
