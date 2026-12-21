// SPDX-License-Identifier: GPL-3.0-only
//! Native Rust worker entry points (`service-worker`, `receiver-worker`, `job-worker`) and
//! `RustWorkerSpawner` implementing `shiraz_broker::WorkerSpawner`.

use std::collections::BTreeMap;
use std::fs::File;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use shiraz_apk::inspect_apk_path_with_env;
use shiraz_art::{
    JobRunOptions, ReceiverRunOptions, ServiceRunOptions, run_job, run_receiver, run_service,
};
use shiraz_broker::error::{BrokerError, Result as BrokerResult};
use shiraz_broker::services::{WorkerHandle, WorkerSpawnSpec, WorkerSpawner};
use shiraz_platform::lock::ensure_private_dir;
use shiraz_platform::nix_env::ensure_nix_runtime_env;
use shiraz_registry::PackageRegistry;

use crate::app_worker::WorkerRuntimePaths;
use crate::error::{Result, SessionError};

fn parse_fd(raw: &str, msg: &str) -> Result<RawFd> {
    let fd: RawFd = raw
        .parse()
        .map_err(|_| SessionError::Format(msg.to_owned()))?;
    if fd < 3 {
        return Err(SessionError::Format(msg.to_owned()));
    }
    Ok(fd)
}

fn worker_network(env: &BTreeMap<String, String>) -> bool {
    env.get("SHIRAZ_WORKER_NETWORK").is_none_or(|v| v == "1")
}

fn random_hex_16() -> BrokerResult<String> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut buf = [0u8; 16];
    {
        use std::io::Read;
        let mut f = File::open("/dev/urandom")?;
        f.read_exact(&mut buf)?;
    }
    let mut out = String::with_capacity(32);
    for b in buf {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    Ok(out)
}

fn watch_parent(parent_pid: i32) -> Result<()> {
    let own_pid = rustix::process::getpid().as_raw_pid();
    let pgrp = rustix::process::getpgrp().as_raw_pid();
    if parent_pid <= 1 || pgrp != own_pid {
        return Err(SessionError::Value(
            "Invalid job worker parent/group".to_owned(),
        ));
    }
    std::thread::Builder::new()
        .name("shiraz-job-parent-watch".to_owned())
        .spawn(move || {
            loop {
                let current_ppid = rustix::process::getppid()
                    .map(|p| p.as_raw_pid())
                    .unwrap_or(0);
                if current_ppid != parent_pid {
                    let _ = rustix::process::kill_process_group(
                        rustix::process::getpid(),
                        rustix::process::Signal::KILL,
                    );
                    return;
                }
                std::thread::sleep(Duration::from_millis(250));
            }
        })?;
    Ok(())
}

/// Native Rust `service-worker` entry point mirroring `src/shiraz/service_worker.py`.
pub fn run_service_worker(
    args: &[String],
    env_in: &BTreeMap<String, String>,
    paths: &WorkerRuntimePaths,
) -> Result<i32> {
    if args.len() != 7 {
        return Err(SessionError::Value("Service worker arguments".to_owned()));
    }
    let registry_dir = Path::new(&args[1]);
    let package = &args[2];
    let sha256 = &args[3];
    let component = &args[4];
    let channel_fd = parse_fd(&args[5], "Invalid service channel descriptor")?;
    let broker_fd = parse_fd(&args[6], "Invalid inherited broker channel")?;
    if channel_fd == broker_fd {
        return Err(SessionError::Format(
            "Service channel and broker descriptors must be distinct".to_owned(),
        ));
    }

    let mut env = env_in.clone();
    ensure_nix_runtime_env(&mut env, Some(&paths.root));

    let reg = PackageRegistry::open(registry_dir)?;
    let apk = reg.launch_apk_with_env(package, sha256, &env)?;
    let report = inspect_apk_path_with_env(&apk, true, &env)?;
    if report.apk_sha256 != *sha256 || report.manifest.package != *package {
        return Err(SessionError::Format(
            "Registered service APK identity changed".to_owned(),
        ));
    }
    let uid = reg.identity(package)?.uid;
    let allow_network = worker_network(&env);

    Ok(run_service(ServiceRunOptions {
        root: paths.root.clone(),
        host: paths.host.clone(),
        registry: registry_dir.to_path_buf(),
        apk,
        package: package.clone(),
        apk_sha256: sha256.clone(),
        component: component.clone(),
        channel_fd,
        caller_uid: None,
        shared: true,
        broker_fd: Some(broker_fd),
        timeout: None,
        package_uid: Some(uid),
        sandbox: true,
        allow_network,
        environ: Some(env),
        echo_logs_to_stdio: true,
    })?)
}

