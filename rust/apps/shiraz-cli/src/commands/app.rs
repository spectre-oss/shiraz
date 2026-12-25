// SPDX-License-Identifier: GPL-3.0-only
//! App lifecycle subcommands: `install-app`, `uninstall-app`, `launch-app`, and `list-apps`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use clap::Args;
use serde_json::{Map, Value, json};
use shiraz_aot::{aot_cache_root, app_aot_ready, ensure_app_aot, framework_aot_ready};
use shiraz_apk::{inspect_apk_path, resolve_label};
use shiraz_desktop::{
    ensure_mime_apk_handler, extract_launcher_icon_png, remove_desktop_entry, write_desktop_entry,
};
use shiraz_platform::lock::{AdvisoryLock, LockMode, atomic_write_file, ensure_private_dir};
use shiraz_platform::nix_env::ensure_nix_runtime_env;
use shiraz_platform::paths::{
    default_registry_dir, resolve_non_strict, xdg_cache_home, xdg_data_home,
};
use shiraz_registry::{ApkSignerVerifier, EnrollOptions, PackageRegistry};
use shiraz_types::Sha256;

use crate::commands::daemon::ctl_request;
use crate::commands::{
    CliError, CliResult, current_env_map, print_pretty_sorted_json, resolve_shiraz_paths,
};
use crate::multicall::fast_control_socket_path;

#[derive(Debug, Args)]
pub struct InstallAppArgs {
    #[command(flatten)]
    pub sdk: super::SdkOptions,
    pub apk: PathBuf,
    #[arg(long)]
    pub registry: Option<PathBuf>,
    #[arg(long, help = "Skip AOT compilation during install")]
    pub no_aot: bool,
    #[arg(long, help = "Reject APKs lacking a native ABI matching this host")]
    pub strict_abi: bool,
}

#[derive(Debug, Args)]
pub struct UninstallAppArgs {
    pub package: String,
    #[arg(long)]
    pub registry: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct LaunchAppArgs {
    #[command(flatten)]
    pub sdk: super::SdkOptions,
    pub package: String,
    #[command(flatten)]
    pub google: super::play_services::GoogleOptions,
    #[arg(long)]
    pub width: Option<i64>,
    #[arg(long)]
    pub height: Option<i64>,
    #[arg(long)]
    pub frames: Option<i64>,
    #[arg(long)]
    pub snapshot: Option<PathBuf>,
    #[arg(long)]
    pub timeout: Option<i64>,
    #[arg(long, help = "Disable the default OS sandbox for this launch")]
    pub no_sandbox: bool,
    #[arg(
        long,
        help = "Force guest native code loader on (1/true) or off (0/false)"
    )]
    pub native_code: Option<String>,
}

#[derive(Debug, Args)]
pub struct ListAppsArgs {
    #[arg(long)]
    pub registry: Option<PathBuf>,
}

