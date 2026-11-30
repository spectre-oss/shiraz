// SPDX-License-Identifier: GPL-3.0-only
//! CLI differential parity harness for `tests/parity/part2_aot_desktop_parity.py`.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use shiraz_desktop::{
    DesktopInstallOptions, ExecResolver, categories_for_package, cmd_escape, desktop_escape_string,
    desktop_exec_quote, encode_fallback_png, ensure_mime_apk_handler_with_resolver,
    escape_desktop_value, extract_launcher_icon_png, install_desktop_app, prepare_app_bundle,
    safe_filename, sanitize_label, sync_autostart_entry_with_resolver, uninstall_desktop_app,
    validate_desktop_package, write_desktop_entry_with_resolver,
};
use shiraz_types::HostOs;

fn req_str<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    obj.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string {key}"))
}

fn req_env_map(obj: &Map<String, Value>, key: &str) -> Result<BTreeMap<String, String>, String> {
    let map = obj
        .get(key)
        .and_then(Value::as_object)
        .ok_or_else(|| format!("missing object {key}"))?;
    let mut out = BTreeMap::new();
    for (k, v) in map {
        let s = v
            .as_str()
            .ok_or_else(|| format!("env value for {k} must be string"))?;
        out.insert(k.clone(), s.to_owned());
    }
    Ok(out)
}

fn opt_str<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(Value::as_str)
}

fn resolver_from_obj(obj: &Map<String, Value>) -> ExecResolver {
    ExecResolver {
        shiraz_launch: opt_str(obj, "shiraz_launch").map(str::to_owned),
        shiraz_ctl: opt_str(obj, "shiraz_ctl").map(str::to_owned),
        shiraz_install_apk: opt_str(obj, "shiraz_install_apk").map(str::to_owned),
        shiraz_daemon: opt_str(obj, "shiraz_daemon").map(str::to_owned),
        spectre_settings: opt_str(obj, "spectre_settings").map(str::to_owned),
    }
}

