// SPDX-License-Identifier: GPL-3.0-only
//! Unit and integration tests for `shiraz-platform`.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use shiraz_platform::abi::{
    Abi, HostOs, host_elf_needs_copy_load, host_out_dir, host_page_size, host_tag, native_abi,
    supports_native_abis,
};
use shiraz_platform::error::PlatformError;
use shiraz_platform::lock::{
    AdvisoryLock, LockMode, atomic_symlink, atomic_write_private, ensure_private_dir,
    generation_lock,
};
use shiraz_platform::nix_env::{
    NixHostContext, compute_nix_runtime_defaults_with_context, ensure_nix_runtime_env_with_context,
    is_nixos_stub_ld, live_loader_from_proc_maps, parse_shiraz_env_script,
};
use shiraz_platform::paths::{
    app_cache_dir, app_data_dir, cache_home, config_home, control_socket_path,
    darwin_socket_directory_with_uid, data_home, default_registry_dir, executable_name,
    host_shared_library_name, resolve_non_strict, shared_library_name, state_home,
    status_json_path, validate_embed_paths_host, xdg_cache_home, xdg_config_home, xdg_data_home,
    xdg_runtime_dir,
};
use shiraz_platform::perf_boost::{boost_gpu_freq_in, detect_big_cpus, mobile_input_cpus};
use shiraz_types::{EmbedPaths, PackageName};

#[test]
fn naming_and_paths_across_oses() {
    assert_eq!(
        shared_library_name("shiraz-video", HostOs::Linux).unwrap(),
        "libshiraz-video.so"
    );
    assert_eq!(
        shared_library_name("shiraz-video", HostOs::Darwin).unwrap(),
        "libshiraz-video.so"
    );
    assert_eq!(
        shared_library_name("shiraz-video", HostOs::Windows).unwrap(),
        "shiraz-video.dll"
    );
    assert_eq!(
        host_shared_library_name("shiraz-video", HostOs::Darwin).unwrap(),
        "libshiraz-video.dylib"
    );
    assert_eq!(
        executable_name("shiraz-preview", HostOs::Windows).unwrap(),
        "shiraz-preview.exe"
    );
    assert_eq!(
        executable_name("shiraz-preview.exe", HostOs::Windows).unwrap(),
        "shiraz-preview.exe"
    );
    assert!(shared_library_name("", HostOs::Linux).is_err());
    assert!(shared_library_name("a/b", HostOs::Linux).is_err());
    assert!(executable_name("a\\b", HostOs::Windows).is_err());

    let linux_env = BTreeMap::from([("HOME".to_owned(), "/home/alice".to_owned())]);
    assert_eq!(
        data_home(&linux_env, HostOs::Linux).unwrap(),
        "/home/alice/.local/share/shiraz"
    );
    assert_eq!(
        cache_home(&linux_env, HostOs::Linux).unwrap(),
        "/home/alice/.cache/shiraz"
    );
    assert_eq!(
        config_home(&linux_env, HostOs::Linux).unwrap(),
        "/home/alice/.config/shiraz"
    );
    assert_eq!(
        state_home(&linux_env, HostOs::Linux).unwrap(),
        "/home/alice/.local/state/shiraz"
    );

    let pkg = PackageName::parse("net.osmand.plus").unwrap();
    assert_eq!(
        app_data_dir(&pkg, &linux_env, HostOs::Darwin).unwrap(),
        "/home/alice/Library/Application Support/Shiraz/net.osmand.plus"
    );
    assert_eq!(
        app_cache_dir(&pkg, &linux_env, HostOs::Darwin).unwrap(),
        "/home/alice/Library/Caches/Shiraz/net.osmand.plus"
    );

    let win_env = BTreeMap::from([
        (
            "LOCALAPPDATA".to_owned(),
            r"C:\Users\Alice\AppData\Local".to_owned(),
        ),
        (
            "APPDATA".to_owned(),
            r"C:\Users\Alice\AppData\Roaming".to_owned(),
        ),
        ("USERPROFILE".to_owned(), r"C:\Users\Alice".to_owned()),
    ]);
    assert_eq!(
        data_home(&win_env, HostOs::Windows).unwrap(),
        r"C:\Users\Alice\AppData\Local\Shiraz"
    );
    assert_eq!(
        cache_home(&win_env, HostOs::Windows).unwrap(),
        r"C:\Users\Alice\AppData\Local\Shiraz\Cache"
    );
    assert_eq!(
        config_home(&win_env, HostOs::Windows).unwrap(),
        r"C:\Users\Alice\AppData\Roaming\Shiraz"
    );
    assert_eq!(
        state_home(&win_env, HostOs::Windows).unwrap(),
        r"C:\Users\Alice\AppData\Local\Shiraz\State"
    );
    assert_eq!(
        app_data_dir(&pkg, &win_env, HostOs::Windows).unwrap(),
        r"C:\Users\Alice\AppData\Local\Shiraz\net.osmand.plus"
    );

    // Relative override ignored, falls back to USERPROFILE
    let win_fallback = BTreeMap::from([
        ("XDG_DATA_HOME".to_owned(), "relative\\dir".to_owned()),
        ("USERPROFILE".to_owned(), r"C:\Users\Bob".to_owned()),
    ]);
    assert_eq!(
        data_home(&win_fallback, HostOs::Windows).unwrap(),
        r"C:\Users\Bob\AppData\Local\Shiraz"
    );
}

