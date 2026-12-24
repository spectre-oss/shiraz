// SPDX-License-Identifier: GPL-3.0-only
//! Execution subcommands: `run`, `run-session`, `serve-session`, and `app-worker`.

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use clap::Args;
use serde_json::{Map, Value};
use shiraz_apk::inspect_apk_path_with_env;
use shiraz_art::{RunActivityOptions, art_runner::run_activity};
use shiraz_platform::nix_env::ensure_nix_runtime_env;
use shiraz_platform::paths::resolve_non_strict;
use shiraz_session::app_worker::{WorkerRuntimePaths, run_app_worker};
use shiraz_session::service_worker::{run_job_worker, run_receiver_worker, run_service_worker};
use shiraz_session::{HostSession, HostSessionOptions, host_control, session_exit_status};
use shiraz_types::{LogLevel, PackageName, normalize_settings};

use crate::commands::{CliError, CliResult, current_env_map, resolve_shiraz_paths};

#[derive(Debug, Args)]
pub struct RunArgs {
    pub apk: PathBuf,
    #[arg(
        long,
        help = "Require exact enrollment and supervise activity and service processes"
    )]
    pub registry: Option<PathBuf>,
    #[arg(long, help = "Matching native-only ABI split APK")]
    pub native_split: Option<PathBuf>,
    #[arg(
        long = "resource-split",
        value_name = "APK",
        help = "Add a matching resource-only configuration APK (repeat for density, language, etc.)"
    )]
    pub resource_splits: Vec<PathBuf>,
    #[command(flatten)]
    pub options: RunOptions,
    #[arg(
        long,
        help = "Isolate the app process using the native OS sandbox (default; Linux Landlock, macOS Seatbelt, Windows Job Object)"
    )]
    pub sandbox: bool,
    #[arg(
        long,
        help = "Disable the default OS sandbox for this launch (incompatible with --no-network)"
    )]
    pub no_sandbox: bool,
}

#[derive(Debug, Args)]
pub struct RunOptions {
    #[command(flatten)]
    pub sdk: super::SdkOptions,
    #[arg(
        long,
        value_name = "DIRECTORY",
        help = "Guest system directory for ARM64 APKs on Linux x86_64 using Digitalis"
    )]
    pub digitalis_system: Option<PathBuf>,
    #[command(flatten)]
    pub google: super::play_services::GoogleOptions,
    #[arg(long, default_value_t = 360)]
    pub width: u32,
    #[arg(long, default_value_t = 640)]
    pub height: u32,
    #[arg(long)]
    pub frames: Option<u32>,
    #[arg(long, help = "PPM startup frame under build/")]
    pub snapshot: Option<PathBuf>,
    #[arg(long)]
    pub timeout: Option<i64>,
    #[arg(
        long,
        help = "first-run template under config/; Shiraz reuses the stored per-app device profile"
    )]
    pub device_profile: Option<PathBuf>,
    #[arg(
        long,
        default_value = "INFO",
        value_parser = ["VERBOSE", "DEBUG", "INFO", "WARN", "ERROR", "ASSERT", "SILENT"]
    )]
    pub log_level: String,
    #[arg(long, help = "Deny network access inside the app sandbox")]
    pub no_network: bool,
    #[arg(
        long,
        conflicts_with = "no_network",
        help = "Enable IP networking and --isolate on Linux. Host Unix sockets, media and the broker remain unavailable"
    )]
    pub allow_network: bool,
    #[arg(
        long,
        requires = "allow_network",
        value_name = "HTTPS_ORIGIN",
        help = "Check one HTTPS origin in the sandbox before launch. Requires --allow-network"
    )]
    pub network_check: Option<String>,
    #[arg(
        long,
        help = "Linux private mode. Offline unless --allow-network is given. Automatic for Instagram and X."
    )]
    pub isolate: bool,
}

#[derive(Debug, Args)]
pub struct RunSessionArgs {
    #[command(flatten)]
    pub google: super::play_services::GoogleOptions,
    #[arg(long)]
    pub registry: PathBuf,
    #[arg(long, help = "Maximum lifetime in seconds for the whole session")]
    pub timeout: Option<i64>,
    #[arg(required = true)]
    pub packages: Vec<String>,
}

