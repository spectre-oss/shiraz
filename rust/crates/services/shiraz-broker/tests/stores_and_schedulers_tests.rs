// SPDX-License-Identifier: GPL-3.0-only
//! Integration tests for `AccountStore` + `AccountWatch`, `PendingIntentStore` +
//! `PendingIntentDispatch`, `JobStore` + `job_work` + `JobConstraints` + `JobRecovery` +
//! `JobProcess` + `JobScheduler` + `foreground_admission`, and `SyncRequests` +
//! `SyncDispatch` + `SyncScheduler`.

use std::fs;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream as StdUnixStream;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use shiraz_broker::accounts::AccountStore;
use shiraz_broker::ipc::{
    DEFAULT_MAX_FRAME, read_packet_sync, read_payload_sync, shutdown_fd, write_packet_sync,
};
use shiraz_broker::jobs::constraints::{
    deadline_expired, elapsed_ms, observe_storage, sample_clock, satisfied,
};
use shiraz_broker::jobs::recovery::{
    LockCollector, create_lifetime, probe_lifetime, recover_claim, recovery_candidates,
    register_recovery, retire_lock,
};
use shiraz_broker::jobs::store::JobStore;
use shiraz_broker::pending_intent::PendingIntentStore;
use shiraz_broker::server::{BrokerOptions, ServiceBroker};
use shiraz_broker::services::{WorkerHandle, WorkerSpawnSpec, WorkerSpawner};
use shiraz_broker::sync::SyncRequests;
use shiraz_broker::sync::dispatch::{SyncStatus, parse_outcome};
use shiraz_registry::{EnrollOptions, PackageRegistry, StaticSignerVerifier};
use shiraz_types::Sha256;
use shiraz_wire::base64;
use shiraz_wire::job_definition::JobDefinition;
use shiraz_wire::pending_intent::{
    FLAG_CANCEL_CURRENT, FLAG_IMMUTABLE, FLAG_MUTABLE, FLAG_NO_CREATE, FLAG_ONE_SHOT,
    FLAG_UPDATE_CURRENT,
};
use shiraz_wire::sync_dispatch::SyncDispatchClaim;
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

