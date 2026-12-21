// SPDX-License-Identifier: GPL-3.0-only
//! These checks exercise the real CLI parser without contacting a server.
use clap::Parser;
use shiraz_cli::commands::Cli;
use std::process::Command;

#[test]
fn accepts_public_store_syntax() {
    for sub in [
        "list --category most-popular --page 3 --limit 4 --json",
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
