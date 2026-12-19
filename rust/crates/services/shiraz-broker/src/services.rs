// SPDX-License-Identifier: GPL-3.0-only
//! `ServiceProcess`, `ServiceStartState`, binary control frames (`!I`..`!III`),
//! and `WorkerSpawner` abstraction (`service_process.py`, `service_start_state.py`).

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use shiraz_platform::lock::ensure_private_dir;
use shiraz_registry::{PackageLease, PackageRegistry};
use shiraz_wire::base64;
use shiraz_wire::sync_dispatch::SyncDispatchClaim;
use tokio::sync::Mutex as AsyncMutex;

use crate::error::{BrokerError, Result, errno_to_io};
use crate::ipc::{
    DEFAULT_MAX_FRAME, dup_std_stream, random_hex_16, read_packet_sync, shutdown_fd,
    socketpair_cloexec, write_payload_sync,
};

pub const START_STATE_MAX_BYTES: usize = 32_768;
pub const START_STATE_MAX_STARTS: usize = 64;
pub const RESTART_DELAYS: [Duration; 3] = [
    Duration::from_millis(250),
    Duration::from_millis(1000),
    Duration::from_millis(4000),
];

static NEXT_WORKER_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_STOP_TOKEN: AtomicU64 = AtomicU64::new(1);

pub fn next_worker_id() -> u64 {
    NEXT_WORKER_ID.fetch_add(1, Ordering::Relaxed)
}

pub fn next_stop_token() -> u64 {
    NEXT_STOP_TOKEN.fetch_add(1, Ordering::Relaxed)
}

pub fn isolated_service_process_name(package: &str, component: &str) -> String {
    let trimmed = component.trim_start_matches('.');
    let suffix = format!("isolated.{trimmed}");
    let candidate = format!("{package}:{suffix}");
    if !trimmed.is_empty() && candidate.len() <= 1024 && shiraz_types::is_valid_java_name(&suffix) {
        return candidate;
    }
    use sha2::Digest;
    let digest = sha2::Sha256::digest(component.as_bytes());
    let mut hex = String::with_capacity(32);
    for b in &digest[..16] {
        use std::fmt::Write;
        let _ = write!(hex, "{b:02x}");
    }
    format!("{package}:isolated.s{hex}")
}

pub fn resolve_service_process_name(package: &str, component: &str, service: &Value) -> String {
    let raw_proc = service
        .get("process")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(package);
    let is_isolated = match service.get("isolated") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => s.eq_ignore_ascii_case("true") || s == "1",
        _ => false,
    };
    if is_isolated && (raw_proc.is_empty() || raw_proc == package) {
        return isolated_service_process_name(package, component);
    }
    raw_proc.to_owned()
}

/// Process-local redelivery snapshots (`service_start_state.py`).
#[derive(Debug, Default, Clone)]
pub struct ServiceStartState {
    pub intents: BTreeMap<i32, Vec<u8>>,
    pub finished: i32,
}

