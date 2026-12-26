// SPDX-License-Identifier: GPL-3.0-only

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;
use shiraz_aot::{
    AotError, BOOT_JARS, BUNDLED_TTF_FONTS, Dex2OatInvocation, Dex2OatRunner, MemoryWarmer,
    SystemDex2OatRunner, WarmCollectConfig, acquire_aot_lock, aot_cache_root, app_aot_ready,
    art_isa_for_machine, boot_image_ready, boot_image_ready_for_isa, build_boot_fingerprint,
    collect_warm_files_with_config, common_dex2oat_flags, dex2oat_env, ensure_app_aot_with_runner,
    ensure_boot_and_framework_aot_with_runner, ensure_warm_pool_aot_with_runner,
    expected_boot_files, framework_aot_ready, framework_aot_ready_for_isa,
    python_json_dumps_sorted, python_json_sha256, sha256_file_cached, verify_elf,
    warm_pool_aot_ready, warm_pool_aot_ready_for_isa, wrap_dex2oat,
};
use shiraz_types::Sha256;

fn build_mock_tree(root: &Path) -> (PathBuf, PathBuf) {
    let app_root = root.join("root");
    let host = root.join("host");
    fs::create_dir_all(app_root.join("build")).unwrap();
    fs::create_dir_all(host.join("bin")).unwrap();
    fs::create_dir_all(host.join("framework")).unwrap();
    fs::create_dir_all(host.join("lib64")).unwrap();

    fs::write(host.join("bin/dex2oat"), b"#!/bin/sh\nexit 0\n").unwrap();
    fs::write(app_root.join("build/shiraz-framework.jar"), b"fw-jar-bytes").unwrap();
    for jar in BOOT_JARS {
        fs::write(host.join("framework").join(jar), format!("jar:{jar}")).unwrap();
    }
    (app_root, host)
}

#[derive(Default)]
struct MockRunner {
    invocations: RefCell<Vec<Dex2OatInvocation>>,
    fail_filters: Vec<String>,
    timeout_filters: Vec<String>,
    write_invalid_elf_for: Vec<String>,
    write_vdex: bool,
}

impl Dex2OatRunner for MockRunner {
    fn run(
        &self,
        inv: &Dex2OatInvocation,
        log_path: &Path,
        _timeout: Duration,
    ) -> shiraz_aot::Result<Option<i32>> {
        if let Some(parent) = log_path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(log_path, b"mock dex2oat log\n").unwrap();
        self.invocations.borrow_mut().push(inv.clone());

        let flt = inv
            .cmd
            .iter()
            .find_map(|a| a.strip_prefix("--compiler-filter="))
            .unwrap_or("")
            .to_owned();

        if let Some(image_arg) = inv.cmd.iter().find_map(|a| a.strip_prefix("--image=")) {
            let images_dir = Path::new(image_arg).parent().unwrap();
            let boot_dir = images_dir.parent().unwrap();
            let isa = images_dir.file_name().unwrap().to_str().unwrap();
            for path in expected_boot_files(boot_dir, isa) {
                if path.extension().and_then(|e| e.to_str()) == Some("oat") {
                    fs::write(&path, [b"\x7fELF".as_slice(), &[0u8; 60]].concat()).unwrap();
                } else {
                    fs::write(&path, b"art-or-vdex").unwrap();
                }
            }
            return Ok(Some(0));
        }

        if let Some(oat_arg) = inv.cmd.iter().find_map(|a| a.strip_prefix("--oat-file=")) {
            let oat_path = PathBuf::from(oat_arg);
            if let Some(parent) = oat_path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            if self.write_vdex {
                let vdex_path = oat_path.with_extension("vdex");
                fs::write(&vdex_path, b"vdex-data").unwrap();
            }
            if self.timeout_filters.iter().any(|f| f == &flt) {
                return Err(AotError::Dex2OatTimedOut {
                    stage: "dex2oat",
                    timeout_secs: _timeout.as_secs(),
                    log_path: log_path.to_path_buf(),
                });
            }
            if self.fail_filters.iter().any(|f| f == &flt) {
                return Ok(Some(1));
            }
            if self.write_invalid_elf_for.iter().any(|f| f == &flt) {
                fs::write(&oat_path, b"NOT_ELF_BYTES_HERE").unwrap();
            } else {
                fs::write(&oat_path, [b"\x7fELF".as_slice(), &[0u8; 60]].concat()).unwrap();
            }
            return Ok(Some(0));
        }
        Ok(Some(0))
    }
}

