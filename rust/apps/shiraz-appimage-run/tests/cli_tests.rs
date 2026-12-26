// SPDX-License-Identifier: GPL-3.0-only
//! Integration tests for the `shiraz-appimage-run` CLI binary.

use std::process::Command;

use sha2::{Digest, Sha256};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_shiraz-appimage-run")
}

#[test]
fn help_and_short_help_succeed_without_launch_properties() {
    for flag in ["--help", "-h"] {
        let out = Command::new(bin())
            .arg(flag)
            .env_remove("SHIRAZ_APPDIR")
            .env_remove("APPIMAGE")
            .output()
            .expect("run launcher with help flag");
        assert!(
            out.status.success(),
            "{flag} failed: status={} stderr={}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            stdout.contains("Usage: AppRun"),
            "missing usage line: {stdout}"
        );
        assert!(
            stdout.contains("--diagnose"),
            "missing --diagnose in help: {stdout}"
        );
        assert!(
            stdout.contains("--no-internet"),
            "missing --no-internet in help: {stdout}"
        );
    }
}

#[test]
fn diagnose_succeeds_and_reports_structured_fields() {
    let out = Command::new(bin())
        .arg("--diagnose")
        .env_remove("SHIRAZ_APPDIR")
        .env_remove("APPIMAGE")
        .output()
        .expect("run launcher --diagnose");
    assert!(
        out.status.success(),
        "--diagnose failed: status={} stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    for expected in [
        "AppDir:",
        "launch.properties: missing",
        "Sandbox backend:",
        "Landlock ABI:",
        "User namespaces:",
        "Sandbox policy:",
        "Network policy: unrestricted",
        "Host ABI:",
        "Page size bytes:",
        "SHIRAZ01 overlay:",
        "PipeWire socket:",
        "Mesa EGL vendor:",
        "Fonts config:",
        "XKB config root:",
    ] {
        assert!(
            stdout.contains(expected),
            "missing '{expected}' in --diagnose output:\n{stdout}"
        );
    }
}

#[test]
fn diagnose_json_emits_valid_structured_document() {
    let appdir = tempfile::tempdir().expect("temp appdir");
    let share = appdir.path().join("usr/share/shiraz");
    std::fs::create_dir_all(&share).expect("create share dir");
    let props = "\
package=com.example.diag
application=com.example.diag.App
activity=com.example.diag.MainActivity
sha256=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
version=1.2.3
";
    std::fs::write(share.join("launch.properties"), props).expect("write launch.properties");

    // Append a valid SHIRAZ01 footer to a dummy APPIMAGE file.
    let payload = b"dummy-overlay-payload-bytes";
    let digest = Sha256::digest(payload);
    let mut image = b"BASE".to_vec();
    image.extend_from_slice(payload);
    image.extend_from_slice(&digest);
    image.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    image.extend_from_slice(b"SHIRAZ01");
    let fake_appimage = tempfile::NamedTempFile::new().expect("temp appimage");
    std::fs::write(fake_appimage.path(), &image).expect("write fake appimage");

    let out = Command::new(bin())
        .args([
            "--diagnose",
            "--json",
            "--no-internet",
            "--appdir",
            appdir.path().to_str().expect("utf8 path"),
        ])
        .env("APPIMAGE", fake_appimage.path())
        .env("HOME", appdir.path())
        .env("XDG_DATA_HOME", "relative")
        .env("XDG_CACHE_HOME", "")
        .env("XDG_STATE_HOME", appdir.path().join("custom state"))
        .output()
        .expect("run launcher --diagnose --json");
    assert!(
        out.status.success(),
        "--diagnose --json failed: status={} stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let val: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("valid diagnostic JSON");
    assert_eq!(val["launch_properties_present"], true);
    assert_eq!(val["package"], "com.example.diag");
    assert_eq!(val["version"], "1.2.3");
    for (field, suffix) in [
        ("data_dir", ".local/share/shiraz-apps/com.example.diag"),
        ("cache_dir", ".cache/shiraz-apps/com.example.diag"),
        ("log_dir", "custom state/shiraz-apps/com.example.diag/runs"),
    ] {
        let path = appdir.path().canonicalize().unwrap().join(suffix);
        assert_eq!(val[field], path.to_str().unwrap());
        assert!(!path.exists(), "diagnostics created {field}");
    }
    assert_eq!(val["network_policy"], "offline (enforced at launch)");
    assert_eq!(val["overlay_status"], "present");
    assert_eq!(val["overlay_footer"]["payload_size"], payload.len() as u64);
    assert!(val["landlock_abi"].is_i64());
    assert!(val["user_namespaces_available"].is_boolean());
    assert!(val["paths"].is_object());
}

#[test]
fn conflicting_no_sandbox_and_no_internet_fails_with_clear_error() {
    let out = Command::new(bin())
        .args(["--no-sandbox", "--no-internet"])
        .output()
        .expect("run conflicting flags");
    assert!(!out.status.success(), "conflicting flags must fail");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("--no-sandbox") && stderr.contains("--no-internet"),
        "expected clear conflict message, got: {stderr}"
    );
}

