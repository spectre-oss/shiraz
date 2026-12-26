// SPDX-License-Identifier: GPL-3.0-only
//! Unit and integration tests for `shiraz-art`.

#[path = "../../../../tests/fixtures/framework.rs"]
mod framework;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use shiraz_apk::inspect_apk_path;
use shiraz_art::art_command::{
    DirectActivityOptions, LaunchCommandSpec, activity_process_name, app_data_path,
    art_execution_options, explicit_activity, launch_command, prepare_direct_activity,
    runtime_inputs,
};
use shiraz_art::art_runner::{
    LaunchTargetKind, RunActivityOptions, art_sandbox_max_processes, run_activity,
};
use shiraz_art::diagnostics::{
    failure_log_tail, missing_framework_class, missing_framework_method,
};
use shiraz_art::native_payload::extract_native;
use shiraz_art::profile::{
    native_build_environment, profile_environment, selected_device_profile_for_abi,
    validate_device_profile_for_abi,
};
use shiraz_art::session_locks::{package_session, package_timestamps};
use shiraz_art::warm_pool::{
    DirectProcessControl, WarmArtPool, build_standby_command, warm_pool_available,
};
use shiraz_types::{Abi, HostOs, LogLevel, PackageName, SandboxPolicy};
use zip::write::SimpleFileOptions;

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .expect("repo root")
}

#[test]
fn standalone_data_survives_runtime_changes_and_respects_confinement() {
    let tmp = tempfile::tempdir().unwrap();
    let first = tmp.path().join("runtime-a");
    let next = tmp.path().join("runtime-b");
    let state = tmp.path().join("state");
    let mut env = BTreeMap::new();
    assert_eq!(
        app_data_path(&first, "org.example", &env).unwrap(),
        first.join("data/apps/org.example")
    );
    env.insert("SHIRAZ_DATA_ROOT".into(), state.display().to_string());
    let data = app_data_path(&first, "org.example", &env).unwrap();
    assert_eq!(data, state.join("data/apps/org.example"));
    assert_eq!(app_data_path(&next, "org.example", &env).unwrap(), data);
    assert!(app_data_path(&next, "../other", &env).is_err());
    fs::create_dir_all(&state).unwrap();
    std::os::unix::fs::symlink(&first, state.join("data")).unwrap();
    assert!(app_data_path(&next, "org.example", &env).is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn isolated_apps_use_private_metadata_paths_and_require_direct_sandboxed_runs() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let state = root.join("state");
    let env = BTreeMap::from([("SHIRAZ_DATA_ROOT".into(), state.display().to_string())]);

    for package in ["com.twitter.android", "com.instagram.android"] {
        let apk = root.join(format!("{package}.apk"));
        build_test_apk(&apk, package, &[]);
        let report = inspect_apk_path(&apk, true).unwrap();
        assert_eq!(
            app_data_path(root, &report.manifest.package, &env).unwrap(),
            state.join("data/isolated/apps").join(package)
        );

        let mut opts =
            RunActivityOptions::for_launcher(root.to_owned(), root.join("host"), apk, report);
        assert!(
            run_activity(&opts)
                .unwrap_err()
                .to_string()
                .contains("Linux sandbox")
        );
        opts.sandbox = true;
        opts.registry = Some(root.join("registry"));
        assert!(
            run_activity(&opts)
                .unwrap_err()
                .to_string()
                .contains("direct run")
        );
    }
}

fn minimal_dex() -> Vec<u8> {
    let mut dex = vec![0u8; 112];
    dex[0..8].copy_from_slice(b"dex\n035\0");
    dex[32..36].copy_from_slice(&112u32.to_le_bytes());
    dex[36..40].copy_from_slice(&112u32.to_le_bytes());
    dex[40..44].copy_from_slice(&0x12345678u32.to_le_bytes());
    dex
}

fn minimal_elf64_et_dyn(machine: u16) -> Vec<u8> {
    // Valid ELF64 LE ET_DYN with 0 section headers, 1 PT_LOAD or minimal valid header
    // matching `shiraz_apk::inspect_elf` requirements.
    let mut elf = vec![0u8; 128];
    elf[0..6].copy_from_slice(b"\x7fELF\x02\x01");
    elf[6] = 1; // EV_CURRENT
    elf[16..18].copy_from_slice(&3u16.to_le_bytes()); // ET_DYN
    elf[18..20].copy_from_slice(&machine.to_le_bytes());
    elf[20..24].copy_from_slice(&1u32.to_le_bytes()); // e_version
    elf[52..54].copy_from_slice(&64u16.to_le_bytes()); // e_ehsize
    elf[54..56].copy_from_slice(&56u16.to_le_bytes()); // e_phentsize
    elf[58..60].copy_from_slice(&64u16.to_le_bytes()); // e_shentsize
    elf
}

fn build_test_apk(path: &Path, package: &str, extra: &[(&str, &[u8], Option<u32>)]) {
    let manifest_xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
        <manifest xmlns:android=\"http://schemas.android.com/apk/res/android\" \
        package=\"{package}\" android:versionCode=\"1\" android:versionName=\"1.0\">\
        <uses-sdk android:minSdkVersion=\"24\" android:targetSdkVersion=\"27\" />\
        <application android:label=\"TestApp\">\
        <activity android:name=\".Main\" android:exported=\"true\">\
        <intent-filter>\
        <action android:name=\"android.intent.action.MAIN\" />\
        <category android:name=\"android.intent.category.LAUNCHER\" />\
        </intent-filter>\
        </activity>\
        </application>\
        </manifest>"
    );
    let file = File::create(path).expect("create apk");
    let mut zw = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zw.start_file("AndroidManifest.xml", opts)
        .expect("manifest");
    zw.write_all(manifest_xml.as_bytes())
        .expect("write manifest");
    zw.start_file("classes.dex", opts).expect("dex");
    zw.write_all(&minimal_dex()).expect("write dex");
    for (name, bytes, mode) in extra {
        let mut entry_opts = opts;
        if let Some(m) = mode {
            entry_opts = entry_opts.unix_permissions(*m);
        }
        zw.start_file(*name, entry_opts).expect("extra");
        zw.write_all(bytes).expect("write extra");
    }
    zw.finish().expect("finish zip");
}

fn build_mock_art_tree(root: &Path, host: &Path, system: HostOs) {
    fs::write(root.join("VERSION"), "9.9.9\n").expect("version");
    let inputs = runtime_inputs(system, root, host, "jit").expect("runtime_inputs");
    for p in inputs.required {
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("mkdir");
        }
        fs::write(&p, b"stub").expect("write stub");
    }
    framework::write(root);
    fs::create_dir_all(host.join("bin")).expect("bin");
    fs::write(host.join("bin/dex2oat"), b"stub").expect("dex2oat");
}

#[test]
fn test_art_execution_options_modes() {
    assert_eq!(
        art_execution_options("interpreter").expect("interp"),
        vec!["-Xint", "-Xusejit:false"]
    );
    assert_eq!(
        art_execution_options("jit").expect("jit"),
        vec!["-Xusejit:true"]
    );
    assert!(art_execution_options("aot").is_err());
}

