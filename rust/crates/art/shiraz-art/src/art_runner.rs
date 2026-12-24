// SPDX-License-Identifier: GPL-3.0-only
//! Activity, service, receiver, and job ART execution runners, live log forwarding,
//! sandboxed `RLIMIT_NPROC` headroom, and post-run diagnostics (`src/shiraz/runtime.py`).

use std::collections::{BTreeMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_aot::art_isa_for_machine;
use shiraz_apk::{ApkReport, application_metadata_for_apk, inspect_apk_path_with_env};
use shiraz_platform::abi::{Abi, current_machine, native_abi};
use shiraz_platform::lock::atomic_write_file;
use shiraz_sandbox::{PrepareOptions, prepare_sandbox_launch};
use shiraz_types::{HostOs, LogLevel, PackageName, SandboxPolicy, is_valid_java_name};
use shiraz_wire::properties::properties_text;

use crate::art_command::{
    LaunchCommandSpec, SENSITIVE_HOST_ENV, activity_process_name, art_execution_options,
    create_app_data, explicit_activity, format_sha256_str, launch_command_with_boot, local_path,
    manifest_bool, runtime_inputs, staged_aot_substitution, validate_common_launch_bounds,
};
use crate::darwin::{
    DARWIN_GLES, DARWIN_LIBRARIES, darwin_fontconfig_failure, darwin_guest_bridge,
};
use crate::diagnostics::{
    LaunchEvidence, SandboxEvidence, missing_framework_class, missing_framework_method,
};
use crate::error::{ArtError, Result};
use crate::native_payload::extract_native;
use crate::profile::{
    read_version, selected_device_profile_for_abi, validate_device_profile_for_abi,
};
use crate::session_locks::package_session;

fn push_canon_if_uncovered(paths: &mut Vec<String>, candidate: &Path) {
    if let Ok(canon) = std::fs::canonicalize(candidate) {
        let covered = paths
            .iter()
            .any(|existing| canon.starts_with(Path::new(existing)));
        if !covered {
            paths.push(canon.to_string_lossy().into_owned());
        }
    }
}

/// Appends canonicalized read-only targets for symlinked runtime assets under `root`
/// (e.g. staged `context`, `.local`, `build/framework-res`, `build/*.so*`, `build/*.jar`)
/// that resolve outside the canonicalized `root` so Landlock permits opening them.
pub fn extend_external_symlink_ro_paths(
    ro_paths: &mut Vec<String>,
    root: &Path,
    required: &[PathBuf],
    legacy_http: &Path,
) {
    for sub in ["context", ".local", "build/framework-res"] {
        push_canon_if_uncovered(ro_paths, &root.join(sub));
    }
    for req in required {
        push_canon_if_uncovered(ro_paths, req);
    }
    push_canon_if_uncovered(ro_paths, legacy_http);
    if let Ok(entries) = std::fs::read_dir(root.join("build")) {
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if (name_str.contains(".so") || name_str.ends_with(".jar"))
                && std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink())
            {
                push_canon_if_uncovered(ro_paths, &path);
            }
        }
    }
}

/// Appends existing Linux device paths (`/dev/null`, `/dev/zero`, `/dev/dri`) that
/// require `O_RDWR` / `O_WRONLY` access (e.g. Mesa/EGL GPU render nodes and stdio sinks)
/// when `/dev` is otherwise mounted read-only in Landlock.
pub fn extend_linux_device_rw_paths(extra_rw: &mut Vec<String>) {
    for dev in ["/dev/null", "/dev/zero", "/dev/dri"] {
        if Path::new(dev).exists() {
            extra_rw.push(dev.to_owned());
        }
    }
}

/// Computes `SandboxPolicy::memory_limit_mb` for live ART launches (`RLIMIT_AS`).
///
/// Linux `RLIMIT_AS` caps total virtual address space (`VmSize`), not physical RSS.
/// On 64-bit hosts, ART `-Xmx512m`, JIT code caches, thread stacks, APK/DEX `mmap`s,
/// Mesa/Skia GPU reservations, 152 MiB `libxul.so`, and SpiderMonkey Wasm 4–6 GiB
/// guard-page reservations routinely exceed 8 GiB `VmSize`.
/// `SandboxPolicy::default().memory_limit_mb` stays `2048` in `shiraz-types`/`shiraz-sandbox`
/// for policy parity, while live ART launches honor `SHIRAZ_SANDBOX_MEMORY_MB` or default
/// to `32768` MiB (32 GiB `RLIMIT_AS`, clamped to any finite hard `RLIMIT_AS` limit).
pub fn art_sandbox_memory_limit_mb(environ: &BTreeMap<String, String>) -> u64 {
    launch_address_space_mb(environ, false)
}

fn launch_address_space_mb(environ: &BTreeMap<String, String>, digitalis: bool) -> u64 {
    if let Some(raw) = environ.get("SHIRAZ_SANDBOX_MEMORY_MB")
        && let Ok(val) = raw.trim().parse::<u64>()
        && val > 0
        && val.checked_mul(1024 * 1024).is_some()
    {
        return val;
    }

    // Digitalis InitLargeMmap temporarily maps 16 GiB plus a 32 GiB gap
    // with MAP_NORESERVE. RLIMIT_AS counts this whole virtual reservation.
    let desired_mb: u64 = 32_768 + if digitalis { 48 * 1024 } else { 0 };
    #[cfg(target_os = "linux")]
    {
        let rlim = rustix::process::getrlimit(rustix::process::Resource::As);
        if let Some(hard) = rlim.maximum
            && hard > 0
        {
            let hard_mb = (hard / (1024 * 1024)).max(1);
            return desired_mb.min(hard_mb);
        }
    }
    desired_mb
}

/// Computes `SandboxPolicy::max_processes` for live ART launches on Linux (`M3` `RLIMIT_NPROC` note).
///
/// Linux `RLIMIT_NPROC` is UID-wide; if the active UID already has >32 threads (normal under Wisp
/// or desktop sessions), `rlimit_nproc = 32` fails `dalvikvm` thread creation with `EAGAIN`.
/// `SandboxPolicy::default().max_processes` stays `32` in `shiraz-types`/`shiraz-sandbox` for
/// policy parity, while live ART launches honor `SHIRAZ_SANDBOX_MAX_PROCESSES` or compute
/// `(uid_threads + 256).max(512)` clamped to the hard `RLIMIT_NPROC` limit.
pub fn art_sandbox_max_processes(environ: &BTreeMap<String, String>) -> u32 {
    if let Some(raw) = environ.get("SHIRAZ_SANDBOX_MAX_PROCESSES")
        && let Ok(val) = raw.trim().parse::<u32>()
        && val > 0
    {
        return val;
    }

    #[cfg(target_os = "linux")]
    {
        let uid = rustix::process::getuid().as_raw();
        let uid_threads = count_uid_threads_proc(uid);
        let desired = uid_threads.saturating_add(256).max(512);
        let rlim = rustix::process::getrlimit(rustix::process::Resource::Nproc);
        if let Some(hard) = rlim.maximum
            && hard > 0
        {
            let hard_u32 = u32::try_from(hard).unwrap_or(u32::MAX);
            return desired.min(hard_u32).max(1);
        }
        desired
    }
    #[cfg(not(target_os = "linux"))]
    {
        512
    }
}

#[cfg(target_os = "linux")]
fn count_uid_threads_proc(target_uid: u32) -> u32 {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return 0;
    };
    let mut total: u32 = 0;
    for entry in entries.flatten() {
        let name_os = entry.file_name();
        let Some(name) = name_os.to_str() else {
            continue;
        };
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let status_path = entry.path().join("status");
        let Ok(text) = std::fs::read_to_string(status_path) else {
            continue;
        };
        let mut uid_matches = false;
        let mut threads: u32 = 1;
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("Uid:") {
                let real_uid = rest
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse::<u32>().ok());
                if real_uid == Some(target_uid) {
                    uid_matches = true;
                }
            } else if let Some(rest) = line.strip_prefix("Threads:")
                && let Some(t) = rest
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse::<u32>().ok())
            {
                threads = t;
            }
        }
        if uid_matches {
            total = total.saturating_add(threads);
        }
    }
    total
}