#[test]
fn test_aot_cache_root_and_art_isa() {
    let mut env = BTreeMap::new();
    env.insert("HOME".to_owned(), "/home/alice".to_owned());
    assert_eq!(
        aot_cache_root(Some(&env)).unwrap(),
        PathBuf::from("/home/alice/.cache/shiraz/aot")
    );

    env.insert("XDG_CACHE_HOME".to_owned(), "relative/path".to_owned());
    assert_eq!(
        aot_cache_root(Some(&env)).unwrap(),
        PathBuf::from("/home/alice/.cache/shiraz/aot")
    );

    env.insert("XDG_CACHE_HOME".to_owned(), "/tmp/xdg-cache".to_owned());
    assert_eq!(
        aot_cache_root(Some(&env)).unwrap(),
        PathBuf::from("/tmp/xdg-cache/shiraz/aot")
    );

    env.insert(
        "SHIRAZ_HOST_XDG_CACHE_HOME".to_owned(),
        "/srv/host-cache".to_owned(),
    );
    assert_eq!(
        aot_cache_root(Some(&env)).unwrap(),
        PathBuf::from("/srv/host-cache/shiraz/aot")
    );

    assert_eq!(art_isa_for_machine("x86_64").unwrap(), "x86_64");
    assert_eq!(art_isa_for_machine("aarch64").unwrap(), "arm64");
    assert_eq!(art_isa_for_machine("arm64").unwrap(), "arm64");
    assert!(matches!(
        art_isa_for_machine("riscv64"),
        Err(AotError::UnsupportedArch(_))
    ));
}

#[test]
fn test_verify_elf_and_python_json_sha256() {
    let dir = tempfile::tempdir().unwrap();
    let valid = dir.path().join("valid.odex");
    fs::write(&valid, [b"\x7fELF".as_slice(), &[1u8; 20]].concat()).unwrap();
    assert!(verify_elf(&valid));

    let link = dir.path().join("link.odex");
    std::os::unix::fs::symlink(&valid, &link).unwrap();
    assert!(verify_elf(&link));

    let too_short = dir.path().join("short.odex");
    fs::write(&too_short, b"\x7fELF1234").unwrap();
    assert!(!verify_elf(&too_short));

    let bad_magic = dir.path().join("bad.odex");
    fs::write(&bad_magic, b"NOPE0123456789ab").unwrap();
    assert!(!verify_elf(&bad_magic));

    assert!(!verify_elf(&dir.path().join("missing.odex")));

    // Empty object {} sha256 matches Python hashlib.sha256(b'{}').hexdigest()
    assert_eq!(python_json_dumps_sorted(&json!({})), "{}");
    assert_eq!(
        python_json_sha256(&json!({})),
        "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a"
    );

    // Key sorting, separators, and non-ASCII surrogate pair escaping
    let val = json!({"z": [1, 2], "a": "caf\u{00e9} \u{1f600}\x7f"});
    assert_eq!(
        python_json_dumps_sorted(&val),
        "{\"a\": \"caf\\u00e9 \\ud83d\\ude00\\u007f\", \"z\": [1, 2]}"
    );
}

#[test]
fn test_common_flags_env_and_wrap_dex2oat() {
    let host = Path::new("/opt/art");
    let arm_flags = common_dex2oat_flags(host, "arm64");
    assert!(arm_flags.contains(&"--instruction-set=arm64".to_owned()));
    assert!(
        arm_flags.contains(&"--instruction-set-features=-a53,-crc,-lse,-fp16,-dotprod".to_owned())
    );
    let x86_flags = common_dex2oat_flags(host, "x86_64");
    assert!(x86_flags.contains(&"--instruction-set=x86_64".to_owned()));
    assert!(
        !x86_flags
            .iter()
            .any(|f| f.starts_with("--instruction-set-features="))
    );

    let dir = tempfile::tempdir().unwrap();
    let (app_root, mock_host) = build_mock_tree(dir.path());
    let work = dir.path().join("work");
    let mut base = BTreeMap::new();
    base.insert("LD_LIBRARY_PATH".to_owned(), "/usr/lib/extra".to_owned());
    base.insert("LD_PRELOAD".to_owned(), "/tmp/preload.so".to_owned());
    // A nonexistent loader would trigger automatic discovery on NixOS.
    let loader = dir.path().join("ld-linux.so");
    fs::write(&loader, b"stub").unwrap();
    base.insert(
        "SHIRAZ_RUNTIME_LOADER".to_owned(),
        loader.to_string_lossy().into_owned(),
    );
    base.insert(
        "SHIRAZ_PREPEND_LIBRARY_PATH".to_owned(),
        "/nix/store/mesa/lib".to_owned(),
    );
    let env = dex2oat_env(&work, &mock_host, &app_root, "/boot.jar", Some(&base)).unwrap();
    assert!(work.join("android-data/dalvik-cache").is_dir());
    assert!(work.join("cache").is_dir());
    assert!(work.join("tmp").is_dir());

    let wrapped = wrap_dex2oat(vec!["/opt/art/bin/dex2oat".to_owned()], env);
    assert_eq!(wrapped.cmd[0], loader.to_string_lossy());
    assert_eq!(wrapped.cmd[1], "--library-path");
    assert!(wrapped.cmd[2].starts_with("/nix/store/mesa/lib:"));
    assert!(wrapped.cmd[2].ends_with(&format!(":{}", dir.path().display())));
    assert!(!wrapped.env.contains_key("LD_LIBRARY_PATH"));
    assert!(!wrapped.env.contains_key("LD_PRELOAD"));
}