#[test]
fn test_launch_command_linux_env_and_loader_wrapping() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let host = root.join("context/art_standalone/out/host/linux-x86");
    build_mock_art_tree(root, &host, HostOs::Linux);

    let loader = root.join("ld-linux.so.2");
    fs::write(&loader, b"elf").expect("loader");

    let work = root.join("build/runs/work");
    let data = root.join("data/apps/sample.app");
    let app_lib = work.join("app_lib");
    let metadata = work.join("application.properties");

    let mut environ = BTreeMap::new();
    environ.insert("PATH".to_owned(), "/usr/bin:/bin".to_owned());
    environ.insert("SDL_VIDEODRIVER".to_owned(), "wayland".to_owned());
    environ.insert("SDL_RENDER_DRIVER".to_owned(), "opengles2".to_owned());
    environ.insert("SHIRAZ_FORM_FACTOR".to_owned(), "mobile".to_owned());
    environ.insert(
        "SDL_VIDEO_WAYLAND_WMCLASS".to_owned(),
        "sample.app.Shiraz".to_owned(),
    );
    environ.insert(
        "SHIRAZ_DESKTOP_ENTRY".to_owned(),
        "sample.app.Shiraz".to_owned(),
    );
    environ.insert("SHIRAZ_FAST_GC".to_owned(), "1".to_owned());
    environ.insert("SHIRAZ_ART_HEAP_MB".to_owned(), "256".to_owned());
    environ.insert("SHIRAZ_ART_INIT_HEAP_MB".to_owned(), "64".to_owned());
    environ.insert("SHIRAZ_CHECK_JNI".to_owned(), "0".to_owned());
    environ.insert("SHIRAZ_TRACE_AOT".to_owned(), "1".to_owned());
    environ.insert(
        "SHIRAZ_JAVA_TRUST_STORE".to_owned(),
        "/etc/ssl/cacerts.jks".to_owned(),
    );
    environ.insert(
        "SHIRAZ_RUNTIME_LOADER".to_owned(),
        loader.to_string_lossy().into_owned(),
    );
    environ.insert(
        "SHIRAZ_PREPEND_LIBRARY_PATH".to_owned(),
        "/nix/store/core/lib".to_owned(),
    );

    let spec = LaunchCommandSpec {
        system: HostOs::Linux,
        root: root.to_path_buf(),
        host: host.clone(),
        environ,
        vm: host.join("bin/dalvikvm64"),
        classpath: "fw.jar:app.apk".to_owned(),
        framework_resources: root.join("build/framework-res/framework-res.apk"),
        work,
        data,
        app_lib,
        metadata,
        package: "sample.app".to_owned(),
        app: "android.app.Application".to_owned(),
        activity: "sample.app.Main".to_owned(),
        width: 480,
        height: 800,
        frames: None,
        snapshot: None,
        log_level: LogLevel::Info,
        execution_options: vec!["-Xusejit:true".to_owned()],
        version: "9.9.9".to_owned(),
        machine: Some("x86_64".to_owned()),
        ..LaunchCommandSpec::default()
    };

    let (cmd, env) = launch_command(&spec).expect("launch_command");
    let mut direct = spec.clone();
    direct.environ.remove("SHIRAZ_DESKTOP_ENTRY");
    direct
        .environ
        .insert("SDL_VIDEO_WAYLAND_WMCLASS".into(), "stale.launcher".into());
    let (_, window) = launch_command(&direct).unwrap();
    assert_eq!(window["SDL_VIDEO_WAYLAND_WMCLASS"], "sample.app.Shiraz");
    assert_eq!(window["SHIRAZ_DESKTOP_ENTRY"], "sample.app.Shiraz");
    assert_eq!(window["SHIRAZ_PACKAGE"], "sample.app");
    assert_eq!(cmd[0], loader.to_string_lossy());
    assert_eq!(cmd[1], "--library-path");
    assert!(cmd[2].starts_with("/nix/store/core/lib:"));
    assert_eq!(cmd[3], "--preload");
    assert!(cmd[4].contains("libshiraz-android-process.so"));
    let host_bridge = root.join("build/digitalis-host");
    fs::create_dir_all(host_bridge.join("rust")).unwrap();
    fs::write(root.join("build/libshiraz_android_process.so"), b"rust").unwrap();
    let mut arm = spec.clone();
    arm.digitalis = Some(host_bridge.join("libberberis_arm64.so"));
    arm.environ.insert("SHIRAZ_USE_SDK".into(), "33".into());
    let (arm_cmd, arm_env) = launch_command(&arm).unwrap();
    assert!(arm_cmd[4].contains("libshiraz_android_process.so"));
    assert!(!arm_cmd[4].contains("libshiraz-android-process.so"));
    assert!(arm_cmd[2].starts_with(&format!(
        "/nix/store/core/lib:{0}/rust:{0}:",
        host_bridge.display()
    )));
    assert!(!std::env::split_paths(&arm_cmd[2]).any(|path| path == arm.app_lib));
    assert_eq!(
        arm_env["BERBERIS_GUEST_LD_LIBRARY_PATH"],
        arm.app_lib.to_string_lossy()
    );
    assert_eq!(
        arm_env["SHIRAZ_DIGITALIS_BASE_LIBC"],
        host_bridge
            .join("libberberis_proxy_libc.so")
            .to_string_lossy()
    );
    assert_eq!(arm_env["SHIRAZ_ANDROID_RELEASE"], "13");
    assert_eq!(arm_env["SHIRAZ_USE_SDK"], "33");
    assert!(
        arm_cmd
            .iter()
            .any(|arg| arg == "-Dshiraz.guestAbi=arm64-v8a")
    );
    assert!(!env.contains_key("BERBERIS_GUEST_LD_LIBRARY_PATH"));

    assert!(cmd.contains(&"-Xms64m".to_owned()));
    assert!(cmd.contains(&"-Xmx256m".to_owned()));
    assert!(cmd.contains(&"-Xgc:CMS".to_owned()));
    assert!(cmd.contains(&"-verbose:oat".to_owned()));
    assert!(cmd.contains(&"-Djavax.net.ssl.trustStore=/etc/ssl/cacerts.jks".to_owned()));
    assert!(!cmd.contains(&"-Xcheck:jni".to_owned()));
    assert!(!env.contains_key("LD_LIBRARY_PATH"));
    assert!(!env.contains_key("LD_PRELOAD"));
    assert!(!env.contains_key("SDL_VIDEODRIVER"));
    assert_eq!(
        env.get("SHIRAZ_HOST_SDL_VIDEODRIVER").map(String::as_str),
        Some("wayland")
    );
    assert_eq!(
        env.get("SHIRAZ_HOST_SDL_RENDER_DRIVER").map(String::as_str),
        Some("opengles2")
    );
    assert_eq!(
        env.get("SHIRAZ_FORM_FACTOR").map(String::as_str),
        Some("mobile")
    );
    assert_eq!(
        env.get("SDL_VIDEO_WAYLAND_WMCLASS").map(String::as_str),
        Some("sample.app.Shiraz")
    );
    assert_eq!(
        env.get("SHIRAZ_DESKTOP_ENTRY").map(String::as_str),
        Some("sample.app.Shiraz")
    );
}

#[test]
fn map_buffer_defaults_are_scoped_to_large_intel_maps() {
    let mut spec = LaunchCommandSpec {
        system: HostOs::Linux,
        package: "net.osmand.plus".to_owned(),
        width: 1920,
        height: 1080,
        ..LaunchCommandSpec::default()
    };
    let driver = "MESA_LOADER_DRIVER_OVERRIDE".to_owned();
    let setting = |spec: &LaunchCommandSpec| {
        launch_command(spec)
            .expect("map command")
            .1
            .remove("bo_reuse")
    };
    spec.environ.insert(driver.clone(), "iris".to_owned());
    assert_eq!(setting(&spec).as_deref(), Some("0"));
    spec.environ.insert("bo_reuse".to_owned(), "1".to_owned());
    assert_eq!(setting(&spec).as_deref(), Some("1"));
    spec.environ.remove("bo_reuse");
    spec.environ.insert(driver.clone(), "radeonsi".to_owned());
    assert_eq!(setting(&spec), None);
    spec.environ.insert(driver, "iris".to_owned());
    spec.width = 400;
    assert_eq!(setting(&spec), None);
    spec.width = 1920;
    spec.package = "net.osmand.unrelated".to_owned();
    assert_eq!(setting(&spec), None);
}