fn setup_registry() -> (TempDir, PackageRegistry) {
    let dir = tempfile::Builder::new()
        .prefix("shiraz-broker-store-test-")
        .tempdir()
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let reg = PackageRegistry::open(dir.path().join("reg")).unwrap();
    (dir, reg)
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

fn broker_call(sock: &StdUnixStream, req: &Value) -> (Value, Vec<std::os::fd::OwnedFd>) {
    write_packet_sync(sock, req, &[]).unwrap();
    read_packet_sync(sock, Some(Duration::from_secs(5)), 1).unwrap()
}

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
        let code = *self.exit_code.lock().unwrap();
        if code.is_some() {
            self.control_shutdown.take();
            self.session_shutdown.take();
            if let Some(j) = self.join.take() {
                let _ = j.join();
            }
        }
        Ok(code)
    }

    fn wait_timeout(&mut self, timeout: Duration) -> shiraz_broker::Result<Option<i32>> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if let Some(code) = *self.exit_code.lock().unwrap() {
                self.control_shutdown.take();
                self.session_shutdown.take();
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
            shutdown_fd(s.as_fd());
        }
        if let Some(ref s) = self.session_shutdown {
            shutdown_fd(s.as_fd());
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
// 1. AccountStore (all 15 actions) & AccountWatch
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_accounts_all_15_actions_and_watch_revocation() {
    let (dir, reg) = setup_registry();
    let auth_xml = br#"<account-authenticator xmlns:android="http://schemas.android.com/apk/res/android" android:accountType="example.sync"/>"#;
    let custom_auth_xml = br#"<account-authenticator xmlns:android="http://schemas.android.com/apk/res/android" android:accountType="example.custom" android:customTokens="true"/>"#;
    let (uid, sha) = enroll_apk(
        &reg,
        dir.path(),
        "org.acc.app",
        SIGNER_A,
        r#"<application android:enabled="true">
            <service android:name="org.acc.app.AuthSvc" android:exported="true">
                <intent-filter><action android:name="android.accounts.AccountAuthenticator"/></intent-filter>
                <meta-data android:name="android.accounts.AccountAuthenticator" android:resource="@xml/auth"/>
            </service>
            <service android:name="org.acc.app.CustomAuthSvc" android:exported="true">
                <intent-filter><action android:name="android.accounts.AccountAuthenticator"/></intent-filter>
                <meta-data android:name="android.accounts.AccountAuthenticator" android:resource="@xml/custom_auth"/>
            </service>
        </application>"#,
        &[
            ("res/xml/auth.xml", auth_xml),
            ("res/xml/custom_auth.xml", custom_auth_xml),
        ],
    );

    let broker = ServiceBroker::new(reg.clone(), tokio::runtime::Handle::current());
    let sock = broker
        .open_session("org.acc.app", &sha, None, None)
        .unwrap();

    // Watch accounts first -> capture initial revision & notice FD
    let (w, w_fds) = broker_call(&sock, &json!({"op": "watch_accounts"}));
    assert_eq!(w["ok"], true);
    let lease = w["lease"].as_str().unwrap().to_owned();
    let initial_rev = w["revision"].as_str().unwrap().to_owned();
    let notice_fd = StdUnixStream::from(w_fds.into_iter().next().unwrap());

    // 2nd watch in same session rejected
    let (w2, _) = broker_call(&sock, &json!({"op": "watch_accounts"}));
    assert_eq!(w2["ok"], false);

    // 1. add
    let add_r = broker_call(
        &sock,
        &json!({
            "op": "account_operation",
            "request": {
                "action": "add",
                "type": "example.sync",
                "name": "alice",
                "password": "pw1",
                "extras": {"k": "v"}
            }
        }),
    )
    .0;
    assert_eq!(add_r["ok"], true);
    assert_eq!(add_r["result"], true);

    // AccountWatch should emit change notice on notice_fd!
    let (notice, _) = read_packet_sync(&notice_fd, Some(Duration::from_secs(3)), 0).unwrap();
    assert_ne!(notice["revision"].as_str().unwrap(), initial_rev);

    // 2. list & 3. snapshot
    let list_r = broker_call(
        &sock,
        &json!({"op": "account_operation", "request": {"action": "list", "type": "example.sync"}}),
    )
    .0;
    assert_eq!(
        list_r["result"],
        json!([{"type": "example.sync", "name": "alice"}])
    );

    let snap_r = broker_call(
        &sock,
        &json!({"op": "account_operation", "request": {"action": "snapshot"}}),
    )
    .0;
    assert_eq!(snap_r["result"]["accounts"][0]["name"], "alice");

    // 4. get_password & 5. set_password
    assert_eq!(
        broker_call(
            &sock,
            &json!({"op": "account_operation", "request": {"action": "get_password", "type": "example.sync", "name": "alice"}})
        )
        .0["result"],
        "pw1"
    );
    assert_eq!(
        broker_call(
            &sock,
            &json!({"op": "account_operation", "request": {"action": "set_password", "type": "example.sync", "name": "alice", "value": "pw2"}})
        )
        .0["ok"],
        true
    );
    assert_eq!(
        broker_call(
            &sock,
            &json!({"op": "account_operation", "request": {"action": "get_password", "type": "example.sync", "name": "alice"}})
        )
        .0["result"],
        "pw2"
    );
    assert_eq!(
        broker_call(
            &sock,
            &json!({"op": "account_operation", "request": {"action": "set_password", "type": "example.sync", "name": "alice", "value": Value::Null}})
        )
        .0["ok"],
        true
    );
    assert_eq!(
        broker_call(
            &sock,
            &json!({"op": "account_operation", "request": {"action": "get_password", "type": "example.sync", "name": "alice"}})
        )
        .0["result"],
        Value::Null
    );

    // 6. prepare_token, 7. commit_token, 8. get_token, 9. set_token, 10. invalidate
    let prep = broker_call(
        &sock,
        &json!({"op": "account_operation", "request": {"action": "prepare_token", "type": "example.sync", "name": "alice", "key": "oauth"}}),
    )
    .0;
    assert_eq!(prep["ok"], true);
    let tok_rev = prep["result"]["revision"].as_str().unwrap().to_owned();
    assert_eq!(
        broker_call(
            &sock,
            &json!({
                "op": "account_operation",
                "request": {
                    "action": "commit_token",
                    "type": "example.sync",
                    "name": "alice",
                    "key": "oauth",
                    "value": "tok1",
                    "expected_uid": uid,
                    "expected_sha256": sha,
                    "revision": tok_rev,
                }
            })
        )
        .0["result"],
        true
    );
    assert_eq!(
        broker_call(
            &sock,
            &json!({"op": "account_operation", "request": {"action": "get_token", "type": "example.sync", "name": "alice", "key": "oauth"}})
        )
        .0["result"],
        "tok1"
    );
    assert_eq!(
        broker_call(
            &sock,
            &json!({"op": "account_operation", "request": {"action": "set_token", "type": "example.sync", "name": "alice", "key": "oauth", "value": "tok2"}})
        )
        .0["ok"],
        true
    );
    assert_eq!(
        broker_call(
            &sock,
            &json!({"op": "account_operation", "request": {"action": "invalidate", "type": "example.sync", "value": "tok2"}})
        )
        .0["ok"],
        true
    );
    assert_eq!(
        broker_call(
            &sock,
            &json!({"op": "account_operation", "request": {"action": "get_token", "type": "example.sync", "name": "alice", "key": "oauth"}})
        )
        .0["result"],
        Value::Null
    );

    // 11. prepare_custom_token & 12. commit_custom_token (on custom-token authenticator)
    assert_eq!(
        broker_call(
            &sock,
            &json!({"op": "account_operation", "request": {"action": "add", "type": "example.custom", "name": "alice_c", "password": Value::Null, "extras": {}}})
        )
        .0["result"],
        true
    );
    let (_notice_c, _) = read_packet_sync(&notice_fd, Some(Duration::from_secs(3)), 0).unwrap();

    let prep_c = broker_call(
        &sock,
        &json!({"op": "account_operation", "request": {"action": "prepare_custom_token", "type": "example.custom", "name": "alice_c", "key": "scope1"}}),
    )
    .0;
    assert_eq!(prep_c["result"]["custom_tokens"], true);
    let c_rev = prep_c["result"]["revision"].as_str().unwrap().to_owned();
    assert_eq!(
        broker_call(
            &sock,
            &json!({
                "op": "account_operation",
                "request": {
                    "action": "commit_custom_token",
                    "type": "example.custom",
                    "name": "alice_c",
                    "key": "scope1",
                    "value": "ctok1",
                    "expected_uid": uid,
                    "expected_sha256": sha,
                    "revision": c_rev,
                    "expires_ms": 4_102_444_800_000i64,
                }
            })
        )
        .0["result"],
        true
    );

    // 13. get_data & 14. set_data
    assert_eq!(
        broker_call(
            &sock,
            &json!({"op": "account_operation", "request": {"action": "get_data", "type": "example.sync", "name": "alice", "key": "k"}})
        )
        .0["result"],
        "v"
    );
    assert_eq!(
        broker_call(
            &sock,
            &json!({"op": "account_operation", "request": {"action": "set_data", "type": "example.sync", "name": "alice", "key": "k2", "value": "v2"}})
        )
        .0["ok"],
        true
    );
    assert_eq!(
        broker_call(
            &sock,
            &json!({"op": "account_operation", "request": {"action": "get_data", "type": "example.sync", "name": "alice", "key": "k2"}})
        )
        .0["result"],
        "v2"
    );

    // 15. remove
    assert_eq!(
        broker_call(
            &sock,
            &json!({"op": "account_operation", "request": {"action": "remove", "type": "example.sync", "name": "alice"}})
        )
        .0["result"],
        true
    );

    // Watch notice for remove
    let (_notice2, _) = read_packet_sync(&notice_fd, Some(Duration::from_secs(3)), 0).unwrap();

    // Unwatch and verify notice FD closes
    let (uw, _) = broker_call(&sock, &json!({"op": "unwatch_accounts", "lease": lease}));
    assert_eq!(uw["ok"], true);
    assert!(read_packet_sync(&notice_fd, Some(Duration::from_secs(2)), 0).is_err());

    // Verify AccountStore direct API rejects unknown actions cleanly
    let store = AccountStore::new(&reg);
    let err = store.operate(10_000, &sha, &json!({"action": "bogus"}));
    assert!(err.is_err());

    drop(sock);
    broker.close().await.unwrap();
}

// ---------------------------------------------------------------------------
// 2. PendingIntentStore & Live Dispatch (including uncertain: true)
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_pending_intent_store_and_live_dispatch() {
    let (dir, reg) = setup_registry();
    let (uid_host, sha_host) = enroll_apk(
        &reg,
        dir.path(),
        "org.pi.host",
        SIGNER_A,
        r#"<application android:enabled="true"/>"#,
        &[],
    );
    let (uid_sender, sha_sender) = enroll_apk(
        &reg,
        dir.path(),
        "org.pi.sender",
        SIGNER_B,
        r#"<application android:enabled="true"/>"#,
        &[],
    );

    // Store-level flag behavior
    let store = PendingIntentStore::new(&reg);
    assert!(
        store
            .obtain(
                i64::from(uid_host),
                &sha_host,
                1,
                10,
                b"id",
                b"p1",
                i64::from(FLAG_IMMUTABLE | FLAG_NO_CREATE)
            )
            .unwrap()
            .is_none()
    );
    let created = store
        .obtain(
            i64::from(uid_host),
            &sha_host,
            1,
            10,
            b"id",
            b"p1",
            i64::from(FLAG_MUTABLE | FLAG_ONE_SHOT),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        store
            .inspect(i64::from(uid_host), &sha_host, created.token.as_str())
            .unwrap()
            .token,
        created.token
    );
    // Non-owner cancel rejected, bearer inspect shows owner uid
    assert_eq!(
        store
            .inspect(i64::from(uid_sender), &sha_sender, created.token.as_str())
            .unwrap()
            .uid
            .get(),
        uid_host
    );
    assert!(
        store
            .cancel(i64::from(uid_sender), &sha_sender, created.token.as_str())
            .is_err()
    );

    let updated = store
        .obtain(
            i64::from(uid_host),
            &sha_host,
            1,
            10,
            b"id",
            b"p2",
            i64::from(FLAG_MUTABLE | FLAG_ONE_SHOT | FLAG_UPDATE_CURRENT),
        )
        .unwrap()
        .unwrap();
    assert_eq!(updated.token, created.token);

    let replaced = store
        .obtain(
            i64::from(uid_host),
            &sha_host,
            1,
            10,
            b"id",
            b"p3",
            i64::from(FLAG_IMMUTABLE | FLAG_CANCEL_CURRENT),
        )
        .unwrap()
        .unwrap();
    assert_ne!(replaced.token, created.token);

    let broker = ServiceBroker::new(reg, tokio::runtime::Handle::current());
    let host_sess = broker
        .open_session("org.pi.host", &sha_host, None, Some(":pi"))
        .unwrap();
    let sender_sess = broker
        .open_session("org.pi.sender", &sha_sender, None, None)
        .unwrap();

    // Register host channel
    let (hr, h_fds) = broker_call(&host_sess, &json!({"op": "pending_intent_host"}));
    assert_eq!(hr["ok"], true);
    let host_chan = StdUnixStream::from(h_fds.into_iter().next().unwrap());

    // Create live token via broker
    let id_b64 = base64::encode(b"live-id");
    let (obt, _) = broker_call(
        &host_sess,
        &json!({
            "op": "pending_intent_live_obtain",
            "snapshot": SIGNER_A,
            "kind": 2,
            "request_code": 77,
            "identity": id_b64,
            "flags": FLAG_ONE_SHOT | FLAG_IMMUTABLE,
        }),
    );
    assert_eq!(obt["ok"], true);
    let live_tok = obt["pending_intent"]["token"].as_str().unwrap().to_owned();

    // Host thread handles one delivery
    let host_thread = std::thread::spawn(move || {
        let (deliver, _) = read_packet_sync(&host_chan, Some(Duration::from_secs(5)), 0).unwrap();
        assert_eq!(deliver["op"], "pending_intent_deliver");
        let (fill_pkt, _) = read_packet_sync(&host_chan, Some(Duration::from_secs(5)), 0).unwrap();
        assert!(fill_pkt.get("fill").is_some());
        write_packet_sync(&host_chan, &json!({"ok": true}), &[]).unwrap();
    });

    // Creator or sender can send via broker (note: ONE_SHOT consumes after claim)
    let (send_rep, send_fds) = broker_call(
        &host_sess,
        &json!({"op": "pending_intent_send", "token": live_tok, "fill": Value::Null}),
    );
    assert_eq!(send_rep["ok"], true);
    let client_res_fd = StdUnixStream::from(send_fds.into_iter().next().unwrap());
    let (delivered, _) = read_packet_sync(&client_res_fd, Some(Duration::from_secs(5)), 0).unwrap();
    assert_eq!(delivered["ok"], true);
    host_thread.join().unwrap();

    // Create a second token whose host closes WITHOUT acknowledging -> uncertain: true on result channel!
    let host_sess2 = broker
        .open_session("org.pi.host", &sha_host, None, Some(":pi2"))
        .unwrap();
    let (hr2, h2_fds) = broker_call(&host_sess2, &json!({"op": "pending_intent_host"}));
    assert_eq!(hr2["ok"], true);
    let host2_chan = StdUnixStream::from(h2_fds.into_iter().next().unwrap());
    let (obt2, _) = broker_call(
        &host_sess2,
        &json!({
            "op": "pending_intent_live_obtain",
            "snapshot": SIGNER_B,
            "kind": 2,
            "request_code": 88,
            "identity": base64::encode(b"id2"),
            "flags": FLAG_ONE_SHOT | FLAG_IMMUTABLE,
        }),
    );
    let tok2 = obt2["pending_intent"]["token"].as_str().unwrap().to_owned();
    let t2 = std::thread::spawn(move || {
        // Read deliver packet then drop host2_chan immediately without ack!
        let _ = read_packet_sync(&host2_chan, Some(Duration::from_secs(5)), 0);
        drop(host2_chan);
    });
    let (send2_rep, send2_fds) = broker_call(
        &host_sess2,
        &json!({"op": "pending_intent_send", "token": tok2, "fill": Value::Null}),
    );
    assert_eq!(send2_rep["ok"], true);
    let res2_fd = StdUnixStream::from(send2_fds.into_iter().next().unwrap());
    let (outcome2, _) = read_packet_sync(&res2_fd, Some(Duration::from_secs(5)), 0).unwrap();
    t2.join().unwrap();
    assert_eq!(outcome2["ok"], false);
    assert_eq!(outcome2["uncertain"], true);

    drop(sender_sess);
    drop(host_sess);
    drop(host_sess2);
    broker.close().await.unwrap();
}

// ---------------------------------------------------------------------------
// 3. Jobs: JobStore, job_work, Constraints, Recovery/flock, JobScheduler & Foreground Preemption
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_jobs_store_work_recovery_scheduler_and_foreground_preemption() {
    let (dir, reg) = setup_registry();
    let (uid, sha) = enroll_apk(
        &reg,
        dir.path(),
        "org.job.app",
        SIGNER_A,
        r#"<uses-permission android:name="android.permission.RECEIVE_BOOT_COMPLETED"/>
        <application android:enabled="true">
            <service android:name="org.job.app.MyJobSvc" android:permission="android.permission.BIND_JOB_SERVICE"/>
            <service android:name="org.job.app.FgSvc" android:exported="true"/>
        </application>"#,
        &[],
    );

    // Constraints & Clock
    let clk = sample_clock().unwrap();
    assert!(clk.elapsed_ms >= 0);
    assert!(elapsed_ms().unwrap() >= 0);
    let st = observe_storage(dir.path()).unwrap();
    assert!(st.total_bytes > 0);
    assert!(!deadline_expired(0, None, 100).unwrap());
    assert!(deadline_expired(0, Some(50), 100).unwrap());

    let job_def = json!({
        "version": 2,
        "id": 7,
        "component": "org.job.app.MyJobSvc",
        "requires_storage_not_low": true,
        "persisted": false,
        "interval_ms": 0,
        "flex_ms": 0,
        "minimum_latency_ms": 0,
        "deadline_ms": Value::Null,
        "backoff_policy": 0,
        "initial_backoff_ms": 10_000,
        "extras": {"k": {"type": "string", "value": "v"}}
    });
    let parsed_def = JobDefinition::from_json_value(&job_def).unwrap();
    assert!(satisfied(&parsed_def, dir.path(), "org.job.app", false));

    // JobStore + job_work + Recovery flock
    let store = JobStore::new(&reg);
    let payload1 = b"work-item-1";
    let (stored, wid) = store
        .work_enqueue(i64::from(uid), &sha, &job_def, payload1)
        .unwrap();
    assert!(wid > 0);
    assert_eq!(store.listing(i64::from(uid), &sha).unwrap().len(), 1);
    assert_eq!(store.due(16).unwrap().len(), 1);

    let claim = store
        .claim(i64::from(uid), &sha, stored.id, &stored.revision, true)
        .unwrap()
        .unwrap();
    assert!(
        store
            .claim_is_current(i64::from(uid), stored.id, &claim.token)
            .unwrap()
    );

    // Create lifetime flock & recovery record
    let mut lt = create_lifetime(reg.root(), &claim.token).unwrap();
    register_recovery(&reg, &claim, &lt).unwrap();
    assert_eq!(recovery_candidates(&reg).unwrap().len(), 1);

    // While flock is held by us, probe_lifetime sees None (EWOULDBLOCK) -> recover_claim returns false!
    assert!(probe_lifetime(reg.root(), &claim.token).unwrap().is_none());
    assert!(!recover_claim(&reg, claim.owner_uid, claim.id, &claim.token).unwrap());

    // Dequeue & complete work item manually first to check queue state transitions
    let item = store
        .work_dequeue(claim.owner_uid, claim.id, &claim.token)
        .unwrap()
        .unwrap();
    assert_eq!(item.id, wid);
    assert!(
        !store
            .work_seal_drained(claim.owner_uid, claim.id, &claim.token)
            .unwrap()
    );
    assert!(
        store
            .work_complete(claim.owner_uid, claim.id, &claim.token, wid)
            .unwrap()
    );
    assert!(
        store
            .work_seal_drained(claim.owner_uid, claim.id, &claim.token)
            .unwrap()
    );

    // Drop flock WITHOUT LOCK_UN -> now probe_lifetime succeeds and recover_claim completes!
    lt.close();
    assert!(recover_claim(&reg, claim.owner_uid, claim.id, &claim.token).unwrap());
    assert!(recovery_candidates(&reg).unwrap().is_empty());

    // LockCollector cleans up orphan lock
    let mut collector = LockCollector::new(reg.clone());
    collector.tick().unwrap();
    assert!(!retire_lock(&reg, &claim.token).unwrap()); // already removed by collector

    // Clean leftover job state before scheduler test
    store.cancel_all(i64::from(uid), &sha).unwrap();

    // Now live JobScheduler + JobProcess + Foreground Preemption!
    let launched_jobs = Arc::new(Mutex::new(0usize));
    let launched_c = Arc::clone(&launched_jobs);
    let stopped_reason_seen = Arc::new(Mutex::new(None::<i64>));
    let sr_c = Arc::clone(&stopped_reason_seen);
    let job_started_flag = Arc::new(Mutex::new(false));
    let jsf_c = Arc::clone(&job_started_flag);

    let spawner = Arc::new(FnWorkerSpawner {
        handler: Arc::new(move |spec, _exit_code| {
            let ctrl = StdUnixStream::from(spec.control_fd);
            let _sess = StdUnixStream::from(spec.session_fd);
            if spec.component == "org.job.app.FgSvc" {
                // Service worker handling one open_endpoint(!I) then exit
                while let Ok((payload, mut fds)) =
                    read_payload_sync(&ctrl, Some(Duration::from_secs(3)), 1, DEFAULT_MAX_FRAME)
                {
                    fds.clear();
                    if payload.len() == 4 {
                        let caller_uid = u32::from_be_bytes(payload[0..4].try_into().unwrap());
                        let _ = write_packet_sync(&ctrl, &json!({"uid": caller_uid}), &[]);
                    }
                }
                return;
            }
            // Job worker: receive launch JSON
            let (launch, _) = read_packet_sync(&ctrl, Some(Duration::from_secs(5)), 0).unwrap();
            assert_eq!(launch["version"], 1);
            let def_id = launch["definition"]["id"].as_i64().unwrap();
            if def_id == 10 {
                // Dequeue & complete work item, finish normally
                write_packet_sync(&ctrl, &json!({"op": "work_dequeue"}), &[]).unwrap();
                let (dq, _) = read_packet_sync(&ctrl, Some(Duration::from_secs(5)), 0).unwrap();
                let item_id = dq["item"]["id"].as_i64().unwrap();
                write_packet_sync(&ctrl, &json!({"op": "work_complete", "id": item_id}), &[])
                    .unwrap();
                let (comp, _) = read_packet_sync(&ctrl, Some(Duration::from_secs(5)), 0).unwrap();
                assert_eq!(comp["drained"], true);
                write_packet_sync(
                    &ctrl,
                    &json!({"ok": true, "retry": false, "stop_reason": 0}),
                    &[],
                )
                .unwrap();
                *launched_c.lock().unwrap() += 1;
            } else {
                // Job id 11 runs until preempted by foreground admission!
                *jsf_c.lock().unwrap() = true;
                let (stop_req, _) =
                    read_packet_sync(&ctrl, Some(Duration::from_secs(5)), 0).unwrap();
                let reason = stop_req["stop_reason"].as_i64().unwrap();
                *sr_c.lock().unwrap() = Some(reason);
                write_packet_sync(
                    &ctrl,
                    &json!({"ok": true, "retry": true, "stop_reason": reason}),
                    &[],
                )
                .unwrap();
            }
        }),
    });

    let broker = ServiceBroker::with_options(
        reg.clone(),
        tokio::runtime::Handle::current(),
        BrokerOptions {
            spawner: Some(spawner),
            ..Default::default()
        },
    );
    let sess = broker
        .open_session("org.job.app", &sha, None, None)
        .unwrap();

    // Enqueue job 10 via broker op and run 1 scheduler tick
    let def10 = json!({
        "version": 2,
        "id": 10,
        "component": "org.job.app.MyJobSvc",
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
    let (ej, _) = broker_call(
        &sess,
        &json!({"op": "enqueue_job", "definition": def10, "payload": base64::encode(b"payload-10")}),
    );
    assert_eq!(ej["ok"], true);
    let (lj, _) = broker_call(&sess, &json!({"op": "list_job_ids"}));
    assert_eq!(lj["ids"], json!([10]));
    let (gj, _) = broker_call(&sess, &json!({"op": "get_job", "id": 10}));
    assert_eq!(gj["definition"]["id"], 10);

    let sched = broker.start_job_scheduler().await.unwrap();
    let dl = std::time::Instant::now() + Duration::from_secs(4);
    while *launched_jobs.lock().unwrap() == 0 {
        assert!(
            std::time::Instant::now() < dl,
            "JobScheduler failed to complete job 10"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // Schedule job 11 (same default process `org.job.app`), wait until running, then test foreground preemption!
    let mut def11 = def10.clone();
    def11["id"] = json!(11);
    let (sj, _) = broker_call(&sess, &json!({"op": "schedule_job", "definition": def11}));
    assert_eq!(sj["ok"], true);
    let dl2 = std::time::Instant::now() + Duration::from_secs(4);
    while !*job_started_flag.lock().unwrap() {
        assert!(std::time::Instant::now() < dl2, "Job 11 failed to start");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let preempted = broker
        .reserve_foreground_admission(
            "org.job.app",
            &sha,
            "org.job.app",
            Duration::from_secs(4),
            || async { Ok::<_, shiraz_broker::error::BrokerError>("admitted") },
        )
        .await
        .unwrap();
    assert_eq!(preempted, "admitted");
    assert_eq!(*stopped_reason_seen.lock().unwrap(), Some(14));

    let (cj, _) = broker_call(&sess, &json!({"op": "cancel_all_jobs"}));
    assert_eq!(cj["ok"], true);
    drop(sched);
    drop(sess);
    broker.close().await.unwrap();
}

// ---------------------------------------------------------------------------
// 4. SyncRequests, SyncDispatch (op=3 binary frame), SyncScheduler & Broker Ops
// ---------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn test_sync_requests_dispatch_and_scheduler() {
    let (dir, reg) = setup_registry();
    let auth_xml = br#"<account-authenticator xmlns:android="http://schemas.android.com/apk/res/android" android:accountType="example.sync"/>"#;
    let sync_xml = br#"<sync-adapter xmlns:android="http://schemas.android.com/apk/res/android" android:contentAuthority="example.authority" android:accountType="example.sync" android:allowParallelSyncs="true"/>"#;
    let (uid, sha) = enroll_apk(
        &reg,
        dir.path(),
        "org.sync.app",
        SIGNER_A,
        r#"<application android:enabled="true">
            <service android:name="org.sync.app.AuthSvc" android:exported="true">
                <intent-filter><action android:name="android.accounts.AccountAuthenticator"/></intent-filter>
                <meta-data android:name="android.accounts.AccountAuthenticator" android:resource="@xml/auth"/>
            </service>
            <service android:name="org.sync.app.SyncSvc" android:exported="true">
                <intent-filter><action android:name="android.content.SyncAdapter"/></intent-filter>
                <meta-data android:name="android.content.SyncAdapter" android:resource="@xml/sync"/>
            </service>
        </application>"#,
        &[
            ("res/xml/auth.xml", auth_xml),
            ("res/xml/sync.xml", sync_xml),
        ],
    );

    // parse_outcome unit validation
    let good = json!({
        "ok": true,
        "canceled": false,
        "hard_error": false,
        "soft_error": false,
        "full_sync_requested": false,
        "more_records": false,
        "partial_sync_unavailable": false,
        "delay_until": 0,
        "already_in_progress": false,
    });
    assert_eq!(parse_outcome(&good).unwrap(), (SyncStatus::Succeeded, 0));

    let dispatched_authorities: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let da_c = Arc::clone(&dispatched_authorities);
    let spawner = Arc::new(FnWorkerSpawner {
        handler: Arc::new(move |spec, _exit_code| {
            let ctrl = StdUnixStream::from(spec.control_fd);
            let _sess = StdUnixStream::from(spec.session_fd);
            while let Ok((payload, fds)) =
                read_payload_sync(&ctrl, Some(Duration::from_secs(5)), 1, DEFAULT_MAX_FRAME)
            {
                if payload.len() >= 12 {
                    let frame = SyncDispatchClaim::decode(&payload).unwrap();
                    let sync_chan = StdUnixStream::from(fds.into_iter().next().unwrap());
                    da_c.lock().unwrap().push(frame.adapter.authority.clone());
                    write_packet_sync(&ctrl, &json!({"sync_admitted": true}), &[]).unwrap();
                    write_packet_sync(
                        &sync_chan,
                        &json!({
                            "ok": true,
                            "canceled": false,
                            "hard_error": false,
                            "soft_error": false,
                            "full_sync_requested": false,
                            "more_records": false,
                            "partial_sync_unavailable": false,
                            "delay_until": 0,
                            "already_in_progress": false,
                        }),
                        &[],
                    )
                    .unwrap();
                }
            }
        }),
    });

    let broker = ServiceBroker::with_options(
        reg.clone(),
        tokio::runtime::Handle::current(),
        BrokerOptions {
            spawner: Some(spawner),
            ..Default::default()
        },
    );
    let sess = broker
        .open_session("org.sync.app", &sha, None, None)
        .unwrap();

    // Add account first
    assert_eq!(
        broker_call(
            &sess,
            &json!({"op": "account_operation", "request": {"action": "add", "type": "example.sync", "name": "bob", "password": Value::Null, "extras": {}}})
        )
        .0["result"],
        true
    );

    // Direct SyncRequests + retry backoff check before scheduler runs
    let sr = SyncRequests::new(&reg);
    let req_ids = sr
        .enqueue(
            i64::from(uid),
            &sha,
            &json!({"authority": "example.authority", "account": {"type": "example.sync", "name": "bob"}, "extras": {"k": {"type": "int", "value": 1}}}),
        )
        .unwrap();
    assert_eq!(req_ids.len(), 1);
    let req_id = &req_ids[0];
    let cl = sr.claim(req_id, Some(1000)).unwrap().unwrap();
    assert!(
        sr.finish(req_id, &cl.claim_token, false, Some("retry"), 0, Some(1000))
            .unwrap()
    );
    // Retry attempt #1 -> due at 1000 + 30_000 = 31_000ms (claim at 2000ms returns None!)
    assert!(sr.claim(req_id, Some(2000)).unwrap().is_none());
    let cl2 = sr.claim(req_id, Some(31_000)).unwrap().unwrap();
    assert!(
        sr.finish(
            req_id,
            &cl2.claim_token,
            true,
            Some("succeeded"),
            0,
            Some(31_000)
        )
        .unwrap()
    );
    assert!(
        sr.finish(
            req_id,
            "00000000000000000000000000000000",
            true,
            Some("succeeded"),
            0,
            None
        )
        .is_ok()
    );

    // Broker list_sync_adapters & list_selected_sync_adapters
    let (lsa, _) = broker_call(&sess, &json!({"op": "list_sync_adapters"}));
    assert_eq!(lsa["ok"], true);
    let (lssa, _) = broker_call(&sess, &json!({"op": "list_selected_sync_adapters"}));
    assert_eq!(lssa["ok"], true);

    // Enqueue via broker request_sync op and dispatch via SyncScheduler!
    let (ss, _) = broker_call(
        &sess,
        &json!({
            "op": "request_sync",
            "request": {
                "authority": "example.authority",
                "account": {"type": "example.sync", "name": "bob"},
                "extras": {"manual": {"type": "boolean", "value": true}}
            }
        }),
    );
    assert_eq!(ss["ok"], true);
    assert_eq!(ss["queued"], 1);
    assert_eq!(sr.pending().unwrap().len(), 1);

    let sync_sched = broker.start_sync_scheduler().await.unwrap();
    let dl = std::time::Instant::now() + Duration::from_secs(4);
    loop {
        if sr.pending().unwrap().is_empty() {
            break;
        }
        assert!(
            std::time::Instant::now() < dl,
            "SyncScheduler failed to complete sync"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(
        *dispatched_authorities.lock().unwrap(),
        vec!["example.authority"]
    );

    drop(sync_sched);
    drop(sess);
    broker.close().await.unwrap();
}

#[test]
fn pending_intent_mutability_uses_creator_target_sdk() {
    let (dir, reg) = setup_registry();
    let store = PendingIntentStore::new(&reg);
    for target in [30, 31, 32] {
        let (uid, sha) = enroll_apk(
            &reg,
            dir.path(),
            &format!("org.pi.target{target}"),
            SIGNER_A,
            &format!(r#"<uses-sdk android:targetSdkVersion="{target}"/><application/>"#),
            &[],
        );
        let obtain = |flags| {
            store.obtain(
                i64::from(uid),
                &sha,
                1,
                10,
                b"id",
                b"payload",
                i64::from(flags),
            )
        };
        if target >= 31 {
            assert!(
                obtain(0)
                    .unwrap_err()
                    .to_string()
                    .contains("FLAG_IMMUTABLE")
            );
        } else {
            assert!(obtain(0).unwrap().is_some());
        }
        assert!(obtain(FLAG_IMMUTABLE).unwrap().is_some());
        assert!(obtain(FLAG_MUTABLE).unwrap().is_some());
        assert!(obtain(FLAG_MUTABLE | FLAG_IMMUTABLE).is_err());
    }
}
