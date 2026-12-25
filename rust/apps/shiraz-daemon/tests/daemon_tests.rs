// SPDX-License-Identifier: GPL-3.0-only
//! Unit and integration tests for `shiraz-daemon`.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_aot::BOOT_JARS;
use shiraz_daemon::apps::{
    LabelCache, install_app_with_verifier, list_installed_apps, uninstall_app,
};
use shiraz_daemon::optimizer::{OptimizePassContext, run_optimization_pass};
use shiraz_daemon::status::{DaemonConfig, write_disabled_status_if_owner};
use shiraz_daemon::{ShirazDaemon, resolve_wayland_display};
use shiraz_registry::{PackageRegistry, StaticSignerVerifier};
use shiraz_types::Sha256;
use shiraz_wire::daemon_ipc::{DaemonState, DaemonStatus};
use tempfile::TempDir;

#[path = "../../../tests/fixtures/framework.rs"]
mod framework;

fn test_env(root: &Path) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    let home = root.join("home");
    let cfg = root.join("xdg-config");
    let data = root.join("xdg-data");
    let cache = root.join("xdg-cache");
    let rt = root.join("xdg-runtime");
    for d in [&home, &cfg, &data, &cache, &rt] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    env.insert("HOME".to_owned(), home.to_string_lossy().into_owned());
    env.insert(
        "XDG_CONFIG_HOME".to_owned(),
        cfg.to_string_lossy().into_owned(),
    );
    env.insert(
        "XDG_DATA_HOME".to_owned(),
        data.to_string_lossy().into_owned(),
    );
    env.insert(
        "XDG_CACHE_HOME".to_owned(),
        cache.to_string_lossy().into_owned(),
    );
    env.insert(
        "XDG_RUNTIME_DIR".to_owned(),
        rt.to_string_lossy().into_owned(),
    );
    env.insert("WAYLAND_DISPLAY".to_owned(), String::new());
    env.insert("PATH".to_owned(), String::new());
    env
}

fn minimal_dex() -> Vec<u8> {
    let mut dex = vec![0u8; 112];
    dex[..8].copy_from_slice(b"dex\n035\0");
    let len = dex.len() as u32;
    dex[32..36].copy_from_slice(&len.to_le_bytes());
    let header_size = 112u32;
    dex[36..40].copy_from_slice(&header_size.to_le_bytes());
    let endian = 0x1234_5678u32;
    dex[40..44].copy_from_slice(&endian.to_le_bytes());
    dex
}

fn build_test_apk(path: &Path, package: &str, label: Option<&str>, launcher: bool) {
    let file = std::fs::File::create(path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default();

    let label_attr = match label {
        Some(l) => format!(" android:label=\"{l}\""),
        None => String::new(),
    };
    let launcher_xml = if launcher {
        "<activity android:name=\".MainActivity\" android:exported=\"true\">\
         <intent-filter>\
         <action android:name=\"android.intent.action.MAIN\"/>\
         <category android:name=\"android.intent.category.LAUNCHER\"/>\
         </intent-filter>\
         </activity>"
    } else {
        "<service android:name=\".BgService\" android:exported=\"false\"/>"
    };
    let manifest = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
        <manifest xmlns:android=\"http://schemas.android.com/apk/res/android\" \
        package=\"{package}\" android:versionCode=\"1\" android:versionName=\"1.2.3\">\
        <uses-sdk android:minSdkVersion=\"24\" android:targetSdkVersion=\"33\"/>\
        <application{label_attr}>{launcher_xml}</application>\
        </manifest>"
    );

    zip.start_file("AndroidManifest.xml", opts).unwrap();
    zip.write_all(manifest.as_bytes()).unwrap();
    zip.start_file("classes.dex", opts).unwrap();
    zip.write_all(&minimal_dex()).unwrap();
    zip.finish().unwrap();
}

fn ipc_roundtrip(sock: &Path, payload: &str) -> serde_json::Value {
    let mut stream = UnixStream::connect(sock).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(payload.as_bytes()).unwrap();
    stream.write_all(b"\n").unwrap();
    stream.flush().unwrap();
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

#[test]
fn daemon_config_clamps_dimensions_and_rejects_non_finite_scale() {
    let cfg = DaemonConfig {
        width: 10,
        height: 99999,
        scale: 1.5,
        ..DaemonConfig::default()
    }
    .normalized()
    .unwrap();
    assert_eq!(cfg.width, 120);
    assert_eq!(cfg.height, 8192);

    let bad = DaemonConfig {
        scale: f64::NAN,
        ..DaemonConfig::default()
    }
    .normalized();
    assert!(bad.is_err());
}

#[test]
fn resolve_wayland_display_picks_newest_socket_ignoring_lock() {
    let tmp = TempDir::new().unwrap();
    let env = test_env(tmp.path());
    let rt = PathBuf::from(&env["XDG_RUNTIME_DIR"]);

    let _s0 = UnixListener::bind(rt.join("wayland-0")).unwrap();
    std::thread::sleep(Duration::from_millis(25));
    let _s1 = UnixListener::bind(rt.join("wayland-1")).unwrap();
    std::thread::sleep(Duration::from_millis(25));
    std::fs::write(rt.join("wayland-2.lock"), b"").unwrap();
    std::fs::write(rt.join("wayland-9"), b"regular-file-not-socket").unwrap();

    let picked = resolve_wayland_display(None, "", &env);
    assert_eq!(picked, "wayland-1");

    // Requested explicit socket wins if valid.
    assert_eq!(
        resolve_wayland_display(Some("wayland-0"), "", &env),
        "wayland-0"
    );
}

#[test]
fn label_cache_roundtrip_and_symlink_safety() {
    let tmp = TempDir::new().unwrap();
    let env = test_env(tmp.path());

    let mut c1 = LabelCache::default();
    c1.insert("org.demo.app".into(), "a".repeat(64), "Demo App".into());
    c1.save_disk(&env);

    let path = LabelCache::cache_path(&env).unwrap();
    assert!(path.is_file());
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );

    let mut c2 = LabelCache::default();
    c2.load_disk(&env);
    assert_eq!(c2.get("org.demo.app", &"a".repeat(64)), Some("Demo App"));
}

#[test]
fn list_installed_apps_never_creates_db_and_sorts_filters() {
    let tmp = TempDir::new().unwrap();
    let env = test_env(tmp.path());
    let missing_reg = tmp.path().join("nonexistent-reg");
    let aot_root = tmp.path().join("aot");
    let host = tmp.path().join("host");
    let mut cache = LabelCache::default();

    let empty = list_installed_apps(
        &missing_reg,
        &aot_root,
        tmp.path(),
        &host,
        &[],
        &mut cache,
        &env,
    );
    assert!(empty.is_empty());
    assert!(!missing_reg.exists());

    let reg_dir = tmp.path().join("reg");
    let reg = PackageRegistry::open(&reg_dir).unwrap();
    let verifier =
        StaticSignerVerifier::new(vec![Sha256::parse(&"1".repeat(64)).unwrap()]).unwrap();

    let apk_z = tmp.path().join("z.apk");
    let apk_a = tmp.path().join("a.apk");
    let apk_svc = tmp.path().join("svc.apk");
    let apk_at = tmp.path().join("at.apk");

    build_test_apk(&apk_z, "org.z.app", Some("Zebra"), true);
    build_test_apk(&apk_a, "org.a.app", Some("alpha"), true);
    build_test_apk(&apk_svc, "org.svc.app", Some("Headless"), false);
    build_test_apk(&apk_at, "org.at.app", Some("@0x7f010000"), true);

    for p in [&apk_z, &apk_a, &apk_svc, &apk_at] {
        reg.enroll_with(p, &verifier, Default::default()).unwrap();
    }

    let running = vec!["org.a.app".to_owned()];
    let listed = list_installed_apps(
        &reg_dir,
        &aot_root,
        tmp.path(),
        &host,
        &running,
        &mut cache,
        &env,
    );
    let pkgs: Vec<&str> = listed.iter().map(|s| s.package.as_str()).collect();
    // Sorted case-insensitively by label: "alpha", "org.at.app" (fallback), "Zebra"; service-only excluded.
    assert_eq!(pkgs, vec!["org.a.app", "org.at.app", "org.z.app"]);
    assert!(listed[0].running);
    assert!(!listed[1].running);
    assert_eq!(listed[1].label, "org.at.app");
}

#[test]
fn install_and_uninstall_app_lifecycle() {
    let tmp = TempDir::new().unwrap();
    let env = test_env(tmp.path());
    let reg_dir = tmp.path().join("reg");
    let aot_root = tmp.path().join("aot");
    let host = tmp.path().join("host");
    let apk = tmp.path().join("demo.apk");
    build_test_apk(&apk, "org.demo.install", Some("Demo Install"), true);

    let mut hasher = Sha256Hasher::new();
    hasher.update(b"test-signer");
    let signer_hex: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let verifier = StaticSignerVerifier::new(vec![Sha256::parse(&signer_hex).unwrap()]).unwrap();

    let receipt = install_app_with_verifier(
        &apk,
        &reg_dir,
        &aot_root,
        tmp.path(),
        &host,
        false,
        &env,
        &verifier,
    )
    .unwrap();
    assert_eq!(receipt.package, "org.demo.install");
    assert_eq!(receipt.label, "Demo Install");
    assert!(Path::new(&receipt.desktop_file).is_file());
    assert!(Path::new(&receipt.icon_file).is_file());

    let uninst = uninstall_app("org.demo.install", &reg_dir, &env, None).unwrap();
    assert!(uninst.retired);
    assert!(!Path::new(&receipt.desktop_file).exists());
    assert!(!Path::new(&receipt.icon_file).exists());
}