/// Callback invoked once the child ART process is spawned (receiving child PID), returning an RAII
/// guard dropped when the child exits or errors.
pub trait ProcessObserver: Send + Sync {
    fn on_spawn(&self, pid: u32) -> Result<Box<dyn std::any::Any + Send>>;
}

impl<F, G> ProcessObserver for F
where
    F: Fn(u32) -> Result<G> + Send + Sync,
    G: std::any::Any + Send + 'static,
{
    fn on_spawn(&self, pid: u32) -> Result<Box<dyn std::any::Any + Send>> {
        let guard = (self)(pid)?;
        Ok(Box::new(guard))
    }
}

#[derive(Debug, Clone)]
pub enum LaunchTargetKind {
    LauncherActivity,
    ExplicitActivity {
        component: String,
        activity_channel: Option<(RawFd, u32)>,
    },
    Service {
        component: String,
        channel_fd: RawFd,
        caller_uid: Option<u32>,
        shared: bool,
    },
    Receiver {
        component: String,
        channel_fd: RawFd,
    },
    Job {
        component: String,
        channel_fd: RawFd,
        lifetime_fd: Option<RawFd>,
    },
}

#[derive(Clone)]
pub struct RunActivityOptions {
    pub root: PathBuf,
    pub host: PathBuf,
    pub apk: PathBuf,
    pub report: ApkReport,
    pub width: u32,
    pub height: u32,
    pub frames: Option<u32>,
    pub snapshot: Option<PathBuf>,
    pub timeout: Option<Duration>,
    pub log_level: LogLevel,
    pub device_profile: Option<PathBuf>,
    pub registry: Option<PathBuf>,
    pub sandbox: bool,
    pub allow_network: bool,
    pub isolate: bool,
    /// Separate positive opt-in. The normal network default must never
    /// bring a mandatory private profile online.
    pub allow_isolated_network: bool,
    /// A one-shot HTTPS origin check in the sandbox before app startup.
    pub network_check: Option<String>,
    pub broker_fd: Option<RawFd>,
    pub package_uid: Option<u32>,
    pub target: LaunchTargetKind,
    pub environ: BTreeMap<String, String>,
    pub system: Option<HostOs>,
    pub machine: Option<String>,
    pub sandbox_exec_path: Option<PathBuf>,
    pub process_observer: Option<Arc<dyn ProcessObserver>>,
    pub echo_logs_to_stdio: bool,
    pub native_split: Option<PathBuf>,
    pub resource_splits: Vec<PathBuf>,
}

impl RunActivityOptions {
    pub fn for_launcher(root: PathBuf, host: PathBuf, apk: PathBuf, report: ApkReport) -> Self {
        Self {
            root,
            host,
            apk,
            report,
            width: 360,
            height: 640,
            frames: None,
            snapshot: None,
            timeout: None,
            log_level: LogLevel::Info,
            device_profile: None,
            registry: None,
            sandbox: false,
            allow_network: true,
            isolate: false,
            allow_isolated_network: false,
            network_check: None,
            broker_fd: None,
            package_uid: None,
            target: LaunchTargetKind::LauncherActivity,
            environ: shiraz_platform::paths::current_env(),
            system: None,
            machine: None,
            sandbox_exec_path: None,
            process_observer: None,
            echo_logs_to_stdio: true,
            native_split: None,
            resource_splits: Vec::new(),
        }
    }
}

/// Runs ART with live log forwarding to `work/{stdout,stderr}.log` (`runtime.py:112-172`).
#[allow(clippy::too_many_arguments)]
pub fn run_with_live_logs(
    command: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
    work: &Path,
    timeout: Option<Duration>,
    pass_fds: &[RawFd],
    process_observer: Option<&dyn ProcessObserver>,
    echo_logs_to_stdio: bool,
) -> Result<i32> {
    if command.is_empty() {
        return Err(ArtError::Format("Empty ART command".to_owned()));
    }
    let stdout_log_path = work.join("stdout.log");
    let stderr_log_path = work.join("stderr.log");
    use std::os::unix::fs::OpenOptionsExt;
    let mut log = File::options();
    log.write(true).truncate(true).create(true).mode(0o600);
    let stdout_log = log.open(&stdout_log_path)?;
    let stderr_log = log.open(&stderr_log_path)?;

    let mut cmd = Command::new(&command[0]);
    cmd.args(&command[1..])
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let fds: Vec<RawFd> = pass_fds.to_vec();
        // Also mark stray inheritable descriptors close-on-exec. The
        // private helper audits the result again after the exec boundary.
        #[cfg(target_os = "linux")]
        let close_on_exec: Vec<RawFd> = if command.get(2).is_some_and(|s| s == "--private-root") {
            std::fs::read_dir("/proc/self/fd")?
                .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
                .filter(|fd| *fd > 2 && !fds.contains(fd))
                .collect()
        } else {
            Vec::new()
        };
        #[cfg(not(target_os = "linux"))]
        let close_on_exec: Vec<RawFd> = Vec::new();
        let descriptors: Vec<_> = fds
            .into_iter()
            .map(|fd| (fd, true))
            .chain(close_on_exec.into_iter().map(|fd| (fd, false)))
            .collect();
        if !descriptors.is_empty() {
            // SAFETY: Runs post-fork, pre-exec. Only async-signal-safe fcntl
            // operations on an already collected list of descriptor numbers.
            unsafe {
                cmd.pre_exec(move || {
                    for &(fd, pass) in &descriptors {
                        let flags = libc::fcntl(fd, libc::F_GETFD);
                        if flags == -1 {
                            if !pass {
                                continue;
                            } // Already closed before fork.
                            return Err(std::io::Error::last_os_error());
                        }
                        let wanted = if pass {
                            flags & !libc::FD_CLOEXEC
                        } else {
                            flags | libc::FD_CLOEXEC
                        };
                        if flags != wanted && libc::fcntl(fd, libc::F_SETFD, wanted) == -1 {
                            return Err(std::io::Error::last_os_error());
                        }
                    }
                    Ok(())
                });
            }
        }
    }
    #[cfg(not(unix))]
    let _ = pass_fds;

    let mut child = cmd.spawn()?;
    let pid = child.id();
    shiraz_platform::perf_boost::boost_process_big_cores(pid, Duration::from_secs(2));
    let _observer_guard = match process_observer {
        Some(obs) => match obs.on_spawn(pid) {
            Ok(g) => Some(g),
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err);
            }
        },
        None => None,
    };

    let child_stdout = child.stdout.take();
    let child_stderr = child.stderr.take();

    let t_out = std::thread::spawn(move || {
        if let Some(pipe) = child_stdout {
            pump_stream(pipe, stdout_log, true, echo_logs_to_stdio);
        }
    });
    let t_err = std::thread::spawn(move || {
        if let Some(pipe) = child_stderr {
            pump_stream(pipe, stderr_log, false, echo_logs_to_stdio);
        }
    });

    let status = wait_child_with_timeout(&mut child, timeout);
    let _ = t_out.join();
    let _ = t_err.join();

    status
}

