// SPDX-License-Identifier: GPL-3.0-only
//! Unit and integration tests for `shiraz-cli`.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use shiraz_cli::commands::jobs::render_job_service_unit;
use shiraz_cli::commands::package::certificate_digests;
use shiraz_cli::multicall::{Argv0Action, dispatch_argv0};
use tempfile::TempDir;

fn cli_bin() -> &'static str {
    env!("CARGO_BIN_EXE_shiraz-cli")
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

fn build_apk(path: &Path, package: &str, label: &str) {
    let file = std::fs::File::create(path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let opts = zip::write::SimpleFileOptions::default();
    let manifest = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
        <manifest xmlns:android=\"http://schemas.android.com/apk/res/android\" \
        package=\"{package}\" android:versionCode=\"1\" android:versionName=\"1.0\">\
        <uses-sdk android:minSdkVersion=\"24\" android:targetSdkVersion=\"33\"/>\
        <application android:label=\"{label}\">\
        <activity android:name=\".MainActivity\" android:exported=\"true\">\
        <intent-filter>\
        <action android:name=\"android.intent.action.MAIN\"/>\
        <category android:name=\"android.intent.category.LAUNCHER\"/>\
        </intent-filter>\
        </activity>\
        </application>\
        </manifest>"
    );
    zip.start_file("AndroidManifest.xml", opts).unwrap();
    zip.write_all(manifest.as_bytes()).unwrap();
    zip.start_file("classes.dex", opts).unwrap();
    zip.write_all(&minimal_dex()).unwrap();
    zip.finish().unwrap();
}

fn build_v2_signed_apk(path: &Path, cert_bytes: &[u8]) {
    build_apk(path, "org.signed.v2", "SignedV2");
    let orig = std::fs::read(path).unwrap();
    let eocd_pos = orig.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
    let cd_offset =
        u32::from_le_bytes(orig[eocd_pos + 16..eocd_pos + 20].try_into().unwrap()) as usize;

    let mut certs = Vec::new();
    certs.extend_from_slice(&(cert_bytes.len() as u32).to_le_bytes());
    certs.extend_from_slice(cert_bytes);

    let mut signed_data = Vec::new();
    signed_data.extend_from_slice(&0u32.to_le_bytes()); // digests len = 0
    signed_data.extend_from_slice(&(certs.len() as u32).to_le_bytes());
    signed_data.extend_from_slice(&certs);

    let mut signer = Vec::new();
    signer.extend_from_slice(&(signed_data.len() as u32).to_le_bytes());
    signer.extend_from_slice(&signed_data);

    let mut signers = Vec::new();
    signers.extend_from_slice(&(signer.len() as u32).to_le_bytes());
    signers.extend_from_slice(&signer);

    let mut v2_value = Vec::new();
    v2_value.extend_from_slice(&(signers.len() as u32).to_le_bytes());
    v2_value.extend_from_slice(&signers);

    let pair_len = (4 + v2_value.len()) as u64;
    let mut pairs = Vec::new();
    pairs.extend_from_slice(&pair_len.to_le_bytes());
    pairs.extend_from_slice(&0x7109_871Au32.to_le_bytes());
    pairs.extend_from_slice(&v2_value);

    let block_size = (pairs.len() + 24) as u64;
    let mut sig_block = Vec::new();
    sig_block.extend_from_slice(&block_size.to_le_bytes());
    sig_block.extend_from_slice(&pairs);
    sig_block.extend_from_slice(&block_size.to_le_bytes());
    sig_block.extend_from_slice(b"APK Sig Block 42");

    let new_cd_offset = (cd_offset + sig_block.len()) as u32;
    let mut out = Vec::with_capacity(orig.len() + sig_block.len());
    out.extend_from_slice(&orig[..cd_offset]);
    out.extend_from_slice(&sig_block);
    out.extend_from_slice(&orig[cd_offset..]);
    let new_eocd_pos = eocd_pos + sig_block.len();
    out[new_eocd_pos + 16..new_eocd_pos + 20].copy_from_slice(&new_cd_offset.to_le_bytes());
    std::fs::write(path, out).unwrap();
}

#[test]
fn multicall_argv0_dispatch_table() {
    assert_eq!(
        dispatch_argv0(
            OsString::from("/usr/bin/shiraz-daemon").as_os_str(),
            &[OsString::from("--no-aot")]
        ),
        Argv0Action::ExecDaemon(vec![OsString::from("--no-aot")])
    );
    assert_eq!(
        dispatch_argv0(
            OsString::from("shiraz-ctl").as_os_str(),
            &[OsString::from("status")]
        ),
        Argv0Action::CliArgs(vec![OsString::from("ctl"), OsString::from("status")])
    );
    assert_eq!(
        dispatch_argv0(
            OsString::from("shiraz-launch").as_os_str(),
            &[OsString::from("org.demo.app")]
        ),
        Argv0Action::CliArgs(vec![
            OsString::from("launch-app"),
            OsString::from("org.demo.app")
        ])
    );
    assert_eq!(
        dispatch_argv0(
            OsString::from("shiraz-install-apk").as_os_str(),
            &[OsString::from("app.apk")]
        ),
        Argv0Action::CliArgs(vec![
            OsString::from("install-app"),
            OsString::from("app.apk")
        ])
    );
    assert_eq!(
        dispatch_argv0(
            OsString::from("shiraz").as_os_str(),
            &[OsString::from("daemon"), OsString::from("--no-prewarm")]
        ),
        Argv0Action::ExecDaemon(vec![OsString::from("--no-prewarm")])
    );
}

#[test]
fn job_service_unit_rendering_and_validation() {
    let rendered = render_job_service_unit(
        Path::new("/opt/shiraz%test"),
        Path::new("/usr/bin/python3"),
        Path::new("/var/lib/shiraz/reg"),
    )
    .unwrap();
    assert!(rendered.contains("[Unit]"));
    assert!(rendered.contains("[Service]"));
    assert!(rendered.contains("PYTHONPATH=/opt/shiraz%%test/src"));
    assert!(rendered.contains("serve-jobs --registry \"/var/lib/shiraz/reg\""));

    assert!(
        render_job_service_unit(
            Path::new("relative/path"),
            Path::new("/usr/bin/python3"),
            Path::new("/var/reg"),
        )
        .is_err()
    );
    assert!(
        render_job_service_unit(
            Path::new("/opt/a:b"),
            Path::new("/usr/bin/python3"),
            Path::new("/var/reg"),
        )
        .is_err()
    );
    assert!(
        render_job_service_unit(
            Path::new("/opt/a/../b"),
            Path::new("/usr/bin/python3"),
            Path::new("/var/reg"),
        )
        .is_err()
    );
}

#[test]
fn signer_extracts_v2_der_certificate_digest() {
    let tmp = TempDir::new().unwrap();
    let apk = tmp.path().join("signed.apk");
    // Minimal valid DER SEQUENCE (tag 0x30, len 2, payload 0x05 0x00 NULL).
    let cert = [0x30u8, 0x02, 0x05, 0x00];
    build_v2_signed_apk(&apk, &cert);
    let mut h = Sha256::new();
    h.update(cert);
    let expected: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();

    let digests = certificate_digests(&apk).unwrap();
    assert_eq!(digests, vec![expected]);
}