#[derive(Debug, Args)]
pub struct ServeSessionArgs {
    #[command(flatten)]
    pub google: super::play_services::GoogleOptions,
    #[arg(long)]
    pub registry: PathBuf,
    #[arg(
        long,
        help = "Launcher-owned library; creates a private inbox per launch"
    )]
    pub library: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct AppWorkerArgs {
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub args: Vec<String>,
}

pub fn cmd_run(args: RunArgs) -> CliResult<i32> {
    run_inner(args, None)
}

pub(super) fn run_store(options: RunOptions, app: &shiraz_store::Installation) -> CliResult<i32> {
    let args = RunArgs {
        apk: app.apk.path.clone(),
        registry: None,
        native_split: None,
        resource_splits: Vec::new(),
        options,
        sandbox: true,
        no_sandbox: false,
    };
    run_inner(args, Some(app))
}

fn run_inner(input: RunArgs, store: Option<&shiraz_store::Installation>) -> CliResult<i32> {
    let RunArgs {
        apk,
        registry,
        native_split,
        resource_splits,
        options: args,
        sandbox,
        no_sandbox,
    } = input;
    if args.isolate && (no_sandbox || registry.is_some()) {
        return Err(CliError::Message(
            "--isolate requires a direct sandboxed launch without --registry or --no-sandbox"
                .into(),
        ));
    }
    if args.allow_network && (no_sandbox || registry.is_some()) {
        return Err(CliError::Message(
            "--allow-network requires a direct sandboxed launch".into(),
        ));
    }
    if no_sandbox && (sandbox || args.no_network) {
        return Err(CliError::Message(
            "--no-sandbox cannot be combined with --sandbox or --no-network".to_owned(),
        ));
    }
    if let Some(t) = args.timeout
        && t <= 0
    {
        return Err(CliError::Message("timeout must be positive".to_owned()));
    }

    let (root, host) = resolve_shiraz_paths();
    let mut env = current_env_map();
    args.google.apply(&mut env)?;
    ensure_nix_runtime_env(&mut env, Some(&root));

    if let Some(system) = &args.digitalis_system {
        if !cfg!(all(target_os = "linux", target_arch = "x86_64"))
            || no_sandbox
            || registry.is_some()
        {
            return Err(CliError::Message(
                "--digitalis-system requires a direct sandboxed launch on x86_64 Linux".into(),
            ));
        }
        let path = system.canonicalize()?;
        if !path.is_dir() {
            return Err(CliError::Message(
                "Expected a Digitalis guest system directory".into(),
            ));
        }
        env.insert(
            "SHIRAZ_DIGITALIS_GUEST_SYSTEM".into(),
            path.display().to_string(),
        );
    }
    let use_sandbox = !no_sandbox;
    let allow_network = !args.no_network;
    let log_level = LogLevel::parse(&args.log_level)?;
    let report = inspect_apk_path_with_env(&apk, true, &env)?;
    let sdk = args.sdk.use_sdk.unwrap_or_default();
    if !sdk.supports(report.manifest.min_sdk.as_deref()) {
        return Err(CliError::Message(format!(
            "{} requires minSdkVersion {}, selected SDK is {sdk}",
            report.manifest.package,
            report.manifest.min_sdk.as_deref().unwrap_or_default()
        )));
    }
    env.insert(shiraz_types::android::SdkLevel::ENV.into(), sdk.to_string());
    if shiraz_art::art_runner::requires_isolation(&report.manifest.package)
        && (no_sandbox || registry.is_some())
    {
        return Err(CliError::Message(
            "This app requires an isolated launch without --registry or --no-sandbox".to_owned(),
        ));
    }
    if let Some(installation) = store {
        let receipt = &installation.receipt;
        if report.apk_sha256 != receipt.sha256.as_ref()
            || report.manifest.package != receipt.package.as_str()
        {
            return Err(CliError::Message(
                "Store APK changed after verification".into(),
            ));
        }
        // Never give an unrelated GitHub project the profile of a local APK
        // merely because both declare the same Android package name.
        use sha2::{Digest, Sha256};
        let scope = Sha256::digest(serde_json::to_vec(&(
            receipt.repo.to_string().to_ascii_lowercase(),
            &receipt.signers,
        ))?);
        let mut base = super::store::data_dir()?;
        if installation.status == shiraz_store::Admission::Historical {
            base = base.join("historical").join(receipt.sha256.as_ref());
        }
        let private = base.join(format!("{scope:x}"));
        env.insert("SHIRAZ_STORE_PROFILE".into(), "1".into());
        env.insert(
            "SHIRAZ_DATA_ROOT".into(),
            private.to_string_lossy().into_owned(),
        );
    }

    if let Some(reg_dir) = registry {
        if native_split.is_some() || !resource_splits.is_empty() {
            return Err(CliError::Message(
                "Registered split APK launch is not implemented".to_owned(),
            ));
        }
        let native_mode = env
            .get("SHIRAZ_GUEST_LOADER")
            .map(String::as_str)
            .unwrap_or("0");
        if native_mode != "0" && native_mode != "1" {
            return Err(CliError::Message(
                "SHIRAZ_GUEST_LOADER must be 0 or 1".to_owned(),
            ));
        }

        let mut settings_map = Map::new();
        settings_map.insert("width".into(), Value::from(args.width));
        settings_map.insert("height".into(), Value::from(args.height));
        if let Some(frames) = args.frames {
            settings_map.insert("frames".into(), Value::from(frames));
        }
        if let Some(ref snap) = args.snapshot {
            let p = resolve_non_strict(snap)?;
            settings_map.insert(
                "snapshot".into(),
                Value::String(p.to_string_lossy().into_owned()),
            );
        }
        if let Some(ref prof) = args.device_profile {
            let p = resolve_non_strict(prof)?;
            settings_map.insert(
                "device_profile".into(),
                Value::String(p.to_string_lossy().into_owned()),
            );
        }
        if let Some(timeout) = args.timeout {
            settings_map.insert("timeout".into(), Value::from(timeout));
        }
        settings_map.insert("log_level".into(), Value::String(args.log_level));
        settings_map.insert("native_code".into(), Value::Bool(native_mode == "1"));
        settings_map.insert("sandbox".into(), Value::Bool(use_sandbox));
        settings_map.insert("allow_network".into(), Value::Bool(allow_network));

        let settings = normalize_settings(Some(&Value::Object(settings_map)))?;
        // A per-APK opt-in belongs to this launch and its own workers.
        let mut launch_env = std::collections::BTreeMap::new();
        if let Some(value) = env.remove(shiraz_play_services::POLICY_VAR) {
            launch_env.insert(shiraz_play_services::POLICY_VAR.to_owned(), value);
        }
        let session = HostSession::new(
            &reg_dir,
            HostSessionOptions {
                shiraz_root: Some(root),
                host_dir: Some(host),
                env_overlay: Some(env),
                ..HostSessionOptions::default()
            },
        )?;
        session.enter()?;
        session.start_with_env(
            &report.manifest.package,
            Some(&report.apk_sha256),
            Some(settings),
            None,
            None,
            None,
            Some(&launch_env),
        )?;
        println!("Supervised activity logs: {}", session.work_dir().display());
        let result = session.wait(args.timeout.map(|s| Duration::from_secs(s as u64)))?;
        session.close()?;
        println!("{}", serde_json::to_string_pretty(&result)?);
        return Ok(session_exit_status(&result));
    }

    let mut opts = RunActivityOptions::for_launcher(root, host, apk, report);
    opts.width = args.width;
    opts.height = args.height;
    opts.frames = args.frames;
    opts.snapshot = args.snapshot;
    opts.timeout = args.timeout.map(|s| Duration::from_secs(s as u64));
    opts.log_level = log_level;
    opts.device_profile = args.device_profile;
    opts.sandbox = use_sandbox;
    opts.allow_network = allow_network;
    opts.isolate = args.isolate;
    opts.allow_isolated_network = args.allow_network;
    opts.network_check = args.network_check;
    opts.environ = env;
    opts.native_split = native_split;
    opts.resource_splits = resource_splits;
    Ok(run_activity(&opts)?)
}