#[test]
fn test_device_profile_validation_and_persistence() {
    let repo = repo_root();
    let x86_tmpl = repo.join("config/app.properties");
    let arm_tmpl = repo.join("config/app-arm64.properties");

    let parsed_x86 =
        validate_device_profile_for_abi(&x86_tmpl, Some(Abi::X86_64)).expect("x86 profile");
    assert_eq!(parsed_x86.get("build.abi"), Some("x86_64"));
    assert!(validate_device_profile_for_abi(&x86_tmpl, Some(Abi::Arm64V8a)).is_err());

    let parsed_arm =
        validate_device_profile_for_abi(&arm_tmpl, Some(Abi::Arm64V8a)).expect("arm profile");
    assert_eq!(parsed_arm.get("build.abi"), Some("arm64-v8a"));

    let tmp = tempfile::tempdir().expect("tempdir");
    let mut env = BTreeMap::new();
    env.insert(
        "XDG_CONFIG_HOME".to_owned(),
        tmp.path().to_string_lossy().into_owned(),
    );

    let p1 = selected_device_profile_for_abi(
        "org.example.app",
        Some(&x86_tmpl),
        &repo,
        &env,
        Some(Abi::X86_64),
    )
    .expect("select")
    .expect("some");
    let p2 =
        selected_device_profile_for_abi("org.example.app", None, &repo, &env, Some(Abi::X86_64))
            .expect("reuse")
            .expect("some");
    assert_eq!(p1, p2);
    assert_eq!(
        fs::metadata(&p1).expect("meta").permissions().mode() & 0o777,
        0o600
    );

    let stored = validate_device_profile_for_abi(&p1, Some(Abi::X86_64)).expect("valid stored");
    assert_ne!(
        stored.get("settings.androidId"),
        parsed_x86.get("settings.androidId")
    );
    assert_ne!(stored.get("build.serial"), parsed_x86.get("build.serial"));

    // Outside config/ rejected
    let outside = tmp.path().join("outside.properties");
    fs::copy(&x86_tmpl, &outside).expect("copy");
    assert!(
        selected_device_profile_for_abi(
            "org.other.app",
            Some(&outside),
            &repo,
            &env,
            Some(Abi::X86_64)
        )
        .is_err()
    );

    let build_env = native_build_environment(stored.values(), "0.363.2", "x86_64");
    assert_eq!(
        build_env.get("SHIRAZ_ANDROID_MANUFACTURER"),
        stored
            .get("build.manufacturer")
            .map(|s| s.to_owned())
            .as_ref()
    );
    let mut prof_env = BTreeMap::new();
    profile_environment(&mut prof_env, stored.values(), "0.363.2");
    assert!(prof_env.contains_key("SHIRAZ_ANDROID_FINGERPRINT"));
}

// A mock VM forked by another test may still hold our CLOEXEC file
// description until exec. Only wait after dropping all local session guards.
fn wait_for_session_release(data: &Path) {
    let file = File::open(data.join(".session.lock")).expect("session file");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        match file.try_lock() {
            Ok(()) => return file.unlock().expect("release test lock"),
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(err) => panic!("previous test session did not release its lock: {err}"),
        }
    }
}

#[test]
fn test_package_session_locks_and_timestamps() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let data = tmp.path();
    let d1 = "a".repeat(64);
    let d2 = "b".repeat(64);

    let g1 = package_session(data, &d1, Some("test.app")).expect("first");
    let g2 = package_session(data, &d1, Some("test.app:worker")).expect("second");
    assert_eq!(g1.timestamps(), g2.timestamps());
    assert!(package_session(data, &d1, Some("test.app")).is_err());
    assert!(package_session(data, &d2, Some("test.app:new")).is_err());
    assert!(package_session(data, &d1, None).is_err());
    drop(g2);
    drop(g1);

    wait_for_session_release(data);
    let g3 = package_session(data, &d2, Some("test.app")).expect("upgraded");
    assert!(g3.timestamps().last_update_time > 0);
    drop(g3);

    // Malformed timestamp file stays untouched and fails
    let ts_path = data.join(".package-install.json");
    fs::write(&ts_path, "{}").expect("corrupt");
    assert!(package_timestamps(data, &d1).is_err());
    assert_eq!(fs::read_to_string(&ts_path).expect("read"), "{}");
}

#[test]
fn test_extract_native_rejects_symlinks_and_reserved_and_accepts_elf() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let elf_x86 = minimal_elf64_et_dyn(62);
    let apk_ok = tmp.path().join("ok.apk");
    build_test_apk(
        &apk_ok,
        "org.native.ok",
        &[("lib/x86_64/libdemo.so", &elf_x86, None)],
    );
    let dest = tmp.path().join("out_libs");
    let extracted = extract_native(&apk_ok, &dest, "x86_64", None).expect("extract");
    assert_eq!(extracted.len(), 1);
    assert_eq!(extracted[0].name, "libdemo.so");
    assert_eq!(fs::read(dest.join("libdemo.so")).expect("read"), elf_x86);

    // Symlink rejected
    let apk_sym = tmp.path().join("sym.apk");
    {
        let file = File::create(&apk_sym).expect("create sym apk");
        let mut zw = zip::ZipWriter::new(file);
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zw.add_symlink("lib/x86_64/libalias.so", "/etc/passwd", opts)
            .expect("add symlink");
        zw.finish().expect("finish sym zip");
    }
    assert!(extract_native(&apk_sym, &tmp.path().join("sym_out"), "x86_64", None).is_err());

    // Reserved rejected
    let apk_res = tmp.path().join("res.apk");
    build_test_apk(
        &apk_res,
        "org.native.res",
        &[("lib/x86_64/libc.so", &elf_x86, None)],
    );
    assert!(extract_native(&apk_res, &tmp.path().join("res_out"), "x86_64", None).is_err());
}

#[test]
fn test_diagnostics_parsing() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let log = tmp.path().join("stderr.log");
    fs::write(
        &log,
        "noise\nSHIRAZ_RUNTIME_FATAL\n\
        Exception in thread \"main\" java.lang.NoSuchMethodError: No virtual method foo(I)V in class Landroid/app/Activity;\n\
        \tat bar(Bar.java:1)\n\
        \tSuppressed: java.lang.IllegalStateException: ignored\n\
        \t\tat sup(Sup.java:2)\n",
    )
    .expect("write log");

    let tail = failure_log_tail(&log).expect("tail");
    assert!(!tail.contains("Suppressed:"));
    assert!(!tail.contains("noise"));
    assert_eq!(
        missing_framework_method(&log).expect("method"),
        Some("android.app.Activity->foo(I)V".to_owned())
    );

    let log_cls = tmp.path().join("stderr_cls.log");
    fs::write(
        &log_cls,
        "java.lang.NoClassDefFoundError: Failed resolution of: Landroid/os/PersistableBundle;\n",
    )
    .expect("write cls");
    assert_eq!(
        missing_framework_class(&log_cls).expect("cls"),
        Some("android.os.PersistableBundle".to_owned())
    );
}

#[test]
fn test_warm_pool_standby_defaults_and_live_seqpacket_scm_rights() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let host = root.join("context/art_standalone/out/host/linux-x86");
    build_mock_art_tree(root, &host, HostOs::Linux);
    fs::write(root.join("build/libshiraz-warm-pool.so"), b"elf").expect("wp so");
    assert!(warm_pool_available(root, Some(HostOs::Linux)));

    let (cmd, _env) = build_standby_command(root, &host, None, None, 7, Some(HostOs::Linux))
        .expect("standby cmd");
    assert!(cmd.contains(&"-Xgc:CMS".to_owned()));
    assert!(!cmd.contains(&"-Xcheck:jni".to_owned()));
    assert!(cmd.contains(&"shiraz.runtime.WarmPoolRunner".to_owned()));
    assert!(cmd.contains(&"7".to_owned()));
    assert_eq!(
        cmd.last().map(String::as_str),
        Some("shiraz.runtime.ActivityRunner")
    );

    // Live SOCK_SEQPACKET + READY\n + SCM_RIGHTS [broker_fd, stdout_fd, stderr_fd]
    let py_script = r#"
