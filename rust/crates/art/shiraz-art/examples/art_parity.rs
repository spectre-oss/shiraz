// SPDX-License-Identifier: GPL-3.0-only
//! JSON stdin/stdout differential parity harness for `shiraz-art`.

#[path = "../../../../tests/fixtures/framework.rs"]
mod framework;

use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::time::Duration;

use serde_json::{Value, json};
use shiraz_apk::inspect_apk_path;
use shiraz_art::art_command::{
    DirectActivityOptions, LaunchCommandSpec, activity_process_name, art_execution_options,
    explicit_activity, launch_command, prepare_direct_activity, runtime_inputs,
};
use shiraz_art::art_runner::art_sandbox_max_processes;
use shiraz_art::diagnostics::{
    failure_log_tail, missing_framework_class, missing_framework_method,
};
use shiraz_art::native_payload::extract_native;
use shiraz_art::profile::{
    native_build_environment, profile_environment, selected_device_profile_for_abi,
    validate_device_profile_for_abi,
};
use shiraz_art::session_locks::{package_session, package_timestamps};
use shiraz_art::warm_pool::{
    DirectProcessControl, WarmPoolHandoff, build_standby_command_with_machine,
    encode_handoff_payload, warm_pool_available,
};
use shiraz_types::{Abi, HostOs, LogLevel};

fn str_field<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string field {key}"))
}

fn opt_str_field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn map_field(v: &Value, key: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Some(obj) = v.get(key).and_then(Value::as_object) {
        for (k, val) in obj {
            if let Some(s) = val.as_str() {
                out.insert(k.clone(), s.to_owned());
            }
        }
    }
    out
}

fn parse_os(s: &str) -> Result<HostOs, String> {
    HostOs::parse(s).map_err(|e| e.to_string())
}

fn handle_request(req: &Value) -> Value {
    let op = match req.get("op").and_then(Value::as_str) {
        Some(o) => o,
        None => return json!({"ok": false, "error": "missing op"}),
    };
    match dispatch_op(op, req) {
        Ok(val) => val,
        Err((kind, msg)) => json!({"ok": false, "error_kind": kind, "error": msg}),
    }
}