fn pump_stream<R: Read>(
    mut pipe: R,
    mut log_file: File,
    is_stdout: bool,
    echo_logs_to_stdio: bool,
) {
    let mut buf = [0u8; 8192];
    loop {
        match pipe.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                let chunk = &buf[..n];
                let _ = log_file.write_all(chunk);
                let _ = log_file.flush();
                if echo_logs_to_stdio {
                    if is_stdout {
                        let mut out = std::io::stdout().lock();
                        let _ = out.write_all(chunk);
                        let _ = out.flush();
                    } else {
                        let mut err = std::io::stderr().lock();
                        let _ = err.write_all(chunk);
                        let _ = err.flush();
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

fn wait_child_with_timeout(child: &mut Child, timeout: Option<Duration>) -> Result<i32> {
    let Some(limit) = timeout else {
        let status = child.wait()?;
        return Ok(exit_code_from_status(status));
    };
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(exit_code_from_status(status));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ArtError::Timeout("Activity timed out".to_owned()));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn exit_code_from_status(status: std::process::ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return -sig;
        }
    }
    1
}

/// These packages use a separate, offline-by-default Linux profile. Check the
/// inspected manifest rather than the file name or an optional CLI argument.
pub fn requires_isolation(package: &str) -> bool {
    cfg!(target_os = "linux") && matches!(package, "com.instagram.android" | "com.twitter.android")
}

/// Validates and executes an activity, service, receiver, or job via ART (`runtime.py:1803-2481`).
pub fn run_activity(opts: &RunActivityOptions) -> Result<i32> {
    if !opts.allow_network && !opts.sandbox {
        return Err(ArtError::Format(
            "Disabling network requires sandbox=True".to_owned(),
        ));
    }
    if opts.broker_fd.is_some() && opts.registry.is_none() {
        return Err(ArtError::Format(
            "Inherited broker channel requires registered launch".to_owned(),
        ));
    }
    if let Some(t) = opts.timeout
        && t < Duration::from_secs(1)
    {
        return Err(ArtError::Format("timeout must be positive".to_owned()));
    }

    let mut inherited: Vec<RawFd> = Vec::new();
    match &opts.target {
        LaunchTargetKind::LauncherActivity => {}
        LaunchTargetKind::ExplicitActivity {
            activity_channel, ..
        } => {
            if opts.registry.is_none() || opts.broker_fd.is_none() {
                return Err(ArtError::Format(
                    "Explicit activity requires an inherited registered activity session"
                        .to_owned(),
                ));
            }
            if let Some((launch_fd, caller_uid)) = activity_channel {
                let broker_fd = opts.broker_fd.unwrap_or(-1);
                if !(10000..=19999).contains(caller_uid)
                    || *launch_fd < 3
                    || *launch_fd == broker_fd
                {
                    return Err(ArtError::Format(
                        "Invalid admitted activity channel".to_owned(),
                    ));
                }
            }
        }
        LaunchTargetKind::Service { channel_fd, .. }
        | LaunchTargetKind::Receiver { channel_fd, .. } => {
            if opts.registry.is_none() {
                return Err(ArtError::Format(
                    "Service launch requires registered package admission".to_owned(),
                ));
            }
            if *channel_fd < 3 {
                return Err(ArtError::Format(
                    "Service launch requires a private inherited descriptor".to_owned(),
                ));
            }
            inherited.push(*channel_fd);
        }
        LaunchTargetKind::Job {
            channel_fd,
            lifetime_fd,
            ..
        } => {
            if opts.registry.is_none() || opts.broker_fd.is_none() {
                return Err(ArtError::Format(
                    "Job requires an exclusive registered headless session".to_owned(),
                ));
            }
            if *channel_fd < 3 {
                return Err(ArtError::Format(
                    "Service launch requires a private inherited descriptor".to_owned(),
                ));
            }
            inherited.push(*channel_fd);
            if let Some(lfd) = lifetime_fd {
                if *lfd < 3 || inherited.contains(lfd) {
                    return Err(ArtError::Format(
                        "Invalid job lifetime descriptor".to_owned(),
                    ));
                }
                inherited.push(*lfd);
            }
        }
    }

    let system = opts
        .system
        .unwrap_or_else(|| HostOs::current().unwrap_or(HostOs::Linux));
    let darwin = system == HostOs::Darwin;
    let isolate = opts.isolate
        || opts.allow_isolated_network
        || requires_isolation(&opts.report.manifest.package);
    let network = opts.allow_network && (!isolate || opts.allow_isolated_network);
    if isolate {
        if system != HostOs::Linux || !cfg!(target_os = "linux") || !opts.sandbox {
            return Err(ArtError::Permission(
                "Isolated launches require the Linux sandbox".into(),
            ));
        }
        if opts.registry.is_some()
            || opts.broker_fd.is_some()
            || !matches!(opts.target, LaunchTargetKind::LauncherActivity)
        {
            return Err(ArtError::Permission(
                "Use a direct run for an isolated app. Registered sessions share a broker.".into(),
            ));
        }
        if opts.echo_logs_to_stdio {
            eprintln!(
                "Shiraz isolation enabled. IP networking is {}. Host audio, camera, microphone and file selection are unavailable.",
                if network { "enabled" } else { "disabled" }
            );
        }
    }
    let machine = opts.machine.clone().unwrap_or_else(current_machine);
    let execution_mode = opts
        .environ
        .get("SHIRAZ_ART_MODE")
        .map(String::as_str)
        .unwrap_or("interpreter");
    let mut execution_options = art_execution_options(execution_mode)?;
    if darwin && execution_mode != "interpreter" {
        return Err(ArtError::Format(
            "SHIRAZ_ART_MODE=jit is not supported on macOS yet; the darwin ART port runs -Xint only"
                .to_owned(),
        ));
    }
    if darwin
        && opts
            .environ
            .get("SHIRAZ_RUNTIME_LOADER")
            .is_some_and(|s| !s.is_empty())
    {
        return Err(ArtError::Format(
            "SHIRAZ_RUNTIME_LOADER selects a Linux ld.so and is not supported on macOS".to_owned(),
        ));
    }

    let manifest = shiraz_apk::normalize_manifest_flags_with_env(
        &opts.apk,
        &opts.report.manifest,
        &opts.environ,
    )?;
    let sdk = crate::managed_sdk::selected(&opts.environ)?;
    validate_common_launch_bounds(opts.width, opts.height, opts.frames, &manifest, sdk)?;

    let package = manifest.package.clone();
    let app = manifest
        .application_class
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "android.app.Application".to_owned());

    let mut service_process: Option<String> = None;
    let mut service_fd: Option<RawFd> = None;
    let mut service_shared = false;
    let mut is_receiver = false;
    let mut is_job = false;
    let mut is_isolated_service = false;
    let mut service_caller_uid: Option<u32> = None;
    let mut activity_channel_env: Option<(RawFd, u32)> = None;

    let activity = match &opts.target {
        LaunchTargetKind::LauncherActivity => manifest
            .launcher_activities
            .first()
            .and_then(|l| l.target.as_deref())
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                ArtError::Format("APK has no supported MAIN/LAUNCHER activity".to_owned())
            })?
            .to_owned(),
        LaunchTargetKind::ExplicitActivity {
            component,
            activity_channel,
        } => {
            if let Some((fd, uid)) = activity_channel {
                activity_channel_env = Some((*fd, *uid));
                inherited.push(*fd);
            }
            explicit_activity(&manifest, component)?
        }
        LaunchTargetKind::Service {
            component,
            channel_fd,
            caller_uid,
            shared,
        } => {
            let matching: Vec<_> = manifest
                .services
                .iter()
                .filter(|s| &s.name == component)
                .collect();
            if matching.len() != 1 || !manifest_bool(matching[0].enabled.as_deref(), true) {
                return Err(ArtError::Format(
                    "Service is not uniquely declared and enabled".to_owned(),
                ));
            }
            let svc = matching[0];
            if manifest_bool(svc.external_service.as_deref(), false) {
                return Err(ArtError::Format(
                    "External service processes are unsupported".to_owned(),
                ));
            }
            let is_isolated = manifest_bool(svc.isolated.as_deref(), false);
            is_isolated_service = is_isolated;
            let proc_name = if is_isolated && (svc.process.is_empty() || svc.process == package) {
                isolated_service_process_suffix(&package, component)
            } else if !svc.process.is_empty() {
                svc.process.clone()
            } else {
                manifest
                    .application_info
                    .app
                    .as_ref()
                    .map(|a| a.process_name.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| package.clone())
            };
            service_process = Some(proc_name);
            service_fd = Some(*channel_fd);
            service_shared = *shared;
            service_caller_uid = *caller_uid;
            component.clone()
        }
        LaunchTargetKind::Receiver {
            component,
            channel_fd,
        } => {
            is_receiver = true;
            let matching: Vec<_> = manifest
                .receivers
                .iter()
                .filter(|r| &r.name == component)
                .collect();
            if matching.len() != 1 || !manifest_bool(matching[0].enabled.as_deref(), true) {
                return Err(ArtError::Format(
                    "Receiver is not uniquely declared and enabled".to_owned(),
                ));
            }
            let rcv = matching[0];
            let proc_name = if !rcv.process.is_empty() {
                rcv.process.clone()
            } else {
                manifest
                    .application_info
                    .app
                    .as_ref()
                    .map(|a| a.process_name.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| package.clone())
            };
            service_process = Some(proc_name);
            service_fd = Some(*channel_fd);
            component.clone()
        }
        LaunchTargetKind::Job {
            component,
            channel_fd,
            ..
        } => {
            is_job = true;
            let matching: Vec<_> = manifest
                .services
                .iter()
                .filter(|s| &s.name == component)
                .collect();
            if matching.len() != 1 || !manifest_bool(matching[0].enabled.as_deref(), true) {
                return Err(ArtError::Format(
                    "Service is not uniquely declared and enabled".to_owned(),
                ));
            }
            let svc = matching[0];
            if svc.permission.as_deref() != Some("android.permission.BIND_JOB_SERVICE") {
                return Err(ArtError::Format(
                    "Job service requires BIND_JOB_SERVICE".to_owned(),
                ));
            }
            if manifest_bool(svc.isolated.as_deref(), false)
                || manifest_bool(svc.external_service.as_deref(), false)
            {
                return Err(ArtError::Format(
                    "Isolated/external service processes are unsupported".to_owned(),
                ));
            }
            let proc_name = if !svc.process.is_empty() {
                svc.process.clone()
            } else {
                manifest
                    .application_info
                    .app
                    .as_ref()
                    .map(|a| a.process_name.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| package.clone())
            };
            service_process = Some(proc_name);
            service_fd = Some(*channel_fd);
            component.clone()
        }
    };

    let activity_process = if service_process.is_none() {
        Some(activity_process_name(&manifest, &activity)?)
    } else {
        None
    };

    if !is_valid_java_name(&package) || !is_valid_java_name(&app) || !is_valid_java_name(&activity)
    {
        return Err(ArtError::Format(
            "Invalid package or component class name".to_owned(),
        ));
    }

    let inputs = runtime_inputs(system, &opts.root, &opts.host, execution_mode)?;
    let legacy_http = opts.root.join("build/shiraz-legacy-http.jar");
    let input_apk = std::fs::canonicalize(&opts.apk)?;
    #[cfg(target_os = "linux")]
    let mut private = if opts.sandbox && system == HostOs::Linux {
        Some(crate::private_files::PrivateFiles::new(isolate)?)
    } else {
        None
    };
    #[cfg(target_os = "linux")]
    let apk = if let Some(files) = &private {
        let (staged, actual) = files.apk(&input_apk, 0)?;
        if actual != opts.report.apk_sha256 {
            return Err(ArtError::Permission("APK changed after inspection".into()));
        }
        staged
    } else {
        input_apk.clone()
    };
    #[cfg(not(target_os = "linux"))]
    let apk = input_apk.clone();
    if opts.resource_splits.len() > 32 {
        return Err(ArtError::Format("Too many resource splits".into()));
    }
    if !opts.resource_splits.is_empty()
        && (!cfg!(target_os = "linux") || system != HostOs::Linux || !opts.sandbox)
    {
        return Err(ArtError::Permission(
            "Resource splits require the Linux sandbox".into(),
        ));
    }
    let mut splits: Vec<crate::split_apks::Split> = Vec::new();
    let mut budget = shiraz_apk::MAX_TOTAL;
    let parts = opts
        .native_split
        .iter()
        .map(|p| (p, true))
        .chain(opts.resource_splits.iter().map(|p| (p, false)));
    for (source, native) in parts {
        if opts.registry.is_some() {
            return Err(ArtError::Format(
                "Registered split APK launch is not implemented".into(),
            ));
        }
        let path = source.canonicalize()?;
        #[cfg(target_os = "linux")]
        let path = if let Some(files) = &private {
            files.apk(&path, splits.len() + 1)?.0
        } else {
            path
        };
        let split = crate::split_apks::inspect(path, &opts.report, native, &mut budget)?;
        if splits.iter().any(|s| s.name == split.name) {
            return Err(ArtError::Format("Duplicate APK split name".into()));
        }
        #[cfg(target_os = "linux")]
        let split = if let Some(files) = &private {
            files.name_split(split)?
        } else {
            split
        };
        splits.push(split);
    }
    // Android reports splits by name. Keep profile identity stable when
    // arguments are supplied in a different order.
    splits.sort_unstable_by(|a, b| a.name.cmp(&b.name));

    let native_split = splits.iter().find(|s| !s.native_abis.is_empty());
    let (native_source, effective_native_abis) = match native_split {
        Some(split) => (&split.path, &split.native_abis),
        None => (&apk, &opts.report.native_abis),
    };

    let host_abi = native_abi(Some(&machine));
    let mut guest_bridge = None;
    let mut digitalis = None;
    if darwin {
        if !effective_native_abis.is_empty()
            && opts
                .environ
                .get("SHIRAZ_REFUSE_NATIVE_LIBS")
                .map(String::as_str)
                == Some("1")
        {
            return Err(ArtError::Format(format!(
                "APK contains native ABI libraries (lib/{}/); native JNI libraries need the M5 guest loader on macOS",
                effective_native_abis.join("/, lib/")
            )));
        }
        guest_bridge = darwin_guest_bridge(
            &opts.root,
            effective_native_abis,
            &opts.environ,
            Some(&machine),
        )?;
    } else {
        digitalis = crate::digitalis::Digitalis::select(
            &opts.root,
            effective_native_abis,
            &machine,
            &opts.environ,
        )?;
        if digitalis.is_some() && (!opts.sandbox || system != HostOs::Linux) {
            return Err(ArtError::Format(
                "Digitalis requires the Linux sandbox for its private Android system directory"
                    .into(),
            ));
        }
    }
    let app_abi = if digitalis.is_some() {
        Some(Abi::Arm64V8a)
    } else {
        host_abi
    };

    let mut cp_framework = inputs.framework.clone();
    let mut cp_apk = apk.clone();
    let aot_dir_raw = opts
        .environ
        .get("SHIRAZ_AOT_DIR")
        .map(|s| s.trim())
        .unwrap_or("");
    if !darwin
        && !aot_dir_raw.is_empty()
        && execution_mode != "interpreter"
        && let Ok(isa) = art_isa_for_machine(&machine)
    {
        let (sfw, sapk) = staged_aot_substitution(
            aot_dir_raw,
            isa,
            &inputs.framework,
            Some(&apk),
            Some(&opts.report.apk_sha256),
        );
        cp_framework = sfw;
        if let Some(chosen) = sapk {
            let app_aot_hit = chosen != apk;
            cp_apk = chosen;
            if opts.environ.get("SHIRAZ_ART_USE_JIT").map(String::as_str) == Some("0")
                && app_aot_hit
                && cp_framework != inputs.framework
                && Path::new(aot_dir_raw)
                    .join("boot")
                    .join(isa)
                    .join("boot.art")
                    .is_file()
            {
                execution_options = vec!["-Xusejit:false".to_owned()];
            }
        }
    }
    if opts.sandbox && system == HostOs::Linux && execution_mode == "jit" {
        // Host ART otherwise writes perf maps to the global /tmp directory,
        // which the guest must not be able to read or modify.
        execution_options.extend([
            "-Xcompiler-option".into(),
            "--no-generate-debug-info".into(),
        ]);
    }

    let mut classpath = format!("{}:{}", cp_framework.display(), cp_apk.display());
    let has_legacy_http = legacy_http.is_file();
    if has_legacy_http {
        classpath.push(':');
        classpath.push_str(&legacy_http.to_string_lossy());
    }

    let missing: Vec<String> = inputs
        .required
        .iter()
        .filter(|p| !p.is_file())
        .map(|p| {
            p.strip_prefix(&opts.root)
                .unwrap_or(p)
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    if !missing.is_empty() {
        if darwin {
            return Err(ArtError::Format(format!(
                "Runtime is not built for macOS; frame-critical inputs missing: {}",
                missing.join(", ")
            )));
        }
        return Err(ArtError::Format(format!(
            "This CLI needs the Android runtime at {}. Use the standalone shiraz executable \
             (make rust-standalone) or run make runtime-art build framework in the source tree. Missing: {}",
            opts.root.display(),
            missing.join(", ")
        )));
    }

    let mut gles_missing = false;
    if darwin {
        if let Some(failure) = darwin_fontconfig_failure(&opts.root) {
            return Err(ArtError::Format(format!(
                "Runtime is not configured for macOS: {failure}"
            )));
        }
        gles_missing = DARWIN_GLES
            .iter()
            .any(|name| !opts.root.join(DARWIN_LIBRARIES).join(name).is_file());
    }

    let template_owned = opts.device_profile.clone().or_else(|| {
        opts.environ
            .get("SHIRAZ_DEVICE_PROFILE_TEMPLATE")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    });
    let device_profile = selected_device_profile_for_abi(
        &package,
        template_owned.as_deref(),
        &opts.root,
        &opts.environ,
        app_abi,
    )?;

    let snapshot = if let Some(ref snap) = opts.snapshot {
        let resolved_snap = local_path(&opts.root, snap, "build")?;
        if resolved_snap
            .extension()
            .and_then(|e| e.to_str())
            .is_none_or(|e| !e.eq_ignore_ascii_case("ppm"))
        {
            return Err(ArtError::Format(
                "Startup screenshots must use the .ppm format".to_owned(),
            ));
        }
        if let Some(parent) = resolved_snap.parent() {
            std::fs::create_dir_all(parent)?;
        }
        Some(resolved_snap)
    } else {
        None
    };

    let mut work = local_path(
        &opts.root,
        &opts.root.join("build/runs").join(&opts.report.apk_sha256),
        "build",
    )?;
    let data = crate::art_command::profile_data_path(&opts.root, &package, &opts.environ, isolate)?;
    #[cfg(target_os = "linux")]
    let data = if private.is_some() {
        crate::app_identity::profile(
            &data,
            &apk,
            &opts.report.apk_sha256,
            &splits,
            opts.registry.is_some(),
        )?
    } else {
        data
    };
    if opts
        .environ
        .get("SHIRAZ_STORE_PROFILE")
        .is_some_and(|s| s == "1")
    {
        work = work
            .join("store")
            .join(format_sha256_str(&data.to_string_lossy()));
    } else if opts.sandbox && system == HostOs::Linux {
        work = work
            .join("profiles")
            .join(format_sha256_str(&data.to_string_lossy()));
    }
    let mut process_identity: Option<String> = None;
    if opts.registry.is_some() {
        let raw_id = service_process
            .as_deref()
            .or(activity_process.as_deref())
            .unwrap_or(&package);
        let norm_id = if raw_id.starts_with(':') {
            format!("{package}{raw_id}")
        } else {
            raw_id.to_owned()
        };
        work = work.join("processes").join(format_sha256_str(&norm_id));
        process_identity = Some(norm_id);
    }
    #[cfg(target_os = "linux")]
    if opts.sandbox && system == HostOs::Linux {
        crate::private_files::check_work(&opts.root, &work, &opts.report.apk_sha256)?;
    }
    std::fs::create_dir_all(&work)?;
    create_app_data(&data)?;

    let _session_guard =
        package_session(&data, &opts.report.apk_sha256, process_identity.as_deref())?;
    let timestamps = _session_guard.timestamps();

    let _ = std::fs::remove_file(work.join("result.json"));
    for child in ["cache", "tmp", "home", "android-data/dalvik-cache"] {
        std::fs::create_dir_all(work.join(child))?;
    }

    let app_lib = work.join("app_lib");
    let target_arch = if app_abi == Some(Abi::X86_64) {
        "x86_64"
    } else {
        "aarch64"
    };
    let cache_marker = work.join(".app_lib.stamp");
    let expected_stamp = if let Some(split) = native_split {
        format!("{}:{}:{target_arch}", opts.report.apk_sha256, split.digest)
    } else {
        format!("{}:{target_arch}", opts.report.apk_sha256)
    };
    let reuse_native = opts
        .environ
        .get("SHIRAZ_CACHE_NATIVE_LIBS")
        .map(String::as_str)
        == Some("1")
        && !effective_native_abis.is_empty()
        && app_lib.is_dir()
        && cache_marker.is_file()
        && std::fs::read_to_string(&cache_marker)
            .ok()
            .is_some_and(|s| s.trim() == expected_stamp)
        && std::fs::read_dir(&app_lib)
            .ok()
            .is_some_and(|mut it| it.next().is_some());

    if !reuse_native {
        if app_lib.exists() {
            std::fs::remove_dir_all(&app_lib)?;
        }
        let _ = std::fs::remove_file(&cache_marker);
        if !effective_native_abis.is_empty() {
            extract_native(native_source, &app_lib, target_arch, None).map_err(|err| {
                ArtError::Format(format!("Cannot prepare APK native libraries: {err}"))
            })?;
            if opts
                .environ
                .get("SHIRAZ_CACHE_NATIVE_LIBS")
                .map(String::as_str)
                == Some("1")
            {
                atomic_write_file(
                    &cache_marker,
                    format!("{expected_stamp}\n").as_bytes(),
                    0o600,
                    false,
                )?;
            }
        }
    }
    std::fs::create_dir_all(&app_lib)?;

    let metadata = work.join("application.properties");
    let mut facts = application_metadata_for_apk(&apk, &manifest, &data)?;
    if !effective_native_abis.is_empty() {
        let abi = if target_arch == "aarch64" {
            "arm64-v8a"
        } else {
            target_arch
        };
        facts.insert("applicationInfo.primaryCpuAbi".into(), Some(abi.to_owned()));
    }
    if !splits.is_empty() {
        facts.insert("split.count".into(), Some(splits.len().to_string()));
        for (i, split) in splits.iter().enumerate() {
            facts.insert(format!("split.{i}.name"), Some(split.name.clone()));
            facts.insert(
                format!("split.{i}.sourceDir"),
                Some(split.path.display().to_string()),
            );
        }
    }
    let play = !isolate
        && opts
            .environ
            .get(shiraz_play_services::POLICY_VAR)
            .map(String::as_str)
            == Some("1");
    facts.insert("runtime.googleServices".to_owned(), Some(play.to_string()));
    facts.insert(
        "nativeLibraryDir".to_owned(),
        Some(app_lib.to_string_lossy().into_owned()),
    );
    facts.insert(
        "runtime.library.apacheHttpLegacy".to_owned(),
        Some(if has_legacy_http { "true" } else { "false" }.to_owned()),
    );
    facts.insert(
        "firstInstallTime".to_owned(),
        Some(timestamps.first_install_time.to_string()),
    );
    facts.insert(
        "lastUpdateTime".to_owned(),
        Some(timestamps.last_update_time.to_string()),
    );
    atomic_write_file(&metadata, properties_text(&facts).as_bytes(), 0o600, false)?;

    let profile_values = match device_profile {
        Some(ref p) => validate_device_profile_for_abi(p, app_abi)?
            .values()
            .clone(),
        None => BTreeMap::new(),
    };
    let version = read_version(&opts.root)?;
    let proxy = if network && opts.allow_isolated_network && !is_isolated_service {
        crate::proxy::options(&opts.environ)?
    } else {
        crate::proxy::Options::default()
    };
    execution_options.extend(proxy.java);
    let check_origin = match opts.network_check.as_deref() {
        Some(origin) if network && opts.allow_isolated_network && !is_isolated_service => {
            Some(crate::proxy::check_origin(origin)?)
        }
        Some(_) => {
            return Err(ArtError::Permission(
                "An HTTPS check requires --allow-network".into(),
            ));
        }
        None => None,
    };
    let sdk_dex = crate::managed_sdk::stage_for_launch(
        &work,
        sdk,
        &inputs.framework,
        digitalis.as_ref(),
        check_origin.as_deref(),
    )?;
    let classpath = format!("{}:{classpath}", sdk_dex.display());

    #[cfg(target_os = "linux")]
    let snapshot = match (&snapshot, &mut private) {
        (Some(path), Some(files)) => Some(files.capture(path)),
        _ => snapshot,
    };
    let boot = crate::managed_sdk::stage_boot(&work, sdk, &opts.host, system)?;
    let (mut command, mut env) = launch_command_with_boot(
        &LaunchCommandSpec {
            system,
            root: opts.root.clone(),
            host: opts.host.clone(),
            environ: opts.environ.clone(),
            vm: inputs.vm,
            classpath,
            framework_resources: inputs.framework_resources,
            work: work.clone(),
            data: data.clone(),
            app_lib,
            metadata,
            package: package.clone(),
            app,
            activity: activity.clone(),
            width: opts.width,
            height: opts.height,
            frames: opts.frames,
            snapshot: snapshot.clone(),
            log_level: opts.log_level,
            execution_options,
            device_profile: device_profile.clone(),
            profile_values,
            digitalis: digitalis.as_ref().map(|d| d.library.clone()),
            version,
            gles: darwin && !gles_missing,
            guest_bridge,
            service_process: service_process.clone(),
            service_fd,
            service_density: 160,
            service_shared,
            receiver: is_receiver,
            job: is_job,
            activity_process,
            machine: Some(machine),
        },
        boot.as_deref(),
    )?;

    for key in SENSITIVE_HOST_ENV {
        env.remove(key);
    }
    // SoLoader unpacks secondary Android libraries below the app's own
    // data directory. Permit that directory only in the private mount
    // namespace. Never add writable guest paths to the host linker search.
    #[cfg(target_os = "linux")]
    if private.is_some()
        && !is_isolated_service
        && let Some(libs) = env.get_mut("BIONIC_LD_LIBRARY_PATH")
        && let Some(dir) = data.join("lib-compressed").to_str()
        && !dir.contains([':', '*', '?', '[', '\\'])
        && libs.len() + dir.len() + 1 < 4096
    {
        libs.push(':');
        libs.push_str(dir);
    }
    if let Some((launch_fd, caller_uid)) = activity_channel_env {
        env.insert("SHIRAZ_ACTIVITY_FD".to_owned(), launch_fd.to_string());
        env.insert(
            "SHIRAZ_ACTIVITY_CALLER_UID".to_owned(),
            caller_uid.to_string(),
        );
    }
    if let Some(bfd) = opts.broker_fd {
        if bfd < 3 || inherited.contains(&bfd) {
            return Err(ArtError::Format(
                "Invalid inherited broker channel".to_owned(),
            ));
        }
        inherited.push(bfd);
        env.insert("SHIRAZ_BROKER_FD".to_owned(), bfd.to_string());
    }
    if let Some(uid) = opts.package_uid {
        env.insert("SHIRAZ_PACKAGE_UID".to_owned(), uid.to_string());
    }
    if let Some(cuid) = service_caller_uid {
        env.insert("SHIRAZ_SERVICE_CALLER_UID".to_owned(), cuid.to_string());
    }

    #[cfg(target_os = "linux")]
    let _picker = if !isolate
        && system == HostOs::Linux
        && matches!(
            &opts.target,
            LaunchTargetKind::LauncherActivity | LaunchTargetKind::ExplicitActivity { .. }
        ) {
        let camera =
            crate::attach_camera(&mut env, &mut inherited, &package, &manifest.permissions)?;
        let microphone = crate::attach_microphone(&mut env, &mut inherited, &manifest.permissions)?;
        Some((
            camera,
            microphone,
            crate::attach_file_picker(&mut env, &mut inherited)?,
        ))
    } else {
        None
    };

    let effective_allow_network = network && !is_isolated_service;
    // This is a hint for framework queries. The Linux namespace and syscall
    // filter independently enforce the policy for Java and native code.
    env.remove("SHIRAZ_OFFLINE");
    if !effective_allow_network {
        env.insert("SHIRAZ_OFFLINE".into(), "1".into());
    }
    let mut run_cwd = data.clone();
    let mut sandbox_backend: Option<String> = None;
    if opts.sandbox {
        let mut ro_paths = vec![apk.to_string_lossy().into_owned()];
        #[cfg(target_os = "linux")]
        if private.is_some() {
            ro_paths = crate::private_files::runtime_files(&opts.root, &opts.host, &apk)?;
        }
        if let Some(bridge) = &digitalis {
            ro_paths.extend(bridge.read_only.iter().cloned());
        }
        ro_paths.push(sdk_dex.display().to_string());
        if let Some(path) = boot {
            ro_paths.push(path.display().to_string());
        }
        ro_paths.extend(splits.iter().map(|s| s.path.display().to_string()));
        if system != HostOs::Linux {
            ro_paths.push(std::fs::canonicalize(&opts.root)?.display().to_string());
            extend_external_symlink_ro_paths(
                &mut ro_paths,
                &opts.root,
                &inputs.required,
                &legacy_http,
            );
        }
        for key in ["SHIRAZ_LIVE_INPUT", "SHIRAZ_INPUT_SCRIPT"] {
            if let Some(input) = env.get(key).filter(|s| !s.is_empty())
                && let Ok(canon) = std::fs::canonicalize(input)
                && canon.is_file()
            {
                ro_paths.push(canon.to_string_lossy().into_owned());
            }
        }
        if !aot_dir_raw.is_empty() {
            push_canon_if_uncovered(&mut ro_paths, Path::new(aot_dir_raw));
        }
        if let Some(ref dp) = device_profile {
            push_canon_if_uncovered(&mut ro_paths, dp);
        }

        let mut extra_rw = Vec::new();
        if system != HostOs::Linux {
            extra_rw.push(std::fs::canonicalize(&work)?.display().to_string());
        }
        if system != HostOs::Linux
            && let Some(ref snap) = snapshot
            && let Some(p) = snap.parent()
        {
            extra_rw.push(
                std::fs::canonicalize(p)
                    .unwrap_or_else(|_| p.to_path_buf())
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        if system != HostOs::Linux
            && let Some(pres) = env.get("SHIRAZ_PRESENT_SNAPSHOT").filter(|s| !s.is_empty())
            && let Some(p) = Path::new(pres).parent()
        {
            extra_rw.push(
                std::fs::canonicalize(p)
                    .unwrap_or_else(|_| p.to_path_buf())
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        if system != HostOs::Linux
            && let Some(samples) = env.get("SHIRAZ_PRESENT_SAMPLES").filter(|s| !s.is_empty())
        {
            let first = samples.split(',').next().unwrap_or("").trim();
            if !first.is_empty()
                && let Some(p) = Path::new(first).parent()
            {
                extra_rw.push(
                    std::fs::canonicalize(p)
                        .unwrap_or_else(|_| p.to_path_buf())
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
        if system == HostOs::Darwin {
            if let Some(sock_dir) = env.get("SHIRAZ_LOCAL_SOCKET_DIR").filter(|s| !s.is_empty()) {
                extra_rw.push(
                    std::fs::canonicalize(sock_dir)
                        .unwrap_or_else(|_| PathBuf::from(sock_dir))
                        .to_string_lossy()
                        .into_owned(),
                );
            }
            let fc_cache = opts.root.join(".local/var/cache/fontconfig");
            extra_rw.push(
                std::fs::canonicalize(&fc_cache)
                    .unwrap_or(fc_cache)
                    .to_string_lossy()
                    .into_owned(),
            );
            #[cfg(target_os = "macos")]
            {
                let mut buf = vec![0u8; 4096];
                // SAFETY: _CS_DARWIN_USER_CACHE_DIR = 65538 on macOS.
                let n = unsafe { libc::confstr(65538, buf.as_mut_ptr().cast(), buf.len()) };
                if n > 0 && n <= buf.len() {
                    let s = String::from_utf8_lossy(&buf[..n - 1]).into_owned();
                    let cache_root = std::fs::canonicalize(&s).unwrap_or_else(|_| PathBuf::from(s));
                    for sub in [
                        "com.apple.metal",
                        "com.apple.metalfe",
                        "com.apple.gpuarchiver",
                    ] {
                        extra_rw.push(cache_root.join(sub).to_string_lossy().into_owned());
                    }
                    if !package.is_empty() {
                        use sha2::Digest;
                        let digest = sha2::Sha256::digest(package.as_bytes());
                        let mut hex = String::with_capacity(24);
                        for b in &digest[..12] {
                            use std::fmt::Write;
                            let _ = write!(hex, "{b:02x}");
                        }
                        extra_rw.push(
                            cache_root
                                .join(format!("org.shiraz.apk.{hex}"))
                                .to_string_lossy()
                                .into_owned(),
                        );
                    }
                }
            }
        }
        #[cfg(target_os = "linux")]
        if let Some(files) = &mut private {
            files.configure(
                &mut env,
                &work,
                &mut extra_rw,
                &mut ro_paths,
                &mut inherited,
            )?;
            if effective_allow_network {
                ro_paths.extend(["/sys/class/net".into(), "/sys/devices/virtual/net".into()]);
            }
        }
        // Install only reconstructed endpoints after private-root filtering
        // has removed parent environment variables.
        env.extend(proxy.native);
        let sandbox_data_dir = if is_isolated_service {
            let iso_data = work.join("isolated-data");
            std::fs::create_dir_all(&iso_data)?;
            run_cwd = iso_data.clone();
            iso_data
        } else {
            data.clone()
        };

        let pkg_name = PackageName::parse(&package)?;
        let mut policy = SandboxPolicy::new(
            pkg_name,
            std::fs::canonicalize(&sandbox_data_dir)?
                .to_string_lossy()
                .into_owned(),
            std::fs::canonicalize(work.join("cache"))?
                .to_string_lossy()
                .into_owned(),
        )?;
        policy.read_only_paths = dedup_strings(ro_paths);
        policy.extra_read_write_paths = dedup_strings(extra_rw);
        policy.allow_network = effective_allow_network;
        policy.allow_jit = execution_mode != "interpreter"
            || (darwin && opts.environ.get("SHIRAZ_GUEST_LOADER").map(String::as_str) == Some("1"));
        policy.memory_limit_mb = launch_address_space_mb(&env, digitalis.is_some());
        policy.max_processes = art_sandbox_max_processes(&env);

        let mut launch = prepare_sandbox_launch(
            &policy,
            &command,
            &work,
            PrepareOptions {
                system: Some(system),
                sandbox_exec_path: opts.sandbox_exec_path.as_deref(),
            },
        )?;
        #[cfg(target_os = "linux")]
        if let Some(files) = &private {
            files.wrap(
                &mut launch.command,
                &inherited,
                effective_allow_network,
                digitalis.as_ref().map(|d| d.system.as_path()),
            );
        }
        command = launch.command;
        env.extend(launch.env_updates);
        sandbox_backend = Some(launch.backend);
    }

    // The standalone runtime is an evictable cache shared by installations.
    // Keep host logs out of the guest's mounts and independent of runtime updates.
    let logs = if opts.environ.contains_key("SHIRAZ_STANDALONE_EXE") {
        let base = shiraz_platform::paths::xdg_state_home(&opts.environ)?
            .join("shiraz")
            .join(&package)
            .join("runs");
        shiraz_platform::lock::ensure_private_dir(&base)?;
        use std::os::unix::fs::PermissionsExt;
        tempfile::Builder::new()
            .prefix("run-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir_in(&base)?
            .keep()
    } else {
        work.clone()
    };
    if opts.echo_logs_to_stdio {
        eprintln!("App data: {}\nLogs: {}", data.display(), logs.display());
    }
    let launch = || {
        run_with_live_logs(
            &command,
            &run_cwd,
            &env,
            &logs,
            opts.timeout,
            &inherited,
            opts.process_observer.as_deref(),
            opts.echo_logs_to_stdio,
        )
    };
    #[cfg(target_os = "linux")]
    let result = if let Some(files) = &mut private {
        files.run(launch)
    } else {
        launch()
    };
    #[cfg(not(target_os = "linux"))]
    let result = launch();
    let exit_code = match result {
        Ok(rc) => rc,
        Err(ArtError::Timeout(_)) => {
            return Err(ArtError::Timeout(format!(
                "Activity timed out. Inspect {}",
                logs.join("stderr.log").display()
            )));
        }
        Err(err) => return Err(err),
    };

    // Verify APK was not swapped/mutated during the run.
    let current_sha = sha256_file_hex(&input_apk)?;
    if current_sha != opts.report.apk_sha256 {
        return Err(ArtError::Format(
            "Input APK changed during the run".to_owned(),
        ));
    }

    let stderr_path = logs.join("stderr.log");
    let missing_cls = if exit_code != 0 && stderr_path.is_file() {
        missing_framework_class(&stderr_path)?
    } else {
        None
    };
    let missing_meth = if exit_code != 0 && stderr_path.is_file() {
        missing_framework_method(&stderr_path)?
    } else {
        None
    };

    let (ev_activity, ev_service, ev_receiver, ev_job, scope) = if is_job {
        (
            None,
            None,
            None,
            Some(activity.clone()),
            "experimental registered headless job process".to_owned(),
        )
    } else if is_receiver {
        (
            None,
            None,
            Some(activity.clone()),
            None,
            "experimental registered headless receiver process".to_owned(),
        )
    } else if service_process.is_some() {
        (
            None,
            Some(activity.clone()),
            None,
            None,
            "experimental registered headless service process".to_owned(),
        )
    } else {
        (
            Some(activity.clone()),
            None,
            None,
            None,
            "experimental programmatic activity with queued callbacks and software redraw"
                .to_owned(),
        )
    };

    let evidence = LaunchEvidence {
        package,
        activity: ev_activity,
        service: ev_service,
        receiver: ev_receiver,
        job: ev_job,
        exit_status: exit_code,
        apk_sha256: opts.report.apk_sha256.clone(),
        apk_unchanged: true,
        runtime: "standalone-art".to_owned(),
        execution_mode: execution_mode.to_owned(),
        scope,
        sandbox: sandbox_backend.map(|backend| SandboxEvidence {
            backend,
            allow_network: effective_allow_network,
        }),
        missing_framework_class: missing_cls.clone(),
        missing_framework_method: missing_meth.clone(),
    };
    let mut json_bytes = serde_json::to_vec_pretty(&evidence)?;
    json_bytes.push(b'\n');
    atomic_write_file(&work.join("result.json"), &json_bytes, 0o600, false)?;

    if exit_code != 0 {
        let detail = if let Some(c) = missing_cls {
            format!("; missing framework class {c}")
        } else if let Some(m) = missing_meth {
            format!("; missing framework method {m}")
        } else {
            String::new()
        };
        return Err(ArtError::Format(format!(
            "Activity failed ({exit_code}){detail}. Inspect {}",
            stderr_path.display()
        )));
    }

    Ok(0)
}

fn isolated_service_process_suffix(package: &str, component: &str) -> String {
    let trimmed = component.trim_start_matches('.');
    let candidate = format!(":isolated.{trimmed}");
    if !trimmed.is_empty()
        && package.len() + candidate.len() <= 1024
        && is_valid_java_name(&candidate[1..])
    {
        return candidate;
    }
    format!(":isolated.s{}", &format_sha256_str(component)[..32])
}

#[derive(Debug, Clone)]
pub struct ServiceRunOptions {
    pub root: PathBuf,
    pub host: PathBuf,
    pub registry: PathBuf,
    pub apk: PathBuf,
    pub package: String,
    pub apk_sha256: String,
    pub component: String,
    pub channel_fd: RawFd,
    pub caller_uid: Option<u32>,
    pub shared: bool,
    pub broker_fd: Option<RawFd>,
    pub timeout: Option<Duration>,
    pub package_uid: Option<u32>,
    pub sandbox: bool,
    pub allow_network: bool,
    pub environ: Option<BTreeMap<String, String>>,
    pub echo_logs_to_stdio: bool,
}

/// Registered service worker entry (`runtime.py:1412-1445`).
pub fn run_service(opts: ServiceRunOptions) -> Result<i32> {
    if let Some(uid) = opts.caller_uid
        && !(10000..=19999).contains(&uid)
    {
        return Err(ArtError::Format(
            "Invalid registered service caller UID".to_owned(),
        ));
    }
    let env = opts
        .environ
        .unwrap_or_else(shiraz_platform::paths::current_env);
    let report = inspect_apk_path_with_env(&opts.apk, true, &env)?;
    if report.apk_sha256 != opts.apk_sha256 || report.manifest.package != opts.package {
        return Err(ArtError::Format(
            "Registered service APK identity changed".to_owned(),
        ));
    }
    let mut run_opts = RunActivityOptions::for_launcher(opts.root, opts.host, opts.apk, report);
    run_opts.registry = Some(opts.registry);
    run_opts.timeout = opts.timeout;
    run_opts.broker_fd = opts.broker_fd;
    run_opts.package_uid = opts.package_uid;
    run_opts.sandbox = opts.sandbox;
    run_opts.allow_network = opts.allow_network;
    run_opts.environ = env;
    run_opts.echo_logs_to_stdio = opts.echo_logs_to_stdio;
    run_opts.target = LaunchTargetKind::Service {
        component: opts.component,
        channel_fd: opts.channel_fd,
        caller_uid: opts.caller_uid,
        shared: opts.shared,
    };
    run_activity(&run_opts)
}

#[derive(Debug, Clone)]
pub struct ReceiverRunOptions {
    pub root: PathBuf,
    pub host: PathBuf,
    pub registry: PathBuf,
    pub apk: PathBuf,
    pub package: String,
    pub apk_sha256: String,
    pub component: String,
    pub channel_fd: RawFd,
    pub broker_fd: Option<RawFd>,
    pub timeout: Option<Duration>,
    pub package_uid: Option<u32>,
    pub sandbox: bool,
    pub allow_network: bool,
    pub environ: Option<BTreeMap<String, String>>,
    pub echo_logs_to_stdio: bool,
}

/// Registered receiver worker entry (`runtime.py:1448-1469`).
pub fn run_receiver(opts: ReceiverRunOptions) -> Result<i32> {
    let env = opts
        .environ
        .unwrap_or_else(shiraz_platform::paths::current_env);
    let report = inspect_apk_path_with_env(&opts.apk, true, &env)?;
    if report.apk_sha256 != opts.apk_sha256 || report.manifest.package != opts.package {
        return Err(ArtError::Format(
            "Registered receiver APK identity changed".to_owned(),
        ));
    }
    let mut run_opts = RunActivityOptions::for_launcher(opts.root, opts.host, opts.apk, report);
    run_opts.registry = Some(opts.registry);
    run_opts.timeout = opts.timeout;
    run_opts.broker_fd = opts.broker_fd;
    run_opts.package_uid = opts.package_uid;
    run_opts.sandbox = opts.sandbox;
    run_opts.allow_network = opts.allow_network;
    run_opts.environ = env;
    run_opts.echo_logs_to_stdio = opts.echo_logs_to_stdio;
    run_opts.target = LaunchTargetKind::Receiver {
        component: opts.component,
        channel_fd: opts.channel_fd,
    };
    run_activity(&run_opts)
}

#[derive(Debug, Clone)]
pub struct JobRunOptions {
    pub root: PathBuf,
    pub host: PathBuf,
    pub registry: PathBuf,
    pub apk: PathBuf,
    pub package: String,
    pub apk_sha256: String,
    pub component: String,
    pub channel_fd: RawFd,
    pub broker_fd: RawFd,
    pub lifetime_fd: Option<RawFd>,
    pub timeout: Option<Duration>,
    pub package_uid: Option<u32>,
    pub sandbox: bool,
    pub allow_network: bool,
    pub environ: Option<BTreeMap<String, String>>,
    pub echo_logs_to_stdio: bool,
}

/// Registered job worker entry (`runtime.py:1472-1507`).
pub fn run_job(opts: JobRunOptions) -> Result<i32> {
    let env = opts
        .environ
        .unwrap_or_else(shiraz_platform::paths::current_env);
    let report = inspect_apk_path_with_env(&opts.apk, true, &env)?;
    if report.apk_sha256 != opts.apk_sha256 || report.manifest.package != opts.package {
        return Err(ArtError::Format(
            "Registered job APK identity changed".to_owned(),
        ));
    }
    let mut run_opts = RunActivityOptions::for_launcher(opts.root, opts.host, opts.apk, report);
    run_opts.registry = Some(opts.registry);
    run_opts.timeout = opts.timeout;
    run_opts.broker_fd = Some(opts.broker_fd);
    run_opts.package_uid = opts.package_uid;
    run_opts.sandbox = opts.sandbox;
    run_opts.allow_network = opts.allow_network;
    run_opts.environ = env;
    run_opts.echo_logs_to_stdio = opts.echo_logs_to_stdio;
    run_opts.target = LaunchTargetKind::Job {
        component: opts.component,
        channel_fd: opts.channel_fd,
        lifetime_fd: opts.lifetime_fd,
    };
    run_activity(&run_opts)
}

fn sha256_file_hex(path: &Path) -> Result<String> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut file = File::open(path)?;
    let mut hasher = Sha256Hasher::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    Ok(out)
}

fn dedup_strings(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}

#[allow(dead_code)]
fn _touch_open_opts() -> OpenOptions {
    OpenOptions::new()
}