#[test]
fn signer_rejects_overflowing_signing_block_pair_length_cleanly() {
    let tmp = TempDir::new().unwrap();
    for bad_len in [0xFFFF_FFFF_FFFF_FFF8u64, u64::MAX] {
        let apk = tmp.path().join(format!("malformed_{bad_len:x}.apk"));
        build_apk(&apk, "org.bad.signer", "BadSigner");
        let orig = std::fs::read(&apk).unwrap();
        let eocd_pos = orig.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
        let cd_offset =
            u32::from_le_bytes(orig[eocd_pos + 16..eocd_pos + 20].try_into().unwrap()) as usize;

        // 16-byte pair entry (8-byte overflowing u64 length + 4-byte ID + 4-byte payload).
        let mut pairs = Vec::new();
        pairs.extend_from_slice(&bad_len.to_le_bytes());
        pairs.extend_from_slice(&0x7109_871Au32.to_le_bytes());
        pairs.extend_from_slice(&0u32.to_le_bytes());

        let block_size = (pairs.len() + 24) as u64;
        let mut sig_block = Vec::new();
        sig_block.extend_from_slice(&block_size.to_le_bytes());
        sig_block.extend_from_slice(&pairs);
        sig_block.extend_from_slice(&block_size.to_le_bytes());
        sig_block.extend_from_slice(b"APK Sig Block 42");

        let new_cd_offset = (cd_offset + sig_block.len()) as u32;
        let mut out = Vec::with_capacity(orig.len() + sig_block.len());
        out.extend_from_slice(&orig[..cd_offset]);
        out.extend_from_slice(&sig_block);
        out.extend_from_slice(&orig[cd_offset..]);
        let new_eocd_pos = eocd_pos + sig_block.len();
        out[new_eocd_pos + 16..new_eocd_pos + 20].copy_from_slice(&new_cd_offset.to_le_bytes());
        std::fs::write(&apk, out).unwrap();

        let err = certificate_digests(&apk).unwrap_err();
        assert!(
            !err.to_string().is_empty(),
            "expected non-empty error for {bad_len:#x}"
        );

        let cli_out = Command::new(cli_bin())
            .args(["signer", &apk.to_string_lossy()])
            .output()
            .unwrap();
        assert_eq!(cli_out.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&cli_out.stderr).contains("shiraz:"));
    }
}

#[test]
fn appimage_uses_bundled_version_and_cpu_before_reading_the_apk() {
    let dir = TempDir::new().unwrap();
    let tmp = dir.path();
    std::fs::write(tmp.join("VERSION"), "0.0.0\n").unwrap();
    let mut base = vec![0u8; 360];
    base[..6].copy_from_slice(b"\x7fELF\x02\x01");
    base[18..20].copy_from_slice(&183u16.to_le_bytes());
    base.extend_from_slice(b"\0SHIRAZ-RUST-BASE-1 aarch64 2.0.6\n");
    std::fs::write(tmp.join("base"), &base).unwrap();
    let package = |args: &[&str]| {
        Command::new(cli_bin())
            .current_dir(tmp)
            .env("SHIRAZ_HOME", tmp)
            .args([
                "pkg",
                "appimage",
                "--base",
                "base",
                "--apk",
                "app.apk",
                "--output",
                "run.AppImage",
            ])
            .args(args)
            .output()
            .unwrap()
    };
    for args in [["--arch", "x86_64"], ["--version", "2.0.7"]] {
        let result = package(&args);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("2.0.6 for aarch64"));
        assert!(!tmp.join("run.AppImage").exists());
    }
    build_apk(&tmp.join("app.apk"), "org.cli.test", "CliTest");
    let result = package(&[]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let image = std::fs::read(tmp.join("run.AppImage")).unwrap();
    assert!(image.starts_with(&base));
    assert!(image.ends_with(b"SHIRAZ01"));
    for bad in [&image[..], &base[..base.len() - 1], &base[..360]] {
        std::fs::write(tmp.join("base"), bad).unwrap();
        assert!(!package(&[]).status.success());
        assert_eq!(std::fs::read(tmp.join("run.AppImage")).unwrap(), image);
    }
    base[18..20].copy_from_slice(&62u16.to_le_bytes());
    std::fs::write(tmp.join("base"), base).unwrap();
    assert!(!package(&[]).status.success());
}

#[test]
fn cli_version_help_and_error_exit_codes() {
    let tmp = TempDir::new().unwrap();
    let apk = tmp.path().join("app.apk");
    build_apk(&apk, "org.cli.test", "CliTest");

    // A runtime in another checkout must not override this binary's version.
    std::fs::write(tmp.path().join("VERSION"), "0.0.0\n").unwrap();
    let ver = Command::new(cli_bin())
        .env("SHIRAZ_HOME", tmp.path())
        .arg("--version")
        .output()
        .unwrap();
    assert_eq!(ver.status.code(), Some(0));
    let ver_out = String::from_utf8_lossy(&ver.stdout);
    assert_eq!(
        ver_out.trim(),
        format!("Shiraz {}", include_str!("../../../../VERSION").trim())
    );

    let bad_sub = Command::new(cli_bin())
        .arg("no-such-subcommand")
        .output()
        .unwrap();
    assert_eq!(bad_sub.status.code(), Some(2));

    let ctl_link = tmp.path().join("shiraz-ctl");
    symlink(cli_bin(), &ctl_link).unwrap();

    let bad_ctl = Command::new(&ctl_link).arg("bogus").output().unwrap();
    assert_eq!(bad_ctl.status.code(), Some(2));

    let stop_no_pkg = Command::new(&ctl_link).arg("stop").output().unwrap();
    assert_eq!(stop_no_pkg.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&stop_no_pkg.stderr).contains("shiraz:"));

    let no_daemon = Command::new(&ctl_link)
        .arg("status")
        .env("XDG_RUNTIME_DIR", tmp.path().join("rt"))
        .output()
        .unwrap();
    assert_eq!(no_daemon.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&no_daemon.stderr).contains("shiraz:"));

    let bad_run = Command::new(cli_bin())
        .args([
            "run",
            &apk.to_string_lossy(),
            "--no-sandbox",
            "--no-network",
        ])
        .output()
        .unwrap();
    assert_eq!(bad_run.status.code(), Some(1));

    let bad_plan = Command::new(cli_bin())
        .args([
            "plan",
            &apk.to_string_lossy(),
            "--output",
            &tmp.path().join("outside.json").to_string_lossy(),
        ])
        .output()
        .unwrap();
    assert_eq!(bad_plan.status.code(), Some(1));

    let bad_session = Command::new(cli_bin())
        .args([
            "run-session",
            "--registry",
            &tmp.path().join("reg").to_string_lossy(),
            "--timeout",
            "0",
            "org.a.b",
        ])
        .output()
        .unwrap();
    assert_eq!(bad_session.status.code(), Some(1));

    let verify = Command::new(cli_bin())
        .args(["verify-signature", &apk.to_string_lossy()])
        .output()
        .unwrap();
    assert_eq!(verify.status.code(), Some(1));

    let fdroid = Command::new(cli_bin())
        .args([
            "fdroid",
            "fetch",
            "org.example.missing",
            "--cache",
            &tmp.path().join("fd").to_string_lossy(),
            "--output",
            &tmp.path().join("missing.apk").to_string_lossy(),
        ])
        .output()
        .unwrap();
    assert_eq!(fdroid.status.code(), Some(1));
}

