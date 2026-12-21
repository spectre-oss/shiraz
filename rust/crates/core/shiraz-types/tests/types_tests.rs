// SPDX-License-Identifier: GPL-3.0-only
use std::collections::BTreeMap;

use serde_json::json;
use shiraz_types::{
    Abi, ComponentName, DeviceProfile, HostOs, LaunchId, LaunchSettings, LogLevel, PROFILE_KEYS,
    PackageName, ProcessName, SandboxPolicy, Sha256, Uid, default_host_page_size,
    elf_needs_copy_load, is_normalized_abs_path, is_valid_java_name, native_abi,
    normalize_settings, supports_native_abis,
};

#[test]
fn test_package_name_parity() {
    assert!(PackageName::parse("com.example.app").is_ok());
    assert!(PackageName::parse("a.b_1").is_ok());
    for bad in [
        "",
        "noperiod",
        "../escape",
        "com.example/evil",
        "invalid",
        "com..app",
        "1com.app",
    ] {
        assert!(PackageName::parse(bad).is_err(), "should reject {bad:?}");
    }
    let long_ok = format!("a.{}", "b".repeat(1022));
    assert_eq!(long_ok.len(), 1024);
    assert!(PackageName::parse(&long_ok).is_ok());
    let too_long = format!("a.{}", "b".repeat(1023));
    assert!(PackageName::parse(&too_long).is_err());
}

#[test]
fn test_component_and_process_name_parity() {
    assert!(is_valid_java_name("app"));
    assert!(is_valid_java_name("com.example.$Main_1"));
    assert!(!is_valid_java_name(""));
    assert!(!is_valid_java_name("com..Main"));

    let pkg = PackageName::parse("com.example").unwrap();
    assert_eq!(
        ComponentName::qualify(&pkg, ".MainActivity")
            .unwrap()
            .as_str(),
        "com.example.MainActivity"
    );
    assert_eq!(
        ComponentName::qualify(&pkg, "MainActivity")
            .unwrap()
            .as_str(),
        "com.example.MainActivity"
    );
    assert_eq!(
        ComponentName::qualify(&pkg, "other.pkg.Activity")
            .unwrap()
            .as_str(),
        "other.pkg.Activity"
    );
    assert!(ComponentName::qualify(&pkg, "..Bad").is_err());
    assert!(ComponentName::qualify(&pkg, "").is_err());

    assert_eq!(
        ProcessName::normalize("sample.app", ":restart")
            .unwrap()
            .as_str(),
        "sample.app:restart"
    );
    assert_eq!(
        ProcessName::normalize("sample.app", "shared.worker")
            .unwrap()
            .as_str(),
        "shared.worker"
    );
    for bad in [
        "",
        ":",
        "../worker",
        "sample.app:one:two",
        "foreign:worker",
        "name\n-Dextra=x",
    ] {
        assert!(
            ProcessName::normalize("sample.app", bad).is_err(),
            "should reject process {bad:?}"
        );
    }

    // ProcessName::normalize must enforce MAX_NAME_LEN (1024) on the normalized result
    let pkg600 = "a".repeat(600);
    let suf600 = format!(":{}", "b".repeat(600));
    assert!(ProcessName::normalize(&pkg600, &suf600).is_err());
    let ok_norm = ProcessName::normalize("sample.app", &format!(":{}", "b".repeat(1013))).unwrap();
    assert_eq!(ok_norm.as_str().len(), 1024);
    assert_eq!(ProcessName::parse(ok_norm.as_str()).unwrap(), ok_norm);
}

#[test]
fn test_sha256_launch_id_and_uid() {
    let hex64 = "a".repeat(64);
    let sha = Sha256::parse(&hex64).unwrap();
    assert_eq!(sha.to_bytes(), [0xaa; 32]);
    assert_eq!(Sha256::from_bytes([0xaa; 32]), sha);
    assert!(Sha256::parse(&"A".repeat(64)).is_err());
    assert!(Sha256::parse(&"a".repeat(63)).is_err());

    let id = LaunchId::parse(&"0f".repeat(16)).unwrap();
    assert_eq!(id.as_str().len(), 32);
    assert!(LaunchId::parse(&"0F".repeat(16)).is_err());
    assert!(LaunchId::parse(&"a".repeat(31)).is_err());

    assert_eq!(Uid::new(10000).unwrap().get(), 10000);
    assert_eq!(Uid::new(19999).unwrap().get(), 19999);
    assert!(Uid::new(9999).is_err());
    assert!(Uid::new(20000).is_err());
    assert!(serde_json::from_str::<Uid>("true").is_err());
    assert!(serde_json::from_str::<Uid>("\"10000\"").is_err());
    assert!(serde_json::from_str::<Uid>("null").is_err());
}