import array, os, socket, struct, sys
fd = int(sys.argv[1])
sock = socket.socket(fileno=fd)
sock.send(b"READY\n")
data, ancdata, _, _ = sock.recvmsg(65536, socket.CMSG_SPACE(3 * 4))
fds = []
for cmsg_level, cmsg_type, cmsg_data in ancdata:
    if cmsg_level == socket.SOL_SOCKET and cmsg_type == socket.SCM_RIGHTS:
        arr = array.array("i")
        arr.frombytes(cmsg_data[:len(cmsg_data) - (len(cmsg_data) % arr.itemsize)])
        fds.extend(arr)
assert len(fds) == 3, fds
os.write(fds[1], b"WARM_OK:" + str(len(data)).encode())
for f in fds:
    os.close(f)
sock.close()
"#;
    let script_path = root.join("standby_mock.py");
    fs::write(&script_path, py_script).expect("write py");

    let on_ready_flag = Arc::new(AtomicBool::new(false));
    let flag_clone = Arc::clone(&on_ready_flag);
    let script_clone = script_path.clone();
    let pool = WarmArtPool::with_command_builder(
        root.to_path_buf(),
        host,
        None,
        Duration::from_secs(60),
        Some(Arc::new(move || {
            flag_clone.store(true, Ordering::Release);
        })),
        Some(Arc::new(move |_r, _h, _a, control_fd| {
            Ok((
                vec![
                    "python3".to_owned(),
                    script_clone.to_string_lossy().into_owned(),
                    control_fd.to_string(),
                ],
                BTreeMap::from([("PATH".into(), std::env::var("PATH").unwrap())]),
            ))
        })),
    );
    pool.spawn_standby_sync().expect("spawn standby");
    assert!(pool.ready());
    assert!(on_ready_flag.load(Ordering::Acquire));

    let (broker_a, _broker_b) = UnixStream::pair().expect("broker pair");
    let out_file = root.join("app_stdout.log");
    let err_file = root.join("app_stderr.log");
    let out_f = File::create(&out_file).expect("out");
    let err_f = File::create(&err_file).expect("err");

    let mut child = pool
        .claim_and_dispatch(
            &root.join("data"),
            &root.join("lib"),
            &root.join("app.apk"),
            vec![("SHIRAZ_TEST".to_owned(), "1".to_owned())],
            vec![("log.tag".to_owned(), "INFO".to_owned())],
            vec!["org.example.app".to_owned()],
            broker_a.as_fd(),
            out_f.as_fd(),
            err_f.as_fd(),
        )
        .expect("claim_and_dispatch");
    let status = child.wait().expect("wait");
    assert!(status.success());
    let written = fs::read_to_string(&out_file).expect("read out");
    assert!(written.starts_with("WARM_OK:"), "got {written}");
    pool.close();
}

#[test]
fn test_direct_process_control_and_rlimit_nproc_headroom() {
    let dpc = DirectProcessControl::new(999_999_999);
    assert_eq!(dpc.reported_pid(), Some(999_999_999));
    assert!(dpc.terminate(123).is_err());
    dpc.terminate(999_999_999).expect("esrch ok");
    assert!(dpc.group_termination_requested());
    dpc.close();
    assert_eq!(dpc.reported_pid(), None);

    // SandboxPolicy default stays 32, while art_sandbox_max_processes scales for live ART
    let pkg = PackageName::parse("org.example.app").expect("pkg");
    let pol = SandboxPolicy::new(pkg, "/tmp/d".to_owned(), "/tmp/c".to_owned()).expect("pol");
    assert_eq!(pol.max_processes, 32);

    let max_procs = art_sandbox_max_processes(&BTreeMap::new());
    assert!(max_procs >= 512 || max_procs > 0);
    let mut env = BTreeMap::new();
    env.insert("SHIRAZ_SANDBOX_MAX_PROCESSES".to_owned(), "777".to_owned());
    assert_eq!(art_sandbox_max_processes(&env), 777);
}

#[test]
fn test_prepare_direct_activity_and_manifest_helpers() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let host = root.join("context/art_standalone/out/host/linux-x86");
    build_mock_art_tree(root, &host, HostOs::Linux);

    let apk = root.join("app.apk");
    build_test_apk(&apk, "org.direct.app", &[]);
    let report = inspect_apk_path(&apk, true).expect("inspect");

    assert_eq!(
        activity_process_name(&report.manifest, "org.direct.app.Main").expect("proc"),
        "org.direct.app"
    );
    assert_eq!(
        explicit_activity(&report.manifest, "org.direct.app.Main").expect("explicit"),
        "org.direct.app.Main"
    );

    let (broker_a, _broker_b) = UnixStream::pair().expect("pair");
    let mut env = BTreeMap::new();
    env.insert(
        "XDG_CONFIG_HOME".to_owned(),
        root.join("cfg").to_string_lossy().into_owned(),
    );
    let mut launch = DirectActivityOptions {
        root: root.to_path_buf(),
        host,
        apk,
        report,
        broker_fd: broker_a.as_raw_fd(),
        package_uid: 10001,
        width: 360,
        height: 640,
        frames: Some(5),
        snapshot: None,
        log_level: LogLevel::Info,
        device_profile: None,
        environ: env,
        system: Some(HostOs::Linux),
        machine: Some("x86_64".to_owned()),
    };
    let prep = prepare_direct_activity(&launch).expect("prepare_direct_activity");

    assert!(
        prep.command
            .contains(&"shiraz.runtime.ActivityRunner".to_owned())
    );
    assert!(prep.work_dir.join("application.properties").is_file());
    assert!(
        prep.work_dir
            .join(".application.properties.stamp")
            .is_file()
    );
    assert_eq!(
        prep.env.get("SHIRAZ_PACKAGE_UID").map(String::as_str),
        Some("10001")
    );
    let metadata = prep.work_dir.join("application.properties");
    let data = prep.data_dir.clone();
    assert!(
        fs::read_to_string(&metadata)
            .unwrap()
            .contains("runtime.googleServices=false")
    );
    drop(prep);
    // Reusing APK bytes and native libraries must never cache previous consent.
    for (marker, decision) in [("1", "true"), ("0", "false"), ("true", "false")] {
        wait_for_session_release(&data);
        let key = shiraz_play_services::POLICY_VAR;
        launch.environ.insert(key.into(), marker.into());
        let next = prepare_direct_activity(&launch).unwrap();
        assert!(!next.env.contains_key(key));
        assert!(
            fs::read_to_string(&metadata)
                .unwrap()
                .contains(&format!("runtime.googleServices={decision}"))
        );
    }
}