#[test]
fn cli_list_apps_desktop_label_and_serve_session() {
    let tmp = TempDir::new().unwrap();
    let apk = tmp.path().join("app.apk");
    build_apk(&apk, "org.cli.desktop", "CliDesktop");
    let apps_dir = tmp.path().join("applications");
    let reg_dir = tmp.path().join("nonexistent-reg");

    let list_out = Command::new(cli_bin())
        .args(["list-apps", "--registry", &reg_dir.to_string_lossy()])
        .output()
        .unwrap();
    assert_eq!(list_out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&list_out.stdout).trim(), "[]");
    assert!(!reg_dir.exists());

    let inst = Command::new(cli_bin())
        .args([
            "install-desktop",
            &apk.to_string_lossy(),
            "--applications-dir",
            &apps_dir.to_string_lossy(),
        ])
        .output()
        .unwrap();
    assert_eq!(
        inst.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&inst.stderr)
    );
    let inst_json: serde_json::Value = serde_json::from_slice(&inst.stdout).unwrap();
    assert_eq!(inst_json["package"], "org.cli.desktop");
    assert!(apps_dir.join("org.cli.desktop.Shiraz.desktop").is_file());

    let uninst = Command::new(cli_bin())
        .args([
            "uninstall-desktop",
            "org.cli.desktop",
            "--applications-dir",
            &apps_dir.to_string_lossy(),
        ])
        .output()
        .unwrap();
    assert_eq!(uninst.status.code(), Some(0));
    assert!(!apps_dir.join("org.cli.desktop.Shiraz.desktop").exists());

    let lbl = Command::new(cli_bin())
        .args(["label", &apk.to_string_lossy()])
        .output()
        .unwrap();
    assert_eq!(lbl.status.code(), Some(0));
    let lbl_json: serde_json::Value = serde_json::from_slice(&lbl.stdout).unwrap();
    assert_eq!(lbl_json["label"], "CliDesktop");

    // serve-session protocol 1 smoke check
    let mut child = Command::new(cli_bin())
        .args([
            "serve-session",
            "--registry",
            &tmp.path().join("sreg").to_string_lossy(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut stdin = child.stdin.take().unwrap();
    let mut banner = String::new();
    stdout.read_line(&mut banner).unwrap();
    let b_json: serde_json::Value = serde_json::from_str(&banner).unwrap();
    assert_eq!(b_json, serde_json::json!({"ready": true, "protocol": 1}));
    stdin.write_all(b"{\"op\":\"shutdown\"}\n").unwrap();
    stdin.flush().unwrap();
    let mut reply = String::new();
    stdout.read_line(&mut reply).unwrap();
    let r_json: serde_json::Value = serde_json::from_str(&reply).unwrap();
    assert_eq!(r_json["ok"], true);
    assert_eq!(child.wait().unwrap().code(), Some(0));
}

#[test]
fn cli_fast_ipc_ctl_status_under_5ms() {
    let tmp = TempDir::new().unwrap();
    let rt = tmp.path().join("rt");
    let sock_dir = rt.join("shiraz");
    std::fs::create_dir_all(&sock_dir).unwrap();
    std::fs::set_permissions(&sock_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let sock_path = sock_dir.join("control.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    let server = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut conn, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(conn.try_clone().unwrap());
            let mut req = String::new();
            reader.read_line(&mut req).unwrap();
            conn.write_all(b"{\"ok\":true,\"status\":{\"state\":\"ready\",\"pid\":1}}\n")
                .unwrap();
            conn.flush().unwrap();
        }
    });

    let ctl_link = tmp.path().join("shiraz-ctl");
    symlink(cli_bin(), &ctl_link).unwrap();

    // Warm up once, then measure subprocess latency.
    let _ = Command::new(&ctl_link)
        .arg("status")
        .env("XDG_RUNTIME_DIR", &rt)
        .output()
        .unwrap();

    let t0 = Instant::now();
    let out = Command::new(&ctl_link)
        .arg("status")
        .env("XDG_RUNTIME_DIR", &rt)
        .output()
        .unwrap();
    let elapsed = t0.elapsed();
    assert_eq!(out.status.code(), Some(0));
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(parsed["ok"], true);
    let max_ms = if cfg!(debug_assertions) { 25 } else { 5 };
    assert!(
        elapsed < Duration::from_millis(max_ms),
        "shiraz-ctl status took {:?} (>= {}ms)",
        elapsed,
        max_ms
    );

    server.join().unwrap();
}

const TEST_RSA_N1: [u8; 128] = [
    0xd9, 0xcf, 0xe3, 0x35, 0x7f, 0x51, 0x06, 0xc5, 0xca, 0x2a, 0x9a, 0xf8, 0x59, 0xc3, 0x4a, 0x14,
    0x34, 0x59, 0x44, 0x57, 0x00, 0x92, 0x6f, 0xad, 0xf2, 0x3c, 0xfc, 0x19, 0xdd, 0x88, 0x4f, 0xda,
    0x4e, 0xf7, 0xaa, 0x18, 0xc5, 0x01, 0x9a, 0xa6, 0xb0, 0x2e, 0xd8, 0x64, 0x01, 0x05, 0x25, 0x5c,
    0x9e, 0x7c, 0x48, 0xc6, 0xfa, 0x19, 0x83, 0xe0, 0x41, 0x1b, 0x90, 0x2c, 0x21, 0xd2, 0xaf, 0xf8,
    0x2b, 0xad, 0x41, 0x85, 0xbf, 0xf8, 0x56, 0xee, 0xd1, 0xbb, 0x8e, 0x55, 0xb4, 0x0f, 0x39, 0x79,
    0xeb, 0x4c, 0xc4, 0x48, 0x61, 0xd8, 0xbc, 0xac, 0x7a, 0xeb, 0x51, 0xf6, 0x36, 0x9d, 0xfa, 0x52,
    0x5b, 0x87, 0xd1, 0xf1, 0x0e, 0x3f, 0x11, 0x55, 0x01, 0xc0, 0x95, 0x31, 0x26, 0x49, 0xd5, 0x56,
    0x55, 0x51, 0xdf, 0x1b, 0xbd, 0x57, 0xdd, 0xc4, 0x13, 0x90, 0xaf, 0x54, 0xc9, 0x16, 0x34, 0x11,
];
const TEST_RSA_D1: [u8; 128] = [
    0x57, 0xac, 0x82, 0x7c, 0xaa, 0x3e, 0xe7, 0x46, 0xfe, 0x55, 0xa0, 0x03, 0x8f, 0xbe, 0x38, 0x37,
    0x61, 0xca, 0xfc, 0xe3, 0x38, 0x6b, 0xb9, 0x60, 0x7f, 0x3d, 0x65, 0x0c, 0xd4, 0x4b, 0x66, 0x39,
    0x2d, 0xc8, 0x2b, 0x43, 0xc5, 0x29, 0x1c, 0x23, 0x34, 0x8f, 0xe6, 0xb2, 0x7a, 0x66, 0xa3, 0xdf,
    0x60, 0x3c, 0x0e, 0xdf, 0x69, 0x14, 0x94, 0x2c, 0xd4, 0x88, 0x4f, 0xc4, 0x33, 0xe9, 0x26, 0xc3,
    0x34, 0x36, 0xaa, 0xbc, 0xdc, 0x2b, 0x5c, 0xf6, 0xa4, 0x2a, 0x07, 0xf5, 0x8c, 0xdc, 0xd0, 0xbd,
    0x3d, 0xb0, 0x5b, 0x85, 0x72, 0x4d, 0xc7, 0x35, 0x0d, 0xb9, 0x96, 0x8d, 0x06, 0xc2, 0xfa, 0x70,
    0x09, 0x98, 0x72, 0x63, 0x5e, 0xab, 0x8b, 0xc2, 0x2e, 0xbb, 0x20, 0x31, 0x85, 0x5a, 0x49, 0x21,
    0x50, 0x77, 0x89, 0xb1, 0xb6, 0x3f, 0x2c, 0x4e, 0x33, 0x5e, 0x63, 0xda, 0x6b, 0x82, 0x38, 0x71,
];

fn test_modpow_be(msg: &[u8], exp: &[u8], mod_bytes: &[u8]) -> Vec<u8> {
    fn trim(v: &mut Vec<u32>) {
        while v.last() == Some(&0) {
            v.pop();
        }
    }
    fn from_be(b: &[u8]) -> Vec<u32> {
        let s = match b.iter().position(|&x| x != 0) {
            Some(i) => &b[i..],
            None => return Vec::new(),
        };
        let mut out = Vec::with_capacity(s.len().div_ceil(4));
        let mut idx = s.len();
        while idx > 0 {
            let st = idx.saturating_sub(4);
            let mut v = 0u32;
            for &byte in &s[st..idx] {
                v = (v << 8) | u32::from(byte);
            }
            out.push(v);
            idx = st;
        }
        trim(&mut out);
        out
    }
    fn bit_len(v: &[u32]) -> usize {
        v.last().map_or(0, |&t| {
            (v.len() - 1) * 32 + (32 - t.leading_zeros() as usize)
        })
    }
    fn shl_limb(v: &[u32], ws: usize, bs: usize, idx: usize) -> u32 {
        if idx < ws {
            return 0;
        }
        let j = idx - ws;
        let lo = v.get(j).copied().unwrap_or(0) << bs;
        let hi = if bs > 0 && j > 0 {
            v.get(j - 1).copied().unwrap_or(0) >> (32 - bs)
        } else {
            0
        };
        lo | hi
    }
    fn cmp_shifted(a: &[u32], b: &[u32], ws: usize, bs: usize) -> std::cmp::Ordering {
        let max_len = a.len().max(b.len() + ws + usize::from(bs > 0));
        for idx in (0..max_len).rev() {
            let av = a.get(idx).copied().unwrap_or(0);
            let bv = shl_limb(b, ws, bs, idx);
            if av != bv {
                return av.cmp(&bv);
            }
        }
        std::cmp::Ordering::Equal
    }
    fn rem(a: &[u32], m: &[u32]) -> Vec<u32> {
        let mut r = a.to_vec();
        let mb = bit_len(m);
        while cmp_shifted(&r, m, 0, 0) != std::cmp::Ordering::Less {
            let mut shift = bit_len(&r) - mb;
            if cmp_shifted(&r, m, shift / 32, shift % 32) == std::cmp::Ordering::Less {
                shift -= 1;
            }
            let ws = shift / 32;
            let bs = shift % 32;
            let mut borrow = 0i64;
            for (idx, slot) in r.iter_mut().enumerate().skip(ws) {
                let d = i64::from(*slot) - i64::from(shl_limb(m, ws, bs, idx)) - borrow;
                if d < 0 {
                    *slot = (d + (1i64 << 32)) as u32;
                    borrow = 1;
                } else {
                    *slot = d as u32;
                    borrow = 0;
                }
            }
            trim(&mut r);
        }
        r
    }
    fn mul_mod(a: &[u32], b: &[u32], m: &[u32]) -> Vec<u32> {
        let mut prod = vec![0u32; a.len() + b.len()];
        for (i, &av) in a.iter().enumerate() {
            let mut carry = 0u64;
            for (j, &bv) in b.iter().enumerate() {
                let p = u64::from(av) * u64::from(bv) + u64::from(prod[i + j]) + carry;
                prod[i + j] = p as u32;
                carry = p >> 32;
            }
            prod[i + b.len()] = prod[i + b.len()].wrapping_add(carry as u32);
        }
        trim(&mut prod);
        rem(&prod, m)
    }
    let m = from_be(mod_bytes);
    let e = from_be(exp);
    let mut base = rem(&from_be(msg), &m);
    let mut res = vec![1u32];
    let eb = bit_len(&e);
    for bi in 0..eb {
        if ((e[bi / 32] >> (bi % 32)) & 1) != 0 {
            res = mul_mod(&res, &base, &m);
        }
        if bi + 1 < eb {
            base = mul_mod(&base, &base, &m);
        }
    }
    let out_len = mod_bytes.len();
    let mut out = vec![0u8; out_len];
    for (li, &limb) in res.iter().enumerate() {
        for (bo, &byte) in limb.to_be_bytes().iter().rev().enumerate() {
            let pos = li * 4 + bo;
            if pos < out_len {
                out[out_len - 1 - pos] = byte;
            }
        }
    }
    out
}

fn test_der_tlv(tag: u8, val: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    if val.len() < 128 {
        out.push(val.len() as u8);
    } else {
        let bytes = (val.len() as u32).to_be_bytes();
        let trimmed: Vec<u8> = bytes.into_iter().skip_while(|&b| b == 0).collect();
        out.push(0x80 | (trimmed.len() as u8));
        out.extend_from_slice(&trimmed);
    }
    out.extend_from_slice(val);
    out
}

fn test_sign_pkcs1_sha256(msg: &[u8]) -> Vec<u8> {
    const PREFIX: &[u8] = &[
        0x30, 0x31, 0x30, 0x0D, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01,
        0x05, 0x00, 0x04, 0x20,
    ];
    let digest = Sha256::digest(msg);
    let ps_len = 128 - 3 - PREFIX.len() - digest.len();
    let mut em = Vec::with_capacity(128);
    em.push(0x00);
    em.push(0x01);
    em.extend(std::iter::repeat_n(0xFFu8, ps_len));
    em.push(0x00);
    em.extend_from_slice(PREFIX);
    em.extend_from_slice(&digest);
    test_modpow_be(&em, &TEST_RSA_D1, &TEST_RSA_N1)
}

fn test_rsa_cert_and_spki() -> (Vec<u8>, Vec<u8>) {
    let mut n_pos = vec![0x00];
    n_pos.extend_from_slice(&TEST_RSA_N1);
    let rsa_pub = test_der_tlv(
        0x30,
        &[
            test_der_tlv(0x02, &n_pos),
            test_der_tlv(0x02, &[0x01, 0x00, 0x01]),
        ]
        .concat(),
    );
    let mut bits = vec![0x00];
    bits.extend_from_slice(&rsa_pub);
    let alg_rsa = test_der_tlv(
        0x30,
        &[
            test_der_tlv(
                0x06,
                &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x01],
            ),
            test_der_tlv(0x05, &[]),
        ]
        .concat(),
    );
    let spki = test_der_tlv(0x30, &[alg_rsa, test_der_tlv(0x03, &bits)].concat());
    let sig_alg = test_der_tlv(
        0x30,
        &[
            test_der_tlv(
                0x06,
                &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0B],
            ),
            test_der_tlv(0x05, &[]),
        ]
        .concat(),
    );
    let cn = test_der_tlv(
        0x30,
        &test_der_tlv(
            0x31,
            &test_der_tlv(
                0x30,
                &[
                    test_der_tlv(0x06, &[0x55, 0x04, 0x03]),
                    test_der_tlv(0x0C, b"CliTest"),
                ]
                .concat(),
            ),
        ),
    );
    let val = test_der_tlv(
        0x30,
        &[
            test_der_tlv(0x17, b"250101000000Z"),
            test_der_tlv(0x17, b"350101000000Z"),
        ]
        .concat(),
    );
    let tbs = test_der_tlv(
        0x30,
        &[
            test_der_tlv(0xA0, &test_der_tlv(0x02, &[0x02])),
            test_der_tlv(0x02, &[0x01]),
            sig_alg.clone(),
            cn.clone(),
            val,
            cn,
            spki.clone(),
        ]
        .concat(),
    );
    let mut sig_bits = vec![0x00];
    sig_bits.extend_from_slice(&test_sign_pkcs1_sha256(&tbs));
    let cert = test_der_tlv(
        0x30,
        &[tbs, sig_alg, test_der_tlv(0x03, &sig_bits)].concat(),
    );
    (cert, spki)
}