pub fn cmd_install_app(args: InstallAppArgs) -> CliResult<i32> {
    let (root, host) = resolve_shiraz_paths();
    let mut env = current_env_map();
    ensure_nix_runtime_env(&mut env, Some(&root));

    let apk = std::fs::canonicalize(&args.apk).unwrap_or_else(|_| args.apk.clone());
    if !apk.is_file() {
        return Err(CliError::Message(format!(
            "APK not found: {}",
            apk.display()
        )));
    }
    let reg_dir = match args.registry {
        Some(p) => p,
        None => default_registry_dir(&env)?,
    };
    let strict_abi = args.strict_abi
        || env
            .get("SHIRAZ_STRICT_ABI")
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    let registry = PackageRegistry::open(&reg_dir)?;
    let enrolled = registry.enroll_for_profile(
        &apk,
        &ApkSignerVerifier,
        EnrollOptions::default(),
        strict_abi,
        args.sdk.use_sdk.unwrap_or_default(),
    )?;
    let enrolled_apk = registry.launch_apk(&enrolled.package, &enrolled.apk_sha256)?;
    let report = inspect_apk_path(&enrolled_apk, true)?;
    if !report.host_native_candidate {
        eprintln!(
            "warning: {} native ABIs ({}) do not include the host native ABI; cross-arch execution requires the target device or a native bridge",
            enrolled.package,
            report.native_abis.join(", ")
        );
    }
    let manifest = &report.manifest;
    let version_name = manifest
        .version_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(manifest.version_code.as_deref().filter(|s| !s.is_empty()))
        .unwrap_or("Android")
        .to_owned();
    let label = resolve_label(&enrolled_apk)
        .ok()
        .or_else(|| manifest.application_label.clone())
        .filter(|s| !s.is_empty() && !s.starts_with('@'))
        .unwrap_or_else(|| enrolled.package.clone());

    let icon_dest = xdg_data_home(&env)?
        .join("icons")
        .join("hicolor")
        .join("256x256")
        .join("apps")
        .join(format!("{}.Shiraz.png", enrolled.package));
    extract_launcher_icon_png(&enrolled_apk, &icon_dest, &label)?;

    let mut aot_ok = false;
    let mut aot_error: Option<String> = None;
    if !args.no_aot {
        let cache = aot_cache_root(Some(&env))?;
        match Sha256::parse(&enrolled.apk_sha256) {
            Ok(_) if let Err(err) = shiraz_art::prepare_aot_sdk(&cache, &root) => {
                aot_error = Some(err.to_string());
            }
            Ok(sha) => {
                match ensure_app_aot(
                    &enrolled_apk,
                    &sha,
                    Some(&cache),
                    &root,
                    &host,
                    "speed-profile",
                    Duration::from_secs(300),
                ) {
                    Ok(_) => aot_ok = true,
                    Err(err) => aot_error = Some(err.to_string()),
                }
            }
            Err(err) => aot_error = Some(err.to_string()),
        }
    }

    if let Some(ref err_msg) = aot_error {
        eprintln!(
            "warning: AOT compilation skipped for {}: {err_msg}",
            enrolled.package
        );
    }

    let desktop_path =
        write_desktop_entry(&enrolled.package, &label, Some(&version_name), aot_ok, &env)?;
    ensure_mime_apk_handler(&env)?;

    if fast_control_socket_path().exists() {
        let _ = ctl_request(&json!({ "cmd": "refresh" }), Duration::from_secs(2));
    }

    let desktop_id = desktop_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| format!("{}.Shiraz.desktop", enrolled.package));

    print_pretty_sorted_json(json!({
        "package": enrolled.package,
        "label": label,
        "version": version_name,
        "apk_sha256": enrolled.apk_sha256,
        "uid": enrolled.uid,
        "native_abis": report.native_abis,
        "host_native_candidate": report.host_native_candidate,
        "desktop_id": desktop_id,
        "desktop_file": desktop_path.to_string_lossy(),
        "icon_file": icon_dest.to_string_lossy(),
        "aot_compiled": aot_ok,
        "aot_error": aot_error,
    }))?;
    Ok(0)
}

pub fn cmd_uninstall_app(args: UninstallAppArgs) -> CliResult<i32> {
    let env = current_env_map();
    if fast_control_socket_path().exists() {
        let _ = ctl_request(
            &json!({ "cmd": "stop", "package": args.package }),
            Duration::from_secs(3),
        );
    }

    let removed_paths = remove_desktop_entry(&args.package, &env)?;
    let removed: Vec<String> = removed_paths
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();

    let reg_dir = match args.registry {
        Some(p) => p,
        None => default_registry_dir(&env)?,
    };
    let mut retired = false;
    let db_path = reg_dir.join("registry.sqlite");
    if std::fs::symlink_metadata(&db_path).is_ok() {
        let reg = PackageRegistry::open(&reg_dir)?;
        match reg.identity(&args.package) {
            Ok(ident) => {
                retired = reg.retire(&args.package, &ident.sha256, i64::from(ident.uid))?;
            }
            Err(shiraz_registry::RegistryError::Permission(_)) => {
                retired = false;
            }
            Err(err) => return Err(err.into()),
        }
    }

    if fast_control_socket_path().exists() {
        let _ = ctl_request(&json!({ "cmd": "refresh" }), Duration::from_secs(2));
    }

    print_pretty_sorted_json(json!({
        "package": args.package,
        "retired": retired,
        "removed": removed,
    }))?;
    Ok(0)
}

fn find_daemon_executable() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Ok(canon) = std::fs::canonicalize(&exe)
            && let Some(dir) = canon.parent()
        {
            let sib = dir.join("shiraz-daemon");
            if sib.is_file() {
                return sib;
            }
        }
        if let Some(dir) = exe.parent() {
            let sib = dir.join("shiraz-daemon");
            if sib.is_file() {
                return sib;
            }
        }
    }
    PathBuf::from("shiraz-daemon")
}