#[test]
fn managed_sdk_is_compiled_with_framework_and_part_of_each_cache_identity() {
    let dir = tempfile::tempdir().unwrap();
    let (root, host) = build_mock_tree(dir.path());
    let cache = dir.path().join("cache");
    let stage = cache.join("stage");
    fs::create_dir_all(&stage).unwrap();
    let sdk = shiraz_aot::sdk_overlay_name();
    fs::write(stage.join(&sdk), b"sdk-one").unwrap();
    fs::write(root.join("build/shiraz-warm-pool.jar"), b"wp-jar").unwrap();
    let apk = dir.path().join("app.apk");
    fs::write(&apk, b"PK\x05\x06").unwrap();
    let sha = Sha256::parse(&"a".repeat(64)).unwrap();
    let runner = MockRunner {
        write_vdex: true,
        ..Default::default()
    };
    let timeout = Duration::from_secs(30);
    ensure_warm_pool_aot_with_runner(Some(&cache), &root, &host, timeout, &runner, None).unwrap();
    ensure_app_aot_with_runner(
        &apk,
        &sha,
        Some(&cache),
        &root,
        &host,
        "speed",
        timeout,
        &runner,
        None,
        true,
    )
    .unwrap();
    let calls = runner.invocations.borrow();
    let contexts: Vec<_> = calls
        .iter()
        .flat_map(|call| call.cmd.iter())
        .filter_map(|arg| arg.strip_prefix("--class-loader-context="))
        .collect();
    let child = format!("PCL[{}]", stage.join(&sdk).display());
    for invocation in calls
        .iter()
        .filter(|inv| inv.cmd.contains(&format!("--class-loader-context={child}")))
    {
        assert!(
            !invocation
                .cmd
                .iter()
                .any(|a| a.starts_with("--classpath-dir="))
        );
    }
    assert_eq!(contexts, ["PCL[]".to_string(), child.clone(), child]);
    let framework = calls
        .iter()
        .find(|call| call.cmd.contains(&format!("--dex-location={sdk}")))
        .unwrap();
    assert!(
        framework
            .cmd
            .contains(&format!("--dex-file={}", stage.join(&sdk).display()))
    );
    assert!(framework.cmd.contains(&format!(
            "--oat-file={}",
            stage
                .join("oat")
                .join(shiraz_aot::art_isa().unwrap())
                .join(&sdk)
                .with_extension("odex")
                .display()
        )));
    drop(calls);
    assert!(app_aot_ready(&sha, Some(&cache), &root, &host, None));
    fs::write(stage.join(&sdk), b"updated-sdk").unwrap();
    assert!(!framework_aot_ready(Some(&cache), &root, &host));
    assert!(!warm_pool_aot_ready(Some(&cache), &root, &host));
    assert!(!app_aot_ready(&sha, Some(&cache), &root, &host, None));
    let rebuilt = ensure_boot_and_framework_aot_with_runner(
        Some(&cache),
        &root,
        &host,
        timeout,
        &runner,
        None,
    )
    .unwrap();
    assert!(!rebuilt.boot_compiled && rebuilt.framework_compiled);
    assert!(!app_aot_ready(&sha, Some(&cache), &root, &host, None));
    fs::remove_file(stage.join(&sdk)).unwrap();
    assert!(!framework_aot_ready(Some(&cache), &root, &host));
}