#[test]
fn test_abi_and_host_os() {
    assert_eq!(HostOs::parse("Linux").unwrap(), HostOs::Linux);
    assert_eq!(HostOs::parse("macOS").unwrap(), HostOs::Darwin);
    assert_eq!(HostOs::parse("MINGW64_NT").unwrap(), HostOs::Windows);
    assert!(HostOs::parse("plan9").is_err());

    assert_eq!(native_abi(Some("amd64")), Some(Abi::X86_64));
    assert_eq!(native_abi(Some("arm64")), Some(Abi::Arm64V8a));
    assert_eq!(native_abi(Some("riscv64")), None);
    assert!(supports_native_abis(&[], Some("riscv64")));
    assert!(supports_native_abis(&["arm64-v8a"], Some("aarch64")));
    assert!(!supports_native_abis(&["x86_64"], Some("aarch64")));

    assert_eq!(
        default_host_page_size(HostOs::Darwin, Some(Abi::Arm64V8a)),
        16384
    );
    assert_eq!(
        default_host_page_size(HostOs::Linux, Some(Abi::Arm64V8a)),
        4096
    );
    assert!(elf_needs_copy_load(Some(4096), 16384).unwrap());
    assert!(!elf_needs_copy_load(Some(16384), 16384).unwrap());
    assert!(elf_needs_copy_load(None, 4096).unwrap());
    assert!(elf_needs_copy_load(Some(4096), 0).is_err());
}

