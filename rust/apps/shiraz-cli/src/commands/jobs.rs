// SPDX-License-Identifier: GPL-3.0-only
//! Background job host (`serve-jobs`), restart supervisor (`supervise-jobs`), and
//! systemd user unit rendering (`job-service-unit`).

use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::os::unix::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use clap::Args;
use serde_json::json;
use shiraz_broker::{BrokerOptions, ServiceBroker};
use shiraz_platform::lock::{AdvisoryLock, LockMode};
use shiraz_platform::nix_env::ensure_nix_runtime_env;
use shiraz_registry::PackageRegistry;
use shiraz_session::RustWorkerSpawner;

use crate::commands::{CliError, CliResult, current_env_map, resolve_shiraz_paths};

#[derive(Debug, Args)]
pub struct ServeJobsArgs {
    #[arg(long)]
    pub registry: PathBuf,
    #[arg(long, hide = true)]
    pub parent_pid: Option<i64>,
}

#[derive(Debug, Args)]
pub struct SuperviseJobsArgs {
    #[arg(long)]
    pub registry: PathBuf,
}

#[derive(Debug, Args)]
pub struct JobServiceUnitArgs {
    #[arg(long)]
    pub registry: PathBuf,
    #[arg(
        long,
        required_unless_present = "rust_bin",
        help = "Absolute interpreter path on the target Linux host"
    )]
    pub python: Option<PathBuf>,
    #[arg(long, help = "Absolute source checkout on the target Linux host")]
    pub checkout: Option<PathBuf>,
    #[arg(
        long,
        help = "Emit a native Rust unit using this shiraz-cli binary instead of Python"
    )]
    pub rust_bin: Option<PathBuf>,
}

static JOB_STOP_REQUESTED: OnceLock<AtomicBool> = OnceLock::new();

fn stop_flag() -> &'static AtomicBool {
    JOB_STOP_REQUESTED.get_or_init(|| AtomicBool::new(false))
}

extern "C" fn handle_job_signal(_signum: libc::c_int) {
    stop_flag().store(true, Ordering::Release);
}

struct SignalHandlerGuard {
    prev_term: libc::sighandler_t,
    prev_int: libc::sighandler_t,
}

impl SignalHandlerGuard {
    fn install() -> Self {
        stop_flag().store(false, Ordering::Release);
        // SAFETY: `handle_job_signal` is async-signal-safe (single atomic store).
        unsafe {
            let prev_term = libc::signal(
                libc::SIGTERM,
                handle_job_signal as *const () as libc::sighandler_t,
            );
            let prev_int = libc::signal(
                libc::SIGINT,
                handle_job_signal as *const () as libc::sighandler_t,
            );
            Self {
                prev_term,
                prev_int,
            }
        }
    }
}

impl Drop for SignalHandlerGuard {
    fn drop(&mut self) {
        // SAFETY: Restores the previous OS signal dispositions saved in `install()`.
        unsafe {
            libc::signal(libc::SIGTERM, self.prev_term);
            libc::signal(libc::SIGINT, self.prev_int);
        }
    }
}

fn acquire_job_lock(registry_dir: &Path, supervisor: bool) -> CliResult<AdvisoryLock> {
    let name = if supervisor {
        "job-supervisor.lock"
    } else {
        "job-host.lock"
    };
    let lock_path = registry_dir.join(name);
    let lock = AdvisoryLock::acquire(&lock_path, LockMode::Exclusive, false).map_err(|err| {
        if matches!(err, shiraz_platform::PlatformError::LockBusy(_)) {
            CliError::Message(
                if supervisor {
                    "Job supervisor already running for this registry"
                } else {
                    "Job host already running for this registry"
                }
                .to_owned(),
            )
        } else {
            CliError::Platform(err)
        }
    })?;
    let meta = std::fs::symlink_metadata(&lock_path)?;
    let uid = rustix::process::getuid().as_raw();
    if !meta.file_type().is_file()
        || (meta.mode() & 0o077) != 0
        || meta.uid() != uid
        || meta.nlink() != 1
    {
        return Err(CliError::Message("Unsafe job host lock".to_owned()));
    }
    Ok(lock)
}