#[test]
fn test_boot_framework_warm_pool_and_app_aot_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    let (app_root, host) = build_mock_tree(dir.path());
    let cache = dir.path().join("cache/aot");
    // Pre-create with 0o755 to verify acquire_aot_lock handles existing non-0o700 roots.
    fs::create_dir_all(&cache).unwrap();
    fs::set_permissions(&cache, fs::Permissions::from_mode(0o755)).unwrap();

    let runner = MockRunner {
        write_vdex: true,
        ..Default::default()
    };

    let res1 = ensure_boot_and_framework_aot_with_runner(
        Some(&cache),
        &app_root,
        &host,
        Duration::from_secs(30),
        &runner,
        None,
    )
    .unwrap();
    assert!(res1.boot_ready && res1.framework_ready);
    assert!(res1.boot_compiled && res1.framework_compiled);
    assert!(boot_image_ready_for_isa(&cache, &host, &res1.isa));
    assert!(framework_aot_ready_for_isa(
        &cache, &app_root, &host, &res1.isa
    ));

    // Second call is cached/ready with zero compiles.
    let res2 = ensure_boot_and_framework_aot_with_runner(
        Some(&cache),
        &app_root,
        &host,
        Duration::from_secs(30),
        &runner,
        None,
    )
    .unwrap();
    assert!(!res2.boot_compiled && !res2.framework_compiled);
    assert_eq!(runner.invocations.borrow().len(), 2);

    // Warm-pool absent -> compiled=false, ready=false, odex=None
    let wp_absent = ensure_warm_pool_aot_with_runner(
        Some(&cache),
        &app_root,
        &host,
        Duration::from_secs(30),
        &runner,
        None,
    )
    .unwrap();
    assert!(!wp_absent.compiled && !wp_absent.ready && wp_absent.odex.is_none());

    // Warm-pool present -> compiles with PCL[shiraz-framework.jar]
    fs::write(app_root.join("build/shiraz-warm-pool.jar"), b"wp-jar").unwrap();
    let wp_ok = ensure_warm_pool_aot_with_runner(
        Some(&cache),
        &app_root,
        &host,
        Duration::from_secs(30),
        &runner,
        None,
    )
    .unwrap();
    assert!(wp_ok.compiled && wp_ok.ready && wp_ok.odex.is_some());
    assert!(warm_pool_aot_ready_for_isa(
        &cache, &app_root, &host, &res1.isa
    ));

    // App AOT: speed-profile -> speed
    let apk = dir.path().join("app.apk");
    fs::write(&apk, b"PK\x05\x06").unwrap();
    let sha = Sha256::parse(&"a".repeat(64)).unwrap();
    assert!(!app_aot_ready(&sha, Some(&cache), &app_root, &host, None));
    let app_res = ensure_app_aot_with_runner(
        &apk,
        &sha,
        Some(&cache),
        &app_root,
        &host,
        "speed-profile",
        Duration::from_secs(30),
        &runner,
        None,
        true,
    )
    .unwrap();
    assert!(app_res.compiled && app_res.ready);
    assert_eq!(app_res.compiler_filter.as_deref(), Some("speed"));
    assert!(app_aot_ready(&sha, Some(&cache), &app_root, &host, None));

    // Verify boot fingerprint builder & sha256_file_cached
    let fp = build_boot_fingerprint(&host, &res1.isa).unwrap();
    assert_eq!(fp.jars.len(), 5);
    assert_eq!(
        sha256_file_cached(&apk).unwrap(),
        sha256_file_cached(&apk).unwrap()
    );
}

