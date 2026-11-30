// SPDX-License-Identifier: GPL-3.0-only
//! CLI differential parity harness for `tests/parity/part1_wire_platform.py`.

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value, json};
use shiraz_platform::abi::{
    Abi, HostOs, host_elf_needs_copy_load, host_out_dir, host_page_size, host_tag, native_abi,
    supports_native_abis,
};
use shiraz_platform::error::PlatformError;
use shiraz_platform::lock::{
    AdvisoryLock, LockMode, atomic_symlink, atomic_write_file, atomic_write_private,
    ensure_private_dir, generation_lock,
};
use shiraz_platform::nix_env::{
    NixHostContext, compute_nix_runtime_defaults_with_context, ensure_nix_runtime_env_with_context,
    parse_shiraz_env_script,
};
use shiraz_platform::paths::{
    app_cache_dir, app_data_dir, cache_home, config_home, control_socket_path,
    darwin_socket_directory, darwin_socket_directory_with_uid, data_home, default_registry_dir,
    executable_name, host_shared_library_name, resolve_non_strict, runtime_dir,
    shared_library_name, state_home, status_json_path, validate_embed_paths_host, xdg_cache_home,
    xdg_config_home, xdg_data_home, xdg_runtime_dir,
};
use shiraz_platform::perf_boost::{boost_gpu_freq_in, boost_process_big_cores, detect_big_cpus};
use shiraz_types::{EmbedPaths, PackageName};

struct State {
    next_lock_id: u64,
    locks: BTreeMap<u64, AdvisoryLock>,
}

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