#[test]
fn daemon_xdg_and_darwin_socket_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let rt = tmp.path().join("rt");
    let env = BTreeMap::from([
        ("HOME".to_owned(), tmp.path().to_string_lossy().into_owned()),
        (
            "XDG_RUNTIME_DIR".to_owned(),
            rt.to_string_lossy().into_owned(),
        ),
    ]);
    assert_eq!(xdg_config_home(&env).unwrap(), tmp.path().join(".config"));
    assert_eq!(
        xdg_data_home(&env).unwrap(),
        tmp.path().join(".local/share")
    );
    assert_eq!(xdg_cache_home(&env).unwrap(), tmp.path().join(".cache"));
    let mut state_env = env.clone();
    for invalid in ["", "relative"] {
        state_env.insert("XDG_STATE_HOME".into(), invalid.into());
        assert_eq!(
            shiraz_platform::paths::xdg_state_home(&state_env).unwrap(),
            tmp.path().join(".local/state")
        );
    }
    state_env.insert("XDG_STATE_HOME".into(), "/custom-state".into());
    assert_eq!(
        shiraz_platform::paths::xdg_state_home(&state_env).unwrap(),
        Path::new("/custom-state")
    );
    assert_eq!(xdg_runtime_dir(&env).unwrap(), rt);
    assert_eq!(
        default_registry_dir(&env).unwrap(),
        tmp.path().join(".local/share/shiraz/registry")
    );
    assert_eq!(
        control_socket_path(&env).unwrap(),
        rt.join("shiraz/control.sock")
    );
    assert_eq!(
        status_json_path(&env).unwrap(),
        rt.join("shiraz/status.json")
    );

    let short = darwin_socket_directory_with_uid(Path::new("/shiraz"), 501).unwrap();
    assert_eq!(short, Path::new("/shiraz/.local/sockets"));
    let boundary_fits = format!("/{}", "x".repeat(54));
    assert_eq!(
        darwin_socket_directory_with_uid(Path::new(&boundary_fits), 501).unwrap(),
        Path::new(&boundary_fits).join(".local/sockets")
    );
    let boundary_over = format!("/{}", "x".repeat(55));
    let hashed = darwin_socket_directory_with_uid(Path::new(&boundary_over), 501).unwrap();
    assert_eq!(hashed.parent(), Some(Path::new("/tmp")));
    assert!(
        hashed
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("shiraz-local-501-"))
    );
}