#[test]
fn test_run_activity_mock_vm_writes_result_json_and_diagnostics() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().canonicalize().expect("canon");
    let host = root.join("context/art_standalone/out/host/linux-x86");
    build_mock_art_tree(&root, &host, HostOs::Linux);

    let vm_path = host.join("bin/dalvikvm64");
    fs::write(
        &vm_path,
        "#!/bin/sh\necho \"MOCK_ART_OK\"\necho \"MOCK_ART_ERR\" >&2\nexit 0\n",
    )
    .expect("write vm");
    fs::set_permissions(&vm_path, fs::Permissions::from_mode(0o755)).expect("chmod");

    let apk = root.join("run.apk");
    build_test_apk(&apk, "org.run.app", &[]);
    let report = inspect_apk_path(&apk, true).expect("inspect");

    let mut env = BTreeMap::new();
    env.insert("PATH".to_owned(), std::env::var("PATH").unwrap());
    env.insert(
        "XDG_CONFIG_HOME".to_owned(),
        root.join("cfg").to_string_lossy().into_owned(),
    );

    let mut opts =
        RunActivityOptions::for_launcher(root.clone(), host.clone(), apk.clone(), report.clone());
    opts.environ = env.clone();
    opts.system = Some(HostOs::Linux);
    opts.machine = Some("x86_64".to_owned());
    opts.echo_logs_to_stdio = false;
    opts.target = LaunchTargetKind::LauncherActivity;

    assert_eq!(run_activity(&opts).expect("run_activity ok"), 0);
    let work_dir = root.join("build/runs").join(&report.apk_sha256);
    assert!(work_dir.join("result.json").is_file());
    let evidence: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(work_dir.join("result.json")).expect("read"))
            .expect("json");
    assert_eq!(evidence["exit_status"], 0);
    assert_eq!(evidence["apk_unchanged"], true);
    assert_eq!(
        fs::read_to_string(work_dir.join("stdout.log")).expect("out"),
        "MOCK_ART_OK\n"
    );

    // Non-zero exit with NoClassDefFoundError populates missing_framework_class
    fs::write(
        &vm_path,
        "#!/bin/sh\necho 'java.lang.NoClassDefFoundError: Failed resolution of: Landroid/os/TestCls;' >&2\nexit 1\n",
    )
    .expect("write fail vm");
    fs::set_permissions(&vm_path, fs::Permissions::from_mode(0o755)).expect("chmod");
    wait_for_session_release(&app_data_path(&root, "org.run.app", &env).unwrap());
    let err = run_activity(&opts).expect_err("should fail");
    assert!(err.to_string().contains("android.os.TestCls"), "err={err}");
    let ev2: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(work_dir.join("result.json")).expect("read2"))
            .expect("json2");
    assert_eq!(ev2["missing_framework_class"], "android.os.TestCls");
}

#[test]
fn test_warm_pool_close_mid_handshake_kills_and_reaps_standby() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let host = root.join("context/art_standalone/out/host/linux-x86");
    build_mock_art_tree(root, &host, HostOs::Linux);

    let pid_file = root.join("standby.pid");
    let py_script = r#"
import os, socket, sys, time
pid_path = sys.argv[1]
fd = int(sys.argv[2])
with open(pid_path, "w") as f:
    f.write(str(os.getpid()))
    f.flush()
time.sleep(0.25)
sock = socket.socket(fileno=fd)
try:
    sock.send(b"READY\n")
except OSError:
    pass
time.sleep(30)
"#;
    let script_path = root.join("slow_standby.py");
    fs::write(&script_path, py_script).expect("write slow script");

    let pid_arg = pid_file.clone();
    let script_arg = script_path.clone();
    let pool = WarmArtPool::with_command_builder(
        root.to_path_buf(),
        host,
        None,
        Duration::from_secs(60),
        None,
        Some(Arc::new(move |_r, _h, _a, control_fd| {
            Ok((
                vec![
                    "python3".to_owned(),
                    script_arg.to_string_lossy().into_owned(),
                    pid_arg.to_string_lossy().into_owned(),
                    control_fd.to_string(),
                ],
                BTreeMap::from([("PATH".into(), std::env::var("PATH").unwrap())]),
            ))
        })),
    );

    pool.ensure_standby_async(Duration::ZERO);
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    let child_pid: i32 = loop {
        if let Ok(text) = fs::read_to_string(&pid_file)
            && let Ok(p) = text.trim().parse::<i32>()
            && p > 0
        {
            break p;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "standby did not write PID in time"
        );
        std::thread::sleep(Duration::from_millis(10));
    };

    pool.close();
    std::thread::sleep(Duration::from_millis(100));

    let pid_obj = rustix::process::Pid::from_raw(child_pid).expect("pid");
    assert_eq!(
        rustix::process::test_kill_process(pid_obj),
        Err(rustix::io::Errno::SRCH),
        "standby pid {child_pid} leaked after WarmArtPool::close()"
    );
}

#[test]
fn test_diagnostics_skips_non_framework_before_framework() {
    let tmp = tempfile::tempdir().expect("tempdir");

    let ncdf_log = tmp.path().join("ncdf.log");
    fs::write(
        &ncdf_log,
        "java.lang.RuntimeException: outer\n\
         Caused by: java.lang.NoClassDefFoundError: Failed resolution of: Lcom/myapp/Helper;\n\
         \tat com.myapp.Main.onCreate(Main.java:10)\n\
         Caused by: java.lang.NoClassDefFoundError: Failed resolution of: Landroid/os/PersistableBundle;\n",
    )
    .expect("write ncdf");
    assert_eq!(
        missing_framework_class(&ncdf_log).expect("ncdf"),
        Some("android.os.PersistableBundle".to_owned())
    );

    let cnf_log = tmp.path().join("cnf.log");
    fs::write(
        &cnf_log,
        "java.lang.ClassNotFoundException: com.myapp.Helper\n\
         Caused by: java.lang.ClassNotFoundException: android.os.PersistableBundle\n",
    )
    .expect("write cnf");
    assert_eq!(
        missing_framework_class(&cnf_log).expect("cnf"),
        Some("android.os.PersistableBundle".to_owned())
    );

    let nsm_log = tmp.path().join("nsm.log");
    fs::write(
        &nsm_log,
        "java.lang.NoSuchMethodError: No virtual method helper()V in class Lcom/myapp/Helper;\n\
         Caused by: java.lang.NoSuchMethodError: No virtual method bar(I)V in class Landroid/view/View;\n",
    )
    .expect("write nsm");
    assert_eq!(
        missing_framework_method(&nsm_log).expect("nsm"),
        Some("android.view.View->bar(I)V".to_owned())
    );

    // Earliest match across method kinds wins left-to-right (matching Python re.search)
    let nsm_order = tmp.path().join("nsm_order.log");
    fs::write(
        &nsm_order,
        "java.lang.NoSuchMethodError: No static method first()V in class Landroid/app/A;\n\
         Caused by: java.lang.NoSuchMethodError: No virtual method second()V in class Landroid/app/B;\n",
    )
    .expect("write nsm_order");
    assert_eq!(
        missing_framework_method(&nsm_order).expect("nsm_order"),
        Some("android.app.A->first()V".to_owned())
    );
}