impl ServiceStartState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn retain(&mut self, start_id: i32, encoded: &str) -> Result<()> {
        let max_enc = START_STATE_MAX_BYTES.div_ceil(3) * 4;
        if encoded.is_empty() || encoded.len() > max_enc {
            return Err(BrokerError::InvalidArgument(
                "Service redelivery snapshot size".to_owned(),
            ));
        }
        let raw = base64::decode_bounded(encoded, START_STATE_MAX_BYTES).map_err(|_| {
            BrokerError::InvalidArgument("Invalid service redelivery snapshot".to_owned())
        })?;
        if start_id <= self.finished {
            return Ok(());
        }
        if self.intents.contains_key(&start_id) {
            return Err(BrokerError::InvalidArgument(
                "Duplicate service redelivery snapshot".to_owned(),
            ));
        }
        let total_bytes: usize = self.intents.values().map(Vec::len).sum();
        if self.intents.len() >= START_STATE_MAX_STARTS
            || total_bytes + raw.len() > START_STATE_MAX_BYTES
        {
            return Err(BrokerError::InvalidArgument(
                "Service redelivery retention limit".to_owned(),
            ));
        }
        self.intents.insert(start_id, raw);
        Ok(())
    }

    pub fn finish(&mut self, start_id: i32) {
        self.finished = self.finished.max(start_id);
        self.intents.retain(|&k, _| k > self.finished);
    }

    pub fn clear(&mut self) {
        self.intents.clear();
    }

    pub fn restart_frame(&self) -> Result<Vec<u8>> {
        if self.intents.is_empty() {
            return Err(BrokerError::InvalidArgument(
                "No unfinished service intents".to_owned(),
            ));
        }
        let count = u32::try_from(self.intents.len())
            .map_err(|_| BrokerError::InvalidArgument("Too many service intents".to_owned()))?;
        let mut out = Vec::with_capacity(8 + self.intents.len() * 16);
        out.extend_from_slice(&2u32.to_be_bytes());
        out.extend_from_slice(&count.to_be_bytes());
        for (&start_id, raw) in &self.intents {
            let sid = u32::try_from(start_id)
                .map_err(|_| BrokerError::InvalidArgument("Invalid start_id".to_owned()))?;
            let len = u32::try_from(raw.len())
                .map_err(|_| BrokerError::InvalidArgument("Invalid intent length".to_owned()))?;
            out.extend_from_slice(&sid.to_be_bytes());
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(raw);
        }
        Ok(out)
    }
}

/// Specification passed to `WorkerSpawner::spawn` when launching a worker process.
pub struct WorkerSpawnSpec {
    pub worker_kind: String,
    pub worker_module: String,
    pub registry_root: PathBuf,
    pub package: String,
    pub apk_sha256: String,
    pub component: String,
    pub control_fd: OwnedFd,
    pub session_fd: OwnedFd,
    pub parent_pid: Option<u32>,
    pub lifetime_fd: Option<OwnedFd>,
}

/// Handle to a spawned worker process or test worker.
pub trait WorkerHandle: Send + Sync {
    fn pid(&self) -> Option<u32>;
    fn try_wait(&mut self) -> Result<Option<i32>>;
    fn wait_timeout(&mut self, timeout: Duration) -> Result<Option<i32>>;
    fn kill_group(&mut self) -> Result<()>;
}

/// Pluggable spawner for `service_worker`, `receiver_worker`, and `job_worker`.
pub trait WorkerSpawner: Send + Sync {
    fn spawn(&self, spec: WorkerSpawnSpec) -> Result<Box<dyn WorkerHandle>>;
}

/// Default POSIX process spawner (`setsid`, `killpg SIGKILL`, stripped broker env vars).
#[derive(Debug, Clone)]
pub struct CommandWorkerSpawner {
    pub python_executable: PathBuf,
    pub python_src_dir: Option<PathBuf>,
    pub work_root: Option<PathBuf>,
}

impl Default for CommandWorkerSpawner {
    fn default() -> Self {
        let python_exe = std::env::var_os("SHIRAZ_PYTHON")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/usr/bin/python3"));
        let src_dir = std::env::var_os("SHIRAZ_PYTHON_SRC").map(PathBuf::from);
        Self {
            python_executable: python_exe,
            python_src_dir: src_dir,
            work_root: None,
        }
    }
}

struct ChildWorkerHandle {
    child: Child,
    cached_status: Option<i32>,
}

impl WorkerHandle for ChildWorkerHandle {
    fn pid(&self) -> Option<u32> {
        Some(self.child.id())
    }

