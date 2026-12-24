// SPDX-License-Identifier: GPL-3.0-only
use std::collections::BTreeMap;

use serde_json::json;
use shiraz_types::{ComponentName, Sha256, Uid};
use shiraz_wire::base64;
use shiraz_wire::broker_1zhs;
use shiraz_wire::daemon_ipc::{
    DaemonReply, DaemonRequest, DaemonState, DaemonStatus, InstalledAppSummary, ResourceConnection,
    ResourceKind, ResourceKindSummary, ResourceState,
};
use shiraz_wire::error::WireError;
use shiraz_wire::host_control::{ControlOp, ControlReply, HostIdentity, decode_control_frame};
use shiraz_wire::job_definition::{
    JobDefinition, JobLaunch, PersistableBundle, PersistableDouble, PersistableValue,
};
use shiraz_wire::job_work::{JobWorkItemWire, JobWorkReply, JobWorkRequest};
use shiraz_wire::pending_intent::{
    FLAG_IMMUTABLE, FLAG_MUTABLE, FLAG_ONE_SHOT, LIVE_PREFIX, PendingIntentReply,
    PendingIntentRequest, PendingIntentStatus, parse_live_reference, validate_flags,
};
use shiraz_wire::process_ctl::{KILL_COMMAND, PidReportBuffer, encode_pid_report};
use shiraz_wire::properties::properties_text;
use shiraz_wire::shzf::{self, ShzfHeader};
use shiraz_wire::shzmap::{ShzMapCatalog, ShzMapping};
use shiraz_wire::spr::{self, SprValue, decode_spr, encode_spr, spr_filename};
use shiraz_wire::sync_dispatch::{SyncAccount, SyncAdapter, SyncDispatchClaim, SyncExtra};
use shiraz_wire::warm_pool::{WarmPoolHandoff, decode_handoff_payload, encode_handoff_payload};

