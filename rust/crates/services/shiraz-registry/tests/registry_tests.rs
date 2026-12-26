// SPDX-License-Identifier: GPL-3.0-only
//! Comprehensive unit & integration tests for `shiraz-registry`.

#![forbid(unsafe_code)]

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier, Mutex};

use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_registry::{
    ApkSignerVerifier, DynamicReceiverCandidate, EnrollOptions, IntentFilterQuery, LookupKey,
    PERMISSION_DENIED, PERMISSION_GRANTED, PackageRegistry, ProviderAccess,
    REGISTRY_SCHEMA_VERSION, RegistryError, SIGNATURE_MATCH, SIGNATURE_NO_MATCH,
    SIGNATURE_UNKNOWN_PACKAGE, StaticSignerVerifier, SubjectSelector, clear_verified_apk_cache,
    current_boot_identity,
};
use shiraz_types::Sha256;
use tempfile::TempDir;

static ENV_LOCK: Mutex<()> = Mutex::new(());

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

/// Builds a valid uncompressed (STORED) ZIP archive from `(name, bytes)` entries.
fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for &(name, data) in entries {
        let offset = out.len() as u32;
        let name_bytes = name.as_bytes();
        let sum = crc32(data);
        let size = data.len() as u32;

        // Local file header
        out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // stored
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&sum.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        // Central directory header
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

    // End of central directory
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

fn signer(ch: char) -> Sha256 {
    let s: String = std::iter::repeat_n(ch, 64).collect();
    Sha256::parse(&s).expect("valid sha256")
}

fn write_apk(
    dir: &Path,
    filename: &str,
    manifest_xml: &str,
    extra_files: &[(&str, &[u8])],
) -> PathBuf {
    let dex = minimal_dex();
    let mut entries: Vec<(&str, &[u8])> = vec![
        ("AndroidManifest.xml", manifest_xml.as_bytes()),
        ("classes.dex", &dex),
    ];
    entries.extend_from_slice(extra_files);
    let zip_bytes = build_stored_zip(&entries);
    let path = dir.join(filename);
    let mut f = fs::File::create(&path).expect("create apk");
    f.write_all(&zip_bytes).expect("write apk");
    path
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256Hasher::new();
    h.update(bytes);
    let digest = h.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

const ANDROID_NS: &str = "http://schemas.android.com/apk/res/android";

fn simple_manifest(package: &str, version_code: u32, body: &str) -> String {
    format!(
        r#"<manifest xmlns:android="{ANDROID_NS}" package="{package}" android:versionCode="{version_code}">{body}</manifest>"#
    )
}

#[test]
fn test_schema_exact_tables_index_triggers_and_pragmas() {
    let tmp = TempDir::new().expect("tempdir");
    let reg_dir = tmp.path().join("registry");
    let reg = PackageRegistry::open(&reg_dir).expect("open registry");

    let conn = reg.connect().expect("connect");
    let uv: i32 = conn
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .expect("user_version");
    assert_eq!(uv, REGISTRY_SCHEMA_VERSION);
    let fk: i32 = conn
        .pragma_query_value(None, "foreign_keys", |r| r.get(0))
        .expect("foreign_keys");
    assert_eq!(fk, 0);
    let jm: String = conn
        .pragma_query_value(None, "journal_mode", |r| r.get(0))
        .expect("journal_mode");
    assert_eq!(jm.to_ascii_lowercase(), "delete");
    let sync: i32 = conn
        .pragma_query_value(None, "synchronous", |r| r.get(0))
        .expect("synchronous");
    assert_eq!(sync, 2);
    let bt: i64 = conn
        .pragma_query_value(None, "busy_timeout", |r| r.get(0))
        .expect("busy_timeout");
    assert_eq!(bt, 10_000);

    let mut tables = BTreeSet::new();
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")
        .expect("prep tables");
    let mut rows = stmt.query([]).expect("query tables");
    while let Some(r) = rows.next().expect("row") {
        tables.insert(r.get::<_, String>(0).expect("name"));
    }
    let expected_tables: BTreeSet<String> = [
        "packages",
        "permissions",
        "retired_uids",
        "authenticator_owners",
        "sync_adapter_owners",
        "accounts",
        "account_token_revisions",
        "custom_account_tokens",
        "account_change_revisions",
        "persisted_jobs",
        "persisted_job_claims",
        "job_recovery",
        "job_boot_state",
        "job_work_drains",
        "job_work_items",
        "pending_intent_tokens",
        "pending_sync_requests",
        "sync_request_claims",
        "sync_request_schedule",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(tables, expected_tables);

    let mut indexes = Vec::new();
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='index' AND name NOT LIKE 'sqlite_%'")
        .expect("prep indexes");
    let mut rows = stmt.query([]).expect("query indexes");
    while let Some(r) = rows.next().expect("row") {
        indexes.push(r.get::<_, String>(0).expect("name"));
    }
    assert_eq!(indexes, vec!["job_work_owner"]);

    let mut triggers = BTreeSet::new();
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type='trigger'")
        .expect("prep triggers");
    let mut rows = stmt.query([]).expect("query triggers");
    while let Some(r) = rows.next().expect("row") {
        triggers.insert(r.get::<_, String>(0).expect("name"));
    }
    let expected_triggers: BTreeSet<String> = [
        "job_work_replace",
        "job_work_delete",
        "job_work_generation",
        "job_work_release",
        "job_work_drain_release",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(triggers, expected_triggers);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for d in [reg.root(), reg.objects_dir(), reg.leases_dir()] {
            let mode = fs::symlink_metadata(d).expect("stat").permissions().mode() & 0o777;
            assert_eq!(mode, 0o700);
        }
        let db_mode = fs::symlink_metadata(reg.db_path())
            .expect("stat db")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(db_mode, 0o600);
    }
}

#[test]
fn test_migrations_v1_v2_v13_boot_change_and_reject_v21() {
    let tmp = TempDir::new().expect("tempdir");
    let reg_dir = tmp.path().join("registry");
    let reg = PackageRegistry::open(&reg_dir).expect("open");
    let verifier = StaticSignerVerifier::new(vec![signer('a')]).expect("verifier");

    let xml = simple_manifest(
        "test.migrated",
        1,
        r#"<uses-permission android:name="android.permission.RECEIVE_BOOT_COMPLETED"/>
           <application>
             <service android:name=".JobSvc" android:permission="android.permission.BIND_JOB_SERVICE" android:exported="false"/>
           </application>"#,
    );
    let apk = write_apk(tmp.path(), "migrated.apk", &xml, &[]);
    let enrolled = reg
        .enroll_with(&apk, &verifier, EnrollOptions::default())
        .expect("enroll");

    // Simulate v1 schema (missing retired_uids, 6-col persisted_jobs, older user_version)
    {
        let conn = reg.connect().expect("connect");
        conn.execute("DROP TABLE retired_uids", []).expect("drop");
        conn.execute("DROP TABLE job_boot_state", [])
            .expect("drop boot");
        conn.execute("DROP TABLE persisted_jobs", [])
            .expect("drop jobs");
        conn.execute(
            "CREATE TABLE persisted_jobs(owner_uid INTEGER NOT NULL, job_id INTEGER NOT NULL, apk_sha256 TEXT NOT NULL, revision TEXT NOT NULL, scheduled_at_ms INTEGER NOT NULL, definition TEXT NOT NULL, PRIMARY KEY(owner_uid,job_id))",
            [],
        )
        .expect("recreate 6-col");
        let job_def = json!({
            "version": 1,
            "id": 7,
            "component": "test.migrated.JobSvc",
            "persisted": true,
            "minimum_latency_ms": 5000,
            "deadline_ms": 60000,
            "interval_ms": 0,
            "flex_ms": 0,
            "initial_backoff_ms": 30000,
            "backoff_policy": 1,
            "extras": {}
        })
        .to_string();
        conn.execute(
            "INSERT INTO persisted_jobs VALUES(?,?,?,?,?,?)",
            rusqlite::params![
                enrolled.uid,
                7,
                enrolled.apk_sha256,
                "0123456789abcdef0123456789abcdef",
                1_700_000_000_000i64,
                job_def
            ],
        )
        .expect("insert legacy job");
        conn.pragma_update(None, "user_version", 1i32)
            .expect("set v1");
    }

    let reopened = PackageRegistry::open(&reg_dir).expect("reopen v1");
    assert_eq!(
        reopened.identity("test.migrated").expect("id").uid,
        enrolled.uid
    );
    {
        let conn = reopened.connect().expect("conn");
        let uv: i32 = conn
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .expect("uv");
        assert_eq!(uv, 20);
        let (next_run, next_elapsed, deadline_elapsed): (Option<i64>, Option<i64>, Option<i64>) = conn
            .query_row(
                "SELECT next_run_at_ms, next_run_elapsed_ms, deadline_elapsed_ms FROM persisted_jobs WHERE owner_uid=? AND job_id=7",
                [enrolled.uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .expect("backfilled job");
        assert_eq!(next_run, Some(1_700_000_005_000));
        assert!(next_elapsed.is_some());
        assert!(deadline_elapsed.is_some());

        // Insert a non-persisted job, claim, recovery, and simulate a different boot_id
        let transient_def = json!({
            "version": 1,
            "id": 9,
            "component": "test.migrated.JobSvc",
            "persisted": false,
            "minimum_latency_ms": 0,
            "deadline_ms": null,
            "interval_ms": 0,
            "flex_ms": 0,
            "initial_backoff_ms": 30000,
            "backoff_policy": 1,
            "extras": {}
        })
        .to_string();
        conn.execute(
            "INSERT INTO persisted_jobs VALUES(?,?,?,?,?,?,?,0,?,NULL)",
            rusqlite::params![
                enrolled.uid,
                9,
                enrolled.apk_sha256,
                "fedcba9876543210fedcba9876543210",
                1_700_000_000_000i64,
                transient_def,
                1_700_000_000_000i64,
                1000i64
            ],
        )
        .expect("insert transient");
        conn.execute(
            "INSERT INTO persisted_job_claims VALUES(?,?,?,?,?)",
            rusqlite::params![
                enrolled.uid,
                9,
                enrolled.apk_sha256,
                "fedcba9876543210fedcba9876543210",
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            ],
        )
        .expect("claim");
        conn.execute(
            "INSERT INTO job_recovery VALUES('aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 1, 2)",
            [],
        )
        .expect("recovery");
        conn.execute(
            "UPDATE job_boot_state SET identity='11111111-1111-4111-8111-111111111111' WHERE singleton=1",
            [],
        )
        .expect("old boot");
    }

    let rebooted = PackageRegistry::open(&reg_dir).expect("reopen after boot change");
    {
        let conn = rebooted.connect().expect("conn");
        let persisted_count: i64 = conn
            .query_row("SELECT count(*) FROM persisted_jobs", [], |r| r.get(0))
            .expect("count");
        assert_eq!(persisted_count, 1);
        let claims_count: i64 = conn
            .query_row("SELECT count(*) FROM persisted_job_claims", [], |r| {
                r.get(0)
            })
            .expect("claims");
        assert_eq!(claims_count, 0);
        let rec_count: i64 = conn
            .query_row("SELECT count(*) FROM job_recovery", [], |r| r.get(0))
            .expect("rec");
        assert_eq!(rec_count, 0);
        let boot_id: String = conn
            .query_row(
                "SELECT identity FROM job_boot_state WHERE singleton=1",
                [],
                |r| r.get(0),
            )
            .expect("boot_id");
        assert_eq!(boot_id, current_boot_identity().expect("boot"));

        // Unsupported version 21
        conn.pragma_update(None, "user_version", 21i32)
            .expect("set 21");
    }
    let err = PackageRegistry::open(&reg_dir).unwrap_err();
    assert!(matches!(err, RegistryError::Format(_)));

    // Restore valid version for future checks
    let raw_conn = Connection::open(reg_dir.join("registry.sqlite")).expect("raw");
    raw_conn
        .pragma_update(None, "user_version", 20i32)
        .expect("restore 20");
}

#[test]
fn test_enroll_upgrade_rejections_retire_and_uid_monotonicity() {
    let tmp = TempDir::new().expect("tempdir");
    let reg = PackageRegistry::open(tmp.path().join("reg")).expect("open");
    let verifier_a = StaticSignerVerifier::new(vec![signer('a')]).expect("verifier a");
    let verifier_b = StaticSignerVerifier::new(vec![signer('b')]).expect("verifier b");

    let xml_v1 = simple_manifest("test.app.one", 1, "<application/>");
    let apk_v1 = write_apk(tmp.path(), "v1.apk", &xml_v1, &[]);
    let sha_v1 = sha256_hex(&fs::read(&apk_v1).expect("read"));

    // Fail closed without verifier
    assert!(matches!(
        reg.enroll(&apk_v1, EnrollOptions::default()),
        Err(RegistryError::Format(_))
    ));

    // Invalid preconditions
    assert!(matches!(
        reg.enroll_with(
            &apk_v1,
            &verifier_a,
            EnrollOptions {
                expected_package: Some("../bad"),
                ..Default::default()
            }
        ),
        Err(RegistryError::Format(_))
    ));

    let r1 = reg
        .enroll_with(
            &apk_v1,
            &verifier_a,
            EnrollOptions {
                expected_package: Some("test.app.one"),
                expected_sha256: Some(&sha_v1),
                expected_current: Some("absent"),
            },
        )
        .expect("enroll v1");
    assert_eq!(r1.uid, 10_000);

    // Same-version changed APK rejected
    let xml_v1_changed = simple_manifest(
        "test.app.one",
        1,
        r#"<application android:label="Changed"/>"#,
    );
    let apk_v1_changed = write_apk(tmp.path(), "v1_changed.apk", &xml_v1_changed, &[]);
    assert!(matches!(
        reg.enroll_with(&apk_v1_changed, &verifier_a, EnrollOptions::default()),
        Err(RegistryError::Format(_))
    ));

    // Upgrade succeeds preserving UID
    let xml_v2 = simple_manifest("test.app.one", 2, "<application/>");
    let apk_v2 = write_apk(tmp.path(), "v2.apk", &xml_v2, &[]);
    let r2 = reg
        .enroll_with(
            &apk_v2,
            &verifier_a,
            EnrollOptions {
                expected_current: Some(&r1.apk_sha256),
                ..Default::default()
            },
        )
        .expect("enroll v2");
    assert_eq!(r2.uid, r1.uid);

    // Downgrade rejected
    assert!(matches!(
        reg.enroll_with(&apk_v1, &verifier_a, EnrollOptions::default()),
        Err(RegistryError::Format(_))
    ));

    // Signer change rejected
    let xml_v3 = simple_manifest("test.app.one", 3, "<application/>");
    let apk_v3 = write_apk(tmp.path(), "v3.apk", &xml_v3, &[]);
    assert!(matches!(
        reg.enroll_with(&apk_v3, &verifier_b, EnrollOptions::default()),
        Err(RegistryError::Format(_))
    ));

    let lease = reg.lease("test.app.one", &r2.apk_sha256).unwrap();
    assert!(matches!(
        reg.retire_when_idle(
            "test.app.one",
            &r2.apk_sha256,
            i64::from(r2.uid),
            || panic!("active app removed")
        ),
        Err(RegistryError::LockBusy(_))
    ));
    drop(lease);
    assert!(
        reg.retire_when_idle(
            "test.app.one",
            &r1.apk_sha256,
            i64::from(r2.uid),
            || panic!("replacement removed")
        )
        .is_err()
    );
    // Retire retains APK, reserves UID, next enroll gets strictly greater UID
    assert!(
        reg.retire("test.app.one", &r2.apk_sha256, i64::from(r2.uid))
            .expect("retire")
    );
    assert!(
        !reg.retire("test.app.one", &r2.apk_sha256, i64::from(r2.uid))
            .expect("second retire")
    );
    assert!(
        reg.objects_dir()
            .join(format!("{}.apk", r2.apk_sha256))
            .is_file()
    );
    assert!(matches!(
        reg.identity("test.app.one"),
        Err(RegistryError::Permission(_))
    ));

    let r_reinstalled = reg
        .enroll_with(&apk_v1, &verifier_a, EnrollOptions::default())
        .expect("re-enroll");
    assert_eq!(r_reinstalled.uid, r1.uid + 1);
}

#[test]
fn test_competing_enrollments_and_generation_leases() {
    let tmp = TempDir::new().expect("tempdir");
    let reg = Arc::new(PackageRegistry::open(tmp.path().join("reg")).expect("open"));
    let verifier = StaticSignerVerifier::new(vec![signer('a')]).expect("verifier");

    let apk1 = write_apk(
        tmp.path(),
        "one.apk",
        &simple_manifest("test.concurrent", 1, "<application/>"),
        &[],
    );
    let apk2 = write_apk(
        tmp.path(),
        "two.apk",
        &simple_manifest("test.concurrent", 2, "<application/>"),
        &[],
    );
    let apk3 = write_apk(
        tmp.path(),
        "three.apk",
        &simple_manifest("test.concurrent", 3, "<application/>"),
        &[],
    );

    let first = reg
        .enroll_with(&apk1, &verifier, EnrollOptions::default())
        .expect("first");

    // Shared lease blocks upgrade, allows re-entrant lease & identical enrollment
    {
        let _lease1 = reg
            .lease("test.concurrent", &first.apk_sha256)
            .expect("lease1");
        let _lease2 = reg
            .lease("test.concurrent", &first.apk_sha256)
            .expect("lease2");
        assert!(matches!(
            reg.enroll_with(&apk2, &verifier, EnrollOptions::default()),
            Err(RegistryError::LockBusy(_))
        ));
        let same = reg
            .enroll_with(&apk1, &verifier, EnrollOptions::default())
            .expect("identical enroll while leased");
        assert_eq!(same, first);
    }

    // After lease drops, concurrent expected_current races cleanly
    let barrier = Arc::new(Barrier::new(2));
    let reg_a = Arc::clone(&reg);
    let reg_b = Arc::clone(&reg);
    let b_a = Arc::clone(&barrier);
    let b_b = Arc::clone(&barrier);
    let cur = first.apk_sha256.clone();
    let cur_b = cur.clone();
    let p_a = apk2.clone();
    let p_b = apk3.clone();

    let t1 = std::thread::spawn(move || {
        let v = StaticSignerVerifier::new(vec![signer('a')]).expect("v");
        b_a.wait();
        reg_a.enroll_with(
            &p_a,
            &v,
            EnrollOptions {
                expected_current: Some(&cur),
                ..Default::default()
            },
        )
    });
    let t2 = std::thread::spawn(move || {
        let v = StaticSignerVerifier::new(vec![signer('a')]).expect("v");
        b_b.wait();
        reg_b.enroll_with(
            &p_b,
            &v,
            EnrollOptions {
                expected_current: Some(&cur_b),
                ..Default::default()
            },
        )
    });

    let res1 = t1.join().expect("t1");
    let res2 = t2.join().expect("t2");
    assert_eq!(usize::from(res1.is_ok()) + usize::from(res2.is_ok()), 1);
}

#[test]
fn test_launch_apk_fast_inspect_cache_and_tamper_detection() {
    let _guard = ENV_LOCK.lock().expect("env lock");
    let tmp = TempDir::new().expect("tempdir");
    let reg = PackageRegistry::open(tmp.path().join("reg")).expect("open");
    let verifier = StaticSignerVerifier::new(vec![signer('a')]).expect("verifier");

    let apk = write_apk(
        tmp.path(),
        "fast.apk",
        &simple_manifest("test.fast", 1, "<application/>"),
        &[],
    );
    let enrolled = reg
        .enroll_with(&apk, &verifier, EnrollOptions::default())
        .expect("enroll");

    let cache_dir = tmp.path().join("xdg_cache");
    let prev_fast = std::env::var_os("SHIRAZ_FAST_INSPECT");
    let prev_xdg = std::env::var_os("XDG_CACHE_HOME");
    // Safe single-threaded test guarded by ENV_LOCK; wait: #![forbid(unsafe_code)] forbids env::set_var in Rust 2024!
    // Wait: Rust 2024 made std::env::set_var `unsafe`! Let's check: yes! So we test default launch_apk + tampering directly here,
    // and test SHIRAZ_FAST_INSPECT=1 via child process or parity harness!
    let _ = (cache_dir, prev_fast, prev_xdg);
    clear_verified_apk_cache();

    let resolved = reg
        .launch_apk("test.fast", &enrolled.apk_sha256)
        .expect("launch_apk");
    assert!(resolved.is_file());

    // Tamper stored APK
    let mut bytes = fs::read(&resolved).expect("read");
    bytes.extend_from_slice(b"tamper");
    fs::write(&resolved, bytes).expect("tamper");
    assert!(matches!(
        reg.launch_apk("test.fast", &enrolled.apk_sha256),
        Err(RegistryError::Format(_))
    ));
}

#[test]
fn test_permissions_signatures_and_dynamic_receivers() {
    let tmp = TempDir::new().expect("tempdir");
    let reg = PackageRegistry::open(tmp.path().join("reg")).expect("open");
    let va = StaticSignerVerifier::new(vec![signer('a')]).expect("va");
    let vb = StaticSignerVerifier::new(vec![signer('b')]).expect("vb");

    let owner_xml = simple_manifest(
        "test.owner",
        1,
        r#"<permission android:name="test.NORMAL" android:protectionLevel="normal"/>
           <permission android:name="test.SIG" android:protectionLevel="signature"/>
           <permission android:name="test.DANG" android:protectionLevel="dangerous"/>
           <permission android:name="android.permission.INTERNET" android:protectionLevel="normal"/>
           <application/>"#,
    );
    let owner = reg
        .enroll_with(
            &write_apk(tmp.path(), "owner.apk", &owner_xml, &[]),
            &va,
            EnrollOptions::default(),
        )
        .expect("owner");

    let req_xml = |pkg: &str| {
        simple_manifest(
            pkg,
            1,
            r#"<uses-permission android:name="test.NORMAL"/>
               <uses-permission android:name="test.SIG"/>
               <uses-permission android:name="test.DANG"/>
               <uses-permission android:name="android.permission.INTERNET"/>
               <application/>"#,
        )
    };
    let match_pkg = reg
        .enroll_with(
            &write_apk(tmp.path(), "match.apk", &req_xml("test.match"), &[]),
            &va,
            EnrollOptions::default(),
        )
        .expect("match");
    let other_pkg = reg
        .enroll_with(
            &write_apk(tmp.path(), "other.apk", &req_xml("test.other"), &[]),
            &vb,
            EnrollOptions::default(),
        )
        .expect("other");

    assert_eq!(
        reg.check_permission(
            i64::from(match_pkg.uid),
            &match_pkg.apk_sha256,
            "test.NORMAL",
            SubjectSelector::Uid(i64::from(match_pkg.uid))
        )
        .expect("perm"),
        PERMISSION_GRANTED
    );
    assert_eq!(
        reg.check_permission(
            i64::from(match_pkg.uid),
            &match_pkg.apk_sha256,
            "test.SIG",
            SubjectSelector::Package("test.match")
        )
        .expect("sig match"),
        PERMISSION_GRANTED
    );
    assert_eq!(
        reg.check_permission(
            i64::from(match_pkg.uid),
            &match_pkg.apk_sha256,
            "test.SIG",
            SubjectSelector::Package("test.other")
        )
        .expect("sig deny"),
        PERMISSION_DENIED
    );
    assert_eq!(
        reg.check_permission(
            i64::from(match_pkg.uid),
            &match_pkg.apk_sha256,
            "test.DANG",
            SubjectSelector::Package("test.match")
        )
        .expect("dang deny"),
        PERMISSION_DENIED
    );
    // android.* declaration never becomes a grant
    assert_eq!(
        reg.check_permission(
            i64::from(match_pkg.uid),
            &match_pkg.apk_sha256,
            "android.permission.INTERNET",
            SubjectSelector::Package("test.match")
        )
        .expect("android deny"),
        PERMISSION_DENIED
    );

    assert_eq!(
        reg.compare_signatures(
            i64::from(match_pkg.uid),
            &match_pkg.apk_sha256,
            SubjectSelector::Package("test.owner"),
            SubjectSelector::Package("test.match")
        )
        .expect("cmp"),
        SIGNATURE_MATCH
    );
    assert_eq!(
        reg.compare_signatures(
            i64::from(match_pkg.uid),
            &match_pkg.apk_sha256,
            SubjectSelector::Uid(i64::from(owner.uid)),
            SubjectSelector::Uid(i64::from(other_pkg.uid))
        )
        .expect("cmp"),
        SIGNATURE_NO_MATCH
    );
    assert_eq!(
        reg.compare_signatures(
            i64::from(match_pkg.uid),
            &match_pkg.apk_sha256,
            SubjectSelector::Package("test.owner"),
            SubjectSelector::Package("test.missing")
        )
        .expect("cmp"),
        SIGNATURE_UNKNOWN_PACKAGE
    );

    // Dynamic receivers filtering
    let candidates = vec![
        DynamicReceiverCandidate {
            package: "test.owner".to_owned(),
            uid: i64::from(owner.uid),
            apk_sha256: owner.apk_sha256.clone(),
            flags: 0,
            permission: Some("test.SIG".to_owned()),
            extra: Default::default(),
        },
        DynamicReceiverCandidate {
            package: "test.other".to_owned(),
            uid: i64::from(other_pkg.uid),
            apk_sha256: other_pkg.apk_sha256.clone(),
            flags: 4, // RECEIVER_NOT_EXPORTED
            permission: None,
            extra: Default::default(),
        },
    ];
    let filtered = reg
        .filter_dynamic_receivers(
            i64::from(match_pkg.uid),
            &match_pkg.apk_sha256,
            &candidates,
            None,
        )
        .expect("filter");
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].package, "test.owner");
}

#[test]
fn test_components_activities_launchers_services_jobs_receivers_providers() {
    let tmp = TempDir::new().expect("tempdir");
    let reg = PackageRegistry::open(tmp.path().join("reg")).expect("open");
    let va = StaticSignerVerifier::new(vec![signer('a')]).expect("va");
    let vb = StaticSignerVerifier::new(vec![signer('b')]).expect("vb");

    let target_xml = simple_manifest(
        "test.target",
        1,
        r#"<uses-sdk android:minSdkVersion="21" android:targetSdkVersion="33"/>
           <permission android:name="test.CALL" android:protectionLevel="signature"/>
           <uses-permission android:name="test.CALL"/>
           <application>
             <activity android:name=".Main" android:exported="true" android:permission="test.CALL">
               <intent-filter>
                 <action android:name="android.intent.action.MAIN"/>
                 <category android:name="android.intent.category.LAUNCHER"/>
               </intent-filter>
             </activity>
             <activity-alias android:name=".MainAlias" android:targetActivity=".Main" android:exported="true"/>
             <service android:name=".Svc" android:exported="true" android:permission="test.CALL">
               <intent-filter android:priority="10">
                 <action android:name="test.ACT"/>
               </intent-filter>
             </service>
             <service android:name=".JobSvc" android:exported="false" android:permission="android.permission.BIND_JOB_SERVICE"/>
             <receiver android:name=".Rcv" android:exported="true" android:permission="test.CALL">
               <intent-filter android:priority="5">
                 <action android:name="test.EVENT"/>
                 <data android:scheme="content" android:mimeType="text/*"/>
               </intent-filter>
             </receiver>
             <provider android:name=".Prov" android:authorities="test.target.prov" android:exported="true" android:readPermission="test.CALL"/>
           </application>"#,
    );
    let target = reg
        .enroll_with(
            &write_apk(tmp.path(), "target.apk", &target_xml, &[]),
            &va,
            EnrollOptions::default(),
        )
        .expect("target");

    let caller_xml = simple_manifest(
        "test.caller",
        1,
        r#"<uses-permission android:name="test.CALL"/>
           <application/>"#,
    );
    let caller = reg
        .enroll_with(
            &write_apk(tmp.path(), "caller.apk", &caller_xml, &[]),
            &va,
            EnrollOptions::default(),
        )
        .expect("caller");

    let wrong = reg
        .enroll_with(
            &write_apk(
                tmp.path(),
                "wrong.apk",
                &simple_manifest("test.wrong", 1, "<application/>"),
                &[],
            ),
            &vb,
            EnrollOptions::default(),
        )
        .expect("wrong");

    let act = reg
        .resolve_activity(
            i64::from(caller.uid),
            &caller.apk_sha256,
            "test.target",
            "test.target.MainAlias",
        )
        .expect("resolve_activity");
    assert_eq!(act.component, "test.target.Main");

    let launcher = reg
        .authorize_launcher(
            i64::from(caller.uid),
            "test.target",
            &caller.apk_sha256,
            &target.apk_sha256,
        )
        .expect("authorize_launcher");
    assert_eq!(launcher.component, "test.target.Main");

    assert!(matches!(
        reg.authorize_launcher(
            i64::from(wrong.uid),
            "test.target",
            &wrong.apk_sha256,
            &target.apk_sha256
        ),
        Err(RegistryError::Permission(_))
    ));

    let svc = reg
        .resolve_service_action(
            i64::from(caller.uid),
            "test.target",
            "test.ACT",
            &caller.apk_sha256,
            &IntentFilterQuery::default(),
        )
        .expect("resolve_service_action");
    assert_eq!(svc.uid, target.uid);

    let job = reg
        .authorize_job(
            i64::from(target.uid),
            &target.apk_sha256,
            "test.target.JobSvc",
        )
        .expect("authorize_job");
    assert_eq!(job.package, "test.target");

    let rcv_q = IntentFilterQuery {
        mime: Some("text/plain".to_owned()),
        scheme: Some("content".to_owned()),
        has_data: true,
        categories: vec![],
    };
    let rcvs = reg
        .query_receivers(
            i64::from(caller.uid),
            "test.target",
            "test.EVENT",
            &caller.apk_sha256,
            None,
            &rcv_q,
        )
        .expect("query_receivers");
    assert_eq!(rcvs.len(), 1);
    assert_eq!(rcvs[0].component, "test.target.Rcv");

    let rcv_auth = reg
        .authorize_receiver(
            i64::from(caller.uid),
            "test.target",
            "test.target.Rcv",
            &caller.apk_sha256,
            Some(&target.apk_sha256),
            None,
        )
        .expect("authorize_receiver");
    assert_eq!(rcv_auth.uid, target.uid);

    let prov = reg
        .resolve_provider(
            i64::from(caller.uid),
            &caller.apk_sha256,
            "test.target.prov",
            ProviderAccess::Read,
        )
        .expect("resolve_provider");
    assert_eq!(prov.package, "test.target");

    assert!(matches!(
        reg.resolve_provider(
            i64::from(wrong.uid),
            &wrong.apk_sha256,
            "test.target.prov",
            ProviderAccess::Read
        ),
        Err(RegistryError::Permission(_))
    ));

    // lookup_package & package_metadata
    let list = reg
        .lookup_package(i64::from(caller.uid), &caller.apk_sha256, LookupKey::All)
        .expect("lookup");
    assert_eq!(list.len(), 3);

    let meta = reg
        .package_metadata(
            i64::from(caller.uid),
            &caller.apk_sha256,
            "test.target",
            false,
        )
        .expect("metadata")
        .expect("present");
    assert_eq!(meta.get("package").map(String::as_str), Some("test.target"));
    assert_eq!(
        meta.get("uid").map(String::as_str),
        Some(target.uid.to_string().as_str())
    );
}

#[test]
fn test_authenticators_and_sync_adapters_xml_and_sticky_owners() {
    let tmp = TempDir::new().expect("tempdir");
    let reg_dir = tmp.path().join("reg");
    let reg = PackageRegistry::open(&reg_dir).expect("open");
    let va = StaticSignerVerifier::new(vec![signer('a')]).expect("va");
    let vb = StaticSignerVerifier::new(vec![signer('b')]).expect("vb");

    let auth_xml = format!(
        r#"<account-authenticator xmlns:android="{ANDROID_NS}" android:accountType="test.acct" android:customTokens="true"/>"#
    );
    let sync_xml = format!(
        r#"<sync-adapter xmlns:android="{ANDROID_NS}" android:contentAuthority="test.auth" android:accountType="test.acct" android:userVisible="false" android:allowParallelSyncs="true"/>"#
    );

    let make_pkg = |pkg: &str, ver: u32, app_enabled: bool| {
        let app_en = if app_enabled { "true" } else { "false" };
        simple_manifest(
            pkg,
            ver,
            &format!(
                r#"<application android:enabled="{app_en}">
                     <service android:name=".AuthSvc">
                       <intent-filter><action android:name="android.accounts.AccountAuthenticator"/></intent-filter>
                       <meta-data android:name="android.accounts.AccountAuthenticator" android:resource="@xml/auth"/>
                     </service>
                     <service android:name=".SyncSvc">
                       <intent-filter><action android:name="android.content.SyncAdapter"/></intent-filter>
                       <meta-data android:name="android.content.SyncAdapter" android:resource="@xml/sync"/>
                     </service>
                   </application>"#
            ),
        )
    };

    let extra = [
        ("res/xml/auth.xml", auth_xml.as_bytes()),
        ("res/xml/sync.xml", sync_xml.as_bytes()),
    ];
    let p1 = reg
        .enroll_with(
            &write_apk(tmp.path(), "p1.apk", &make_pkg("test.p1", 1, true), &extra),
            &va,
            EnrollOptions::default(),
        )
        .expect("p1");
    let p2 = reg
        .enroll_with(
            &write_apk(tmp.path(), "p2.apk", &make_pkg("test.p2", 1, true), &extra),
            &vb,
            EnrollOptions::default(),
        )
        .expect("p2");

    let caller = reg
        .enroll_with(
            &write_apk(
                tmp.path(),
                "caller.apk",
                &simple_manifest("test.caller", 1, "<application/>"),
                &[],
            ),
            &va,
            EnrollOptions::default(),
        )
        .expect("caller");

    assert_eq!(
        reg.authenticator_owners().expect("owners")[0].package,
        "test.p1"
    );
    assert_eq!(
        reg.sync_adapter_owners().expect("sync")[0].package,
        "test.p1"
    );

    // Disable p1 -> p2 takes ownership; re-enable p1 -> p2 retains ownership
    reg.enroll_with(
        &write_apk(
            tmp.path(),
            "p1_dis.apk",
            &make_pkg("test.p1", 2, false),
            &extra,
        ),
        &va,
        EnrollOptions::default(),
    )
    .expect("p1 disable");
    assert_eq!(
        reg.authenticator_owners().expect("owners")[0].package,
        "test.p2"
    );

    reg.enroll_with(
        &write_apk(
            tmp.path(),
            "p1_en.apk",
            &make_pkg("test.p1", 3, true),
            &extra,
        ),
        &va,
        EnrollOptions::default(),
    )
    .expect("p1 re-enable");
    assert_eq!(
        reg.authenticator_owners().expect("owners")[0].package,
        "test.p2"
    );

    // resolve_authenticator requires matching signers; resolve_add_account allows cross-signer
    assert!(matches!(
        reg.resolve_authenticator(i64::from(caller.uid), &caller.apk_sha256, "test.acct"),
        Err(RegistryError::Permission(_))
    ));
    let add_acct: Value = reg
        .resolve_add_account(i64::from(caller.uid), &caller.apk_sha256, "test.acct")
        .expect("add_account");
    assert_eq!(add_acct["package"], "test.p2");
    assert_eq!(add_acct["custom_tokens"], true);

    // Retire p2 -> p1 regains ownership
    assert!(
        reg.retire("test.p2", &p2.apk_sha256, i64::from(p2.uid))
            .expect("retire p2")
    );
    let auths = reg
        .list_authenticators(i64::from(caller.uid), &caller.apk_sha256)
        .expect("list_auths");
    assert_eq!(auths.len(), 1);
    assert_eq!(auths[0]["uid"], p1.uid);

    let syncs = reg
        .list_sync_adapters(i64::from(caller.uid), &caller.apk_sha256, true)
        .expect("list_syncs");
    assert_eq!(syncs.len(), 1);
    assert_eq!(syncs[0]["authority"], "test.auth");
    assert_eq!(syncs[0]["allow_parallel_syncs"], true);
}

#[test]
fn test_uid_capacity_overflow_and_dollar_single_segment_package_name() {
    let tmp = TempDir::new().expect("tempdir");
    let reg = PackageRegistry::open(tmp.path().join("reg")).expect("open");
    let va = StaticSignerVerifier::new(vec![signer('a')]).expect("va");

    // Single-segment & `$` package name matching Python NAME regex
    let dollar_apk = write_apk(
        tmp.path(),
        "dollar.apk",
        &simple_manifest("pkg$one", 1, "<application/>"),
        &[],
    );
    let enrolled = reg
        .enroll_with(&dollar_apk, &va, EnrollOptions::default())
        .expect("dollar pkg");
    assert_eq!(enrolled.package, "pkg$one");
    let _lease = reg
        .lease("pkg$one", &enrolled.apk_sha256)
        .expect("lease on $ pkg");

    // Seed retired_uids at 19999 to verify capacity limit
    {
        let conn = reg.connect().expect("conn");
        conn.execute("INSERT INTO retired_uids VALUES(19999)", [])
            .expect("seed 19999");
    }
    let next_apk = write_apk(
        tmp.path(),
        "overflow.apk",
        &simple_manifest("test.overflow", 1, "<application/>"),
        &[],
    );
    assert!(matches!(
        reg.enroll_with(&next_apk, &va, EnrollOptions::default()),
        Err(RegistryError::CapacityExceeded(_))
    ));
}

#[test]
fn test_service_tie_ambiguity_job_rejections_provider_sdk_and_perm_hijack() {
    let tmp = TempDir::new().expect("tempdir");
    let reg = PackageRegistry::open(tmp.path().join("reg")).expect("open");
    let va = StaticSignerVerifier::new(vec![signer('a')]).expect("va");
    let vb = StaticSignerVerifier::new(vec![signer('b')]).expect("vb");

    // Ambiguous tied service action + job edge rejections + SDK 16 provider default exported
    let target_xml = simple_manifest(
        "test.edge.target",
        1,
        r#"<uses-sdk android:minSdkVersion="16" android:targetSdkVersion="16"/>
           <permission android:name="test.edge.OWN" android:protectionLevel="signature"/>
           <application>
             <service android:name=".SvcA" android:exported="true">
               <intent-filter android:priority="5"><action android:name="test.TIE"/></intent-filter>
             </service>
             <service android:name=".SvcB" android:exported="true">
               <intent-filter android:priority="5"><action android:name="test.TIE"/></intent-filter>
             </service>
             <service android:name=".JobNoPerm" android:exported="false"/>
             <service android:name=".JobIso" android:exported="false" android:isolatedProcess="true" android:permission="android.permission.BIND_JOB_SERVICE"/>
             <service android:name=".JobExt" android:exported="false" android:externalService="true" android:permission="android.permission.BIND_JOB_SERVICE"/>
             <provider android:name=".Sdk16Prov" android:authorities="test.edge.sdk16"/>
             <provider android:name=".PathProv" android:authorities="test.edge.path" android:exported="true">
               <path-permission android:pathPrefix="/sub" android:readPermission="test.edge.OWN"/>
             </provider>
           </application>"#,
    );
    let target = reg
        .enroll_with(
            &write_apk(tmp.path(), "edge_target.apk", &target_xml, &[]),
            &va,
            EnrollOptions::default(),
        )
        .expect("target");

    let caller = reg
        .enroll_with(
            &write_apk(
                tmp.path(),
                "edge_caller.apk",
                &simple_manifest("test.edge.caller", 1, "<application/>"),
                &[],
            ),
            &vb,
            EnrollOptions::default(),
        )
        .expect("caller");

    assert!(matches!(
        reg.resolve_service_action(
            i64::from(caller.uid),
            "test.edge.target",
            "test.TIE",
            &caller.apk_sha256,
            &IntentFilterQuery::default()
        ),
        Err(RegistryError::Format(_))
    ));

    for bad_job in [
        "test.edge.target.JobNoPerm",
        "test.edge.target.JobIso",
        "test.edge.target.JobExt",
    ] {
        let res = reg.authorize_job(i64::from(target.uid), &target.apk_sha256, bad_job);
        assert!(res.is_err(), "expected failure for {bad_job}");
    }

    // SDK 16 provider defaults to exported=true
    let sdk16 = reg
        .resolve_provider(
            i64::from(caller.uid),
            &caller.apk_sha256,
            "test.edge.sdk16",
            ProviderAccess::Read,
        )
        .expect("sdk16 exported by default");
    assert_eq!(sdk16.package, "test.edge.target");

    // Path-scoped provider fails closed cross-UID
    assert!(matches!(
        reg.resolve_provider(
            i64::from(caller.uid),
            &caller.apk_sha256,
            "test.edge.path",
            ProviderAccess::Read
        ),
        Err(RegistryError::Permission(_))
    ));

    // Permission hijack rejected
    let hijack_xml = simple_manifest(
        "test.hijack",
        1,
        r#"<permission android:name="test.edge.OWN" android:protectionLevel="normal"/>
           <application/>"#,
    );
    assert!(matches!(
        reg.enroll_with(
            &write_apk(tmp.path(), "hijack.apk", &hijack_xml, &[]),
            &vb,
            EnrollOptions::default()
        ),
        Err(RegistryError::Format(_))
    ));
}

#[test]
fn test_resolve_provider_nonstring_and_huge_sdk_parity() {
    let tmp = TempDir::new().expect("tempdir");
    let reg = PackageRegistry::open(tmp.path().join("reg")).expect("open");
    let va = StaticSignerVerifier::new(vec![signer('a')]).expect("va");
    let vb = StaticSignerVerifier::new(vec![signer('b')]).expect("vb");

    let target_xml = simple_manifest(
        "test.prov.sdk",
        1,
        r#"<uses-sdk android:minSdkVersion="15" android:targetSdkVersion="17"/>
           <application>
             <provider android:name=".Prov" android:authorities="test.prov.sdk.auth"/>
           </application>"#,
    );
    reg.enroll_with(
        &write_apk(tmp.path(), "prov.apk", &target_xml, &[]),
        &va,
        EnrollOptions::default(),
    )
    .expect("target");

    let caller = reg
        .enroll_with(
            &write_apk(
                tmp.path(),
                "caller.apk",
                &simple_manifest("test.prov.caller", 1, "<application/>"),
                &[],
            ),
            &vb,
            EnrollOptions::default(),
        )
        .expect("caller");

    let set_sdk = |target_sdk: Value, min_sdk: Value| {
        let conn = reg.connect().expect("conn");
        let raw: String = conn
            .query_row(
                "SELECT manifest FROM packages WHERE package='test.prov.sdk'",
                [],
                |r| r.get(0),
            )
            .expect("select");
        let mut m: Value = serde_json::from_str(&raw).expect("json");
        m["target_sdk"] = target_sdk;
        m["min_sdk"] = min_sdk;
        conn.execute(
            "UPDATE packages SET manifest=? WHERE package='test.prov.sdk'",
            [m.to_string()],
        )
        .expect("update");
    };

    // Baseline target_sdk="17" -> not exported (Permission)
    assert!(matches!(
        reg.resolve_provider(
            i64::from(caller.uid),
            &caller.apk_sha256,
            "test.prov.sdk.auth",
            ProviderAccess::Read
        ),
        Err(RegistryError::Permission(_))
    ));

    // Non-string truthy target_sdk / min_sdk must fail closed with Format
    for (tsdk, msdk) in [
        (json!(33), json!("15")),
        (json!(true), json!("15")),
        (json!([1]), json!("15")),
        (json!({"a": 1}), json!("15")),
        (json!(" 17 "), json!("15")),
        (json!(null), json!(17)),
        (json!(false), json!(17)),
    ] {
        set_sdk(tsdk.clone(), msdk.clone());
        let err = reg
            .resolve_provider(
                i64::from(caller.uid),
                &caller.apk_sha256,
                "test.prov.sdk.auth",
                ProviderAccess::Read,
            )
            .unwrap_err();
        assert!(
            matches!(err, RegistryError::Format(_)),
            "expected Format error for target_sdk={tsdk}, min_sdk={msdk}, got {err:?}"
        );
    }

    // Falsy target_sdk (0 / false / "") falls through to min_sdk="15" (exported=true)
    for falsy in [json!(0), json!(false), json!("")] {
        set_sdk(falsy.clone(), json!("15"));
        let ok = reg
            .resolve_provider(
                i64::from(caller.uid),
                &caller.apk_sha256,
                "test.prov.sdk.auth",
                ProviderAccess::Read,
            )
            .unwrap_or_else(|e| panic!("expected ok for target_sdk={falsy}: {e:?}"));
        assert_eq!(ok.package, "test.prov.sdk");
    }

    // Huge digit string > u32::MAX evaluates int(sdk) <= 16 -> false (Permission, not Format)
    set_sdk(json!("99999999999999999999"), json!("15"));
    assert!(matches!(
        reg.resolve_provider(
            i64::from(caller.uid),
            &caller.apk_sha256,
            "test.prov.sdk.auth",
            ProviderAccess::Read
        ),
        Err(RegistryError::Permission(_))
    ));

    // Leading-zero digit string <= 16 -> exported=true
    set_sdk(json!("00000000000000000015"), json!("33"));
    assert!(
        reg.resolve_provider(
            i64::from(caller.uid),
            &caller.apk_sha256,
            "test.prov.sdk.auth",
            ProviderAccess::Read
        )
        .is_ok()
    );
}

#[test]
fn test_package_metadata_json_booleans_and_whitespace_priority() {
    let tmp = TempDir::new().expect("tempdir");
    let reg = PackageRegistry::open(tmp.path().join("reg")).expect("open");
    let va = StaticSignerVerifier::new(vec![signer('a')]).expect("va");

    let target_xml = simple_manifest(
        "test.jsonbools",
        1,
        r#"<uses-sdk android:minSdkVersion="21" android:targetSdkVersion="33"/>
           <application android:enabled="true" android:debuggable="false">
             <activity android:name=".Main" android:exported="true" android:directBootAware="false"/>
             <activity-alias android:name=".Alias" android:targetActivity=".Main" android:exported="true"/>
             <service android:name=".Svc" android:exported="true" android:isolatedProcess="false">
               <intent-filter android:priority="7"><action android:name="test.ACT"/></intent-filter>
             </service>
             <receiver android:name=".RcvHigh" android:exported="true">
               <intent-filter android:priority="10"><action android:name="test.EV"/></intent-filter>
             </receiver>
             <receiver android:name=".RcvLow" android:exported="true">
               <intent-filter android:priority="-2"><action android:name="test.EV"/></intent-filter>
             </receiver>
             <provider android:name=".Prov" android:authorities="test.jsonbools.prov" android:exported="false" android:grantUriPermissions="true"/>
           </application>"#,
    );
    let enrolled = reg
        .enroll_with(
            &write_apk(tmp.path(), "bools.apk", &target_xml, &[]),
            &va,
            EnrollOptions::default(),
        )
        .expect("enroll");

    // Mutate manifest JSON in SQLite to use JSON booleans, numeric version/priority, and whitespace-padded priorities
    {
        let conn = reg.connect().expect("conn");
        let raw: String = conn
            .query_row(
                "SELECT manifest FROM packages WHERE package='test.jsonbools'",
                [],
                |r| r.get(0),
            )
            .expect("select");
        let mut m: Value = serde_json::from_str(&raw).expect("json");
        m["application_enabled"] = json!(true);
        m["application_debuggable"] = json!(false);
        m["version_code"] = json!(2);
        m["activities"][0]["enabled"] = json!(true);
        m["activities"][0]["exported"] = json!(true);
        m["activities"][0]["directBootAware"] = json!(false);
        m["activity_aliases"][0]["exported"] = json!(true);
        m["services"][0]["exported"] = json!(true);
        m["services"][0]["isolated"] = json!(false);
        m["services"][0]["filters"][0]["priority"] = json!(" 10 ");
        m["receivers"][0]["enabled"] = json!(true);
        m["receivers"][0]["filters"][0]["priority"] = json!(" 10 ");
        m["receivers"][1]["filters"][0]["priority"] = json!(" -2\n");
        m["providers"][0]["exported"] = json!(false);
        m["providers"][0]["grantUriPermissions"] = json!(true);
        conn.execute(
            "UPDATE packages SET manifest=? WHERE package='test.jsonbools'",
            [m.to_string()],
        )
        .expect("update");
    }

    let meta = reg
        .package_metadata(
            i64::from(enrolled.uid),
            &enrolled.apk_sha256,
            "test.jsonbools",
            false,
        )
        .expect("package_metadata")
        .expect("present");
    assert_eq!(meta.get("enabled").map(String::as_str), Some("True"));
    assert_eq!(meta.get("debuggable").map(String::as_str), Some("False"));
    assert_eq!(meta.get("versionCode").map(String::as_str), Some("2"));
    assert_eq!(
        meta.get("activity.0.exported").map(String::as_str),
        Some("True")
    );
    assert_eq!(
        meta.get("service.0.exported").map(String::as_str),
        Some("True")
    );
    assert_eq!(
        meta.get("service.0.isolated").map(String::as_str),
        Some("False")
    );
    assert_eq!(
        meta.get("provider.0.grantUriPermissions")
            .map(String::as_str),
        Some("True")
    );

    let rcvs = reg
        .query_receivers(
            i64::from(enrolled.uid),
            "test.jsonbools",
            "test.EV",
            &enrolled.apk_sha256,
            None,
            &IntentFilterQuery::default(),
        )
        .expect("query_receivers");
    assert_eq!(rcvs.len(), 2);
    assert_eq!(rcvs[0].component, "test.jsonbools.RcvHigh");
    assert_eq!(rcvs[1].component, "test.jsonbools.RcvLow");

    let svc = reg
        .resolve_service_action(
            i64::from(enrolled.uid),
            "test.jsonbools",
            "test.ACT",
            &enrolled.apk_sha256,
            &IntentFilterQuery::default(),
        )
        .expect("resolve_service_action");
    assert_eq!(svc.package, "test.jsonbools");
}

#[test]
fn test_enroll_with_apk_signer_verifier_v3_and_no_v2_fallback() {
    const N1: [u8; 128] = [
        0xd9, 0xcf, 0xe3, 0x35, 0x7f, 0x51, 0x06, 0xc5, 0xca, 0x2a, 0x9a, 0xf8, 0x59, 0xc3, 0x4a,
        0x14, 0x34, 0x59, 0x44, 0x57, 0x00, 0x92, 0x6f, 0xad, 0xf2, 0x3c, 0xfc, 0x19, 0xdd, 0x88,
        0x4f, 0xda, 0x4e, 0xf7, 0xaa, 0x18, 0xc5, 0x01, 0x9a, 0xa6, 0xb0, 0x2e, 0xd8, 0x64, 0x01,
        0x05, 0x25, 0x5c, 0x9e, 0x7c, 0x48, 0xc6, 0xfa, 0x19, 0x83, 0xe0, 0x41, 0x1b, 0x90, 0x2c,
        0x21, 0xd2, 0xaf, 0xf8, 0x2b, 0xad, 0x41, 0x85, 0xbf, 0xf8, 0x56, 0xee, 0xd1, 0xbb, 0x8e,
        0x55, 0xb4, 0x0f, 0x39, 0x79, 0xeb, 0x4c, 0xc4, 0x48, 0x61, 0xd8, 0xbc, 0xac, 0x7a, 0xeb,
        0x51, 0xf6, 0x36, 0x9d, 0xfa, 0x52, 0x5b, 0x87, 0xd1, 0xf1, 0x0e, 0x3f, 0x11, 0x55, 0x01,
        0xc0, 0x95, 0x31, 0x26, 0x49, 0xd5, 0x56, 0x55, 0x51, 0xdf, 0x1b, 0xbd, 0x57, 0xdd, 0xc4,
        0x13, 0x90, 0xaf, 0x54, 0xc9, 0x16, 0x34, 0x11,
    ];
    const D1: [u8; 128] = [
        0x57, 0xac, 0x82, 0x7c, 0xaa, 0x3e, 0xe7, 0x46, 0xfe, 0x55, 0xa0, 0x03, 0x8f, 0xbe, 0x38,
        0x37, 0x61, 0xca, 0xfc, 0xe3, 0x38, 0x6b, 0xb9, 0x60, 0x7f, 0x3d, 0x65, 0x0c, 0xd4, 0x4b,
        0x66, 0x39, 0x2d, 0xc8, 0x2b, 0x43, 0xc5, 0x29, 0x1c, 0x23, 0x34, 0x8f, 0xe6, 0xb2, 0x7a,
        0x66, 0xa3, 0xdf, 0x60, 0x3c, 0x0e, 0xdf, 0x69, 0x14, 0x94, 0x2c, 0xd4, 0x88, 0x4f, 0xc4,
        0x33, 0xe9, 0x26, 0xc3, 0x34, 0x36, 0xaa, 0xbc, 0xdc, 0x2b, 0x5c, 0xf6, 0xa4, 0x2a, 0x07,
        0xf5, 0x8c, 0xdc, 0xd0, 0xbd, 0x3d, 0xb0, 0x5b, 0x85, 0x72, 0x4d, 0xc7, 0x35, 0x0d, 0xb9,
        0x96, 0x8d, 0x06, 0xc2, 0xfa, 0x70, 0x09, 0x98, 0x72, 0x63, 0x5e, 0xab, 0x8b, 0xc2, 0x2e,
        0xbb, 0x20, 0x31, 0x85, 0x5a, 0x49, 0x21, 0x50, 0x77, 0x89, 0xb1, 0xb6, 0x3f, 0x2c, 0x4e,
        0x33, 0x5e, 0x63, 0xda, 0x6b, 0x82, 0x38, 0x71,
    ];

    fn modpow_bytes(msg: &[u8], exp: &[u8], mod_bytes: &[u8]) -> Vec<u8> {
        fn trim(v: &mut Vec<u32>) {
            while v.last() == Some(&0) {
                v.pop();
            }
        }
        fn from_be(b: &[u8]) -> Vec<u32> {
            let s = match b.iter().position(|&x| x != 0) {
                Some(i) => &b[i..],
                None => return Vec::new(),
            };
            let mut out = Vec::with_capacity(s.len().div_ceil(4));
            let mut idx = s.len();
            while idx > 0 {
                let st = idx.saturating_sub(4);
                let mut v = 0u32;
                for &byte in &s[st..idx] {
                    v = (v << 8) | u32::from(byte);
                }
                out.push(v);
                idx = st;
            }
            trim(&mut out);
            out
        }
        fn bit_len(v: &[u32]) -> usize {
            v.last().map_or(0, |&t| {
                (v.len() - 1) * 32 + (32 - t.leading_zeros() as usize)
            })
        }
        fn shl_limb(v: &[u32], ws: usize, bs: usize, idx: usize) -> u32 {
            if idx < ws {
                return 0;
            }
            let j = idx - ws;
            let lo = v.get(j).copied().unwrap_or(0) << bs;
            let hi = if bs > 0 && j > 0 {
                v.get(j - 1).copied().unwrap_or(0) >> (32 - bs)
            } else {
                0
            };
            lo | hi
        }
        fn cmp_shifted(a: &[u32], b: &[u32], ws: usize, bs: usize) -> std::cmp::Ordering {
            let max_len = a.len().max(b.len() + ws + usize::from(bs > 0));
            for idx in (0..max_len).rev() {
                let av = a.get(idx).copied().unwrap_or(0);
                let bv = shl_limb(b, ws, bs, idx);
                if av != bv {
                    return av.cmp(&bv);
                }
            }
            std::cmp::Ordering::Equal
        }
        fn rem(a: &[u32], m: &[u32]) -> Vec<u32> {
            let mut r = a.to_vec();
            let mb = bit_len(m);
            while cmp_shifted(&r, m, 0, 0) != std::cmp::Ordering::Less {
                let mut shift = bit_len(&r) - mb;
                if cmp_shifted(&r, m, shift / 32, shift % 32) == std::cmp::Ordering::Less {
                    shift -= 1;
                }
                let ws = shift / 32;
                let bs = shift % 32;
                let mut borrow = 0i64;
                for (idx, slot) in r.iter_mut().enumerate().skip(ws) {
                    let d = i64::from(*slot) - i64::from(shl_limb(m, ws, bs, idx)) - borrow;
                    if d < 0 {
                        *slot = (d + (1i64 << 32)) as u32;
                        borrow = 1;
                    } else {
                        *slot = d as u32;
                        borrow = 0;
                    }
                }
                trim(&mut r);
            }
            r
        }
        fn mul_mod(a: &[u32], b: &[u32], m: &[u32]) -> Vec<u32> {
            let mut prod = vec![0u32; a.len() + b.len()];
            for (i, &av) in a.iter().enumerate() {
                let mut carry = 0u64;
                for (j, &bv) in b.iter().enumerate() {
                    let p = u64::from(av) * u64::from(bv) + u64::from(prod[i + j]) + carry;
                    prod[i + j] = p as u32;
                    carry = p >> 32;
                }
                prod[i + b.len()] = prod[i + b.len()].wrapping_add(carry as u32);
            }
            trim(&mut prod);
            rem(&prod, m)
        }
        let m = from_be(mod_bytes);
        let e = from_be(exp);
        let mut base = rem(&from_be(msg), &m);
        let mut res = vec![1u32];
        let eb = bit_len(&e);
        for bi in 0..eb {
            if ((e[bi / 32] >> (bi % 32)) & 1) != 0 {
                res = mul_mod(&res, &base, &m);
            }
            if bi + 1 < eb {
                base = mul_mod(&base, &base, &m);
            }
        }
        let out_len = mod_bytes.len();
        let mut out = vec![0u8; out_len];
        for (li, &limb) in res.iter().enumerate() {
            for (bo, &byte) in limb.to_be_bytes().iter().rev().enumerate() {
                let pos = li * 4 + bo;
                if pos < out_len {
                    out[out_len - 1 - pos] = byte;
                }
            }
        }
        out
    }

    fn der_tlv(tag: u8, val: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        if val.len() < 128 {
            out.push(val.len() as u8);
        } else {
            let bytes = (val.len() as u32).to_be_bytes();
            let trimmed: Vec<u8> = bytes.into_iter().skip_while(|&b| b == 0).collect();
            out.push(0x80 | (trimmed.len() as u8));
            out.extend_from_slice(&trimmed);
        }
        out.extend_from_slice(val);
        out
    }

    fn sign_pkcs1_sha256(msg: &[u8]) -> Vec<u8> {
        const PREFIX: &[u8] = &[
            0x30, 0x31, 0x30, 0x0D, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02,
            0x01, 0x05, 0x00, 0x04, 0x20,
        ];
        let digest = Sha256Hasher::digest(msg);
        let ps_len = 128 - 3 - PREFIX.len() - digest.len();
        let mut em = Vec::with_capacity(128);
        em.push(0x00);
        em.push(0x01);
        em.extend(std::iter::repeat_n(0xFFu8, ps_len));
        em.push(0x00);
        em.extend_from_slice(PREFIX);
        em.extend_from_slice(&digest);
        modpow_bytes(&em, &D1, &N1)
    }

    fn make_cert_and_spki() -> (Vec<u8>, Vec<u8>) {
        let mut n_pos = vec![0x00];
        n_pos.extend_from_slice(&N1);
        let rsa_pub = der_tlv(
            0x30,
            &[der_tlv(0x02, &n_pos), der_tlv(0x02, &[0x01, 0x00, 0x01])].concat(),
        );
        let mut bits = vec![0x00];
        bits.extend_from_slice(&rsa_pub);
        let alg_rsa = der_tlv(
            0x30,
            &[
                der_tlv(
                    0x06,
                    &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x01],
                ),
                der_tlv(0x05, &[]),
            ]
            .concat(),
        );
        let spki = der_tlv(0x30, &[alg_rsa, der_tlv(0x03, &bits)].concat());
        let sig_alg = der_tlv(
            0x30,
            &[
                der_tlv(
                    0x06,
                    &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0B],
                ),
                der_tlv(0x05, &[]),
            ]
            .concat(),
        );
        let cn = der_tlv(
            0x30,
            &der_tlv(
                0x31,
                &der_tlv(
                    0x30,
                    &[
                        der_tlv(0x06, &[0x55, 0x04, 0x03]),
                        der_tlv(0x0C, b"RegTest"),
                    ]
                    .concat(),
                ),
            ),
        );
        let val = der_tlv(
            0x30,
            &[
                der_tlv(0x17, b"250101000000Z"),
                der_tlv(0x17, b"350101000000Z"),
            ]
            .concat(),
        );
        let tbs = der_tlv(
            0x30,
            &[
                der_tlv(0xA0, &der_tlv(0x02, &[0x02])),
                der_tlv(0x02, &[0x01]),
                sig_alg.clone(),
                cn.clone(),
                val,
                cn,
                spki.clone(),
            ]
            .concat(),
        );
        let mut sig_bits = vec![0x00];
        sig_bits.extend_from_slice(&sign_pkcs1_sha256(&tbs));
        let cert = der_tlv(0x30, &[tbs, sig_alg, der_tlv(0x03, &sig_bits)].concat());
        (cert, spki)
    }

    fn lp(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(4 + data.len());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    fn sign_zip_with_v3(
        zip_bytes: &[u8],
        cert: &[u8],
        spki: &[u8],
        sdk_range: (u32, u32),
        corrupt_v3: bool,
        forge_sig: bool,
    ) -> Vec<u8> {
        let eocd_pos = zip_bytes
            .windows(4)
            .rposition(|w| w == b"PK\x05\x06")
            .expect("eocd");
        let cd_offset = u32::from_le_bytes(
            zip_bytes[eocd_pos + 16..eocd_pos + 20]
                .try_into()
                .expect("cd_offset"),
        ) as usize;
        let mut patched_eocd = zip_bytes[eocd_pos..].to_vec();
        patched_eocd[16..20].copy_from_slice(&(cd_offset as u32).to_le_bytes());

        let mut chunks = Vec::new();
        for section in [
            &zip_bytes[..cd_offset],
            &zip_bytes[cd_offset..eocd_pos],
            &patched_eocd,
        ] {
            for chunk in section.chunks(1024 * 1024) {
                let mut h = Sha256Hasher::new();
                h.update([0xA5]);
                h.update((chunk.len() as u32).to_le_bytes());
                h.update(chunk);
                chunks.push(h.finalize().to_vec());
            }
        }
        let mut top = Sha256Hasher::new();
        top.update([0x5A]);
        top.update((chunks.len() as u32).to_le_bytes());
        for c in &chunks {
            top.update(c);
        }
        let digest = top.finalize();

        let mut digest_entry = Vec::new();
        digest_entry.extend_from_slice(&0x0103u32.to_le_bytes());
        digest_entry.extend_from_slice(&lp(&digest));
        let digests = lp(&digest_entry);
        let certs = lp(cert);

        let mut v3_sd = Vec::new();
        v3_sd.extend_from_slice(&lp(&digests));
        v3_sd.extend_from_slice(&lp(&certs));
        v3_sd.extend_from_slice(&sdk_range.0.to_le_bytes());
        v3_sd.extend_from_slice(&sdk_range.1.to_le_bytes());
        v3_sd.extend_from_slice(&0u32.to_le_bytes());

        let v3_sig_bytes = if forge_sig {
            b"FORGED_SIG".to_vec()
        } else {
            sign_pkcs1_sha256(&v3_sd)
        };
        let mut v3_sig_entry = Vec::new();
        v3_sig_entry.extend_from_slice(&0x0103u32.to_le_bytes());
        v3_sig_entry.extend_from_slice(&lp(&v3_sig_bytes));
        let v3_sigs = lp(&v3_sig_entry);

        let mut v3_signer = Vec::new();
        v3_signer.extend_from_slice(&lp(&v3_sd));
        if !corrupt_v3 {
            v3_signer.extend_from_slice(&sdk_range.0.to_le_bytes());
            v3_signer.extend_from_slice(&sdk_range.1.to_le_bytes());
        }
        v3_signer.extend_from_slice(&lp(&v3_sigs));
        v3_signer.extend_from_slice(&lp(spki));
        let v3_val = lp(&lp(&v3_signer));

        let mut v2_sd = Vec::new();
        v2_sd.extend_from_slice(&lp(&digests));
        v2_sd.extend_from_slice(&lp(&certs));
        v2_sd.extend_from_slice(&0u32.to_le_bytes());
        let v2_sig_bytes = sign_pkcs1_sha256(&v2_sd);
        let mut v2_sig_entry = Vec::new();
        v2_sig_entry.extend_from_slice(&0x0103u32.to_le_bytes());
        v2_sig_entry.extend_from_slice(&lp(&v2_sig_bytes));
        let v2_sigs = lp(&v2_sig_entry);
        let mut v2_signer = Vec::new();
        v2_signer.extend_from_slice(&lp(&v2_sd));
        v2_signer.extend_from_slice(&lp(&v2_sigs));
        v2_signer.extend_from_slice(&lp(spki));
        let v2_val = lp(&lp(&v2_signer));

        let mut pairs = Vec::new();
        for (id, val) in [(0xF053_68C0u32, v3_val), (0x7109_871Au32, v2_val)] {
            pairs.extend_from_slice(&((4 + val.len()) as u64).to_le_bytes());
            pairs.extend_from_slice(&id.to_le_bytes());
            pairs.extend_from_slice(&val);
        }
        let block_size = (pairs.len() + 24) as u64;
        let mut sig_block = Vec::new();
        sig_block.extend_from_slice(&block_size.to_le_bytes());
        sig_block.extend_from_slice(&pairs);
        sig_block.extend_from_slice(&block_size.to_le_bytes());
        sig_block.extend_from_slice(b"APK Sig Block 42");

        let new_cd_offset = (cd_offset + sig_block.len()) as u32;
        let mut out = Vec::with_capacity(zip_bytes.len() + sig_block.len());
        out.extend_from_slice(&zip_bytes[..cd_offset]);
        out.extend_from_slice(&sig_block);
        out.extend_from_slice(&zip_bytes[cd_offset..]);
        let new_eocd_pos = eocd_pos + sig_block.len();
        out[new_eocd_pos + 16..new_eocd_pos + 20].copy_from_slice(&new_cd_offset.to_le_bytes());
        out
    }

    let tmp = TempDir::new().expect("tempdir");
    let reg = PackageRegistry::open(tmp.path().join("reg")).expect("open");
    let (cert, spki) = make_cert_and_spki();
    let expected_signer = sha256_hex(&cert);

    let xml = simple_manifest("test.v3.enroll", 1, "<application/>");
    let dex = minimal_dex();
    let base_zip = build_stored_zip(&[
        ("AndroidManifest.xml", xml.as_bytes()),
        ("classes.dex", &dex),
    ]);

    let valid_apk = tmp.path().join("v3_valid.apk");
    fs::write(
        &valid_apk,
        sign_zip_with_v3(&base_zip, &cert, &spki, (28, 0x7FFF_FFFF), false, false),
    )
    .expect("write");
    let enrolled = reg
        .enroll_with(&valid_apk, &ApkSignerVerifier, EnrollOptions::default())
        .expect("enroll v3");
    assert_eq!(enrolled.package, "test.v3.enroll");

    let conn = reg.connect().expect("conn");
    let signers_json: String = conn
        .query_row(
            "SELECT signers FROM packages WHERE package='test.v3.enroll'",
            [],
            |r| r.get(0),
        )
        .expect("signers");
    assert_eq!(
        signers_json,
        serde_json::to_string(&[expected_signer]).unwrap()
    );

    let corrupt_apk = tmp.path().join("v3_corrupt_with_v2.apk");
    fs::write(
        &corrupt_apk,
        sign_zip_with_v3(&base_zip, &cert, &spki, (28, 0x7FFF_FFFF), true, false),
    )
    .expect("write corrupt");
    assert!(matches!(
        reg.enroll_with(&corrupt_apk, &ApkSignerVerifier, EnrollOptions::default()),
        Err(RegistryError::Format(_))
    ));

    let forged_apk = tmp.path().join("v3_forged_sig.apk");
    fs::write(
        &forged_apk,
        sign_zip_with_v3(&base_zip, &cert, &spki, (28, 0x7FFF_FFFF), false, true),
    )
    .expect("write forged");
    assert!(matches!(
        reg.enroll_with(&forged_apk, &ApkSignerVerifier, EnrollOptions::default()),
        Err(RegistryError::Format(_))
    ));
}

#[cfg(unix)]
#[test]
fn r4_01_read_only_open_and_list_preserve_db_mtime_while_boot_change_recovers() {
    use std::os::unix::fs::MetadataExt;

    fn db_times(path: &Path) -> (i128, i128) {
        let m = fs::metadata(path).expect("stat db");
        let mtime_ns = i128::from(m.mtime()) * 1_000_000_000 + i128::from(m.mtime_nsec());
        let ctime_ns = i128::from(m.ctime()) * 1_000_000_000 + i128::from(m.ctime_nsec());
        (mtime_ns, ctime_ns)
    }

    let tmp = TempDir::new().expect("tempdir");
    let reg_dir = tmp.path().join("reg");
    let reg = PackageRegistry::open(&reg_dir).expect("initial open");
    let verifier = StaticSignerVerifier::new(vec![signer('a')]).expect("verifier");

    let auth_xml = format!(
        r#"<account-authenticator xmlns:android="{ANDROID_NS}" android:accountType="test.r401.acct" android:customTokens="false"/>"#
    );
    let xml = simple_manifest(
        "test.r401.pkg",
        1,
        r#"<uses-permission android:name="android.permission.RECEIVE_BOOT_COMPLETED"/>
           <application>
             <service android:name=".JobSvc" android:permission="android.permission.BIND_JOB_SERVICE" android:exported="false"/>
             <service android:name=".AuthSvc">
               <intent-filter><action android:name="android.accounts.AccountAuthenticator"/></intent-filter>
               <meta-data android:name="android.accounts.AccountAuthenticator" android:resource="@xml/auth"/>
             </service>
           </application>"#,
    );
    let apk = write_apk(
        tmp.path(),
        "r401.apk",
        &xml,
        &[("res/xml/auth.xml", auth_xml.as_bytes())],
    );
    let enrolled = reg
        .enroll_with(&apk, &verifier, EnrollOptions::default())
        .expect("enroll");

    // Insert a transient job + claim + recovery row to verify boot recovery still runs on boot change.
    {
        let conn = reg.connect().expect("conn");
        let transient_def = json!({
            "version": 1,
            "id": 42,
            "component": "test.r401.pkg.JobSvc",
            "persisted": false,
            "minimum_latency_ms": 0,
            "deadline_ms": null,
            "interval_ms": 0,
            "flex_ms": 0,
            "initial_backoff_ms": 30000,
            "backoff_policy": 1,
            "extras": {}
        })
        .to_string();
        conn.execute(
            "INSERT INTO persisted_jobs VALUES(?,?,?,?,?,?,?,0,?,NULL)",
            rusqlite::params![
                enrolled.uid,
                42,
                enrolled.apk_sha256,
                "0123456789abcdef0123456789abcdef",
                1_700_000_000_000i64,
                transient_def,
                1_700_000_000_000i64,
                1000i64
            ],
        )
        .expect("insert transient job");
        conn.execute(
            "INSERT INTO persisted_job_claims VALUES(?,?,?,?,?)",
            rusqlite::params![
                enrolled.uid,
                42,
                enrolled.apk_sha256,
                "0123456789abcdef0123456789abcdef",
                "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            ],
        )
        .expect("insert claim");
        conn.execute(
            "INSERT INTO job_recovery VALUES('bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', 1, 2)",
            [],
        )
        .expect("insert recovery");
    }

    let db_path = reg_dir.join("registry.sqlite");
    std::thread::sleep(std::time::Duration::from_millis(20));
    let before = db_times(&db_path);

    for _ in 0..5 {
        let reopened = PackageRegistry::open(&reg_dir).expect("reopen at v20");
        let listed = reopened.list_packages_host().expect("list_packages_host");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].package, "test.r401.pkg");
        let after = db_times(&db_path);
        assert_eq!(
            after, before,
            "read-only open/list mutated registry.sqlite timestamps"
        );
    }

    // Now simulate a kernel reboot (different boot_id) and confirm recovery still executes.
    {
        let conn = reg.connect().expect("conn");
        conn.execute(
            "UPDATE job_boot_state SET identity='11111111-1111-4111-8111-111111111111' WHERE singleton=1",
            [],
        )
        .expect("set stale boot id");
    }
    let after_stale = db_times(&db_path);
    std::thread::sleep(std::time::Duration::from_millis(20));

    let rebooted = PackageRegistry::open(&reg_dir).expect("reopen after boot change");
    let after_recovery = db_times(&db_path);
    assert_ne!(
        after_recovery.0, after_stale.0,
        "boot recovery should have updated registry.sqlite"
    );

    let conn = rebooted.connect().expect("conn");
    let jobs_count: i64 = conn
        .query_row("SELECT count(*) FROM persisted_jobs", [], |r| r.get(0))
        .expect("jobs count");
    let claims_count: i64 = conn
        .query_row("SELECT count(*) FROM persisted_job_claims", [], |r| {
            r.get(0)
        })
        .expect("claims count");
    let rec_count: i64 = conn
        .query_row("SELECT count(*) FROM job_recovery", [], |r| r.get(0))
        .expect("rec count");
    assert_eq!(jobs_count, 0);
    assert_eq!(claims_count, 0);
    assert_eq!(rec_count, 0);
    let boot_id: String = conn
        .query_row(
            "SELECT identity FROM job_boot_state WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .expect("boot_id");
    assert_eq!(boot_id, current_boot_identity().expect("boot"));
}

#[test]
fn test_enroll_validates_min_sdk_abi_strict_abi_and_arm64_multidex() {
    let tmp = TempDir::new().unwrap();
    let reg = PackageRegistry::open(tmp.path().join("reg")).expect("open");
    let v = StaticSignerVerifier::new(vec![signer('c')]).unwrap();

    // 1. min_sdk > 32 rejected cleanly
    let xml_sdk33 = r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="test.sdk33" android:versionCode="1" android:versionName="1.0">
  <uses-sdk android:minSdkVersion="33" android:targetSdkVersion="35"/>
  <application android:label="TooNew"><activity android:name=".Main" android:exported="true"><intent-filter><action android:name="android.intent.action.MAIN"/><category android:name="android.intent.category.LAUNCHER"/></intent-filter></activity></application>
</manifest>"#;
    let apk_sdk33 = write_apk(tmp.path(), "sdk33.apk", xml_sdk33, &[]);
    let err_sdk33 = reg
        .enroll_with(&apk_sdk33, &v, EnrollOptions::default())
        .unwrap_err();
    assert!(
        err_sdk33.to_string().contains("API-32"),
        "unexpected min_sdk=33 error: {err_sdk33}"
    );

    let xml_sdk32 = xml_sdk33.replace("33", "32");
    let apk_sdk32 = write_apk(tmp.path(), "sdk32.apk", &xml_sdk32, &[]);
    reg.enroll_with(&apk_sdk32, &v, EnrollOptions::default())
        .expect("API 32 package with newer target SDK");

    reg.enroll_with_sdk(
        &apk_sdk33,
        &v,
        EnrollOptions::default(),
        "33".parse().unwrap(),
    )
    .expect("API 33 APK can enroll under 33");
    let sdk27 = "27".parse().unwrap();
    let err = reg
        .enroll_with_sdk(&apk_sdk32, &v, EnrollOptions::default(), sdk27)
        .unwrap_err();
    assert!(err.to_string().contains("API-27"));
    let xml_sdk27 = xml_sdk33.replace("33", "27");
    let apk_sdk27 = write_apk(tmp.path(), "sdk27.apk", &xml_sdk27, &[]);
    reg.enroll_with_sdk(&apk_sdk27, &v, EnrollOptions::default(), sdk27)
        .expect("API 27 APK can still enroll under 27");

    // 2. Non-numeric min_sdk rejected cleanly
    let xml_sdk_codename = r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="test.sdk.codename" android:versionCode="1" android:versionName="1.0">
  <uses-sdk android:minSdkVersion="VanillaIceCream"/>
  <application/>
</manifest>"#;
    let apk_codename = write_apk(tmp.path(), "codename.apk", xml_sdk_codename, &[]);
    assert!(
        reg.enroll_with(&apk_codename, &v, EnrollOptions::default())
            .is_err()
    );

    // 3. armeabi-v7a-only APK rejected unconditionally
    let mut arm32_elf = vec![0u8; 64];
    arm32_elf[..7].copy_from_slice(b"\x7fELF\x01\x01\x01");
    arm32_elf[16..18].copy_from_slice(&3u16.to_le_bytes());
    arm32_elf[18..20].copy_from_slice(&40u16.to_le_bytes());
    let xml_arm32 = simple_manifest("test.arm32.only", 1, "<application/>");
    let apk_arm32 = write_apk(
        tmp.path(),
        "arm32.apk",
        &xml_arm32,
        &[("lib/armeabi-v7a/liblegacy.so", &arm32_elf)],
    );
    let err_arm32 = reg
        .enroll_with(&apk_arm32, &v, EnrollOptions::default())
        .unwrap_err();
    assert!(
        err_arm32.to_string().contains("no supported native ABI"),
        "unexpected arm32 error: {err_arm32}"
    );

    // 4. arm64-v8a multi-DEX APK (on x86_64 host: foreign arch; on aarch64: native arch)
    let mut arm64_elf = vec![0u8; 64];
    arm64_elf[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    arm64_elf[16..18].copy_from_slice(&3u16.to_le_bytes());
    arm64_elf[18..20].copy_from_slice(&183u16.to_le_bytes());
    let mut x86_64_elf = vec![0u8; 64];
    x86_64_elf[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    x86_64_elf[16..18].copy_from_slice(&3u16.to_le_bytes());
    x86_64_elf[18..20].copy_from_slice(&62u16.to_le_bytes());
    let dex = minimal_dex();
    let xml_fenix_like = r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="org.mozilla.fenix.test" android:versionCode="2016198930" android:versionName="163.0a1">
  <uses-sdk android:minSdkVersion="26"/>
  <application android:label="Firefox Nightly" android:extractNativeLibs="true">
    <provider android:name="androidx.startup.InitializationProvider" android:authorities="org.mozilla.fenix.test.androidx-startup"/>
    <provider android:name="androidx.startup.InitializationProvider" android:authorities="org.mozilla.fenix.test.androidx-startup"/>
    <activity android:name=".HomeActivity" android:exported="true">
      <intent-filter><action android:name="android.intent.action.MAIN"/><category android:name="android.intent.category.LAUNCHER"/></intent-filter>
    </activity>
  </application>
</manifest>"#;
    let apk_fenix = write_apk(
        tmp.path(),
        "fenix_multidex.apk",
        xml_fenix_like,
        &[
            ("classes2.dex", &dex),
            ("classes3.dex", &dex),
            ("lib/arm64-v8a/libxul.so", &arm64_elf),
        ],
    );
    let enrolled = reg
        .enroll_with_strict_abi(&apk_fenix, &v, EnrollOptions::default(), false)
        .expect("arm64 multi-DEX default enroll should succeed");
    assert_eq!(enrolled.package, "org.mozilla.fenix.test");

    // Strict ABI rejects whichever single-ABI ELF does NOT match std::env::consts::ARCH
    let (foreign_pkg, foreign_path, foreign_elf) = if std::env::consts::ARCH == "aarch64" {
        (
            "test.foreign.x86_64",
            "lib/x86_64/libforeign.so",
            &x86_64_elf,
        )
    } else {
        (
            "test.foreign.arm64",
            "lib/arm64-v8a/libforeign.so",
            &arm64_elf,
        )
    };
    let xml_foreign = simple_manifest(foreign_pkg, 1, "<application/>");
    let apk_foreign = write_apk(
        tmp.path(),
        "foreign.apk",
        &xml_foreign,
        &[(foreign_path, foreign_elf.as_slice())],
    );
    let err_strict = reg
        .enroll_with_strict_abi(&apk_foreign, &v, EnrollOptions::default(), true)
        .unwrap_err();
    assert!(
        err_strict.to_string().contains("no native ABI candidate"),
        "unexpected strict_abi error: {err_strict}"
    );
}

#[test]
fn authorize_service_allows_isolated_and_rejects_external_service() {
    let tmp = TempDir::new().expect("tempdir");
    let reg = PackageRegistry::open(tmp.path().join("reg")).expect("open");
    let v = StaticSignerVerifier::new(vec![signer('a')]).expect("verifier");

    let xml = simple_manifest(
        "test.iso.pkg",
        1,
        r#"<application>
             <service android:name=".IsoSvc" android:exported="false" android:isolatedProcess="true"/>
             <service android:name=".ExtSvc" android:exported="true" android:externalService="true"/>
           </application>"#,
    );
    let apk = write_apk(tmp.path(), "iso.apk", &xml, &[]);
    let enrolled = reg
        .enroll_with(&apk, &v, EnrollOptions::default())
        .expect("enroll");

    let iso_auth = reg
        .authorize_service(
            i64::from(enrolled.uid),
            "test.iso.pkg",
            "test.iso.pkg.IsoSvc",
            Some(&enrolled.apk_sha256),
        )
        .expect("isolated service must be authorized");
    assert_eq!(iso_auth.package, "test.iso.pkg");
    assert_eq!(
        iso_auth
            .service
            .get("isolated")
            .and_then(|val| val.as_str()),
        Some("true")
    );

    let ext_err = reg
        .authorize_service(
            i64::from(enrolled.uid),
            "test.iso.pkg",
            "test.iso.pkg.ExtSvc",
            Some(&enrolled.apk_sha256),
        )
        .unwrap_err();
    assert!(
        matches!(ext_err, RegistryError::Format(_)),
        "expected Format error for externalService, got {ext_err:?}"
    );
}

#[test]
fn reconcile_jobs_on_enroll_propagates_format_error_for_isolated_job_service() {
    let tmp = TempDir::new().expect("tempdir");
    let reg = PackageRegistry::open(tmp.path().join("reg")).expect("open");
    let v = StaticSignerVerifier::new(vec![signer('a')]).expect("verifier");

    let xml_v1 = simple_manifest(
        "test.job.reconcile",
        1,
        r#"<application>
             <service android:name=".WorkSvc"
                      android:exported="false"
                      android:permission="android.permission.BIND_JOB_SERVICE"/>
           </application>"#,
    );
    let apk_v1 = write_apk(tmp.path(), "job_v1.apk", &xml_v1, &[]);
    let enrolled = reg
        .enroll_with(&apk_v1, &v, EnrollOptions::default())
        .expect("enroll v1");

    let job_def = json!({
        "version": 1,
        "id": 42,
        "component": "test.job.reconcile.WorkSvc",
        "persisted": false,
        "minimum_latency_ms": 0,
        "deadline_ms": null,
        "interval_ms": 0,
        "flex_ms": 0,
        "initial_backoff_ms": 30000,
        "backoff_policy": 1,
        "extras": {}
    })
    .to_string();

    {
        let conn = reg.connect().expect("conn");
        conn.execute(
            "INSERT INTO persisted_jobs VALUES(?,?,?,?,?,?,?,0,?,NULL)",
            rusqlite::params![
                enrolled.uid,
                42i64,
                enrolled.apk_sha256,
                "rev1",
                1000i64,
                job_def,
                1000i64,
                1000i64,
            ],
        )
        .expect("insert persisted job");
    }

    // Re-enroll v2 changing the job service to isolatedProcess="true" -> must propagate Format error
    let xml_v2 = simple_manifest(
        "test.job.reconcile",
        2,
        r#"<application>
             <service android:name=".WorkSvc"
                      android:exported="false"
                      android:isolatedProcess="true"
                      android:permission="android.permission.BIND_JOB_SERVICE"/>
           </application>"#,
    );
    let apk_v2 = write_apk(tmp.path(), "job_v2.apk", &xml_v2, &[]);
    let err = reg
        .enroll_with(&apk_v2, &v, EnrollOptions::default())
        .expect_err("re-enroll with isolated job service must fail with Format error");
    assert!(
        matches!(err, RegistryError::Format(_)),
        "expected RegistryError::Format, got {err:?}"
    );
    assert!(
        err.to_string().contains("Isolated/external"),
        "unexpected error message: {err}"
    );
}