fn build_v2_digested_apk_with_sig(
    path: &Path,
    package: &str,
    label: &str,
    cert_bytes: &[u8],
    pub_key: &[u8],
    forged_sig: Option<&[u8]>,
) {
    build_apk(path, package, label);
    let orig = std::fs::read(path).unwrap();
    let eocd_pos = orig.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
    let cd_offset =
        u32::from_le_bytes(orig[eocd_pos + 16..eocd_pos + 20].try_into().unwrap()) as usize;

    // Chunked SHA-256 content digest over ZIP entries, central directory, and patched EOCD.
    let mut patched_eocd = orig[eocd_pos..].to_vec();
    patched_eocd[16..20].copy_from_slice(&(cd_offset as u32).to_le_bytes());

    let mut chunk_digests = Vec::new();
    for section in [
        &orig[..cd_offset],
        &orig[cd_offset..eocd_pos],
        &patched_eocd,
    ] {
        for chunk in section.chunks(1024 * 1024) {
            let mut h = Sha256::new();
            h.update([0xA5]);
            h.update((chunk.len() as u32).to_le_bytes());
            h.update(chunk);
            chunk_digests.push(h.finalize().to_vec());
        }
    }
    let mut top = Sha256::new();
    top.update([0x5A]);
    top.update((chunk_digests.len() as u32).to_le_bytes());
    for cd in &chunk_digests {
        top.update(cd);
    }
    let content_digest = top.finalize();

    let mut digest_entry = Vec::new();
    digest_entry.extend_from_slice(&0x0103u32.to_le_bytes()); // RSA-PKCS1-SHA256
    digest_entry.extend_from_slice(&(content_digest.len() as u32).to_le_bytes());
    digest_entry.extend_from_slice(&content_digest);

    let mut digests = Vec::new();
    digests.extend_from_slice(&(digest_entry.len() as u32).to_le_bytes());
    digests.extend_from_slice(&digest_entry);

    let mut certs = Vec::new();
    certs.extend_from_slice(&(cert_bytes.len() as u32).to_le_bytes());
    certs.extend_from_slice(cert_bytes);

    let mut signed_data = Vec::new();
    signed_data.extend_from_slice(&(digests.len() as u32).to_le_bytes());
    signed_data.extend_from_slice(&digests);
    signed_data.extend_from_slice(&(certs.len() as u32).to_le_bytes());
    signed_data.extend_from_slice(&certs);
    signed_data.extend_from_slice(&0u32.to_le_bytes()); // additional_attributes

    let sig_bytes = match forged_sig {
        Some(f) => f.to_vec(),
        None => test_sign_pkcs1_sha256(&signed_data),
    };
    let mut sig_entry = Vec::new();
    sig_entry.extend_from_slice(&0x0103u32.to_le_bytes());
    sig_entry.extend_from_slice(&(sig_bytes.len() as u32).to_le_bytes());
    sig_entry.extend_from_slice(&sig_bytes);

    let mut sigs = Vec::new();
    sigs.extend_from_slice(&(sig_entry.len() as u32).to_le_bytes());
    sigs.extend_from_slice(&sig_entry);

    let mut signer = Vec::new();
    signer.extend_from_slice(&(signed_data.len() as u32).to_le_bytes());
    signer.extend_from_slice(&signed_data);
    signer.extend_from_slice(&(sigs.len() as u32).to_le_bytes());
    signer.extend_from_slice(&sigs);
    signer.extend_from_slice(&(pub_key.len() as u32).to_le_bytes());
    signer.extend_from_slice(pub_key);

    let mut signers = Vec::new();
    signers.extend_from_slice(&(signer.len() as u32).to_le_bytes());
    signers.extend_from_slice(&signer);

    let mut v2_value = Vec::new();
    v2_value.extend_from_slice(&(signers.len() as u32).to_le_bytes());
    v2_value.extend_from_slice(&signers);

    let pair_len = (4 + v2_value.len()) as u64;
    let mut pairs = Vec::new();
    pairs.extend_from_slice(&pair_len.to_le_bytes());
    pairs.extend_from_slice(&0x7109_871Au32.to_le_bytes());
    pairs.extend_from_slice(&v2_value);

    let block_size = (pairs.len() + 24) as u64;
    let mut sig_block = Vec::new();
    sig_block.extend_from_slice(&block_size.to_le_bytes());
    sig_block.extend_from_slice(&pairs);
    sig_block.extend_from_slice(&block_size.to_le_bytes());
    sig_block.extend_from_slice(b"APK Sig Block 42");

    let new_cd_offset = (cd_offset + sig_block.len()) as u32;
    let mut out = Vec::with_capacity(orig.len() + sig_block.len());
    out.extend_from_slice(&orig[..cd_offset]);
    out.extend_from_slice(&sig_block);
    out.extend_from_slice(&orig[cd_offset..]);
    let new_eocd_pos = eocd_pos + sig_block.len();
    out[new_eocd_pos + 16..new_eocd_pos + 20].copy_from_slice(&new_cd_offset.to_le_bytes());
    std::fs::write(path, out).unwrap();
}