fn ensure_daemon_running(root: &Path, env: &BTreeMap<String, String>) -> CliResult<()> {
    let sock_path = fast_control_socket_path();
    if sock_path.exists()
        && let Ok(resp) = ctl_request(&json!({ "cmd": "status" }), Duration::from_millis(1500))
        && resp.get("ok").and_then(Value::as_bool) == Some(true)
    {
        return Ok(());
    }

    if let Some(parent) = sock_path.parent() {
        ensure_private_dir(parent)?;
    }
    let launch_lock_path = sock_path.with_file_name("control.sock.launch.lock");
    let _launch_lock = AdvisoryLock::acquire(&launch_lock_path, LockMode::Exclusive, true)?;

    if sock_path.exists()
        && let Ok(resp) = ctl_request(&json!({ "cmd": "status" }), Duration::from_millis(1500))
        && resp.get("ok").and_then(Value::as_bool) == Some(true)
    {
        return Ok(());
    }

    let mut spawn_env = env.clone();
    ensure_nix_runtime_env(&mut spawn_env, Some(root));
    spawn_env.insert(
        "SHIRAZ_HOME".to_owned(),
        root.to_string_lossy().into_owned(),
    );

    let daemon_bin = find_daemon_executable();
    let mut cmd = Command::new(&daemon_bin);
    cmd.current_dir(root)
        .env_clear()
        .envs(&spawn_env)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: `setsid()` is async-signal-safe and detaches the daemon into its own session.
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let _child = cmd.spawn().map_err(|err| {
        CliError::Message(format!(
            "Could not start Shiraz daemon ({}): {err}",
            daemon_bin.display()
        ))
    })?;

    let deadline = Instant::now() + Duration::from_secs(8);
    while Instant::now() < deadline {
        if sock_path.exists()
            && let Ok(resp) = ctl_request(&json!({ "cmd": "status" }), Duration::from_secs(1))
            && resp.get("ok").and_then(Value::as_bool) == Some(true)
        {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(CliError::Message(
        "Could not start Shiraz daemon".to_owned(),
    ))
}

pub fn cmd_launch_app(args: LaunchAppArgs) -> CliResult<i32> {
    let (root, _) = resolve_shiraz_paths();
    let mut env = current_env_map();
    ensure_nix_runtime_env(&mut env, Some(&root));
    ensure_daemon_running(&root, &env)?;

    let mut payload = Map::new();
    payload.insert("cmd".into(), Value::String("launch".to_owned()));
    payload.insert("package".into(), Value::String(args.package));
    if let Some(sdk) = args.sdk.use_sdk {
        payload.insert("use_sdk".into(), Value::from(sdk.level()));
    }
    if let Some(choice) = args.google.choice() {
        payload.insert("enable_google_services".into(), Value::Bool(choice));
    }
    if let Some(w) = args.width {
        payload.insert("width".into(), Value::from(w));
    }
    if let Some(h) = args.height {
        payload.insert("height".into(), Value::from(h));
    }
    if let Some(f) = args.frames {
        payload.insert("frames".into(), Value::from(f));
    }
    if let Some(ref snap) = args.snapshot {
        let resolved = resolve_non_strict(snap)?;
        payload.insert(
            "snapshot".into(),
            Value::String(resolved.to_string_lossy().into_owned()),
        );
    }
    if let Some(t) = args.timeout {
        payload.insert("timeout".into(), Value::from(t));
    }
    if args.no_sandbox {
        payload.insert("sandbox".into(), Value::Bool(false));
    }
    if let Some(ref nc) = args.native_code {
        let enabled = match nc.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" => true,
            "0" | "false" | "no" | "off" => false,
            _ => {
                return Err(CliError::Message(
                    "--native-code must be 0/1 or true/false".to_owned(),
                ));
            }
        };
        payload.insert("native_code".into(), Value::Bool(enabled));
    }

    let resp = ctl_request(&Value::Object(payload), Duration::from_secs(30))?;
    if resp.get("ok").and_then(Value::as_bool) != Some(true) {
        let err = resp
            .get("error")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("Launch failed");
        return Err(CliError::Message(err.to_owned()));
    }
    print_pretty_sorted_json(resp)?;
    Ok(0)
}

fn load_label_cache(env: &BTreeMap<String, String>) -> HashMap<(String, String), String> {
    let mut map = HashMap::new();
    let Ok(cache_home) = xdg_cache_home(env) else {
        return map;
    };
    let path = cache_home.join("shiraz").join("labels.json");
    let Ok(meta) = std::fs::symlink_metadata(&path) else {
        return map;
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return map;
    }
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return map;
    };
    let Ok(Value::Object(obj)) = serde_json::from_str(&raw) else {
        return map;
    };
    for (k, v) in obj {
        if let Some((pkg, sha)) = k.split_once(':')
            && let Some(lbl) = v.as_str()
        {
            map.insert((pkg.to_owned(), sha.to_owned()), lbl.to_owned());
        }
    }
    map
}