#[test]
fn embed_host_lstat_validation() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("embed_dir");
    fs::create_dir(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    let input = dir.join("input");
    let frame = dir.join("frame");
    fs::write(&input, b"in").unwrap();
    fs::write(&frame, b"fr").unwrap();
    fs::set_permissions(&input, fs::Permissions::from_mode(0o600)).unwrap();
    fs::set_permissions(&frame, fs::Permissions::from_mode(0o600)).unwrap();

    let embed = EmbedPaths {
        input: input.to_string_lossy().into_owned(),
        frame: frame.to_string_lossy().into_owned(),
    };
    validate_embed_paths_host(&embed).unwrap();

    // Reject group-readable file
    fs::set_permissions(&frame, fs::Permissions::from_mode(0o640)).unwrap();
    assert!(matches!(
        validate_embed_paths_host(&embed),
        Err(PlatformError::InvalidEmbedHostPath(_))
    ));
    fs::set_permissions(&frame, fs::Permissions::from_mode(0o600)).unwrap();

    // Reject sticky bit on directory (0o1700 != 0o700)
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o1700)).unwrap();
    assert!(validate_embed_paths_host(&embed).is_err());
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();

    // Reject hardlinked file (nlink == 2)
    let hard = dir.join("hard");
    fs::hard_link(&input, &hard).unwrap();
    assert!(validate_embed_paths_host(&embed).is_err());
    fs::remove_file(&hard).unwrap();

    // Reject symlinked parent
    let link_dir = tmp.path().join("link_dir");
    std::os::unix::fs::symlink(&dir, &link_dir).unwrap();
    let sym_embed = EmbedPaths {
        input: link_dir.join("input").to_string_lossy().into_owned(),
        frame: link_dir.join("frame").to_string_lossy().into_owned(),
    };
    assert!(validate_embed_paths_host(&sym_embed).is_err());
}

#[test]
fn abi_and_page_size() {
    assert_eq!(native_abi(Some("AMD64")), Some(Abi::X86_64));
    assert_eq!(native_abi(Some("ARM64")), Some(Abi::Arm64V8a));
    assert!(supports_native_abis(&["arm64-v8a"], Some("aarch64")));
    assert_eq!(
        host_page_size(Some(HostOs::Darwin), Some(Abi::Arm64V8a)),
        16_384
    );
    assert_eq!(
        host_page_size(Some(HostOs::Linux), Some(Abi::X86_64)),
        4_096
    );
    assert!(host_elf_needs_copy_load(Some(4096), Some(16384)).unwrap());
    assert!(!host_elf_needs_copy_load(Some(16384), Some(16384)).unwrap());
    assert_eq!(host_tag(HostOs::Darwin), "darwin-x86");
    assert_eq!(
        host_out_dir(None, HostOs::Windows),
        Path::new("out/host/windows-x86")
    );
}