fn handle_request(req: &Value) -> Result<Value, String> {
    let obj = req
        .as_object()
        .ok_or_else(|| "request must be object".to_owned())?;
    let op = req_str(obj, "op")?;
    match op {
        "helpers" => {
            let pkg = req_str(obj, "package")?;
            let label = req_str(obj, "label")?;
            let exec_arg = req_str(obj, "exec_arg")?;
            let esc_val = req_str(obj, "esc_val")?;
            let cmd_arg = req_str(obj, "cmd_arg")?;
            validate_desktop_package(pkg).map_err(|e| e.to_string())?;
            let san = sanitize_label(label, pkg);
            let sfn = safe_filename(&san, pkg);
            Ok(json!({
                "ok": true,
                "sanitize_label": san,
                "safe_filename": sfn,
                "desktop_exec_quote": desktop_exec_quote(exec_arg).map_err(|e| e.to_string())?,
                "desktop_escape_string": desktop_escape_string(esc_val),
                "escape_desktop_value": escape_desktop_value(esc_val),
                "categories": categories_for_package(pkg, label),
                "cmd_escape": cmd_escape(cmd_arg).map_err(|e| e.to_string())?,
            }))
        }
        "fallback_png_bytes" => {
            let label = req_str(obj, "label")?;
            let size = obj.get("size").and_then(Value::as_u64).unwrap_or(128) as u32;
            let bytes = encode_fallback_png(label, size).map_err(|e| e.to_string())?;
            let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            Ok(json!({ "ok": true, "hex": hex }))
        }
        "extract_icon_png" => {
            let apk = Path::new(req_str(obj, "apk")?);
            let dest = Path::new(req_str(obj, "dest")?);
            let label = req_str(obj, "label")?;
            let out = extract_launcher_icon_png(apk, dest, label).map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true, "path": out.to_string_lossy() }))
        }
        "write_desktop_entry" => {
            let pkg = req_str(obj, "package")?;
            let label = req_str(obj, "label")?;
            let ver = opt_str(obj, "version_name");
            let aot = obj
                .get("aot_compiled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let env = req_env_map(obj, "env")?;
            let resolver = resolver_from_obj(obj);
            let path = write_desktop_entry_with_resolver(pkg, label, ver, aot, &env, &resolver)
                .map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true, "path": path.to_string_lossy() }))
        }
        "ensure_mime" => {
            let env = req_env_map(obj, "env")?;
            let resolver = resolver_from_obj(obj);
            let res = ensure_mime_apk_handler_with_resolver(&env, &resolver)
                .map_err(|e| e.to_string())?;
            Ok(json!({
                "ok": true,
                "installer_desktop": res.installer_desktop.to_string_lossy(),
                "mimeapps": res.mimeapps.to_string_lossy(),
            }))
        }
        "sync_autostart" => {
            let enabled = obj
                .get("enabled")
                .and_then(Value::as_bool)
                .ok_or_else(|| "missing bool enabled".to_owned())?;
            let env = req_env_map(obj, "env")?;
            let resolver = resolver_from_obj(obj);
            let path = sync_autostart_entry_with_resolver(enabled, &env, &resolver)
                .map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true, "path": path.to_string_lossy() }))
        }
        "install_desktop_app" => {
            let apk = Path::new(req_str(obj, "apk")?);
            let pkg = req_str(obj, "package")?;
            let label = req_str(obj, "label")?;
            let system = HostOs::parse(req_str(obj, "system")?).map_err(|e| e.to_string())?;
            let apps_dir = PathBuf::from(req_str(obj, "applications_dir")?);
            let mut opts = DesktopInstallOptions::new(apk, pkg, label);
            opts.icon_path = opt_str(obj, "icon_path").map(PathBuf::from);
            opts.sandbox = obj.get("sandbox").and_then(Value::as_bool).unwrap_or(true);
            opts.allow_network = obj
                .get("allow_network")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            opts.applications_dir = Some(apps_dir);
            opts.executable = opt_str(obj, "executable").map(str::to_owned);
            opts.extra_prefix_args =
                obj.get("extra_prefix_args")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().map(str::to_owned))
                            .collect()
                    });
            opts.pythonpath = opt_str(obj, "pythonpath").map(str::to_owned);
            opts.system = Some(system);
            opts.shiraz_version = opt_str(obj, "version").map(str::to_owned);
            let res = install_desktop_app(&opts).map_err(|e| e.to_string())?;
            Ok(json!({
                "ok": true,
                "result": res,
            }))
        }
        "uninstall_desktop_app" => {
            let pkg = req_str(obj, "package")?;
            let system = HostOs::parse(req_str(obj, "system")?).map_err(|e| e.to_string())?;
            let apps_dir = Path::new(req_str(obj, "applications_dir")?);
            let removed = uninstall_desktop_app(pkg, Some(apps_dir), Some(system))
                .map_err(|e| e.to_string())?;
            let paths: Vec<String> = removed
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            Ok(json!({ "ok": true, "removed": paths }))
        }
        "prepare_app_bundle" => {
            let work = Path::new(req_str(obj, "work")?);
            let vm = Path::new(req_str(obj, "vm")?);
            let host = Path::new(req_str(obj, "host")?);
            let pkg = req_str(obj, "package")?;
            let icon = opt_str(obj, "icon").map(Path::new);
            let name = opt_str(obj, "name");
            let version = opt_str(obj, "version");
            let exe = prepare_app_bundle(work, vm, host, pkg, icon, name, version)
                .map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true, "executable": exe.to_string_lossy() }))
        }
        other => Err(format!("unknown op {other}")),
    }
}

fn main() {
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(raw) = line else { break };
        if raw.trim().is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<Value>(&raw) {
            Ok(req) => match handle_request(&req) {
                Ok(v) => v,
                Err(err) => json!({ "ok": false, "error": err }),
            },
            Err(err) => json!({ "ok": false, "error": format!("invalid json: {err}") }),
        };
        if serde_json::to_writer(&mut stdout, &resp).is_err() {
            break;
        }
        if stdout.write_all(b"\n").is_err() || stdout.flush().is_err() {
            break;
        }
    }
}
