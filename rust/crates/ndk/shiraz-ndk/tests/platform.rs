// SPDX-License-Identifier: GPL-3.0-only
use shiraz_ndk::{
    font::{Font, FontIterator},
    looper::{INPUT, Looper, Poll},
    nnapi::Memory,
    sensor::{Error as SensorError, Event, Manager, Sensor},
    shared_memory::{Access, Error, SharedMemory},
    trace::{Kind, Trace},
    window::buffer::{CPU_READ, CPU_WRITE, Descriptor, HardwareBuffer},
};
use std::{path::Path, thread, time::Duration};

#[test]
fn shared_memory_preserves_existing_mappings_and_restricts_future_ones() {
    assert_eq!(SharedMemory::new(None, 0).err(), Some(Error::InvalidSize));
    let region = SharedMemory::new(Some("sample"), 32).unwrap();
    let alias = region.clone();
    assert_eq!(alias.name(), "sample");
    let writer = alias.map(4..12, Access::ReadWrite).unwrap();
    let reader = region.map(4..12, Access::Read).unwrap();
    assert_eq!(reader.write(0, &[1]), Err(Error::PermissionDenied));
    assert_eq!(reader.read(usize::MAX, &mut [0]), Err(Error::OutOfRange));
    region.restrict(Access::Read).unwrap();
    assert_eq!(
        alias.restrict(Access::ReadWrite),
        Err(Error::PermissionDenied)
    );
    assert_eq!(
        alias.map(0..32, Access::Write).err(),
        Some(Error::PermissionDenied)
    );
    thread::spawn(move || writer.write(0, b"12345678"))
        .join()
        .unwrap()
        .unwrap();
    assert_eq!(Memory::from_mapping(&reader).unwrap().bytes(), b"12345678");
    alias.restrict(Access::None).unwrap();
    assert_eq!(
        region.map(0..1, Access::Read).err(),
        Some(Error::PermissionDenied)
    );
    let mut bytes = [0; 4];
    reader.read(4, &mut bytes).unwrap();
    assert_eq!(&bytes, b"5678");
}

#[test]
fn cpu_buffer_snapshot_requires_read_access() {
    let b = HardwareBuffer::allocate(Descriptor::rgba(1, 1, CPU_READ | CPU_WRITE)).unwrap();
    b.write(None).unwrap().copy_from_slice(&[42, 0, 0, 0]);
    let memory = Memory::from_hardware_buffer(&b).unwrap();
    b.write(None).unwrap()[0] = 99;
    assert_eq!(memory.bytes(), [42, 0, 0, 0]);
    let denied = HardwareBuffer::allocate(Descriptor::rgba(1, 1, CPU_WRITE)).unwrap();
    assert!(Memory::from_hardware_buffer(&denied).is_err());
}

#[test]
fn empty_sensor_manager_does_not_invent_devices() {
    let l = Looper::default();
    let m = Manager::system(Some("app"));
    assert!(m.sensors().is_empty());
    assert_eq!(
        m.create_queue(&l, -1, None).err(),
        Some(SensorError::Invalid)
    );
    let q = m.create_queue(&l, 0, None).unwrap();
    assert_eq!(q.enable(3), Err(SensorError::Unavailable));
    assert!(!q.has_events());
    assert_eq!(q.events(8), vec![]);
}
fn sensor() -> Sensor {
    Sensor {
        id: 1,
        name: "virtual".into(),
        vendor: "test".into(),
        kind: 1,
        wake_up: false,
        resolution: 0.1,
        min_delay: Duration::from_millis(5),
    }
}
fn sample(ms: u64) -> Event {
    Event {
        sensor_id: 1,
        timestamp_ns: ms * 1_000_000,
        values: vec![0., 9.81, 0.],
        accuracy: 3,
    }
}