#[test]
fn advisory_locks_and_atomic_files() {
    let tmp = tempfile::tempdir().unwrap();
    let leases = tmp.path().join("leases");
    let pkg = PackageName::parse("com.example.locktest").unwrap();

    let ex_lock = generation_lock(&leases, &pkg, true).unwrap();
    assert!(matches!(
        generation_lock(&leases, &pkg, false),
        Err(PlatformError::LockBusy(_))
    ));
    // Downgrade Exclusive -> Shared allows another Shared lock, still blocks Exclusive
    ex_lock.relock(LockMode::Shared, false).unwrap();
    let sh_lock = generation_lock(&leases, &pkg, false).unwrap();
    assert!(matches!(
        generation_lock(&leases, &pkg, true),
        Err(PlatformError::LockBusy(_))
    ));
    drop(sh_lock);
    drop(ex_lock);
    let _reacquired = generation_lock(&leases, &pkg, true).unwrap();

    // ensure_private_dir rejects world-readable dir
    let public_dir = tmp.path().join("public");
    fs::create_dir(&public_dir).unwrap();
    fs::set_permissions(&public_dir, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        ensure_private_dir(&public_dir),
        Err(PlatformError::InsecureDirectory(_))
    ));

    // atomic_write_private + atomic_symlink
    let target_a = tmp.path().join("a.txt");
    let target_b = tmp.path().join("b.txt");
    atomic_write_private(&target_a, b"hello").unwrap();
    atomic_write_private(&target_b, b"world").unwrap();
    let meta = fs::metadata(&target_a).unwrap();
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    assert_eq!(fs::read(&target_a).unwrap(), b"hello");

    let link = tmp.path().join("current");
    atomic_symlink(&link, &target_a).unwrap();
    assert_eq!(fs::read_to_string(&link).unwrap(), "hello");
    atomic_symlink(&link, &target_b).unwrap();
    assert_eq!(fs::read_to_string(&link).unwrap(), "world");

    // AdvisoryLock rejects symlink lockfile via O_NOFOLLOW
    let sym_lock = tmp.path().join("sym.lock");
    std::os::unix::fs::symlink(&target_a, &sym_lock).unwrap();
    assert!(AdvisoryLock::acquire(&sym_lock, LockMode::Exclusive, false).is_err());
}

#[test]
fn nix_loader_leaves_executable_wrappers_to_the_kernel() {
    use shiraz_platform::nix_env::is_script;
    let dir = tempfile::tempdir().unwrap();
    let tool = dir.path().join("tool");
    assert!(!is_script(dir.path()));
    assert!(!is_script(&tool));
    for (bytes, expected) in [
        (b"#!/bin/sh".as_slice(), true),
        (b"#", false),
        (b"\x7fELF", false),
    ] {
        std::fs::write(&tool, bytes).unwrap();
        assert_eq!(is_script(&tool), expected);
    }
}

#[test]
fn nix_env_recovery_with_synthetic_host() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::create_dir_all(root.join(".local/lib-nix")).unwrap();
    let fake_loader = tmp.path().join("ld-linux-aarch64.so.1");
    fs::write(&fake_loader, b"\x7fELF").unwrap();
    let maps_file = tmp.path().join("maps");
    fs::write(
        &maps_file,
        format!(
            "7f000000-7f001000 r-xp 00000000 00:01 123   {}\n",
            fake_loader.display()
        ),
    )
    .unwrap();
    let store = tmp.path().join("nix_store");
    let libglvnd = store.join("aaa-aarch64-unknown-linux-gnu-libglvnd-1.0/lib");
    fs::create_dir_all(&libglvnd).unwrap();
    fs::write(libglvnd.join("libEGL.so.1"), b"elf").unwrap();

    fs::write(
        root.join("bin/_shiraz-env.sh"),
        "export SHIRAZ_LOCAL_LIB_DIR=\"$ROOT/.local/lib-nix\"\nexport SKIP_ME=\"${VAR:-x}\"\n",
    )
    .unwrap();
    let parsed = parse_shiraz_env_script(&root);
    assert!(!parsed.contains_key("SKIP_ME"));
    assert_eq!(
        parsed.get("SHIRAZ_LOCAL_LIB_DIR").unwrap(),
        &root.join(".local/lib-nix").to_string_lossy().into_owned()
    );

    let etc_nixos = tmp.path().join("NIXOS");
    fs::write(&etc_nixos, b"").unwrap();
    let ctx = NixHostContext {
        machine: Cow::Borrowed("aarch64"),
        proc_maps_path: Cow::Borrowed(&maps_file),
        etc_nixos_path: Cow::Borrowed(&etc_nixos),
        nix_store_path: Cow::Borrowed(&store),
        opengl_driver_dir: Cow::Owned(tmp.path().join("missing-gl")),
        system_sw_lib_dir: Cow::Owned(tmp.path().join("missing-sw")),
        egl_vendor_json: Cow::Owned(tmp.path().join("missing-egl.json")),
        stub_ld_override: None,
        live_loader_override: None,
        loader_paths_override: Some(&["/nonexistent/stub-ld-aarch64.so.1"]),
    };
    assert!(is_nixos_stub_ld(&ctx));
    assert_eq!(
        live_loader_from_proc_maps(&ctx).as_deref(),
        Some(fake_loader.to_string_lossy().as_ref())
    );

    let defaults = compute_nix_runtime_defaults_with_context(Some(&root), &ctx);
    assert_eq!(
        defaults
            .get("SHIRAZ_HOST_SDL_RENDER_DRIVER")
            .map(String::as_str),
        Some("opengles2")
    );
    assert!(
        defaults
            .get("SHIRAZ_PREPEND_LIBRARY_PATH")
            .unwrap()
            .contains(&libglvnd.to_string_lossy().into_owned())
    );

    let mut env = BTreeMap::new();
    ensure_nix_runtime_env_with_context(&mut env, Some(&root), &ctx);
    assert_eq!(
        env.get("SHIRAZ_RUNTIME_LOADER").unwrap(),
        &fake_loader.to_string_lossy().into_owned()
    );
    assert_eq!(
        env.get("SHIRAZ_FAST_INSPECT").map(String::as_str),
        Some("1")
    );
}