fn handle_request(req: &Value, state: &mut State) -> Result<Value, String> {
    let obj = req
        .as_object()
        .ok_or_else(|| "request must be object".to_owned())?;
    let op = req_str(obj, "op")?;
    match op {
        "paths_naming" => {
            let stem = req_str(obj, "stem")?;
            let os = HostOs::parse(req_str(obj, "system")?).map_err(|e| e.to_string())?;
            Ok(json!({
                "ok": true,
                "shared_library_name": shared_library_name(stem, os).map_err(|e| e.to_string())?,
                "host_shared_library_name": host_shared_library_name(stem, os).map_err(|e| e.to_string())?,
                "executable_name": executable_name(stem, os).map_err(|e| e.to_string())?,
            }))
        }
        "paths_dirs" => {
            let env = req_env_map(obj, "env")?;
            let os = HostOs::parse(req_str(obj, "system")?).map_err(|e| e.to_string())?;
            let mut out = json!({
                "ok": true,
                "data_home": data_home(&env, os).map_err(|e| e.to_string())?,
                "cache_home": cache_home(&env, os).map_err(|e| e.to_string())?,
                "config_home": config_home(&env, os).map_err(|e| e.to_string())?,
                "state_home": state_home(&env, os).map_err(|e| e.to_string())?,
            });
            if let Some(pkg_val) = obj.get("package").and_then(Value::as_str) {
                let pkg = PackageName::parse(pkg_val).map_err(|e| e.to_string())?;
                out["app_data_dir"] =
                    Value::String(app_data_dir(&pkg, &env, os).map_err(|e| e.to_string())?);
                out["app_cache_dir"] =
                    Value::String(app_cache_dir(&pkg, &env, os).map_err(|e| e.to_string())?);
            }
            Ok(out)
        }
        "paths_daemon_xdg" => {
            let env = req_env_map(obj, "env")?;
            Ok(json!({
                "ok": true,
                "xdg_config_home": xdg_config_home(&env).map_err(|e| e.to_string())?.to_string_lossy(),
                "xdg_data_home": xdg_data_home(&env).map_err(|e| e.to_string())?.to_string_lossy(),
                "xdg_cache_home": xdg_cache_home(&env).map_err(|e| e.to_string())?.to_string_lossy(),
                "xdg_runtime_dir": xdg_runtime_dir(&env).map_err(|e| e.to_string())?.to_string_lossy(),
                "default_registry_dir": default_registry_dir(&env).map_err(|e| e.to_string())?.to_string_lossy(),
                "runtime_dir": runtime_dir(&env).map_err(|e| e.to_string())?.to_string_lossy(),
                "control_socket_path": control_socket_path(&env).map_err(|e| e.to_string())?.to_string_lossy(),
                "status_json_path": status_json_path(&env).map_err(|e| e.to_string())?.to_string_lossy(),
            }))
        }
        "paths_darwin_socket_dir" => {
            let root = Path::new(req_str(obj, "root")?);
            let dir = match obj.get("uid").and_then(Value::as_u64) {
                Some(uid) => {
                    let uid_u32 = u32::try_from(uid).map_err(|_| "uid overflow".to_owned())?;
                    darwin_socket_directory_with_uid(root, uid_u32)
                }
                None => darwin_socket_directory(root),
            }
            .map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true, "path": dir.to_string_lossy() }))
        }
        "paths_resolve_non_strict" => {
            let path = Path::new(req_str(obj, "path")?);
            let resolved = resolve_non_strict(path).map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true, "path": resolved.to_string_lossy() }))
        }
        "paths_embed_host" => {
            let embed = EmbedPaths {
                input: req_str(obj, "input")?.to_owned(),
                frame: req_str(obj, "frame")?.to_owned(),
            };
            validate_embed_paths_host(&embed).map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true }))
        }
        "abi_host" => {
            let os = obj
                .get("system")
                .and_then(Value::as_str)
                .map(HostOs::parse)
                .transpose()
                .map_err(|e| e.to_string())?;
            let machine = obj.get("machine").and_then(Value::as_str);
            let abi = machine.and_then(|m| native_abi(Some(m)));
            let abis: Vec<String> = obj
                .get("abis")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let abi_refs: Vec<&str> = abis.iter().map(String::as_str).collect();
            let p_align = obj.get("p_align").and_then(Value::as_u64);
            let page_size_opt = obj
                .get("page_size")
                .and_then(Value::as_u64)
                .map(usize::try_from)
                .transpose()
                .map_err(|_| "page_size overflow".to_owned())?;
            let resolved_os = os.unwrap_or_else(|| HostOs::current().unwrap_or(HostOs::Linux));
            let tree = obj.get("tree").and_then(Value::as_str).map(Path::new);
            let page_size_arg = if os.is_none() && abi.is_none() {
                host_page_size(None, None)
            } else {
                host_page_size(Some(resolved_os), abi)
            };
            let copy_load =
                host_elf_needs_copy_load(p_align, page_size_opt.or(Some(page_size_arg)))
                    .map_err(|e| e.to_string())?;
            Ok(json!({
                "ok": true,
                "native_abi": abi.map(Abi::as_str),
                "supports_native_abis": supports_native_abis(&abi_refs, machine),
                "host_page_size": page_size_arg,
                "copy_load": copy_load,
                "host_tag": host_tag(resolved_os),
                "host_out_dir": host_out_dir(tree, resolved_os).to_string_lossy(),
            }))
        }
        "lock_ensure_private_dir" => {
            let path = Path::new(req_str(obj, "path")?);
            ensure_private_dir(path).map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true }))
        }
        "lock_generation_acquire" => {
            let leases_dir = Path::new(req_str(obj, "leases_dir")?);
            let pkg = PackageName::parse(req_str(obj, "package")?).map_err(|e| e.to_string())?;
            let exclusive = obj
                .get("exclusive")
                .and_then(Value::as_bool)
                .ok_or_else(|| "missing bool exclusive".to_owned())?;
            match generation_lock(leases_dir, &pkg, exclusive) {
                Ok(lock) => {
                    let id = state.next_lock_id;
                    state.next_lock_id += 1;
                    let lock_path = lock.path().to_string_lossy().into_owned();
                    state.locks.insert(id, lock);
                    Ok(json!({ "ok": true, "id": id, "path": lock_path }))
                }
                Err(PlatformError::LockBusy(p)) => Ok(json!({
                    "ok": false,
                    "busy": true,
                    "error": format!("Advisory lock is currently held: {}", p.display()),
                })),
                Err(err) => Err(err.to_string()),
            }
        }
        "lock_generation_relock" => {
            let id = obj
                .get("id")
                .and_then(Value::as_u64)
                .ok_or_else(|| "missing u64 id".to_owned())?;
            let exclusive = obj
                .get("exclusive")
                .and_then(Value::as_bool)
                .ok_or_else(|| "missing bool exclusive".to_owned())?;
            let lock = state
                .locks
                .get(&id)
                .ok_or_else(|| format!("unknown lock id {id}"))?;
            let mode = if exclusive {
                LockMode::Exclusive
            } else {
                LockMode::Shared
            };
            match lock.relock(mode, false) {
                Ok(()) => Ok(json!({ "ok": true })),
                Err(PlatformError::LockBusy(p)) => Ok(json!({
                    "ok": false,
                    "busy": true,
                    "error": format!("Advisory lock is currently held: {}", p.display()),
                })),
                Err(err) => Err(err.to_string()),
            }
        }
        "lock_generation_release" => {
            let id = obj
                .get("id")
                .and_then(Value::as_u64)
                .ok_or_else(|| "missing u64 id".to_owned())?;
            let existed = state.locks.remove(&id).is_some();
            Ok(json!({ "ok": existed }))
        }
        "lock_atomic" => {
            let path = Path::new(req_str(obj, "path")?);
            if let Some(target) = obj.get("symlink_target").and_then(Value::as_str) {
                atomic_symlink(path, Path::new(target)).map_err(|e| e.to_string())?;
                return Ok(json!({ "ok": true }));
            }
            let text = req_str(obj, "text")?;
            let private = obj.get("private").and_then(Value::as_bool).unwrap_or(true);
            let sync_parent = obj
                .get("sync_parent")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if private {
                atomic_write_private(path, text.as_bytes()).map_err(|e| e.to_string())?;
            } else {
                atomic_write_file(path, text.as_bytes(), 0o644, sync_parent)
                    .map_err(|e| e.to_string())?;
            }
            Ok(json!({ "ok": true }))
        }
        "nix_env_defaults" => {
            let root = obj.get("root").and_then(Value::as_str).map(Path::new);
            let mut env = req_env_map(obj, "env")?;
            let mut ctx = NixHostContext::linux_host();
            if let Some(m) = obj.get("machine").and_then(Value::as_str) {
                ctx.machine = Cow::Owned(m.to_owned());
            }
            if let Some(p) = obj.get("proc_maps_path").and_then(Value::as_str) {
                ctx.proc_maps_path = Cow::Owned(Path::new(p).to_path_buf());
            }
            if let Some(p) = obj.get("etc_nixos_path").and_then(Value::as_str) {
                ctx.etc_nixos_path = Cow::Owned(Path::new(p).to_path_buf());
            }
            if let Some(p) = obj.get("nix_store_path").and_then(Value::as_str) {
                ctx.nix_store_path = Cow::Owned(Path::new(p).to_path_buf());
            }
            if let Some(p) = obj.get("opengl_driver_dir").and_then(Value::as_str) {
                ctx.opengl_driver_dir = Cow::Owned(Path::new(p).to_path_buf());
            }
            if let Some(p) = obj.get("system_sw_lib_dir").and_then(Value::as_str) {
                ctx.system_sw_lib_dir = Cow::Owned(Path::new(p).to_path_buf());
            }
            if let Some(p) = obj.get("egl_vendor_json").and_then(Value::as_str) {
                ctx.egl_vendor_json = Cow::Owned(Path::new(p).to_path_buf());
            }
            if let Some(v) = obj.get("stub_ld_override").and_then(Value::as_bool) {
                ctx.stub_ld_override = Some(v);
            }
            if let Some(val) = obj.get("live_loader_override") {
                ctx.live_loader_override = Some(val.as_str());
            }
            let defaults = compute_nix_runtime_defaults_with_context(root, &ctx);
            ensure_nix_runtime_env_with_context(&mut env, root, &ctx);
            Ok(json!({
                "ok": true,
                "defaults": defaults,
                "env": env,
            }))
        }
        "nix_env_parse_script" => {
            let root = Path::new(req_str(obj, "root")?);
            let parsed = parse_shiraz_env_script(root);
            Ok(json!({ "ok": true, "parsed": parsed }))
        }
        "perf_detect_big_cpus" => {
            let cpu_root = obj.get("cpu_root").and_then(Value::as_str).map(Path::new);
            let cpus = detect_big_cpus(cpu_root);
            Ok(json!({ "ok": true, "cpus": cpus }))
        }
        "perf_boost_gpu" => {
            let devfreq_root = Path::new(req_str(obj, "devfreq_root")?);
            let duration_ms = obj.get("duration_ms").and_then(Value::as_u64).unwrap_or(50);
            let boosted = boost_gpu_freq_in(devfreq_root, Duration::from_millis(duration_ms));
            Ok(json!({ "ok": true, "boosted": boosted }))
        }
        "perf_boost_big_cores" => {
            let pid = obj
                .get("pid")
                .and_then(Value::as_u64)
                .and_then(|v| u32::try_from(v).ok())
                .ok_or_else(|| "missing u32 pid".to_owned())?;
            let duration_ms = obj.get("duration_ms").and_then(Value::as_u64).unwrap_or(50);
            let boosted = boost_process_big_cores(pid, Duration::from_millis(duration_ms));
            Ok(json!({ "ok": true, "boosted": boosted }))
        }
        other => Err(format!("unknown op {other}")),
    }
}

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let mut state = State {
        next_lock_id: 1,
        locks: BTreeMap::new(),
    };
    for line in stdin.lock().lines() {
        let Ok(raw) = line else {
            break;
        };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Value>(trimmed) {
            Ok(req) => match handle_request(&req, &mut state) {
                Ok(val) => val,
                Err(err) => json!({ "ok": false, "error": err }),
            },
            Err(err) => json!({ "ok": false, "error": format!("invalid json: {err}") }),
        };
        let _ = writeln!(out, "{response}");
        let _ = out.flush();
    }
}
