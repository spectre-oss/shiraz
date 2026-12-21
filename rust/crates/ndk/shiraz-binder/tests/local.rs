// SPDX-License-Identifier: GPL-3.0-only
use shiraz_binder::{binder::Process, *};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

struct Echo;
impl Service for Echo {
    fn transact(&self, code: u32, input: &mut Parcel, output: &mut Parcel) -> Result<()> {
        if code != 1 {
            return Err(UNKNOWN_TRANSACTION);
        }
        let sum = input
            .read_i32()?
            .checked_add(input.read_i32()?)
            .ok_or(BAD_VALUE)?;
        output.write_status(&Status::default())?;
        output.write_i32(sum)?;
        output.write_string(Some(&format!(
            "echo:{}",
            input.read_string()?.ok_or(BAD_VALUE)?
        )))
    }
    fn dump(&self, dest: &mut dyn std::io::Write, args: &[&str]) -> Result<()> {
        dest.write_all(args.join(" ").as_bytes())
            .map_err(|_| BAD_VALUE)
    }
}

#[test]
fn echo_and_lifetime() -> Result<()> {
    let process = Process::new();
    process.set_max_threads(4);
    process.start();
    process.join();
    assert!(process.is_started());
    assert_eq!(process.max_threads(), 4);
    assert_eq!(Process::calling_pid(), std::process::id());
    #[cfg(target_os = "linux")]
    assert!(Process::calling_uid().is_ok());
    let class = BinderClass::new("com.shiraz.IEcho");
    let binder = Binder::new(class.clone(), Echo);
    assert!(!binder.is_remote() && binder.associate_class(&class));
    binder.ping()?;
    let weak = binder.downgrade();
    let promoted = weak.clone().promote().unwrap();
    assert_eq!(binder.strong_count(), 2);
    assert!(promoted.same_object(&binder));
    drop(promoted);
    let mut dump = Vec::new();
    binder.service().dump(&mut dump, &["hi", "there"])?;
    assert_eq!(dump, b"hi there");
    let mut recipient = DeathRecipient::new(|_| panic!("local binder never dies remotely"));
    let unlinked = Arc::new(AtomicUsize::new(0));
    let count = unlinked.clone();
    recipient.set_on_unlinked(move |key| {
        count.fetch_add(key, Ordering::SeqCst);
    });
    binder.link_to_death(&recipient, 2);
    binder.link_to_death(&recipient, 5);
    binder.unlink_to_death(&recipient, 2)?;
    assert_eq!(binder.unlink_to_death(&recipient, 2), Err(NAME_NOT_FOUND));
    assert_eq!(unlinked.load(Ordering::SeqCst), 2);
    let mut p = binder.prepare_transaction()?;
    p.write_i32(17)?;
    p.write_i32(25)?;
    p.write_string(Some("shiraz"))?;
    let mut out = binder.transact(1, p)?;
    assert!(out.read_status()?.is_ok());
    assert_eq!(out.read_i32()?, 42);
    assert_eq!(out.read_string()?, Some("echo:shiraz"));
    assert!(matches!(binder.transact(1, Parcel::new()), Err(BAD_TYPE)));
    assert!(matches!(
        binder.transact(2, binder.prepare_transaction()?),
        Err(UNKNOWN_TRANSACTION)
    ));
    let mut p = Parcel::new();
    p.write_binder(Some(&binder))?;
    p.write_binder(None)?;
    p.set_position(0)?;
    assert!(p.read_binder()?.unwrap().same_object(&binder));
    assert!(p.read_binder()?.is_none());
    drop(binder);
    assert!(weak.is_alive());
    drop(p);
    assert!(weak.promote().is_none());
    assert_eq!(unlinked.load(Ordering::SeqCst), 7);
    Ok(())
}

