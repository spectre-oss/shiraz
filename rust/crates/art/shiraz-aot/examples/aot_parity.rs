// SPDX-License-Identifier: GPL-3.0-only
//! CLI differential parity harness for `tests/parity/part2_aot_desktop_parity.py`.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value, json};
use shiraz_aot::{
    Dex2OatInvocation, Dex2OatRunner, MemoryWarmer, WarmCollectConfig, aot_cache_root,
    app_aot_ready_for_isa, art_isa, art_isa_for_machine, boot_image_ready_for_isa,
    build_app_invocation, build_boot_fingerprint, build_boot_invocation,
    build_framework_fingerprint, build_framework_invocation, build_warm_pool_invocation,
    collect_warm_files_with_config, common_dex2oat_flags, dex2oat_env, ensure_app_aot_with_runner,
    expected_boot_files, framework_aot_ready_for_isa, python_json_dumps_sorted, python_json_sha256,
    verify_elf, warm_pool_aot_ready_for_isa,
};
use shiraz_types::Sha256;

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

struct ParityMockRunner {
    fail_filters: Vec<String>,
    cmds: RefCell<Vec<Vec<String>>>,
}

impl Dex2OatRunner for ParityMockRunner {
    fn run(
        &self,
        inv: &Dex2OatInvocation,
        log_path: &Path,
        _timeout: Duration,
    ) -> shiraz_aot::Result<Option<i32>> {
        if let Some(parent) = log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(log_path, b"parity mock log\n");
        self.cmds.borrow_mut().push(inv.cmd.clone());

        let flt = inv
            .cmd
            .iter()
            .find_map(|a| a.strip_prefix("--compiler-filter="))
            .unwrap_or("")
            .to_owned();
        if let Some(oat) = inv.cmd.iter().find_map(|a| a.strip_prefix("--oat-file=")) {
            let oat_path = Path::new(oat);
            let _ = std::fs::write(oat_path.with_extension("vdex"), b"vdex");
            if self.fail_filters.iter().any(|f| f == &flt) {
                return Ok(Some(1));
            }
            let mut bytes = b"\x7fELF".to_vec();
            bytes.resize(64, 0);
            let _ = std::fs::write(oat_path, bytes);
        }
        Ok(Some(0))
    }
}