/// Native Rust `receiver-worker` entry point mirroring `src/shiraz/receiver_worker.py`.
pub fn run_receiver_worker(
    args: &[String],
    env_in: &BTreeMap<String, String>,
    paths: &WorkerRuntimePaths,
) -> Result<i32> {
    if args.len() != 7 {
        return Err(SessionError::Value("Receiver worker arguments".to_owned()));
    }
    let registry_dir = Path::new(&args[1]);
    let package = &args[2];
    let sha256 = &args[3];
    let component = &args[4];
    let channel_fd = parse_fd(&args[5], "Invalid receiver channel descriptor")?;
    let broker_fd = parse_fd(&args[6], "Invalid inherited broker channel")?;
    if channel_fd == broker_fd {
        return Err(SessionError::Format(
            "Receiver channel and broker descriptors must be distinct".to_owned(),
        ));
    }

    let mut env = env_in.clone();
    ensure_nix_runtime_env(&mut env, Some(&paths.root));

    let reg = PackageRegistry::open(registry_dir)?;
    let apk = reg.launch_apk_with_env(package, sha256, &env)?;
    let report = inspect_apk_path_with_env(&apk, true, &env)?;
    if report.apk_sha256 != *sha256 || report.manifest.package != *package {
        return Err(SessionError::Format(
            "Registered receiver APK identity changed".to_owned(),
        ));
    }
    let uid = reg.identity(package)?.uid;
    let allow_network = worker_network(&env);

    Ok(run_receiver(ReceiverRunOptions {
        root: paths.root.clone(),
        host: paths.host.clone(),
        registry: registry_dir.to_path_buf(),
        apk,
        package: package.clone(),
        apk_sha256: sha256.clone(),
        component: component.clone(),
        channel_fd,
        broker_fd: Some(broker_fd),
        timeout: None,
        package_uid: Some(uid),
        sandbox: true,
        allow_network,
        environ: Some(env),
        echo_logs_to_stdio: true,
    })?)
}

/// Native Rust `job-worker` entry point mirroring `src/shiraz/job_worker.py`.
pub fn run_job_worker(
    args: &[String],
    env_in: &BTreeMap<String, String>,
    paths: &WorkerRuntimePaths,
) -> Result<i32> {
    if args.len() != 9 {
        return Err(SessionError::Value("Job worker arguments".to_owned()));
    }
    let registry_dir = Path::new(&args[1]);
    let package = &args[2];
    let sha256 = &args[3];
    let component = &args[4];
    let channel_fd = parse_fd(&args[5], "Invalid job channel descriptor")?;
    let broker_fd = parse_fd(&args[6], "Invalid inherited broker channel")?;
    if channel_fd == broker_fd {
        return Err(SessionError::Format(
            "Job channel and broker descriptors must be distinct".to_owned(),
        ));
    }
    let parent_pid: i32 = args[7]
        .parse()
        .map_err(|_| SessionError::Value("Invalid job worker parent/group".to_owned()))?;
    let lifetime_fd: Option<RawFd> = if args[8] == "-1" {
        None
    } else {
        let lfd = parse_fd(&args[8], "Invalid job lifetime descriptor")?;
        if lfd == channel_fd || lfd == broker_fd {
            return Err(SessionError::Format(
                "Invalid job lifetime descriptor".to_owned(),
            ));
        }
        Some(lfd)
    };

    watch_parent(parent_pid)?;

    let mut env = env_in.clone();
    ensure_nix_runtime_env(&mut env, Some(&paths.root));

    let reg = PackageRegistry::open(registry_dir)?;
    let identity = reg.identity(package)?;
    reg.authorize_job(i64::from(identity.uid), sha256, component)?;
    let apk = reg.launch_apk_with_env(package, sha256, &env)?;
    let report = inspect_apk_path_with_env(&apk, true, &env)?;
    if report.apk_sha256 != *sha256 || report.manifest.package != *package {
        return Err(SessionError::Format(
            "Registered job APK identity changed".to_owned(),
        ));
    }
    let allow_network = worker_network(&env);

    Ok(run_job(JobRunOptions {
        root: paths.root.clone(),
        host: paths.host.clone(),
        registry: registry_dir.to_path_buf(),
        apk,
        package: package.clone(),
        apk_sha256: sha256.clone(),
        component: component.clone(),
        channel_fd,
        broker_fd,
        lifetime_fd,
        timeout: None,
        package_uid: Some(identity.uid),
        sandbox: true,
        allow_network,
        environ: Some(env),
        echo_logs_to_stdio: true,
    })?)
}