#[test]
fn test_init_heap_mb_overflow_saturates_to_heap_mb() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let host = root.join("context/art_standalone/out/host/linux-x86");
    build_mock_art_tree(root, &host, HostOs::Linux);

    let mut base_env = BTreeMap::new();
    base_env.insert("PATH".to_owned(), "/usr/bin:/bin".to_owned());
    base_env.insert("SHIRAZ_FAST_GC".to_owned(), "1".to_owned());
    base_env.insert("SHIRAZ_ART_HEAP_MB".to_owned(), String::new());
    base_env.insert(
        "SHIRAZ_ART_INIT_HEAP_MB".to_owned(),
        "99999999999999999999".to_owned(),
    );

    let spec = LaunchCommandSpec {
        system: HostOs::Linux,
        root: root.to_path_buf(),
        host: host.clone(),
        environ: base_env.clone(),
        vm: host.join("bin/dalvikvm64"),
        classpath: "fw.jar:app.apk".to_owned(),
        framework_resources: root.join("build/framework-res/framework-res.apk"),
        work: root.join("build/runs/work"),
        data: root.join("data/apps/sample.app"),
        app_lib: root.join("build/runs/work/app_lib"),
        metadata: root.join("build/runs/work/application.properties"),
        package: "sample.app".to_owned(),
        app: "android.app.Application".to_owned(),
        activity: "sample.app.Main".to_owned(),
        width: 360,
        height: 640,
        frames: None,
        snapshot: None,
        log_level: LogLevel::Info,
        execution_options: vec!["-Xusejit:true".to_owned()],
        version: "9.9.9".to_owned(),
        machine: Some("x86_64".to_owned()),
        ..LaunchCommandSpec::default()
    };

    let (cmd, _env) = launch_command(&spec).expect("launch_command overflow");
    assert!(cmd.contains(&"-Xms512m".to_owned()), "cmd={cmd:?}");
    assert!(cmd.contains(&"-Xmx512m".to_owned()), "cmd={cmd:?}");

    let mut huge_spec = spec.clone();
    huge_spec
        .environ
        .insert("SHIRAZ_ART_INIT_HEAP_MB".to_owned(), "9".repeat(50));
    let (cmd2, _) = launch_command(&huge_spec).expect("launch_command 50 digits");
    assert!(cmd2.contains(&"-Xms512m".to_owned()), "cmd2={cmd2:?}");

    let mut bad_spec = spec;
    bad_spec
        .environ
        .insert("SHIRAZ_ART_INIT_HEAP_MB".to_owned(), "abc".to_owned());
    let (cmd3, _) = launch_command(&bad_spec).expect("launch_command non-digit");
    assert!(cmd3.contains(&"-Xms96m".to_owned()), "cmd3={cmd3:?}");
}

#[test]
fn test_extract_native_rejects_compressed_zip_bomb_and_cleans_up() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let small_elf = minimal_elf64_et_dyn(62);
    let mut big_elf = minimal_elf64_et_dyn(62);
    big_elf.resize(128 * 1024, 0);

    let bomb_apk = tmp.path().join("bomb.apk");
    {
        let file = File::create(&bomb_apk).expect("create bomb apk");
        let mut zw = zip::ZipWriter::new(file);
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        zw.start_file("lib/x86_64/libvalid.so", opts)
            .expect("valid");
        zw.write_all(&small_elf).expect("write valid");
        zw.start_file("lib/x86_64/libbomb.so", opts).expect("bomb");
        zw.write_all(&big_elf).expect("write bomb");
        zw.finish().expect("finish");
    }

    // Spoof uncompressed_size of libbomb.so (131072 = 0x0002_0000) to 64 in LFH and CDH.
    let mut raw = fs::read(&bomb_apk).expect("read bomb");
    let big_len_le = (big_elf.len() as u32).to_le_bytes();
    let spoof_le = 64u32.to_le_bytes();
    let mut patched = 0usize;
    let name = b"lib/x86_64/libbomb.so";
    for i in 0..raw.len().saturating_sub(46) {
        if &raw[i..i + 4] == b"PK\x03\x04" && raw[i + 22..i + 26] == big_len_le {
            let nlen = u16::from_le_bytes([raw[i + 26], raw[i + 27]]) as usize;
            if raw.get(i + 30..i + 30 + nlen) == Some(name) {
                raw[i + 22..i + 26].copy_from_slice(&spoof_le);
                patched += 1;
            }
        } else if &raw[i..i + 4] == b"PK\x01\x02" && raw[i + 24..i + 28] == big_len_le {
            let nlen = u16::from_le_bytes([raw[i + 28], raw[i + 29]]) as usize;
            if raw.get(i + 46..i + 46 + nlen) == Some(name) {
                raw[i + 24..i + 28].copy_from_slice(&spoof_le);
                patched += 1;
            }
        }
    }
    assert_eq!(patched, 2, "expected LFH and CDH uncompressed_size patch");
    fs::write(&bomb_apk, &raw).expect("write patched bomb");

    let dest = tmp.path().join("bomb_out");
    let err = extract_native(&bomb_apk, &dest, "x86_64", None).expect_err("must reject spoof");
    assert!(
        err.to_string().contains("size mismatch") || err.to_string().contains("exceeds"),
        "unexpected err: {err}"
    );
    assert!(
        !dest.exists(),
        "partial extraction directory should be cleaned up on error"
    );
}

#[test]
fn test_warm_pool_concurrent_spawn_standby_sync_does_not_orphan() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let host = root.join("context/art_standalone/out/host/linux-x86");
    build_mock_art_tree(root, &host, HostOs::Linux);

    let pid_log = root.join("standby_pids.log");
    let py_script = r#"
import os, socket, sys, time
pid_log = sys.argv[1]
fd = int(sys.argv[2])
with open(pid_log, "a") as f:
    f.write(f"{os.getpid()}\n")
    f.flush()
time.sleep(0.15)
sock = socket.socket(fileno=fd)
try:
    sock.send(b"READY\n")
    sock.recv(16)
except OSError:
    pass
"#;
    let script_path = root.join("concurrent_standby.py");
    fs::write(&script_path, py_script).expect("write py");

    let pid_arg = pid_log.clone();
    let script_arg = script_path.clone();
    let pool = Arc::new(WarmArtPool::with_command_builder(
        root.to_path_buf(),
        host,
        None,
        Duration::from_secs(60),
        None,
        Some(Arc::new(move |_r, _h, _a, control_fd| {
            Ok((
                vec![
                    "python3".to_owned(),
                    script_arg.to_string_lossy().into_owned(),
                    pid_arg.to_string_lossy().into_owned(),
                    control_fd.to_string(),
                ],
                BTreeMap::from([("PATH".into(), std::env::var("PATH").unwrap())]),
            ))
        })),
    ));

    let mut handles = Vec::new();
    for _ in 0..4 {
        let p = Arc::clone(&pool);
        handles.push(std::thread::spawn(move || p.spawn_standby_sync()));
    }
    for h in handles {
        h.join().expect("join").expect("spawn_standby_sync ok");
    }
    assert!(pool.ready());

    let pids_text = fs::read_to_string(&pid_log).expect("read pid log");
    let pids: Vec<i32> = pids_text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.trim().parse::<i32>().expect("pid int"))
        .collect();
    assert_eq!(
        pids.len(),
        1,
        "concurrent spawn_standby_sync spawned duplicate standby children: {pids:?}"
    );

    pool.close();
    std::thread::sleep(Duration::from_millis(100));
    for pid in pids {
        let pid_obj = rustix::process::Pid::from_raw(pid).expect("pid");
        assert_eq!(
            rustix::process::test_kill_process(pid_obj),
            Err(rustix::io::Errno::SRCH),
            "standby pid {pid} leaked after WarmArtPool::close()"
        );
    }
}