fn handle_request(req: &Value) -> Result<Value, String> {
    let obj = req
        .as_object()
        .ok_or_else(|| "request must be object".to_owned())?;
    let op = req_str(obj, "op")?;
    match op {
        "aot_cache_root" => {
            let env = req_env_map(obj, "env")?;
            let path = aot_cache_root(Some(&env)).map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true, "path": path.to_string_lossy() }))
        }
        "art_isa" => {
            let isa = match obj.get("machine").and_then(Value::as_str) {
                Some(m) => art_isa_for_machine(m),
                None => art_isa(),
            }
            .map_err(|e| e.to_string())?;
            Ok(json!({ "ok": true, "isa": isa }))
        }
        "verify_elf" => {
            let path = Path::new(req_str(obj, "path")?);
            Ok(json!({ "ok": true, "valid": verify_elf(path) }))
        }
        "python_json_hash" => {
            let val = obj.get("value").ok_or_else(|| "missing value".to_owned())?;
            Ok(json!({
                "ok": true,
                "serialized": python_json_dumps_sorted(val),
                "sha256": python_json_sha256(val),
            }))
        }
        "fingerprints" => {
            let host = Path::new(req_str(obj, "host")?);
            let root = Path::new(req_str(obj, "root")?);
            let isa = req_str(obj, "isa")?;
            let boot_fp = build_boot_fingerprint(host, isa).map_err(|e| e.to_string())?;
            let fw_fp = build_framework_fingerprint(root, &boot_fp).map_err(|e| e.to_string())?;
            let expected_files: Vec<String> = expected_boot_files(Path::new("/boot"), isa)
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            Ok(json!({
                "ok": true,
                "boot_fp": boot_fp.to_value(),
                "framework_fp": fw_fp.to_value(),
                "expected_boot_files": expected_files,
            }))
        }
        "readiness" => {
            let cache = Path::new(req_str(obj, "cache")?);
            let root = Path::new(req_str(obj, "root")?);
            let host = Path::new(req_str(obj, "host")?);
            let isa = req_str(obj, "isa")?;
            let sha_str = req_str(obj, "apk_sha256")?;
            let sha = Sha256::parse(sha_str).map_err(|e| e.to_string())?;
            let boot = boot_image_ready_for_isa(cache, host, isa);
            let framework = framework_aot_ready_for_isa(cache, root, host, isa);
            let warm_pool = warm_pool_aot_ready_for_isa(cache, root, host, isa);
            let app = app_aot_ready_for_isa(&sha, cache, root, host, isa, None);
            Ok(json!({
                "ok": true,
                "boot": boot,
                "framework": framework,
                "warm_pool": warm_pool,
                "app": app,
            }))
        }
        "dex2oat_flags" => {
            let host = Path::new(req_str(obj, "host")?);
            let root = Path::new(req_str(obj, "root")?);
            let work = Path::new(req_str(obj, "work")?);
            let boot_dir = Path::new(req_str(obj, "boot_dir")?);
            let stage_dir = Path::new(req_str(obj, "stage_dir")?);
            let isa = req_str(obj, "isa")?;
            let base_env = req_env_map(obj, "env")?;
            let env = dex2oat_env(work, host, root, "/boot.jar", Some(&base_env))
                .map_err(|e| e.to_string())?;
            let common = common_dex2oat_flags(host, isa);
            let boot = build_boot_invocation(host, &boot_dir.join(isa), isa, env.clone());
            let fw = build_framework_invocation(
                host,
                boot_dir,
                stage_dir,
                &stage_dir.join("shiraz-framework.jar"),
                &stage_dir
                    .join("oat")
                    .join(isa)
                    .join("shiraz-framework.odex"),
                isa,
                env.clone(),
            );
            let wp = build_warm_pool_invocation(
                host,
                boot_dir,
                stage_dir,
                &stage_dir.join("shiraz-warm-pool.jar"),
                &stage_dir
                    .join("oat")
                    .join(isa)
                    .join("shiraz-warm-pool.odex"),
                isa,
                env.clone(),
            );
            let app = build_app_invocation(
                host,
                boot_dir,
                stage_dir,
                &stage_dir.join("sample.apk"),
                &stage_dir.join("oat").join(isa).join("sample.odex"),
                isa,
                "speed",
                env,
            );
            Ok(json!({
                "ok": true,
                "common": common,
                "boot_cmd": boot.cmd,
                "boot_env": boot.env,
                "fw_cmd": fw.cmd,
                "wp_cmd": wp.cmd,
                "app_cmd": app.cmd,
            }))
        }
        "ensure_app_aot_mock" => {
            let apk = Path::new(req_str(obj, "apk")?);
            let sha = Sha256::parse(req_str(obj, "apk_sha256")?).map_err(|e| e.to_string())?;
            let cache = Path::new(req_str(obj, "cache")?);
            let root = Path::new(req_str(obj, "root")?);
            let host = Path::new(req_str(obj, "host")?);
            let filter = req_str(obj, "compiler_filter")?;
            let fail_filters: Vec<String> = obj
                .get("fail_filters")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let runner = ParityMockRunner {
                fail_filters,
                cmds: RefCell::new(Vec::new()),
            };
            let res = ensure_app_aot_with_runner(
                apk,
                &sha,
                Some(cache),
                root,
                host,
                filter,
                Duration::from_secs(30),
                &runner,
                None,
                false,
            )
            .map_err(|e| e.to_string())?;
            Ok(json!({
                "ok": true,
                "apk_sha256": res.apk_sha256,
                "compiled": res.compiled,
                "ready": res.ready,
                "compiler_filter": res.compiler_filter,
                "odex": res.odex.to_string_lossy(),
                "cmds": *runner.cmds.borrow(),
            }))
        }
        "collect_warm_files" => {
            let cache = Path::new(req_str(obj, "cache")?);
            let root = Path::new(req_str(obj, "root")?);
            let host = Path::new(req_str(obj, "host")?);
            let gl_dir = Path::new(req_str(obj, "gl_driver_dir")?);
            let max_bytes =
                obj.get("max_bytes")
                    .and_then(Value::as_u64)
                    .ok_or_else(|| "missing max_bytes".to_owned())? as usize;
            let software_gl = obj
                .get("software_gl")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let isa = obj.get("isa").and_then(Value::as_str);
            let files = collect_warm_files_with_config(&WarmCollectConfig {
                cache_root: cache,
                root,
                host,
                max_bytes,
                gl_driver_dir: gl_dir,
                software_gl,
                isa,
            });
            let paths: Vec<String> = files
                .into_iter()
                .map(|p| p.to_string_lossy().into_owned())
                .collect();
            Ok(json!({ "ok": true, "files": paths }))
        }
        "memory_warmer" => {
            let paths: Vec<PathBuf> = obj
                .get("paths")
                .and_then(Value::as_array)
                .ok_or_else(|| "missing paths array".to_owned())?
                .iter()
                .filter_map(|v| v.as_str().map(PathBuf::from))
                .collect();
            let warmer = MemoryWarmer::new();
            let (count, total_bytes) = warmer.warm(&paths);
            let files_after_warm = warmer.warm_files();
            let mb_after_warm = warmer.warm_ram_mb();
            warmer.release();
            let files_after_release = warmer.warm_files();
            let mb_after_release = warmer.warm_ram_mb();
            Ok(json!({
                "ok": true,
                "count": count,
                "total_bytes": total_bytes,
                "warm_files": files_after_warm,
                "warm_ram_mb": mb_after_warm,
                "released_files": files_after_release,
                "released_ram_mb": mb_after_release,
            }))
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