fn dispatch_op(op: &str, req: &Value) -> Result<Value, (&'static str, String)> {
    match op {
        "ping" => Ok(json!({"ok": true})),
        "framework_fixture" => {
            let root = tempfile::tempdir().map_err(|e| ("os", e.to_string()))?;
            let build = root.path().join("build");
            std::fs::create_dir(&build).map_err(|e| ("os", e.to_string()))?;
            framework::write(root.path());
            let bytes = std::fs::read(build.join("shiraz-framework.jar"))
                .map_err(|e| ("os", e.to_string()))?;
            Ok(json!({"ok": true, "jar": bytes}))
        }
        "art_execution_options" => {
            let mode = str_field(req, "mode").map_err(|e| ("format", e))?;
            let opts = art_execution_options(mode).map_err(|e| (e.error_kind(), e.to_string()))?;
            Ok(json!({"ok": true, "options": opts}))
        }
        "runtime_inputs" => {
            let sys = parse_os(str_field(req, "system").map_err(|e| ("format", e))?)
                .map_err(|e| ("format", e))?;
            let root = PathBuf::from(str_field(req, "root").map_err(|e| ("format", e))?);
            let host = PathBuf::from(str_field(req, "host").map_err(|e| ("format", e))?);
            let mode = str_field(req, "execution_mode").map_err(|e| ("format", e))?;
            let inp = runtime_inputs(sys, &root, &host, mode)
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            Ok(json!({
                "ok": true,
                "vm": inp.vm.to_string_lossy(),
                "framework": inp.framework.to_string_lossy(),
                "framework_resources": inp.framework_resources.to_string_lossy(),
                "required": inp.required.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>(),
                "optional": inp.optional.iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>(),
            }))
        }
        "launch_command" => {
            let sys = parse_os(str_field(req, "system").map_err(|e| ("format", e))?)
                .map_err(|e| ("format", e))?;
            let log_level = LogLevel::parse(opt_str_field(req, "log_level").unwrap_or("INFO"))
                .map_err(|e| ("format", e.to_string()))?;
            let execution_options = req
                .get("execution_options")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_else(|| vec!["-Xint".to_owned(), "-Xusejit:false".to_owned()]);
            let spec = LaunchCommandSpec {
                system: sys,
                root: PathBuf::from(str_field(req, "root").map_err(|e| ("format", e))?),
                host: PathBuf::from(str_field(req, "host").map_err(|e| ("format", e))?),
                environ: map_field(req, "environ"),
                vm: PathBuf::from(str_field(req, "vm").map_err(|e| ("format", e))?),
                classpath: str_field(req, "classpath")
                    .map_err(|e| ("format", e))?
                    .to_owned(),
                framework_resources: PathBuf::from(
                    str_field(req, "framework_resources").map_err(|e| ("format", e))?,
                ),
                work: PathBuf::from(str_field(req, "work").map_err(|e| ("format", e))?),
                data: PathBuf::from(str_field(req, "data").map_err(|e| ("format", e))?),
                app_lib: PathBuf::from(str_field(req, "app_lib").map_err(|e| ("format", e))?),
                metadata: PathBuf::from(str_field(req, "metadata").map_err(|e| ("format", e))?),
                package: str_field(req, "package")
                    .map_err(|e| ("format", e))?
                    .to_owned(),
                app: str_field(req, "app").map_err(|e| ("format", e))?.to_owned(),
                activity: str_field(req, "activity")
                    .map_err(|e| ("format", e))?
                    .to_owned(),
                width: req.get("width").and_then(Value::as_u64).unwrap_or(360) as u32,
                height: req.get("height").and_then(Value::as_u64).unwrap_or(640) as u32,
                frames: req.get("frames").and_then(Value::as_u64).map(|v| v as u32),
                snapshot: opt_str_field(req, "snapshot").map(PathBuf::from),
                log_level,
                execution_options,
                device_profile: opt_str_field(req, "device_profile").map(PathBuf::from),
                profile_values: map_field(req, "profile_values"),
                digitalis: opt_str_field(req, "digitalis").map(PathBuf::from),
                version: str_field(req, "version")
                    .map_err(|e| ("format", e))?
                    .to_owned(),
                gles: req.get("gles").and_then(Value::as_bool).unwrap_or(false),
                guest_bridge: opt_str_field(req, "guest_bridge").map(PathBuf::from),
                service_process: opt_str_field(req, "service_process").map(str::to_owned),
                service_fd: req
                    .get("service_fd")
                    .and_then(Value::as_i64)
                    .map(|v| v as i32),
                service_density: req
                    .get("service_density")
                    .and_then(Value::as_u64)
                    .unwrap_or(160) as u32,
                service_shared: req
                    .get("service_shared")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                receiver: req
                    .get("receiver")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                job: req.get("job").and_then(Value::as_bool).unwrap_or(false),
                activity_process: opt_str_field(req, "activity_process").map(str::to_owned),
                machine: opt_str_field(req, "machine").map(str::to_owned),
            };
            let (argv, env) = launch_command(&spec).map_err(|e| (e.error_kind(), e.to_string()))?;
            Ok(json!({"ok": true, "argv": argv, "env": env}))
        }
        "validate_device_profile" => {
            let path = PathBuf::from(str_field(req, "path").map_err(|e| ("format", e))?);
            let abi = opt_str_field(req, "expected_abi").and_then(|s| Abi::parse(s).ok());
            let prof = validate_device_profile_for_abi(&path, abi)
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            Ok(json!({"ok": true, "values": prof.values()}))
        }
        "selected_device_profile" => {
            let pkg = str_field(req, "package").map_err(|e| ("format", e))?;
            let tmpl = opt_str_field(req, "template").map(PathBuf::from);
            let root = PathBuf::from(str_field(req, "root").map_err(|e| ("format", e))?);
            let env = map_field(req, "environ");
            let abi = opt_str_field(req, "expected_abi").and_then(|s| Abi::parse(s).ok());
            let out = selected_device_profile_for_abi(pkg, tmpl.as_deref(), &root, &env, abi)
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            Ok(json!({"ok": true, "path": out.map(|p| p.to_string_lossy().into_owned())}))
        }
        "native_build_environment" => {
            let vals = map_field(req, "profile_values");
            let ver = str_field(req, "version").map_err(|e| ("format", e))?;
            let machine = str_field(req, "machine").map_err(|e| ("format", e))?;
            Ok(json!({"ok": true, "env": native_build_environment(&vals, ver, machine)}))
        }
        "profile_environment" => {
            let mut env = map_field(req, "env");
            let vals = map_field(req, "profile_values");
            let ver = str_field(req, "version").map_err(|e| ("format", e))?;
            profile_environment(&mut env, &vals, ver);
            Ok(json!({"ok": true, "env": env}))
        }
        "package_timestamps" => {
            let data = PathBuf::from(str_field(req, "data").map_err(|e| ("format", e))?);
            let digest = str_field(req, "digest").map_err(|e| ("format", e))?;
            let ts =
                package_timestamps(&data, digest).map_err(|e| (e.error_kind(), e.to_string()))?;
            Ok(json!({
                "ok": true,
                "firstInstallTime": ts.first_install_time,
                "lastUpdateTime": ts.last_update_time,
            }))
        }
        "package_session_probe" => {
            let data = PathBuf::from(str_field(req, "data").map_err(|e| ("format", e))?);
            let digest = str_field(req, "digest").map_err(|e| ("format", e))?;
            let process = opt_str_field(req, "process");
            let hold_ms = req.get("hold_ms").and_then(Value::as_u64).unwrap_or(0);
            let guard = package_session(&data, digest, process)
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            let ts = guard.timestamps();
            if hold_ms > 0 {
                std::thread::sleep(Duration::from_millis(hold_ms));
            }
            drop(guard);
            Ok(json!({
                "ok": true,
                "firstInstallTime": ts.first_install_time,
                "lastUpdateTime": ts.last_update_time,
            }))
        }
        "extract_native" => {
            let apk = PathBuf::from(str_field(req, "apk").map_err(|e| ("format", e))?);
            let dest = PathBuf::from(str_field(req, "destination").map_err(|e| ("format", e))?);
            let arch = opt_str_field(req, "architecture").unwrap_or("x86_64");
            let cap = req.get("max_native_entry").and_then(Value::as_u64);
            let items = extract_native(&apk, &dest, arch, cap)
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            let out: Vec<Value> = items
                .into_iter()
                .map(|i| {
                    json!({
                        "name": i.name,
                        "apk_entry": i.apk_entry,
                        "bytes": i.bytes,
                        "sha256": i.sha256,
                    })
                })
                .collect();
            Ok(json!({"ok": true, "extracted": out}))
        }
        "failure_diagnostics" => {
            let path = PathBuf::from(str_field(req, "path").map_err(|e| ("format", e))?);
            let tail = failure_log_tail(&path).map_err(|e| (e.error_kind(), e.to_string()))?;
            let cls =
                missing_framework_class(&path).map_err(|e| (e.error_kind(), e.to_string()))?;
            let meth =
                missing_framework_method(&path).map_err(|e| (e.error_kind(), e.to_string()))?;
            Ok(json!({
                "ok": true,
                "tail": tail,
                "missing_framework_class": cls,
                "missing_framework_method": meth,
            }))
        }
        "warm_pool_available" => {
            let root = PathBuf::from(str_field(req, "root").map_err(|e| ("format", e))?);
            let sys = opt_str_field(req, "system")
                .map(parse_os)
                .transpose()
                .map_err(|e| ("format", e))?;
            Ok(json!({"ok": true, "available": warm_pool_available(&root, sys)}))
        }
        "build_standby_command" => {
            let root = PathBuf::from(str_field(req, "root").map_err(|e| ("format", e))?);
            let host = PathBuf::from(str_field(req, "host").map_err(|e| ("format", e))?);
            let aot_dir = opt_str_field(req, "aot_dir").map(PathBuf::from);
            let environ = req.get("environ").map(|_| map_field(req, "environ"));
            let control_fd = req.get("control_fd").and_then(Value::as_i64).unwrap_or(5) as i32;
            let sys = opt_str_field(req, "system")
                .map(parse_os)
                .transpose()
                .map_err(|e| ("format", e))?;
            let machine = opt_str_field(req, "machine");
            let (argv, env) = build_standby_command_with_machine(
                &root,
                &host,
                aot_dir.as_deref(),
                environ.as_ref(),
                control_fd,
                sys,
                machine,
            )
            .map_err(|e| (e.error_kind(), e.to_string()))?;
            Ok(json!({"ok": true, "argv": argv, "env": env}))
        }
        "encode_handoff_payload" => {
            let env_pairs = req
                .get("env_pairs")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|p| {
                            Some((
                                p.get(0)?.as_str()?.to_owned(),
                                p.get(1)?.as_str()?.to_owned(),
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let prop_pairs = req
                .get("prop_pairs")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|p| {
                            Some((
                                p.get(0)?.as_str()?.to_owned(),
                                p.get(1)?.as_str()?.to_owned(),
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let activity_args = req
                .get("activity_args")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            let bytes = encode_handoff_payload(&WarmPoolHandoff {
                data_dir: str_field(req, "data_dir")
                    .map_err(|e| ("format", e))?
                    .to_owned(),
                app_lib_dir: str_field(req, "app_lib_dir")
                    .map_err(|e| ("format", e))?
                    .to_owned(),
                cp_apk: str_field(req, "cp_apk")
                    .map_err(|e| ("format", e))?
                    .to_owned(),
                env_pairs,
                prop_pairs,
                activity_args,
            })
            .map_err(|e| ("format", e.to_string()))?;
            let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            Ok(json!({"ok": true, "hex": hex}))
        }
        "direct_process_control" => {
            let pid = req.get("pid").and_then(Value::as_u64).unwrap_or(1) as u32;
            let expected = req
                .get("expected_pid")
                .and_then(Value::as_u64)
                .unwrap_or(pid as u64) as u32;
            let close_before = req
                .get("close_before")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let dpc = DirectProcessControl::new(pid);
            let before = dpc.reported_pid();
            if close_before {
                dpc.close();
            }
            dpc.terminate(expected)
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            Ok(json!({
                "ok": true,
                "reported_before": before,
                "group_termination_requested": dpc.group_termination_requested(),
            }))
        }
        "prepare_direct_activity" => {
            let root = PathBuf::from(str_field(req, "root").map_err(|e| ("format", e))?);
            let host = PathBuf::from(str_field(req, "host").map_err(|e| ("format", e))?);
            let apk = PathBuf::from(str_field(req, "apk").map_err(|e| ("format", e))?);
            let report = inspect_apk_path(&apk, true).map_err(|e| ("format", e.to_string()))?;
            let broker_fd = req.get("broker_fd").and_then(Value::as_i64).unwrap_or(5) as i32;
            let uid = req
                .get("package_uid")
                .and_then(Value::as_u64)
                .unwrap_or(10000) as u32;
            let env = map_field(req, "environ");
            let prep = prepare_direct_activity(&DirectActivityOptions {
                root,
                host,
                apk,
                report,
                broker_fd,
                package_uid: uid,
                width: req.get("width").and_then(Value::as_u64).unwrap_or(360) as u32,
                height: req.get("height").and_then(Value::as_u64).unwrap_or(640) as u32,
                frames: req.get("frames").and_then(Value::as_u64).map(|v| v as u32),
                snapshot: opt_str_field(req, "snapshot").map(PathBuf::from),
                log_level: LogLevel::Info,
                device_profile: opt_str_field(req, "device_profile").map(PathBuf::from),
                environ: env,
                system: opt_str_field(req, "system")
                    .map(parse_os)
                    .transpose()
                    .map_err(|e| ("format", e))?,
                machine: opt_str_field(req, "machine").map(str::to_owned),
            })
            .map_err(|e| (e.error_kind(), e.to_string()))?;
            Ok(json!({
                "ok": true,
                "command": prep.command,
                "env": prep.env,
                "data_dir": prep.data_dir.to_string_lossy(),
                "work_dir": prep.work_dir.to_string_lossy(),
                "cp_apk": prep.cp_apk.to_string_lossy(),
                "app_lib": prep.app_lib.to_string_lossy(),
                "prop_pairs": prep.prop_pairs,
                "activity_args": prep.activity_args,
            }))
        }
        "manifest_process_and_explicit" => {
            let apk = PathBuf::from(str_field(req, "apk").map_err(|e| ("format", e))?);
            let comp = str_field(req, "component").map_err(|e| ("format", e))?;
            let report = inspect_apk_path(&apk, true).map_err(|e| ("format", e.to_string()))?;
            let proc_name = activity_process_name(&report.manifest, comp)
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            let exp = explicit_activity(&report.manifest, comp)
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            Ok(json!({"ok": true, "process_name": proc_name, "explicit_activity": exp}))
        }
        "art_sandbox_max_processes" => {
            let env = map_field(req, "environ");
            Ok(json!({"ok": true, "max_processes": art_sandbox_max_processes(&env)}))
        }
        _ => Err(("format", format!("Unsupported parity op: {op}"))),
    }
}

fn main() {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(trimmed) {
            Ok(req) => handle_request(&req),
            Err(err) => json!({"ok": false, "error": format!("Invalid JSON: {err}")}),
        };
        let _ = writeln!(stdout, "{reply}");
        let _ = stdout.flush();
    }
}