fn save_label_cache(env: &BTreeMap<String, String>, cache: &HashMap<(String, String), String>) {
    let Ok(cache_home) = xdg_cache_home(env) else {
        return;
    };
    let path = cache_home.join("shiraz").join("labels.json");
    if let Some(parent) = path.parent()
        && ensure_private_dir(parent).is_err()
    {
        return;
    }
    let mut sorted = BTreeMap::new();
    for ((pkg, sha), lbl) in cache {
        sorted.insert(format!("{pkg}:{sha}"), lbl.clone());
    }
    if let Ok(mut text) = serde_json::to_string(&sorted) {
        text.push('\n');
        let _ = atomic_write_file(&path, text.as_bytes(), 0o600, false);
    }
}

pub fn cmd_list_apps(args: ListAppsArgs) -> CliResult<i32> {
    let env = current_env_map();
    let reg_dir = match args.registry {
        Some(p) => p,
        None => default_registry_dir(&env)?,
    };

    if !reg_dir.join("registry.sqlite").is_file() {
        println!("[]");
        return Ok(0);
    }

    let (root, host) = resolve_shiraz_paths();
    let aot_root = aot_cache_root(Some(&env))?;
    let fw_ready = framework_aot_ready(Some(&aot_root), &root, &host);
    let reg = PackageRegistry::open(&reg_dir)?;
    let rows = reg.list_packages_host()?;
    let mut label_cache = load_label_cache(&env);
    let mut cache_dirty = false;
    let running: HashSet<String> = HashSet::new();
    let mut out = Vec::new();

    for row in rows {
        let has_launchers = row
            .manifest
            .get("launcher_activities")
            .and_then(|v| v.as_array())
            .is_some_and(|arr| !arr.is_empty());
        if !has_launchers {
            continue;
        }
        let version_name = row
            .manifest
            .get("version_name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                row.manifest.get("version_code").and_then(|v| match v {
                    Value::String(s) if !s.is_empty() => Some(s.clone()),
                    Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
            })
            .unwrap_or_else(|| "Android".to_owned());

        let raw_label = row
            .manifest
            .get("application_label")
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        let label = match raw_label {
            Some(l) if !l.is_empty() && !l.starts_with('@') => l,
            _ => {
                if let Some(cached) =
                    label_cache.get(&(row.package.clone(), row.apk_sha256.clone()))
                {
                    cached.clone()
                } else {
                    let resolved = reg
                        .launch_apk(&row.package, &row.apk_sha256)
                        .ok()
                        .and_then(|apk| resolve_label(&apk).ok())
                        .filter(|s| !s.is_empty() && !s.starts_with('@'))
                        .unwrap_or_else(|| row.package.clone());
                    label_cache.insert(
                        (row.package.clone(), row.apk_sha256.clone()),
                        resolved.clone(),
                    );
                    cache_dirty = true;
                    resolved
                }
            }
        };

        let aot_compiled = Sha256::parse(&row.apk_sha256)
            .is_ok_and(|sha| app_aot_ready(&sha, Some(&aot_root), &root, &host, Some(fw_ready)));

        out.push(json!({
            "package": row.package,
            "label": label,
            "desktop_id": format!("{}.Shiraz.desktop", row.package),
            "version": version_name,
            "apk_sha256": row.apk_sha256,
            "aot_compiled": aot_compiled,
            "running": running.contains(&row.package),
        }));
    }

    if cache_dirty {
        save_label_cache(&env, &label_cache);
    }

    out.sort_by(|a, b| {
        let la = a
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        let lb = b
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_lowercase();
        la.cmp(&lb).then_with(|| {
            let pa = a.get("package").and_then(Value::as_str).unwrap_or("");
            let pb = b.get("package").and_then(Value::as_str).unwrap_or("");
            pa.cmp(pb)
        })
    });

    print_pretty_sorted_json(Value::Array(out))?;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    use super::*;

    #[derive(Parser)]
    struct TestCli {
        #[command(flatten)]
        args: InstallAppArgs,
    }

    #[test]
    fn install_app_args_supports_strict_abi_flag() {
        let parsed =
            TestCli::try_parse_from(["install-app", "/tmp/a.apk", "--no-aot", "--strict-abi"])
                .expect("parse --strict-abi");
        assert!(parsed.args.no_aot);
        assert!(parsed.args.strict_abi);

        let default_parsed =
            TestCli::try_parse_from(["install-app", "/tmp/a.apk"]).expect("parse default");
        assert!(!default_parsed.args.strict_abi);
    }
}