/// Launches service, receiver, and job workers through the Rust CLI.
#[derive(Debug, Clone)]
pub struct RustWorkerSpawner {
    pub shiraz_root: Option<PathBuf>,
    pub env: BTreeMap<String, String>,
    pub work_base: PathBuf,
    pub cli_bin: Option<PathBuf>,
    pub(crate) offline: Arc<AtomicBool>,
    pub(crate) play: crate::launch_policy::SessionPolicies,
}

impl RustWorkerSpawner {
    pub fn new(
        shiraz_root: Option<PathBuf>,
        mut env: BTreeMap<String, String>,
        work_base: PathBuf,
    ) -> Self {
        if let Some(ref root) = shiraz_root {
            ensure_nix_runtime_env(&mut env, Some(root));
        }
        Self {
            play: crate::launch_policy::SessionPolicies::new(Some(&env)),
            shiraz_root,
            env,
            work_base,
            cli_bin: None,
            offline: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn with_cli_bin(mut self, cli_bin: PathBuf) -> Self {
        self.cli_bin = Some(cli_bin);
        self
    }

    pub fn resolve_cli_bin(&self) -> Option<PathBuf> {
        if let Some(ref explicit) = self.cli_bin
            && explicit.is_file()
        {
            return Some(explicit.clone());
        }
        resolve_worker_cli(self.shiraz_root.as_deref(), &self.env)
    }
}

pub(crate) fn resolve_worker_cli(
    root: Option<&Path>,
    env: &BTreeMap<String, String>,
) -> Option<PathBuf> {
    if let Some(env_cli) = env
        .get("SHIRAZ_WORKER_CLI")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_file())
    {
        return Some(env_cli);
    }
    if let Some(proc_cli) = std::env::var_os("SHIRAZ_WORKER_CLI")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_file())
    {
        return Some(proc_cli);
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(sib) = exe.parent().map(|d| d.join("shiraz-cli"))
            && sib.is_file()
        {
            return Some(sib);
        }
        if let Some(parent_sib) = exe
            .parent()
            .and_then(|d| d.parent())
            .map(|d| d.join("shiraz-cli"))
            && parent_sib.is_file()
        {
            return Some(parent_sib);
        }
    }
    // When invoked via an explicit dynamic loader (e.g. NixOS ld-linux-*.so.*),
    // current_exe() points to the loader rather than shiraz-daemon; resolve relative
    // to shiraz_root / SHIRAZ_HOME.
    let root_cand = root.map(Path::to_path_buf).or_else(|| {
        env.get("SHIRAZ_HOME")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    });
    if let Some(root) = root_cand {
        for rel in ["bin-rust/shiraz-cli", "bin/shiraz-cli"] {
            let cand = root.join(rel);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

struct RustChildWorkerHandle {
    child: Child,
    cached_status: Option<i32>,
}

fn status_to_code(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status
        .code()
        .unwrap_or_else(|| status.signal().map_or(1, |s| -s))
}

impl WorkerHandle for RustChildWorkerHandle {
    fn pid(&self) -> Option<u32> {
        Some(self.child.id())
    }

    fn try_wait(&mut self) -> BrokerResult<Option<i32>> {
        if let Some(code) = self.cached_status {
            return Ok(Some(code));
        }
        if let Some(status) = self.child.try_wait()? {
            let code = status_to_code(status);
            self.cached_status = Some(code);
            return Ok(Some(code));
        }
        Ok(None)
    }

    fn wait_timeout(&mut self, timeout: Duration) -> BrokerResult<Option<i32>> {
        if let Some(code) = self.cached_status {
            return Ok(Some(code));
        }
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(code) = self.try_wait()? {
                return Ok(Some(code));
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(10).min(deadline - now));
        }
    }

    fn kill_group(&mut self) -> BrokerResult<()> {
        let pid_raw = i32::try_from(self.child.id())
            .map_err(|_| BrokerError::Runtime("Invalid child pid".to_owned()))?;
        if let Some(pid) = rustix::process::Pid::from_raw(pid_raw) {
            match rustix::process::kill_process_group(pid, rustix::process::Signal::KILL) {
                Ok(()) => {}
                Err(rustix::io::Errno::SRCH) => {}
                Err(e) => {
                    return Err(BrokerError::Io(std::io::Error::from_raw_os_error(
                        e.raw_os_error(),
                    )));
                }
            }
        }
        Ok(())
    }
}

fn subcommand_for_spec(spec: &WorkerSpawnSpec) -> Option<&'static str> {
    match (spec.worker_kind.as_str(), spec.worker_module.as_str()) {
        ("service", _) | (_, "shiraz.service_worker") => Some("service-worker"),
        ("receiver", _) | (_, "shiraz.receiver_worker") => Some("receiver-worker"),
        ("job", _) | (_, "shiraz.job_worker") => Some("job-worker"),
        _ => None,
    }
}

impl WorkerSpawner for RustWorkerSpawner {
    fn spawn(&self, spec: WorkerSpawnSpec) -> BrokerResult<Box<dyn WorkerHandle>> {
        let Some(cli_path) = self.resolve_cli_bin() else {
            return Err(BrokerError::Runtime(
                "Rust worker requires shiraz-cli".into(),
            ));
        };
        let Some(subcmd) = subcommand_for_spec(&spec) else {
            return Err(BrokerError::Runtime(format!(
                "Unsupported worker kind: {}",
                spec.worker_kind
            )));
        };

        ensure_private_dir(&self.work_base).map_err(|e| BrokerError::Runtime(e.to_string()))?;
        let log_dir = self
            .work_base
            .join(format!("{}-{}", spec.worker_kind, random_hex_16()?));
        ensure_private_dir(&log_dir).map_err(|e| BrokerError::Runtime(e.to_string()))?;

        let stdout_file = File::create(log_dir.join("stdout.log"))?;
        let stderr_file = File::create(log_dir.join("stderr.log"))?;

        let control_num = spec.control_fd.as_raw_fd();
        let session_num = spec.session_fd.as_raw_fd();
        let lifetime_num = spec.lifetime_fd.as_ref().map(|f| f.as_raw_fd());

        // The standalone CLI is static. Its loader is only for ART.
        let mut cmd = if !cfg!(target_feature = "crt-static")
            && let Some(loader) = self
                .env
                .get("SHIRAZ_RUNTIME_LOADER")
                .filter(|s| !s.is_empty() && Path::new(s.as_str()).is_file())
        {
            let mut c = Command::new(loader);
            if let Some(lib_path) = self
                .env
                .get("SHIRAZ_PREPEND_LIBRARY_PATH")
                .filter(|s| !s.is_empty())
            {
                c.arg("--library-path").arg(lib_path);
            }
            c.arg(&cli_path);
            c
        } else {
            Command::new(&cli_path)
        };
        cmd.arg(subcmd)
            .arg(&spec.registry_root)
            .arg(&spec.package)
            .arg(&spec.apk_sha256)
            .arg(&spec.component)
            .arg(control_num.to_string())
            .arg(session_num.to_string());

        if let Some(ppid) = spec.parent_pid {
            cmd.arg(ppid.to_string());
            cmd.arg(lifetime_num.unwrap_or(-1).to_string());
        }

        if !self.env.is_empty() {
            cmd.env_clear();
            cmd.envs(&self.env);
        }
        let has_wl = self
            .env
            .get("WAYLAND_DISPLAY")
            .is_some_and(|v| !v.is_empty());
        if !has_wl
            && let Some(rt_dir) = self
                .env
                .get("XDG_RUNTIME_DIR")
                .filter(|v| !v.is_empty())
                .cloned()
                .or_else(|| {
                    std::env::var("XDG_RUNTIME_DIR")
                        .ok()
                        .filter(|v| !v.is_empty())
                })
            && let Ok(entries) = std::fs::read_dir(&rt_dir)
        {
            let mut newest: Option<(std::time::SystemTime, String)> = None;
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("wayland-")
                    && !name.ends_with(".lock")
                    && let Ok(meta) = entry.metadata()
                    && let Ok(mt) = meta.modified()
                    && newest.as_ref().is_none_or(|(prev, _)| mt > *prev)
                {
                    newest = Some((mt, name));
                }
            }
            if let Some((_, sock)) = newest {
                cmd.env("WAYLAND_DISPLAY", sock);
            }
        }
        if let Some(ref root) = self.shiraz_root {
            if root.is_dir() {
                cmd.current_dir(root);
            }
            if root.join("VERSION").is_file() && !self.env.contains_key("SHIRAZ_HOME") {
                cmd.env("SHIRAZ_HOME", root);
            }
        }
        if self.offline.load(Ordering::Acquire) {
            cmd.env("SHIRAZ_WORKER_NETWORK", "0");
        }
        let play = self.play.worker(&spec.package, &spec.apk_sha256);
        cmd.env(
            shiraz_play_services::POLICY_VAR,
            if play == shiraz_play_services::Policy::Local {
                "1"
            } else {
                "0"
            },
        );
        cmd.env_remove("SHIRAZ_BROKER_FD");
        cmd.env_remove("SHIRAZ_LAUNCHER_APPS");
        cmd.env_remove("SHIRAZ_LAUNCHER_INBOX");