#[test]
fn perf_boost_big_cpus_and_gpu_generation_guard() {
    let tmp = tempfile::tempdir().unwrap();
    let het = tmp.path().join("het");
    for i in 0..4 {
        let p = het.join(format!("cpu{i}/cpufreq"));
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("cpuinfo_max_freq"), "1766400\n").unwrap();
    }
    for i in 4..8 {
        let p = het.join(format!("cpu{i}/cpufreq"));
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("scaling_max_freq"), "2649600\n").unwrap();
    }
    assert_eq!(detect_big_cpus(Some(&het)), vec![4, 5, 6, 7]);
    let mut env = std::collections::BTreeMap::new();
    assert_eq!(mobile_input_cpus(&env, Some(&het)), None);
    env.insert("SHIRAZ_SINGLE_WINDOW".into(), "1".into());
    assert_eq!(
        mobile_input_cpus(&env, Some(&het)).as_deref(),
        Some("4,5,6,7")
    );
    env.insert("SHIRAZ_FORM_FACTOR".into(), "desktop".into());
    assert_eq!(mobile_input_cpus(&env, Some(&het)), None);
    env.insert("SHIRAZ_FORM_FACTOR".into(), "mobile".into());
    assert_eq!(
        mobile_input_cpus(&env, Some(&het)).as_deref(),
        Some("4,5,6,7")
    );
    for preset in ["", "4", "5,7"] {
        env.insert("SHIRAZ_INPUT_CPUS".into(), preset.into());
        assert_eq!(mobile_input_cpus(&env, Some(&het)), None);
    }
    env.remove("SHIRAZ_INPUT_CPUS");

    let hom = tmp.path().join("hom");
    for i in 0..4 {
        let p = hom.join(format!("cpu{i}/cpufreq"));
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("cpuinfo_max_freq"), "3000000\n").unwrap();
    }
    assert!(detect_big_cpus(Some(&hom)).is_empty());
    assert_eq!(mobile_input_cpus(&env, Some(&hom)), None);

    let devfreq = tmp.path().join("devfreq");
    let gpu = devfreq.join("5000000.qcom,kgsl-3d0-gpu");
    fs::create_dir_all(&gpu).unwrap();
    let min_p = gpu.join("min_freq");
    let max_p = gpu.join("max_freq");
    fs::write(&min_p, "180000000\n").unwrap();
    fs::write(&max_p, "710000000\n").unwrap();

    assert!(boost_gpu_freq_in(&devfreq, Duration::from_millis(80)));
    assert_eq!(fs::read_to_string(&min_p).unwrap().trim(), "710000000");
    // Second overlapping boost increments generation; first timer must NOT clobber
    std::thread::sleep(Duration::from_millis(30));
    assert!(boost_gpu_freq_in(&devfreq, Duration::from_millis(120)));
    std::thread::sleep(Duration::from_millis(70));
    assert_eq!(fs::read_to_string(&min_p).unwrap().trim(), "710000000");
    std::thread::sleep(Duration::from_millis(90));
    assert_eq!(fs::read_to_string(&min_p).unwrap().trim(), "180000000");
}

