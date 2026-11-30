// SPDX-License-Identifier: GPL-3.0-only
//! Integration tests for `shiraz-sandbox-exec`.

#![forbid(unsafe_code)]

use std::fs;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::process::Command;

use shiraz_sandbox::linux_landlock::landlock_abi_version;

fn bin_path() -> &'static str {
    env!("CARGO_BIN_EXE_shiraz-sandbox-exec")
}

#[test]
fn exit_codes_2_126_127() {
    let usage = Command::new(bin_path()).arg("only_one").output().unwrap();
    assert_eq!(usage.status.code(), Some(2));

    let missing_sep = Command::new(bin_path())
        .args(["plan.json", "/bin/true"])
        .output()
        .unwrap();
    assert_eq!(missing_sep.status.code(), Some(2));

    let tmp = tempfile::tempdir().unwrap();
    let missing_plan = Command::new(bin_path())
        .args([
            tmp.path().join("nope.json").to_str().unwrap(),
            "--",
            "/bin/true",
        ])
        .output()
        .unwrap();
    assert_eq!(missing_plan.status.code(), Some(126));

    let bad_plan = tmp.path().join("bad.json");
    fs::write(&bad_plan, r#"{"rlimit_as_bytes":0}"#).unwrap();
    let bad_rlimit = Command::new(bin_path())
        .args([bad_plan.to_str().unwrap(), "--", "/bin/true"])
        .output()
        .unwrap();
    assert_eq!(bad_rlimit.status.code(), Some(126));

    let ok_plan = tmp.path().join("ok.json");
    fs::write(
        &ok_plan,
        r#"{"read_only_paths":["/usr","/lib","/lib64","/bin","/etc"],"read_write_paths":[]}"#,
    )
    .unwrap();
    let missing_cmd = Command::new(bin_path())
        .args([
            ok_plan.to_str().unwrap(),
            "--",
            "/nonexistent/shiraz_cmd_404",
        ])
        .output()
        .unwrap();
    assert_eq!(missing_cmd.status.code(), Some(127));
}

#[test]
fn live_landlock_seccomp_and_inherited_fd_preservation() {
    if !cfg!(target_os = "linux") || landlock_abi_version() <= 0 {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let rw_dir = root.join("rw");
    let ro_dir = root.join("ro");
    let blocked_dir = root.join("blocked");
    fs::create_dir_all(&rw_dir).unwrap();
    fs::create_dir_all(&ro_dir).unwrap();
    fs::create_dir_all(&blocked_dir).unwrap();
    fs::write(ro_dir.join("hello.txt"), "ro-ok").unwrap();
    fs::write(blocked_dir.join("secret.txt"), "nope").unwrap();

    let mut ro_paths = vec![
        "/usr".to_owned(),
        "/lib".to_owned(),
        "/lib64".to_owned(),
        "/bin".to_owned(),
        "/etc".to_owned(),
        "/proc".to_owned(),
        "/dev".to_owned(),
        ro_dir.to_string_lossy().into_owned(),
    ];
    if std::path::Path::new("/nix/store").is_dir() {
        ro_paths.push("/nix/store".to_owned());
    }

    let plan_path = root.join("plan.json");
    let plan_json = serde_json::json!({
        "backend": "landlock-seccomp",
        "no_new_privs": true,
        "read_only_paths": ro_paths,
        "read_write_paths": [rw_dir.to_string_lossy()],
        "seccomp_deny_network": true,
        "rlimit_as_bytes": 512 * 1024 * 1024u64,
    });
    fs::write(&plan_path, plan_json.to_string()).unwrap();

    let (mut parent_sock, child_sock) = UnixStream::pair().unwrap();
    rustix::io::fcntl_setfd(&child_sock, rustix::io::FdFlags::empty()).unwrap();
    let child_fd = child_sock.as_raw_fd();

    let script = format!(
        "val=$(cat '{}/hello.txt') && test \"$val\" = ro-ok && \
         echo written > '{}/out.txt' && \
         if echo fail > '{}/ro_fail.txt'; then exit 10; fi && \
         if cat '{}/secret.txt'; then exit 11; fi && \
         printf 'ping' >&{child_fd}",
        ro_dir.display(),
        rw_dir.display(),
        ro_dir.display(),
        blocked_dir.display(),
    );
    let out = Command::new(bin_path())
        .args([plan_path.to_str().unwrap(), "--", "/bin/sh", "-c", &script])
        .output()
        .unwrap();
    drop(child_sock);
    assert!(
        out.status.success(),
        "sandboxed shell failed ({:?}): {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        fs::read_to_string(rw_dir.join("out.txt")).unwrap().trim(),
        "written"
    );
    assert!(!ro_dir.join("ro_fail.txt").exists());

    let mut buf = [0u8; 16];
    let n = parent_sock.read(&mut buf).unwrap();
    assert_eq!(&buf[..n], b"ping");
    let _ = parent_sock.write_all(b"pong");
}
