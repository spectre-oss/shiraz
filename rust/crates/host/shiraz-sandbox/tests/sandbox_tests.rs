// SPDX-License-Identifier: GPL-3.0-only
//! Unit tests for `shiraz-sandbox`.

use std::path::Path;

use shiraz_sandbox::darwin_seatbelt::{
    build_macos_entitlements, build_macos_seatbelt_profile, escape_sbpl,
    wrap_macos_seatbelt_command,
};
use shiraz_sandbox::linux_landlock::landlock_abi_version;
use shiraz_sandbox::linux_namespaces::{LinuxNamespaceConfig, probe_user_namespaces};
use shiraz_sandbox::linux_seccomp::{SeccompArch, build_no_network_bpf};
use shiraz_sandbox::policy::{
    LinuxExecPlan, PrepareOptions, SandboxPlan, build_linux_landlock_policy_with,
    prepare_sandbox_launch, resolve_sandbox_backend, sandbox_plan,
};
use shiraz_sandbox::rlimits::apply_linux_rlimits;
use shiraz_sandbox::win32_job::build_windows_sandbox_config;
use shiraz_types::{HostOs, PackageName, SandboxPolicy};

fn sample_policy(allow_network: bool, allow_jit: bool) -> SandboxPolicy {
    SandboxPolicy {
        package_name: PackageName::parse("org.shiraz.sample").unwrap(),
        data_dir: "/tmp/shiraz/data/org.shiraz.sample".to_owned(),
        cache_dir: "/tmp/shiraz/cache/org.shiraz.sample".to_owned(),
        read_only_paths: vec!["/opt/shiraz/runtime".to_owned()],
        extra_read_write_paths: Vec::new(),
        allow_network,
        allow_jit,
        memory_limit_mb: 1024,
        max_processes: 16,
    }
}

#[test]
fn backend_resolution_all_three_oses() {
    assert_eq!(
        resolve_sandbox_backend(Some(HostOs::Linux)).unwrap(),
        "landlock-seccomp"
    );
    assert_eq!(
        resolve_sandbox_backend(Some(HostOs::Darwin)).unwrap(),
        "seatbelt-app-sandbox"
    );
    assert_eq!(
        resolve_sandbox_backend(Some(HostOs::Windows)).unwrap(),
        "job-object-restricted-token"
    );
}

#[test]
fn linux_plan_and_nix_store_auto_allow() {
    let policy = sample_policy(false, true);
    let with_nix = build_linux_landlock_policy_with(&policy, true, |p| {
        matches!(
            p,
            "/nix/store" | "/run/opengl-driver" | "/run/current-system"
        )
    });
    assert_eq!(with_nix.backend, "landlock-seccomp");
    assert!(with_nix.no_new_privs);
    assert!(with_nix.read_write_paths.contains(&policy.cache_dir));
    for global in [
        "/", "/dev", "/dev/shm", "/tmp", "/home", "/usr", "/proc", "/sys", "/etc", "/run",
    ] {
        assert!(
            !with_nix
                .read_write_paths
                .iter()
                .chain(&with_nix.read_only_paths)
                .any(|p| p == global)
        );
    }
    assert!(with_nix.seccomp_deny_network);
    assert_eq!(with_nix.rlimit_as_bytes, 1024 * 1024 * 1024);
    assert_eq!(with_nix.rlimit_nproc, 16);
    assert!(with_nix.read_only_paths.contains(&"/nix/store".to_owned()));
    assert!(
        with_nix
            .read_only_paths
            .contains(&"/run/opengl-driver".to_owned())
    );
    assert!(
        with_nix
            .read_only_paths
            .contains(&"/run/current-system".to_owned())
    );

    let without_nix = build_linux_landlock_policy_with(&policy, false, |_| false);
    assert!(
        !without_nix
            .read_only_paths
            .contains(&"/nix/store".to_owned())
    );
}