#[test]
fn resolve_non_strict_symlink_and_parent_edge_cases() {
    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let long_name = "x".repeat(60);
    let real = base.join("dir1").join(&long_name);
    fs::create_dir_all(real.join("a/b")).unwrap();
    let elsewhere = base.join("elsewhere/deep");
    fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, real.join("a/b_link")).unwrap();

    let sym = base.join("s");
    std::os::unix::fs::symlink(&real, &sym).unwrap();

    let p1 = sym.join("nonexistent/../sub");
    assert_eq!(resolve_non_strict(&p1).unwrap(), real.join("sub"));

    let p2 = sym.join("a/b/../../sub");
    assert_eq!(resolve_non_strict(&p2).unwrap(), real.join("sub"));

    let p3 = sym.join("nonexistent/../../sub");
    assert_eq!(resolve_non_strict(&p3).unwrap(), base.join("dir1/sub"));

    // Existing symlinked intermediate directory: `..` traverses canonical target, not lexical pop
    let p4 = sym.join("a/b_link/../../sub");
    assert_eq!(resolve_non_strict(&p4).unwrap(), base.join("sub"));

    // Crossing the >= 71-byte darwin_socket_directory threshold through symlink + `..`
    let d_sym = darwin_socket_directory_with_uid(&p1, 501).unwrap();
    let d_real = darwin_socket_directory_with_uid(&real.join("sub"), 501).unwrap();
    assert_eq!(d_sym, d_real);
    assert_eq!(d_sym.parent(), Some(Path::new("/tmp")));
    assert!(
        d_sym
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("shiraz-local-501-"))
    );
    assert_eq!(darwin_socket_directory_with_uid(&p2, 501).unwrap(), d_real);

    // `..` at root
    assert_eq!(
        resolve_non_strict(Path::new("/../../foo")).unwrap(),
        Path::new("/foo")
    );
    assert_eq!(
        resolve_non_strict(Path::new("/..")).unwrap(),
        Path::new("/")
    );
    assert_eq!(resolve_non_strict(Path::new("/.")).unwrap(), Path::new("/"));

    // Dangling symlink resolution + `..`
    let dangling = base.join("dangling");
    std::os::unix::fs::symlink(base.join("no_such_dir/nested"), &dangling).unwrap();
    assert_eq!(
        resolve_non_strict(&dangling.join("../sub")).unwrap(),
        base.join("no_such_dir/sub")
    );
}

#[test]
fn nix_env_parse_script_unclosed_quotes() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join("bin")).unwrap();
    fs::write(
        root.join("bin/_shiraz-env.sh"),
        "export UNCLOSED_DQ=\"abc\n\
         export UNCLOSED_SQ='xyz def\n\
         export UNCLOSED_HASH=\"abc#comment\n\
         export CLOSED_DQ=\"a b c\" # comment\n",
    )
    .unwrap();
    let parsed = parse_shiraz_env_script(root);
    assert_eq!(parsed.get("UNCLOSED_DQ").map(String::as_str), Some("\"abc"));
    assert_eq!(parsed.get("UNCLOSED_SQ").map(String::as_str), Some("'xyz"));
    assert_eq!(
        parsed.get("UNCLOSED_HASH").map(String::as_str),
        Some("\"abc")
    );
    assert_eq!(parsed.get("CLOSED_DQ").map(String::as_str), Some("a b c"));
}
