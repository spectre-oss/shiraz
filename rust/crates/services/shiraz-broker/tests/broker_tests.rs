// SPDX-License-Identifier: GPL-3.0-only
//! Comprehensive integration tests for `shiraz-broker`: `1ZHS` + `SCM_RIGHTS` FD close-on-error,
//! session caps, all control ops, service lifecycle & crash restarts, receivers, and quiesce/retire.

use std::fs;
use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustix::io::{FdFlags, fcntl_getfd};
use serde_json::{Value, json};
use shiraz_broker::error::BrokerError;
use shiraz_broker::ipc::{
    DEFAULT_MAX_FRAME, MAX_PAYLOAD_BYTES, into_tokio_stream, read_packet_async, read_packet_sync,
    read_payload_async, socketpair_cloexec, write_packet_async, write_packet_sync,
    write_payload_sync,
};
use shiraz_broker::server::{BrokerOptions, ServiceBroker};
use shiraz_broker::services::{WorkerHandle, WorkerSpawnSpec, WorkerSpawner};
use shiraz_registry::{EnrollOptions, PackageRegistry, StaticSignerVerifier};
use shiraz_types::Sha256;
use shiraz_wire::broker_1zhs::{MAGIC, encode_header};
use tempfile::TempDir;

const SIGNER_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SIGNER_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for &(name, data) in entries {
        let offset = out.len() as u32;
        let name_bytes = name.as_bytes();
        let sum = crc32(data);
        let size = data.len() as u32;

        out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&sum.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&sum.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);

    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn minimal_dex() -> Vec<u8> {
    let mut dex = vec![0u8; 112];
    dex[..8].copy_from_slice(b"dex\n035\0");
    dex[32..36].copy_from_slice(&112u32.to_le_bytes());
    dex[36..40].copy_from_slice(&112u32.to_le_bytes());
    dex[40..44].copy_from_slice(&0x1234_5678u32.to_le_bytes());
    dex
}

fn enroll_apk(
    reg: &PackageRegistry,
    dir: &Path,
    package: &str,
    signer_hex: &str,
    body_xml: &str,
    extra: &[(&str, &[u8])],
) -> (u32, String) {
    let xml = format!(
        r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="{package}" android:versionCode="1">{body_xml}</manifest>"#
    );
    let dex = minimal_dex();
    let mut entries = vec![
        ("AndroidManifest.xml", xml.as_bytes()),
        ("classes.dex", dex.as_slice()),
    ];
    entries.extend_from_slice(extra);
    let zip = build_stored_zip(&entries);
    let apk_path = dir.join(format!("{package}.apk"));
    fs::write(&apk_path, &zip).unwrap();
    let verifier = StaticSignerVerifier::new(vec![Sha256::parse(signer_hex).unwrap()]).unwrap();
    let enrolled = reg
        .enroll_with(&apk_path, &verifier, EnrollOptions::default())
        .unwrap();
    (enrolled.uid, enrolled.apk_sha256)
}

fn setup_registry() -> (TempDir, PackageRegistry) {
    let dir = tempfile::Builder::new()
        .prefix("shiraz-broker-test-")
        .tempdir()
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let reg_dir = dir.path().join("reg");
    let reg = PackageRegistry::open(&reg_dir).unwrap();
    (dir, reg)
}

fn broker_call(sock: &StdUnixStream, req: &Value) -> (Value, Vec<OwnedFd>) {
    write_packet_sync(sock, req, &[]).unwrap();
    read_packet_sync(sock, Some(Duration::from_secs(5)), 1).unwrap()
}

#[test]
fn package_install_requires_declaration_and_a_separate_single_use_channel() {
    let (dir, registry) = setup_registry();
    let (uid, hash) = enroll_apk(
        &registry,
        dir.path(),
        "org.example.store",
        SIGNER_A,
        r#"<uses-permission android:name="android.permission.REQUEST_INSTALL_PACKAGES"/><application/>"#,
        &[],
    );
    let (_, plain_hash) = enroll_apk(
        &registry,
        dir.path(),
        "org.example.plain",
        SIGNER_A,
        "<application/>",
        &[],
    );
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let broker = ServiceBroker::new(registry, rt.handle().clone());
    let store = broker
        .open_session("org.example.store", &hash, None, None)
        .unwrap();
    let plain = broker
        .open_session("org.example.plain", &plain_hash, None, None)
        .unwrap();
    let request = json!({"op":"open_package_install","package":"org.example.target"});
    let rejected = |s: &StdUnixStream, request: &Value| {
        let (reply, fds) = broker_call(s, request);
        assert_ne!(reply["ok"], true);
        assert!(fds.is_empty());
    };
    rejected(&store, &request);
    broker
        .set_package_installer(move |caller, expected, mut file| {
            assert_eq!(caller.package, "org.example.store");
            assert_eq!(caller.uid, uid);
            assert_eq!(caller.sha256, hash);
            assert_eq!(expected, "org.example.target");
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            assert_eq!(bytes, b"fixture");
            json!({"status":3})
        })
        .unwrap();
    assert!(
        broker
            .set_package_installer(|_, _, _| json!({"status":0}))
            .is_err()
    );
    rejected(&plain, &request);
    rejected(
        &store,
        &json!({"op":"open_package_install","package":"bad/name"}),
    );
    rejected(
        &store,
        &json!({"op":"open_package_install","package":"org.example.target","approved":true}),
    );
    let (reply, mut fds) = broker_call(&store, &request);
    assert_eq!(reply["ok"], true);
    assert_eq!(fds.len(), 1);
    let client = StdUnixStream::from(fds.pop().unwrap());
    rejected(&store, &request);
    assert_eq!(
        broker_call(&store, &json!({"op":"list_packages"})).0["ok"],
        true
    );
    let path = dir.path().join("download");
    fs::write(&path, b"fixture").unwrap();
    let input = fs::File::open(path).unwrap();
    write_packet_sync(&client, &json!({"op":"commit"}), &[input.as_fd()]).unwrap();
    let (reply, files) = read_packet_sync(&client, Some(Duration::from_secs(5)), 0).unwrap();
    assert!(files.is_empty());
    assert_eq!(reply, json!({"status":3}));
    assert!(read_packet_sync(&client, Some(Duration::from_secs(1)), 0).is_err());
    let (_, mut fds) = broker_call(&store, &request);
    let client = StdUnixStream::from(fds.pop().unwrap());
    let (bad, _) = broker_call(&client, &json!({"op":"commit","path":"fixture"}));
    assert_eq!(bad["status"], 4);
    drop((store, plain));
    rt.block_on(broker.close()).unwrap();
}

#[test]
fn removal_is_bound_to_the_caller_permission_and_the_requested_target() {
    use shiraz_broker::install::PackageChange;
    let (dir, registry) = setup_registry();
    let (_, hash) = enroll_apk(
        &registry,
        dir.path(),
        "org.example.store",
        SIGNER_A,
        r#"<uses-permission android:name="android.permission.REQUEST_DELETE_PACKAGES"/><application/>"#,
        &[],
    );
    let (_, other) = enroll_apk(
        &registry,
        dir.path(),
        "org.example.other",
        SIGNER_A,
        r#"<uses-permission android:name="android.permission.REQUEST_INSTALL_PACKAGES"/><application/>"#,
        &[],
    );
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let broker = ServiceBroker::new(registry, rt.handle().clone());
    let store = broker
        .open_session("org.example.store", &hash, None, None)
        .unwrap();
    let other = broker
        .open_session("org.example.other", &other, None, None)
        .unwrap();
    broker
        .set_package_manager(|caller, pkg, change| {
            assert!(matches!(change, PackageChange::Remove));
            assert_eq!(caller.package, "org.example.store");
            assert_eq!(pkg, "org.example.target");
            json!({"status":3})
        })
        .unwrap();
    let req = json!({"op":"open_package_removal","package":"org.example.target"});
    for (client, body) in [
        (&other, req.clone()),
        (
            &store,
            json!({"op":"open_package_removal","package":"org.example.store"}),
        ),
        (&store, json!({"op":"open_package_removal","package":""})),
        (
            &store,
            json!({"op":"open_package_removal","package":"org.example.target","approved":true}),
        ),
        (
            &store,
            json!({"op":"open_package_install","package":"org.example.target"}),
        ),
    ] {
        let (reply, fds) = broker_call(client, &body);
        assert!(fds.is_empty() && reply["ok"] != true);
    }
    let (_, mut fds) = broker_call(&store, &req);
    let channel = StdUnixStream::from(fds.pop().unwrap());
    let (reply, files) = broker_call(&channel, &json!({"op":"commit"}));
    assert_eq!(reply, json!({"status":3}));
    assert!(files.is_empty());
    assert!(read_packet_sync(&channel, Some(Duration::from_secs(1)), 0).is_err());
    drop((store, other));
    rt.block_on(broker.close()).unwrap();
}

// The control acknowledgement opens a channel. It doesn't mean the worker
// has accepted the ticket yet. Releasing the lease before its service reply
// would revoke the pending ticket and race the restart under test.
fn wait_for_start_reply(mut fds: Vec<OwnedFd>) {
    assert_eq!(fds.len(), 1);
    let client = StdUnixStream::from(fds.pop().unwrap());
    let (reply, _) = read_packet_sync(&client, Some(Duration::from_secs(5)), 0).unwrap();
    assert_eq!(reply, json!({"started": true}));
}

// ---------------------------------------------------------------------------
// In-process real-socket WorkerSpawner for testing ServiceProcess / ReceiverProcess
// ---------------------------------------------------------------------------

type WorkerHandler = Arc<dyn Fn(WorkerSpawnSpec, Arc<Mutex<Option<i32>>>) + Send + Sync>;

struct ThreadWorkerHandle {
    exit_code: Arc<Mutex<Option<i32>>>,
    join: Option<std::thread::JoinHandle<()>>,
    control_shutdown: Option<StdUnixStream>,
    session_shutdown: Option<StdUnixStream>,
}

impl WorkerHandle for ThreadWorkerHandle {
    fn pid(&self) -> Option<u32> {
        Some(std::process::id())
    }

    fn try_wait(&mut self) -> shiraz_broker::Result<Option<i32>> {
        Ok(*self.exit_code.lock().unwrap())
    }

    fn wait_timeout(&mut self, timeout: Duration) -> shiraz_broker::Result<Option<i32>> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            // The worker needs the exit-code lock to finish. Release it before joining.
            if let Some(code) = self.try_wait()? {
                if let Some(j) = self.join.take() {
                    let _ = j.join();
                }
                return Ok(Some(code));
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(5).min(deadline - now));
        }
    }

    fn kill_group(&mut self) -> shiraz_broker::Result<()> {
        if let Some(ref s) = self.control_shutdown {
            shiraz_broker::ipc::shutdown_fd(s.as_fd());
        }
        if let Some(ref s) = self.session_shutdown {
            shiraz_broker::ipc::shutdown_fd(s.as_fd());
        }
        let mut g = self.exit_code.lock().unwrap();
        if g.is_none() {
            *g = Some(-9);
        }
        Ok(())
    }
}

struct FnWorkerSpawner {
    handler: WorkerHandler,
}