pub fn cmd_run_session(args: RunSessionArgs) -> CliResult<i32> {
    let unique: HashSet<&str> = args.packages.iter().map(String::as_str).collect();
    if args.packages.is_empty() || args.packages.len() > 16 || unique.len() != args.packages.len() {
        return Err(CliError::Message(
            "Session requires 1-16 distinct registered packages".to_owned(),
        ));
    }
    for pkg in &args.packages {
        PackageName::parse(pkg)?;
    }
    if let Some(t) = args.timeout
        && t <= 0
    {
        return Err(CliError::Message(
            "Session timeout must be positive".to_owned(),
        ));
    }

    let (root, host) = resolve_shiraz_paths();
    let mut env = current_env_map();
    args.google.apply(&mut env)?;
    ensure_nix_runtime_env(&mut env, Some(&root));

    let session = HostSession::new(
        &args.registry,
        HostSessionOptions {
            shiraz_root: Some(root),
            host_dir: Some(host),
            env_overlay: Some(env),
            ..HostSessionOptions::default()
        },
    )?;
    session.enter()?;
    for pkg in &args.packages {
        session.start(pkg, None, None, None, None, None)?;
    }
    let result = session.wait(args.timeout.map(|s| Duration::from_secs(s as u64)))?;
    session.close()?;
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(session_exit_status(&result))
}

