// SPDX-License-Identifier: GPL-3.0-only
//! `argv[0]` multicall dispatch, sibling `shiraz-daemon` delegation, and pre-`clap`
//! pure-std `UnixStream` fast-path IPC (`< 5 ms` `ctl status` / `launch-app`).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Duration;

use serde_json::{Map, Value};
use shiraz_platform::paths::resolve_non_strict;

#[derive(Debug, PartialEq, Eq)]
pub enum Argv0Action {
    ExecDaemon(Vec<OsString>),
    CliArgs(Vec<OsString>),
}

/// Dispatches `argv[0]` basename matching `bin/shiraz-*` and `adapters.py`.
pub fn dispatch_argv0(argv0: &OsStr, rest: &[OsString]) -> Argv0Action {
    let basename = Path::new(argv0)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("shiraz");

    match basename {
        "shiraz-daemon" => Argv0Action::ExecDaemon(rest.to_vec()),
        "shiraz-ctl" => {
            if let Some(first) = rest.first().and_then(|s| s.to_str())
                && (first == "resources" || first == "stop-resource")
            {
                return Argv0Action::CliArgs(rest.to_vec());
            }
            let mut out = Vec::with_capacity(1 + rest.len());
            out.push(OsString::from("ctl"));
            out.extend(rest.iter().cloned());
            Argv0Action::CliArgs(out)
        }
        "shiraz-launch" => {
            let mut out = Vec::with_capacity(1 + rest.len());
            out.push(OsString::from("launch-app"));
            out.extend(rest.iter().cloned());
            Argv0Action::CliArgs(out)
        }
        "shiraz-install-apk" => {
            let mut out = Vec::with_capacity(1 + rest.len());
            out.push(OsString::from("install-app"));
            out.extend(rest.iter().cloned());
            Argv0Action::CliArgs(out)
        }
        _ => {
            if let Some(first) = rest.first()
                && first == "daemon"
            {
                return Argv0Action::ExecDaemon(rest[1..].to_vec());
            }
            Argv0Action::CliArgs(rest.to_vec())
        }
    }
}

/// Finds and execs sibling `shiraz-daemon` (never re-execs self).
pub fn exec_sibling_daemon(daemon_args: &[OsString]) -> std::io::Error {
    let self_exe = std::env::current_exe().ok();
    let self_canon = self_exe
        .as_deref()
        .and_then(|p| std::fs::canonicalize(p).ok());

    let mut candidate: Option<PathBuf> = None;
    if let Some(ref exe) = self_canon
        && let Some(dir) = exe.parent()
    {
        let sib = dir.join("shiraz-daemon");
        if sib.is_file() {
            candidate = Some(sib);
        }
    }
    if candidate.is_none()
        && let Some(ref exe) = self_exe
        && let Some(dir) = exe.parent()
    {
        let sib = dir.join("shiraz-daemon");
        if sib.is_file() {
            candidate = Some(sib);
        }
    }

    let program = candidate.unwrap_or_else(|| PathBuf::from("shiraz-daemon"));
    if let (Some(sc), Ok(pc)) = (&self_canon, std::fs::canonicalize(&program))
        && sc == &pc
    {
        return std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Refusing recursive shiraz-daemon exec",
        );
    }

    Command::new(&program).args(daemon_args).exec()
}

pub(crate) fn exec_sibling_daemon_result(daemon_args: &[OsString]) -> Result<(), String> {
    let err = exec_sibling_daemon(daemon_args);
    Err(format!("Failed to execute shiraz-daemon: {err}"))
}

/// Resolves `$XDG_RUNTIME_DIR/shiraz/control.sock` without creating directories.
pub fn fast_control_socket_path() -> PathBuf {
    let base = match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(val) if !val.is_empty() && Path::new(&val).is_absolute() => PathBuf::from(val),
        _ => {
            let uid = rustix::process::getuid().as_raw();
            std::env::temp_dir().join(format!("shiraz-rt-{uid}"))
        }
    };
    base.join("shiraz").join("control.sock")
}

pub fn sort_json_keys(val: Value) -> Value {
    match val {
        Value::Object(map) => {
            let mut sorted = BTreeMap::new();
            for (k, v) in map {
                sorted.insert(k, sort_json_keys(v));
            }
            Value::Object(sorted.into_iter().collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sort_json_keys).collect()),
        other => other,
    }
}