#[test]
fn test_app_aot_quicken_fallback_and_total_failure_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let (app_root, host) = build_mock_tree(dir.path());
    let cache = dir.path().join("cache/aot");
    let ok_runner = MockRunner {
        write_vdex: true,
        ..Default::default()
    };
    ensure_boot_and_framework_aot_with_runner(
        Some(&cache),
        &app_root,
        &host,
        Duration::from_secs(30),
        &ok_runner,
        None,
    )
    .unwrap();

    let apk = dir.path().join("big.apk");
    fs::write(&apk, b"PK\x05\x06").unwrap();

    // Case 1: speed writes invalid ELF, quicken succeeds
    let sha1 = Sha256::parse(&"b".repeat(64)).unwrap();
    let fallback_runner = MockRunner {
        write_invalid_elf_for: vec!["speed".to_owned()],
        write_vdex: true,
        ..Default::default()
    };
    let res = ensure_app_aot_with_runner(
        &apk,
        &sha1,
        Some(&cache),
        &app_root,
        &host,
        "speed-profile",
        Duration::from_secs(30),
        &fallback_runner,
        None,
        false,
    )
    .unwrap();
    assert_eq!(res.compiler_filter.as_deref(), Some("quicken"));
    assert!(res.odex.is_file());

    // Case 1b: speed times out -> falls back cleanly to quicken
    let sha1_timeout = Sha256::parse(&"d".repeat(64)).unwrap();
    let timeout_fallback_runner = MockRunner {
        timeout_filters: vec!["speed".to_owned()],
        write_vdex: true,
        ..Default::default()
    };
    let res_to = ensure_app_aot_with_runner(
        &apk,
        &sha1_timeout,
        Some(&cache),
        &app_root,
        &host,
        "speed-profile",
        Duration::from_secs(30),
        &timeout_fallback_runner,
        None,
        false,
    )
    .unwrap();
    assert_eq!(res_to.compiler_filter.as_deref(), Some("quicken"));
    assert!(res_to.odex.is_file());

    // Case 2: both speed and quicken fail -> .odex and .vdex are unlinked
    let sha2 = Sha256::parse(&"c".repeat(64)).unwrap();
    let fail_runner = MockRunner {
        fail_filters: vec!["speed".to_owned(), "quicken".to_owned()],
        write_vdex: true,
        ..Default::default()
    };
    let err = ensure_app_aot_with_runner(
        &apk,
        &sha2,
        Some(&cache),
        &app_root,
        &host,
        "speed-profile",
        Duration::from_secs(30),
        &fail_runner,
        None,
        false,
    )
    .unwrap_err();
    assert!(matches!(err, AotError::Dex2OatFailed { stage: "app", .. }));
    let isa = shiraz_aot::art_isa().unwrap();
    assert!(
        !cache
            .join("stage/oat")
            .join(isa)
            .join(format!("{}.odex", sha2.as_str()))
            .exists()
    );
    assert!(
        !cache
            .join("stage/oat")
            .join(isa)
            .join(format!("{}.vdex", sha2.as_str()))
            .exists()
    );
}

#[test]
fn test_system_dex2oat_runner_timeout_and_aot_lock() {
    let dir = tempfile::tempdir().unwrap();
    let _lock = acquire_aot_lock(dir.path()).unwrap();
    assert!(dir.path().join(".aot.lock").is_file());

    let inv = Dex2OatInvocation {
        cmd: vec![
            "/bin/sh".to_owned(),
            "-c".to_owned(),
            "exec sleep 2".to_owned(),
        ],
        env: BTreeMap::from([("PATH".into(), std::env::var("PATH").unwrap())]),
    };
    let log_path = dir.path().join("timeout.log");
    let err = SystemDex2OatRunner
        .run(&inv, &log_path, Duration::from_millis(80))
        .unwrap_err();
    assert!(matches!(err, AotError::Dex2OatTimedOut { .. }));
}