        cmd.stdin(Stdio::null());
        cmd.stdout(Stdio::from(stdout_file));
        cmd.stderr(Stdio::from(stderr_file));

        let mut pass_fds = vec![control_num, session_num];
        if let Some(lfd) = lifetime_num {
            pass_fds.push(lfd);
        }

        // SAFETY: Runs post-fork, pre-exec in child process; only calls async-signal-safe
        // `setsid` and `fcntl(F_GETFD/F_SETFD)` on the pre-collected `pass_fds` list.
        unsafe {
            cmd.pre_exec(move || {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                for &fd in &pass_fds {
                    let flags = libc::fcntl(fd, libc::F_GETFD);
                    if flags == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) == -1 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }

        let child = cmd.spawn()?;
        drop(spec.control_fd);
        drop(spec.session_fd);
        drop(spec.lifetime_fd);

        Ok(Box::new(RustChildWorkerHandle {
            child,
            cached_status: None,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shiraz_play_services::POLICY_VAR;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixStream;

    #[test]
    fn child_process_sees_only_its_active_policy() {
        let temp = tempfile::tempdir().unwrap();
        let cli = temp.path().join("worker");
        std::fs::write(&cli,"#!/bin/sh\ncase \"$SHIRAZ_INTERNAL_GOOGLE_SERVICES\" in\n0) exit 10;;\n1) exit 11;;\n*) exit 12;;\nesac\n").unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
        let mut spawner = RustWorkerSpawner::new(None, BTreeMap::new(), temp.path().join("logs"))
            .with_cli_bin(cli);
        // A stale marker inherited from a parent must be overwritten for every worker.
        let enabled = BTreeMap::from([(POLICY_VAR.to_owned(), "1".into())]);
        spawner.env = enabled.clone();
        let digest = "f".repeat(64);
        let spawn = |kind: &str, package: &str, sha: &str| {
            let (_ctrl, ctrl) = UnixStream::pair().unwrap();
            let (_sess, sess) = UnixStream::pair().unwrap();
            spawner
                .spawn(WorkerSpawnSpec {
                    worker_kind: kind.into(),
                    worker_module: String::new(),
                    registry_root: temp.path().to_owned(),
                    package: package.into(),
                    apk_sha256: sha.into(),
                    component: "app.Component".into(),
                    control_fd: ctrl.into(),
                    session_fd: sess.into(),
                    parent_pid: None,
                    lifetime_fd: None,
                })
                .unwrap()
                .wait_timeout(Duration::from_secs(5))
                .unwrap()
                .unwrap()
        };
        assert_eq!(spawn("service", "app", &digest), 10);
        let grant = spawner
            .play
            .acquire(
                "first",
                "app",
                &digest,
                Some(&enabled),
                &mut BTreeMap::new(),
            )
            .unwrap();
        for kind in ["service", "receiver", "job"] {
            assert_eq!(spawn(kind, "app", &digest), 11);
            assert_eq!(spawn(kind, "other", &digest), 10);
            assert_eq!(spawn(kind, "app", &"e".repeat(64)), 10);
        }
        drop(grant);
        assert_eq!(spawn("receiver", "app", &digest), 10);
    }
}