#[test]
fn cli_install_app_validates_cryptographic_signature_and_rejects_forged_or_tampered() {
    let tmp = TempDir::new().unwrap();
    let data_home = tmp.path().join("data");
    let cache_home = tmp.path().join("cache");
    let cfg_home = tmp.path().join("cfg");
    let rt_home = tmp.path().join("rt");

    let unsigned = tmp.path().join("unsigned.apk");
    build_apk(&unsigned, "org.unsigned.app", "Unsigned");
    let unsig_out = Command::new(cli_bin())
        .args(["install-app", &unsigned.to_string_lossy(), "--no-aot"])
        .env("XDG_DATA_HOME", &data_home)
        .env("XDG_CACHE_HOME", &cache_home)
        .env("XDG_CONFIG_HOME", &cfg_home)
        .env("XDG_RUNTIME_DIR", &rt_home)
        .output()
        .unwrap();
    assert_eq!(unsig_out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&unsig_out.stderr).contains("not signed"),
        "{}",
        String::from_utf8_lossy(&unsig_out.stderr)
    );

    let (cert, spki) = test_rsa_cert_and_spki();
    let signed = tmp.path().join("signed.apk");
    build_v2_digested_apk_with_sig(
        &signed,
        "org.signed.install",
        "SignedInstall",
        &cert,
        &spki,
        None,
    );

    // verify-signature accepts validly RSA-signed APK
    let verify_ok = Command::new(cli_bin())
        .args(["verify-signature", &signed.to_string_lossy()])
        .output()
        .unwrap();
    assert_eq!(
        verify_ok.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&verify_ok.stderr)
    );
    let verify_json: serde_json::Value = serde_json::from_slice(&verify_ok.stdout).unwrap();
    assert_eq!(
        verify_json["verified_signers_sha256"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let ok_out = Command::new(cli_bin())
        .args(["install-app", &signed.to_string_lossy(), "--no-aot"])
        .env("XDG_DATA_HOME", &data_home)
        .env("XDG_CACHE_HOME", &cache_home)
        .env("XDG_CONFIG_HOME", &cfg_home)
        .env("XDG_RUNTIME_DIR", &rt_home)
        .output()
        .unwrap();
    assert_eq!(
        ok_out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&ok_out.stderr)
    );
    let receipt: serde_json::Value = serde_json::from_slice(&ok_out.stdout).unwrap();
    assert_eq!(receipt["package"], "org.signed.install");
    assert_eq!(receipt["label"], "SignedInstall");
    assert!(Path::new(receipt["desktop_file"].as_str().unwrap()).is_file());

    // Forged signature with valid content digest -> rejected by install-app, register-package, and verify-signature
    let forged = tmp.path().join("forged.apk");
    build_v2_digested_apk_with_sig(
        &forged,
        "org.forged.install",
        "ForgedInstall",
        &cert,
        &spki,
        Some(b"FORGED_SIG"),
    );
    let forged_inst = Command::new(cli_bin())
        .args(["install-app", &forged.to_string_lossy(), "--no-aot"])
        .env("XDG_DATA_HOME", &data_home)
        .env("XDG_CACHE_HOME", &cache_home)
        .env("XDG_CONFIG_HOME", &cfg_home)
        .env("XDG_RUNTIME_DIR", &rt_home)
        .output()
        .unwrap();
    assert_eq!(forged_inst.status.code(), Some(1));

    let forged_reg = Command::new(cli_bin())
        .args([
            "register-package",
            &forged.to_string_lossy(),
            "--registry",
            &tmp.path().join("reg-forged").to_string_lossy(),
        ])
        .output()
        .unwrap();
    assert_eq!(forged_reg.status.code(), Some(1));

    let forged_ver = Command::new(cli_bin())
        .args(["verify-signature", &forged.to_string_lossy()])
        .output()
        .unwrap();
    assert_eq!(forged_ver.status.code(), Some(1));

    // Tamper 1 byte in the ZIP entry area (while keeping valid ZIP/signing block offsets)
    let mut tampered_bytes = std::fs::read(&signed).unwrap();
    assert!(tampered_bytes.len() > 20);
    tampered_bytes[12] ^= 0x01;
    let tampered = tmp.path().join("tampered.apk");
    std::fs::write(&tampered, tampered_bytes).unwrap();
    let bad_out = Command::new(cli_bin())
        .args(["install-app", &tampered.to_string_lossy(), "--no-aot"])
        .env("XDG_DATA_HOME", &data_home)
        .env("XDG_CACHE_HOME", &cache_home)
        .env("XDG_CONFIG_HOME", &cfg_home)
        .env("XDG_RUNTIME_DIR", &rt_home)
        .output()
        .unwrap();
    assert_eq!(bad_out.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&bad_out.stderr).contains("digest verification failed"),
        "{}",
        String::from_utf8_lossy(&bad_out.stderr)
    );
}