#[test]
fn install_app_honors_strict_abi_from_env() {
    let tmp = TempDir::new().unwrap();
    let mut env = test_env(tmp.path());
    let reg_dir = tmp.path().join("reg");
    let aot_root = tmp.path().join("aot");
    let host = tmp.path().join("host");
    let apk = tmp.path().join("foreign.apk");

    let (abi_path, elf_machine): (&str, u16) = if std::env::consts::ARCH == "aarch64" {
        ("lib/x86_64/libforeign.so", 62)
    } else {
        ("lib/arm64-v8a/libforeign.so", 183)
    };
    let mut foreign_elf = vec![0u8; 64];
    foreign_elf[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
    foreign_elf[16..18].copy_from_slice(&3u16.to_le_bytes());
    foreign_elf[18..20].copy_from_slice(&elf_machine.to_le_bytes());

    {
        let file = std::fs::File::create(&apk).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        let manifest = r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="org.foreign.strict" android:versionCode="1" android:versionName="1.0">
  <uses-sdk android:minSdkVersion="24" android:targetSdkVersion="33"/>
  <application android:label="ForeignStrict">
    <activity android:name=".MainActivity" android:exported="true">
      <intent-filter><action android:name="android.intent.action.MAIN"/><category android:name="android.intent.category.LAUNCHER"/></intent-filter>
    </activity>
  </application>
</manifest>"#;
        zip.start_file("AndroidManifest.xml", opts).unwrap();
        zip.write_all(manifest.as_bytes()).unwrap();
        zip.start_file("classes.dex", opts).unwrap();
        zip.write_all(&minimal_dex()).unwrap();
        zip.start_file(abi_path, opts).unwrap();
        zip.write_all(&foreign_elf).unwrap();
        zip.finish().unwrap();
    }

    let verifier =
        StaticSignerVerifier::new(vec![Sha256::parse(&"1".repeat(64)).unwrap()]).unwrap();

    // 1. SHIRAZ_STRICT_ABI=1 in env rejects foreign-only ABI APK.
    env.insert("SHIRAZ_STRICT_ABI".to_owned(), "1".to_owned());
    let err = install_app_with_verifier(
        &apk,
        &reg_dir,
        &aot_root,
        tmp.path(),
        &host,
        false,
        &env,
        &verifier,
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("no native ABI candidate"),
        "expected strict ABI error, got: {err}"
    );

    // 2. Without SHIRAZ_STRICT_ABI, foreign supported ABI APK installs cleanly.
    env.remove("SHIRAZ_STRICT_ABI");
    let receipt = install_app_with_verifier(
        &apk,
        &reg_dir,
        &aot_root,
        tmp.path(),
        &host,
        false,
        &env,
        &verifier,
    )
    .unwrap();
    assert_eq!(receipt.package, "org.foreign.strict");
}

#[tokio::test]
async fn live_daemon_ipc_and_pid_inode_guarded_shutdown() {
    let tmp = TempDir::new().unwrap();
    let env = test_env(tmp.path());
    let reg_dir = tmp.path().join("reg");

    let cfg = DaemonConfig {
        registry_dir: Some(reg_dir.clone()),
        prewarm_memory: false,
        aot_enabled: false,
        sandbox: true,
        width: 400,
        height: 765,
        scale: 1.0,
        shiraz_root: Some(tmp.path().to_path_buf()),
        host_dir: Some(tmp.path().join("host")),
        env: env.clone(),
    };

    let daemon = ShirazDaemon::new(cfg, tokio::runtime::Handle::current()).unwrap();
    let sock_path = daemon.sock_path.clone();
    let status_path = daemon.status_path.clone();

    let server_handle = tokio::spawn(Arc::clone(&daemon).serve_forever());

    for _ in 0..100 {
        if sock_path.exists()
            && status_path.is_file()
            && let Ok(st) = std::fs::read(&status_path)
            && let Ok(parsed) = DaemonStatus::decode_status_json(&st)
            && parsed.state == DaemonState::Ready
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    assert_eq!(
        std::fs::metadata(&sock_path).unwrap().permissions().mode() & 0o777,
        0o600
    );

    let sock_for_blocking = sock_path.clone();
    let results = tokio::task::spawn_blocking(move || {
        let s1 = ipc_roundtrip(&sock_for_blocking, r#"{"cmd":"status"}"#);
        let s2 = ipc_roundtrip(
            &sock_for_blocking,
            r#"{"cmd":"configure","width":50,"height":9999}"#,
        );
        let s3 = ipc_roundtrip(&sock_for_blocking, r#"{"cmd":"stop","package":"org.nope"}"#);
        let s4 = ipc_roundtrip(&sock_for_blocking, r#"{"cmd":"stop-all"}"#);
        let s5 = ipc_roundtrip(
            &sock_for_blocking,
            r#"{"cmd":"launch","package":"org.absent"}"#,
        );
        let s6 = ipc_roundtrip(&sock_for_blocking, "{bad json");
        let big = format!(r#"{{"cmd":"status","pad":"{}"}}"#, "x".repeat(70_000));
        let s7 = ipc_roundtrip(&sock_for_blocking, &big);
        let s8 = ipc_roundtrip(&sock_for_blocking, r#"{"cmd":"shutdown"}"#);
        (s1, s2, s3, s4, s5, s6, s7, s8)
    })
    .await
    .unwrap();

    assert_eq!(results.0["ok"], true);
    assert_eq!(results.0["status"]["state"], "ready");
    assert_eq!(results.1["ok"], true);
    assert_eq!(results.2["ok"], true);
    assert_eq!(results.2["stopped"], false);
    assert_eq!(results.3["ok"], true);
    assert_eq!(results.3["stopped"], serde_json::json!([]));
    assert_eq!(results.4["ok"], false);
    assert_eq!(results.5["ok"], false);
    assert_eq!(results.6["ok"], false);
    assert_eq!(results.7["ok"], true);
    assert_eq!(results.7["shutting_down"], true);

    server_handle.await.unwrap().unwrap();
    assert!(!sock_path.exists());
    let final_status =
        DaemonStatus::decode_status_json(&std::fs::read(&status_path).unwrap()).unwrap();
    assert_eq!(final_status.state, DaemonState::Disabled);

    // Verify PID guard on status.json refuses overwriting newer daemon's status.
    let mut newer = final_status.clone();
    newer.pid = std::process::id() + 99_999;
    newer.state = DaemonState::Ready;
    std::fs::write(&status_path, newer.encode_status_json().unwrap()).unwrap();

    let mut disabled = final_status;
    disabled.state = DaemonState::Disabled;
    let wrote =
        write_disabled_status_if_owner(&status_path, &disabled, std::process::id()).unwrap();
    assert!(!wrote);
    let preserved =
        DaemonStatus::decode_status_json(&std::fs::read(&status_path).unwrap()).unwrap();
    assert_eq!(preserved.state, DaemonState::Ready);
    assert_eq!(preserved.pid, std::process::id() + 99_999);
}

#[tokio::test]
async fn live_daemon_preserves_replacement_socket_inode_on_shutdown() {
    let tmp = TempDir::new().unwrap();
    let env = test_env(tmp.path());
    let cfg = DaemonConfig {
        registry_dir: Some(tmp.path().join("reg")),
        prewarm_memory: false,
        aot_enabled: false,
        shiraz_root: Some(tmp.path().to_path_buf()),
        host_dir: Some(tmp.path().join("host")),
        env,
        ..DaemonConfig::default()
    };

    let daemon = ShirazDaemon::new(cfg, tokio::runtime::Handle::current()).unwrap();
    let sock_path = daemon.sock_path.clone();
    let status_path = daemon.status_path.clone();
    let handle = tokio::spawn(Arc::clone(&daemon).serve_forever());

    for _ in 0..100 {
        if sock_path.exists()
            && status_path.is_file()
            && let Ok(st) = std::fs::read(&status_path)
            && let Ok(parsed) = DaemonStatus::decode_status_json(&st)
            && parsed.state == DaemonState::Ready
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    daemon.optimizer.wait_idle().await;

    // Replace socket with a newer inode and status.json with a newer PID before shutdown.
    std::fs::remove_file(&sock_path).unwrap();
    let _replacement = UnixListener::bind(&sock_path).unwrap();
    let replacement_ino = std::fs::symlink_metadata(&sock_path).unwrap().ino();

    let mut status =
        DaemonStatus::decode_status_json(&std::fs::read(&status_path).unwrap()).unwrap();
    status.pid = std::process::id() + 12_345;
    status.state = DaemonState::Ready;
    std::fs::write(&status_path, status.encode_status_json().unwrap()).unwrap();

    daemon
        .stop_flag
        .store(true, std::sync::atomic::Ordering::Release);
    daemon.shutdown_notify.notify_waiters();
    handle.await.unwrap().unwrap();

    assert!(sock_path.exists());
    assert_eq!(
        std::fs::symlink_metadata(&sock_path).unwrap().ino(),
        replacement_ino
    );
    let after = DaemonStatus::decode_status_json(&std::fs::read(&status_path).unwrap()).unwrap();
    assert_eq!(after.state, DaemonState::Ready);
    assert_eq!(after.pid, std::process::id() + 12_345);
}

#[tokio::test]
async fn configure_prewarm_and_aot_rapid_toggle_never_serves_stale_status() {
    let tmp = TempDir::new().unwrap();
    let env = test_env(tmp.path());
    let cfg = DaemonConfig {
        registry_dir: Some(tmp.path().join("reg")),
        prewarm_memory: false,
        aot_enabled: false,
        sandbox: true,
        shiraz_root: Some(tmp.path().to_path_buf()),
        host_dir: Some(tmp.path().join("host")),
        env,
        ..DaemonConfig::default()
    };

    let daemon = ShirazDaemon::new(cfg, tokio::runtime::Handle::current()).unwrap();
    let sock_path = daemon.sock_path.clone();
    let status_path = daemon.status_path.clone();
    let server_handle = tokio::spawn(Arc::clone(&daemon).serve_forever());

    for _ in 0..100 {
        if sock_path.exists()
            && status_path.is_file()
            && let Ok(st) = std::fs::read(&status_path)
            && let Ok(parsed) = DaemonStatus::decode_status_json(&st)
            && parsed.state == DaemonState::Ready
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let sock_for_blocking = sock_path.clone();
    tokio::task::spawn_blocking(move || {
        // Rapidly toggle prewarm_memory >= 60 cycles while warming fast status cache each cycle.
        for i in 0..60 {
            let warm = ipc_roundtrip(&sock_for_blocking, r#"{"cmd":"status"}"#);
            assert_eq!(warm["ok"], true);
            let want_pw = i % 2 == 0;
            let cfg_req = format!(r#"{{"cmd":"configure","prewarm_memory":{want_pw}}}"#);
            let cfg_rep = ipc_roundtrip(&sock_for_blocking, &cfg_req);
            assert_eq!(cfg_rep["ok"], true);
            assert_eq!(cfg_rep["status"]["prewarm_memory"], want_pw);

            let imm = ipc_roundtrip(&sock_for_blocking, r#"{"cmd":"status"}"#);
            assert_eq!(imm["ok"], true);
            assert_eq!(
                imm["status"]["prewarm_memory"], want_pw,
                "stale prewarm_memory on cycle {i}"
            );
        }

        // Rapidly toggle aot_enabled >= 60 cycles while warming fast status cache each cycle.
        for i in 0..60 {
            let warm = ipc_roundtrip(&sock_for_blocking, r#"{"cmd":"status"}"#);
            assert_eq!(warm["ok"], true);
            let want_aot = i % 2 == 0;
            let cfg_req = format!(r#"{{"cmd":"configure","aot_enabled":{want_aot}}}"#);
            let cfg_rep = ipc_roundtrip(&sock_for_blocking, &cfg_req);
            assert_eq!(cfg_rep["ok"], true);
            assert_eq!(cfg_rep["status"]["aot_enabled"], want_aot);

            let imm = ipc_roundtrip(&sock_for_blocking, r#"{"cmd":"status"}"#);
            assert_eq!(imm["ok"], true);
            assert_eq!(
                imm["status"]["aot_enabled"], want_aot,
                "stale aot_enabled on cycle {i}"
            );
        }

        let shut = ipc_roundtrip(&sock_for_blocking, r#"{"cmd":"shutdown"}"#);
        assert_eq!(shut["ok"], true);
    })
    .await
    .unwrap();

    server_handle.await.unwrap().unwrap();
}

#[tokio::test]
async fn apps_cache_invalidation_updates_aot_compiled_after_optimization() {
    let tmp = TempDir::new().unwrap();
    let env = test_env(tmp.path());
    let reg_dir = tmp.path().join("reg");
    let root = tmp.path().join("root");
    let host = tmp.path().join("host");
    std::fs::create_dir_all(root.join("build")).unwrap();
    framework::write(&root);
    std::fs::create_dir_all(host.join("framework")).unwrap();
    for jar in BOOT_JARS {
        std::fs::write(host.join("framework").join(jar), b"boot-jar").unwrap();
    }
    std::fs::create_dir_all(host.join("bin")).unwrap();
    let dex2oat = host.join("bin").join("dex2oat");
    let script = r#"#!/bin/sh
set -eu
img=""
oat=""
for arg in "$@"; do
  case "$arg" in
    --image=*) img="${arg#--image=}" ;;
    --oat-file=*) oat="${arg#--oat-file=}" ;;
  esac
done
if [ -n "$img" ]; then
  dir=$(dirname "$img")
  mkdir -p "$dir"
  for stem in boot boot-core-libart-hostdex boot-okhttp-hostdex boot-bouncycastle-hostdex boot-wolfssljni-hostdex; do
    printf 'art' > "$dir/${stem}.art"
    printf '\177ELF0000000000000000' > "$dir/${stem}.oat"
    printf 'vdex' > "$dir/${stem}.vdex"
  done
elif [ -n "$oat" ]; then
  mkdir -p "$(dirname "$oat")"
  printf '\177ELF0000000000000000' > "$oat"
  vdex="${oat%.odex}.vdex"
  printf 'vdex' > "$vdex"
fi
"#;
    std::fs::write(&dex2oat, script).unwrap();
    std::fs::set_permissions(&dex2oat, std::fs::Permissions::from_mode(0o755)).unwrap();

    let apk = tmp.path().join("app.apk");
    build_test_apk(&apk, "org.aot.cache", Some("AotCache"), true);
    let verifier =
        StaticSignerVerifier::new(vec![Sha256::parse(&"1".repeat(64)).unwrap()]).unwrap();
    let reg = PackageRegistry::open(&reg_dir).unwrap();
    reg.enroll_with(&apk, &verifier, Default::default())
        .unwrap();
    drop(reg);

    let cfg = DaemonConfig {
        registry_dir: Some(reg_dir.clone()),
        prewarm_memory: false,
        aot_enabled: true,
        sandbox: true,
        shiraz_root: Some(root.clone()),
        host_dir: Some(host.clone()),
        env: env.clone(),
        ..DaemonConfig::default()
    };
    let daemon = ShirazDaemon::new(cfg, tokio::runtime::Handle::current()).unwrap();

    // Populate apps_cache and status_reply_cache before AOT compilation finishes.
    let before = daemon.status_snapshot_async().await;
    assert_eq!(before.installed_apps.len(), 1);
    assert!(!before.installed_apps[0].aot_compiled);
    let cached_before = daemon.fast_status_reply_bytes().unwrap();
    let cached_val_before: serde_json::Value = serde_json::from_slice(&cached_before).unwrap();
    assert_eq!(
        cached_val_before["status"]["installed_apps"][0]["aot_compiled"],
        false
    );

    // Run optimization pass (compiles boot/framework/app AOT without modifying registry.sqlite).
    let d_opt = Arc::clone(&daemon);
    tokio::task::spawn_blocking(move || {
        let on_state = |new_state: DaemonState, err_msg: String| {
            let mut st = d_opt.state.lock().unwrap_or_else(|e| e.into_inner());
            st.state = new_state;
            st.error_message = err_msg;
            d_opt.bump_state_gen();
        };
        let on_publish = || {
            let _ = d_opt.publish_status_sync();
        };
        let on_invalidate_apps = || {
            d_opt.invalidate_apps_cache();
        };
        let ctx = OptimizePassContext {
            registry_dir: &d_opt.registry_dir,
            aot_root: &d_opt.aot_root,
            root: &d_opt.root,
            host: &d_opt.host,
            prewarm_memory: false,
            aot_enabled: true,
            stop_flag: &d_opt.stop_flag,
            warmer: &d_opt.warmer,
            warm_pool: &d_opt.warm_pool,
            label_cache: &d_opt.label_cache,
            env: &d_opt.env,
            on_state: &on_state,
            on_publish: &on_publish,
            on_invalidate_apps: &on_invalidate_apps,
        };
        run_optimization_pass(&ctx);
    })
    .await
    .unwrap();

    // Both status_snapshot_async and fast_status_reply_bytes must reflect aot_compiled = true.
    let after = daemon.status_snapshot_async().await;
    assert_eq!(after.installed_apps.len(), 1);
    assert!(
        after.installed_apps[0].aot_compiled,
        "apps_cache remained stale after optimization: err={}",
        after.error
    );
    let cached_after = daemon.fast_status_reply_bytes().unwrap();
    let cached_val_after: serde_json::Value = serde_json::from_slice(&cached_after).unwrap();
    assert_eq!(
        cached_val_after["status"]["installed_apps"][0]["aot_compiled"],
        true
    );
}

#[tokio::test]
async fn f03_optimizer_respects_stop_flag_and_shutdown_waits_for_optimizer() {
    let tmp = TempDir::new().unwrap();
    let env = test_env(tmp.path());
    let root = tmp.path().join("root");
    let host = tmp.path().join("host");
    std::fs::create_dir_all(root.join("build")).unwrap();
    std::fs::create_dir_all(host.join("bin")).unwrap();

    let cfg = DaemonConfig {
        registry_dir: Some(tmp.path().join("reg")),
        prewarm_memory: false,
        aot_enabled: false,
        shiraz_root: Some(root),
        host_dir: Some(host),
        env,
        ..DaemonConfig::default()
    };
    let daemon = ShirazDaemon::new(cfg, tokio::runtime::Handle::current()).unwrap();
    daemon
        .stop_flag
        .store(true, std::sync::atomic::Ordering::Release);
    {
        let mut st = daemon.state.lock().unwrap();
        st.state = DaemonState::Disabled;
        st.error_message.clear();
    }
    daemon.publish_status_sync().unwrap();

    let d_opt = Arc::clone(&daemon);
    tokio::task::spawn_blocking(move || {
        let on_state = |new_state: DaemonState, err_msg: String| {
            let mut st = d_opt.state.lock().unwrap();
            st.state = new_state;
            st.error_message = err_msg;
            d_opt.bump_state_gen();
        };
        let on_publish = || {
            let _ = d_opt.publish_status_sync();
        };
        let on_invalidate_apps = || {
            d_opt.invalidate_apps_cache();
        };
        let ctx = OptimizePassContext {
            registry_dir: &d_opt.registry_dir,
            aot_root: &d_opt.aot_root,
            root: &d_opt.root,
            host: &d_opt.host,
            prewarm_memory: false,
            aot_enabled: false,
            stop_flag: &d_opt.stop_flag,
            warmer: &d_opt.warmer,
            warm_pool: &d_opt.warm_pool,
            label_cache: &d_opt.label_cache,
            env: &d_opt.env,
            on_state: &on_state,
            on_publish: &on_publish,
            on_invalidate_apps: &on_invalidate_apps,
        };
        run_optimization_pass(&ctx);
    })
    .await
    .unwrap();

    let after =
        DaemonStatus::decode_status_json(&std::fs::read(&daemon.status_path).unwrap()).unwrap();
    assert_eq!(after.state, DaemonState::Disabled);

    // Also test serve_forever shutdown waits for an active optimizer task before writing Disabled.
    let tmp2 = TempDir::new().unwrap();
    let env2 = test_env(tmp2.path());
    let daemon2 = ShirazDaemon::new(
        DaemonConfig {
            registry_dir: Some(tmp2.path().join("reg")),
            prewarm_memory: false,
            aot_enabled: false,
            shiraz_root: Some(tmp2.path().to_path_buf()),
            host_dir: Some(tmp2.path().join("host")),
            env: env2,
            ..DaemonConfig::default()
        },
        tokio::runtime::Handle::current(),
    )
    .unwrap();
    let sock2 = daemon2.sock_path.clone();
    let status2 = daemon2.status_path.clone();
    let h2 = tokio::spawn(Arc::clone(&daemon2).serve_forever());
    for _ in 0..100 {
        if sock2.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let started = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let s_flag = Arc::clone(&started);
    let f_flag = Arc::clone(&finished);
    let stop_ref = Arc::clone(&daemon2);
    shiraz_daemon::optimizer::trigger_optimize_async(
        Arc::clone(&daemon2.optimizer),
        Arc::new(move || {
            stop_ref
                .stop_flag
                .load(std::sync::atomic::Ordering::Acquire)
        }),
        Arc::new(move || {
            s_flag.store(true, std::sync::atomic::Ordering::Release);
            std::thread::sleep(Duration::from_millis(150));
            f_flag.store(true, std::sync::atomic::Ordering::Release);
        }),
    );
    tokio::time::sleep(Duration::from_millis(20)).await;
    let sock_shut = sock2.clone();
    let shut =
        tokio::task::spawn_blocking(move || ipc_roundtrip(&sock_shut, r#"{"cmd":"shutdown"}"#))
            .await
            .unwrap();
    assert_eq!(shut["ok"], true);
    h2.await.unwrap().unwrap();
    if started.load(std::sync::atomic::Ordering::Acquire) {
        assert!(finished.load(std::sync::atomic::Ordering::Acquire));
    }
    let final2 = DaemonStatus::decode_status_json(&std::fs::read(&status2).unwrap()).unwrap();
    assert_eq!(final2.state, DaemonState::Disabled);
}

#[tokio::test]
async fn f04_fast_status_reply_reflects_external_boot_art_creation_and_deletion() {
    let tmp = TempDir::new().unwrap();
    let env = test_env(tmp.path());
    let root = tmp.path().join("root");
    let host = tmp.path().join("host");
    std::fs::create_dir_all(root.join("build")).unwrap();
    std::fs::write(root.join("build").join("shiraz-framework.jar"), b"fw-jar").unwrap();
    std::fs::create_dir_all(host.join("framework")).unwrap();
    for jar in BOOT_JARS {
        std::fs::write(host.join("framework").join(jar), b"boot-jar").unwrap();
    }
    std::fs::create_dir_all(host.join("bin")).unwrap();
    let dex2oat = host.join("bin").join("dex2oat");
    let script = r#"#!/bin/sh
set -eu
img=""
oat=""
for arg in "$@"; do
  case "$arg" in
    --image=*) img="${arg#--image=}" ;;
    --oat-file=*) oat="${arg#--oat-file=}" ;;
  esac
done
if [ -n "$img" ]; then
  dir=$(dirname "$img")
  mkdir -p "$dir"
  for stem in boot boot-core-libart-hostdex boot-okhttp-hostdex boot-bouncycastle-hostdex boot-wolfssljni-hostdex; do
    printf 'art' > "$dir/${stem}.art"
    printf '\177ELF0000000000000000' > "$dir/${stem}.oat"
    printf 'vdex' > "$dir/${stem}.vdex"
  done
elif [ -n "$oat" ]; then
  mkdir -p "$(dirname "$oat")"
  printf '\177ELF0000000000000000' > "$oat"
  vdex="${oat%.odex}.vdex"
  printf 'vdex' > "$vdex"
fi
"#;
    std::fs::write(&dex2oat, script).unwrap();
    std::fs::set_permissions(&dex2oat, std::fs::Permissions::from_mode(0o755)).unwrap();

    let daemon = ShirazDaemon::new(
        DaemonConfig {
            registry_dir: Some(tmp.path().join("reg")),
            prewarm_memory: false,
            aot_enabled: true,
            shiraz_root: Some(root.clone()),
            host_dir: Some(host.clone()),
            env,
            ..DaemonConfig::default()
        },
        tokio::runtime::Handle::current(),
    )
    .unwrap();

    let b1: serde_json::Value =
        serde_json::from_slice(&daemon.fast_status_reply_bytes().unwrap()).unwrap();
    assert_eq!(b1["status"]["aot_boot_ready"], false);

    // Externally create boot AOT artifacts (without calling daemon invalidate/publish).
    shiraz_aot::ensure_boot_and_framework_aot(
        Some(&daemon.aot_root),
        &root,
        &host,
        Duration::from_secs(10),
    )
    .unwrap();

    let b2: serde_json::Value =
        serde_json::from_slice(&daemon.fast_status_reply_bytes().unwrap()).unwrap();
    assert_eq!(b2["status"]["aot_boot_ready"], true);

    // Externally delete boot.art and verify fast_status_reply_bytes reflects it immediately.
    let isa = shiraz_aot::art_isa().unwrap();
    let boot_art = daemon.aot_root.join("boot").join(isa).join("boot.art");
    std::fs::remove_file(&boot_art).unwrap();

    let b3: serde_json::Value =
        serde_json::from_slice(&daemon.fast_status_reply_bytes().unwrap()).unwrap();
    assert_eq!(b3["status"]["aot_boot_ready"], false);
}

#[tokio::test]
async fn f06_duplicate_daemon_startup_gracefully_takes_over_without_orphan() {
    async fn assert_serving(daemon: &ShirazDaemon, sandbox: bool) {
        // Both daemons share a PID and the filesystem may recycle an inode.
        // Match the advertised configuration, then verify the live responder.
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(bytes) = std::fs::read(&daemon.status_path)
                    && let Ok(status) = DaemonStatus::decode_status_json(&bytes)
                    && status.state == DaemonState::Ready
                    && status.sandbox == sandbox
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("daemon failed to publish ready status");
        let sock = daemon.sock_path.clone();
        let reply =
            tokio::task::spawn_blocking(move || ipc_roundtrip(&sock, r#"{"cmd":"status"}"#))
                .await
                .unwrap();
        assert_eq!(reply["ok"], true);
        assert_eq!(reply["status"]["sandbox"], sandbox);
        assert_eq!(reply["status"]["state"], "ready");
    }

    let tmp = TempDir::new().unwrap();
    let env = test_env(tmp.path());
    let cfg = DaemonConfig {
        registry_dir: Some(tmp.path().join("reg")),
        prewarm_memory: false,
        aot_enabled: false,
        shiraz_root: Some(tmp.path().to_path_buf()),
        host_dir: Some(tmp.path().join("host")),
        env,
        ..DaemonConfig::default()
    };
    let d1 = ShirazDaemon::new(
        DaemonConfig {
            sandbox: false,
            ..cfg.clone()
        },
        tokio::runtime::Handle::current(),
    )
    .unwrap();
    let h1 = tokio::spawn(Arc::clone(&d1).serve_forever());
    assert_serving(&d1, false).await;

    let d2 = ShirazDaemon::new(cfg, tokio::runtime::Handle::current()).unwrap();
    let h2 = tokio::spawn(Arc::clone(&d2).serve_forever());
    tokio::time::timeout(Duration::from_secs(5), h1)
        .await
        .expect("d1 did not exit on takeover")
        .unwrap()
        .unwrap();
    assert_serving(&d2, true).await;

    // A worker from d1 can finish after d2 has published its status.
    d1.publish_status_sync().unwrap();
    let active =
        DaemonStatus::decode_status_json(&std::fs::read(&d2.status_path).unwrap()).unwrap();
    assert!(active.sandbox);
    assert_eq!(active.state, DaemonState::Ready);

    let sock_shut = d2.sock_path.clone();
    let shut =
        tokio::task::spawn_blocking(move || ipc_roundtrip(&sock_shut, r#"{"cmd":"shutdown"}"#))
            .await
            .unwrap();
    assert_eq!(shut["ok"], true);
    tokio::time::timeout(Duration::from_secs(5), h2)
        .await
        .expect("d2 did not exit on shutdown")
        .unwrap()
        .unwrap();
    assert!(!d2.sock_path.exists());
}

#[tokio::test]
async fn f07_uninstall_propagates_corrupt_db_and_configure_rejects_nonpositive_scale() {
    let tmp = TempDir::new().unwrap();
    let env = test_env(tmp.path());
    let reg_dir = tmp.path().join("corrupt-reg");
    std::fs::create_dir_all(&reg_dir).unwrap();
    std::fs::write(reg_dir.join("registry.sqlite"), b"NOT A SQLITE DB").unwrap();

    let err = uninstall_app("org.demo.app", &reg_dir, &env, None).unwrap_err();
    assert!(!err.to_string().is_empty());

    // Scale <= 0 rejected by DaemonConfig::normalized
    for bad_scale in [0.0, -1.5, f64::NAN, f64::INFINITY] {
        let bad = DaemonConfig {
            scale: bad_scale,
            ..DaemonConfig::default()
        }
        .normalized();
        assert!(bad.is_err(), "expected error for scale={bad_scale}");
    }

    // Live daemon rejects configure with scale <= 0 while ignoring non-positive width/height
    let env2 = test_env(&tmp.path().join("d2"));
    let daemon = ShirazDaemon::new(
        DaemonConfig {
            registry_dir: Some(tmp.path().join("d2/reg")),
            prewarm_memory: false,
            aot_enabled: false,
            shiraz_root: Some(tmp.path().to_path_buf()),
            host_dir: Some(tmp.path().join("host")),
            env: env2,
            ..DaemonConfig::default()
        },
        tokio::runtime::Handle::current(),
    )
    .unwrap();
    let sock_path = daemon.sock_path.clone();
    let h = tokio::spawn(Arc::clone(&daemon).serve_forever());
    for _ in 0..100 {
        if sock_path.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let sock_c = sock_path.clone();
    let (bad_neg, bad_zero, ok_dims, shut) = tokio::task::spawn_blocking(move || {
        let r1 = ipc_roundtrip(&sock_c, r#"{"cmd":"configure","scale":-5.0}"#);
        let r2 = ipc_roundtrip(&sock_c, r#"{"cmd":"configure","scale":0.0}"#);
        let r3 = ipc_roundtrip(&sock_c, r#"{"cmd":"configure","width":-100,"height":0}"#);
        let r4 = ipc_roundtrip(&sock_c, r#"{"cmd":"shutdown"}"#);
        (r1, r2, r3, r4)
    })
    .await
    .unwrap();
    assert_eq!(bad_neg["ok"], false);
    assert_eq!(bad_zero["ok"], false);
    assert_eq!(ok_dims["ok"], true);
    assert_eq!(shut["ok"], true);
    h.await.unwrap().unwrap();
}

#[tokio::test]
async fn r2_03_nested_oat_odex_create_and_unlink_updates_fast_and_snapshot_status() {
    let tmp = TempDir::new().unwrap();
    let env = test_env(tmp.path());
    let reg_dir = tmp.path().join("reg");
    let root = tmp.path().join("root");
    let host = tmp.path().join("host");
    std::fs::create_dir_all(root.join("build")).unwrap();
    std::fs::write(root.join("build").join("shiraz-framework.jar"), b"fw-jar").unwrap();
    std::fs::create_dir_all(host.join("framework")).unwrap();
    for jar in BOOT_JARS {
        std::fs::write(host.join("framework").join(jar), b"boot-jar").unwrap();
    }
    std::fs::create_dir_all(host.join("bin")).unwrap();
    let dex2oat = host.join("bin").join("dex2oat");
    let script = r#"#!/bin/sh
set -eu
img=""
oat=""
for arg in "$@"; do
  case "$arg" in
    --image=*) img="${arg#--image=}" ;;
    --oat-file=*) oat="${arg#--oat-file=}" ;;
  esac
done
if [ -n "$img" ]; then
  dir=$(dirname "$img")
  mkdir -p "$dir"
  for stem in boot boot-core-libart-hostdex boot-okhttp-hostdex boot-bouncycastle-hostdex boot-wolfssljni-hostdex; do
    printf 'art' > "$dir/${stem}.art"
    printf '\177ELF0000000000000000' > "$dir/${stem}.oat"
    printf 'vdex' > "$dir/${stem}.vdex"
  done
elif [ -n "$oat" ]; then
  mkdir -p "$(dirname "$oat")"
  printf '\177ELF0000000000000000' > "$oat"
  vdex="${oat%.odex}.vdex"
  printf 'vdex' > "$vdex"
fi
"#;
    std::fs::write(&dex2oat, script).unwrap();
    std::fs::set_permissions(&dex2oat, std::fs::Permissions::from_mode(0o755)).unwrap();

    let apk = tmp.path().join("app.apk");
    build_test_apk(&apk, "org.r203.aot", Some("R203App"), true);
    let verifier =
        StaticSignerVerifier::new(vec![Sha256::parse(&"1".repeat(64)).unwrap()]).unwrap();
    let reg = PackageRegistry::open(&reg_dir).unwrap();
    let enrolled = reg
        .enroll_with(&apk, &verifier, Default::default())
        .unwrap();
    let enrolled_apk = reg
        .launch_apk(&enrolled.package, &enrolled.apk_sha256)
        .unwrap();
    drop(reg);

    let daemon = ShirazDaemon::new(
        DaemonConfig {
            registry_dir: Some(reg_dir),
            prewarm_memory: false,
            aot_enabled: true,
            shiraz_root: Some(root.clone()),
            host_dir: Some(host.clone()),
            env,
            ..DaemonConfig::default()
        },
        tokio::runtime::Handle::current(),
    )
    .unwrap();

    shiraz_aot::ensure_boot_and_framework_aot(
        Some(&daemon.aot_root),
        &root,
        &host,
        Duration::from_secs(10),
    )
    .unwrap();
    let sha = Sha256::parse(&enrolled.apk_sha256).unwrap();
    shiraz_aot::ensure_app_aot(
        &enrolled_apk,
        &sha,
        Some(&daemon.aot_root),
        &root,
        &host,
        "speed-profile",
        Duration::from_secs(10),
    )
    .unwrap();

    let isa = shiraz_aot::art_isa().unwrap();
    let fw_odex = daemon
        .aot_root
        .join("stage")
        .join("oat")
        .join(isa)
        .join("shiraz-framework.odex");
    let app_odex = daemon
        .aot_root
        .join("stage")
        .join("oat")
        .join(isa)
        .join(format!("{}.odex", enrolled.apk_sha256));

    let sock_path = daemon.sock_path.clone();
    let status_path = daemon.status_path.clone();
    let handle = tokio::spawn(Arc::clone(&daemon).serve_forever());
    for _ in 0..100 {
        if sock_path.exists()
            && status_path.is_file()
            && let Ok(st) = std::fs::read(&status_path)
            && let Ok(parsed) = DaemonStatus::decode_status_json(&st)
            && parsed.state == DaemonState::Ready
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let check_both = |d: &Arc<ShirazDaemon>,
                      sock: &Path,
                      width: i32,
                      want_fw: bool,
                      want_app: bool,
                      ctx: &str| {
        let fast: serde_json::Value =
            serde_json::from_slice(&d.fast_status_reply_bytes().unwrap()).unwrap();
        assert_eq!(
            fast["status"]["aot_framework_ready"], want_fw,
            "fast_status_reply_bytes fw mismatch at {ctx}"
        );
        assert_eq!(
            fast["status"]["installed_apps"][0]["aot_compiled"], want_app,
            "fast_status_reply_bytes aot_compiled mismatch at {ctx}"
        );

        let ipc_st = ipc_roundtrip(sock, r#"{"cmd":"status"}"#);
        assert_eq!(
            ipc_st["status"]["aot_framework_ready"], want_fw,
            "IPC status fw mismatch at {ctx}"
        );
        assert_eq!(
            ipc_st["status"]["installed_apps"][0]["aot_compiled"], want_app,
            "IPC status aot_compiled mismatch at {ctx}"
        );

        let snap = d.status_snapshot_sync();
        assert_eq!(
            snap.aot_framework_ready, want_fw,
            "status_snapshot_sync fw mismatch at {ctx}"
        );
        assert_eq!(
            snap.installed_apps[0].aot_compiled, want_app,
            "status_snapshot_sync aot_compiled mismatch at {ctx}"
        );

        let cfg_req = format!(r#"{{"cmd":"configure","width":{width}}}"#);
        let cfg_rep = ipc_roundtrip(sock, &cfg_req);
        assert_eq!(
            cfg_rep["status"]["aot_framework_ready"], want_fw,
            "IPC configure fw mismatch at {ctx}"
        );
        assert_eq!(
            cfg_rep["status"]["installed_apps"][0]["aot_compiled"], want_app,
            "IPC configure aot_compiled mismatch at {ctx}"
        );
    };

    let d_check = Arc::clone(&daemon);
    let sock_c = sock_path.clone();
    tokio::task::spawn_blocking(move || {
        // 1. Both ready initially.
        check_both(&d_check, &sock_c, 401, true, true, "initial");

        // 2. Unlink app .odex -> aot_compiled immediately false in both fast & snapshot paths.
        let saved_app_odex = std::fs::read(&app_odex).unwrap();
        std::fs::remove_file(&app_odex).unwrap();
        check_both(&d_check, &sock_c, 402, true, false, "after app odex unlink");

        // 3. Recreate app .odex -> aot_compiled immediately true in both paths.
        std::fs::write(&app_odex, &saved_app_odex).unwrap();
        check_both(
            &d_check,
            &sock_c,
            403,
            true,
            true,
            "after app odex recreate",
        );

        // 3b. In-place overwrite of app .odex with non-ELF bytes -> aot_compiled immediately false.
        std::fs::write(&app_odex, b"CORRUPTED_NOT_ELF").unwrap();
        check_both(
            &d_check,
            &sock_c,
            406,
            true,
            false,
            "after app odex corrupt",
        );
        std::fs::write(&app_odex, &saved_app_odex).unwrap();
        check_both(&d_check, &sock_c, 407, true, true, "after app odex restore");

        // 4. Unlink shiraz-framework.odex -> both fw_ready and aot_compiled immediately false.
        let saved_fw_odex = std::fs::read(&fw_odex).unwrap();
        std::fs::remove_file(&fw_odex).unwrap();
        check_both(&d_check, &sock_c, 404, false, false, "after fw odex unlink");

        // 5. Recreate shiraz-framework.odex -> both fw_ready and aot_compiled immediately true.
        std::fs::write(&fw_odex, &saved_fw_odex).unwrap();
        check_both(&d_check, &sock_c, 405, true, true, "after fw odex recreate");

        let shut = ipc_roundtrip(&sock_c, r#"{"cmd":"shutdown"}"#);
        assert_eq!(shut["ok"], true);
    })
    .await
    .unwrap();

    handle.await.unwrap().unwrap();
}

#[tokio::test]
async fn r3_01_boot_oat_and_stage_symlinks_unlink_updates_fast_and_snapshot_status() {
    let tmp = TempDir::new().unwrap();
    let env = test_env(tmp.path());
    let reg_dir = tmp.path().join("reg");
    let root = tmp.path().join("root");
    let host = tmp.path().join("host");
    std::fs::create_dir_all(root.join("build")).unwrap();
    let fw_jar = root.join("build").join("shiraz-framework.jar");
    std::fs::write(&fw_jar, b"fw-jar").unwrap();
    std::fs::create_dir_all(host.join("framework")).unwrap();
    for jar in BOOT_JARS {
        std::fs::write(host.join("framework").join(jar), b"boot-jar").unwrap();
    }
    std::fs::create_dir_all(host.join("bin")).unwrap();
    let dex2oat = host.join("bin").join("dex2oat");
    let script = r#"#!/bin/sh
set -eu
img=""
oat=""
for arg in "$@"; do
  case "$arg" in
    --image=*) img="${arg#--image=}" ;;
    --oat-file=*) oat="${arg#--oat-file=}" ;;
  esac
done
if [ -n "$img" ]; then
  dir=$(dirname "$img")
  mkdir -p "$dir"
  for stem in boot boot-core-libart-hostdex boot-okhttp-hostdex boot-bouncycastle-hostdex boot-wolfssljni-hostdex; do
    printf 'art' > "$dir/${stem}.art"
    printf '\177ELF0000000000000000' > "$dir/${stem}.oat"
    printf 'vdex' > "$dir/${stem}.vdex"
  done
elif [ -n "$oat" ]; then
  mkdir -p "$(dirname "$oat")"
  printf '\177ELF0000000000000000' > "$oat"
  vdex="${oat%.odex}.vdex"
  printf 'vdex' > "$vdex"
fi
"#;
    std::fs::write(&dex2oat, script).unwrap();
    std::fs::set_permissions(&dex2oat, std::fs::Permissions::from_mode(0o755)).unwrap();

    let apk = tmp.path().join("app.apk");
    build_test_apk(&apk, "org.r301.aot", Some("R301App"), true);
    let verifier =
        StaticSignerVerifier::new(vec![Sha256::parse(&"1".repeat(64)).unwrap()]).unwrap();
    let reg = PackageRegistry::open(&reg_dir).unwrap();
    let enrolled = reg
        .enroll_with(&apk, &verifier, Default::default())
        .unwrap();
    let enrolled_apk = reg
        .launch_apk(&enrolled.package, &enrolled.apk_sha256)
        .unwrap();
    drop(reg);

    let daemon = ShirazDaemon::new(
        DaemonConfig {
            registry_dir: Some(reg_dir),
            prewarm_memory: false,
            aot_enabled: true,
            shiraz_root: Some(root.clone()),
            host_dir: Some(host.clone()),
            env,
            ..DaemonConfig::default()
        },
        tokio::runtime::Handle::current(),
    )
    .unwrap();

    shiraz_aot::ensure_boot_and_framework_aot(
        Some(&daemon.aot_root),
        &root,
        &host,
        Duration::from_secs(10),
    )
    .unwrap();
    let sha = Sha256::parse(&enrolled.apk_sha256).unwrap();
    shiraz_aot::ensure_app_aot(
        &enrolled_apk,
        &sha,
        Some(&daemon.aot_root),
        &root,
        &host,
        "speed-profile",
        Duration::from_secs(10),
    )
    .unwrap();

    let isa = shiraz_aot::art_isa().unwrap();
    let boot_oat = daemon.aot_root.join("boot").join(isa).join("boot.oat");
    let fw_link = daemon.aot_root.join("stage").join("shiraz-framework.jar");
    let apk_link = daemon
        .aot_root
        .join("stage")
        .join(format!("{}.apk", enrolled.apk_sha256));

    let sock_path = daemon.sock_path.clone();
    let status_path = daemon.status_path.clone();
    let handle = tokio::spawn(Arc::clone(&daemon).serve_forever());
    for _ in 0..100 {
        if sock_path.exists()
            && status_path.is_file()
            && let Ok(st) = std::fs::read(&status_path)
            && let Ok(parsed) = DaemonStatus::decode_status_json(&st)
            && parsed.state == DaemonState::Ready
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let check_all = |d: &Arc<ShirazDaemon>,
                     sock: &Path,
                     width: i32,
                     want_boot: bool,
                     want_fw: bool,
                     want_app: bool,
                     ctx: &str| {
        let fast: serde_json::Value =
            serde_json::from_slice(&d.fast_status_reply_bytes().unwrap()).unwrap();
        assert_eq!(
            fast["status"]["aot_boot_ready"], want_boot,
            "fast_status_reply_bytes boot mismatch at {ctx}"
        );
        assert_eq!(
            fast["status"]["aot_framework_ready"], want_fw,
            "fast_status_reply_bytes fw mismatch at {ctx}"
        );
        assert_eq!(
            fast["status"]["installed_apps"][0]["aot_compiled"], want_app,
            "fast_status_reply_bytes aot_compiled mismatch at {ctx}"
        );

        let ipc_st = ipc_roundtrip(sock, r#"{"cmd":"status"}"#);
        assert_eq!(
            ipc_st["status"]["aot_boot_ready"], want_boot,
            "IPC status boot mismatch at {ctx}"
        );
        assert_eq!(
            ipc_st["status"]["aot_framework_ready"], want_fw,
            "IPC status fw mismatch at {ctx}"
        );
        assert_eq!(
            ipc_st["status"]["installed_apps"][0]["aot_compiled"], want_app,
            "IPC status aot_compiled mismatch at {ctx}"
        );

        let snap = d.status_snapshot_sync();
        assert_eq!(
            snap.aot_boot_ready, want_boot,
            "status_snapshot_sync boot mismatch at {ctx}"
        );
        assert_eq!(
            snap.aot_framework_ready, want_fw,
            "status_snapshot_sync fw mismatch at {ctx}"
        );
        assert_eq!(
            snap.installed_apps[0].aot_compiled, want_app,
            "status_snapshot_sync aot_compiled mismatch at {ctx}"
        );

        let cfg_req = format!(r#"{{"cmd":"configure","width":{width}}}"#);
        let cfg_rep = ipc_roundtrip(sock, &cfg_req);
        assert_eq!(
            cfg_rep["status"]["aot_boot_ready"], want_boot,
            "IPC configure boot mismatch at {ctx}"
        );
        assert_eq!(
            cfg_rep["status"]["aot_framework_ready"], want_fw,
            "IPC configure fw mismatch at {ctx}"
        );
        assert_eq!(
            cfg_rep["status"]["installed_apps"][0]["aot_compiled"], want_app,
            "IPC configure aot_compiled mismatch at {ctx}"
        );
    };

    let d_check = Arc::clone(&daemon);
    let sock_c = sock_path.clone();
    tokio::task::spawn_blocking(move || {
        // Warm caches to `true` for boot, framework, and app.
        check_all(&d_check, &sock_c, 410, true, true, true, "initial-1");
        check_all(&d_check, &sock_c, 411, true, true, true, "initial-2");

        // 1. Unlink boot/<isa>/boot.oat -> boot, framework, and app all flip to false.
        let saved_boot_oat = std::fs::read(&boot_oat).unwrap();
        std::fs::remove_file(&boot_oat).unwrap();
        check_all(
            &d_check,
            &sock_c,
            412,
            false,
            false,
            false,
            "after boot.oat unlink",
        );
        std::fs::write(&boot_oat, &saved_boot_oat).unwrap();
        check_all(
            &d_check,
            &sock_c,
            413,
            true,
            true,
            true,
            "after boot.oat restore",
        );

        // 2. Unlink stage/shiraz-framework.jar -> framework and app flip to false (boot stays true).
        std::fs::remove_file(&fw_link).unwrap();
        check_all(
            &d_check,
            &sock_c,
            414,
            true,
            false,
            false,
            "after fw_link unlink",
        );
        std::os::unix::fs::symlink(&fw_jar, &fw_link).unwrap();
        check_all(
            &d_check,
            &sock_c,
            415,
            true,
            true,
            true,
            "after fw_link restore",
        );

        // 3. Unlink stage/<sha>.apk -> app flips to false (boot and framework stay true).
        std::fs::remove_file(&apk_link).unwrap();
        check_all(
            &d_check,
            &sock_c,
            416,
            true,
            true,
            false,
            "after apk_link unlink",
        );
        std::os::unix::fs::symlink(&enrolled_apk, &apk_link).unwrap();
        check_all(
            &d_check,
            &sock_c,
            417,
            true,
            true,
            true,
            "after apk_link restore",
        );

        let shut = ipc_roundtrip(&sock_c, r#"{"cmd":"shutdown"}"#);
        assert_eq!(shut["ok"], true);
    })
    .await
    .unwrap();

    handle.await.unwrap().unwrap();
}

#[tokio::test]
async fn r4_01_and_r4_02_enrolled_status_preserves_db_mtime_populates_caches_and_tracks_boot_jars()
{
    fn mtime_ns(path: &Path) -> i128 {
        let meta = std::fs::metadata(path).unwrap();
        i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec())
    }

    let tmp = TempDir::new().unwrap();
    let env = test_env(tmp.path());
    let reg_dir = tmp.path().join("reg");
    let root = tmp.path().join("root");
    let host = tmp.path().join("host");
    std::fs::create_dir_all(root.join("build")).unwrap();
    std::fs::write(root.join("build").join("shiraz-framework.jar"), b"fw-jar").unwrap();
    std::fs::create_dir_all(host.join("framework")).unwrap();
    for jar in BOOT_JARS {
        std::fs::write(host.join("framework").join(jar), b"boot-jar").unwrap();
    }
    std::fs::create_dir_all(host.join("bin")).unwrap();
    let dex2oat = host.join("bin").join("dex2oat");
    let script = r#"#!/bin/sh
set -eu
img=""
oat=""
for arg in "$@"; do
  case "$arg" in
    --image=*) img="${arg#--image=}" ;;
    --oat-file=*) oat="${arg#--oat-file=}" ;;
  esac
done
if [ -n "$img" ]; then
  dir=$(dirname "$img")
  mkdir -p "$dir"
  for stem in boot boot-core-libart-hostdex boot-okhttp-hostdex boot-bouncycastle-hostdex boot-wolfssljni-hostdex; do
    printf 'art' > "$dir/${stem}.art"
    printf '\177ELF0000000000000000' > "$dir/${stem}.oat"
    printf 'vdex' > "$dir/${stem}.vdex"
  done
elif [ -n "$oat" ]; then
  mkdir -p "$(dirname "$oat")"
  printf '\177ELF0000000000000000' > "$oat"
  vdex="${oat%.odex}.vdex"
  printf 'vdex' > "$vdex"
fi
"#;
    std::fs::write(&dex2oat, script).unwrap();
    std::fs::set_permissions(&dex2oat, std::fs::Permissions::from_mode(0o755)).unwrap();

    let apk = tmp.path().join("app.apk");
    build_test_apk(&apk, "org.r4.cache", Some("R4CacheApp"), true);
    let verifier =
        StaticSignerVerifier::new(vec![Sha256::parse(&"1".repeat(64)).unwrap()]).unwrap();
    let reg = PackageRegistry::open(&reg_dir).unwrap();
    let enrolled = reg
        .enroll_with(&apk, &verifier, Default::default())
        .unwrap();
    let enrolled_apk = reg
        .launch_apk(&enrolled.package, &enrolled.apk_sha256)
        .unwrap();
    drop(reg);

    let db_path = reg_dir.join("registry.sqlite");
    let db_mtime_initial = mtime_ns(&db_path);

    let daemon = ShirazDaemon::new(
        DaemonConfig {
            registry_dir: Some(reg_dir),
            prewarm_memory: false,
            aot_enabled: true,
            shiraz_root: Some(root.clone()),
            host_dir: Some(host.clone()),
            env,
            ..DaemonConfig::default()
        },
        tokio::runtime::Handle::current(),
    )
    .unwrap();

    shiraz_aot::ensure_boot_and_framework_aot(
        Some(&daemon.aot_root),
        &root,
        &host,
        Duration::from_secs(10),
    )
    .unwrap();
    let sha = Sha256::parse(&enrolled.apk_sha256).unwrap();
    shiraz_aot::ensure_app_aot(
        &enrolled_apk,
        &sha,
        Some(&daemon.aot_root),
        &root,
        &host,
        "speed-profile",
        Duration::from_secs(10),
    )
    .unwrap();

    let sock_path = daemon.sock_path.clone();
    let status_path = daemon.status_path.clone();
    let handle = tokio::spawn(Arc::clone(&daemon).serve_forever());
    for _ in 0..100 {
        if sock_path.exists()
            && status_path.is_file()
            && let Ok(st) = std::fs::read(&status_path)
            && let Ok(parsed) = DaemonStatus::decode_status_json(&st)
            && parsed.state == DaemonState::Ready
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let core_oj_jar = host.join("framework").join("core-oj-hostdex.jar");

    let d_check = Arc::clone(&daemon);
    let sock_c = sock_path.clone();
    tokio::task::spawn_blocking(move || {
        let check_all = |width: i32, want_boot: bool, want_fw: bool, want_app: bool, ctx: &str| {
            let fast: serde_json::Value =
                serde_json::from_slice(&d_check.fast_status_reply_bytes().unwrap()).unwrap();
            assert_eq!(
                fast["status"]["aot_boot_ready"], want_boot,
                "fast_status_reply_bytes boot mismatch at {ctx}"
            );
            assert_eq!(
                fast["status"]["aot_framework_ready"], want_fw,
                "fast_status_reply_bytes fw mismatch at {ctx}"
            );
            assert_eq!(
                fast["status"]["installed_apps"][0]["aot_compiled"], want_app,
                "fast_status_reply_bytes aot_compiled mismatch at {ctx}"
            );

            let ipc_st = ipc_roundtrip(&sock_c, r#"{"cmd":"status"}"#);
            assert_eq!(
                ipc_st["status"]["aot_boot_ready"], want_boot,
                "IPC status boot mismatch at {ctx}"
            );
            assert_eq!(
                ipc_st["status"]["aot_framework_ready"], want_fw,
                "IPC status fw mismatch at {ctx}"
            );
            assert_eq!(
                ipc_st["status"]["installed_apps"][0]["aot_compiled"], want_app,
                "IPC status aot_compiled mismatch at {ctx}"
            );

            let snap = d_check.status_snapshot_sync();
            assert_eq!(
                snap.aot_boot_ready, want_boot,
                "status_snapshot_sync boot mismatch at {ctx}"
            );
            assert_eq!(
                snap.aot_framework_ready, want_fw,
                "status_snapshot_sync fw mismatch at {ctx}"
            );
            assert_eq!(
                snap.installed_apps[0].aot_compiled, want_app,
                "status_snapshot_sync aot_compiled mismatch at {ctx}"
            );

            let cfg_req = format!(r#"{{"cmd":"configure","width":{width}}}"#);
            let cfg_rep = ipc_roundtrip(&sock_c, &cfg_req);
            assert_eq!(
                cfg_rep["status"]["aot_boot_ready"], want_boot,
                "IPC configure boot mismatch at {ctx}"
            );
            assert_eq!(
                cfg_rep["status"]["aot_framework_ready"], want_fw,
                "IPC configure fw mismatch at {ctx}"
            );
            assert_eq!(
                cfg_rep["status"]["installed_apps"][0]["aot_compiled"], want_app,
                "IPC configure aot_compiled mismatch at {ctx}"
            );
        };

        // R4-01: Repeated status calls leave registry.sqlite mtime_ns untouched and populate both caches.
        std::thread::sleep(Duration::from_millis(20));
        check_all(420, true, true, true, "warm-1");
        check_all(421, true, true, true, "warm-2");
        assert_eq!(
            mtime_ns(&db_path),
            db_mtime_initial,
            "status calls mutated registry.sqlite mtime_ns"
        );
        assert!(
            d_check.apps_cache.lock().unwrap().0.is_some(),
            "apps_cache failed to populate with enrolled package"
        );
        assert!(
            d_check.status_reply_cache.lock().unwrap().0.is_some(),
            "status_reply_cache failed to populate with enrolled package"
        );

        // R4-02: Unlink/move host/framework/core-oj-hostdex.jar -> immediately flips boot, framework, app to false.
        let core_oj_backup = host.join("framework").join("core-oj-hostdex.jar.bak");
        std::fs::rename(&core_oj_jar, &core_oj_backup).unwrap();
        check_all(422, false, false, false, "after core-oj-hostdex.jar unlink");

        // Restore original jar (preserving ino/mtime_ns) -> immediately flips back to true.
        std::fs::rename(&core_oj_backup, &core_oj_jar).unwrap();
        check_all(423, true, true, true, "after core-oj-hostdex.jar restore");

        // Modifying core-oj-hostdex.jar in-place (new mtime_ns/len) -> immediately invalidates cache & flips to false.
        std::fs::write(&core_oj_jar, b"modified-boot-jar").unwrap();
        check_all(
            424,
            false,
            false,
            false,
            "after core-oj-hostdex.jar in-place modify",
        );
        assert_eq!(
            mtime_ns(&db_path),
            db_mtime_initial,
            "status/configure mutated registry.sqlite mtime_ns"
        );

        let shut = ipc_roundtrip(&sock_c, r#"{"cmd":"shutdown"}"#);
        assert_eq!(shut["ok"], true);
    })
    .await
    .unwrap();

    handle.await.unwrap().unwrap();
}

#[test]
fn resolve_shiraz_paths_supports_home_shiraz_fallback_and_rejects_invalid() {
    let tmp = TempDir::new().unwrap();
    let other_cwd = tmp.path().join("elsewhere");
    let fake_exe = tmp.path().join("bin").join("shiraz-daemon");
    std::fs::create_dir_all(&other_cwd).unwrap();
    std::fs::create_dir_all(fake_exe.parent().unwrap()).unwrap();
    std::fs::write(&fake_exe, b"").unwrap();

    let home_dir = tmp.path().join("home");
    let home_shiraz = home_dir.join("shiraz");
    std::fs::create_dir_all(&home_shiraz).unwrap();

    let mut env = BTreeMap::new();
    env.insert("HOME".into(), home_dir.to_string_lossy().into_owned());

    // Invalid $HOME/shiraz (missing VERSION and build/) falls back to cwd.
    let (root_missing, _) = shiraz_daemon::resolve_shiraz_paths_with(
        None,
        None,
        Some(&other_cwd),
        Some(&fake_exe),
        &env,
    );
    assert_eq!(root_missing, other_cwd);

    // Still invalid with VERSION alone (missing build/ or context/art_standalone/).
    std::fs::write(home_shiraz.join("VERSION"), "0.363.2\n").unwrap();
    let (root_no_build, _) = shiraz_daemon::resolve_shiraz_paths_with(
        None,
        None,
        Some(&other_cwd),
        Some(&fake_exe),
        &env,
    );
    assert_eq!(root_no_build, other_cwd);

    // Valid $HOME/shiraz (VERSION + build/) resolves when SHIRAZ_HOME/cwd/exe don't match.
    std::fs::create_dir_all(home_shiraz.join("build")).unwrap();
    let (root_valid, _) = shiraz_daemon::resolve_shiraz_paths_with(
        None,
        None,
        Some(&other_cwd),
        Some(&fake_exe),
        &env,
    );
    assert_eq!(root_valid, home_shiraz);

    // Explicit SHIRAZ_HOME still takes precedence over $HOME/shiraz.
    let explicit = tmp.path().join("explicit");
    std::fs::create_dir_all(&explicit).unwrap();
    std::fs::write(explicit.join("VERSION"), "0.999.0\n").unwrap();
    env.insert(
        "SHIRAZ_HOME".into(),
        explicit.to_string_lossy().into_owned(),
    );
    let (root_explicit, _) = shiraz_daemon::resolve_shiraz_paths_with(
        None,
        None,
        Some(&other_cwd),
        Some(&fake_exe),
        &env,
    );
    assert_eq!(root_explicit, explicit);
}

#[tokio::test]
async fn resource_attach_list_stop_and_eof_cleanup_flow() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream as StdUnixStream;

    let tmp = TempDir::new().unwrap();
    let env = test_env(tmp.path());
    let reg_dir = tmp.path().join("reg");
    let root = tmp.path().join("root");
    let host = tmp.path().join("host");
    std::fs::create_dir_all(root.join("build")).unwrap();
    std::fs::write(root.join("VERSION"), "0.363.2\n").unwrap();
    std::fs::create_dir_all(&host).unwrap();

    let daemon = ShirazDaemon::new(
        DaemonConfig {
            registry_dir: Some(reg_dir),
            prewarm_memory: false,
            aot_enabled: false,
            shiraz_root: Some(root),
            host_dir: Some(host),
            env,
            ..DaemonConfig::default()
        },
        tokio::runtime::Handle::current(),
    )
    .unwrap();

    let sock_path = daemon.sock_path.clone();
    let status_path = daemon.status_path.clone();
    let handle = tokio::spawn(Arc::clone(&daemon).serve_forever());
    for _ in 0..100 {
        if sock_path.exists()
            && status_path.is_file()
            && let Ok(st) = std::fs::read(&status_path)
            && let Ok(parsed) = DaemonStatus::decode_status_json(&st)
            && parsed.state == DaemonState::Ready
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let sock_c = sock_path.clone();
    tokio::task::spawn_blocking(move || {
        // Connect persistent resource_attach guest channel.
        let mut guest_write = StdUnixStream::connect(&sock_c).unwrap();
        guest_write
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut guest_read = BufReader::new(guest_write.try_clone().unwrap());

        writeln!(
            guest_write,
            r#"{{"cmd":"resource_attach","package":"chat.delta","pid":{}}}"#,
            std::process::id()
        )
        .unwrap();
        guest_write.flush().unwrap();

        let mut line = String::new();
        guest_read.read_line(&mut line).unwrap();
        let attach_ack: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(attach_ack["ok"], true);
        assert_eq!(attach_ack["op"], "resource_attach");

        // Register Microphone as in_use.
        writeln!(
            guest_write,
            r#"{{"op":"register","kind":"microphone","backend":"linux_mobile","device":"pipewire:mic","state":"in_use","owner_tag":"AudioRecord"}}"#
        )
        .unwrap();
        guest_write.flush().unwrap();
        line.clear();
        guest_read.read_line(&mut line).unwrap();
        let reg_ack: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reg_ack["ok"], true);
        let conn_id = reg_ack["connection_id"].as_str().unwrap().to_owned();

        // Transition idle -> in_use and inspect list_resources + status.
        writeln!(
            guest_write,
            r#"{{"op":"state","connection_id":"{conn_id}","state":"idle"}}"#
        )
        .unwrap();
        guest_write.flush().unwrap();
        line.clear();
        guest_read.read_line(&mut line).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&line).unwrap()["state"],
            "idle"
        );

        writeln!(
            guest_write,
            r#"{{"op":"state","connection_id":"{conn_id}","state":"in_use"}}"#
        )
        .unwrap();
        guest_write.flush().unwrap();
        line.clear();
        guest_read.read_line(&mut line).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&line).unwrap()["state"],
            "in_use"
        );

        let listed = ipc_roundtrip(
            &sock_c,
            r#"{"cmd":"list_resources","package":"chat.delta","kind":"microphone"}"#,
        );
        assert_eq!(listed["ok"], true);
        assert_eq!(listed["connections"].as_array().unwrap().len(), 1);
        assert_eq!(listed["connections"][0]["state"], "in_use");
        assert_eq!(listed["summary"][0]["in_use"], 1);

        let st = ipc_roundtrip(&sock_c, r#"{"cmd":"status"}"#);
        assert_eq!(st["status"]["active_resources"].as_array().unwrap().len(), 1);

        // Spawn guest handler thread to receive daemon stop push, verify it tears down, and ack "stopped".
        let stop_thread = std::thread::spawn(move || {
            let mut push = String::new();
            guest_read.read_line(&mut push).unwrap();
            let push_val: serde_json::Value = serde_json::from_str(&push).unwrap();
            assert_eq!(push_val["op"], "stop");
            assert_eq!(push_val["connection_id"], conn_id);
            assert_eq!(push_val["kind"], "microphone");

            writeln!(
                guest_write,
                r#"{{"op":"stopped","connection_id":"{conn_id}"}}"#
            )
            .unwrap();
            guest_write.flush().unwrap();
            (guest_write, guest_read)
        });

        let stopped = ipc_roundtrip(
            &sock_c,
            r#"{"cmd":"stop_resource","package":"chat.delta","kind":"microphone"}"#,
        );
        assert_eq!(stopped["ok"], true);
        assert_eq!(stopped["stopped_ids"].as_array().unwrap().len(), 1);
        assert!(stopped["failed"].as_array().unwrap().is_empty());

        let (guest_write, guest_read) = stop_thread.join().unwrap();

        // After stop, state is idle and active_resources is empty.
        let after_list = ipc_roundtrip(&sock_c, r#"{"cmd":"list_resources"}"#);
        assert_eq!(after_list["connections"][0]["state"], "idle");
        assert_eq!(after_list["summary"][0]["in_use"], 0);
        assert_eq!(after_list["summary"][0]["idle"], 1);

        let st_after = ipc_roundtrip(&sock_c, r#"{"cmd":"status"}"#);
        assert!(st_after["status"].get("active_resources").is_none());

        // Closing the guest stream triggers EOF cleanup of remaining leases.
        drop(guest_read);
        drop(guest_write);
        for _ in 0..40 {
            let l = ipc_roundtrip(&sock_c, r#"{"cmd":"list_resources"}"#);
            if l["connections"].as_array().unwrap().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let final_list = ipc_roundtrip(&sock_c, r#"{"cmd":"list_resources"}"#);
        assert!(final_list["connections"].as_array().unwrap().is_empty());

        let shut = ipc_roundtrip(&sock_c, r#"{"cmd":"shutdown"}"#);
        assert_eq!(shut["ok"], true);
    })
    .await
    .unwrap();

    handle.await.unwrap().unwrap();
}

#[tokio::test]
async fn native_resource_lease_client_cpp_live_stop_teardown() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let lease_cpp = repo_root.join("native/backends/common/resource_lease.cpp");
    assert!(lease_cpp.is_file(), "missing {}", lease_cpp.display());

    let tmp = TempDir::new().unwrap();
    let driver_cpp = tmp.path().join("driver.cpp");
    let driver_bin = tmp.path().join("driver");
    std::fs::write(
        &driver_cpp,
        r#"
#include "native/backends/common/resource_lease.hpp"
#include <atomic>
#include <chrono>
#include <cstdio>
#include <memory>
#include <thread>

int main() {
    std::atomic<bool> tornDown{false};
    std::shared_ptr<std::atomic<bool>> revoked;
    auto slot = shiraz::resources::ResourceLeaseClient::instance().acquire(
        "microphone",
        "linux_mobile",
        "pipewire:test-mic",
        "NativeTest",
        [&]() { tornDown.store(true, std::memory_order_release); },
        &revoked
    );
    std::puts("ACQUIRED");
    std::fflush(stdout);
    for (int i = 0; i < 200; ++i) {
        if (tornDown.load(std::memory_order_acquire) && revoked && revoked->load(std::memory_order_acquire)) {
            std::puts("REVOKED_AND_TORN_DOWN");
            std::fflush(stdout);
            break;
        }
        std::this_thread::sleep_for(std::chrono::milliseconds(15));
    }
    shiraz::resources::ResourceLeaseClient::instance().release(slot);
    return (tornDown.load() && revoked && revoked->load()) ? 0 : 1;
}
"#,
    )
    .unwrap();

    let compile = Command::new("c++")
        .args([
            "-std=c++17",
            "-O2",
            &format!("-I{}", repo_root.display()),
            &driver_cpp.to_string_lossy(),
            &lease_cpp.to_string_lossy(),
            "-o",
            &driver_bin.to_string_lossy(),
            "-pthread",
        ])
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "C++ driver compile failed: {}",
        String::from_utf8_lossy(&compile.stderr)
    );

    let env = test_env(tmp.path());
    let reg_dir = tmp.path().join("reg");
    let root = tmp.path().join("root");
    let host = tmp.path().join("host");
    std::fs::create_dir_all(root.join("build")).unwrap();
    std::fs::write(root.join("VERSION"), "0.363.2\n").unwrap();
    std::fs::create_dir_all(&host).unwrap();

    let daemon = ShirazDaemon::new(
        DaemonConfig {
            registry_dir: Some(reg_dir),
            prewarm_memory: false,
            aot_enabled: false,
            shiraz_root: Some(root),
            host_dir: Some(host),
            env: env.clone(),
            ..DaemonConfig::default()
        },
        tokio::runtime::Handle::current(),
    )
    .unwrap();

    let sock_path = daemon.sock_path.clone();
    let status_path = daemon.status_path.clone();
    let handle = tokio::spawn(Arc::clone(&daemon).serve_forever());
    for _ in 0..100 {
        if sock_path.exists()
            && status_path.is_file()
            && let Ok(st) = std::fs::read(&status_path)
            && let Ok(parsed) = DaemonStatus::decode_status_json(&st)
            && parsed.state == DaemonState::Ready
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let sock_c = sock_path.clone();
    let xdg_rt = env.get("XDG_RUNTIME_DIR").cloned().unwrap();
    tokio::task::spawn_blocking(move || {
        let mut child = Command::new(&driver_bin)
            .env("XDG_RUNTIME_DIR", &xdg_rt)
            .env("SHIRAZ_PACKAGE", "chat.delta")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "ACQUIRED");

        let listed = ipc_roundtrip(
            &sock_c,
            r#"{"cmd":"list_resources","package":"chat.delta"}"#,
        );
        assert_eq!(listed["connections"].as_array().unwrap().len(), 1);
        assert_eq!(listed["connections"][0]["state"], "in_use");
        assert_eq!(listed["connections"][0]["device"], "pipewire:test-mic");

        let stopped = ipc_roundtrip(
            &sock_c,
            r#"{"cmd":"stop_resource","package":"chat.delta","kind":"microphone"}"#,
        );
        assert_eq!(stopped["ok"], true);
        assert_eq!(stopped["stopped_ids"].as_array().unwrap().len(), 1);

        line.clear();
        out.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "REVOKED_AND_TORN_DOWN");
        assert!(child.wait().unwrap().success());

        for _ in 0..40 {
            let l = ipc_roundtrip(&sock_c, r#"{"cmd":"list_resources"}"#);
            if l["connections"].as_array().unwrap().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let after = ipc_roundtrip(&sock_c, r#"{"cmd":"list_resources"}"#);
        assert!(after["connections"].as_array().unwrap().is_empty());

        let shut = ipc_roundtrip(&sock_c, r#"{"cmd":"shutdown"}"#);
        assert_eq!(shut["ok"], true);
    })
    .await
    .unwrap();

    handle.await.unwrap().unwrap();
}

#[tokio::test]
async fn multi_dso_same_pid_resource_attach_routes_stop_without_false_ack() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream as StdUnixStream;

    let tmp = TempDir::new().unwrap();
    let env = test_env(tmp.path());
    let reg_dir = tmp.path().join("reg");
    let root = tmp.path().join("root");
    let host = tmp.path().join("host");
    std::fs::create_dir_all(root.join("build")).unwrap();
    std::fs::write(root.join("VERSION"), "0.363.2\n").unwrap();
    std::fs::create_dir_all(&host).unwrap();

    let daemon = ShirazDaemon::new(
        DaemonConfig {
            registry_dir: Some(reg_dir),
            prewarm_memory: false,
            aot_enabled: false,
            shiraz_root: Some(root),
            host_dir: Some(host),
            env,
            ..DaemonConfig::default()
        },
        tokio::runtime::Handle::current(),
    )
    .unwrap();

    let sock_path = daemon.sock_path.clone();
    let status_path = daemon.status_path.clone();
    let handle = tokio::spawn(Arc::clone(&daemon).serve_forever());
    for _ in 0..100 {
        if sock_path.exists()
            && status_path.is_file()
            && let Ok(st) = std::fs::read(&status_path)
            && let Ok(parsed) = DaemonStatus::decode_status_json(&st)
            && parsed.state == DaemonState::Ready
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let sock_c = sock_path.clone();
    tokio::task::spawn_blocking(move || {
        let pid = std::process::id();

        // Session A (simulates libshiraz-capture.so) attaches first and holds microphone.
        let mut sess_a_w = StdUnixStream::connect(&sock_c).unwrap();
        sess_a_w
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut sess_a_r = BufReader::new(sess_a_w.try_clone().unwrap());
        writeln!(
            sess_a_w,
            r#"{{"cmd":"resource_attach","package":"chat.delta","pid":{pid}}}"#
        )
        .unwrap();
        sess_a_w.flush().unwrap();
        let mut line = String::new();
        sess_a_r.read_line(&mut line).unwrap();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&line).unwrap()["ok"], true);

        writeln!(
            sess_a_w,
            r#"{{"op":"register","kind":"microphone","backend":"linux_mobile","device":"pipewire:mic","state":"in_use","owner_tag":"NativeCapture"}}"#
        )
        .unwrap();
        sess_a_w.flush().unwrap();
        line.clear();
        sess_a_r.read_line(&mut line).unwrap();
        let reg_a: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reg_a["ok"], true);
        let mic_id = reg_a["connection_id"].as_str().unwrap().to_owned();

        // Session B (simulates libshiraz-playback.so in the SAME PID) attaches second and holds audio_output.
        let mut sess_b_w = StdUnixStream::connect(&sock_c).unwrap();
        sess_b_w
            .set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        let mut sess_b_r = BufReader::new(sess_b_w.try_clone().unwrap());
        writeln!(
            sess_b_w,
            r#"{{"cmd":"resource_attach","package":"chat.delta","pid":{pid}}}"#
        )
        .unwrap();
        sess_b_w.flush().unwrap();
        line.clear();
        sess_b_r.read_line(&mut line).unwrap();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&line).unwrap()["ok"], true);

        writeln!(
            sess_b_w,
            r#"{{"op":"register","kind":"audio_output","backend":"linux_mobile","device":"alsa:default","state":"in_use","owner_tag":"NativePlayback"}}"#
        )
        .unwrap();
        sess_b_w.flush().unwrap();
        line.clear();
        sess_b_r.read_line(&mut line).unwrap();
        let reg_b: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reg_b["ok"], true);
        let out_id = reg_b["connection_id"].as_str().unwrap().to_owned();

        // Both connections exist and are in_use.
        let before = ipc_roundtrip(&sock_c, r#"{"cmd":"list_resources","package":"chat.delta"}"#);
        assert_eq!(before["connections"].as_array().unwrap().len(), 2);

        // Session A listener waits for stop push ONLY for mic_id; Session B must NOT receive stop.
        let mic_id_c = mic_id.clone();
        let a_thread = std::thread::spawn(move || {
            let mut push = String::new();
            sess_a_r.read_line(&mut push).unwrap();
            let push_val: serde_json::Value = serde_json::from_str(&push).unwrap();
            assert_eq!(push_val["op"], "stop");
            assert_eq!(push_val["connection_id"], mic_id_c);
            assert_eq!(push_val["kind"], "microphone");

            writeln!(
                sess_a_w,
                r#"{{"op":"stopped","connection_id":"{mic_id_c}"}}"#
            )
            .unwrap();
            sess_a_w.flush().unwrap();
            (sess_a_w, sess_a_r)
        });

        let stopped = ipc_roundtrip(
            &sock_c,
            r#"{"cmd":"stop_resource","package":"chat.delta","kind":"microphone"}"#,
        );
        assert_eq!(stopped["ok"], true);
        assert_eq!(stopped["stopped_ids"], serde_json::json!([mic_id]));
        assert!(stopped["failed"].as_array().unwrap().is_empty());

        let (sess_a_w, sess_a_r) = a_thread.join().unwrap();

        // Session B must NOT have received any stop push.
        let mut b_probe = String::new();
        let b_read = sess_b_r.read_line(&mut b_probe);
        assert!(
            b_read.is_err(),
            "Session B unexpectedly received a line on stop_resource(microphone): {b_probe}"
        );

        // Microphone is now idle; audio_output remains in_use.
        let after = ipc_roundtrip(&sock_c, r#"{"cmd":"list_resources","package":"chat.delta"}"#);
        let conns = after["connections"].as_array().unwrap();
        assert_eq!(conns.len(), 2);
        let mic_entry = conns.iter().find(|c| c["id"] == mic_id).unwrap();
        let out_entry = conns.iter().find(|c| c["id"] == out_id).unwrap();
        assert_eq!(mic_entry["state"], "idle");
        assert_eq!(out_entry["state"], "in_use");

        // Disconnecting Session B must NOT wipe Session A's remaining connection.
        drop(sess_b_r);
        drop(sess_b_w);
        for _ in 0..40 {
            let l = ipc_roundtrip(&sock_c, r#"{"cmd":"list_resources"}"#);
            if l["connections"].as_array().unwrap().len() == 1 {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let after_b_drop = ipc_roundtrip(&sock_c, r#"{"cmd":"list_resources"}"#);
        let rem = after_b_drop["connections"].as_array().unwrap();
        assert_eq!(rem.len(), 1);
        assert_eq!(rem[0]["id"], mic_id);

        drop(sess_a_r);
        drop(sess_a_w);
        let shut = ipc_roundtrip(&sock_c, r#"{"cmd":"shutdown"}"#);
        assert_eq!(shut["ok"], true);
    })
    .await
    .unwrap();

    handle.await.unwrap().unwrap();
}

#[tokio::test]
async fn native_multi_dso_rtld_local_and_ogg_opus_eos_preskip_check() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};

    let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let lease_cpp = repo_root.join("native/backends/common/resource_lease.cpp");
    let opus_cpp = repo_root.join("native/backends/common/ogg_opus_muxer.cpp");

    let tmp = TempDir::new().unwrap();
    let dso_a_cpp = tmp.path().join("dso_a.cpp");
    let dso_b_cpp = tmp.path().join("dso_b.cpp");
    let host_cpp = tmp.path().join("host.cpp");
    let dso_a_so = tmp.path().join("libdso_a.so");
    let dso_b_so = tmp.path().join("libdso_b.so");
    let host_bin = tmp.path().join("host_driver");

    std::fs::write(
        &dso_a_cpp,
        r#"
#include "native/backends/common/resource_lease.hpp"
#include <atomic>
#include <cstdint>
#include <memory>

static std::atomic<bool> g_stopped{false};
static std::shared_ptr<std::atomic<bool>> g_revoked;
static std::uint64_t g_slot = 0;

extern "C" void dso_a_acquire() {
    g_slot = shiraz::resources::ResourceLeaseClient::instance().acquire(
        "microphone", "linux_mobile", "pipewire:mic", "DsoA",
        []() { g_stopped.store(true, std::memory_order_release); },
        &g_revoked);
}
extern "C" bool dso_a_is_stopped() {
    return g_stopped.load(std::memory_order_acquire) && g_revoked && g_revoked->load(std::memory_order_acquire);
}
extern "C" void dso_a_release() {
    shiraz::resources::ResourceLeaseClient::instance().release(g_slot);
}
"#,
    )
    .unwrap();

    std::fs::write(
        &dso_b_cpp,
        r#"
#include "native/backends/common/resource_lease.hpp"
#include <atomic>
#include <cstdint>
#include <memory>

static std::atomic<bool> g_stopped{false};
static std::shared_ptr<std::atomic<bool>> g_revoked;
static std::uint64_t g_slot = 0;

extern "C" void dso_b_acquire() {
    g_slot = shiraz::resources::ResourceLeaseClient::instance().acquire(
        "audio_output", "linux_mobile", "alsa:default", "DsoB",
        []() { g_stopped.store(true, std::memory_order_release); },
        &g_revoked);
}
extern "C" bool dso_b_is_stopped() {
    return g_stopped.load(std::memory_order_acquire) || (g_revoked && g_revoked->load(std::memory_order_acquire));
}
extern "C" void dso_b_release() {
    shiraz::resources::ResourceLeaseClient::instance().release(g_slot);
}
"#,
    )
    .unwrap();

    std::fs::write(
        &host_cpp,
        r#"
#include "native/backends/common/ogg_opus_muxer.hpp"
#include <cassert>
#include <chrono>
#include <cstdio>
#include <dlfcn.h>
#include <thread>
#include <vector>

static void check_ogg_eos_and_granule() {
    if (!shiraz::media::OggOpusEncoder::isAvailable())
        return;
    shiraz::media::OggOpusEncoder enc(48000, 1, 32000);
    std::vector<std::uint8_t> bytes;
    auto h = enc.startStream();
    bytes.insert(bytes.end(), h.begin(), h.end());
    std::vector<std::int16_t> pcm(960 * 5, 1000); // exact multiple of 960 (pending48k empty!)
    auto b = enc.encodePcm16(pcm.data(), pcm.size());
    bytes.insert(bytes.end(), b.begin(), b.end());
    auto f = enc.finishStream();
    bytes.insert(bytes.end(), f.begin(), f.end());

    // Walk OggS pages and assert last page has EOS (0x04) and granule >= 4800 + 312.
    std::size_t pos = 0;
    std::uint8_t lastHtype = 0;
    std::uint64_t lastGran = 0;
    while (pos + 27 <= bytes.size()) {
        assert(bytes[pos] == 'O' && bytes[pos + 1] == 'g' && bytes[pos + 2] == 'g' && bytes[pos + 3] == 'S');
        lastHtype = bytes[pos + 5];
        lastGran = 0;
        for (int i = 0; i < 8; ++i)
            lastGran |= static_cast<std::uint64_t>(bytes[pos + 6 + i]) << (8 * i);
        std::size_t nseg = bytes[pos + 26];
        std::size_t body = 0;
        for (std::size_t i = 0; i < nseg; ++i)
            body += bytes[pos + 27 + i];
        pos += 27 + nseg + body;
    }
    assert(pos == bytes.size());
    assert((lastHtype & 0x04u) != 0);
    assert(lastGran == 4800 + 312);
}

int main(int argc, char** argv) {
    assert(argc == 3);
    check_ogg_eos_and_granule();

    void* ha = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    void* hb = dlopen(argv[2], RTLD_NOW | RTLD_LOCAL);
    assert(ha && hb);

    auto a_acq = reinterpret_cast<void(*)()>(dlsym(ha, "dso_a_acquire"));
    auto a_chk = reinterpret_cast<bool(*)()>(dlsym(ha, "dso_a_is_stopped"));
    auto a_rel = reinterpret_cast<void(*)()>(dlsym(ha, "dso_a_release"));
    auto b_acq = reinterpret_cast<void(*)()>(dlsym(hb, "dso_b_acquire"));
    auto b_chk = reinterpret_cast<bool(*)()>(dlsym(hb, "dso_b_is_stopped"));
    auto b_rel = reinterpret_cast<void(*)()>(dlsym(hb, "dso_b_release"));

    a_acq();
    b_acq();
    std::puts("BOTH_ACQUIRED");
    std::fflush(stdout);

    for (int i = 0; i < 200; ++i) {
        if (a_chk()) {
            assert(!b_chk());
            std::puts("A_STOPPED_B_ALIVE");
            std::fflush(stdout);
            break;
        }
        std::this_thread::sleep_for(std::chrono::milliseconds(15));
    }
    assert(a_chk());
    assert(!b_chk());
    a_rel();
    b_rel();
    dlclose(hb);
    dlclose(ha);
    return 0;
}
"#,
    )
    .unwrap();

    for (src, dst) in [(&dso_a_cpp, &dso_a_so), (&dso_b_cpp, &dso_b_so)] {
        let out = Command::new("c++")
            .args([
                "-std=c++17",
                "-O2",
                "-fPIC",
                "-shared",
                &format!("-I{}", repo_root.display()),
                &src.to_string_lossy(),
                &lease_cpp.to_string_lossy(),
                "-o",
                &dst.to_string_lossy(),
                "-pthread",
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "DSO compile failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    let host_out = Command::new("c++")
        .args([
            "-std=c++17",
            "-O2",
            &format!("-I{}", repo_root.display()),
            &host_cpp.to_string_lossy(),
            &opus_cpp.to_string_lossy(),
            "-o",
            &host_bin.to_string_lossy(),
            "-pthread",
            "-ldl",
        ])
        .output()
        .unwrap();
    assert!(
        host_out.status.success(),
        "Host compile failed: {}",
        String::from_utf8_lossy(&host_out.stderr)
    );

    let env = test_env(tmp.path());
    let reg_dir = tmp.path().join("reg");
    let root = tmp.path().join("root");
    let host = tmp.path().join("host");
    std::fs::create_dir_all(root.join("build")).unwrap();
    std::fs::write(root.join("VERSION"), "0.363.2\n").unwrap();
    std::fs::create_dir_all(&host).unwrap();

    let daemon = ShirazDaemon::new(
        DaemonConfig {
            registry_dir: Some(reg_dir),
            prewarm_memory: false,
            aot_enabled: false,
            shiraz_root: Some(root),
            host_dir: Some(host),
            env: env.clone(),
            ..DaemonConfig::default()
        },
        tokio::runtime::Handle::current(),
    )
    .unwrap();

    let sock_path = daemon.sock_path.clone();
    let status_path = daemon.status_path.clone();
    let handle = tokio::spawn(Arc::clone(&daemon).serve_forever());
    for _ in 0..100 {
        if sock_path.exists()
            && status_path.is_file()
            && let Ok(st) = std::fs::read(&status_path)
            && let Ok(parsed) = DaemonStatus::decode_status_json(&st)
            && parsed.state == DaemonState::Ready
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let sock_c = sock_path.clone();
    let xdg_rt = env.get("XDG_RUNTIME_DIR").cloned().unwrap();
    let a_arg = dso_a_so.to_string_lossy().into_owned();
    let b_arg = dso_b_so.to_string_lossy().into_owned();
    tokio::task::spawn_blocking(move || {
        let mut child = Command::new(&host_bin)
            .args([&a_arg, &b_arg])
            .env("XDG_RUNTIME_DIR", &xdg_rt)
            .env("SHIRAZ_PACKAGE", "chat.delta")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        out.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "BOTH_ACQUIRED");

        let stopped = ipc_roundtrip(
            &sock_c,
            r#"{"cmd":"stop_resource","package":"chat.delta","kind":"microphone"}"#,
        );
        assert_eq!(stopped["ok"], true);
        assert_eq!(stopped["stopped_ids"].as_array().unwrap().len(), 1);
        assert!(stopped["failed"].as_array().unwrap().is_empty());

        line.clear();
        out.read_line(&mut line).unwrap();
        assert_eq!(line.trim(), "A_STOPPED_B_ALIVE");
        assert!(child.wait().unwrap().success());

        let shut = ipc_roundtrip(&sock_c, r#"{"cmd":"shutdown"}"#);
        assert_eq!(shut["ok"], true);
    })
    .await
    .unwrap();

    handle.await.unwrap().unwrap();
}