#[test]
fn test_collect_warm_files_8_tiers_budget_symlinks_and_gl() {
    let dir = tempfile::tempdir().unwrap();
    let (app_root, host) = build_mock_tree(dir.path());
    let cache = dir.path().join("cache/aot");
    let gl_dir = dir.path().join("opengl-driver/lib");
    let isa = shiraz_aot::art_isa().unwrap();

    // Tier 1: dalvikvm64 + host/lib64 (non-symlink only)
    fs::write(host.join("bin/dalvikvm64"), b"1").unwrap();
    fs::write(host.join("lib64/libart.so"), b"22").unwrap();
    let dummy_target = dir.path().join("dummy.so");
    fs::write(&dummy_target, b"999").unwrap();
    std::os::unix::fs::symlink(&dummy_target, host.join("lib64/liblink.so")).unwrap();

    // Tier 2: build/*.so* (includes symlink)
    fs::create_dir_all(app_root.join(".local/lib")).unwrap();
    let real_gpu = app_root.join(".local/lib/libshiraz-gpu.so");
    fs::write(&real_gpu, vec![b'G'; 100]).unwrap();
    std::os::unix::fs::symlink(&real_gpu, app_root.join("build/libshiraz-gpu.so")).unwrap();

    // Tier 3: warm-pool jar & framework-res.apk
    fs::write(app_root.join("build/shiraz-warm-pool.jar"), b"wp").unwrap();
    fs::create_dir_all(app_root.join("build/framework-res")).unwrap();
    fs::write(
        app_root.join("build/framework-res/framework-res.apk"),
        b"res",
    )
    .unwrap();

    // Tier 4: boot + stage oat
    fs::create_dir_all(cache.join("boot").join(isa)).unwrap();
    fs::write(cache.join("boot").join(isa).join("boot.art"), b"art").unwrap();
    fs::create_dir_all(cache.join("stage/oat").join(isa)).unwrap();
    fs::write(
        cache
            .join("stage/oat")
            .join(isa)
            .join("shiraz-framework.odex"),
        b"odex",
    )
    .unwrap();

    // Tier 5: fonts
    fs::create_dir_all(app_root.join(".local/share/shiraz/fonts")).unwrap();
    fs::write(
        app_root
            .join(".local/share/shiraz/fonts")
            .join(BUNDLED_TTF_FONTS[0]),
        b"ttf",
    )
    .unwrap();

    // Tier 6: app_lib
    let app_lib = app_root.join("build/runs/sha1/processes/p1/app_lib");
    fs::create_dir_all(&app_lib).unwrap();
    fs::write(app_lib.join("libnative.so"), b"nat").unwrap();

    // Tier 7: gl driver
    fs::create_dir_all(gl_dir.join("dri")).unwrap();
    fs::write(gl_dir.join("libEGL_mesa.so.0"), b"egl").unwrap();
    fs::write(gl_dir.join("dri/libdril_dri.so"), b"dri").unwrap();
    fs::write(gl_dir.join("libgallium-24.so"), b"gal").unwrap();

    // Tier 8: .local/lib (software GL excluded unless software_gl=true)
    fs::write(app_root.join(".local/lib/libLLVM-18.so"), vec![b'L'; 50]).unwrap();
    fs::write(app_root.join(".local/lib/swrast_dri.so"), vec![b'S'; 50]).unwrap();
    fs::write(app_root.join(".local/lib/llvmpipe.so"), vec![b'P'; 50]).unwrap();
    fs::write(app_root.join(".local/lib/libz3.so.4"), vec![b'Z'; 50]).unwrap();
    fs::write(app_root.join(".local/lib/libgood.so"), vec![b'Y'; 10]).unwrap();
    // Huge file that exceeds remaining budget -> must be skipped (`continue`), allowing smaller files after
    fs::write(app_root.join(".local/lib/libaaa_huge.so"), vec![b'H'; 5000]).unwrap();

    let hw_files = collect_warm_files_with_config(&WarmCollectConfig {
        cache_root: &cache,
        root: &app_root,
        host: &host,
        max_bytes: 1000,
        gl_driver_dir: &gl_dir,
        software_gl: false,
        isa: Some(isa),
    });
    let names: Vec<String> = hw_files
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(names.contains(&"dalvikvm64".to_owned()));
    assert!(names.contains(&"libart.so".to_owned()));
    assert!(!names.contains(&"liblink.so".to_owned()));
    // build/libshiraz-gpu.so resolves to .local/lib/libshiraz-gpu.so -> deduplicated once at Tier 2
    assert_eq!(names.iter().filter(|n| *n == "libshiraz-gpu.so").count(), 1);
    assert!(names.contains(&"libEGL_mesa.so.0".to_owned()));
    assert!(names.contains(&"libgallium-24.so".to_owned()));
    assert!(names.contains(&"libgood.so".to_owned()));
    assert!(!names.contains(&"libaaa_huge.so".to_owned()));
    assert!(!names.contains(&"libLLVM-18.so".to_owned()));
    assert!(!names.contains(&"swrast_dri.so".to_owned()));
    assert!(!names.contains(&"llvmpipe.so".to_owned()));
    assert!(!names.contains(&"libz3.so.4".to_owned()));

    // Verify strict priority ordering: Tier 1 < Tier 2 < Tier 3 < Tier 4 < Tier 5 < Tier 6 < Tier 7 < Tier 8
    let idx = |name: &str| names.iter().position(|n| n == name).unwrap();
    assert!(idx("dalvikvm64") < idx("libshiraz-gpu.so"));
    assert!(idx("libshiraz-gpu.so") < idx("shiraz-warm-pool.jar"));
    assert!(idx("shiraz-warm-pool.jar") < idx("boot.art"));
    assert!(idx("boot.art") < idx(BUNDLED_TTF_FONTS[0]));
    assert!(idx(BUNDLED_TTF_FONTS[0]) < idx("libnative.so"));
    assert!(idx("libnative.so") < idx("libEGL_mesa.so.0"));
    assert!(idx("libEGL_mesa.so.0") < idx("libgood.so"));

    // Software GL mode includes software GL libs and skips gl_driver_dir
    let sw_files = collect_warm_files_with_config(&WarmCollectConfig {
        cache_root: &cache,
        root: &app_root,
        host: &host,
        max_bytes: 1000,
        gl_driver_dir: &gl_dir,
        software_gl: true,
        isa: Some(isa),
    });
    let sw_names: Vec<String> = sw_files
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(!sw_names.contains(&"libEGL_mesa.so.0".to_owned()));
    assert!(sw_names.contains(&"libLLVM-18.so".to_owned()));
}