#[test]
fn cli_uninstall_app_propagates_corrupt_registry_error_and_handles_absent() {
    let tmp = TempDir::new().unwrap();
    let data_home = tmp.path().join("data");
    let cache_home = tmp.path().join("cache");
    let cfg_home = tmp.path().join("cfg");
    let rt_home = tmp.path().join("rt");

    // Absent registry -> exits 0 with retired=false
    let absent_reg = tmp.path().join("absent-reg");
    let ok_absent = Command::new(cli_bin())
        .args([
            "uninstall-app",
            "org.not.installed",
            "--registry",
            &absent_reg.to_string_lossy(),
        ])
        .env("XDG_DATA_HOME", &data_home)
        .env("XDG_CACHE_HOME", &cache_home)
        .env("XDG_CONFIG_HOME", &cfg_home)
        .env("XDG_RUNTIME_DIR", &rt_home)
        .output()
        .unwrap();
    assert_eq!(ok_absent.status.code(), Some(0));
    let parsed: serde_json::Value = serde_json::from_slice(&ok_absent.stdout).unwrap();
    assert_eq!(parsed["retired"], false);

    // Corrupt registry.sqlite -> exits non-zero (1)
    let corrupt_reg = tmp.path().join("corrupt-reg");
    std::fs::create_dir_all(&corrupt_reg).unwrap();
    std::fs::write(corrupt_reg.join("registry.sqlite"), b"NOT A SQLITE DB").unwrap();
    let bad = Command::new(cli_bin())
        .args([
            "uninstall-app",
            "org.not.installed",
            "--registry",
            &corrupt_reg.to_string_lossy(),
        ])
        .env("XDG_DATA_HOME", &data_home)
        .env("XDG_CACHE_HOME", &cache_home)
        .env("XDG_CONFIG_HOME", &cfg_home)
        .env("XDG_RUNTIME_DIR", &rt_home)
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("shiraz:"));
}