#[test]
fn launcher_version_matches_the_repository_without_a_payload() {
    let output = Command::new(bin())
        .arg("--launcher-version")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        concat!(
            "Shiraz Rust AppImage launcher ",
            include_str!("../../../../VERSION")
        )
    );
}

#[test]
fn install_subcommand_registers_desktop_entry_via_shiraz_desktop() {
    let appdir = tempfile::tempdir().expect("temp appdir");
    let share = appdir.path().join("usr/share/shiraz");
    std::fs::create_dir_all(&share).expect("create share dir");
    std::fs::write(
        share.join("launch.properties"),
        "\
package=com.example.installtest
application=com.example.installtest.App
activity=com.example.installtest.MainActivity
sha256=abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789
version=2.0.1
",
    )
    .expect("write launch.properties");
    std::fs::write(share.join("original.apk"), b"PK\x03\x04stub").expect("write apk");
    std::fs::write(appdir.path().join("AppRun"), b"#!/bin/sh\n").expect("write AppRun");
    std::fs::write(
        appdir.path().join("shiraz-icon.png"),
        b"\x89PNG\r\n\x1a\nstub",
    )
    .expect("write icon");
    std::fs::write(
        appdir.path().join("shiraz.desktop"),
        "[Desktop Entry]\nName=Install Test App\nExec=AppRun\nIcon=shiraz-icon\n",
    )
    .expect("write desktop entry");

    let xdg_data = tempfile::tempdir().expect("temp xdg data");
    let out = Command::new(bin())
        .args([
            "install",
            "--appdir",
            appdir.path().to_str().expect("utf8 path"),
        ])
        .env("XDG_DATA_HOME", xdg_data.path())
        .env_remove("FLATPAK_ID")
        .output()
        .expect("run install subcommand");
    assert!(
        out.status.success(),
        "install failed: status={} stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let launcher = xdg_data
        .path()
        .join("applications/com.example.installtest.Shiraz.desktop");
    assert!(
        launcher.is_file(),
        "expected desktop file at {}",
        launcher.display()
    );
    let contents = std::fs::read_to_string(&launcher).expect("read desktop file");
    let exec = contents
        .lines()
        .find(|line| line.starts_with("Exec="))
        .unwrap();
    assert!(exec.contains("AppRun"), "{exec}");
    assert!(
        !exec.contains("original.apk") && !exec.contains(" run "),
        "{exec}"
    );
    assert!(contents.contains("Name=Install Test App"));
    assert!(contents.contains("X-Shiraz-Package=com.example.installtest"));
    assert!(
        xdg_data
            .path()
            .join("icons/hicolor/256x256/apps/com.example.installtest.Shiraz.png")
            .is_file()
    );
}
