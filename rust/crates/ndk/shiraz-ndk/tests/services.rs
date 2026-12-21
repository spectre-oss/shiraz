// SPDX-License-Identifier: GPL-3.0-only
use shiraz_ndk::{log::*, system::*};
use std::io::Cursor;
use std::sync::{Arc, Mutex};

#[test]
fn log_filter_hooks_and_reentrancy() {
    let log = Arc::new(Log::default());
    let weak = Arc::downgrade(&log);
    let records = Arc::new(Mutex::new(Vec::new()));
    let output = records.clone();
    log.set_logger(Some(Arc::new(move |message| {
        output.lock().unwrap().push(message.to_string());
        if message.text == "event 12" {
            weak.upgrade()
                .unwrap()
                .write(Priority::Debug, "nested", "ok");
        }
    })));
    assert_eq!(log.write(Priority::Debug, "", "hidden"), 6);
    assert!(records.lock().unwrap().is_empty());
    assert_eq!(log.set_minimum(Priority::Debug), Priority::Default);
    assert_eq!(log.minimum(), Priority::Debug);
    assert!(!log.is_loggable(Priority::Silent, Priority::Info));
    log.set_default_tag("test");
    log.buf_write(
        Buffer::System,
        Priority::Info,
        "",
        format_args!("event {}", 12),
    );
    log.write_message(Message {
        priority: Priority::Warn,
        tag: "Shiraz".into(),
        location: Some(("file.rs".into(), 88)),
        text: "problem".into(),
        ..Message::default()
    });
    let aborted = Arc::new(Mutex::new(String::new()));
    let result = aborted.clone();
    log.set_aborter(Some(Arc::new(move |s| *result.lock().unwrap() = s.into())));
    log.assertion_failed(Some("size > 0"), "app", None);
    assert_eq!(&*aborted.lock().unwrap(), "Assertion failed: size > 0");
    assert_eq!(
        &*records.lock().unwrap(),
        &[
            "I/test: event 12",
            "D/nested: ok",
            "W/Shiraz (file.rs:88): problem",
            "F/app: Assertion failed: size > 0"
        ]
    );
    log.set_logger(None);
    log.set_aborter(None);
}

#[test]
fn workload_validation_and_reset() -> Result<(), InvalidHint> {
    assert!(HintSession::new(&[], 1).is_err());
    assert!(HintSession::new(&[1], 0).is_err());
    let mut config = SessionConfig::default();
    assert!(config.create_session().is_err());
    config.set_threads(&[1, 2])?;
    config.set_target(HintSession::PREFERRED_RATE_NS)?;
    config.prefer_power_efficiency = true;
    let mut s = config.create_session()?;
    assert!(s.config().prefer_power_efficiency);
    s.set_threads(&[3])?;
    assert!(s.set_threads(&[]).is_err());
    assert_eq!(s.config().threads(), [3]);
    s.prefer_power_efficiency(false);
    assert_eq!(config.threads(), [1, 2]);
    s.set_target(1000)?;
    assert_eq!(s.config().target(), 1000);
    s.report_actual(500)?;
    assert!(s.report_actual(-10).is_err());
    assert_eq!(s.last_work().unwrap().total_ns, 500);
    let work = WorkDuration {
        start_timestamp_ns: 10,
        total_ns: 980,
        cpu_ns: 400,
        gpu_ns: 700,
    };
    s.report(work)?;
    assert_eq!(s.last_work(), Some(work));
    s.reset();
    assert!(s.last_work().is_none());
    Ok(())
}

#[test]
fn thermal_listeners_and_bounds() {
    let mut t = ThermalManager::default();
    assert_eq!(t.status(), ThermalStatus::None);
    assert_eq!(ThermalManager::THRESHOLDS[2], (ThermalStatus::Severe, 1.0));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let status = seen.clone();
    let l: Listener = Arc::new(move |s| status.lock().unwrap().push(s));
    assert!(t.register(l.clone()));
    assert!(!t.register(l.clone()));
    t.update(ThermalStatus::Moderate, 0.86);
    t.update(ThermalStatus::Moderate, 0.89);
    assert_eq!(t.headroom(60), 0.89);
    assert!(t.headroom(-1).is_nan() && t.headroom(61).is_nan());
    assert!(t.unregister(&l));
    assert!(!t.unregister(&l));
    t.update(ThermalStatus::None, 0.);
    assert_eq!(*seen.lock().unwrap(), [ThermalStatus::Moderate]);
}

#[test]
fn directory_obb_and_footer() {
    let dir = std::env::temp_dir();
    let mut storage = StorageManager::default();
    assert_eq!(storage.mount(&dir), ObbState::Mounted);
    assert_eq!(storage.mount(&dir), ObbState::AlreadyMounted);
    assert_eq!(storage.mounted_path(&dir), Some(dir.as_path()));
    assert!(storage.is_mounted(&dir));
    assert_eq!(storage.unmount(&dir), ObbState::Unmounted);
    assert_eq!(storage.unmount(&dir), ObbState::NotMounted);
    assert_eq!(
        storage.mount(&std::env::current_exe().unwrap()),
        ObbState::CouldNotMount
    );

    let mut file = b"payload".to_vec();
    let package = b"org.example.demo";
    for n in [1u32, 42, 3, package.len() as u32] {
        file.extend(n.to_le_bytes());
    }
    file.extend(package);
    file.extend((16 + package.len() as u32).to_le_bytes());
    file.extend(0x01039983u32.to_le_bytes());
    let info = ObbInfo::scan(Cursor::new(&file)).unwrap();
    assert_eq!(info.version, 42);
    assert_eq!(info.flags, 3);
    assert_eq!(info.package_name, "org.example.demo");
    for n in 0..file.len() {
        assert!(ObbInfo::scan(Cursor::new(&file[..n])).is_err());
    }
    file[19..23].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(ObbInfo::scan(Cursor::new(&file)).is_err());
    file[19..23].copy_from_slice(&1u32.to_le_bytes());
    let pos = file.len() - 8;
    file[pos..pos + 4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(ObbInfo::scan(Cursor::new(&file)).is_err());
}

#[test]
fn log_priority_letters_and_assertion_messages() {
    for (priority, expected) in [
        (Priority::Verbose, 'V'),
        (Priority::Silent, 'S'),
        (Priority::Error, 'E'),
        (Priority::Unknown, '?'),
    ] {
        let message = Message {
            priority,
            tag: "ndk".into(),
            text: "example".into(),
            ..Default::default()
        };
        assert_eq!(message.to_string(), format!("{expected}/ndk: example"));
    }
    let log = Log::default();
    let messages = Arc::new(Mutex::new(Vec::new()));
    let output = messages.clone();
    log.set_logger(Some(Arc::new(move |message| {
        assert_eq!(message.priority, Priority::Fatal);
        output.lock().unwrap().push(message.text.clone());
    })));
    let aborted = Arc::new(Mutex::new(Vec::new()));
    let aborted_out = aborted.clone();
    log.set_aborter(Some(Arc::new(move |message| {
        aborted_out.lock().unwrap().push(message.to_owned())
    })));
    log.assertion_failed(Some("condition"), "test", Some("message"));
    log.assertion_failed(None, "test", None);
    assert_eq!(
        &*messages.lock().unwrap(),
        &["message", "Unspecified assertion failed"]
    );
    assert_eq!(*messages.lock().unwrap(), *aborted.lock().unwrap());
}
