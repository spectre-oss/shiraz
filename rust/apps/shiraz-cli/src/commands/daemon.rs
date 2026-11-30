// SPDX-License-Identifier: GPL-3.0-only
//! Daemon delegation (`daemon`) and control client (`ctl`) subcommands.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::time::Duration;

use clap::{Args, ValueEnum};
use serde_json::{Value, json};
use shiraz_desktop::sync_autostart_entry;

use crate::commands::{CliError, CliResult, current_env_map, print_pretty_sorted_json};
use crate::multicall::{exec_sibling_daemon_result, fast_control_socket_path};

#[derive(Debug, Args)]
pub struct DaemonArgs {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub args: Vec<OsString>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CtlAction {
    Status,
    Stop,
    #[value(name = "stop-all")]
    StopAll,
    Refresh,
    Shutdown,
    #[value(name = "autostart-on")]
    AutostartOn,
    #[value(name = "autostart-off")]
    AutostartOff,
}

impl CtlAction {
    fn as_cmd(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Stop => "stop",
            Self::StopAll => "stop-all",
            Self::Refresh => "refresh",
            Self::Shutdown => "shutdown",
            Self::AutostartOn => "autostart-on",
            Self::AutostartOff => "autostart-off",
        }
    }
}

#[derive(Debug, Args)]
pub struct CtlArgs {
    pub action: CtlAction,
    pub package: Option<String>,
}

pub fn ctl_request(payload: &Value, timeout: Duration) -> CliResult<Value> {
    let sock_path = fast_control_socket_path();
    let mut stream = StdUnixStream::connect(&sock_path)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;

    let mut bytes = serde_json::to_vec(payload)?;
    bytes.push(b'\n');
    stream.write_all(&bytes)?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut line_buf = Vec::with_capacity(1024);
    let max_bytes: usize = 2 * 1024 * 1024;
    loop {
        let avail = reader.fill_buf()?;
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

    let text = std::str::from_utf8(&line_buf)
        .map_err(|_| CliError::Message("Invalid UTF-8 reply from Shiraz daemon".to_owned()))?
        .trim();
    if text.is_empty() {
        return Err(CliError::Message(
            "Empty reply from Shiraz daemon".to_owned(),
        ));
    }
    let val: Value = serde_json::from_str(text)?;
    if !val.is_object() {
        return Err(CliError::Message(
            "Invalid JSON reply from Shiraz daemon".to_owned(),
        ));
    }
    Ok(val)
}

pub fn cmd_daemon(args: DaemonArgs) -> CliResult<i32> {
    exec_sibling_daemon_result(&args.args).map_err(CliError::Message)?;
    Ok(0)
}

pub fn cmd_ctl(args: CtlArgs) -> CliResult<i32> {
    let env = current_env_map();
    match args.action {
        CtlAction::AutostartOn => {
            let path = sync_autostart_entry(true, &env)?;
            println!(
                "{}",
                serde_json::to_string(&json!({ "ok": true, "autostart": path.to_string_lossy() }))?
            );
            Ok(0)
        }
        CtlAction::AutostartOff => {
            let path = sync_autostart_entry(false, &env)?;
            println!(
                "{}",
                serde_json::to_string(&json!({ "ok": true, "removed": path.to_string_lossy() }))?
            );
            Ok(0)
        }
        CtlAction::Stop => {
            let pkg = args
                .package
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| CliError::Message("ctl stop requires a package name".to_owned()))?;
            let resp = ctl_request(
                &json!({ "cmd": "stop", "package": pkg }),
                Duration::from_secs(15),
            )?;
            print_pretty_sorted_json(resp.clone())?;
            let ok = resp.get("ok").and_then(Value::as_bool).unwrap_or(false);
            Ok(if ok { 0 } else { 1 })
        }
        other => {
            let resp = ctl_request(&json!({ "cmd": other.as_cmd() }), Duration::from_secs(15))?;
            print_pretty_sorted_json(resp.clone())?;
            let ok = resp.get("ok").and_then(Value::as_bool).unwrap_or(false);
            Ok(if ok { 0 } else { 1 })
        }
    }
}