    fn try_wait(&mut self) -> Result<Option<i32>> {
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

    fn wait_timeout(&mut self, timeout: Duration) -> Result<Option<i32>> {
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

    fn kill_group(&mut self) -> Result<()> {
        let pid_raw = i32::try_from(self.child.id())
            .map_err(|_| BrokerError::Runtime("Invalid child pid".to_owned()))?;
        if let Some(pid) = rustix::process::Pid::from_raw(pid_raw) {
            match rustix::process::kill_process_group(pid, rustix::process::Signal::KILL) {
                Ok(()) => {}
                Err(rustix::io::Errno::SRCH) => {}
                Err(e) => return Err(BrokerError::Io(errno_to_io(e))),
            }
        }
        Ok(())
    }
}

fn status_to_code(status: std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status
        .code()
        .unwrap_or_else(|| status.signal().map_or(1, |s| -s))
}

fn find_rust_worker_subcommand(worker_kind: &str) -> Option<&'static str> {
    match worker_kind {
        "service" => Some("service-worker"),
        "receiver" => Some("receiver-worker"),
        "job" => Some("job-worker"),
        _ => None,
    }
}

fn find_sibling_rust_cli() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("SHIRAZ_WORKER_BIN") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    for name in ["shiraz-cli", "shiraz"] {
        let cand = dir.join(name);
        if cand.is_file() && cand != exe {
            return Some(cand);
        }
    }
    if exe.file_name().and_then(|s| s.to_str()) == Some("shiraz-cli") {
        return Some(exe);
    }
    None
}

impl WorkerSpawner for CommandWorkerSpawner {
    fn spawn(&self, spec: WorkerSpawnSpec) -> Result<Box<dyn WorkerHandle>> {
        let work_base = self
            .work_root
            .clone()
            .unwrap_or_else(|| spec.registry_root.join("workers"));
        ensure_private_dir(&work_base)?;
        let log_dir = work_base.join(format!("{}-{}", spec.worker_kind, random_hex_16()?));
        ensure_private_dir(&log_dir)?;

        let stdout_file = File::create(log_dir.join("stdout.log"))?;
        let stderr_file = File::create(log_dir.join("stderr.log"))?;

        let control_num = spec.control_fd.as_raw_fd();
        let session_num = spec.session_fd.as_raw_fd();
        let lifetime_num = spec.lifetime_fd.as_ref().map(|f| f.as_raw_fd());

        let force_python = std::env::var("SHIRAZ_USE_PYTHON_WORKERS")
            .is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        let rust_sub = if force_python {
            None
        } else {
            find_rust_worker_subcommand(&spec.worker_kind)
                .and_then(|sub| find_sibling_rust_cli().map(|bin| (bin, sub)))
        };

        let mut cmd = if let Some((cli_bin, sub)) = rust_sub {
            let mut c = Command::new(cli_bin);
            c.arg(sub);
            c
        } else {
            let mut c = Command::new(&self.python_executable);
            c.arg("-m").arg(&spec.worker_module);
            c
        };
        cmd.arg(&spec.registry_root)
            .arg(&spec.package)
            .arg(&spec.apk_sha256)
            .arg(&spec.component)
            .arg(control_num.to_string())
            .arg(session_num.to_string());

        if let Some(ppid) = spec.parent_pid {
            cmd.arg(ppid.to_string());
            cmd.arg(lifetime_num.unwrap_or(-1).to_string());
        }

        cmd.env_remove("SHIRAZ_BROKER_FD");
        cmd.env_remove("SHIRAZ_LAUNCHER_APPS");
        cmd.env_remove("SHIRAZ_LAUNCHER_INBOX");
        if let Some(ref src) = self.python_src_dir {
            let existing = std::env::var_os("PYTHONPATH").unwrap_or_default();
            let joined = if existing.is_empty() {
                src.as_os_str().to_os_string()
            } else {
                let mut s = src.as_os_str().to_os_string();
                s.push(":");
                s.push(existing);
                s
            };
            cmd.env("PYTHONPATH", joined);
        }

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

        // Hold OwnedFds across spawn(), then drop after spawn() succeeds or fails.
        let child = cmd.spawn()?;
        drop(spec.control_fd);
        drop(spec.session_fd);
        drop(spec.lifetime_fd);

        Ok(Box::new(ChildWorkerHandle {
            child,
            cached_status: None,
        }))
    }
}

