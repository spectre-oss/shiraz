// SPDX-License-Identifier: GPL-3.0-only
use shiraz_ndk::{
    activity::NativeActivity,
    assets::AssetManager,
    configuration::{Configuration, DENSITY, ORIENTATION},
    input::*,
    looper::*,
};
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

#[test]
fn configuration_masks_and_locale() {
    let mut a = Configuration::from_locale("fa_IR.UTF-8");
    assert_eq!((a.language, a.country), (*b"fa", *b"IR"));
    assert_eq!(a.sdk_version, 32);
    assert_eq!(a.sdk_version, Configuration::default().sdk_version);
    assert_eq!(Configuration::from_locale("en-GB").country, *b"GB");
    assert_eq!(Configuration::from_locale("C").country, *b"US");
    assert_eq!(Configuration::from_locale("de").country, [0; 2]);
    a.density = 480;
    a.orientation = 2;
    let mut b = a;
    assert_eq!(a.diff(&b), 0);
    b.orientation = 1;
    b.density = 240;
    assert_eq!(a.diff(&b), ORIENTATION | DENSITY);
    b.mcc = 1;
    b.mnc = 1;
    b.country = *b"AT";
    b.touchscreen = 1;
    b.keyboard = 2;
    b.nav_hidden = 1;
    b.navigation = 1;
    b.screen_width_dp = 840;
    b.sdk_version = 27;
    b.screen_long = 2;
    b.ui_mode_night = 1;
    b.smallest_screen_width_dp = 412;
    b.layout_direction = 1;
    b.screen_round = 2;
    assert_eq!(a.diff(&b), 65535);
}

