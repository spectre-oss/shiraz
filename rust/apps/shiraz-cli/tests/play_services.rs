// SPDX-License-Identifier: GPL-3.0-only
use clap::Parser;
use serde_json::Value;
use shiraz_cli::commands::Cli;
use std::fs;
use std::process::Command;

#[test]
fn explicit_launch_controls_are_mutually_exclusive() {
    for sub in [
        "run example.apk --no-network",
        "run example.apk",
        "store run a/b --offline",
        "launch-app org.example.app",
        "run-session --registry test org.example.app",
        "serve-session --registry test",
    ] {
        for option in [
            "",
            " --enable-google-services",
            " --disable-google-services",
        ] {
            Cli::try_parse_from(format!("shiraz {sub}{option}").split_whitespace()).unwrap();
        }
        let conflict = format!("shiraz {sub} --enable-google-services --disable-google-services");
        assert!(Cli::try_parse_from(conflict.split_whitespace()).is_err());
    }
}

#[test]
fn only_host_config_affects_status() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("cfg/shiraz/config.json");
    let status = |args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_shiraz-cli"))
            .env_clear()
            .env("HOME", dir.path())
            .env("XDG_CONFIG_HOME", dir.path().join("cfg"))
            .env("SHIRAZ_INTERNAL_GOOGLE_SERVICES", "1")
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let info: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(info["automatic_google_requests"], false);
        assert_eq!(info["config"], config.to_string_lossy().as_ref());
        assert_eq!(info["catalog"]["package"], "com.google.android.gms");
        let services = info["catalog"]["services"].as_array().unwrap();
        let blocked = info["catalog"]["disabled"].as_object().unwrap();
        let supported = services.iter().filter_map(|s| s["id"].as_u64());
        assert_eq!(blocked.len() + supported.clone().count(), 163);
        for id in supported {
            assert!(!blocked.contains_key(&id.to_string()));
        }
        assert!(
            info["reference"]
                .as_str()
                .unwrap()
                .starts_with("https://github.com/microg/GmsCore/")
        );
        info["mode"].clone()
    };
    assert_eq!(status(&["play-services", "status", "--json"]), "off");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&config, r#"{"enable_google_services": true}"#).unwrap();
    assert_eq!(status(&["gms", "list", "--json"]), "local");
    fs::write(&config, r#"{"enable_google_services": false}"#).unwrap();
    assert_eq!(status(&["gms", "status", "--json"]), "off");
}

#[test]
fn offline_notice_credits_the_protocol_reference() {
    let out = Command::new(env!("CARGO_BIN_EXE_shiraz-cli"))
        .env_clear()
        .args(["play-services", "license"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let notice = String::from_utf8(out.stdout).unwrap();
    assert!(notice.contains("microG GmsCore"));
    assert!(notice.contains("ZXing Core"));
    assert!(notice.contains("Apache License"));
    assert!(notice.contains("END OF TERMS AND CONDITIONS"));
}