#[test]
fn test_extend_external_symlink_ro_paths_staged_vs_normal() {
    use shiraz_art::art_runner::extend_external_symlink_ro_paths;

    let tmp = tempfile::tempdir().expect("tempdir");
    let base = tmp.path();

    // 1. Normal non-symlinked tree adds nothing outside canonical root.
    let normal_root = base.join("normal");
    fs::create_dir_all(normal_root.join("context/bin")).expect("mkdir");
    fs::create_dir_all(normal_root.join(".local/lib")).expect("mkdir");
    fs::create_dir_all(normal_root.join("build/framework-res")).expect("mkdir");
    fs::write(normal_root.join("build/shiraz-framework.jar"), b"jar").expect("write");
    let canon_normal = fs::canonicalize(&normal_root).expect("canon");
    let mut ro_normal = vec![canon_normal.to_string_lossy().into_owned()];
    let normal_req = vec![
        normal_root.join("context/bin/dalvikvm"),
        normal_root.join("build/shiraz-framework.jar"),
    ];
    extend_external_symlink_ro_paths(
        &mut ro_normal,
        &normal_root,
        &normal_req,
        &normal_root.join("build/shiraz-legacy-http.jar"),
    );
    assert_eq!(ro_normal, vec![canon_normal.to_string_lossy().into_owned()]);

    // 2. Staged tree with symlinks to an external runtime tree resolves those targets.
    let ext_root = base.join("external");
    fs::create_dir_all(ext_root.join("context/bin")).expect("mkdir");
    fs::create_dir_all(ext_root.join(".local/lib")).expect("mkdir");
    fs::create_dir_all(ext_root.join("build/framework-res")).expect("mkdir");
    fs::create_dir_all(ext_root.join("build/host-sessions")).expect("mkdir");
    fs::write(ext_root.join("context/bin/dalvikvm"), b"vm").expect("write");
    fs::write(ext_root.join(".local/lib/libandroid.so"), b"so").expect("write");
    fs::write(ext_root.join("build/shiraz-framework.jar"), b"jar").expect("write");
    fs::write(ext_root.join("build/libshiraz-power.so"), b"so").expect("write");

    let staged_root = base.join("staged");
    fs::create_dir_all(staged_root.join("build")).expect("mkdir");
    std::os::unix::fs::symlink(ext_root.join("context"), staged_root.join("context")).expect("sym");
    std::os::unix::fs::symlink(ext_root.join(".local"), staged_root.join(".local")).expect("sym");
    std::os::unix::fs::symlink(
        ext_root.join("build/framework-res"),
        staged_root.join("build/framework-res"),
    )
    .expect("sym");
    std::os::unix::fs::symlink(
        ext_root.join(".local/lib/libandroid.so"),
        staged_root.join("build/libandroid.so"),
    )
    .expect("sym");
    std::os::unix::fs::symlink(
        ext_root.join("build/shiraz-framework.jar"),
        staged_root.join("build/shiraz-framework.jar"),
    )
    .expect("sym");
    std::os::unix::fs::symlink(
        ext_root.join("build/libshiraz-power.so"),
        staged_root.join("build/libshiraz-power.so"),
    )
    .expect("sym");

    let canon_staged = fs::canonicalize(&staged_root).expect("canon");
    let mut ro_staged = vec![canon_staged.to_string_lossy().into_owned()];
    let staged_req = vec![
        staged_root.join("context/bin/dalvikvm"),
        staged_root.join("build/libandroid.so"),
        staged_root.join("build/shiraz-framework.jar"),
        staged_root.join("build/libshiraz-power.so"),
    ];
    extend_external_symlink_ro_paths(
        &mut ro_staged,
        &staged_root,
        &staged_req,
        &staged_root.join("build/shiraz-legacy-http.jar"),
    );
    let canon_ext = fs::canonicalize(&ext_root).expect("canon ext");
    assert!(ro_staged.contains(&canon_ext.join("context").to_string_lossy().into_owned()));
    assert!(ro_staged.contains(&canon_ext.join(".local").to_string_lossy().into_owned()));
    assert!(
        ro_staged.contains(
            &canon_ext
                .join("build/framework-res")
                .to_string_lossy()
                .into_owned()
        )
    );
    assert!(
        ro_staged.contains(
            &canon_ext
                .join("build/shiraz-framework.jar")
                .to_string_lossy()
                .into_owned()
        )
    );
    assert!(
        ro_staged.contains(
            &canon_ext
                .join("build/libshiraz-power.so")
                .to_string_lossy()
                .into_owned()
        )
    );
    // `.local/lib/libandroid.so` is already covered by `canon_ext/.local` so no duplicate entry.
    assert!(
        !ro_staged.contains(
            &canon_ext
                .join(".local/lib/libandroid.so")
                .to_string_lossy()
                .into_owned()
        )
    );
    assert!(
        !ro_staged.contains(
            &canon_ext
                .join("build/host-sessions")
                .to_string_lossy()
                .into_owned()
        )
    );
}

#[test]
fn test_extend_linux_device_rw_paths_includes_existing_devices() {
    use shiraz_art::art_runner::extend_linux_device_rw_paths;

    let mut rw = Vec::new();
    extend_linux_device_rw_paths(&mut rw);
    if Path::new("/dev/null").exists() {
        assert!(rw.contains(&"/dev/null".to_owned()));
    }
    if Path::new("/dev/zero").exists() {
        assert!(rw.contains(&"/dev/zero".to_owned()));
    }
    if Path::new("/dev/dri").exists() {
        assert!(rw.contains(&"/dev/dri".to_owned()));
    }
}

#[test]
fn test_art_sandbox_memory_limit_mb_override_and_default() {
    use shiraz_art::art_runner::art_sandbox_memory_limit_mb;

    let empty = BTreeMap::new();
    let default_mb = art_sandbox_memory_limit_mb(&empty);
    assert!(default_mb >= 16_384, "default_mb={default_mb}");

    let mut env = BTreeMap::new();
    env.insert("SHIRAZ_SANDBOX_MEMORY_MB".to_owned(), "4096".to_owned());
    assert_eq!(art_sandbox_memory_limit_mb(&env), 4096);

    // Invalid / zero values fall back to default.
    env.insert("SHIRAZ_SANDBOX_MEMORY_MB".to_owned(), "0".to_owned());
    assert_eq!(art_sandbox_memory_limit_mb(&env), default_mb);
    env.insert(
        "SHIRAZ_SANDBOX_MEMORY_MB".to_owned(),
        "notanumber".to_owned(),
    );
    assert_eq!(art_sandbox_memory_limit_mb(&env), default_mb);
}

#[test]
fn test_runtime_inputs_optional_ndk_libs_only_when_present() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let host = root.join("context/art_standalone/out/host/linux-x86");
    build_mock_art_tree(root, &host, HostOs::Linux);

    let absent = runtime_inputs(HostOs::Linux, root, &host, "jit").expect("absent");
    assert!(absent.optional.is_empty());

    fs::write(root.join("build/libmediandk.so"), b"stub").expect("write libmediandk");
    fs::write(root.join("build/libsync.so"), b"stub").expect("write libsync");
    let present = runtime_inputs(HostOs::Linux, root, &host, "jit").expect("present");
    assert_eq!(
        present.optional,
        vec![
            root.join("build/libmediandk.so"),
            root.join("build/libsync.so")
        ]
    );
}