#[test]
fn asset_access_and_activity() -> std::io::Result<()> {
    let base = std::env::temp_dir().join(format!(
        "shiraz-ndk-assets-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&base)?;
    fs::write(base.join("alpha.txt"), b"hello-shiraz-ndk")?;
    fs::write(base.join("beta.bin"), b"0123456789")?;
    fs::create_dir(base.join("folder"))?;
    #[cfg(unix)]
    std::os::unix::fs::symlink(base.join("alpha.txt"), base.join("symlink"))?;
    let manager = AssetManager::from_dir(&base)?;
    let mut dir = manager.open_dir("")?;
    assert_eq!(dir.next().unwrap(), std::path::Path::new("alpha.txt"));
    assert_eq!(dir.next().unwrap(), std::path::Path::new("beta.bin"));
    assert!(dir.next().is_none());
    dir.rewind();
    assert_eq!(dir.len(), 2);
    for name in [
        "../outside",
        "folder/../beta.bin",
        "folder",
        "/beta.bin",
        "beta.bin/.",
        "beta.bin/",
        "symlink",
        "a\\b",
        "",
    ] {
        assert!(manager.open(name).is_err());
    }
    assert_eq!(
        AssetManager::from_dir(base.join("alpha.txt"))
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotADirectory
    );
    fs::write(base.join("empty"), b"")?;
    assert!(manager.open("./empty")?.is_empty());
    let large = fs::File::create(base.join("oversize"))?;
    large.set_len(256 * 1024 * 1024 + 1)?;
    assert_eq!(
        manager.open("oversize").err().unwrap().kind(),
        std::io::ErrorKind::InvalidData
    );
    drop(large);
    let mut a = manager.open("alpha.txt")?;
    assert_eq!(a.len(), 16);
    assert!(a.is_allocated());
    let mut data = [0; 5];
    a.read_exact(&mut data)?;
    assert_eq!(&data, b"hello");
    assert_eq!(a.remaining(), 11);
    assert!(a.seek(SeekFrom::Start(u64::MAX)).is_err());
    assert!(a.seek(SeekFrom::Current(i64::MIN)).is_err());
    assert_eq!(a.stream_position()?, 5);
    a.seek(SeekFrom::End(-10))?;
    let mut data = [0; 6];
    a.read_exact(&mut data)?;
    assert_eq!(&data, b"shiraz");
    let (mut file, start, len) = a.file_range()?;
    assert_eq!((start, len), (0, 16));
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    assert_eq!(a.as_bytes(), bytes);
    let mut act = NativeActivity::new(base.clone(), base.clone(), base.clone(), manager);
    assert_eq!(act.sdk_version, Configuration::default().sdk_version);
    assert!(!act.is_finished());
    act.window_format = 2;
    act.set_window_flags(5, 1);
    act.show_soft_input(1);
    assert!(act.soft_input_visible);
    assert_eq!(act.window_flags, 4);
    act.hide_soft_input(0);
    assert!(!act.soft_input_visible);
    act.finish();
    assert!(act.is_finished());
    drop(a);
    drop(file);
    fs::remove_dir_all(base)
}

#[test]
fn input_queue_order_offsets_and_history() -> Result<(), InputError> {
    let looper = Looper::prepare();
    let queue = InputQueue::default();
    let key = KeyEvent {
        info: EventInfo {
            device_id: 3,
            source: KEYBOARD,
            down_time: 1000,
            event_time: 1010,
            ..Default::default()
        },
        key_code: 29,
        scan_code: 30,
        ..Default::default()
    };
    queue.push(InputEvent::Key(key.clone()))?;
    queue.attach(&looper, 42, None).unwrap();
    let mut p = Pointer::new(7, 123.5, 456.25)?;
    p.set_axis(2, 0.8)?;
    let q = Pointer::new(9, 200., 300.)?;
    let mut m = MotionEvent::new(
        EventInfo {
            source: TOUCHSCREEN,
            action: 2,
            event_time: 2050,
            ..Default::default()
        },
        vec![p.clone(), q.clone()],
    )?;
    m.offset = [-1., 2.];
    assert!(m.add_history(1999, vec![q.clone(), p.clone()]).is_err());
    p.set_axis(0, 100.)?;
    m.add_history(2010, vec![p, q])?;
    queue.push(InputEvent::Motion(m))?;
    let ready = Poll::Ready {
        ident: 42,
        events: INPUT,
    };
    assert_eq!(looper.poll_all(Some(Duration::ZERO)), ready);
    assert!(queue.has_events());
    let event = queue.get_event().unwrap();
    assert_eq!(event.event_type(), 1);
    assert_eq!(event, InputEvent::Key(key));
    assert!(!queue.pre_dispatch(&event));
    queue.finish(event, true);
    assert_eq!(queue.last_handled(), Some(true));
    assert_eq!(looper.poll_once(Some(Duration::ZERO)), ready);
    let Some(InputEvent::Motion(m)) = queue.get_event() else {
        panic!()
    };
    assert_eq!(m.pointers().len(), 2);
    assert_eq!(m.pointers()[0].raw_x(), 123.5);
    assert_eq!(m.pointers()[1].id, 9);
    assert_eq!(m.axis(0, 0), Some(122.5));
    assert_eq!(m.axis(0, 1), Some(458.25));
    assert_eq!(m.axis(0, 2), Some(0.8));
    assert_eq!(m.history()[0].event_time, 2010);
    assert_eq!(m.historical_axis(0, 0, 0), Some(99.));
    assert_eq!(m.historical_axis(2, 0, 0), None);
    assert!(queue.get_event().is_none());
    queue.detach();
    assert_eq!(looper.poll_once(Some(Duration::ZERO)), Poll::Timeout);
    Ok(())
}

#[test]
fn joystick_and_relative_pointer() -> Result<(), InputError> {
    for (source, axes) in [
        (
            JOYSTICK,
            vec![
                (11, 0.25),
                (14, -0.8),
                (17, 0.6),
                (18, 0.9),
                (15, -1.),
                (16, 1.),
                (47, 0.5),
            ],
        ),
        (MOUSE_RELATIVE, vec![(27, 12.), (28, -7.)]),
    ] {
        let mut p = Pointer::new(1, -0.5, 0.75)?;
        for &(axis, value) in &axes {
            p.set_axis(axis, value)?;
        }
        assert!(p.set_axis(48, 1.).is_err());
        assert!(p.set_axis(0, f32::NAN).is_err());
        assert!(MotionEvent::new(EventInfo::default(), vec![p.clone(); 33]).is_err());
        let e = MotionEvent::new(
            EventInfo {
                source,
                ..Default::default()
            },
            vec![p],
        )?;
        assert_eq!(e.axis(0, 0), Some(-0.5));
        for (axis, value) in axes {
            assert_eq!(e.axis(0, axis), Some(value));
        }
    }
    Ok(())
}

#[test]
fn callbacks_wake_and_vsync() {
    let looper = Looper::default();
    let l = looper.clone();
    let source = looper
        .register(
            17,
            INPUT,
            Some(Arc::new(move |events| {
                assert_eq!(events, INPUT | HANGUP);
                l.wake();
                false
            })),
        )
        .unwrap();
    assert!(source.signal(INPUT | OUTPUT));
    assert!(source.signal(HANGUP));
    assert_eq!(looper.poll_once(None), Poll::Callback);
    assert!(!source.signal(INPUT));
    assert_eq!(looper.poll_once(None), Poll::Wake);
    let l = looper.clone();
    let worker = std::thread::spawn(move || l.wake());
    assert_eq!(looper.poll_all(Some(Duration::from_secs(2))), Poll::Wake);
    worker.join().unwrap();
    let clock = Choreographer::new(looper.clone());
    assert!(!clock.set_refresh_rate(f64::NAN));
    assert!(clock.set_refresh_rate(120.));
    let now = Instant::now();
    clock.note_vsync(now);
    let t = clock.next_frame(now + clock.period()).unwrap();
    assert_eq!(t, now + clock.period() * 2);
    let calls = Arc::new(AtomicU32::new(0));
    let count = calls.clone();
    clock
        .post_frame(Duration::ZERO, move |when| {
            assert!(when >= now && Instant::now() >= when);
            count.fetch_add(1, Ordering::Relaxed);
        })
        .unwrap();
    assert_eq!(
        looper.poll_once(Some(Duration::from_secs(1))),
        Poll::Callback
    );
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn pointer_accessors_preserve_the_original_sample() {
    let mut p = Pointer::new(8, 41., 72.).unwrap();
    let info = EventInfo {
        source: TOUCHSCREEN,
        event_time: 101,
        ..Default::default()
    };
    for i in 2..48 {
        p.set_axis(i, i as f32 * 0.1).unwrap();
    }
    assert_eq!(p.raw_y(), 72.);
    for (i, v) in [
        p.pressure(),
        p.size(),
        p.touch_major(),
        p.touch_minor(),
        p.tool_major(),
        p.tool_minor(),
        p.orientation(),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(v, p.raw_axis(i + 2));
    }
    assert_eq!(p.raw_axis(usize::MAX), 0.);
    assert_eq!(
        MotionEvent::new(info.clone(), vec![p.clone(), p.clone()]).unwrap_err(),
        InputError::DuplicateId
    );
    let mut motion = MotionEvent::new(info.clone(), vec![p.clone()]).unwrap();
    motion.add_history(90, vec![p.clone()]).unwrap();
    motion.offset = [-2., 7.];
    let history = &motion.history()[0];
    assert_eq!(history.pointers(), [p]);
    for i in 0..48 {
        let v = history.pointers()[0].raw_axis(i);
        let offset = motion.offset.get(i).copied().unwrap_or_default();
        assert_eq!(motion.historical_axis(0, 0, i), Some(v + offset));
        assert_eq!(motion.axis(0, i), Some(v + offset));
    }
    assert_eq!(motion.historical_axis(1, 0, 0), None);
    assert_eq!(motion.historical_axis(0, 1, 0), None);
    assert_eq!(motion.historical_axis(0, 0, 48), None);
    let event = InputEvent::Motion(motion);
    assert_eq!(event.info(), &info);
    assert_eq!(event.event_type(), 2);
}

#[test]
fn full_input_queue_recovers_after_a_read() {
    let q = InputQueue::default();
    let key = InputEvent::Key(KeyEvent {
        info: EventInfo {
            source: KEYBOARD,
            ..Default::default()
        },
        ..Default::default()
    });
    for _ in 0..4096 {
        q.push(key.clone()).unwrap();
    }
    assert_eq!(q.push(key.clone()), Err(InputError::QueueFull));
    let event = q.get_event().unwrap();
    assert_eq!(event.info().source, KEYBOARD);
    q.finish(event, true);
    q.push(key).unwrap();
}

#[test]
fn thread_loop_drains_callbacks_and_removes_pending_sources() {
    std::thread::spawn(|| {
        assert!(Looper::for_thread().is_none());
        let l = Looper::prepare();
        let same = Looper::for_thread().unwrap();
        let s = l.register(9, INPUT, None).unwrap();
        s.signal(OUTPUT);
        assert_eq!(same.poll_once(Some(Duration::ZERO)), Poll::Timeout);
        s.signal(INPUT);
        s.signal(HANGUP);
        assert_eq!(
            same.poll_once(Some(Duration::ZERO)),
            Poll::Ready {
                ident: 9,
                events: INPUT | HANGUP
            }
        );
        let cb = l.register(-1, INPUT, Some(Arc::new(|_| false))).unwrap();
        cb.signal(INPUT);
        assert_eq!(same.poll_all(Some(Duration::ZERO)), Poll::Timeout);
        assert!(!cb.signal(INPUT));
        l.post_at(Instant::now(), move || {
            assert!(s.signal(INPUT));
        });
        assert_eq!(same.poll_all(Some(Duration::from_millis(5))), Poll::Timeout);
        let now = Instant::now();
        let clock = Choreographer::new(l);
        clock.note_vsync(now + Duration::from_secs(1));
        assert_eq!(clock.next_frame(now), Some(now + Duration::from_secs(1)));
    })
    .join()
    .unwrap();
    let orphan = Looper::default().register(2, INPUT, None).unwrap();
    assert!(!orphan.signal(INPUT));
}

#[test]
fn memory_assets_open_without_extraction_and_keep_independent_positions() -> std::io::Result<()> {
    use std::{io::ErrorKind, path::PathBuf};
    let manager = AssetManager::from_entries([
        ("fonts/sub/b.ttf", vec![2]),
        ("fonts/z.ttf", vec![]),
        ("fonts/a.ttf", vec![7, 8, 9]),
        ("text/welcome/en.txt", b"welcome".to_vec()),
        ("welcome.txt", vec![1]),
    ])?;
    assert_eq!(
        manager.open_dir("")?.collect::<Vec<_>>(),
        [PathBuf::from("welcome.txt")]
    );
    let mut list = manager.open_dir("./fonts/")?;
    assert_eq!(list.len(), 2);
    let first = list.next().unwrap();
    assert_eq!(first, PathBuf::from("a.ttf"));
    assert_eq!(list.next().unwrap(), PathBuf::from("z.ttf"));
    assert_eq!(manager.open_dir("text")?.len(), 0);
    assert_eq!(
        manager.open_dir("absent").unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        manager.open_dir("welcome.txt").unwrap_err().kind(),
        ErrorKind::NotADirectory
    );
    assert!(manager.open("fonts/z.ttf")?.is_empty());
    assert_eq!(
        manager.open("fonts").unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        manager.open("./text/welcome/en.txt")?.as_bytes(),
        b"welcome"
    );
    let mut a = manager.open(format!("fonts/{}", first.display()))?;
    let mut b = manager.clone().open("fonts/a.ttf")?;
    drop(manager);
    assert_eq!(a.file_range().unwrap_err().kind(), ErrorKind::Unsupported);
    a.seek(SeekFrom::Start(1))?;
    let mut bytes = [0; 2];
    a.read_exact(&mut bytes)?;
    assert_eq!(bytes, [8, 9]);
    assert_eq!(b.stream_position()?, 0);
    b.read_exact(&mut bytes)?;
    assert_eq!(bytes, [7, 8]);
    assert_eq!(a.remaining(), 0);
    Ok(())
}

#[test]
fn memory_assets_reject_path_aliases_and_file_directory_conflicts() {
    for name in ["", ".", "/abs", "a/../b", "b\\c", "dir/", "nul\0x"] {
        assert!(
            AssetManager::from_entries([(name, vec![])]).is_err(),
            "{name:?}"
        );
    }
    assert!(AssetManager::from_entries([("x".repeat(4097), vec![])]).is_err());
    for (a, b) in [
        ("a", "./a"),
        ("folder/./f", "folder//f"),
        ("file", "file/child"),
        ("file/sub/f", "file"),
    ] {
        assert_eq!(
            AssetManager::from_entries([(a, vec![1]), (b, vec![])])
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::AlreadyExists
        );
    }
}
