// SPDX-License-Identifier: GPL-3.0-only
//! These checks exercise the real CLI parser without contacting a server.
use clap::Parser;
use shiraz_cli::commands::Cli;
use std::process::Command;

#[test]
fn accepts_public_store_syntax() {
    for sub in [
        "list --category most-popular --page 3 --limit 4 --json",
        "list --offline --category topics/media",
        "search --offline music",
        "sync --json",
        "fetch-db",
        "source --json",
        "install a/b --version v2 --json",
        "installed",
        "updates a/b --json",
        "update --all --check",
        "update a/b --version v2 --asset app.apk",
        "run a/b --offline --no-network",
        "search open source calculator --limit 20",
        "versions https://github.com/FossifyOrg/Calculator",
        "run a/b --version app/v1.2 --asset universal.apk --no-network --width 400 --height 680",
        "fetch a/b --tag v2 --output /tmp/result.apk",
        "license",
    ] {
        for name in ["store", "komi"] {
            Cli::try_parse_from(["shiraz", name].into_iter().chain(sub.split(' '))).unwrap();
        }
    }
}

#[test]
fn refuses_non_github_targets_and_unsafe_options() {
    for sub in [
        "list --limit 0",
        "list --page 0",
        "list --limit 101",
        "search",
        "versions https://example.org/a/b",
        "versions ../../repo",
        "run owner/repo --no-sandbox",
        "run owner/repo --sha256 abc",
        "run owner/repo --native-split unverified.apk",
        "fetch owner/repo",
        "update",
        "update --all --asset app.apk",
        "update --all --version v2",
        "update --all foo/bar",
        "install https://example.net/x/y",
        "update foo/bar --check --sha256 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    ] {
        assert!(
            Cli::try_parse_from(["shiraz", "store"].into_iter().chain(sub.split(' '))).is_err(),
            "{sub}"
        );
    }
}

#[test]
fn attribution_available_offline() {
    let output = Command::new(env!("CARGO_BIN_EXE_shiraz-cli"))
        .args(["store", "license"])
        .env_clear()
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    for phrase in [
        "komi-store/komi-store",
        "GPL-3.0-only",
        "Apache License",
        "TERMS AND CONDITIONS",
    ] {
        assert!(text.contains(phrase));
    }
}

#[test]
fn offline_commands_never_require_a_network_or_an_existing_database() {
    let temp = tempfile::tempdir().unwrap();
    let store = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_shiraz-cli"))
            .arg("store")
            .args(args)
            .env_clear()
            .env("HOME", temp.path())
            .output()
            .unwrap()
    };
    let response = store(&["source", "--json"]);
    assert!(response.status.success());
    let source: serde_json::Value = serde_json::from_slice(&response.stdout).unwrap();
    assert!(source["snapshot"].is_null());
    assert_eq!(
        source["source"]["project"],
        "https://github.com/komi-store/komi-store"
    );
    for action in ["updates", "installed"] {
        let response = store(&[action, "--json"]);
        assert!(response.status.success());
        let empty: serde_json::Value = serde_json::from_slice(&response.stdout).unwrap();
        assert_eq!(empty["apps"], serde_json::json!([]));
    }
    for args in [
        vec!["list", "--offline"],
        vec!["search", "my app", "--offline"],
    ] {
        let result = store(&args);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("store sync"));
    }
    let missing = store(&["run", "foo/bar", "--offline"]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("No installed copy"));
}