#[test]
fn darwin_seatbelt_entitlements_and_escaping() {
    let policy = sample_policy(false, true);
    let profile = build_macos_seatbelt_profile(&policy).unwrap();
    assert!(profile.starts_with("(version 1)\n"));
    assert!(profile.contains("(deny default)\n"));
    assert!(profile.contains("(allow device-camera)\n"));
    assert!(profile.contains("(allow process-info-codesignature)\n"));
    assert!(profile.contains("(deny network*)\n"));
    assert!(profile.contains("  (subpath \"/opt/shiraz/runtime\")\n"));
    assert!(profile.contains("  (subpath \"/tmp/shiraz/data/org.shiraz.sample\")\n"));
    assert!(profile.contains(
        "(allow file-issue-extension\n  (subpath \"/tmp/shiraz/data/org.shiraz.sample\")\n"
    ));
    assert!(profile.contains("(extension-class \"com.apple.app-sandbox.read\")\n"));

    let mut no_ro = policy.clone();
    no_ro.read_only_paths.clear();
    let no_ro_profile = build_macos_seatbelt_profile(&no_ro).unwrap();
    assert!(no_ro_profile.contains("(allow file-issue-extension\n"));
    assert!(!no_ro_profile.contains("(extension-class \"com.apple.app-sandbox.read\")\n"));

    let ent = build_macos_entitlements(&policy, false);
    assert_eq!(ent.get("com.apple.security.app-sandbox"), Some(&true));
    assert_eq!(ent.get("com.apple.security.cs.allow-jit"), Some(&true));
    assert!(!ent.contains_key("com.apple.security.network.client"));

    assert_eq!(escape_sbpl(r#"a\b"c"#).unwrap(), r#"a\\b\"c"#);
    assert!(escape_sbpl("bad\npath").is_err());

    let wrapped = wrap_macos_seatbelt_command(&["/bin/echo".to_owned()], "/tmp/app.sb").unwrap();
    assert_eq!(
        wrapped,
        vec!["/usr/bin/sandbox-exec", "-f", "/tmp/app.sb", "/bin/echo"]
    );
    assert!(wrap_macos_seatbelt_command(&[], "/tmp/app.sb").is_err());
}

#[test]
fn windows_config_and_prepare_launch_all_oses() {
    let policy = sample_policy(true, true);
    let win = build_windows_sandbox_config(&policy);
    assert_eq!(win.backend, "job-object-restricted-token");
    assert!(win.job_object.kill_on_job_close);
    assert_eq!(win.job_object.active_process_limit, 16);
    assert!(win.restricted_token.disable_max_privilege);

    let tmp = tempfile::tempdir().unwrap();
    let cmd = vec!["/bin/echo".to_owned(), "ok".to_owned()];

    let linux = prepare_sandbox_launch(
        &policy,
        &cmd,
        &tmp.path().join("linux"),
        PrepareOptions {
            system: Some(HostOs::Linux),
            sandbox_exec_path: Some(Path::new("/usr/bin/shiraz-sandbox-exec")),
        },
    )
    .unwrap();
    assert_eq!(linux.backend, "landlock-seccomp");
    assert!(linux.plan_path.is_file());
    assert_eq!(linux.command[0], "/usr/bin/shiraz-sandbox-exec");
    assert_eq!(linux.command[2], "--");

    let darwin = prepare_sandbox_launch(
        &policy,
        &cmd,
        &tmp.path().join("darwin"),
        PrepareOptions {
            system: Some(HostOs::Darwin),
            sandbox_exec_path: None,
        },
    )
    .unwrap();
    assert_eq!(darwin.backend, "seatbelt-app-sandbox");
    assert!(darwin.profile_path.as_ref().unwrap().is_file());
    assert_eq!(darwin.command[0], "/usr/bin/sandbox-exec");

    let windows = prepare_sandbox_launch(
        &policy,
        &cmd,
        &tmp.path().join("windows"),
        PrepareOptions {
            system: Some(HostOs::Windows),
            sandbox_exec_path: None,
        },
    )
    .unwrap();
    assert_eq!(windows.backend, "job-object-restricted-token");
    assert_eq!(windows.command, cmd);
    assert!(matches!(
        sandbox_plan(&policy, Some(HostOs::Windows)).unwrap(),
        SandboxPlan::Windows(_)
    ));
}

#[test]
fn seccomp_bpf_bytecode_and_exec_plan_validation() {
    let x86 = build_no_network_bpf(SeccompArch::X86_64);
    assert_eq!(x86.len(), 18);
    assert_eq!(x86[1].k, 0xC000_003E);
    assert_eq!(x86[4].k, 0x4000_0000);

    let arm = build_no_network_bpf(SeccompArch::Aarch64);
    assert_eq!(arm.len(), 16);
    assert_eq!(arm[1].k, 0xC000_00B7);

    let minimal: LinuxExecPlan =
        serde_json::from_str(r#"{"read_only_paths":["/usr"],"seccomp_deny_network":true}"#)
            .unwrap();
    assert!(minimal.no_new_privs);
    assert!(minimal.seccomp_deny_network);
    assert!(minimal.namespaces.is_none());
    minimal.validate().unwrap();
    let minimal_json = serde_json::to_string(&minimal).unwrap();
    assert!(!minimal_json.contains("\"namespaces\""));

    let with_ns: LinuxExecPlan = serde_json::from_str(
        r#"{"namespaces":{"user":true,"uts":true,"ipc":true,"net":true},"read_only_paths":["/usr"]}"#,
    )
    .unwrap();
    assert_eq!(
        with_ns.namespaces,
        Some(LinuxNamespaceConfig {
            user: true,
            uts: true,
            ipc: true,
            net: true,
        })
    );
    assert!(with_ns.namespaces.as_ref().unwrap().any_enabled());

    let zero_rlimit: LinuxExecPlan = serde_json::from_str(r#"{"rlimit_as_bytes":0}"#).unwrap();
    assert!(zero_rlimit.validate().is_err());
    assert!(apply_linux_rlimits(Some(0), None).is_err());
    assert!(apply_linux_rlimits(None, Some(0)).is_err());

    // Ensure Landlock ABI and userns probes work safely without mutating this process
    let _abi = landlock_abi_version();
    let _userns = probe_user_namespaces();
}

#[test]
fn prepare_sandbox_launch_escapes_non_ascii_json() {
    let policy = SandboxPolicy {
        package_name: PackageName::parse("org.shiraz.unicode").unwrap(),
        data_dir: "/tmp/d_café".to_owned(),
        cache_dir: "/tmp/c_café".to_owned(),
        read_only_paths: vec!["/opt/🚀/runtime".to_owned()],
        extra_read_write_paths: Vec::new(),
        allow_network: false,
        allow_jit: true,
        memory_limit_mb: 512,
        max_processes: 8,
    };
    let tmp = tempfile::tempdir().unwrap();
    let launch = prepare_sandbox_launch(
        &policy,
        &["/bin/echo".to_owned(), "ok".to_owned()],
        tmp.path(),
        PrepareOptions {
            system: Some(HostOs::Linux),
            sandbox_exec_path: Some(Path::new("/usr/bin/shiraz-sandbox-exec")),
        },
    )
    .unwrap();
    let text = std::fs::read_to_string(&launch.plan_path).unwrap();
    assert!(text.is_ascii(), "expected ASCII-only JSON: {text}");
    assert!(text.contains(r"\u00e9"), "missing \\u00e9 in {text}");
    assert!(
        text.contains(r"\ud83d\ude80"),
        "missing surrogate pair in {text}"
    );
}