impl WorkerSpawner for FnWorkerSpawner {
    fn spawn(&self, spec: WorkerSpawnSpec) -> shiraz_broker::Result<Box<dyn WorkerHandle>> {
        let exit_code = Arc::new(Mutex::new(None));
        let ec_clone = Arc::clone(&exit_code);
        let h = Arc::clone(&self.handler);
        let ctrl_dup = StdUnixStream::from(shiraz_broker::ipc::dup_cloexec(&spec.control_fd)?);
        let sess_dup = StdUnixStream::from(shiraz_broker::ipc::dup_cloexec(&spec.session_fd)?);
        let join = std::thread::spawn(move || {
            h(spec, ec_clone.clone());
            let mut g = ec_clone.lock().unwrap();
            if g.is_none() {
                *g = Some(0);
            }
        });
        Ok(Box::new(ThreadWorkerHandle {
            exit_code,
            join: Some(join),
            control_shutdown: Some(ctrl_dup),
            session_shutdown: Some(sess_dup),
        }))
    }
}

// ---------------------------------------------------------------------------
// 1. 1ZHS Wire + SCM_RIGHTS + Close-all-FDs-on-error tests
// ---------------------------------------------------------------------------

#[tokio::test]
async fn test_1zhs_wire_fd_ownership_cloexec_and_close_on_error() {
    let (a_std, b_std) = socketpair_cloexec().unwrap();
    let a = into_tokio_stream(a_std).unwrap();
    let b = into_tokio_stream(b_std).unwrap();

    // Send 1 FD with valid JSON packet.
    let (peer_std, ep_std) = socketpair_cloexec().unwrap();
    write_packet_async(&a, &json!({"ok": true}), &[ep_std.as_fd()])
        .await
        .unwrap();
    drop(ep_std);

    let (val, fds) = read_packet_async(&b, Some(Duration::from_secs(2)), 1)
        .await
        .unwrap();
    assert_eq!(val, json!({"ok": true}));
    assert_eq!(fds.len(), 1);
    let flags = fcntl_getfd(&fds[0]).unwrap();
    assert!(flags.contains(FdFlags::CLOEXEC));

    let mut received_ep = StdUnixStream::from(fds.into_iter().next().unwrap());
    received_ep.write_all(b"ping").unwrap();
    let mut buf = [0u8; 8];
    let mut peer_mut = peer_std;
    let n = peer_mut.read(&mut buf).unwrap();
    assert_eq!(&buf[..n], b"ping");
    drop(received_ep);
    let n_eof = peer_mut.read(&mut buf).unwrap();
    assert_eq!(n_eof, 0);

    // Malformed cases: duplicate JSON key, bad descriptor count, invalid UTF-8, allowed=0.
    for (payload, declared_fds, max_fds) in [
        (br#"{"ok":true}"#.as_slice(), 1u32, 0usize),
        (br#"{"ok":true}"#.as_slice(), 0u32, 1usize),
        (br#"{"ok":true,"ok":false}"#.as_slice(), 1u32, 1usize),
        (b"\xff\xfe".as_slice(), 1u32, 1usize),
    ] {
        let (s_std, r_std) = socketpair_cloexec().unwrap();
        let (p_std, ep_std) = socketpair_cloexec().unwrap();
        // Manually send header with `declared_fds` and 1 actual SCM_RIGHTS FD.
        let hdr = encode_header(payload.len() as u32, declared_fds, DEFAULT_MAX_FRAME, 1).unwrap();
        {
            use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
            use std::io::IoSlice;
            use std::mem::MaybeUninit;
            let mut cmsg = [MaybeUninit::<u8>::uninit(); 64];
            let mut anc = SendAncillaryBuffer::new(&mut cmsg);
            let fds = [ep_std.as_fd()];
            assert!(anc.push(SendAncillaryMessage::ScmRights(&fds)));
            let iov = [IoSlice::new(&hdr)];
            sendmsg(&s_std, &iov, &mut anc, SendFlags::empty()).unwrap();
        }
        drop(ep_std);
        let mut s_mut = s_std;
        s_mut.write_all(payload).unwrap();

        let r_tokio = into_tokio_stream(r_std).unwrap();
        let err = read_packet_async(&r_tokio, Some(Duration::from_secs(2)), max_fds)
            .await
            .unwrap_err();
        assert!(matches!(err, BrokerError::InvalidArgument(_)));

        // Verify peer reads EOF immediately (meaning received FD was closed!).
        p_std
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        let mut p_mut = p_std;
        let mut eof_buf = [0u8; 1];
        assert_eq!(
            p_mut.read(&mut eof_buf).unwrap(),
            0,
            "FD leaked on malformed packet!"
        );
    }

    // Partial payload EOF with FD attached to first header byte.
    let (s_std, r_std) = socketpair_cloexec().unwrap();
    let (p_std, ep_std) = socketpair_cloexec().unwrap();
    let hdr = encode_header(2, 1, DEFAULT_MAX_FRAME, 1).unwrap();
    {
        use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
        use std::io::IoSlice;
        use std::mem::MaybeUninit;
        let mut cmsg = [MaybeUninit::<u8>::uninit(); 64];
        let mut anc = SendAncillaryBuffer::new(&mut cmsg);
        let fds = [ep_std.as_fd()];
        assert!(anc.push(SendAncillaryMessage::ScmRights(&fds)));
        let iov = [IoSlice::new(&hdr[..1])];
        sendmsg(&s_std, &iov, &mut anc, SendFlags::empty()).unwrap();
    }
    drop(ep_std);
    let mut s_mut = s_std;
    s_mut.write_all(&hdr[1..]).unwrap();
    s_mut.write_all(b"{").unwrap();
    s_mut.shutdown(std::net::Shutdown::Write).unwrap();

    let r_tokio = into_tokio_stream(r_std).unwrap();
    let err = read_packet_async(&r_tokio, Some(Duration::from_secs(2)), 1)
        .await
        .unwrap_err();
    assert!(matches!(err, BrokerError::Eof(_)));
    p_std
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let mut p_mut = p_std;
    let mut eof_buf = [0u8; 1];
    assert_eq!(p_mut.read(&mut eof_buf).unwrap(), 0);

    // 4 MiB max_bytes limit test
    let (s_std, r_std) = socketpair_cloexec().unwrap();
    let s_tokio = into_tokio_stream(s_std).unwrap();
    let r_tokio = into_tokio_stream(r_std).unwrap();
    let big = vec![b'x'; 1024];
    write_payload_sync(
        &StdUnixStream::from(OwnedFd::from(s_tokio.into_std().unwrap())),
        &big,
        &[],
        MAX_PAYLOAD_BYTES,
    )
    .unwrap();
    let (got, got_fds) =
        read_payload_async(&r_tokio, Some(Duration::from_secs(1)), 0, MAX_PAYLOAD_BYTES)
            .await
            .unwrap();
    assert_eq!(got, big);
    assert!(got_fds.is_empty());
    // Out-of-bounds magic / size
    assert!(encode_header(0, 0, DEFAULT_MAX_FRAME, 1).is_err());
    assert_ne!(MAGIC, 0);
}

// ---------------------------------------------------------------------------
// 2. Session Caps, Normalization, Packages, Permissions, Activity & Quiesce/Retire
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_session_caps_process_names_and_package_queries() {
    let (dir, reg) = setup_registry();
    let (uid_a, sha_a) = enroll_apk(
        &reg,
        dir.path(),
        "org.brk.alpha",
        SIGNER_A,
        r#"<application android:enabled="true">
            <activity android:name="org.brk.alpha.Main" android:exported="true"/>
            <provider android:name="org.brk.alpha.Prov" android:authorities="org.brk.alpha.prov" android:exported="true"/>
        </application>"#,
        &[],
    );
    let (uid_b, sha_b) = enroll_apk(
        &reg,
        dir.path(),
        "org.brk.beta",
        SIGNER_A,
        r#"<application android:enabled="true"/>"#,
        &[],
    );

    // Activity launcher that re-entrantly calls broker.open_session to prove lock is dropped!
    let launcher_called = Arc::new(Mutex::new(false));
    let launcher_called_c = Arc::clone(&launcher_called);
    let broker_slot: Arc<Mutex<Option<ServiceBroker>>> = Arc::new(Mutex::new(None));
    let broker_slot_c = Arc::clone(&broker_slot);
    let sha_b_c = sha_b.clone();

    let opts = BrokerOptions {
        activity_launcher: Some(Arc::new(move |_id, _act| {
            let called = Arc::clone(&launcher_called_c);
            let bs = Arc::clone(&broker_slot_c);
            let sb = sha_b_c.clone();
            Box::pin(async move {
                *called.lock().unwrap() = true;
                // Re-entrant open_session MUST NOT deadlock!
                let reentrant = bs
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .open_session("org.brk.beta", &sb, None, None)
                    .unwrap();
                drop(reentrant);
                let (a, b) = socketpair_cloexec().unwrap();
                drop(b);
                Ok(a)
            })
        })),
        process_terminator: Some(Arc::new(|_id, pid| {
            if pid == 9999 {
                Err(BrokerError::Permission("Rejected pid".to_owned()))
            } else {
                Ok(())
            }
        })),
        ..Default::default()
    };

    let broker = ServiceBroker::with_options(reg.clone(), tokio::runtime::Handle::current(), opts);
    *broker_slot.lock().unwrap() = Some(broker.clone());

    // Process name validation
    assert!(
        broker
            .open_session("org.brk.alpha", &sha_a, None, Some(":"))
            .is_err()
    );
    assert!(
        broker
            .open_session("org.brk.alpha", &sha_a, None, Some("other.pkg:remote"))
            .is_err()
    );

    let sock = broker
        .open_session("org.brk.alpha", &sha_a, None, Some(":remote"))
        .unwrap();
    // Duplicate live_processes rejected!
    assert!(
        broker
            .open_session("org.brk.alpha", &sha_a, None, Some("org.brk.alpha:remote"))
            .is_err()
    );

    // terminate_process
    let (resp, _) = broker_call(&sock, &json!({"op": "terminate_process", "pid": 42}));
    assert_eq!(resp, json!({"ok": true}));
    let (resp_rej, _) = broker_call(&sock, &json!({"op": "terminate_process", "pid": 9999}));
    assert_eq!(resp_rej["ok"], false);

    // list_packages & lookup_package
    let (lp, _) = broker_call(&sock, &json!({"op": "list_packages"}));
    assert_eq!(lp["ok"], true);
    assert_eq!(lp["packages"].as_array().unwrap().len(), 2);

    let (lu, _) = broker_call(&sock, &json!({"op": "lookup_package", "uid": uid_b}));
    assert_eq!(lu["packages"][0]["package"], "org.brk.beta");

    // compare_signatures & check_permission
    let (cs, _) = broker_call(
        &sock,
        &json!({"op": "compare_signatures", "kind": "uid", "first": uid_a, "second": uid_b}),
    );
    assert_eq!(cs["result"], 0);
    let (cp, _) = broker_call(
        &sock,
        &json!({"op": "check_permission", "permission": "android.permission.INTERNET", "kind": "package", "subject": "org.brk.alpha"}),
    );
    assert_eq!(cp["result"], -1);

    // package_metadata & package_metadata_stream
    let (pm, _) = broker_call(
        &sock,
        &json!({"op": "package_metadata", "package": "org.brk.alpha"}),
    );
    assert_eq!(pm["ok"], true);
    assert_eq!(pm["metadata"]["package"], "org.brk.alpha");

    write_packet_sync(
        &sock,
        &json!({"op": "package_metadata_stream", "package": "org.brk.alpha"}),
        &[],
    )
    .unwrap();
    let (pms, _) = read_packet_sync(&sock, Some(Duration::from_secs(2)), 0).unwrap();
    assert_eq!(pms["ok"], true);
    assert_eq!(pms["more"], false);

    // resolve_provider
    let (rp, _) = broker_call(
        &sock,
        &json!({"op": "resolve_provider", "authority": "org.brk.alpha.prov", "access": "read"}),
    );
    assert_eq!(rp["ok"], true);
    assert_eq!(rp["provider"]["component"], "org.brk.alpha.Prov");

    // resolve_activity + open_activity (with re-entrant open_session!) + release_activity
    let (ra, _) = broker_call(
        &sock,
        &json!({"op": "resolve_activity", "package": "org.brk.alpha", "component": "org.brk.alpha.Main"}),
    );
    assert_eq!(ra["ok"], true);

    let (oa, oa_fds) = broker_call(
        &sock,
        &json!({
            "op": "open_activity",
            "package": "org.brk.alpha",
            "component": "org.brk.alpha.Main",
            "expected_uid": uid_a,
            "expected_sha256": sha_a,
        }),
    );
    assert_eq!(oa["ok"], true);
    assert_eq!(oa_fds.len(), 1);
    assert!(*launcher_called.lock().unwrap());
    drop(oa_fds);
    let (rel_act, _) = broker_call(
        &sock,
        &json!({"op": "release_activity", "lease": oa["lease"]}),
    );
    assert_eq!(rel_act["ok"], true);

    // 128 session cap test
    let mut cap_socks = Vec::new();
    for _ in 0..127 {
        cap_socks.push(
            broker
                .open_session("org.brk.beta", &sha_b, None, None)
                .unwrap(),
        );
    }
    assert!(
        broker
            .open_session("org.brk.beta", &sha_b, None, None)
            .is_err()
    );
    drop(cap_socks);
    drop(sock);

    // Quiesce -> resume -> retire
    assert!(
        broker
            .quiesce_package("org.brk.alpha", &sha_a, uid_a)
            .await
            .unwrap()
    );
    assert!(
        broker
            .open_session("org.brk.alpha", &sha_a, None, None)
            .is_err()
    );
    assert!(
        broker
            .resume_package("org.brk.alpha", &sha_a, uid_a)
            .await
            .unwrap()
    );
    assert!(
        broker
            .retire_package("org.brk.alpha", &sha_a, uid_a)
            .await
            .unwrap()
    );
    assert!(
        broker
            .open_session("org.brk.alpha", &sha_a, None, None)
            .is_err()
    );

    broker.close().await.unwrap();
}

// ---------------------------------------------------------------------------
// 3. Service Lifecycle, Binary Control Frames, Stop Token & Crash Restarts
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_service_lifecycle_start_stop_and_crash_restart() {
    let (dir, reg) = setup_registry();
    let (_uid, sha) = enroll_apk(
        &reg,
        dir.path(),
        "org.svc.host",
        SIGNER_A,
        r#"<application android:enabled="true">
            <service android:name="org.svc.host.StickySvc" android:exported="true"/>
        </application>"#,
        &[],
    );

    let spawn_count = Arc::new(Mutex::new(0usize));
    let restart_frames_seen: Arc<Mutex<Vec<Vec<u8>>>> = Arc::new(Mutex::new(Vec::new()));
    let spawn_count_c = Arc::clone(&spawn_count);
    let restart_frames_c = Arc::clone(&restart_frames_seen);

    let spawner = Arc::new(FnWorkerSpawner {
        handler: Arc::new(move |spec, exit_code| {
            let count = {
                let mut g = spawn_count_c.lock().unwrap();
                *g += 1;
                *g
            };
            let ctrl = StdUnixStream::from(spec.control_fd);
            let sess = StdUnixStream::from(spec.session_fd);

            if count == 1 {
                // First worker: handle open_service_for_start (!IIQ), accept start, complete restart_mode=3, then crash!
                let (allowed, _) = broker_call(&sess, &json!({"op": "service_restart_allowed"}));
                assert_eq!(allowed["ok"], true);
                let (started_ack, _) =
                    broker_call(&sess, &json!({"op": "service_started", "started": true}));
                assert_eq!(started_ack["ok"], true);

                let (payload, mut fds) = shiraz_broker::ipc::read_payload_sync(
                    &ctrl,
                    Some(Duration::from_secs(5)),
                    1,
                    DEFAULT_MAX_FRAME,
                )
                .unwrap();
                // Expect !IIQ (16 bytes)
                assert_eq!(payload.len(), 16);
                let caller_uid = u32::from_be_bytes(payload[0..4].try_into().unwrap());
                let kind = u32::from_be_bytes(payload[4..8].try_into().unwrap());
                let ticket = u64::from_be_bytes(payload[8..16].try_into().unwrap());
                assert_eq!(kind, 2);
                let client = StdUnixStream::from(fds.pop().unwrap());
                write_packet_sync(
                    &ctrl,
                    &json!({"uid": caller_uid, "start_ticket": ticket}),
                    &[],
                )
                .unwrap();

                let (acc, _) = broker_call(
                    &sess,
                    &json!({"op": "service_start_accepted", "ticket": ticket, "start_id": 1}),
                );
                assert_eq!(acc["ok"], true);

                let (comp, _) = broker_call(
                    &sess,
                    &json!({
                        "op": "service_start_completed",
                        "start_id": 1,
                        "restart_mode": 3,
                        "intent": "aGVsbG8=",
                    }),
                );
                assert_eq!(comp["ok"], true);
                write_packet_sync(&client, &json!({"started": true}), &[]).unwrap();

                // Crash: close session abruptly while started=true & restart_mode=3!
                *exit_code.lock().unwrap() = Some(1);
                drop(sess);
                drop(ctrl);
            } else {
                // Replacement worker: receive redelivery binary frame (!II + entries)
                let (payload, fds) = shiraz_broker::ipc::read_payload_sync(
                    &ctrl,
                    Some(Duration::from_secs(5)),
                    1,
                    DEFAULT_MAX_FRAME,
                )
                .unwrap();
                assert!(fds.is_empty());
                restart_frames_c.lock().unwrap().push(payload);
                write_packet_sync(&ctrl, &json!({"restart_queued": true}), &[]).unwrap();

                // Serve open_service_for_stop endpoint request (!I + 1 FD), then wait for close.
                if let Ok((ep_req, mut ep_fds)) = shiraz_broker::ipc::read_payload_sync(
                    &ctrl,
                    Some(Duration::from_secs(5)),
                    1,
                    DEFAULT_MAX_FRAME,
                ) && ep_req.len() == 4
                {
                    let caller_uid = u32::from_be_bytes(ep_req[0..4].try_into().unwrap());
                    ep_fds.clear();
                    let _ = write_packet_sync(&ctrl, &json!({"uid": caller_uid}), &[]);
                    let _ = shiraz_broker::ipc::read_payload_sync(
                        &ctrl,
                        Some(Duration::from_secs(5)),
                        0,
                        DEFAULT_MAX_FRAME,
                    );
                }
                drop(sess);
            }
        }),
    });

    let broker = ServiceBroker::with_options(
        reg,
        tokio::runtime::Handle::current(),
        BrokerOptions {
            spawner: Some(spawner),
            ..Default::default()
        },
    );

    let caller = broker
        .open_session("org.svc.host", &sha, None, None)
        .unwrap();

    // Unknown service returns unavailable: true
    let (unavail, _) = broker_call(
        &caller,
        &json!({"op": "resolve_service", "package": "org.svc.host", "component": "org.svc.host.Missing"}),
    );
    assert_eq!(unavail["ok"], false);
    assert_eq!(unavail["unavailable"], true);

    // open_existing_service returns absent: true
    let (abs, abs_fds) = broker_call(
        &caller,
        &json!({"op": "open_existing_service", "package": "org.svc.host", "component": "org.svc.host.StickySvc"}),
    );
    assert_eq!(abs["absent"], true);
    assert!(abs_fds.is_empty());

    // open_service_for_start triggers spawn #1
    let (started, fds) = broker_call(
        &caller,
        &json!({"op": "open_service_for_start", "package": "org.svc.host", "component": "org.svc.host.StickySvc"}),
    );
    assert_eq!(started["ok"], true);
    wait_for_start_reply(fds);

    // Release caller's lease; worker #1 has started=true so it stays alive until it crashes, then auto-restarts!
    let (rel, _) = broker_call(
        &caller,
        &json!({"op": "release_service", "lease": started["lease"]}),
    );
    assert_eq!(rel["ok"], true);

    // Wait up to 3s for crash restart (delay 0.25s) to spawn worker #2 and send redelivery frame.
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        if !restart_frames_seen.lock().unwrap().is_empty() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "Timed out waiting for redelivery restart"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let frames = restart_frames_seen.lock().unwrap().clone();
    assert_eq!(frames.len(), 1);
    // Verify !II(2, 1) + !II(start_id=1, len=5) + b"hello"
    assert_eq!(u32::from_be_bytes(frames[0][0..4].try_into().unwrap()), 2);
    assert_eq!(u32::from_be_bytes(frames[0][4..8].try_into().unwrap()), 1);
    assert_eq!(u32::from_be_bytes(frames[0][8..12].try_into().unwrap()), 1);
    assert_eq!(u32::from_be_bytes(frames[0][12..16].try_into().unwrap()), 5);
    assert_eq!(&frames[0][16..21], b"hello");

    // Stop service via open_service_for_stop
    let (stopped, stop_fds) = broker_call(
        &caller,
        &json!({"op": "open_service_for_stop", "package": "org.svc.host", "component": "org.svc.host.StickySvc"}),
    );
    assert_eq!(stopped["ok"], true);
    let _ = stop_fds;

    drop(caller);
    broker.close().await.unwrap();
}

// ---------------------------------------------------------------------------
// 4. Static, Live & Dynamic Broadcast Receivers
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_static_live_and_dynamic_receivers() {
    let (dir, reg) = setup_registry();
    let (_uid_s, sha_s) = enroll_apk(
        &reg,
        dir.path(),
        "org.rcv.sender",
        SIGNER_A,
        r#"<application android:enabled="true"/>"#,
        &[],
    );
    let (_uid_t, sha_t) = enroll_apk(
        &reg,
        dir.path(),
        "org.rcv.target",
        SIGNER_B,
        r#"<application android:enabled="true">
            <receiver android:name="org.rcv.target.MyReceiver" android:exported="true">
                <intent-filter><action android:name="org.rcv.ACTION"/></intent-filter>
            </receiver>
        </application>"#,
        &[],
    );

    let broker = ServiceBroker::new(reg, tokio::runtime::Handle::current());
    let sender = broker
        .open_session("org.rcv.sender", &sha_s, None, None)
        .unwrap();

    // Filtered error ONLY sets filtered: true on open_receiver, NOT resolve_receiver
    let (res_miss, _) = broker_call(
        &sender,
        &json!({"op": "resolve_receiver", "package": "org.rcv.target", "component": "org.rcv.target.NoSuch"}),
    );
    assert_eq!(res_miss["ok"], false);
    assert!(res_miss.get("filtered").is_none());

    let (open_miss, _) = broker_call(
        &sender,
        &json!({"op": "open_receiver", "package": "org.rcv.target", "component": "org.rcv.target.NoSuch"}),
    );
    assert_eq!(open_miss["ok"], false);
    assert_eq!(open_miss["filtered"], true);

    // query_receivers
    let (qr, _) = broker_call(
        &sender,
        &json!({"op": "query_receivers", "package": "org.rcv.target", "action": "org.rcv.ACTION"}),
    );
    assert_eq!(qr["receivers"].as_array().unwrap().len(), 1);

    // Start live target session, register receiver host & dynamic receiver
    let target = broker
        .open_session("org.rcv.target", &sha_t, None, Some("org.rcv.target"))
        .unwrap();
    let (rh, rh_fds) = broker_call(&target, &json!({"op": "register_receiver_host"}));
    assert_eq!(rh["ok"], true);
    let host_guest = StdUnixStream::from(rh_fds.into_iter().next().unwrap());

    let rx_id = "c".repeat(32);
    let (reg_dyn, _) = broker_call(
        &target,
        &json!({
            "op": "register_dynamic_receiver",
            "receiver": rx_id,
            "filter": {
                "action": ["org.rcv.DYN"],
                "category": [],
                "mime": [],
                "scheme": [],
                "priority": 10,
            },
            "permission": null,
            "flags": 2,
        }),
    );
    assert_eq!(reg_dyn["ok"], true);
    let reg_tok = reg_dyn["registration"].as_str().unwrap().to_owned();

    // Reject invalid flags (5, 6, 8)
    for bad_flag in [5, 6, 8] {
        let (bad, _) = broker_call(
            &target,
            &json!({
                "op": "register_dynamic_receiver",
                "receiver": "d".repeat(32),
                "filter": {"action": ["a"], "category": [], "mime": [], "scheme": [], "priority": 0},
                "permission": null,
                "flags": bad_flag,
            }),
        );
        assert_eq!(bad["ok"], false);
    }

    // Query + resolve + open dynamic receiver, relay payload via LiveReceiverDelivery!
    let (qd, _) = broker_call(
        &sender,
        &json!({"op": "query_dynamic_receivers", "action": "org.rcv.DYN"}),
    );
    assert_eq!(qd["receivers"].as_array().unwrap().len(), 1);

    let (od, od_fds) = broker_call(
        &sender,
        &json!({
            "op": "open_dynamic_receiver",
            "action": "org.rcv.DYN",
            "registration": reg_tok,
            "expected_sha256": sha_t,
        }),
    );
    assert_eq!(od["ok"], true);
    let ep = StdUnixStream::from(od_fds.into_iter().next().unwrap());

    // Target accepts incoming broadcast FD on host_guest
    let relay_thread = std::thread::spawn(move || {
        let (comp_bytes, mut g_fds) = shiraz_broker::ipc::read_payload_sync(
            &host_guest,
            Some(Duration::from_secs(5)),
            1,
            DEFAULT_MAX_FRAME,
        )
        .unwrap();
        assert!(comp_bytes.starts_with(b"dynamic:"));
        let target_ep = StdUnixStream::from(g_fds.pop().unwrap());
        let (payload, _) = shiraz_broker::ipc::read_payload_sync(
            &target_ep,
            Some(Duration::from_secs(5)),
            0,
            MAX_PAYLOAD_BYTES,
        )
        .unwrap();
        assert_eq!(payload, b"broadcast-body");
        write_packet_sync(&target_ep, &json!({"ok": true}), &[]).unwrap();
    });

    write_payload_sync(&ep, b"broadcast-body", &[], MAX_PAYLOAD_BYTES).unwrap();
    let (ack, _) = read_packet_sync(&ep, Some(Duration::from_secs(5)), 0).unwrap();
    assert_eq!(ack, json!({"ok": true}));
    drop(ep);

    let (fin, _) = broker_call(
        &sender,
        &json!({"op": "finish_receiver", "lease": od["lease"]}),
    );
    assert_eq!(fin["ok"], true);
    relay_thread.join().unwrap();

    // Unregister dynamic receiver
    let (unreg, _) = broker_call(
        &target,
        &json!({"op": "unregister_dynamic_receiver", "receiver": rx_id}),
    );
    assert_eq!(unreg["ok"], true);

    drop(target);
    drop(sender);
    broker.close().await.unwrap();
}

// ---------------------------------------------------------------------------
// 5. ReceiverProcess timeout & close_blocking retry semantics
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_receiver_process_offline_timeout_and_prompt_close() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let (dir, reg) = setup_registry();
    let (_uid_s, sha_s) = enroll_apk(
        &reg,
        dir.path(),
        "org.rcv.off.sender",
        SIGNER_A,
        r#"<application android:enabled="true"/>"#,
        &[],
    );
    enroll_apk(
        &reg,
        dir.path(),
        "org.rcv.off.target",
        SIGNER_B,
        r#"<application android:enabled="true">
            <receiver android:name="org.rcv.off.target.Rcv" android:exported="true"/>
        </application>"#,
        &[],
    );

    struct HungReceiverHandle {
        exit_code: Arc<Mutex<Option<i32>>>,
        killed: Arc<AtomicBool>,
        join: Option<std::thread::JoinHandle<()>>,
        control_shutdown: StdUnixStream,
        session_shutdown: StdUnixStream,
    }

    impl WorkerHandle for HungReceiverHandle {
        fn pid(&self) -> Option<u32> {
            Some(std::process::id())
        }
        fn try_wait(&mut self) -> shiraz_broker::Result<Option<i32>> {
            Ok(*self.exit_code.lock().unwrap())
        }
        fn wait_timeout(&mut self, timeout: Duration) -> shiraz_broker::Result<Option<i32>> {
            let deadline = std::time::Instant::now() + timeout;
            loop {
                if let Some(code) = self.try_wait()? {
                    if let Some(j) = self.join.take() {
                        let _ = j.join();
                    }
                    return Ok(Some(code));
                }
                let now = std::time::Instant::now();
                if now >= deadline {
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(10).min(deadline - now));
            }
        }
        fn kill_group(&mut self) -> shiraz_broker::Result<()> {
            self.killed.store(true, Ordering::Release);
            shiraz_broker::ipc::shutdown_fd(self.control_shutdown.as_fd());
            shiraz_broker::ipc::shutdown_fd(self.session_shutdown.as_fd());
            let mut g = self.exit_code.lock().unwrap();
            if g.is_none() {
                *g = Some(-9);
            }
            Ok(())
        }
    }

    struct ReceiverTestSpawner {
        calls: AtomicUsize,
    }

    impl WorkerSpawner for ReceiverTestSpawner {
        fn spawn(&self, spec: WorkerSpawnSpec) -> shiraz_broker::Result<Box<dyn WorkerHandle>> {
            let call_idx = self.calls.fetch_add(1, Ordering::AcqRel);
            let exit_code = Arc::new(Mutex::new(None));
            let killed = Arc::new(AtomicBool::new(false));
            let ctrl_dup = StdUnixStream::from(shiraz_broker::ipc::dup_cloexec(&spec.control_fd)?);
            let sess_dup = StdUnixStream::from(shiraz_broker::ipc::dup_cloexec(&spec.session_fd)?);
            let ec_c = Arc::clone(&exit_code);
            let killed_c = Arc::clone(&killed);
            let join = std::thread::spawn(move || {
                let _ctrl = StdUnixStream::from(spec.control_fd);
                let _sess = StdUnixStream::from(spec.session_fd);
                if call_idx == 0 {
                    *ec_c.lock().unwrap() = Some(0);
                } else {
                    // Simulate hung receiver ignoring EOF until killed (up to 25s).
                    let start = std::time::Instant::now();
                    while !killed_c.load(Ordering::Acquire)
                        && start.elapsed() < Duration::from_secs(25)
                    {
                        std::thread::sleep(Duration::from_millis(20));
                    }
                }
            });
            Ok(Box::new(HungReceiverHandle {
                exit_code,
                killed,
                join: Some(join),
                control_shutdown: ctrl_dup,
                session_shutdown: sess_dup,
            }))
        }
    }

    let spawner = Arc::new(ReceiverTestSpawner {
        calls: AtomicUsize::new(0),
    });
    let broker = ServiceBroker::with_options(
        reg.clone(),
        tokio::runtime::Handle::current(),
        BrokerOptions {
            spawner: Some(spawner),
            ..Default::default()
        },
    );

    let sender = broker
        .open_session("org.rcv.off.sender", &sha_s, None, None)
        .unwrap();

    // 1. Offline receiver succeeds when worker exits 0
    let (open_ok, fds_ok) = broker_call(
        &sender,
        &json!({"op": "open_receiver", "package": "org.rcv.off.target", "component": "org.rcv.off.target.Rcv"}),
    );
    assert_eq!(open_ok["ok"], true);
    assert_eq!(fds_ok.len(), 1);
    drop(fds_ok);
    let (fin_ok, _) = broker_call(
        &sender,
        &json!({"op": "finish_receiver", "lease": open_ok["lease"]}),
    );
    assert_eq!(fin_ok, json!({"ok": true}));

    // 2. Hung offline receiver hits 5s finish_receiver deadline promptly (NOT 30s reaper stall)
    let (open_hung, fds_hung) = broker_call(
        &sender,
        &json!({"op": "open_receiver", "package": "org.rcv.off.target", "component": "org.rcv.off.target.Rcv"}),
    );
    assert_eq!(open_hung["ok"], true);
    drop(fds_hung);

    let t0 = std::time::Instant::now();
    write_packet_sync(
        &sender,
        &json!({"op": "finish_receiver", "lease": open_hung["lease"]}),
        &[],
    )
    .unwrap();
    let (fin_hung, _) = read_packet_sync(&sender, Some(Duration::from_secs(12)), 0).unwrap();
    let elapsed_finish = t0.elapsed();
    assert_eq!(fin_hung["ok"], false);
    assert_eq!(fin_hung["error"], "Receiver teardown deadline exceeded");
    assert!(
        elapsed_finish >= Duration::from_millis(4500) && elapsed_finish < Duration::from_secs(12),
        "finish_receiver took {:?}, expected ~5s (must not stall for 30s)",
        elapsed_finish
    );

    let t_close = std::time::Instant::now();
    drop(sender);
    broker.close().await.unwrap();
    assert!(
        t_close.elapsed() < Duration::from_secs(10),
        "broker.close() took {:?}, expected prompt kill_group",
        t_close.elapsed()
    );

    // 3. ServiceProcess::close_blocking keeps cleanup_complete = false on timeout so retries work
    struct StubbornHandle {
        kills: Arc<AtomicUsize>,
    }
    impl WorkerHandle for StubbornHandle {
        fn pid(&self) -> Option<u32> {
            Some(std::process::id())
        }
        fn try_wait(&mut self) -> shiraz_broker::Result<Option<i32>> {
            if self.kills.load(Ordering::Acquire) >= 2 {
                Ok(Some(-9))
            } else {
                Ok(None)
            }
        }
        fn wait_timeout(&mut self, timeout: Duration) -> shiraz_broker::Result<Option<i32>> {
            let _ = timeout;
            self.try_wait()
        }
        fn kill_group(&mut self) -> shiraz_broker::Result<()> {
            self.kills.fetch_add(1, Ordering::AcqRel);
            Ok(())
        }
    }
    struct StubbornSpawner {
        kills: Arc<AtomicUsize>,
    }
    impl WorkerSpawner for StubbornSpawner {
        fn spawn(&self, _spec: WorkerSpawnSpec) -> shiraz_broker::Result<Box<dyn WorkerHandle>> {
            Ok(Box::new(StubbornHandle {
                kills: Arc::clone(&self.kills),
            }))
        }
    }

    let kills = Arc::new(AtomicUsize::new(0));
    let spawner2 = StubbornSpawner {
        kills: Arc::clone(&kills),
    };
    let broker2 = ServiceBroker::new(reg.clone(), tokio::runtime::Handle::current());
    let (_, sha_t) = (0, reg.identity("org.rcv.off.target").unwrap().sha256);
    let svc_val = json!({
        "package": "org.rcv.off.target",
        "apk_sha256": sha_t,
        "component": "org.rcv.off.target.Rcv",
        "process": "org.rcv.off.target",
    });
    let inner2 = Arc::clone(&broker2.inner);
    let open_fn = move |p: &str, s: &str, wid: Option<u64>, pn: Option<&str>| {
        let w = wid.map(|id| (id, p, s));
        let (_sid, st) = inner2.open_session_internal(p, s, w, pn)?;
        Ok(st)
    };
    let proc_ref =
        shiraz_broker::services::ServiceProcess::spawn_service(&reg, &spawner2, &open_fn, svc_val)
            .unwrap();
    // First close_blocking: StubbornHandle only exits after 2 kills, so first close returns Err
    // and MUST NOT mark cleanup_complete = true.
    assert!(proc_ref.close_blocking().is_err());
    assert!(!proc_ref.meta.lock().unwrap().cleanup_complete);
    // Retry increments kills to 2, exits, and marks cleanup_complete = true.
    assert!(proc_ref.close_blocking().is_ok());
    assert!(proc_ref.meta.lock().unwrap().cleanup_complete);
    broker2.close().await.unwrap();
}

// ---------------------------------------------------------------------------
// 6. Concurrent open_service* spawn gate & synchronous spawn-failure cleanup
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_concurrent_open_service_and_stop_barrier() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Barrier, Condvar};

    let (dir, reg) = setup_registry();
    let (_uid, sha) = enroll_apk(
        &reg,
        dir.path(),
        "org.conc.svc",
        SIGNER_A,
        r#"<application android:enabled="true">
            <service android:name="org.conc.svc.S1" android:process=":s1" android:exported="true"/>
            <service android:name="org.conc.svc.S2" android:process=":s2" android:exported="true"/>
            <service android:name="org.conc.svc.S3" android:process=":s3" android:exported="true"/>
        </application>"#,
        &[],
    );

    struct GatedSpawner {
        spawn_count: Arc<AtomicUsize>,
        fail_next: Arc<AtomicBool>,
        delay_ms: u64,
        gate_comp: Mutex<Option<String>>,
        in_spawn: Mutex<bool>,
        cv: Condvar,
        release_spawn: Mutex<bool>,
    }

    impl WorkerSpawner for GatedSpawner {
        fn spawn(&self, spec: WorkerSpawnSpec) -> shiraz_broker::Result<Box<dyn WorkerHandle>> {
            if self.fail_next.swap(false, Ordering::AcqRel) {
                return Err(BrokerError::Runtime("Simulated spawn failure".to_owned()));
            }
            self.spawn_count.fetch_add(1, Ordering::AcqRel);
            if self.gate_comp.lock().unwrap().as_deref() == Some(spec.component.as_str()) {
                *self.in_spawn.lock().unwrap() = true;
                self.cv.notify_all();
                let mut rel = self.release_spawn.lock().unwrap();
                while !*rel {
                    rel = self.cv.wait(rel).unwrap();
                }
            } else if self.delay_ms > 0 {
                std::thread::sleep(Duration::from_millis(self.delay_ms));
            }

            let exit_code = Arc::new(Mutex::new(None));
            let ec_c = Arc::clone(&exit_code);
            let ctrl_dup = StdUnixStream::from(shiraz_broker::ipc::dup_cloexec(&spec.control_fd)?);
            let sess_dup = StdUnixStream::from(shiraz_broker::ipc::dup_cloexec(&spec.session_fd)?);
            let join = std::thread::spawn(move || {
                let ctrl = StdUnixStream::from(spec.control_fd);
                let _sess = StdUnixStream::from(spec.session_fd);
                while let Ok((payload, mut fds)) = shiraz_broker::ipc::read_payload_sync(
                    &ctrl,
                    Some(Duration::from_secs(5)),
                    1,
                    DEFAULT_MAX_FRAME,
                ) {
                    fds.clear();
                    if payload.len() == 4 {
                        let uid = u32::from_be_bytes(payload[0..4].try_into().unwrap());
                        let _ = write_packet_sync(&ctrl, &json!({"uid": uid}), &[]);
                    } else if payload.len() == 16 {
                        let uid = u32::from_be_bytes(payload[0..4].try_into().unwrap());
                        let ticket = u64::from_be_bytes(payload[8..16].try_into().unwrap());
                        let _ = write_packet_sync(
                            &ctrl,
                            &json!({"uid": uid, "start_ticket": ticket}),
                            &[],
                        );
                    } else {
                        break;
                    }
                }
                *ec_c.lock().unwrap() = Some(0);
            });
            Ok(Box::new(ThreadWorkerHandle {
                exit_code,
                join: Some(join),
                control_shutdown: Some(ctrl_dup),
                session_shutdown: Some(sess_dup),
            }))
        }
    }

    let spawn_count = Arc::new(AtomicUsize::new(0));
    let fail_next = Arc::new(AtomicBool::new(true));
    let spawner = Arc::new(GatedSpawner {
        spawn_count: Arc::clone(&spawn_count),
        fail_next: Arc::clone(&fail_next),
        delay_ms: 80,
        gate_comp: Mutex::new(None),
        in_spawn: Mutex::new(false),
        cv: Condvar::new(),
        release_spawn: Mutex::new(false),
    });

    let broker = ServiceBroker::with_options(
        reg,
        tokio::runtime::Handle::current(),
        BrokerOptions {
            spawner: Some(Arc::clone(&spawner) as Arc<dyn WorkerSpawner>),
            ..Default::default()
        },
    );

    // 1. Spawn failure cleans up live_processes synchronously so immediate retry succeeds
    let caller0 = broker
        .open_session("org.conc.svc", &sha, None, None)
        .unwrap();
    let (err_rep, _) = broker_call(
        &caller0,
        &json!({"op": "open_service", "package": "org.conc.svc", "component": "org.conc.svc.S1"}),
    );
    assert_eq!(err_rep["ok"], false);
    let (retry_rep, retry_fds) = broker_call(
        &caller0,
        &json!({"op": "open_service", "package": "org.conc.svc", "component": "org.conc.svc.S1"}),
    );
    assert_eq!(retry_rep["ok"], true, "immediate retry failed: {retry_rep}");
    assert_eq!(retry_fds.len(), 1);
    drop(retry_fds);
    drop(caller0);

    // 2. Two concurrent open_service calls behind a Barrier(2) share 1 ServiceProcess
    spawn_count.store(0, Ordering::Release);
    let c1 = broker
        .open_session("org.conc.svc", &sha, None, None)
        .unwrap();
    let c2 = broker
        .open_session("org.conc.svc", &sha, None, None)
        .unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let b1 = Arc::clone(&barrier);
    let b2 = Arc::clone(&barrier);

    let t1 = std::thread::spawn(move || {
        b1.wait();
        let (r, f) = broker_call(
            &c1,
            &json!({"op": "open_service", "package": "org.conc.svc", "component": "org.conc.svc.S2"}),
        );
        (c1, r, f)
    });
    let t2 = std::thread::spawn(move || {
        b2.wait();
        let (r, f) = broker_call(
            &c2,
            &json!({"op": "open_service", "package": "org.conc.svc", "component": "org.conc.svc.S2"}),
        );
        (c2, r, f)
    });

    let (_c1, r1, fds1) = t1.join().unwrap();
    let (_c2, r2, fds2) = t2.join().unwrap();
    assert_eq!(r1["ok"], true, "t1 failed: {r1}");
    assert_eq!(r2["ok"], true, "t2 failed: {r2}");
    assert_eq!(fds1.len(), 1);
    assert_eq!(fds2.len(), 1);
    assert_eq!(spawn_count.load(Ordering::Acquire), 1);
    drop(fds1);
    drop(fds2);

    // 3. open_service_for_stop waits while open_service_for_start is in flight, sharing the worker
    //    and setting restart_suppressed!
    spawn_count.store(0, Ordering::Release);
    *spawner.gate_comp.lock().unwrap() = Some("org.conc.svc.S3".to_owned());
    let cs = broker
        .open_session("org.conc.svc", &sha, None, None)
        .unwrap();
    let cstop = broker
        .open_session("org.conc.svc", &sha, None, None)
        .unwrap();

    let ts = std::thread::spawn(move || {
        let (r, f) = broker_call(
            &cs,
            &json!({"op": "open_service_for_start", "package": "org.conc.svc", "component": "org.conc.svc.S3"}),
        );
        (cs, r, f)
    });

    // Wait until open_service_for_start is inside spawner.spawn()
    {
        let mut guard = spawner.in_spawn.lock().unwrap();
        while !*guard {
            guard = spawner.cv.wait(guard).unwrap();
        }
    }

    let tstop = std::thread::spawn(move || {
        let (r, f) = broker_call(
            &cstop,
            &json!({"op": "open_service_for_stop", "package": "org.conc.svc", "component": "org.conc.svc.S3"}),
        );
        (cstop, r, f)
    });

    // Give open_service_for_stop a moment to enter the spawning_targets wait, then release spawn
    std::thread::sleep(Duration::from_millis(60));
    {
        *spawner.release_spawn.lock().unwrap() = true;
        spawner.cv.notify_all();
    }

    let (_cs, rs, sfds) = ts.join().unwrap();
    let (_cstop, rstop, stop_fds) = tstop.join().unwrap();
    assert_eq!(rs["ok"], true, "start failed: {rs}");
    assert_eq!(rstop["ok"], true, "stop failed: {rstop}");
    assert!(
        rstop.get("absent").is_none(),
        "stop missed spawning worker: {rstop}"
    );
    assert_eq!(sfds.len(), 1);
    assert_eq!(stop_fds.len(), 1);
    assert_eq!(spawn_count.load(Ordering::Acquire), 1);

    let key3 = (
        "org.conc.svc".to_owned(),
        sha.clone(),
        "org.conc.svc.S3".to_owned(),
    );
    let suppressed = {
        let g = broker.inner.state.lock().unwrap();
        let w = g.targets.get(&key3).unwrap();
        let meta = w.meta.lock().unwrap();
        meta.restart_suppressed && meta.restart_stop_token.is_some()
    };
    assert!(
        suppressed,
        "restart_suppressed must be set by waiting open_service_for_stop"
    );

    drop(sfds);
    drop(stop_fds);
    broker.close().await.unwrap();
}