/// Pre-`clap` pure-std `UnixStream` fast-path IPC matching `src/shiraz/__main__.py:10-84`.
/// Returns `None` to fall back to `clap` + full command dispatch on help, invalid args,
/// missing/unreachable socket, or unsupported commands.
pub fn try_fast_ipc(effective_args: &[OsString]) -> Option<ExitCode> {
    if effective_args.is_empty() {
        return None;
    }
    let mut args = Vec::with_capacity(effective_args.len());
    for a in effective_args {
        let s = a.to_str()?;
        if s == "-h" || s == "--help" || s == "--version" {
            return None;
        }
        args.push(s);
    }

    let cmd = args[0];
    let (payload, timeout_secs): (Value, u64) = match cmd {
        "ctl" => {
            if args.len() < 2 {
                return None;
            }
            let action = args[1];
            let obj = match action {
                "status" | "stop-all" | "refresh" | "shutdown" if args.len() == 2 => {
                    let mut m = Map::new();
                    m.insert("cmd".into(), Value::String(action.to_owned()));
                    Value::Object(m)
                }
                "stop" if args.len() == 3 => {
                    let mut m = Map::new();
                    m.insert("cmd".into(), Value::String("stop".to_owned()));
                    m.insert("package".into(), Value::String(args[2].to_owned()));
                    Value::Object(m)
                }
                _ => return None,
            };
            (obj, 15)
        }
        "launch-app" => {
            let mut package: Option<&str> = None;
            let mut map = Map::new();
            map.insert("cmd".into(), Value::String("launch".to_owned()));
            let mut i = 1usize;
            while i < args.len() {
                let tok = args[i];
                match tok {
                    "--width" | "--height" | "--frames" | "--timeout" if i + 1 < args.len() => {
                        let parsed = args[i + 1].parse::<i64>().ok()?;
                        map.insert(tok[2..].to_owned(), Value::from(parsed));
                        i += 2;
                    }
                    "--snapshot" if i + 1 < args.len() => {
                        let resolved = resolve_non_strict(Path::new(args[i + 1])).ok()?;
                        map.insert(
                            "snapshot".into(),
                            Value::String(resolved.to_string_lossy().into_owned()),
                        );
                        i += 2;
                    }
                    _ if tok.starts_with('-') => return None,
                    _ if package.is_none() => {
                        package = Some(tok);
                        i += 1;
                    }
                    _ => return None,
                }
            }
            let pkg = package?;
            map.insert("package".into(), Value::String(pkg.to_owned()));
            (Value::Object(map), 30)
        }
        _ => return None,
    };

    let sock_path = fast_control_socket_path();
    let mut stream = StdUnixStream::connect(&sock_path).ok()?;
    let timeout = Some(Duration::from_secs(timeout_secs));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);

    let mut req_bytes = serde_json::to_vec(&payload).ok()?;
    req_bytes.push(b'\n');
    stream.write_all(&req_bytes).ok()?;
    stream.flush().ok()?;

    let mut reader = BufReader::new(stream);
    let mut line_buf = Vec::with_capacity(1024);
    let max_bytes: usize = 2 * 1024 * 1024;
    loop {
        let avail = reader.fill_buf().ok()?;
        if avail.is_empty() {
            break;
        }
        if let Some(pos) = avail.iter().position(|&b| b == b'\n') {
            line_buf.extend_from_slice(&avail[..pos]);
            reader.consume(pos + 1);
            break;
        }
        let take = avail.len().min(max_bytes.saturating_sub(line_buf.len()));
        line_buf.extend_from_slice(&avail[..take]);
        reader.consume(take);
        if line_buf.len() >= max_bytes {
            break;
        }
    }

    let text = std::str::from_utf8(&line_buf).ok()?.trim();
    if text.is_empty() {
        return None;
    }
    let resp: Value = serde_json::from_str(text).ok()?;
    if !resp.is_object() {
        return None;
    }

    let ok = resp.get("ok").and_then(Value::as_bool).unwrap_or(false);
    if cmd == "launch-app" && !ok {
        let err_msg = resp
            .get("error")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("Launch failed");
        eprintln!("shiraz: {err_msg}");
        return Some(ExitCode::from(1));
    }

    let sorted = sort_json_keys(resp);
    if let Ok(pretty) = serde_json::to_string_pretty(&sorted) {
        println!("{pretty}");
    }
    Some(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}

/// Pre-`clap` fast path for `shiraz label <apk>` (`< 5 ms` target on host APKs).
pub fn try_fast_label(effective_args: &[OsString]) -> Option<ExitCode> {
    if effective_args.len() != 2 || effective_args[0] != "label" {
        return None;
    }
    let arg = effective_args[1].to_str()?;
    if arg == "-h" || arg == "--help" || arg == "--version" || arg.starts_with('-') {
        return None;
    }
    match shiraz_apk::resolve_label(Path::new(arg)) {
        Ok(label) => {
            if let Ok(json_line) = serde_json::to_string(&serde_json::json!({ "label": label })) {
                println!("{json_line}");
                Some(ExitCode::SUCCESS)
            } else {
                Some(ExitCode::from(1))
            }
        }
        Err(err) => {
            eprintln!("shiraz: {err}");
            Some(ExitCode::from(1))
        }
    }
}