pub fn validate_unit_path(path: &Path) -> CliResult<String> {
    let value = path.to_string_lossy().into_owned();
    let has_parent = path.components().any(|c| matches!(c, Component::ParentDir));
    if !value.starts_with('/')
        || has_parent
        || value.chars().any(|c| (c as u32) < 32 || (c as u32) == 127)
    {
        return Err(CliError::Message(
            "Service paths must be absolute without control characters or parent traversal"
                .to_owned(),
        ));
    }
    Ok(value)
}

fn quote_systemd(value: &str) -> String {
    let escaped = value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!("\"{escaped}\"")
}

pub fn render_job_service_unit(
    checkout: &Path,
    interpreter: &Path,
    registry: &Path,
) -> CliResult<String> {
    let checkout_s = validate_unit_path(checkout)?;
    let interpreter_s = validate_unit_path(interpreter)?;
    let registry_s = validate_unit_path(registry)?;
    if checkout_s.contains(':') {
        return Err(CliError::Message(
            "Checkout path cannot contain the PYTHONPATH separator".to_owned(),
        ));
    }
    let source = Path::new(&checkout_s)
        .join("src")
        .to_string_lossy()
        .into_owned();

    let lines = [
        "# Generated by Shiraz; review paths on the target Linux host before installation."
            .to_owned(),
        "[Unit]".to_owned(),
        "Description=Shiraz background job host".to_owned(),
        "StartLimitIntervalSec=60".to_owned(),
        "StartLimitBurst=10".to_owned(),
        String::new(),
        "[Service]".to_owned(),
        "Type=exec".to_owned(),
        format!(
            "Environment={}",
            quote_systemd(&format!("PYTHONPATH={source}"))
        ),
        format!(
            "ExecStart=:{} -m shiraz serve-jobs --registry {}",
            quote_systemd(&interpreter_s),
            quote_systemd(&registry_s)
        ),
        "Restart=on-failure".to_owned(),
        "RestartSec=2".to_owned(),
        "TimeoutStopSec=30".to_owned(),
        "KillMode=mixed".to_owned(),
        "UMask=0077".to_owned(),
        "StandardInput=null".to_owned(),
        "StandardOutput=journal".to_owned(),
        "StandardError=journal".to_owned(),
        String::new(),
        "[Install]".to_owned(),
        "WantedBy=default.target".to_owned(),
        String::new(),
    ];
    Ok(lines.join("\n"))
}

pub fn render_rust_job_service_unit(rust_bin: &Path, registry: &Path) -> CliResult<String> {
    let bin_s = validate_unit_path(rust_bin)?;
    let registry_s = validate_unit_path(registry)?;
    let lines = [
        "# Generated by Shiraz; review paths on the target Linux host before installation."
            .to_owned(),
        "[Unit]".to_owned(),
        "Description=Shiraz background job host (Rust)".to_owned(),
        "StartLimitIntervalSec=60".to_owned(),
        "StartLimitBurst=10".to_owned(),
        String::new(),
        "[Service]".to_owned(),
        "Type=exec".to_owned(),
        format!(
            "ExecStart=:{} serve-jobs --registry {}",
            quote_systemd(&bin_s),
            quote_systemd(&registry_s)
        ),
        "Restart=on-failure".to_owned(),
        "RestartSec=2".to_owned(),
        "TimeoutStopSec=30".to_owned(),
        "KillMode=mixed".to_owned(),
        "UMask=0077".to_owned(),
        "StandardInput=null".to_owned(),
        "StandardOutput=journal".to_owned(),
        "StandardError=journal".to_owned(),
        String::new(),
        "[Install]".to_owned(),
        "WantedBy=default.target".to_owned(),
        String::new(),
    ];
    Ok(lines.join("\n"))
}

pub fn cmd_job_service_unit(args: JobServiceUnitArgs) -> CliResult<i32> {
    let unit = if let Some(ref rust_bin) = args.rust_bin {
        render_rust_job_service_unit(rust_bin, &args.registry)?
    } else {
        let (root, _) = resolve_shiraz_paths();
        let checkout = args.checkout.unwrap_or(root);
        let python = args
            .python
            .as_deref()
            .ok_or_else(|| CliError::Message("--python or --rust-bin is required".to_owned()))?;
        render_job_service_unit(&checkout, python, &args.registry)?
    };
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(unit.as_bytes())?;
    stdout.flush()?;
    Ok(0)
}