#[test]
fn test_memory_warmer_madvise_rounding_and_fd_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let f1 = dir.path().join("half_mb.bin");
    let f2 = dir.path().join("one_mb.bin");
    let empty = dir.path().join("empty.bin");
    fs::write(&f1, vec![0xAAu8; 512 * 1024]).unwrap();
    fs::write(&f2, vec![0xBBu8; 1024 * 1024]).unwrap();
    fs::write(&empty, b"").unwrap();

    let f1_canon = fs::canonicalize(&f1).unwrap();
    let f2_canon = fs::canonicalize(&f2).unwrap();
    let count_target_fds = || -> usize {
        fs::read_dir("/proc/self/fd")
            .unwrap()
            .flatten()
            .filter_map(|entry| fs::read_link(entry.path()).ok())
            .filter(|target| target == &f1_canon || target == &f2_canon)
            .count()
    };
    assert_eq!(count_target_fds(), 0);

    {
        let warmer = MemoryWarmer::new();
        // 0.5 MiB -> round_ties_even = 0
        let (cnt, bytes) = warmer.warm(&[f1.clone(), empty.clone(), dir.path().join("nope")]);
        assert_eq!(cnt, 1);
        assert_eq!(bytes, 512 * 1024);
        assert_eq!(warmer.warm_files(), 1);
        assert_eq!(warmer.warm_ram_mb(), 0);
        assert_eq!(count_target_fds(), 1);

        // 1.5 MiB -> round_ties_even = 2
        let (cnt2, bytes2) = warmer.warm(&[f1, f2]);
        assert_eq!(cnt2, 2);
        assert_eq!(bytes2, 1536 * 1024);
        assert_eq!(warmer.warm_files(), 2);
        assert_eq!(warmer.warm_ram_mb(), 2);
        assert!(count_target_fds() >= 2);

        warmer.release();
        assert_eq!(warmer.warm_files(), 0);
        assert_eq!(warmer.warm_ram_mb(), 0);
        assert_eq!(count_target_fds(), 0);

        // Also verify Drop closes FDs without an explicit release() call
        let (cnt3, _) = warmer.warm(&[f1_canon.clone(), f2_canon.clone()]);
        assert_eq!(cnt3, 2);
        assert!(count_target_fds() >= 2);
    }

    // All target FDs closed after release / Drop
    assert_eq!(count_target_fds(), 0);
}