// ---------------------------------------------------------------------------
// 7. Oversized JSON reply (> 65536 B) returns error JSON & keeps session alive
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_oversized_reply_returns_error_and_keeps_session_alive() {
    let (dir, reg) = setup_registry();
    let mut xml_body = String::from(r#"<application android:enabled="true">"#);
    for i in 0..210 {
        let pad = "a".repeat(310);
        xml_body.push_str(&format!(
            r#"<receiver android:name="org.big.rcv.R{i:03}_{pad}" android:exported="true"><intent-filter><action android:name="org.big.ACT"/></intent-filter></receiver>"#
        ));
    }
    xml_body.push_str("</application>");

    let (_uid, sha) = enroll_apk(&reg, dir.path(), "org.big.rcv", SIGNER_A, &xml_body, &[]);
    let broker = ServiceBroker::new(reg, tokio::runtime::Handle::current());
    let sock = broker
        .open_session("org.big.rcv", &sha, None, None)
        .unwrap();

    let (oversized, _) = broker_call(
        &sock,
        &json!({
            "op": "query_receivers",
            "package": "org.big.rcv",
            "action": "org.big.ACT",
        }),
    );
    assert_eq!(oversized["ok"], false);
    assert_eq!(oversized["error"], "Broker reply size or descriptor count");

    // Session MUST remain open!
    let (lp, _) = broker_call(&sock, &json!({"op": "list_packages"}));
    assert_eq!(lp["ok"], true);
    assert_eq!(lp["packages"].as_array().unwrap().len(), 1);

    drop(sock);
    broker.close().await.unwrap();
}

// ---------------------------------------------------------------------------
// 8. ServiceBroker::open_session callable from non-Tokio thread
// ---------------------------------------------------------------------------

#[test]
fn test_open_session_from_non_tokio_thread() {
    let (dir, reg) = setup_registry();
    let (_uid, sha) = enroll_apk(
        &reg,
        dir.path(),
        "org.sync.thread",
        SIGNER_A,
        r#"<application android:enabled="true"/>"#,
        &[],
    );
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let broker = ServiceBroker::new(reg, rt.handle().clone());

    let b2 = broker.clone();
    let sha2 = sha.clone();
    let sock = std::thread::spawn(move || {
        // Completely outside any Tokio runtime context!
        b2.open_session("org.sync.thread", &sha2, None, Some(":main"))
            .unwrap()
    })
    .join()
    .unwrap();

    let (lp, _) = broker_call(&sock, &json!({"op": "list_packages"}));
    assert_eq!(lp["ok"], true);
    drop(sock);
    rt.block_on(broker.close()).unwrap();
}

// ---------------------------------------------------------------------------
// 9. Receiver query "categories": null & non-ASCII dynamic registration limit
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_receiver_categories_null_and_dynamic_ascii_limit() {
    let (dir, reg) = setup_registry();
    let (_uid, sha) = enroll_apk(
        &reg,
        dir.path(),
        "org.ascii.rcv",
        SIGNER_A,
        r#"<application android:enabled="true">
            <receiver android:name="org.ascii.rcv.Rcv" android:exported="true">
                <intent-filter><action android:name="org.ascii.ACT"/></intent-filter>
            </receiver>
            <service android:name="org.ascii.rcv.Svc" android:exported="true">
                <intent-filter><action android:name="org.ascii.SVC"/></intent-filter>
            </service>
        </application>"#,
        &[],
    );
    let broker = ServiceBroker::new(reg, tokio::runtime::Handle::current());
    let sock = broker
        .open_session("org.ascii.rcv", &sha, None, Some("org.ascii.rcv"))
        .unwrap();

    // "categories": null accepted on query_receivers & resolve_service_action
    let (qr, _) = broker_call(
        &sock,
        &json!({
            "op": "query_receivers",
            "package": "org.ascii.rcv",
            "action": "org.ascii.ACT",
            "categories": null,
        }),
    );
    assert_eq!(qr["ok"], true);
    assert_eq!(qr["receivers"].as_array().unwrap().len(), 1);

    let (rs, _) = broker_call(
        &sock,
        &json!({
            "op": "resolve_service_action",
            "package": "org.ascii.rcv",
            "action": "org.ascii.SVC",
            "categories": null,
        }),
    );
    assert_eq!(rs["ok"], true);

    // 5500 x '\u{2603}' = 16500 UTF-8 bytes (< 32768), but > 33000 ASCII-escaped bytes (> 32768)
    let snowman_5500: String = std::iter::repeat_n('\u{2603}', 5500).collect();
    let big_action = format!("{}{}", &snowman_5500[..4095 * 3], "");
    // Split across multiple 4000-char actions to stay within per-value 4096 char limit
    let chunk: String = std::iter::repeat_n('\u{2603}', 2000).collect();
    let _ = big_action;
    let (over_ascii, _) = broker_call(
        &sock,
        &json!({
            "op": "register_dynamic_receiver",
            "receiver": "e".repeat(32),
            "filter": {
                "action": [format!("a{chunk}"), format!("b{chunk}"), format!("c{chunk}")],
                "category": [],
                "mime": [],
                "scheme": [],
                "priority": 0,
            },
            "permission": null,
            "flags": 2,
        }),
    );
    assert_eq!(over_ascii["ok"], false);
    assert_eq!(
        over_ascii["error"],
        "Dynamic receiver registration byte limit"
    );

    // 5000 x '\u{2603}' (~30,000 ASCII bytes <= 32768) succeeds
    let (under_ascii, _) = broker_call(
        &sock,
        &json!({
            "op": "register_dynamic_receiver",
            "receiver": "f".repeat(32),
            "filter": {
                "action": [format!("a{chunk}"), format!("b{chunk}")],
                "category": [],
                "mime": [],
                "scheme": [],
                "priority": 0,
            },
            "permission": null,
            "flags": 2,
        }),
    );
    assert_eq!(under_ascii["ok"], true);

    drop(sock);
    broker.close().await.unwrap();
}

// ---------------------------------------------------------------------------
// 10. Sticky crash-restart with slow-closing (>250ms) owned receiver lease
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_sticky_service_crash_restart_with_slow_owned_receiver_lease() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let (dir, reg) = setup_registry();
    let (_uid, sha) = enroll_apk(
        &reg,
        dir.path(),
        "org.sticky.slow",
        SIGNER_A,
        r#"<application android:enabled="true">
            <service android:name="org.sticky.slow.Svc" android:exported="true"/>
            <receiver android:name="org.sticky.slow.Rcv" android:process=":rcv" android:exported="true"/>
        </application>"#,
        &[],
    );

    struct SlowReceiverHandle {
        exit_code: Arc<Mutex<Option<i32>>>,
        join: Option<std::thread::JoinHandle<()>>,
        control_shutdown: StdUnixStream,
        session_shutdown: StdUnixStream,
    }

    impl WorkerHandle for SlowReceiverHandle {
        fn pid(&self) -> Option<u32> {
            Some(std::process::id())
        }
        fn try_wait(&mut self) -> shiraz_broker::Result<Option<i32>> {
            Ok(*self.exit_code.lock().unwrap())
        }
        fn wait_timeout(&mut self, timeout: Duration) -> shiraz_broker::Result<Option<i32>> {
            let deadline = std::time::Instant::now() + timeout;
            loop {
                if let Some(code) = self.try_wait()? {
                    if let Some(j) = self.join.take() {
                        let _ = j.join();
                    }
                    return Ok(Some(code));
                }
                let now = std::time::Instant::now();
                if now >= deadline {
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(10).min(deadline - now));
            }
        }
        fn kill_group(&mut self) -> shiraz_broker::Result<()> {
            shiraz_broker::ipc::shutdown_fd(self.control_shutdown.as_fd());
            shiraz_broker::ipc::shutdown_fd(self.session_shutdown.as_fd());
            let mut g = self.exit_code.lock().unwrap();
            if g.is_none() {
                *g = Some(-9);
            }
            Ok(())
        }
    }

    struct SlowOwnedSpawner {
        svc_spawns: Arc<AtomicUsize>,
        restarted: Arc<AtomicBool>,
    }

    impl WorkerSpawner for SlowOwnedSpawner {
        fn spawn(&self, spec: WorkerSpawnSpec) -> shiraz_broker::Result<Box<dyn WorkerHandle>> {
            if spec.worker_kind == "receiver" {
                let exit_code = Arc::new(Mutex::new(None));
                let ctrl_dup =
                    StdUnixStream::from(shiraz_broker::ipc::dup_cloexec(&spec.control_fd)?);
                let sess_dup =
                    StdUnixStream::from(shiraz_broker::ipc::dup_cloexec(&spec.session_fd)?);
                let ec_c = Arc::clone(&exit_code);
                let join = std::thread::spawn(move || {
                    let _ctrl = StdUnixStream::from(spec.control_fd);
                    let _sess = StdUnixStream::from(spec.session_fd);
                    std::thread::sleep(Duration::from_millis(1000));
                    let mut g = ec_c.lock().unwrap();
                    if g.is_none() {
                        *g = Some(0);
                    }
                });
                return Ok(Box::new(SlowReceiverHandle {
                    exit_code,
                    join: Some(join),
                    control_shutdown: ctrl_dup,
                    session_shutdown: sess_dup,
                }));
            }

            let call_idx = self.svc_spawns.fetch_add(1, Ordering::AcqRel) + 1;
            let restarted = Arc::clone(&self.restarted);
            let exit_code = Arc::new(Mutex::new(None));
            let ec_c = Arc::clone(&exit_code);
            let ctrl_dup = StdUnixStream::from(shiraz_broker::ipc::dup_cloexec(&spec.control_fd)?);
            let sess_dup = StdUnixStream::from(shiraz_broker::ipc::dup_cloexec(&spec.session_fd)?);

            let join = std::thread::spawn(move || {
                let ctrl = StdUnixStream::from(spec.control_fd);
                let sess = StdUnixStream::from(spec.session_fd);
                if call_idx == 1 {
                    let (allowed, _) =
                        broker_call(&sess, &json!({"op": "service_restart_allowed"}));
                    assert_eq!(allowed["ok"], true);
                    let (started_ack, _) =
                        broker_call(&sess, &json!({"op": "service_started", "started": true}));
                    assert_eq!(started_ack["ok"], true);

                    let (payload, mut fds) = shiraz_broker::ipc::read_payload_sync(
                        &ctrl,
                        Some(Duration::from_secs(5)),
                        1,
                        DEFAULT_MAX_FRAME,
                    )
                    .unwrap();
                    assert_eq!(payload.len(), 16);
                    let caller_uid = u32::from_be_bytes(payload[0..4].try_into().unwrap());
                    let ticket = u64::from_be_bytes(payload[8..16].try_into().unwrap());
                    let client = StdUnixStream::from(fds.pop().unwrap());
                    write_packet_sync(
                        &ctrl,
                        &json!({"uid": caller_uid, "start_ticket": ticket}),
                        &[],
                    )
                    .unwrap();

                    let (acc, _) = broker_call(
                        &sess,
                        &json!({"op": "service_start_accepted", "ticket": ticket, "start_id": 1}),
                    );
                    assert_eq!(acc["ok"], true);
                    let (comp, _) = broker_call(
                        &sess,
                        &json!({
                            "op": "service_start_completed",
                            "start_id": 1,
                            "restart_mode": 1,
                        }),
                    );
                    assert_eq!(comp["ok"], true, "service_start_completed failed: {comp}");
                    write_packet_sync(&client, &json!({"started": true}), &[]).unwrap();

                    // Hold a slow-closing (~1s) owned receiver lease, then crash!
                    let (rcv_rep, rcv_fds) = broker_call(
                        &sess,
                        &json!({
                            "op": "open_receiver",
                            "package": "org.sticky.slow",
                            "component": "org.sticky.slow.Rcv",
                        }),
                    );
                    assert_eq!(rcv_rep["ok"], true);
                    drop(rcv_fds);

                    *ec_c.lock().unwrap() = Some(1);
                    drop(sess);
                    drop(ctrl);
                } else {
                    let (payload, fds) = shiraz_broker::ipc::read_payload_sync(
                        &ctrl,
                        Some(Duration::from_secs(5)),
                        1,
                        DEFAULT_MAX_FRAME,
                    )
                    .unwrap();
                    assert!(fds.is_empty());
                    assert_eq!(payload, 1u32.to_be_bytes());
                    write_packet_sync(&ctrl, &json!({"restart_queued": true}), &[]).unwrap();
                    restarted.store(true, Ordering::Release);

                    let _ = shiraz_broker::ipc::read_payload_sync(
                        &ctrl,
                        Some(Duration::from_secs(5)),
                        0,
                        DEFAULT_MAX_FRAME,
                    );
                    drop(sess);
                    *ec_c.lock().unwrap() = Some(0);
                }
            });

            Ok(Box::new(ThreadWorkerHandle {
                exit_code,
                join: Some(join),
                control_shutdown: Some(ctrl_dup),
                session_shutdown: Some(sess_dup),
            }))
        }
    }

    let svc_spawns = Arc::new(AtomicUsize::new(0));
    let restarted = Arc::new(AtomicBool::new(false));
    let spawner = Arc::new(SlowOwnedSpawner {
        svc_spawns: Arc::clone(&svc_spawns),
        restarted: Arc::clone(&restarted),
    });

    let broker = ServiceBroker::with_options(
        reg,
        tokio::runtime::Handle::current(),
        BrokerOptions {
            spawner: Some(spawner),
            ..Default::default()
        },
    );

    let caller = broker
        .open_session("org.sticky.slow", &sha, None, None)
        .unwrap();
    let (started, sfds) = broker_call(
        &caller,
        &json!({
            "op": "open_service_for_start",
            "package": "org.sticky.slow",
            "component": "org.sticky.slow.Svc",
        }),
    );
    assert_eq!(started["ok"], true);
    wait_for_start_reply(sfds);

    let (rel, _) = broker_call(
        &caller,
        &json!({"op": "release_service", "lease": started["lease"]}),
    );
    assert_eq!(rel["ok"], true);

    let key = (
        "org.sticky.slow".to_owned(),
        sha.clone(),
        "org.sticky.slow.Svc".to_owned(),
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(6);
    loop {
        let in_targets = broker
            .inner
            .state
            .lock()
            .unwrap()
            .targets
            .contains_key(&key);
        if restarted.load(Ordering::Acquire) && in_targets {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "Timed out waiting for sticky crash-restart after slow owned lease (spawns={}, restarted={}, in_targets={})",
            svc_spawns.load(Ordering::Acquire),
            restarted.load(Ordering::Acquire),
            in_targets
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    assert_eq!(svc_spawns.load(Ordering::Acquire), 2);
    drop(caller);
    broker.close().await.unwrap();
}

// ---------------------------------------------------------------------------
// 11. start_job close() race cleanup & post-spawn MAX_JOB_AND_SYNC_PROCESSES
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn test_start_job_close_race_and_post_spawn_capacity_recheck() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Barrier, Condvar};

    // Part (a): start_job racing with ServiceBroker::close() during spawner.spawn
    {
        let (dir, reg) = setup_registry();
        let (uid, sha) = enroll_apk(
            &reg,
            dir.path(),
            "org.job.race",
            SIGNER_A,
            r#"<application android:enabled="true">
                <service android:name="org.job.race.JobSvc" android:permission="android.permission.BIND_JOB_SERVICE"/>
            </application>"#,
            &[],
        );

        struct RaceJobHandle {
            killed: Arc<AtomicBool>,
            exited: Arc<AtomicBool>,
            join: Option<std::thread::JoinHandle<()>>,
            ctrl_sd: StdUnixStream,
            sess_sd: StdUnixStream,
        }

        impl WorkerHandle for RaceJobHandle {
            fn pid(&self) -> Option<u32> {
                Some(std::process::id())
            }
            fn try_wait(&mut self) -> shiraz_broker::Result<Option<i32>> {
                if self.exited.load(Ordering::Acquire) {
                    Ok(Some(0))
                } else if self.killed.load(Ordering::Acquire) {
                    Ok(Some(-9))
                } else {
                    Ok(None)
                }
            }
            fn wait_timeout(&mut self, timeout: Duration) -> shiraz_broker::Result<Option<i32>> {
                let deadline = std::time::Instant::now() + timeout;
                loop {
                    if let Some(code) = self.try_wait()? {
                        if let Some(j) = self.join.take() {
                            let _ = j.join();
                        }
                        return Ok(Some(code));
                    }
                    let now = std::time::Instant::now();
                    if now >= deadline {
                        return Ok(None);
                    }
                    std::thread::sleep(Duration::from_millis(5).min(deadline - now));
                }
            }
            fn kill_group(&mut self) -> shiraz_broker::Result<()> {
                self.killed.store(true, Ordering::Release);
                shiraz_broker::ipc::shutdown_fd(self.ctrl_sd.as_fd());
                shiraz_broker::ipc::shutdown_fd(self.sess_sd.as_fd());
                Ok(())
            }
        }

        struct GatedRaceSpawner {
            in_spawn: Mutex<bool>,
            release: Mutex<bool>,
            cv: Condvar,
            killed: Arc<AtomicBool>,
            exited: Arc<AtomicBool>,
        }

        impl WorkerSpawner for GatedRaceSpawner {
            fn spawn(&self, spec: WorkerSpawnSpec) -> shiraz_broker::Result<Box<dyn WorkerHandle>> {
                *self.in_spawn.lock().unwrap() = true;
                self.cv.notify_all();
                let mut rel = self.release.lock().unwrap();
                while !*rel {
                    rel = self.cv.wait(rel).unwrap();
                }

                let ctrl_sd =
                    StdUnixStream::from(shiraz_broker::ipc::dup_cloexec(&spec.control_fd)?);
                let sess_sd =
                    StdUnixStream::from(shiraz_broker::ipc::dup_cloexec(&spec.session_fd)?);
                let killed = Arc::clone(&self.killed);
                let exited = Arc::clone(&self.exited);
                let exited_c = Arc::clone(&exited);
                let join = std::thread::spawn(move || {
                    let ctrl = StdUnixStream::from(spec.control_fd);
                    let _sess = StdUnixStream::from(spec.session_fd);
                    // Block reading control until shutdown/EOF; do NOT exit on its own.
                    let _ = read_packet_sync(&ctrl, Some(Duration::from_secs(10)), 0);
                    let _ = read_packet_sync(&ctrl, Some(Duration::from_secs(10)), 0);
                    exited_c.store(true, Ordering::Release);
                });
                Ok(Box::new(RaceJobHandle {
                    killed,
                    exited,
                    join: Some(join),
                    ctrl_sd,
                    sess_sd,
                }))
            }
        }

        let killed = Arc::new(AtomicBool::new(false));
        let exited = Arc::new(AtomicBool::new(false));
        let spawner = Arc::new(GatedRaceSpawner {
            in_spawn: Mutex::new(false),
            release: Mutex::new(false),
            cv: Condvar::new(),
            killed: Arc::clone(&killed),
            exited: Arc::clone(&exited),
        });

        let broker = ServiceBroker::with_options(
            reg,
            tokio::runtime::Handle::current(),
            BrokerOptions {
                spawner: Some(Arc::clone(&spawner) as Arc<dyn WorkerSpawner>),
                ..Default::default()
            },
        );

        let job_def = json!({
            "version": 2,
            "id": 1,
            "component": "org.job.race.JobSvc",
            "requires_storage_not_low": false,
            "persisted": false,
            "interval_ms": 0,
            "flex_ms": 0,
            "minimum_latency_ms": 0,
            "deadline_ms": Value::Null,
            "backoff_policy": 0,
            "initial_backoff_ms": 10_000,
            "extras": {}
        });

        let b_clone = broker.clone();
        let sha_clone = sha.clone();
        let t_job = std::thread::spawn(move || {
            b_clone.start_job(i64::from(uid), &sha_clone, &job_def, 30, None, false, None)
        });

        {
            let mut g = spawner.in_spawn.lock().unwrap();
            while !*g {
                g = spawner.cv.wait(g).unwrap();
            }
        }

        broker.close().await.unwrap();
        {
            *spawner.release.lock().unwrap() = true;
            spawner.cv.notify_all();
        }

        let res = t_job.join().unwrap();
        assert!(
            matches!(res, Err(BrokerError::Closed(_))),
            "expected Err(Closed), got {}",
            res.err().map(|e| e.to_string()).unwrap_or_default()
        );
        assert!(
            killed.load(Ordering::Acquire) || exited.load(Ordering::Acquire),
            "orphaned JobProcess was not closed/killed synchronously before start_job returned"
        );
        let g = broker.inner.state.lock().unwrap();
        assert!(g.processes.is_empty());
        assert!(g.sessions.is_empty());
        assert!(g.live_processes.is_empty());
    }

    // Part (b): concurrent start_job calls respect MAX_JOB_AND_SYNC_PROCESSES (64) post-spawn
    {
        let (dir, reg) = setup_registry();
        let mut xml_body = String::from(r#"<application android:enabled="true">"#);
        for i in 0..67 {
            xml_body.push_str(&format!(
                r#"<service android:name="org.job.cap.J{i}" android:process=":j{i}" android:permission="android.permission.BIND_JOB_SERVICE"/>"#
            ));
        }
        xml_body.push_str("</application>");

        let (uid, sha) = enroll_apk(&reg, dir.path(), "org.job.cap", SIGNER_A, &xml_body, &[]);

        struct CapJobHandle {
            closed_flag: Arc<AtomicBool>,
            exit_code: Arc<Mutex<Option<i32>>>,
            join: Option<std::thread::JoinHandle<()>>,
            ctrl_sd: StdUnixStream,
            sess_sd: StdUnixStream,
        }

        impl WorkerHandle for CapJobHandle {
            fn pid(&self) -> Option<u32> {
                Some(std::process::id())
            }
            fn try_wait(&mut self) -> shiraz_broker::Result<Option<i32>> {
                Ok(*self.exit_code.lock().unwrap())
            }
            fn wait_timeout(&mut self, timeout: Duration) -> shiraz_broker::Result<Option<i32>> {
                let deadline = std::time::Instant::now() + timeout;
                loop {
                    if let Some(code) = self.try_wait()? {
                        self.closed_flag.store(true, Ordering::Release);
                        if let Some(j) = self.join.take() {
                            let _ = j.join();
                        }
                        return Ok(Some(code));
                    }
                    let now = std::time::Instant::now();
                    if now >= deadline {
                        return Ok(None);
                    }
                    std::thread::sleep(Duration::from_millis(5).min(deadline - now));
                }
            }
            fn kill_group(&mut self) -> shiraz_broker::Result<()> {
                self.closed_flag.store(true, Ordering::Release);
                shiraz_broker::ipc::shutdown_fd(self.ctrl_sd.as_fd());
                shiraz_broker::ipc::shutdown_fd(self.sess_sd.as_fd());
                let mut g = self.exit_code.lock().unwrap();
                if g.is_none() {
                    *g = Some(-9);
                }
                Ok(())
            }
        }

        struct CapJobSpawner {
            race_barrier: Mutex<Option<Arc<Barrier>>>,
            spawned_handles: Mutex<Vec<(String, Arc<AtomicBool>)>>,
            spawn_calls: AtomicUsize,
        }

        impl WorkerSpawner for CapJobSpawner {
            fn spawn(&self, spec: WorkerSpawnSpec) -> shiraz_broker::Result<Box<dyn WorkerHandle>> {
                self.spawn_calls.fetch_add(1, Ordering::AcqRel);
                let barrier = self.race_barrier.lock().unwrap().clone();
                if let Some(b) = barrier {
                    b.wait();
                }

                let closed_flag = Arc::new(AtomicBool::new(false));
                self.spawned_handles
                    .lock()
                    .unwrap()
                    .push((spec.component.clone(), Arc::clone(&closed_flag)));

                let exit_code = Arc::new(Mutex::new(None));
                let ec_c = Arc::clone(&exit_code);
                let cf_c = Arc::clone(&closed_flag);
                let ctrl_sd =
                    StdUnixStream::from(shiraz_broker::ipc::dup_cloexec(&spec.control_fd)?);
                let sess_sd =
                    StdUnixStream::from(shiraz_broker::ipc::dup_cloexec(&spec.session_fd)?);
                let join = std::thread::spawn(move || {
                    let ctrl = StdUnixStream::from(spec.control_fd);
                    let _sess = StdUnixStream::from(spec.session_fd);
                    // Wait for launch packet, then block until shutdown/EOF.
                    let _ = read_packet_sync(&ctrl, Some(Duration::from_secs(10)), 0);
                    let _ = read_packet_sync(&ctrl, Some(Duration::from_secs(10)), 0);
                    cf_c.store(true, Ordering::Release);
                    let mut g = ec_c.lock().unwrap();
                    if g.is_none() {
                        *g = Some(0);
                    }
                });
                Ok(Box::new(CapJobHandle {
                    closed_flag,
                    exit_code,
                    join: Some(join),
                    ctrl_sd,
                    sess_sd,
                }))
            }
        }

        let spawner = Arc::new(CapJobSpawner {
            race_barrier: Mutex::new(None),
            spawned_handles: Mutex::new(Vec::new()),
            spawn_calls: AtomicUsize::new(0),
        });
        let broker = ServiceBroker::with_options(
            reg,
            tokio::runtime::Handle::current(),
            BrokerOptions {
                spawner: Some(Arc::clone(&spawner) as Arc<dyn WorkerSpawner>),
                ..Default::default()
            },
        );

        let make_def = |i: usize| {
            json!({
                "version": 2,
                "id": (i as i32) + 1,
                "component": format!("org.job.cap.J{i}"),
                "requires_storage_not_low": false,
                "persisted": false,
                "interval_ms": 0,
                "flex_ms": 0,
                "minimum_latency_ms": 0,
                "deadline_ms": Value::Null,
                "backoff_policy": 0,
                "initial_backoff_ms": 10_000,
                "extras": {}
            })
        };

        // Pre-populate 63 job processes (0..63).
        let mut live_jobs = Vec::new();
        for i in 0..63 {
            let jp = broker
                .start_job(i64::from(uid), &sha, &make_def(i), 30, None, false, None)
                .unwrap();
            live_jobs.push(jp);
        }
        assert_eq!(broker.inner.state.lock().unwrap().processes.len(), 63);

        // Race 3 concurrent start_job calls (63, 64, 65) synchronized inside spawner.spawn!
        *spawner.race_barrier.lock().unwrap() = Some(Arc::new(Barrier::new(3)));
        let start_barrier = Arc::new(Barrier::new(3));
        let mut threads = Vec::new();
        for i in 63..66 {
            let b = broker.clone();
            let s = sha.clone();
            let def = make_def(i);
            let sb = Arc::clone(&start_barrier);
            threads.push(std::thread::spawn(move || {
                sb.wait();
                (
                    format!("org.job.cap.J{i}"),
                    b.start_job(i64::from(uid), &s, &def, 30, None, false, None),
                )
            }));
        }

        let mut ok_comps = Vec::new();
        let mut err_comps = Vec::new();
        for t in threads {
            let (comp, res) = t.join().unwrap();
            match res {
                Ok(jp) => {
                    ok_comps.push(comp);
                    live_jobs.push(jp);
                }
                Err(BrokerError::Runtime(msg)) => {
                    assert_eq!(msg, "Broker process limit exceeded");
                    err_comps.push(comp);
                }
                Err(other) => panic!("unexpected error for {comp}: {other}"),
            }
        }
        assert_eq!(ok_comps.len(), 1);
        assert_eq!(err_comps.len(), 2);
        assert_eq!(broker.inner.state.lock().unwrap().processes.len(), 64);

        // Both rejected spawned JobProcesses must already be closed synchronously!
        {
            let handles = spawner.spawned_handles.lock().unwrap();
            for comp in &err_comps {
                let found = handles
                    .iter()
                    .find(|(c, _)| c == comp)
                    .expect("rejected component must have been spawned");
                assert!(
                    found.1.load(Ordering::Acquire),
                    "excess spawned JobProcess {comp} was not closed synchronously"
                );
            }
        }

        // Subsequent start_job (66) fails pre-spawn without invoking spawner.spawn!
        let calls_before = spawner.spawn_calls.load(Ordering::Acquire);
        *spawner.race_barrier.lock().unwrap() = None;
        let pre_err =
            match broker.start_job(i64::from(uid), &sha, &make_def(66), 30, None, false, None) {
                Err(e) => e,
                Ok(_) => panic!("expected Broker worker limit error"),
            };
        assert!(matches!(pre_err, BrokerError::Runtime(_)));
        assert_eq!(spawner.spawn_calls.load(Ordering::Acquire), calls_before);

        drop(live_jobs);
        broker.close().await.unwrap();
    }
}

#[test]
fn isolated_services_get_unique_5_key_summary_and_no_live_process_collision() {
    let (_tmp, reg) = setup_registry();
    let dir = _tmp.path();
    let (uid, sha) = enroll_apk(
        &reg,
        dir,
        "org.iso.broker",
        SIGNER_A,
        r#"<application>
             <service android:name=".IsoA" android:exported="false" android:isolatedProcess="true"/>
             <service android:name=".IsoB" android:exported="false" android:isolatedProcess="true"/>
           </application>"#,
        &[],
    );

    let auth_a = reg
        .authorize_service(
            i64::from(uid),
            "org.iso.broker",
            "org.iso.broker.IsoA",
            Some(&sha),
        )
        .expect("auth IsoA");
    let auth_b = reg
        .authorize_service(
            i64::from(uid),
            "org.iso.broker",
            "org.iso.broker.IsoB",
            Some(&sha),
        )
        .expect("auth IsoB");
    let sum_a = shiraz_broker::jobs::build_job_service_summary(
        &auth_a.package,
        auth_a.uid,
        &auth_a.apk_sha256,
        &auth_a.service,
    );
    let sum_b = shiraz_broker::jobs::build_job_service_summary(
        &auth_b.package,
        auth_b.uid,
        &auth_b.apk_sha256,
        &auth_b.service,
    );
    // Strict 5-field wire schema for ServiceBrokerClient.readResolution
    let keys_a: std::collections::BTreeSet<&str> = sum_a
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys_a,
        std::collections::BTreeSet::from(["apk_sha256", "component", "package", "process", "uid"])
    );
    assert_ne!(sum_a["process"], "org.iso.broker");
    assert_ne!(sum_b["process"], "org.iso.broker");
    assert_ne!(sum_a["process"], sum_b["process"]);
    assert_eq!(
        sum_a["process"].as_str().unwrap(),
        "org.iso.broker:isolated.org.iso.broker.IsoA"
    );
    assert_eq!(
        sum_b["process"].as_str().unwrap(),
        "org.iso.broker:isolated.org.iso.broker.IsoB"
    );

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let spawner = Arc::new(FnWorkerSpawner {
        handler: Arc::new(|spec, code| {
            let ctrl = StdUnixStream::from(spec.control_fd);
            let _sess = StdUnixStream::from(spec.session_fd);
            if let Ok((ep_req, mut ep_fds)) = shiraz_broker::ipc::read_payload_sync(
                &ctrl,
                Some(Duration::from_secs(5)),
                1,
                DEFAULT_MAX_FRAME,
            ) && ep_req.len() == 4
            {
                let caller_uid = u32::from_be_bytes(ep_req[0..4].try_into().unwrap());
                ep_fds.clear();
                let _ = write_packet_sync(&ctrl, &json!({"uid": caller_uid}), &[]);
                let _ = shiraz_broker::ipc::read_payload_sync(
                    &ctrl,
                    Some(Duration::from_secs(2)),
                    0,
                    DEFAULT_MAX_FRAME,
                );
            }
            *code.lock().unwrap() = Some(0);
        }),
    });
    let broker = ServiceBroker::with_options(
        reg,
        rt.handle().clone(),
        BrokerOptions {
            spawner: Some(spawner),
            ..BrokerOptions::default()
        },
    );

    // Main app session + both isolated services open concurrently without live_processes collision.
    let app_sock = broker
        .open_session("org.iso.broker", &sha, None, Some("org.iso.broker"))
        .expect("open app session");
    let (rep_a, fds_a) = broker_call(
        &app_sock,
        &json!({
            "op": "open_service",
            "package": "org.iso.broker",
            "component": "org.iso.broker.IsoA"
        }),
    );
    assert_eq!(rep_a["ok"], json!(true), "IsoA open failed: {rep_a}");
    assert_eq!(fds_a.len(), 1);

    let (rep_b, fds_b) = broker_call(
        &app_sock,
        &json!({
            "op": "open_service",
            "package": "org.iso.broker",
            "component": "org.iso.broker.IsoB"
        }),
    );
    assert_eq!(rep_b["ok"], json!(true), "IsoB open failed: {rep_b}");
    assert_eq!(fds_b.len(), 1);

    drop(fds_a);
    drop(fds_b);
    drop(app_sock);
    rt.block_on(broker.close()).unwrap();
}
