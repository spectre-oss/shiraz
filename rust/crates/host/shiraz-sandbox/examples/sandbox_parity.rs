// SPDX-License-Identifier: GPL-3.0-only
//! CLI differential parity harness for `tests/parity/part3_sandbox_parity.py`.

use std::io::{self, BufRead, Write};
use std::path::Path;

use serde_json::{Map, Value, json};
use shiraz_sandbox::darwin_seatbelt::{
    build_macos_entitlements, build_macos_seatbelt_profile, wrap_macos_seatbelt_command,
};
use shiraz_sandbox::linux_landlock::landlock_abi_version;
use shiraz_sandbox::policy::{
    PrepareOptions, build_linux_landlock_policy, prepare_sandbox_launch, resolve_sandbox_backend,
    sandbox_plan,
};
use shiraz_sandbox::win32_job::build_windows_sandbox_config;
use shiraz_types::{HostOs, SandboxPolicy};

fn req_str<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    obj.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string {key}"))
}

fn req_policy(obj: &Map<String, Value>) -> Result<SandboxPolicy, String> {
    let val = obj
        .get("policy")
        .ok_or_else(|| "missing policy".to_owned())?;
    serde_json::from_value(val.clone()).map_err(|e| e.to_string())
}

fn req_str_vec(obj: &Map<String, Value>, key: &str) -> Result<Vec<String>, String> {
    let arr = obj
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("missing array {key}"))?;
    arr.iter()
        .map(|v| {
            v.as_str()
                .map(ToOwned::to_owned)
                .ok_or_else(|| format!("{key} elements must be strings"))
        })
        .collect()
}

fn handle_request(req: &Value) -> Result<Value, String> {
    let obj = req
        .as_object()
        .ok_or_else(|| "request must be object".to_owned())?;
    let op = req_str(obj, "op")?;
    match op {
        "resolve_backend" => {
            let os = obj
                .get("system")
                .and_then(Value::as_str)
                .map(HostOs::parse)
                .transpose()
                .map_err(|e| e.to_string())?;
            let backend = resolve_sandbox_backend(os).map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true, "backend": backend }))
        }
        "validate_policy" => {
            let policy = req_policy(obj)?;
            Ok(json!({ "ok": true, "policy": policy }))
        }
        "linux_plan" => {
            let policy = req_policy(obj)?;
            Ok(json!({ "ok": true, "plan": build_linux_landlock_policy(&policy) }))
        }
        "macos_profile" => {
            let policy = req_policy(obj)?;
            let profile = build_macos_seatbelt_profile(&policy).map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true, "profile": profile }))
        }
        "macos_entitlements" => {
            let policy = req_policy(obj)?;
            let disable_lv = obj
                .get("disable_library_validation")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            Ok(json!({
                "ok": true,
                "entitlements": build_macos_entitlements(&policy, disable_lv),
            }))
        }
        "wrap_macos_cmd" => {
            let command = req_str_vec(obj, "command")?;
            let profile_path = req_str(obj, "profile_path")?;
            let wrapped =
                wrap_macos_seatbelt_command(&command, profile_path).map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true, "command": wrapped }))
        }
        "windows_config" => {
            let policy = req_policy(obj)?;
            Ok(json!({ "ok": true, "plan": build_windows_sandbox_config(&policy) }))
        }
        "sandbox_plan" => {
            let policy = req_policy(obj)?;
            let os = obj
                .get("system")
                .and_then(Value::as_str)
                .map(HostOs::parse)
                .transpose()
                .map_err(|e| e.to_string())?;
            let plan = sandbox_plan(&policy, os).map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true, "plan": plan }))
        }
        "prepare_launch" => {
            let policy = req_policy(obj)?;
            let command = req_str_vec(obj, "command")?;
            let work_dir = Path::new(req_str(obj, "work_dir")?);
            let os = obj
                .get("system")
                .and_then(Value::as_str)
                .map(HostOs::parse)
                .transpose()
                .map_err(|e| e.to_string())?;
            let exec_path = obj
                .get("sandbox_exec_path")
                .and_then(Value::as_str)
                .map(Path::new);
            let launch = prepare_sandbox_launch(
                &policy,
                &command,
                work_dir,
                PrepareOptions {
                    system: os,
                    sandbox_exec_path: exec_path,
                },
            )
            .map_err(|e| e.to_string())?;
            Ok(json!({
                "ok": true,
                "backend": launch.backend,
                "command": launch.command,
                "env_updates": launch.env_updates,
                "plan_path": launch.plan_path.to_string_lossy(),
                "profile_path": launch.profile_path.map(|p| p.to_string_lossy().into_owned()),
            }))
        }
        "landlock_abi" => Ok(json!({ "ok": true, "abi": landlock_abi_version() })),
        other => Err(format!("unknown op {other}")),
    }
}

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();
    for line in stdin.lock().lines() {
        let Ok(raw) = line else {
            break;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Value>(trimmed) {
            Ok(req) => match handle_request(&req) {
                Ok(val) => val,
                Err(err) => json!({ "ok": false, "error": err }),
            },
            Err(err) => json!({ "ok": false, "error": format!("invalid json: {err}") }),
        };
        let _ = writeln!(out, "{response}");
        let _ = out.flush();
    }
}