pub fn cmd_serve_jobs(args: ServeJobsArgs) -> CliResult<i32> {
    if let Some(ppid) = args.parent_pid
        && ppid <= 1
    {
        return Err(CliError::Message("Invalid job supervisor PID".to_owned()));
    }

    let reg = PackageRegistry::open(&args.registry)?;
    let _lock = acquire_job_lock(reg.root(), false)?;
    let _sig_guard = SignalHandlerGuard::install();

    let (root, _host) = resolve_shiraz_paths();
    let mut env = current_env_map();
    shiraz_play_services::Policy::resolve(&env, None)?.apply(&mut env);
    ensure_nix_runtime_env(&mut env, Some(&root));
    let spawner = Arc::new(RustWorkerSpawner::new(
        Some(root),
        env,
        reg.root().join("workers"),
    ));

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let broker = ServiceBroker::with_options(
        reg,
        rt.handle().clone(),
        BrokerOptions {
            spawner: Some(spawner),
            ..BrokerOptions::default()
        },
    );
    let scheduler = rt.block_on(broker.start_job_scheduler())?;

    {
        let mut out = std::io::stdout().lock();
        let ready = json!({
            "event": "ready",
            "service": "jobs",
            "pid": std::process::id(),
        });
        writeln!(out, "{ready}")?;
        out.flush()?;
    }

    let mut scheduler_died = false;
    while !stop_flag().load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(500));
        if stop_flag().load(Ordering::Acquire) {
            break;
        }
        if let Some(expected_ppid) = args.parent_pid {
            let current_ppid = i64::from(
                rustix::process::getppid()
                    .map(|p| p.as_raw_pid())
                    .unwrap_or(0),
            );
            if current_ppid != expected_ppid {
                break;
            }
        }
        if scheduler.is_stopped() {
            scheduler_died = true;
            break;
        }
    }

    let _ = rt.block_on(broker.close());
    if scheduler_died {
        return Err(CliError::Message(
            "Job scheduler stopped unexpectedly".to_owned(),
        ));
    }

    let mut out = std::io::stdout().lock();
    let stopped = json!({
        "event": "stopped",
        "service": "jobs",
    });
    writeln!(out, "{stopped}")?;
    out.flush()?;
    Ok(0)
}

pub fn restart_delay_secs(failures: u32) -> u64 {
    let shift = failures.saturating_sub(1).min(5);
    (1u64 << shift).min(30)
}

fn terminate_child_gracefully(child: &mut Child) {
    if let Ok(None) = child.try_wait() {
        let pid_raw = child.id() as libc::pid_t;
        // SAFETY: Sending SIGTERM to valid live child PID.
        unsafe {
            libc::kill(pid_raw, libc::SIGTERM);
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

pub fn cmd_supervise_jobs(args: SuperviseJobsArgs) -> CliResult<i32> {
    let reg = PackageRegistry::open(&args.registry)?;
    let _lock = acquire_job_lock(reg.root(), true)?;
    let _sig_guard = SignalHandlerGuard::install();

    let exe = std::env::current_exe()?;
    let canon_reg = std::fs::canonicalize(reg.root()).unwrap_or_else(|_| reg.root().to_path_buf());
    let mut failures = 0u32;

    while !stop_flag().load(Ordering::Acquire) {
        let started = Instant::now();
        let mut cmd = Command::new(&exe);
        cmd.arg("serve-jobs")
            .arg("--registry")
            .arg(&canon_reg)
            .arg("--parent-pid")
            .arg(std::process::id().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit());
        // SAFETY: `setsid()` is async-signal-safe and starts the child in a new session.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn()?;

        let mut child_exit: Option<i32> = None;
        while !stop_flag().load(Ordering::Acquire) {
            if let Some(status) = child.try_wait()? {
                child_exit = Some(status.code().unwrap_or(1));
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }

        if stop_flag().load(Ordering::Acquire) {
            terminate_child_gracefully(&mut child);
            break;
        }

        failures = if started.elapsed() >= Duration::from_secs(60) {
            1
        } else {
            failures + 1
        };
        let delay = restart_delay_secs(failures);
        {
            let mut out = std::io::stdout().lock();
            let ev = json!({
                "event": "restart",
                "service": "jobs",
                "exit_status": child_exit.unwrap_or(1),
                "delay_seconds": delay,
            });
            writeln!(out, "{ev}")?;
            out.flush()?;
        }

        let wait_deadline = Instant::now() + Duration::from_secs(delay);
        while Instant::now() < wait_deadline && !stop_flag().load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    Ok(0)
}