#[test]
fn test_launch_settings_parity() {
    let d = normalize_settings(None).unwrap();
    assert_eq!(d.width, 360);
    assert_eq!(d.height, 640);
    assert_eq!(d.log_level, LogLevel::Info);
    assert!(!d.native_code);
    assert!(d.sandbox);
    assert!(d.allow_network);

    let ok = normalize_settings(Some(&json!({"sandbox": true, "allow_network": false}))).unwrap();
    assert!(ok.sandbox);
    assert!(!ok.allow_network);

    let ok_embed = normalize_settings(Some(&json!({
        "embed": {"input": "/run/user/1000/in", "frame": "/run/user/1000/frame"}
    })))
    .unwrap();
    assert!(ok_embed.embed.is_some());

    let invalid_cases = [
        json!([]),
        json!({"width": true}),
        json!({"width": null}),
        json!({"height": 0}),
        json!({"width": 8193}),
        json!({"width": 8192, "height": 8192}),
        json!({"timeout": true}),
        json!({"timeout": 0}),
        json!({"timeout": 2_147_483_648_i64}),
        json!({"frames": true}),
        json!({"frames": 601}),
        json!({"snapshot": "relative.ppm"}),
        json!({"device_profile": "/tmp/../profile.json"}),
        json!({"snapshot": "/tmp/a\0b"}),
        json!({"native_code": 1}),
        json!({"sandbox": 1}),
        json!({"allow_network": 0}),
        json!({"sandbox": false, "allow_network": false}),
        json!({"log_level": "unknown"}),
        json!({"classpath": "/tmp"}),
        json!({"embed": {"input": "/tmp/a", "frame": "/tmp/a"}}),
        json!({"embed": {"input": "/tmp/a", "frame": "/var/b"}}),
        json!({"embed": {"input": "/tmp/a"}}),
    ];
    for case in invalid_cases {
        assert!(
            normalize_settings(Some(&case)).is_err(),
            "should reject {case}"
        );
    }
    assert!(is_normalized_abs_path("/"));
    assert!(is_normalized_abs_path("//"));
    assert!(is_normalized_abs_path("//foo"));
    assert!(is_normalized_abs_path("//foo/bar"));
    assert!(!is_normalized_abs_path("///foo"));
    assert!(!is_normalized_abs_path("/foo//bar"));
    assert!(!is_normalized_abs_path("//foo/"));
    assert!(!is_normalized_abs_path("/foo/"));
    assert!(
        normalize_settings(Some(
            &json!({"snapshot": "//foo", "device_profile": "//bar"})
        ))
        .is_ok()
    );
    assert!(
        normalize_settings(Some(&json!({"embed": {"input": "//foo", "frame": "/bar"}}))).is_err()
    );
    assert!(
        normalize_settings(Some(
            &json!({"embed": {"input": "//foo", "frame": "//bar"}})
        ))
        .is_ok()
    );
    let _: LaunchSettings = LaunchSettings::from_json_str("{}").unwrap();
    // Direct serde::Deserialize enforces .validate()
    assert!(serde_json::from_str::<LaunchSettings>(r#"{"width":0}"#).is_err());
    let offline = serde_json::from_str::<LaunchSettings>(r#"{"allow_network":false}"#).unwrap();
    assert!(offline.sandbox && !offline.allow_network);
    assert!(
        serde_json::from_str::<LaunchSettings>(r#"{"sandbox":false,"allow_network":false}"#)
            .is_err()
    );
    assert!(serde_json::from_str::<LaunchSettings>(r#"{"snapshot":"relative"}"#).is_err());
}

#[test]
fn test_sandbox_policy_parity() {
    let pkg = PackageName::parse("com.example.app").unwrap();
    let mut policy = SandboxPolicy::new(pkg, "/data/app".into(), "/cache/app".into()).unwrap();
    assert_eq!(policy.memory_limit_mb, 2048);
    assert_eq!(policy.max_processes, 32);
    assert!(policy.allow_network);
    assert!(policy.allow_jit);

    let bad_json = json!({
        "package_name": "invalid",
        "data_dir": "/data",
        "cache_dir": "/cache"
    });
    assert!(serde_json::from_value::<SandboxPolicy>(bad_json).is_err());

    let bad_ctrl = json!({
        "package_name": "com.example.app",
        "data_dir": "/data\n",
        "cache_dir": "/cache"
    });
    assert!(serde_json::from_value::<SandboxPolicy>(bad_ctrl).is_err());
    assert!(
        serde_json::from_value::<SandboxPolicy>(json!({
            "package_name": "com.example.app",
            "data_dir": "/data",
            "cache_dir": "/cache",
            "memory_limit_mb": 0
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<SandboxPolicy>(json!({
            "package_name": "com.example.app",
            "data_dir": "/data",
            "cache_dir": "/cache",
            "max_processes": 0
        }))
        .is_err()
    );

    policy.memory_limit_mb = 0;
    assert!(policy.validate().is_err());
}

#[test]
fn test_device_profile_against_repo_configs() {
    assert_eq!(PROFILE_KEYS.len(), 34);
    let x86_props = include_str!("../../../../../config/app.properties");
    let arm64_props = include_str!("../../../../../config/app-arm64.properties");

    let x86 = DeviceProfile::parse_and_validate(x86_props, Some(Abi::X86_64)).unwrap();
    assert_eq!(x86.get("build.abi"), Some("x86_64"));
    assert!(DeviceProfile::parse_and_validate(x86_props, Some(Abi::Arm64V8a)).is_err());
    assert!(DeviceProfile::parse_and_validate(x86_props, None).is_err());

    let arm64 = DeviceProfile::parse_and_validate(arm64_props, Some(Abi::Arm64V8a)).unwrap();
    assert_eq!(arm64.get("build.abi"), Some("arm64-v8a"));
    assert!(DeviceProfile::parse_and_validate(arm64_props, Some(Abi::X86_64)).is_err());

    // Negative tests matching test_device_profile.py
    let bad_modem = x86_props.replace("telephony.simOperator=\n", "telephony.simOperator=310260\n");
    assert!(DeviceProfile::parse_and_validate(&bad_modem, Some(Abi::X86_64)).is_err());

    let bad_display = x86_props.replace("build.incremental=4944403", "build.incremental=1");
    assert!(DeviceProfile::parse_and_validate(&bad_display, Some(Abi::X86_64)).is_err());

    let bad_sensors = x86_props.replace("sensors.available=false", "sensors.available=true");
    assert!(DeviceProfile::parse_and_validate(&bad_sensors, Some(Abi::X86_64)).is_err());

    let bad_bright = x86_props.replace(
        "settings.screenBrightness=128",
        "settings.screenBrightness=300",
    );
    assert!(DeviceProfile::parse_and_validate(&bad_bright, Some(Abi::X86_64)).is_err());

    // Roundtrip properties text (including bare \r line endings matching Python .splitlines())
    let reparsed =
        DeviceProfile::parse_and_validate(&x86.to_properties_text(), Some(Abi::X86_64)).unwrap();
    assert_eq!(reparsed, x86);
    let cr_only = x86.to_properties_text().replace('\n', "\r");
    let reparsed_cr = DeviceProfile::parse_and_validate(&cr_only, Some(Abi::X86_64)).unwrap();
    assert_eq!(reparsed_cr, x86);

    let mut extra_map = BTreeMap::new();
    extra_map.insert("broken".into(), "yes".into());
    assert!(DeviceProfile::from_map_with_abi(extra_map, Some(Abi::X86_64)).is_err());
}