/// A no-op / synthetic spawner helper for in-process testing using `OpenOptions::new()`? No,
/// tests provide real `WorkerSpawner` implementations that spawn a thread/task handling `control_fd` + `session_fd`.
#[allow(dead_code)]
fn _touch_open_options() -> OpenOptions {
    OpenOptions::new()
}

/// Callback used by `ServiceProcess` to open a broker session for a worker.
pub type SessionOpenFn =
    dyn Fn(&str, &str, Option<u64>, Option<&str>) -> Result<StdUnixStream> + Send + Sync;

#[derive(Debug)]
pub struct ServiceRuntimeMeta {
    pub closed: bool,
    pub cleanup_complete: bool,
    pub references: usize,
    pub started: bool,
    pub start_state: ServiceStartState,
    pub last_finished_start_id: i32,
    pub last_start_id: i32,
    pub last_start_ticket: i64,
    pub last_accepted_start_id: i32,
    pub restart_attempt: usize,
    pub restart_permit_used: bool,
    pub restart_mode: Option<u8>,
    pub restart_suppressed: bool,
    pub restart_stop_token: Option<u64>,
}

/// Host-managed worker process (`service_process.py`, `receiver_process.py`).
pub struct ServiceProcess {
    pub id: u64,
    pub key: (String, String, String),
    pub service: Value,
    pub worker_kind: &'static str,
    pub meta: std::sync::Mutex<ServiceRuntimeMeta>,
    io_lock: AsyncMutex<()>,
    endpoint: StdUnixStream,
    control: std::sync::Mutex<Option<StdUnixStream>>,
    process: std::sync::Mutex<Option<Box<dyn WorkerHandle>>>,
    lease: std::sync::Mutex<Option<PackageLease>>,
    closed_flag: AtomicBool,
}

impl ServiceProcess {
    /// Spawns a shared service worker (`ServiceProcess`).
    pub fn spawn_service(
        registry: &PackageRegistry,
        spawner: &dyn WorkerSpawner,
        open_session: &SessionOpenFn,
        service: Value,
    ) -> Result<Arc<Self>> {
        Self::spawn_service_with_abort(registry, spawner, open_session, || {}, service)
    }