#[test]
fn test_r3_01_readiness_cache_invalidates_on_all_artifacts_and_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let (app_root, host) = build_mock_tree(dir.path());
    fs::write(app_root.join("build/shiraz-warm-pool.jar"), b"wp-jar-bytes").unwrap();
    let cache = dir.path().join("cache/aot");
    let runner = MockRunner {
        write_vdex: true,
        ..Default::default()
    };

    let res = ensure_boot_and_framework_aot_with_runner(
        Some(&cache),
        &app_root,
        &host,
        Duration::from_secs(30),
        &runner,
        None,
    )
    .unwrap();
    let isa = res.isa;
    let wp = ensure_warm_pool_aot_with_runner(
        Some(&cache),
        &app_root,
        &host,
        Duration::from_secs(30),
        &runner,
        None,
    )
    .unwrap();
    assert!(wp.ready);

    let apk = dir.path().join("app.apk");
    fs::write(&apk, b"PK\x05\x06").unwrap();
    let sha = Sha256::parse(&"d".repeat(64)).unwrap();
    let app_res = ensure_app_aot_with_runner(
        &apk,
        &sha,
        Some(&cache),
        &app_root,
        &host,
        "speed-profile",
        Duration::from_secs(30),
        &runner,
        None,
        true,
    )
    .unwrap();
    assert!(app_res.ready);

    // Warm READY_CACHE to `true` for all 4 readiness predicates.
    for _ in 0..2 {
        assert!(boot_image_ready(Some(&cache), &host));
        assert!(framework_aot_ready(Some(&cache), &app_root, &host));
        assert!(warm_pool_aot_ready(Some(&cache), &app_root, &host));
        assert!(app_aot_ready(&sha, Some(&cache), &app_root, &host, None));
        assert!(app_aot_ready(
            &sha,
            Some(&cache),
            &app_root,
            &host,
            Some(true)
        ));
    }

    // 1. Corrupt and unlink boot/<isa>/boot.oat.
    let boot_oat = cache.join("boot").join(&isa).join("boot.oat");
    let saved_boot_oat = fs::read(&boot_oat).unwrap();
    fs::write(&boot_oat, b"NOT_ELF_CORRUPTED").unwrap();
    assert!(!boot_image_ready(Some(&cache), &host));
    assert!(!framework_aot_ready(Some(&cache), &app_root, &host));
    assert!(!warm_pool_aot_ready(Some(&cache), &app_root, &host));
    assert!(!app_aot_ready(&sha, Some(&cache), &app_root, &host, None));
    fs::remove_file(&boot_oat).unwrap();
    assert!(!boot_image_ready(Some(&cache), &host));
    assert!(!framework_aot_ready(Some(&cache), &app_root, &host));
    fs::write(&boot_oat, &saved_boot_oat).unwrap();
    assert!(boot_image_ready(Some(&cache), &host));
    assert!(framework_aot_ready(Some(&cache), &app_root, &host));

    // 2. Truncate and unlink boot/<isa>/boot-core-libart-hostdex.vdex.
    let libart_vdex = cache
        .join("boot")
        .join(&isa)
        .join("boot-core-libart-hostdex.vdex");
    let saved_libart_vdex = fs::read(&libart_vdex).unwrap();
    fs::write(&libart_vdex, b"").unwrap();
    assert!(!boot_image_ready(Some(&cache), &host));
    assert!(!framework_aot_ready(Some(&cache), &app_root, &host));
    fs::remove_file(&libart_vdex).unwrap();
    assert!(!boot_image_ready(Some(&cache), &host));
    assert!(!framework_aot_ready(Some(&cache), &app_root, &host));
    fs::write(&libart_vdex, &saved_libart_vdex).unwrap();
    assert!(boot_image_ready(Some(&cache), &host));
    assert!(framework_aot_ready(Some(&cache), &app_root, &host));

    // 3. Unlink and repoint stage/shiraz-framework.jar.
    let fw_jar = app_root.join("build/shiraz-framework.jar");
    let fw_link = cache.join("stage/shiraz-framework.jar");
    fs::remove_file(&fw_link).unwrap();
    assert!(!framework_aot_ready(Some(&cache), &app_root, &host));
    assert!(!warm_pool_aot_ready(Some(&cache), &app_root, &host));
    assert!(!app_aot_ready(&sha, Some(&cache), &app_root, &host, None));
    let decoy_fw = dir.path().join("decoy-fw.jar");
    fs::write(&decoy_fw, b"fw-jar-bytes").unwrap();
    std::os::unix::fs::symlink(&decoy_fw, &fw_link).unwrap();
    assert!(!framework_aot_ready(Some(&cache), &app_root, &host));
    fs::remove_file(&fw_link).unwrap();
    std::os::unix::fs::symlink(&fw_jar, &fw_link).unwrap();
    assert!(framework_aot_ready(Some(&cache), &app_root, &host));

    // 4. Unlink and repoint stage/shiraz-warm-pool.jar.
    let wp_jar = app_root.join("build/shiraz-warm-pool.jar");
    let wp_link = cache.join("stage/shiraz-warm-pool.jar");
    fs::remove_file(&wp_link).unwrap();
    assert!(!warm_pool_aot_ready(Some(&cache), &app_root, &host));
    let decoy_wp = dir.path().join("decoy-wp.jar");
    fs::write(&decoy_wp, b"wp-jar-bytes").unwrap();
    std::os::unix::fs::symlink(&decoy_wp, &wp_link).unwrap();
    assert!(!warm_pool_aot_ready(Some(&cache), &app_root, &host));
    fs::remove_file(&wp_link).unwrap();
    std::os::unix::fs::symlink(&wp_jar, &wp_link).unwrap();
    assert!(warm_pool_aot_ready(Some(&cache), &app_root, &host));

    // 5. Unlink and dangle stage/<sha>.apk.
    let apk_link = cache.join("stage").join(format!("{}.apk", sha.as_str()));
    fs::remove_file(&apk_link).unwrap();
    assert!(!app_aot_ready(&sha, Some(&cache), &app_root, &host, None));
    assert!(!app_aot_ready(
        &sha,
        Some(&cache),
        &app_root,
        &host,
        Some(true)
    ));
    let missing_target = dir.path().join("missing.apk");
    std::os::unix::fs::symlink(&missing_target, &apk_link).unwrap();
    assert!(!app_aot_ready(
        &sha,
        Some(&cache),
        &app_root,
        &host,
        Some(true)
    ));
    fs::remove_file(&apk_link).unwrap();
    std::os::unix::fs::symlink(&apk, &apk_link).unwrap();
    assert!(app_aot_ready(&sha, Some(&cache), &app_root, &host, None));
    assert!(app_aot_ready(
        &sha,
        Some(&cache),
        &app_root,
        &host,
        Some(true)
    ));
}