#[test]
fn cli_resolve_shiraz_paths_home_fallback_and_validation() {
    let tmp = TempDir::new().unwrap();
    let other_cwd = tmp.path().join("cwd");
    let fake_exe = tmp.path().join("local_bin").join("shiraz-ctl");
    std::fs::create_dir_all(&other_cwd).unwrap();
    std::fs::create_dir_all(fake_exe.parent().unwrap()).unwrap();
    std::fs::write(&fake_exe, b"").unwrap();

    let home_dir = tmp.path().join("home");
    let home_shiraz = home_dir.join("shiraz");
    std::fs::create_dir_all(&home_shiraz).unwrap();

    let mut env = std::collections::BTreeMap::new();
    env.insert("HOME".into(), home_dir.to_string_lossy().into_owned());

    // Missing VERSION + build/ -> ignored, falls back to cwd.
    let (root1, _) =
        shiraz_cli::commands::resolve_shiraz_paths_with(Some(&other_cwd), Some(&fake_exe), &env);
    assert_eq!(root1, other_cwd);

    // Valid $HOME/shiraz (VERSION + build/) -> selected.
    std::fs::write(home_shiraz.join("VERSION"), "0.363.2\n").unwrap();
    std::fs::create_dir_all(home_shiraz.join("build")).unwrap();
    let (root2, _) =
        shiraz_cli::commands::resolve_shiraz_paths_with(Some(&other_cwd), Some(&fake_exe), &env);
    assert_eq!(root2, home_shiraz);
}

#[test]
fn cli_resources_and_stop_resource_multicall_and_ipc() {
    assert_eq!(
        dispatch_argv0(
            OsString::from("shiraz-ctl").as_os_str(),
            &[
                OsString::from("resources"),
                OsString::from("--kind"),
                OsString::from("microphone")
            ]
        ),
        Argv0Action::CliArgs(vec![
            OsString::from("resources"),
            OsString::from("--kind"),
            OsString::from("microphone")
        ])
    );
    assert_eq!(
        dispatch_argv0(
            OsString::from("shiraz-ctl").as_os_str(),
            &[OsString::from("stop-resource"), OsString::from("--all")]
        ),
        Argv0Action::CliArgs(vec![
            OsString::from("stop-resource"),
            OsString::from("--all")
        ])
    );

    // stop-resource without selectors fails cleanly with exit 1.
    let missing_sel = Command::new(cli_bin())
        .arg("stop-resource")
        .output()
        .unwrap();
    assert_eq!(missing_sel.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing_sel.stderr).contains("stop-resource requires"));

    let tmp = TempDir::new().unwrap();
    let rt = tmp.path().join("rt");
    let sock_dir = rt.join("shiraz");
    std::fs::create_dir_all(&sock_dir).unwrap();
    std::fs::set_permissions(&sock_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let sock_path = sock_dir.join("control.sock");
    let listener = UnixListener::bind(&sock_path).unwrap();

    let server = std::thread::spawn(move || {
        for expected_cmd in ["list_resources", "stop_resource"] {
            let (mut conn, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(conn.try_clone().unwrap());
            let mut req = String::new();
            reader.read_line(&mut req).unwrap();
            let parsed: serde_json::Value = serde_json::from_str(&req).unwrap();
            assert_eq!(parsed["cmd"], expected_cmd);
            if expected_cmd == "list_resources" {
                conn.write_all(
                    b"{\"ok\":true,\"connections\":[{\"id\":\"res-microphone-1\",\"kind\":\"microphone\",\"package\":\"chat.delta\",\"pid\":77,\"backend\":\"linux_mobile\",\"device\":\"default\",\"state\":\"in_use\",\"opened_at_ms\":1,\"last_active_ms\":2}],\"summary\":[]}\n",
                )
                .unwrap();
            } else {
                assert_eq!(parsed["package"], "chat.delta");
                assert_eq!(parsed["kind"], "microphone");
                conn.write_all(
                    b"{\"ok\":true,\"stopped_ids\":[\"res-microphone-1\"],\"failed\":[]}\n",
                )
                .unwrap();
            }
            conn.flush().unwrap();
        }
    });

    let ctl_link = tmp.path().join("shiraz-ctl");
    symlink(cli_bin(), &ctl_link).unwrap();

    let list_out = Command::new(&ctl_link)
        .args([
            "resources",
            "--package",
            "chat.delta",
            "--kind",
            "microphone",
        ])
        .env("XDG_RUNTIME_DIR", &rt)
        .output()
        .unwrap();
    assert_eq!(
        list_out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&list_out.stderr)
    );
    let list_json: serde_json::Value = serde_json::from_slice(&list_out.stdout).unwrap();
    assert_eq!(list_json["connections"][0]["id"], "res-microphone-1");

    let stop_out = Command::new(&ctl_link)
        .args([
            "stop-resource",
            "--package",
            "chat.delta",
            "--kind",
            "microphone",
        ])
        .env("XDG_RUNTIME_DIR", &rt)
        .output()
        .unwrap();
    assert_eq!(
        stop_out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&stop_out.stderr)
    );
    let stop_json: serde_json::Value = serde_json::from_slice(&stop_out.stdout).unwrap();
    assert_eq!(stop_json["stopped_ids"][0], "res-microphone-1");

    server.join().unwrap();
}

fn wrap_scheme_value(cert_bytes: &[u8]) -> Vec<u8> {
    let mut certs = Vec::new();
    certs.extend_from_slice(&(cert_bytes.len() as u32).to_le_bytes());
    certs.extend_from_slice(cert_bytes);

    let mut signed_data = Vec::new();
    signed_data.extend_from_slice(&0u32.to_le_bytes());
    signed_data.extend_from_slice(&(certs.len() as u32).to_le_bytes());
    signed_data.extend_from_slice(&certs);

    let mut signer = Vec::new();
    signer.extend_from_slice(&(signed_data.len() as u32).to_le_bytes());
    signer.extend_from_slice(&signed_data);

    let mut signers = Vec::new();
    signers.extend_from_slice(&(signer.len() as u32).to_le_bytes());
    signers.extend_from_slice(&signer);

    let mut scheme_value = Vec::new();
    scheme_value.extend_from_slice(&(signers.len() as u32).to_le_bytes());
    scheme_value.extend_from_slice(&signers);
    scheme_value
}