#[test]
fn test_broker_1zhs_roundtrip_and_rejections() {
    let packet =
        broker_1zhs::encode_packet(&json!({"ok": true}), 1, broker_1zhs::DEFAULT_MAX_FRAME)
            .unwrap();
    assert_eq!(&packet[0..4], &broker_1zhs::MAGIC.to_le_bytes());
    let (decoded, fds) =
        broker_1zhs::decode_packet(&packet, broker_1zhs::DEFAULT_MAX_FRAME, 1).unwrap();
    assert_eq!(decoded, json!({"ok": true}));
    assert_eq!(fds, 1);

    // Duplicate key rejected
    let dup = broker_1zhs::encode_payload(br#"{"ok":true,"ok":false}"#, 1, 65536).unwrap();
    assert!(broker_1zhs::decode_packet(&dup, 65536, 1).is_err());

    // Bounds & bad headers rejected
    assert!(broker_1zhs::encode_payload(b"x", 0, 0).is_err());
    assert!(broker_1zhs::encode_payload(b"x", 0, 4 * 1024 * 1024 + 1).is_err());
    assert!(broker_1zhs::encode_payload(b"", 0, 65536).is_err());
    assert!(broker_1zhs::encode_payload(b"{}", 2, 65536).is_err());
}

#[test]
fn test_warm_pool_roundtrip_and_bounds() {
    let payload = WarmPoolHandoff {
        data_dir: "/data/app".into(),
        app_lib_dir: "/lib/arm64".into(),
        cp_apk: "/app.apk".into(),
        env_pairs: vec![("LANG".into(), "C.UTF-8".into())],
        prop_pairs: vec![("ro.debuggable".into(), "0".into())],
        activity_args: vec!["com.example.Main".into()],
    };
    let mut encoded = encode_handoff_payload(&payload).unwrap();
    assert_eq!(decode_handoff_payload(&encoded).unwrap(), payload);

    // Trailing byte rejected
    encoded.push(0);
    assert!(decode_handoff_payload(&encoded).is_err());

    // Invalid UTF-8 rejected
    let mut bad_utf8 = encode_handoff_payload(&WarmPoolHandoff {
        data_dir: "ab".into(),
        app_lib_dir: String::new(),
        cp_apk: String::new(),
        env_pairs: vec![],
        prop_pairs: vec![],
        activity_args: vec![],
    })
    .unwrap();
    bad_utf8[4] = 0xff;
    assert!(decode_handoff_payload(&bad_utf8).is_err());
}

#[test]
fn test_daemon_ipc_and_status() {
    let status = DaemonStatus {
        available: true,
        state: DaemonState::Ready,
        pid: 1234,
        warm_ram_mb: 64,
        warm_files: 12,
        warm_pool_ready: true,
        aot_boot_ready: true,
        aot_framework_ready: false,
        prewarm_memory: true,
        aot_enabled: true,
        sandbox: true,
        last_launch_ms: Some(42),
        error: String::new(),
        running_packages: vec!["com.example.app".into()],
        installed_apps: vec![InstalledAppSummary {
            package: "com.example.app".into(),
            label: "Example".into(),
            desktop_id: "shiraz-com.example.app.desktop".into(),
            version: "1.0".into(),
            apk_sha256: "a".repeat(64),
            aot_compiled: true,
            running: true,
        }],
        active_resources: Vec::new(),
    };
    let text = status.encode_status_json().unwrap();
    assert!(
        !text.contains("active_resources"),
        "idle DaemonStatus must omit active_resources for Python parity"
    );
    let decoded = DaemonStatus::decode_status_json(text.as_bytes()).unwrap();
    assert_eq!(decoded, status);

    let active_status = DaemonStatus {
        active_resources: vec![ResourceConnection {
            id: "res-1".into(),
            kind: ResourceKind::Microphone,
            package: "chat.delta".into(),
            pid: 4242,
            backend: "linux_mobile".into(),
            device: "alsa_input.platform-sound.HiFi__Mic__source".into(),
            state: ResourceState::InUse,
            opened_at_ms: 1000,
            last_active_ms: 2000,
            owner_tag: Some("AudioRecord".into()),
        }],
        ..status.clone()
    };
    let active_text = active_status.encode_status_json().unwrap();
    assert!(active_text.contains("active_resources"));
    assert_eq!(
        DaemonStatus::decode_status_json(active_text.as_bytes()).unwrap(),
        active_status
    );

    for line in [
        r#"{"cmd":"status"}"#,
        r#"{"cmd":"configure","width":50,"height":9000,"sandbox":true}"#,
        r#"{"cmd":"launch","package":"com.example.app"}"#,
        r#"{"cmd":"stop","package":"com.example.app"}"#,
        r#"{"cmd":"stop-all"}"#,
        r#"{"cmd":"stop_all"}"#,
        r#"{"cmd":"install","apk":"/tmp/a.apk"}"#,
        r#"{"cmd":"install","apk":"/tmp/a.apk","compile_aot":null}"#,
        r#"{"cmd":"uninstall","package":"com.example.app"}"#,
        r#"{"cmd":"list_resources"}"#,
        r#"{"cmd":"list-resources","package":"chat.delta","kind":"microphone"}"#,
        r#"{"cmd":"stop_resource","connection_id":"res-1"}"#,
        r#"{"cmd":"stop-resource","package":"chat.delta","kind":"audio-output"}"#,
        r#"{"cmd":"refresh"}"#,
        r#"{"cmd":"shutdown"}"#,
    ] {
        let req = DaemonRequest::decode_line(line.as_bytes()).unwrap();
        let re = req.encode_line().unwrap();
        assert!(DaemonRequest::decode_line(&re).is_ok());
    }
    assert!(DaemonRequest::decode_line(br#"{"cmd":"list_resources","kind":"bogus"}"#).is_err());
    assert!(DaemonRequest::decode_line(br#"{"cmd":"stop_resource","package":""}"#).is_err());

    let res_reply = DaemonReply::Resources {
        connections: vec![ResourceConnection {
            id: "res-1".into(),
            kind: ResourceKind::Camera,
            package: "chat.delta".into(),
            pid: 99,
            backend: "linux_mobile".into(),
            device: "/dev/video0".into(),
            state: ResourceState::Idle,
            opened_at_ms: 10,
            last_active_ms: 20,
            owner_tag: None,
        }],
        summary: vec![ResourceKindSummary {
            kind: ResourceKind::Camera,
            in_use: 0,
            idle: 1,
            stopping: 0,
            total: 1,
        }],
    };
    let res_bytes = res_reply.encode_line().unwrap();
    let res_val = DaemonReply::decode_line_value(&res_bytes).unwrap();
    assert_eq!(res_val["ok"], true);
    assert_eq!(res_val["connections"][0]["kind"], "camera");

    let stop_ok = DaemonReply::StopResource {
        stopped_ids: vec!["res-1".into()],
        failed: vec![],
    };
    assert_eq!(
        DaemonReply::decode_line_value(&stop_ok.encode_line().unwrap()).unwrap()["ok"],
        true
    );
    let stop_fail = DaemonReply::StopResource {
        stopped_ids: vec![],
        failed: vec!["res-2".into()],
    };
    assert_eq!(
        DaemonReply::decode_line_value(&stop_fail.encode_line().unwrap()).unwrap()["ok"],
        false
    );
    assert_eq!(
        DaemonRequest::decode_line(br#"{"cmd":"install","apk":"/tmp/a.apk","compile_aot":null}"#)
            .unwrap(),
        DaemonRequest::Install {
            apk: "/tmp/a.apk".into(),
            compile_aot: Some(false),
        }
    );

    let reply = DaemonReply::Shutdown;
    let reply_bytes = reply.encode_line().unwrap();
    assert_eq!(
        DaemonReply::decode_line_value(&reply_bytes).unwrap(),
        json!({"ok": true, "shutting_down": true})
    );

    // Non-positive or non-finite configure scale rejected while non-positive width/height ignored.
    assert!(DaemonRequest::decode_line(br#"{"cmd":"configure","scale":0.0}"#).is_err());
    assert!(DaemonRequest::decode_line(br#"{"cmd":"configure","scale":-2.5}"#).is_err());
    assert!(DaemonRequest::decode_line(br#"{"cmd":"configure","width":-10,"height":0}"#).is_ok());
}

#[test]
fn test_host_control_and_process_ctl() {
    let sha = "a".repeat(64);
    let lid = "b".repeat(32);
    let line = format!(
        "{{\"op\":\"start\",\"package\":\"test.app\",\"sha256\":\"{sha}\",\"requester\":{{\"package\":\"test.caller\",\"launch_id\":\"{lid}\"}}}}\n"
    );
    match decode_control_frame(line.as_bytes()).unwrap() {
        ControlOp::Start { package, .. } => assert_eq!(package, "test.app"),
        other => panic!("unexpected op: {other:?}"),
    }

    // Duplicate key rejected as InvalidControlRequest
    let dup = b"{\"op\":\"status\",\"op\":\"shutdown\"}\n";
    assert!(matches!(
        decode_control_frame(dup),
        Err(WireError::InvalidControlRequest(_))
    ));

    // Bool for uid rejected
    let bool_uid = format!(
        "{{\"op\":\"retire\",\"package\":\"test.app\",\"sha256\":\"{sha}\",\"uid\":true}}\n"
    );
    assert!(matches!(
        decode_control_frame(bool_uid.as_bytes()),
        Err(WireError::InvalidControlRequest(_))
    ));

    // Unterminated / oversized rejected as InvalidControlFrame
    assert_eq!(
        decode_control_frame(b"{\"op\":\"status\"}"),
        Err(WireError::InvalidControlFrame)
    );
    let over = vec![b'x'; 4097];
    assert_eq!(
        decode_control_frame(&over),
        Err(WireError::InvalidControlFrame)
    );

    let id_reply = ControlReply::Identity {
        finished: vec![],
        found: true,
        identity: Some(HostIdentity {
            package: "test.app".into(),
            uid: Uid::new(10000).unwrap(),
            sha256: Sha256::parse(&sha).unwrap(),
        }),
        quiesced: false,
    };
    assert!(id_reply.encode_line().unwrap().ends_with(b"\n"));

    // ProcessControl
    assert_eq!(KILL_COMMAND, b'K');
    let encoded_pid = encode_pid_report(123).unwrap();
    assert_eq!(encoded_pid, [0, 0, 0, 123]);
    let mut buf = PidReportBuffer::new();
    assert_eq!(buf.push(&[0, 0]).unwrap(), None);
    assert_eq!(buf.push(&[0, 123]).unwrap(), Some(123));
    assert!(encode_pid_report(0).is_err());
    assert!(encode_pid_report(0x8000_0000).is_err());
    let mut bad_buf = PidReportBuffer::new();
    assert!(bad_buf.push(&[0x80, 0, 0, 0]).is_err());
}

#[test]
fn test_base64_and_pending_intent() {
    assert_eq!(base64::encode(b"hi"), "aGk=");
    assert_eq!(base64::decode_bounded("aGk=", 10).unwrap(), b"hi");
    // Non-canonical padding bit set ('aGl=' has bit 0/1 set in 'l')
    assert!(base64::decode_bounded("aGl=", 10).is_err());
    assert!(base64::decode_bounded("aGk= ", 10).is_err());
    assert!(base64::decode_bounded("", 10).is_err());

    assert!(validate_flags(i64::from(FLAG_ONE_SHOT | FLAG_IMMUTABLE)).is_ok());
    assert!(validate_flags(i64::from(FLAG_IMMUTABLE | FLAG_MUTABLE)).is_err());
    assert!(validate_flags(1).is_err());

    let mut live = LIVE_PREFIX.to_vec();
    live.extend_from_slice("1".repeat(64).as_bytes());
    live.push(b':');
    live.extend_from_slice("2".repeat(64).as_bytes());
    assert!(parse_live_reference(&live).unwrap().is_some());

    let req = PendingIntentRequest::Obtain {
        kind: 0,
        request_code: 7,
        identity: b"id".to_vec(),
        payload: live,
        flags: FLAG_IMMUTABLE,
    };
    let req_bytes = req.encode_json().unwrap();
    assert_eq!(PendingIntentRequest::decode_json(&req_bytes).unwrap(), req);

    let reply = PendingIntentReply::Ok {
        pending_intent: None,
    };
    let r_bytes = reply.encode_json().unwrap();
    assert_eq!(PendingIntentReply::decode_json(&r_bytes).unwrap(), reply);

    assert_eq!(
        PendingIntentStatus::decode_json(
            br#"{"ok":false,"canceled":false,"uncertain":true}"#,
            true
        )
        .unwrap(),
        PendingIntentStatus::Uncertain
    );
}

#[test]
fn test_sync_dispatch_and_job_work_and_job_definition() {
    let mut extras = BTreeMap::new();
    extras.insert("b".into(), SyncExtra::String(String::new()));
    extras.insert("a".into(), SyncExtra::Null);
    extras.insert("c".into(), SyncExtra::Boolean(true));
    extras.insert("d".into(), SyncExtra::Int(-5));
    extras.insert("e".into(), SyncExtra::Long(i64::MAX));
    extras.insert("f".into(), SyncExtra::Float(1.5));
    extras.insert("g".into(), SyncExtra::Double(-2.25));
    extras.insert(
        "h".into(),
        SyncExtra::Account(SyncAccount {
            name: "u@e.com".into(),
            account_type: "com.example".into(),
        }),
    );
    let claim = SyncDispatchClaim {
        request_id: Sha256::parse(&"f".repeat(64)).unwrap(),
        adapter: SyncAdapter {
            package: "com.example".into(),
            component: "com.example.Sync".into(),
            authority: "com.example.auth".into(),
        },
        account: SyncAccount {
            name: "u@e.com".into(),
            account_type: "com.example".into(),
        },
        extras,
    };
    let encoded = claim.encode().unwrap();
    assert_eq!(SyncDispatchClaim::decode(&encoded).unwrap(), claim);

    // SyncExtra::Float(f32::MAX) roundtrip & NaN rejection & deny_unknown_fields & 32768 JSON cap
    let max_float_json = serde_json::to_string(&SyncExtra::Float(f32::MAX)).unwrap();
    assert_eq!(
        serde_json::from_str::<SyncExtra>(&max_float_json).unwrap(),
        SyncExtra::Float(f32::MAX)
    );
    assert_eq!(
        serde_json::from_str::<SyncExtra>(r#"{"type":"float","value":3.4028234663852886e+38}"#)
            .unwrap(),
        SyncExtra::Float(f32::MAX)
    );
    assert!(serde_json::from_str::<SyncExtra>(r#"{"type":"float","value":1e39}"#).is_err());
    assert!(serde_json::to_string(&SyncExtra::Float(f32::NAN)).is_err());
    assert!(serde_json::to_string(&SyncExtra::Float(f32::INFINITY)).is_err());
    assert!(serde_json::to_string(&SyncExtra::Double(f64::NAN)).is_err());
    assert!(serde_json::from_str::<SyncExtra>(r#"{"type":"int","value":1,"extra":true}"#).is_err());
    assert!(serde_json::from_str::<SyncAccount>(r#"{"name":"a","type":"b","extra":1}"#).is_err());
    assert!(
        serde_json::from_str::<SyncAdapter>(
            r#"{"package":"p","component":"c","authority":"a","extra":1}"#
        )
        .is_err()
    );

    let mut oversized_extras = BTreeMap::new();
    oversized_extras.insert("k1".into(), SyncExtra::String("a".repeat(16_384)));
    oversized_extras.insert("k2".into(), SyncExtra::String("b".repeat(16_384)));
    let oversized_claim = SyncDispatchClaim {
        extras: oversized_extras,
        ..claim.clone()
    };
    assert!(oversized_claim.validate().is_err());
    assert!(oversized_claim.encode().is_err());

    // Job work
    let wreq = JobWorkRequest::decode_json(br#"{"op":"work_complete","id":5}"#).unwrap();
    assert_eq!(wreq, JobWorkRequest::WorkComplete { id: 5 });
    let wrep = JobWorkReply::Dequeue {
        item: Some(JobWorkItemWire {
            id: 1,
            deliveries: 2,
            payload: b"hello".to_vec(),
        }),
        drained: false,
    };
    let wbytes = wrep.encode_json().unwrap();
    assert_eq!(JobWorkReply::decode_dequeue_json(&wbytes).unwrap(), wrep);

    // Job definition fixture
    let fixture = include_bytes!("../../../../../tests/fixtures/job-definition-v1.json");
    let def = JobDefinition::decode_json(fixture).unwrap();
    assert_eq!(
        def.to_canonical_json_bytes().unwrap(),
        fixture.trim_ascii_end()
    );

    let launch = JobLaunch {
        version: 1,
        definition: JobDefinition {
            version: 2,
            id: 9,
            component: ComponentName::parse("test.jobs.Worker").unwrap(),
            persisted: false,
            minimum_latency_ms: 0,
            deadline_ms: Some(1000),
            interval_ms: 0,
            flex_ms: 0,
            initial_backoff_ms: 10000,
            backoff_policy: 0,
            extras: PersistableBundle(BTreeMap::from([("k".into(), PersistableValue::Int(1))])),
            requires_storage_not_low: Some(true),
        },
        deadline_expired: true,
    };
    let lbytes = launch.encode_json().unwrap();
    assert_eq!(JobLaunch::decode_json(&lbytes).unwrap(), launch);

    // JobDefinition canonical JSON double / double[] formatting parity with Python json.dumps
    let double_json = br#"{"backoff_policy":0,"component":"test.jobs.Worker","deadline_ms":null,"extras":{"arr":{"type":"double[]","value":[1,2.5,-0.0,1e-5,1e-6,1e15,1e16,1e20]},"int_double":{"type":"double","value":1},"neg_zero":{"type":"double","value":-0.0},"sci_small":{"type":"double","value":1e-5},"sci_smaller":{"type":"double","value":1e-6},"thresh_fixed":{"type":"double","value":1e-4}},"flex_ms":0,"id":9,"initial_backoff_ms":10000,"interval_ms":0,"minimum_latency_ms":0,"persisted":false,"version":1}"#;
    let double_def = JobDefinition::decode_json(double_json).unwrap();
    let double_canon = String::from_utf8(double_def.to_canonical_json_bytes().unwrap()).unwrap();
    assert_eq!(
        double_canon,
        r#"{"backoff_policy":0,"component":"test.jobs.Worker","deadline_ms":null,"extras":{"arr":{"type":"double[]","value":[1,2.5,-0.0,1e-05,1e-06,1000000000000000.0,1e+16,1e+20]},"int_double":{"type":"double","value":1},"neg_zero":{"type":"double","value":-0.0},"sci_small":{"type":"double","value":1e-05},"sci_smaller":{"type":"double","value":1e-06},"thresh_fixed":{"type":"double","value":0.0001}},"flex_ms":0,"id":9,"initial_backoff_ms":10000,"interval_ms":0,"minimum_latency_ms":0,"persisted":false,"version":1}"#
    );
    assert_eq!(
        double_def.extras.0.get("int_double"),
        Some(&PersistableValue::Double(PersistableDouble::Int(1)))
    );
}

#[test]
fn test_f64_float_roundtrip_and_sync_request_python_byte_limit() {
    // Challenger Iter 2 #1: exact IEEE-754 f64 JSON decode roundtrip (no ULP drift)
    for literal in [
        "9.999999999999999e-05",
        "1.0000000000000003e-05",
        "999999999999999.9",
        "9.999999999999997e-308",
        "-3.141592653589793e-308",
        "5e-324",
        "2.2250738585072014e-308",
        "1.7976931348623157e+308",
    ] {
        let extra_json = format!(r#"{{"type":"double","value":{literal}}}"#);
        let parsed: SyncExtra = serde_json::from_str(&extra_json).unwrap();
        let re_json = serde_json::to_string(&parsed).unwrap();
        let reparsed: SyncExtra = serde_json::from_str(&re_json).unwrap();
        assert_eq!(parsed, reparsed, "SyncExtra::Double drift on {literal}");

        let job_json = format!(
            r#"{{"backoff_policy":0,"component":"test.jobs.Worker","deadline_ms":null,"extras":{{"d":{{"type":"double","value":{literal}}}}},"flex_ms":0,"id":9,"initial_backoff_ms":10000,"interval_ms":0,"minimum_latency_ms":0,"persisted":false,"version":1}}"#
        );
        let def = JobDefinition::decode_json(job_json.as_bytes()).unwrap();
        let canon = String::from_utf8(def.to_canonical_json_bytes().unwrap()).unwrap();
        assert_eq!(canon, job_json, "JobDefinition ULP drift on {literal}");
    }

    // Challenger Iter 2 #2: SyncDispatchClaim 32_768 limit matches Python json.dumps separators + ensure_ascii
    let base_claim = SyncDispatchClaim {
        request_id: Sha256::parse(&"f".repeat(64)).unwrap(),
        adapter: SyncAdapter {
            package: "com.example".into(),
            component: "com.example.Sync".into(),
            authority: "com.example.auth".into(),
        },
        account: SyncAccount {
            name: "u@e.com".into(),
            account_type: "com.example".into(),
        },
        extras: BTreeMap::new(),
    };

    // Separator boundary: compact_len=32751/32752 vs python len=32768/32769
    let exact_ok = SyncDispatchClaim {
        extras: BTreeMap::from([
            ("k1".into(), SyncExtra::String("a".repeat(16_295))),
            ("k2".into(), SyncExtra::String("b".repeat(16_295))),
        ]),
        ..base_claim.clone()
    };
    assert!(exact_ok.validate().is_ok());

    let one_over = SyncDispatchClaim {
        extras: BTreeMap::from([
            ("k1".into(), SyncExtra::String("a".repeat(16_295))),
            ("k2".into(), SyncExtra::String("b".repeat(16_296))),
        ]),
        ..base_claim.clone()
    };
    assert!(one_over.validate().is_err());

    // ensure_ascii=True boundary: 6000x '€' (18000 UTF-8 B vs 36000 \u20ac B) and 3000x '😀' (12000 UTF-8 B vs 36000 surrogate B)
    let euro_ok = SyncDispatchClaim {
        extras: BTreeMap::from([("s".into(), SyncExtra::String("€".repeat(5_400)))]),
        ..base_claim.clone()
    };
    assert!(euro_ok.validate().is_ok());

    let euro_over = SyncDispatchClaim {
        extras: BTreeMap::from([("s".into(), SyncExtra::String("€".repeat(6_000)))]),
        ..base_claim.clone()
    };
    assert!(euro_over.validate().is_err());

    let emoji_over = SyncDispatchClaim {
        extras: BTreeMap::from([("s".into(), SyncExtra::String("😀".repeat(3_000)))]),
        ..base_claim.clone()
    };
    assert!(emoji_over.validate().is_err());

    // 0x7f (\u007f -> 6 bytes) vs ASCII (1 byte): 5500 * 6 = 33000 > 32768
    let del_over = SyncDispatchClaim {
        extras: BTreeMap::from([("s".into(), SyncExtra::String("\x7f".repeat(5_500)))]),
        ..base_claim
    };
    assert!(del_over.validate().is_err());
}

#[test]
fn test_properties_spr_shzmap_shzf() {
    let mut props = BTreeMap::new();
    props.insert("a b:c=d#e!f\\".into(), Some("1\n2\r3\t4\x0c\x01".into()));
    props.insert("skip".into(), None);
    let text = properties_text(&props);
    assert_eq!(text, "a\\ b\\:c\\=d\\#e\\!f\\\\=1\\n2\\r3\\t4\\f\\u0001\n");

    // SPR
    assert_eq!(spr_filename("ab").unwrap(), "n00610062.spr");
    let mut prefs = BTreeMap::new();
    prefs.insert("s".into(), SprValue::String("hello".into()));
    prefs.insert("i".into(), SprValue::Int(-42));
    prefs.insert("l".into(), SprValue::Long(123_456_789_012));
    prefs.insert("f".into(), SprValue::from_f32(3.5));
    prefs.insert("b".into(), SprValue::Boolean(true));
    prefs.insert(
        "set".into(),
        SprValue::StringSet(vec![Some("one".into()), None]),
    );
    let spr_bytes = encode_spr(&prefs).unwrap();
    assert_eq!(decode_spr(&spr_bytes).unwrap(), prefs);
    assert!(spr_bytes.starts_with(&spr::MAGIC.to_be_bytes()));

    // SHZMAP2
    let cat = ShzMapCatalog {
        uuid: [7u8; 16],
        mappings: vec![ShzMapping {
            vm_start: 0x1000,
            size: 0x2000,
            file_offset: 0,
            st_dev: 1,
            st_ino: 42,
            path: b"/System/Library/dyld_shared_cache".to_vec(),
        }],
    };
    let cat_bytes = cat.encode().unwrap();
    assert_eq!(ShzMapCatalog::decode(&cat_bytes).unwrap(), cat);

    // SHZF
    let hdr = ShzfHeader {
        version: shzf::VERSION,
        revision: 3,
        width: 360,
        height: 640,
        stride: 360 * 4,
        flags: shzf::FLAG_DETACHED,
        pid: 99,
    };
    let raw_hdr = hdr.encode().unwrap();
    assert_eq!(ShzfHeader::decode(&raw_hdr).unwrap(), hdr);
    let mut bad_hdr = raw_hdr;
    bad_hdr[4095] = 1;
    assert!(ShzfHeader::decode(&bad_hdr).is_err());
}

#[test]
fn launch_sdk_round_trip_preserves_legacy_requests() {
    use shiraz_wire::daemon_ipc::DaemonRequest;
    for sdk in [None, Some(27), Some(32), Some(33), Some(34)] {
        let mut input = serde_json::json!({"cmd":"launch","package":"test.app"});
        if let Some(level) = sdk {
            input["use_sdk"] = serde_json::json!(level);
        }
        let line = format!("{input}\n");
        let request = DaemonRequest::decode_line(line.as_bytes());
        if sdk == Some(34) {
            assert!(request.is_err());
        } else {
            assert_eq!(request.unwrap().to_json_value().unwrap(), input);
        }
    }
}