#[test]
fn parcel_types_and_cursor_match_native_layout() -> Result<()> {
    let mut p = Parcel::new();
    p.write_i32(-42)?;
    p.write_bool(true)?;
    p.write_byte(-1)?;
    assert_eq!(&p.as_bytes()[..4], &(-42i32).to_ne_bytes());
    assert_eq!(&p.as_bytes()[4..], &[1, 255]);
    p.write_u32(u32::MAX)?;
    p.write_i64(i64::MIN)?;
    p.write_u64(u64::MAX)?;
    p.write_char(0xd83c)?;
    p.write_double(std::f64::consts::PI)?;
    p.write_float(1.25)?;
    p.write_string(Some("a\0b"))?;
    p.write_bytes(None)?;
    p.write_bytes(Some(&[]))?;
    p.write_bytes(Some(&[10, 20, 30]))?;
    p.write_i32_array(Some(&[-5, 999]))?;
    p.write_i32_array(None)?;
    let statuses = [
        Status::default(),
        Status::service_error(77, "boom"),
        Status::from_exception(-4, "missing"),
        Status::from_status(-22),
    ];
    assert_eq!(statuses[1].to_string(), "EX=-8 STATUS=0 SERVICE=77: boom");
    for s in &statuses {
        p.write_status(s)?;
    }
    p.set_position(0)?;
    assert_eq!(p.read_i32()?, -42);
    assert!(p.read_bool()?);
    assert_eq!(p.read_byte()?, -1);
    assert_eq!(p.read_u32()?, u32::MAX);
    assert_eq!(p.read_i64()?, i64::MIN);
    assert_eq!(p.read_u64()?, u64::MAX);
    assert_eq!(p.read_char()?, 0xd83c);
    assert_eq!(p.read_double()?, std::f64::consts::PI);
    assert_eq!(p.read_float()?, 1.25);
    assert_eq!(p.read_string()?, Some("a\0b"));
    assert_eq!(p.read_bytes()?, None);
    assert_eq!(p.read_bytes()?, Some([].as_slice()));
    assert_eq!(p.read_bytes()?, Some([10, 20, 30].as_slice()));
    assert_eq!(p.read_i32_array()?, Some(vec![-5, 999]));
    assert_eq!(p.read_i32_array()?, None);
    for s in statuses {
        assert_eq!(p.read_status()?, s);
    }
    assert_eq!(p.position(), p.size());
    assert_eq!(p.read_bool(), Err(NOT_ENOUGH_DATA));
    assert_eq!(p.set_position(usize::MAX), Err(BAD_VALUE));
    let before = p.size();
    p.set_position(0)?;
    p.write_i32(4)?;
    assert_eq!(p.size(), before);
    Ok(())
}

#[test]
fn short_or_forged_records_fail_without_large_allocations() -> Result<()> {
    let mut p = Parcel::new();
    p.write_i32(i32::MAX)?;
    p.set_position(0)?;
    assert_eq!(p.read_i32_array(), Err(NOT_ENOUGH_DATA));
    p.set_position(0)?;
    assert!(matches!(p.read_binder(), Err(BAD_VALUE)));
    p.set_position(0)?;
    p.write_i32(-8)?;
    p.write_string(Some("short"))?;
    p.set_position(0)?;
    assert_eq!(p.read_status(), Err(NOT_ENOUGH_DATA));
    Ok(())
}

#[test]
fn descriptors_outlive_source_and_parcel() -> Result<()> {
    use std::io::Read;
    let a = std::fs::File::open("Cargo.toml").unwrap();
    let mut p = Parcel::new();
    p.write_fd(Some(&a))?;
    p.write_fd(None)?;
    drop(a);
    p.set_position(0)?;
    let mut copy = p.read_fd()?.unwrap();
    assert!(p.read_fd()?.is_none());
    drop(p);
    let mut data = Vec::new();
    copy.read_to_end(&mut data).unwrap();
    assert_eq!(data, include_bytes!("../Cargo.toml"));
    Ok(())
}

#[test]
fn headerless_service_and_independent_threaded_transactions() -> Result<()> {
    struct Increment;
    impl Service for Increment {
        fn transact(&self, code: u32, input: &mut Parcel, output: &mut Parcel) -> Result<()> {
            assert_eq!(code, 7);
            assert_eq!(input.position(), 0);
            assert_eq!(input.size(), 4);
            output.write_i32(input.read_i32()?.checked_add(1).ok_or(BAD_VALUE)?)
        }
    }
    let process = Process::default();
    assert_eq!(process.max_threads(), 15);
    assert!(!process.is_started());
    let mut class = BinderClass::new("test.increment");
    class.disable_interface_token_header();
    let binder = Binder::new(class, Increment);
    assert!(!binder.associate_class(&BinderClass::new("test.other")));
    let mut dump = vec![];
    binder.service().dump(&mut dump, &[])?;
    assert!(dump.is_empty());
    let workers: Vec<_> = (0..4)
        .map(|id| {
            let local = binder.clone();
            std::thread::spawn(move || -> Result<()> {
                for n in 0..50 {
                    let v = id * 100 + n;
                    let mut p = local.prepare_transaction()?;
                    assert_eq!(p.size(), 0);
                    p.write_i32(v)?;
                    let mut reply = local.transact(7, p)?;
                    assert_eq!(reply.read_i32()?, v + 1);
                }
                Ok(())
            })
        })
        .collect();
    for t in workers {
        t.join().unwrap()?;
    }
    assert_eq!(binder.strong_count(), 1);
    Ok(())
}

#[test]
fn status_roundtrip_distinguishes_empty_messages_and_transport_errors() -> Result<()> {
    let ok = Status::from_exception(0, "");
    assert!(ok.is_ok());
    assert_eq!(ok.to_string(), "OK");
    for status in [
        ok,
        Status::from_status(BAD_VALUE),
        Status::from_exception(-4, "denied"),
        Status::service_error(3, "example"),
    ] {
        let mut p = Parcel::new();
        p.write_status(&status)?;
        p.set_position(0)?;
        let decoded = p.read_status()?;
        assert_eq!(status, decoded);
        assert_eq!(status.to_string(), decoded.to_string());
        assert_eq!(p.position(), p.size());
    }
    Ok(())
}