    /// Spawns a shared service worker (`ServiceProcess`), invoking `abort_session` synchronously
    /// if `spawner.spawn` (or setup after `open_session`) fails.
    pub fn spawn_service_with_abort(
        registry: &PackageRegistry,
        spawner: &dyn WorkerSpawner,
        open_session: &SessionOpenFn,
        abort_session: impl FnOnce(),
        service: Value,
    ) -> Result<Arc<Self>> {
        Self::spawn_inner(
            registry,
            spawner,
            open_session,
            abort_session,
            service,
            "service",
            "shiraz.service_worker",
            None,
            true,
            None,
            None,
            || Ok(()),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn spawn_inner(
        registry: &PackageRegistry,
        spawner: &dyn WorkerSpawner,
        open_session: &SessionOpenFn,
        abort_session: impl FnOnce(),
        service: Value,
        worker_kind: &'static str,
        worker_module: &'static str,
        lifetime: Option<Duration>,
        service_session: bool,
        parent_pid: Option<u32>,
        lifetime_fd: Option<OwnedFd>,
        authorize_fn: impl FnOnce() -> Result<()>,
    ) -> Result<Arc<Self>> {
        let pkg = service["package"]
            .as_str()
            .ok_or_else(|| BrokerError::InvalidArgument("Missing service package".to_owned()))?
            .to_owned();
        let sha = service["apk_sha256"]
            .as_str()
            .ok_or_else(|| BrokerError::InvalidArgument("Missing service sha256".to_owned()))?
            .to_owned();
        let comp = service["component"]
            .as_str()
            .ok_or_else(|| BrokerError::InvalidArgument("Missing service component".to_owned()))?
            .to_owned();
        let proc_name = resolve_service_process_name(&pkg, &comp, &service);

        let id = next_worker_id();
        let (control, endpoint) = socketpair_cloexec()?;
        let lease = registry.lease(&pkg, &sha)?;
        authorize_fn()?;

        let session_stream = open_session(
            &pkg,
            &sha,
            if service_session { Some(id) } else { None },
            Some(&proc_name),
        )?;

        let control_dup = match dup_std_stream(&control) {
            Ok(d) => d,
            Err(err) => {
                drop(session_stream);
                abort_session();
                shutdown_fd(control.as_fd());
                shutdown_fd(endpoint.as_fd());
                drop(lease);
                return Err(err);
            }
        };
        let spec = WorkerSpawnSpec {
            worker_kind: worker_kind.to_owned(),
            worker_module: worker_module.to_owned(),
            registry_root: registry.root().to_path_buf(),
            package: pkg.clone(),
            apk_sha256: sha.clone(),
            component: comp.clone(),
            control_fd: OwnedFd::from(control),
            session_fd: OwnedFd::from(session_stream),
            parent_pid,
            lifetime_fd,
        };

        let child = match spawner.spawn(spec) {
            Ok(c) => c,
            Err(err) => {
                abort_session();
                shutdown_fd(control_dup.as_fd());
                shutdown_fd(endpoint.as_fd());
                drop(lease);
                return Err(err);
            }
        };

        let proc_arc = Arc::new(Self {
            id,
            key: (pkg, sha, comp),
            service,
            worker_kind,
            meta: std::sync::Mutex::new(ServiceRuntimeMeta {
                closed: false,
                cleanup_complete: false,
                references: 0,
                started: false,
                start_state: ServiceStartState::new(),
                last_finished_start_id: 0,
                last_start_id: 0,
                last_start_ticket: 0,
                last_accepted_start_id: 0,
                restart_attempt: 0,
                restart_permit_used: false,
                restart_mode: None,
                restart_suppressed: false,
                restart_stop_token: None,
            }),
            io_lock: AsyncMutex::new(()),
            endpoint,
            control: std::sync::Mutex::new(Some(control_dup)),
            process: std::sync::Mutex::new(Some(child)),
            lease: std::sync::Mutex::new(Some(lease)),
            closed_flag: AtomicBool::new(false),
        });

        // Spawn reaper thread for ServiceProcess / ReceiverProcess (JobProcess runs its own reaper).
        if parent_pid.is_none() {
            let weak = Arc::downgrade(&proc_arc);
            std::thread::Builder::new()
                .name(format!("shiraz-{worker_kind}-reap"))
                .spawn(move || {
                    let Some(proc_ref) = weak.upgrade() else {
                        return;
                    };
                    let deadline = lifetime.map(|l| Instant::now() + l);
                    loop {
                        if proc_ref.closed_flag.load(Ordering::Acquire) {
                            break;
                        }
                        let done = {
                            let mut guard = match proc_ref.process.lock() {
                                Ok(g) => g,
                                Err(_) => break,
                            };
                            match guard.as_mut() {
                                Some(child) => match child.try_wait() {
                                    Ok(Some(_)) => true,
                                    Ok(None) => false,
                                    Err(_) => true,
                                },
                                None => true,
                            }
                        };
                        if done {
                            break;
                        }
                        if let Some(dl) = deadline {
                            let now = Instant::now();
                            if now >= dl {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(50).min(dl - now));
                        } else {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    }
                    if let Ok(mut ctrl) = proc_ref.control.lock()
                        && let Some(ref s) = *ctrl
                    {
                        shutdown_fd(s.as_fd());
                        let _ = ctrl.take();
                    }
                    let _ = proc_ref.close_blocking();
                })
                .ok();
        }

        Ok(proc_arc)
    }

    pub fn is_closed(&self) -> bool {
        self.closed_flag.load(Ordering::Acquire)
    }

    pub fn is_alive(&self) -> bool {
        if self.is_closed() {
            return false;
        }
        let Ok(mut guard) = self.process.lock() else {
            return false;
        };
        match guard.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => false,
        }
    }

    pub fn dup_endpoint(&self) -> Result<StdUnixStream> {
        dup_std_stream(&self.endpoint)
    }

    pub fn take_control(&self) -> Option<StdUnixStream> {
        self.control.lock().ok().and_then(|mut g| g.take())
    }

    pub fn wait_child_timeout(&self, timeout: Duration) -> Result<Option<i32>> {
        let deadline = Instant::now() + timeout;
        loop {
            {
                let mut guard = self
                    .process
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Process lock poisoned".to_owned()))?;
                match guard.as_mut() {
                    Some(child) => {
                        if let Some(code) = child.try_wait()? {
                            return Ok(Some(code));
                        }
                    }
                    None => return Ok(Some(0)),
                }
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            std::thread::sleep(Duration::from_millis(10).min(deadline - now));
        }
    }

    pub async fn open_endpoint(&self, caller_uid: u32) -> Result<StdUnixStream> {
        self.open_endpoint_inner(caller_uid, false, None, None)
            .await
    }

    pub async fn open_start_endpoint(&self, caller_uid: u32, ticket: i64) -> Result<StdUnixStream> {
        if !(1..=i64::MAX).contains(&ticket) {
            return Err(BrokerError::InvalidArgument(
                "Invalid service start ticket".to_owned(),
            ));
        }
        self.open_endpoint_inner(caller_uid, false, Some(ticket), None)
            .await
    }

    pub async fn open_authenticator_endpoint(&self, caller_uid: u32) -> Result<StdUnixStream> {
        self.open_endpoint_inner(caller_uid, true, None, None).await
    }

    pub async fn open_add_account_endpoint(
        &self,
        caller_uid: u32,
        caller_package: &str,
        account_type: &str,
    ) -> Result<StdUnixStream> {
        if caller_package.is_empty()
            || caller_package.len() > 1024
            || !is_valid_caller_pkg_for_add_account(caller_package)
            || account_type.is_empty()
            || account_type.chars().count() > 1024
            || account_type.contains('\0')
        {
            return Err(BrokerError::InvalidArgument(
                "Invalid account-add admission identity".to_owned(),
            ));
        }
        let pkg_bytes = caller_package.as_bytes();
        let type_bytes = account_type.as_bytes();
        let mut payload = Vec::with_capacity(8 + pkg_bytes.len() + type_bytes.len());
        payload.extend_from_slice(&(pkg_bytes.len() as u32).to_be_bytes());
        payload.extend_from_slice(pkg_bytes);
        payload.extend_from_slice(&(type_bytes.len() as u32).to_be_bytes());
        payload.extend_from_slice(type_bytes);
        self.open_endpoint_inner(caller_uid, false, None, Some(payload))
            .await
    }

    async fn open_endpoint_inner(
        &self,
        caller_uid: u32,
        authenticator: bool,
        start_ticket: Option<i64>,
        account_add: Option<Vec<u8>>,
    ) -> Result<StdUnixStream> {
        if !(10_000..=19_999).contains(&caller_uid) {
            return Err(BrokerError::InvalidArgument(
                "Invalid service caller UID".to_owned(),
            ));
        }
        let _io_guard = self.io_lock.lock().await;
        if self.is_closed() {
            return Err(BrokerError::InvalidArgument(
                "Service worker already exited".to_owned(),
            ));
        }
        let (peer, client) = socketpair_cloexec()?;
        let mut payload = if let Some(ref extra) = account_add {
            if authenticator || start_ticket.is_some() {
                return Err(BrokerError::InvalidArgument(
                    "Conflicting account-add admission".to_owned(),
                ));
            }
            let mut buf = Vec::with_capacity(12 + extra.len());
            buf.extend_from_slice(&4u32.to_be_bytes());
            buf.extend_from_slice(&1u32.to_be_bytes());
            buf.extend_from_slice(&caller_uid.to_be_bytes());
            buf.extend_from_slice(extra);
            buf
        } else if let Some(ticket) = start_ticket {
            let mut buf = Vec::with_capacity(16);
            buf.extend_from_slice(&caller_uid.to_be_bytes());
            buf.extend_from_slice(&2u32.to_be_bytes());
            buf.extend_from_slice(&(ticket as u64).to_be_bytes());
            buf
        } else if authenticator {
            let mut buf = Vec::with_capacity(8);
            buf.extend_from_slice(&caller_uid.to_be_bytes());
            buf.extend_from_slice(&1u32.to_be_bytes());
            buf
        } else {
            caller_uid.to_be_bytes().to_vec()
        };
        let _ = &mut payload;

        let mut expected = serde_json::Map::new();
        expected.insert("uid".to_owned(), Value::Number(caller_uid.into()));
        if authenticator {
            expected.insert("authenticator".to_owned(), Value::Bool(true));
        }
        if let Some(ticket) = start_ticket {
            expected.insert("start_ticket".to_owned(), Value::Number(ticket.into()));
        }
        if account_add.is_some() {
            expected.insert("account_add".to_owned(), Value::Bool(true));
        }
        let expected_val = Value::Object(expected);

        let ep = dup_std_stream(&self.endpoint)?;
        let ack = tokio::task::spawn_blocking(move || -> Result<Value> {
            write_payload_sync(&ep, &payload, &[peer.as_fd()], DEFAULT_MAX_FRAME)?;
            drop(peer);
            let (ack, _) = read_packet_sync(&ep, Some(Duration::from_secs(10)), 0)?;
            Ok(ack)
        })
        .await
        .map_err(|e| BrokerError::Runtime(e.to_string()))??;

        if ack != expected_val {
            return Err(BrokerError::InvalidArgument(
                "Invalid service admission acknowledgement".to_owned(),
            ));
        }
        Ok(client)
    }

    pub async fn restart_sticky(&self) -> Result<()> {
        let _io_guard = self.io_lock.lock().await;
        if self.is_closed() {
            return Err(BrokerError::InvalidArgument(
                "Service worker already exited".to_owned(),
            ));
        }
        let ep = dup_std_stream(&self.endpoint)?;
        let reply = tokio::task::spawn_blocking(move || -> Result<Value> {
            let payload = 1u32.to_be_bytes();
            write_payload_sync(&ep, &payload, &[], DEFAULT_MAX_FRAME)?;
            let (reply, _) = read_packet_sync(&ep, Some(Duration::from_secs(10)), 0)?;
            Ok(reply)
        })
        .await
        .map_err(|e| BrokerError::Runtime(e.to_string()))??;
        if reply != json!({"restart_queued": true}) {
            return Err(BrokerError::InvalidArgument(
                "Sticky service restart rejected".to_owned(),
            ));
        }
        Ok(())
    }

    pub async fn restart_redelivery(&self, frame: Vec<u8>) -> Result<()> {
        let _io_guard = self.io_lock.lock().await;
        if self.is_closed() {
            return Err(BrokerError::InvalidArgument(
                "Service worker already exited".to_owned(),
            ));
        }
        let ep = dup_std_stream(&self.endpoint)?;
        let reply = tokio::task::spawn_blocking(move || -> Result<Value> {
            write_payload_sync(&ep, &frame, &[], DEFAULT_MAX_FRAME)?;
            let (reply, _) = read_packet_sync(&ep, Some(Duration::from_secs(10)), 0)?;
            Ok(reply)
        })
        .await
        .map_err(|e| BrokerError::Runtime(e.to_string()))??;
        if reply != json!({"restart_queued": true}) {
            return Err(BrokerError::InvalidArgument(
                "Service redelivery restart rejected".to_owned(),
            ));
        }
        Ok(())
    }

    pub async fn dispatch_sync(
        &self,
        claim: &SyncDispatchClaim,
        adapter_sha256: &str,
    ) -> Result<StdUnixStream> {
        let claim_key = (
            claim.adapter.package.as_str(),
            adapter_sha256,
            claim.adapter.component.as_str(),
        );
        if (claim_key.0, claim_key.1, claim_key.2)
            != (
                self.key.0.as_str(),
                self.key.1.as_str(),
                self.key.2.as_str(),
            )
        {
            return Err(BrokerError::Permission(
                "Sync dispatch generation mismatch".to_owned(),
            ));
        }
        let payload = claim
            .encode()
            .map_err(|e| BrokerError::InvalidArgument(e.to_string()))?;

        let _io_guard = self.io_lock.lock().await;
        if self.is_closed() {
            return Err(BrokerError::InvalidArgument(
                "Sync worker already exited".to_owned(),
            ));
        }
        let (worker, result) = socketpair_cloexec()?;
        let ep = dup_std_stream(&self.endpoint)?;
        let reply = tokio::task::spawn_blocking(move || -> Result<Value> {
            write_payload_sync(&ep, &payload, &[worker.as_fd()], DEFAULT_MAX_FRAME)?;
            drop(worker);
            let (reply, _) = read_packet_sync(&ep, Some(Duration::from_secs(10)), 0)?;
            Ok(reply)
        })
        .await
        .map_err(|e| BrokerError::Runtime(e.to_string()))??;

        if reply != json!({"sync_admitted": true}) {
            return Err(BrokerError::InvalidArgument(
                "Sync dispatch admission rejected".to_owned(),
            ));
        }
        Ok(result)
    }

    pub fn close_blocking(&self) -> Result<()> {
        if let Ok(meta) = self.meta.lock()
            && meta.cleanup_complete
        {
            return Ok(());
        }
        self.closed_flag.store(true, Ordering::Release);
        if let Ok(mut meta) = self.meta.lock() {
            meta.closed = true;
        }
        shutdown_fd(self.endpoint.as_fd());
        if let Ok(mut ctrl) = self.control.lock()
            && let Some(ref s) = *ctrl
        {
            shutdown_fd(s.as_fd());
            let _ = ctrl.take();
        }

        let mut killed_group = false;
        let exit_res = {
            let mut guard = self
                .process
                .lock()
                .map_err(|_| BrokerError::Runtime("Process lock poisoned".to_owned()))?;
            if let Some(child) = guard.as_mut() {
                match child.wait_timeout(Duration::from_secs(3))? {
                    Some(code) => Some(code),
                    None => {
                        let _ = child.kill_group();
                        killed_group = true;
                        child.wait_timeout(Duration::from_secs(3))?
                    }
                }
            } else {
                Some(0)
            }
        };

        if let Some(code) = exit_res
            && code != 0
            && !killed_group
            && let Ok(mut guard) = self.process.lock()
            && let Some(child) = guard.as_mut()
        {
            let _ = child.kill_group();
        }

        if exit_res.is_none() {
            return Err(BrokerError::Runtime(
                "Worker process did not terminate".to_owned(),
            ));
        }
        if let Ok(mut lease_guard) = self.lease.lock() {
            let _ = lease_guard.take();
        }
        if let Ok(mut meta) = self.meta.lock() {
            meta.cleanup_complete = true;
        }
        Ok(())
    }

    pub async fn close(&self) -> Result<()> {
        // Run blocking process waits on Tokio blocking pool so reactor never stalls.
        // We duplicate/reference via raw close_blocking on a cloned Arc if caller has Arc,
        // or wait directly when called from Arc<ServiceProcess>::close_arc().
        self.close_blocking()
    }

    pub async fn close_arc(self: &Arc<Self>) -> Result<()> {
        let this = Arc::clone(self);
        tokio::task::spawn_blocking(move || this.close_blocking())
            .await
            .map_err(|e| BrokerError::Runtime(e.to_string()))?
    }
}

fn is_valid_caller_pkg_for_add_account(s: &str) -> bool {
    let mut bytes = s.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return false;
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
}