#[test]
fn independent_sensor_rates_and_looper_readiness() {
    let m = Manager::with_sensors(vec![sensor()]).unwrap();
    let l = Looper::default();
    assert_eq!(m.default_sensor(1, Some(false)), Some(&sensor()));
    assert_eq!(m.default_sensor(1, Some(true)), None);
    let q = m.create_queue(&l, 71, None).unwrap();
    let slow = m.create_queue(&Looper::default(), 2, None).unwrap();
    q.enable(1).unwrap();
    slow.enable(1).unwrap();
    slow.set_rate(1, Duration::from_millis(20)).unwrap();
    assert_eq!(m.publish(sample(0)), Ok(2));
    assert_eq!(m.publish(sample(4)), Ok(0));
    assert_eq!(m.publish(sample(6)), Ok(1));
    assert_eq!(m.publish(sample(20)), Ok(2));
    let poll = || l.poll_once(Some(Duration::ZERO));
    assert_eq!(
        poll(),
        Poll::Ready {
            ident: 71,
            events: INPUT
        }
    );
    assert_eq!(q.events(1), [sample(0)]);
    assert_eq!(
        poll(),
        Poll::Ready {
            ident: 71,
            events: INPUT
        }
    );
    assert_eq!(q.events(5), [sample(6), sample(20)]);
    assert_eq!(slow.events(5), [sample(0), sample(20)]);
    q.disable(1).unwrap();
    assert_eq!(m.publish(sample(40)), Ok(1));
    drop(slow);
    assert_eq!(m.publish(sample(60)), Ok(0));
    assert_eq!(poll(), Poll::Timeout);
}

#[test]
fn trace_guards_and_async_threads() {
    let off = Trace::default();
    assert!(!off.enabled());
    off.counter("x", 100);
    assert!(off.drain().is_empty());
    let t = Trace::recording(5);
    t.counter("evicted", 0);
    {
        let _guard = t.section("scope");
        t.begin_async("task", 5);
        let other = t.clone();
        thread::spawn(move || other.end_async("task", 5))
            .join()
            .unwrap();
        t.counter("count", 42);
    }
    let events = t.drain();
    assert_eq!(
        events.iter().map(|e| e.kind).collect::<Vec<_>>(),
        [
            Kind::Begin,
            Kind::AsyncBegin(5),
            Kind::AsyncEnd(5),
            Kind::Counter(42),
            Kind::End
        ]
    );
    assert_ne!(events[1].thread, events[2].thread);
    assert_eq!(events[0].label, events[4].label);
}

#[test]
fn system_font_lifetimes_and_bounds() {
    assert!(Font::from_bytes(Path::new("bad.ttf"), b"abc", 0).is_none());
    let mut it = FontIterator::open();
    assert!(it.len() <= 4096);
    let Some(first) = it.next() else {
        // A minimal build environment may have no platform fonts.
        assert_eq!(FontIterator::open().count(), 0);
        return;
    };
    for font in it.by_ref() {
        assert!((1..=1000).contains(&font.weight));
        assert!(font.path.is_absolute() && font.path.is_file());
        assert!(
            font.axes
                .iter()
                .all(|axis| axis.minimum <= axis.value && axis.value <= axis.maximum)
        );
    }
    assert_eq!(it.next(), None);
    drop(it);
    assert!(first.path.is_file());
    assert_eq!(FontIterator::open().next().unwrap(), first);
}

#[test]
fn invalid_submissions_and_backpressure_keep_the_newest_sensor_samples() {
    assert_eq!(
        Manager::with_sensors(vec![sensor(), sensor()]).err(),
        Some(SensorError::Invalid)
    );
    let m = Manager::with_sensors(vec![sensor()]).unwrap();
    let q = m.create_queue(&Looper::default(), 0, None).unwrap();
    q.enable(1).unwrap();
    assert_eq!(
        m.publish(Event {
            sensor_id: 22,
            ..sample(0)
        }),
        Err(SensorError::Unavailable)
    );
    for values in [vec![], vec![1.; 17], vec![f32::NAN]] {
        assert_eq!(
            m.publish(Event {
                values,
                ..sample(0)
            }),
            Err(SensorError::Invalid)
        );
    }
    for i in 0..1030 {
        assert_eq!(m.publish(sample(i * 5)), Ok(1));
    }
    assert_eq!(q.dropped(), 6);
    assert_eq!(q.events(1), [sample(30)]);
    assert_eq!(q.events(2048).last(), Some(&sample(5145)));
}