#[test]
fn signer_prefers_v31_over_v3_and_v2_for_key_rotation() {
    let tmp = TempDir::new().unwrap();
    let apk = tmp.path().join("v31.apk");
    build_apk(&apk, "org.signed.v31", "SignedV31");
    let orig = std::fs::read(&apk).unwrap();
    let eocd_pos = orig.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
    let cd_offset =
        u32::from_le_bytes(orig[eocd_pos + 16..eocd_pos + 20].try_into().unwrap()) as usize;

    let cert_v2 = [0x30u8, 0x02, 0x05, 0x00];
    let cert_v3 = [0x30u8, 0x03, 0x02, 0x01, 0x03];
    let cert_v31 = [0x30u8, 0x03, 0x02, 0x01, 0x1F];

    let mut pairs = Vec::new();
    for (scheme_id, cert) in [
        (0x7109_871Au32, cert_v2.as_slice()),
        (0xF053_68C0u32, cert_v3.as_slice()),
        (0x1B93_AD61u32, cert_v31.as_slice()),
    ] {
        let val = wrap_scheme_value(cert);
        let pair_len = (4 + val.len()) as u64;
        pairs.extend_from_slice(&pair_len.to_le_bytes());
        pairs.extend_from_slice(&scheme_id.to_le_bytes());
        pairs.extend_from_slice(&val);
    }

    let block_size = (pairs.len() + 24) as u64;
    let mut sig_block = Vec::new();
    sig_block.extend_from_slice(&block_size.to_le_bytes());
    sig_block.extend_from_slice(&pairs);
    sig_block.extend_from_slice(&block_size.to_le_bytes());
    sig_block.extend_from_slice(b"APK Sig Block 42");

    let new_cd_offset = (cd_offset + sig_block.len()) as u32;
    let mut out = Vec::with_capacity(orig.len() + sig_block.len());
    out.extend_from_slice(&orig[..cd_offset]);
    out.extend_from_slice(&sig_block);
    out.extend_from_slice(&orig[cd_offset..]);
    let new_eocd_pos = eocd_pos + sig_block.len();
    out[new_eocd_pos + 16..new_eocd_pos + 20].copy_from_slice(&new_cd_offset.to_le_bytes());
    std::fs::write(&apk, out).unwrap();

    let mut h = Sha256::new();
    h.update(cert_v31);
    let expected: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(certificate_digests(&apk).unwrap(), vec![expected]);
}

#[test]
fn signer_extracts_v1_ber_indefinite_length_certificate() {
    let tmp = TempDir::new().unwrap();
    let apk = tmp.path().join("v1_ber.apk");
    let cert = [0x30u8, 0x03, 0x02, 0x01, 0x07];

    // Minimal PKCS#7 SignedData using BER indefinite-length (0x80 ... 0x00 0x00) wrappers.
    let mut pkcs7 = Vec::new();
    pkcs7.extend_from_slice(&[0x30, 0x80]); // ContentInfo SEQUENCE (indefinite)
    pkcs7.extend_from_slice(&[
        0x06, 0x09, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x02,
    ]); // OID 1.2.840.113549.1.7.2
    pkcs7.extend_from_slice(&[0xA0, 0x80]); // [0] EXPLICIT content (indefinite)
    pkcs7.extend_from_slice(&[0x30, 0x80]); // SignedData SEQUENCE (indefinite)
    pkcs7.extend_from_slice(&[0x02, 0x01, 0x01]); // version = 1
    pkcs7.extend_from_slice(&[0x31, 0x00]); // digestAlgorithms
    pkcs7.extend_from_slice(&[0x30, 0x00]); // encapContentInfo
    pkcs7.extend_from_slice(&[0xA0, 0x80]); // [0] certificates (indefinite)
    pkcs7.extend_from_slice(&cert);
    pkcs7.extend_from_slice(&[0x00, 0x00]); // end [0] certificates
    pkcs7.extend_from_slice(&[0x00, 0x00]); // end SignedData
    pkcs7.extend_from_slice(&[0x00, 0x00]); // end [0] content
    pkcs7.extend_from_slice(&[0x00, 0x00]); // end ContentInfo

    {
        let file = std::fs::File::create(&apk).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        zip.start_file("AndroidManifest.xml", opts).unwrap();
        zip.write_all(
            b"<manifest xmlns:android=\"http://schemas.android.com/apk/res/android\" package=\"org.ber.v1\"><application/></manifest>",
        )
        .unwrap();
        zip.start_file("classes.dex", opts).unwrap();
        zip.write_all(&minimal_dex()).unwrap();
        zip.start_file("META-INF/CERT.EC", opts).unwrap();
        zip.write_all(&pkcs7).unwrap();
        zip.finish().unwrap();
    }

    let mut h = Sha256::new();
    h.update(cert);
    let expected: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(certificate_digests(&apk).unwrap(), vec![expected]);
}

#[test]
fn cli_hidden_worker_subcommands_reject_missing_args() {
    for sub in ["service-worker", "receiver-worker", "job-worker"] {
        let out = Command::new(cli_bin()).arg(sub).output().unwrap();
        assert_eq!(out.status.code(), Some(1), "subcommand {sub} should fail");
        assert!(String::from_utf8_lossy(&out.stderr).contains("shiraz:"));
    }
}

#[test]
fn cli_sdk_profiles_are_explicit_and_bounded() {
    let dir = TempDir::new().unwrap();
    let apk = dir.path().join("legacy.apk");
    build_apk(&apk, "org.example.legacy", "Legacy");
    for sdk in [27, 28, 29, 30, 31, 32, 33] {
        let out = Command::new(cli_bin())
            .arg("inspect")
            .arg(&apk)
            .args(["--use-sdk", &sdk.to_string()])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let report: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(report["sdk"]["selected"], sdk);
        assert_eq!(report["sdk"]["min_sdk_satisfied"], true);
        assert_eq!(report["manifest"]["target_sdk"], "33");
    }
    let out = Command::new(cli_bin())
        .arg("inspect")
        .arg(&apk)
        .output()
        .unwrap();
    let legacy: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!(legacy.get("sdk").is_none());
    for command in ["inspect", "run", "register-package"] {
        for sdk in ["26", "34", "preview"] {
            let out = Command::new(cli_bin())
                .arg(command)
                .arg(&apk)
                .args(["--use-sdk", sdk])
                .output()
                .unwrap();
            assert!(!out.status.success());
            assert!(String::from_utf8_lossy(&out.stderr).contains("27 through 33"));
        }
    }
}

#[test]
fn network_access_requires_a_consistent_private_policy() {
    for args in [
        &["--network-check", "https://example.com"][..],
        &["--allow-network", "--no-network"][..],
        &["--allow-network", "--no-sandbox"][..],
        &["--allow-network", "--registry", "registry"][..],
        &["--isolate", "--no-sandbox"][..],
    ] {
        let out = Command::new(cli_bin())
            .args(["run", "missing.apk"])
            .args(args)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success());
        assert!(
            err.contains("--allow-network") || err.contains("--isolate"),
            "{err}"
        );
    }
}