#[test]
fn test_standby_aot_only_jit_disable_and_heap_free_tuning() {
    use shiraz_art::build_standby_command_with_machine;

    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let host = root.join("context/art_standalone/out/host/linux-x86");
    build_mock_art_tree(root, &host, HostOs::Linux);
    let aot = root.join("aot-cache");

    // 1. Without AOT artifacts, SHIRAZ_ART_USE_JIT=0 MUST NOT disable JIT (keeps -Xusejit:true).
    let mut env = BTreeMap::new();
    env.insert("SHIRAZ_ART_MODE".to_owned(), "jit".to_owned());
    env.insert("SHIRAZ_ART_USE_JIT".to_owned(), "0".to_owned());
    env.insert("SHIRAZ_ART_HEAP_MIN_FREE_MB".to_owned(), "32".to_owned());
    env.insert("SHIRAZ_ART_HEAP_MAX_FREE_MB".to_owned(), "128".to_owned());
    let (cmd_no_aot, _) = build_standby_command_with_machine(
        root,
        &host,
        Some(&aot),
        Some(&env),
        9,
        Some(HostOs::Linux),
        Some("aarch64"),
    )
    .expect("standby without aot");
    assert!(cmd_no_aot.contains(&"-Xusejit:true".to_owned()));
    assert!(!cmd_no_aot.contains(&"-Xusejit:false".to_owned()));
    assert!(cmd_no_aot.contains(&"-XX:HeapMinFree=32m".to_owned()));
    assert!(cmd_no_aot.contains(&"-XX:HeapMaxFree=128m".to_owned()));

    // 2. With boot.art + staged shiraz-framework.odex present, SHIRAZ_ART_USE_JIT=0 emits
    // `-Xusejit:false` WITHOUT `-Xint` so ART executes native AOT code without JIT init overhead.
    fs::create_dir_all(aot.join("boot/arm64")).expect("mkdir boot");
    fs::write(aot.join("boot/arm64/boot.art"), b"oat").expect("write boot.art");
    fs::create_dir_all(aot.join("stage/oat/arm64")).expect("mkdir stage");
    std::os::unix::fs::symlink(
        root.join("build/shiraz-framework.jar"),
        aot.join("stage/shiraz-framework.jar"),
    )
    .expect("symlink fw");
    fs::write(aot.join("stage/oat/arm64/shiraz-framework.odex"), b"odex").expect("write odex");

    let (cmd_aot, _) = build_standby_command_with_machine(
        root,
        &host,
        Some(&aot),
        Some(&env),
        9,
        Some(HostOs::Linux),
        Some("aarch64"),
    )
    .expect("standby with aot");
    assert!(cmd_aot.contains(&"-Xusejit:false".to_owned()));
    assert!(!cmd_aot.contains(&"-Xint".to_owned()));
    assert!(!cmd_aot.contains(&"-Xusejit:true".to_owned()));
    assert!(cmd_aot.iter().any(|a| a.starts_with("-Ximage:")));
    assert!(cmd_aot.contains(&"-XX:HeapMinFree=32m".to_owned()));
    assert!(cmd_aot.contains(&"-XX:HeapMaxFree=128m".to_owned()));

    // 3. With SHIRAZ_ART_USE_JIT unset, defaults stay 100% compatible (-Xusejit:true, 16m/64m).
    let mut default_env = BTreeMap::new();
    default_env.insert("SHIRAZ_ART_MODE".to_owned(), "jit".to_owned());
    let (cmd_def, _) = build_standby_command_with_machine(
        root,
        &host,
        Some(&aot),
        Some(&default_env),
        9,
        Some(HostOs::Linux),
        Some("aarch64"),
    )
    .expect("standby default");
    assert!(cmd_def.contains(&"-Xusejit:true".to_owned()));
    assert!(cmd_def.contains(&"-XX:HeapMinFree=16m".to_owned()));
    assert!(cmd_def.contains(&"-XX:HeapMaxFree=64m".to_owned()));
}

#[test]
fn test_isolated_service_allowed_and_isolated_data_sandbox_enforced() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().canonicalize().expect("canon");
    let host = root.join("context/art_standalone/out/host/linux-x86");
    build_mock_art_tree(&root, &host, HostOs::Linux);

    let vm_path = host.join("bin/dalvikvm64");
    fs::write(&vm_path, "#!/bin/sh\nexit 0\n").expect("write vm");
    fs::set_permissions(&vm_path, fs::Permissions::from_mode(0o755)).expect("chmod");

    // Mock shiraz-sandbox-exec that captures the policy JSON and runs the wrapped command.
    let sandbox_exec = root.join("mock-sandbox-exec");
    let policy_dump = root.join("captured_policy.json");
    fs::write(
        &sandbox_exec,
        format!(
            "#!/bin/sh\nset -e\nwhile IFS= read -r line || [ -n \"$line\" ]; do printf '%s\\n' \"$line\"; done <\"$1\" >{:?}\nshift\n\
             if [ \"$1\" = --private-root ]; then\n\
               test -d \"$2\"; shift 2\n\
               while [ \"${{1#--pass-fd=}}\" != \"$1\" ]; do shift; done\n\
             fi\n\
             test \"$1\" = --; shift\nexec \"$@\"\n",
            policy_dump
        ),
    )
    .expect("write sandbox_exec");
    fs::set_permissions(&sandbox_exec, fs::Permissions::from_mode(0o755)).expect("chmod");

    let reg_dir = root.join("reg");
    fs::create_dir_all(&reg_dir).expect("mkdir reg");
    fs::set_permissions(&reg_dir, fs::Permissions::from_mode(0o700)).expect("chmod reg");

    let apk = root.join("iso.apk");
    let manifest_xml = r#"<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="org.iso.app" android:versionCode="1" android:versionName="1.0">
  <uses-sdk android:minSdkVersion="24" android:targetSdkVersion="27" />
  <application android:label="IsoApp">
    <service android:name=".IsoSvc" android:exported="false" android:isolatedProcess="true" />
    <service android:name=".ExtSvc" android:exported="true" android:externalService="true" />
    <service android:name=".IsoJob" android:exported="false" android:isolatedProcess="true" android:permission="android.permission.BIND_JOB_SERVICE" />
  </application>
</manifest>"#;
    {
        let file = File::create(&apk).expect("create apk");
        let mut zw = zip::ZipWriter::new(file);
        let zopts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zw.start_file("AndroidManifest.xml", zopts)
            .expect("manifest");
        zw.write_all(manifest_xml.as_bytes()).expect("write");
        zw.start_file("classes.dex", zopts).expect("dex");
        zw.write_all(&minimal_dex()).expect("write dex");
        zw.finish().expect("finish");
    }
    let report = inspect_apk_path(&apk, true).expect("inspect");
    let (svc_a, _svc_b) = UnixStream::pair().expect("pair");
    let (brk_a, _brk_b) = UnixStream::pair().expect("pair");

    let mut env = BTreeMap::new();
    env.insert("PATH".to_owned(), std::env::var("PATH").unwrap());
    env.insert(
        "XDG_CONFIG_HOME".to_owned(),
        root.join("cfg").to_string_lossy().into_owned(),
    );

    // 1. Isolated service succeeds, uses isolated process work dir, isolates SandboxPolicy.data_dir,
    // and forces allow_network = false.
    let mut opts =
        RunActivityOptions::for_launcher(root.clone(), host.clone(), apk.clone(), report.clone());
    opts.registry = Some(reg_dir.clone());
    opts.broker_fd = Some(brk_a.as_raw_fd());
    opts.sandbox = true;
    opts.allow_network = true;
    opts.sandbox_exec_path = Some(sandbox_exec.clone());
    opts.environ = env.clone();
    opts.system = Some(HostOs::Linux);
    opts.machine = Some("x86_64".to_owned());
    opts.echo_logs_to_stdio = false;
    opts.target = LaunchTargetKind::Service {
        component: "org.iso.app.IsoSvc".to_owned(),
        channel_fd: svc_a.as_raw_fd(),
        caller_uid: None,
        shared: true,
    };
    assert_eq!(run_activity(&opts).expect("isolated service ok"), 0);

    let plan: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&policy_dump).expect("policy")).expect("json");
    let rw_paths: Vec<&str> = plan["read_write_paths"]
        .as_array()
        .expect("read_write_paths")
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(
        rw_paths.iter().any(|p| p.ends_with("/isolated-data")),
        "expected isolated-data in read_write_paths, got {rw_paths:?}"
    );
    assert!(
        !rw_paths.iter().any(|p| p.contains("data/apps/org.iso.app")),
        "isolated service must not receive shared data/apps RW path: {rw_paths:?}"
    );
    assert_eq!(plan["seccomp_deny_network"], serde_json::json!(true));

    // 2. External service remains rejected.
    opts.target = LaunchTargetKind::Service {
        component: "org.iso.app.ExtSvc".to_owned(),
        channel_fd: svc_a.as_raw_fd(),
        caller_uid: None,
        shared: true,
    };
    assert!(run_activity(&opts).is_err());

    // 3. Isolated job remains rejected.
    opts.target = LaunchTargetKind::Job {
        component: "org.iso.app.IsoJob".to_owned(),
        channel_fd: svc_a.as_raw_fd(),
        lifetime_fd: None,
    };
    assert!(run_activity(&opts).is_err());
}
