// SPDX-License-Identifier: GPL-3.0-only
//! Launch handles, completion records, `session_exit_status`, and `HostSessionOptions`.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Child;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use shiraz_art::WarmArtPool;
use shiraz_registry::PackageIdentity;

use crate::error::Result;
use crate::process_control::ProcessController;

pub const MAX_HOST_APPS: usize = 16;
pub const MAX_COMPLETED_BACKLOG: usize = 256;

pub const SCRUBBED_SESSION_ENV: [&str; 10] = [
    "SHIRAZ_BROKER_FD",
    "SHIRAZ_PACKAGE_UID",
    "SHIRAZ_SERVICE_CALLER_UID",
    "SHIRAZ_LAUNCHER_APPS",
    "SHIRAZ_LAUNCHER_INBOX",
    "SHIRAZ_LIVE_INPUT",
    "SHIRAZ_EMBED_FRAME",
    "SHIRAZ_PROCESS_CONTROL_FD",
    "SHIRAZ_ACTIVITY_FD",
    "SHIRAZ_ACTIVITY_CALLER_UID",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletionRecord {
    pub package: String,
    pub process_name: String,
    pub launch_id: Option<String>,
    pub exit_status: i32,
    pub stdout: String,
    pub stderr: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub termination_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionResult {
    pub work: String,
    pub apps: Vec<CompletionRecord>,
}

/// Returns `0` iff every app exited `0` or `-9` (`SIGKILL`) with `termination_reason == "package_request"`,
/// else `1` (`host_session.py:26-37`).
pub fn session_exit_status(result: &SessionResult) -> i32 {
    let any_failure = result.apps.iter().any(|app| {
        app.exit_status != 0
            && !(app.exit_status == -9
                && app.termination_reason.as_deref() == Some("package_request"))
    });
    i32::from(any_failure)
}

/// Abstract process handle allowing `HostSession` to manage real `std::process::Child` workers
/// as well as synthetic handles in unit/parity tests.
pub trait LaunchHandle: Send + Sync {
    fn pid(&self) -> u32;
    fn poll(&self) -> Result<Option<i32>>;
    fn wait(&self) -> Result<i32>;
    fn wait_timeout(&self, timeout: Duration) -> Result<Option<i32>>;
    fn signal_group_term(&self) -> Result<()>;
    fn signal_group_kill(&self) -> Result<()>;
}

/// Real OS `Child` wrapper using `rustix::process::kill_process_group` for group signaling.
///
/// `poll()` uses `try_lock()` and `cached_status` so it never blocks behind a reaper thread
/// waiting in `wait()`, and `wait()` populates `cached_status` + notifies the `Condvar` before
/// releasing `child`.
pub struct ChildLaunchHandle {
    pid: u32,
    child: std::sync::Mutex<Child>,
    status: (std::sync::Mutex<Option<i32>>, std::sync::Condvar),
}

impl ChildLaunchHandle {
    pub fn new(child: Child) -> Self {
        let pid = child.id();
        Self {
            pid,
            child: std::sync::Mutex::new(child),
            status: (std::sync::Mutex::new(None), std::sync::Condvar::new()),
        }
    }

    fn status_to_code(status: std::process::ExitStatus) -> i32 {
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

    fn cached_exit(&self) -> Result<Option<i32>> {
        let guard = self.status.0.lock().map_err(|_| {
            crate::error::SessionError::Runtime("Child status lock poisoned".into())
        })?;
        Ok(*guard)
    }

    fn record_status(&self, code: i32) -> Result<i32> {
        let (mu, cv) = &self.status;
        let mut guard = mu.lock().map_err(|_| {
            crate::error::SessionError::Runtime("Child status lock poisoned".into())
        })?;
        if let Some(existing) = *guard {
            return Ok(existing);
        }
        *guard = Some(code);
        cv.notify_all();
        Ok(code)
    }
}

impl LaunchHandle for ChildLaunchHandle {
    fn pid(&self) -> u32 {
        self.pid
    }

    fn poll(&self) -> Result<Option<i32>> {
        if let Some(code) = self.cached_exit()? {
            return Ok(Some(code));
        }
        let mut child = match self.child.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::WouldBlock) => return Ok(None),
            Err(std::sync::TryLockError::Poisoned(_)) => {
                return Err(crate::error::SessionError::Runtime(
                    "Child lock poisoned".into(),
                ));
            }
        };
        if let Some(code) = self.cached_exit()? {
            return Ok(Some(code));
        }
        if let Some(status) = child.try_wait()? {
            let code = Self::status_to_code(status);
            return Ok(Some(self.record_status(code)?));
        }
        Ok(None)
    }

    fn wait(&self) -> Result<i32> {
        if let Some(code) = self.cached_exit()? {
            return Ok(code);
        }
        let mut child = self
            .child
            .lock()
            .map_err(|_| crate::error::SessionError::Runtime("Child lock poisoned".into()))?;
        if let Some(code) = self.cached_exit()? {
            return Ok(code);
        }
        let status = child.wait()?;
        let code = Self::status_to_code(status);
        self.record_status(code)
    }

    fn wait_timeout(&self, timeout: Duration) -> Result<Option<i32>> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(code) = self.poll()? {
                return Ok(Some(code));
            }
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return Ok(None);
            }
            let (mu, cv) = &self.status;
            let guard = mu.lock().map_err(|_| {
                crate::error::SessionError::Runtime("Child status lock poisoned".into())
            })?;
            if let Some(code) = *guard {
                return Ok(Some(code));
            }
            let _ = cv
                .wait_timeout(guard, rem.min(Duration::from_millis(10)))
                .map_err(|_| {
                    crate::error::SessionError::Runtime("Child status lock poisoned".into())
                })?;
        }
    }

    fn signal_group_term(&self) -> Result<()> {
        #[cfg(unix)]
        {
            if let Ok(raw) = i32::try_from(self.pid)
                && let Some(p) = rustix::process::Pid::from_raw(raw)
                && let Err(err) =
                    rustix::process::kill_process_group(p, rustix::process::Signal::TERM)
                && err != rustix::io::Errno::SRCH
            {
                return Err(std::io::Error::from_raw_os_error(err.raw_os_error()).into());
            }
        }
        Ok(())
    }

    fn signal_group_kill(&self) -> Result<()> {
        #[cfg(unix)]
        {
            if let Ok(raw) = i32::try_from(self.pid)
                && let Some(p) = rustix::process::Pid::from_raw(raw)
                && let Err(err) =
                    rustix::process::kill_process_group(p, rustix::process::Signal::KILL)
                && err != rustix::io::Errno::SRCH
            {
                return Err(std::io::Error::from_raw_os_error(err.raw_os_error()).into());
            }
        }
        Ok(())
    }
}

