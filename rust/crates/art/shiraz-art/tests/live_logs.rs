// SPDX-License-Identifier: GPL-3.0-only
//! A native library can leave a helper holding both log pipes after ART exits.
#![cfg(target_os = "linux")]
#![forbid(unsafe_code)]

use shiraz_art::{ArtError, run_with_live_logs};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

fn launch(mode: &str, script: &str, limit: Option<Duration>) -> shiraz_art::Result<i32> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    std::fs::write(path.join("helper"), script).unwrap();
    let (mut probe, writer) = UnixStream::pair().unwrap();
    let start = Instant::now();
    let result = run_with_live_logs(
        &[
            "/bin/sh".into(),
            "helper".into(),
            "--private-root".into(),
            "root".into(),
            mode.into(),
        ],
        path,
        &std::collections::BTreeMap::from([("PATH".into(), std::env::var("PATH").unwrap())]),
        path,
        limit,
        &[writer.as_raw_fd()],
        None,
        false,
    );
    drop(writer);
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "waited for descendant"
    );
    // EOF on the inherited control socket proves the child actually exited,
    // even if the readers have already stopped listening to its log pipes.
    probe
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    assert_eq!(probe.read(&mut [0]).unwrap(), 0);
    assert_eq!(std::fs::read(path.join("stdout.log")).unwrap(), b"out");
    assert_eq!(std::fs::read(path.join("stderr.log")).unwrap(), b"err");
    result
}

#[test]
fn isolated_exit_reaps_helpers_without_losing_status_or_output() {
    let script = "sleep 6 &\nprintf out; printf err >&2; exit 7\n";
    assert_eq!(launch("--isolated-network", script, None).unwrap(), 7);
}

#[test]
fn isolated_timeout_includes_descendants() {
    let script = "sleep 6 &\nprintf out; printf err >&2; wait\n";
    let result = launch(
        "--socket-pairs-only",
        script,
        Some(Duration::from_millis(500)),
    );
    assert!(matches!(result, Err(ArtError::Timeout(_))));
}

#[test]
fn observed_process_keeps_its_session_and_does_not_wait_for_pipe_eof() {
    // Model a session worker with a helper that outlives ART. The session
    // supervisor owns the helper and has to be able to finish cleanup.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let (reader, control) = std::io::pipe().unwrap();
    // Give the helper an input pipe controlled by the parent. It will
    // finish as soon as the test drops the writer, including on failure.
    let script = format!(
        "cat </proc/self/fd/{} &\nprintf end; printf last >&2; exit 0",
        reader.as_raw_fd()
    );
    std::fs::write(path.join("helper"), script).unwrap();
    let session = rustix::process::getsid(None).unwrap();
    let observer = |pid: u32| {
        let pid = rustix::process::Pid::from_raw(pid as i32).unwrap();
        assert_eq!(rustix::process::getsid(Some(pid)).unwrap(), session);
        Ok(())
    };
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let release = std::thread::spawn(move || {
        let finished = rx.recv_timeout(Duration::from_secs(3)).is_ok();
        drop(control);
        finished
    });
    let result = run_with_live_logs(
        &[
            "/bin/sh".into(),
            "helper".into(),
            "--private-root".into(),
            "root".into(),
            "--isolated-network".into(),
        ],
        path,
        &std::collections::BTreeMap::from([("PATH".into(), std::env::var("PATH").unwrap())]),
        path,
        None,
        &[reader.as_raw_fd()],
        Some(&observer),
        false,
    );
    let _ = tx.send(());
    assert!(
        release.join().unwrap(),
        "the log pumps waited for the helper"
    );
    assert_eq!(result.unwrap(), 0);
    assert_eq!(std::fs::read(path.join("stdout.log")).unwrap(), b"end");
    assert_eq!(std::fs::read(path.join("stderr.log")).unwrap(), b"last");
}