pub fn cmd_serve_session(args: ServeSessionArgs) -> CliResult<i32> {
    let (root, host) = resolve_shiraz_paths();
    let mut env = current_env_map();
    args.google.apply(&mut env)?;
    ensure_nix_runtime_env(&mut env, Some(&root));

    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    host_control::serve(
        &args.registry,
        stdin.lock(),
        stdout.lock(),
        HostSessionOptions {
            library: args.library,
            shiraz_root: Some(root),
            host_dir: Some(host),
            env_overlay: Some(env),
            ..HostSessionOptions::default()
        },
    )?;
    Ok(0)
}

pub fn cmd_app_worker(args: AppWorkerArgs) -> CliResult<i32> {
    let (root, host) = resolve_shiraz_paths();
    let env = current_env_map();
    let mut full_args = Vec::with_capacity(1 + args.args.len());
    full_args.push("app-worker".to_owned());
    full_args.extend(args.args);
    Ok(run_app_worker(
        &full_args,
        &env,
        &WorkerRuntimePaths { root, host },
    )?)
}

pub fn cmd_service_worker(args: AppWorkerArgs) -> CliResult<i32> {
    let (root, host) = resolve_shiraz_paths();
    let env = current_env_map();
    let mut full_args = Vec::with_capacity(1 + args.args.len());
    full_args.push("service-worker".to_owned());
    full_args.extend(args.args);
    Ok(run_service_worker(
        &full_args,
        &env,
        &WorkerRuntimePaths { root, host },
    )?)
}

pub fn cmd_receiver_worker(args: AppWorkerArgs) -> CliResult<i32> {
    let (root, host) = resolve_shiraz_paths();
    let env = current_env_map();
    let mut full_args = Vec::with_capacity(1 + args.args.len());
    full_args.push("receiver-worker".to_owned());
    full_args.extend(args.args);
    Ok(run_receiver_worker(
        &full_args,
        &env,
        &WorkerRuntimePaths { root, host },
    )?)
}

pub fn cmd_job_worker(args: AppWorkerArgs) -> CliResult<i32> {
    let (root, host) = resolve_shiraz_paths();
    let env = current_env_map();
    let mut full_args = Vec::with_capacity(1 + args.args.len());
    full_args.push("job-worker".to_owned());
    full_args.extend(args.args);
    Ok(run_job_worker(
        &full_args,
        &env,
        &WorkerRuntimePaths { root, host },
    )?)
}