/// Custom spawner callback for launching an `app_worker` (used in tests and custom embeds).
pub struct WorkerLaunchRequest {
    pub registry_root: PathBuf,
    pub package: String,
    pub sha256: String,
    pub broker_fd: i32,
    pub control_worker_fd: i32,
    pub settings_json: String,
    pub component: Option<String>,
    pub launch_channel_fd: Option<i32>,
    pub caller_uid: Option<u32>,
    pub env: BTreeMap<String, String>,
    pub work_dir: PathBuf,
}

pub type WorkerLauncherFn = dyn Fn(
        &WorkerLaunchRequest,
        std::os::fd::OwnedFd,
        std::os::fd::OwnedFd,
        Option<std::os::fd::OwnedFd>,
    ) -> Result<Arc<dyn LaunchHandle>>
    + Send
    + Sync;

#[derive(Default, Clone)]
pub struct HostSessionOptions {
    pub library: Option<PathBuf>,
    pub shiraz_root: Option<PathBuf>,
    pub host_dir: Option<PathBuf>,
    pub tokio_handle: Option<tokio::runtime::Handle>,
    pub worker_launcher: Option<Arc<WorkerLauncherFn>>,
    pub worker_spawner: Option<Arc<dyn shiraz_broker::services::WorkerSpawner>>,
    pub env_overlay: Option<BTreeMap<String, String>>,
    pub warm_pool: Option<Arc<WarmArtPool>>,
}

pub(crate) struct LaunchRecord {
    pub launch_id: String,
    pub package: String,
    pub process_name: String,
    pub is_primary: bool,
    pub work: PathBuf,
    pub handle: Arc<dyn LaunchHandle>,
    pub settings: shiraz_types::LaunchSettings,
    pub control: ProcessController,
    pub identity: PackageIdentity,
    pub inbox: Option<PathBuf>,
    pub cleanup_error: Arc<std::sync::Mutex<Option<String>>>,
    pub reaper: Option<std::thread::JoinHandle<()>>,
}
