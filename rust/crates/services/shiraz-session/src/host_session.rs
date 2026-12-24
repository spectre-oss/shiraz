// SPDX-License-Identifier: GPL-3.0-only
//! Multi-app `HostSession` sharing one `ServiceBroker`, `PackageRegistry`, and optional
//! `WarmArtPool` (`src/shiraz/host_session.py`).

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::os::fd::{AsFd, AsRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use serde_json::Value;
use shiraz_apk::inspect_apk_path_with_env_arc;
use shiraz_art::{
    DirectActivityRefOptions, DirectProcessControl, PackageSessionGuard, WarmArtPool,
    activity_process_name, boost_process_big_cores, normalize_process_name,
    prepare_direct_activity_ref,
};
use shiraz_broker::{BrokerError, BrokerOptions, Identity, ServiceBroker};
use shiraz_platform::lock::ensure_private_dir;
use shiraz_platform::paths::current_env;
use shiraz_registry::{PackageIdentity, PackageLease, PackageRegistry};
use shiraz_types::{LaunchSettings, Sha256};
use shiraz_wire::host_control::Requester;

use crate::error::{Result, SessionError};
use crate::launch_handle::{
    ChildLaunchHandle, CompletionRecord, HostSessionOptions, LaunchHandle, LaunchRecord,
    MAX_COMPLETED_BACKLOG, MAX_HOST_APPS, SCRUBBED_SESSION_ENV, SessionResult, WorkerLaunchRequest,
};
use crate::process_control::{ProcessControl, ProcessController};

fn random_hex_16() -> Result<String> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut buf = [0u8; 16];
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut f = File::open("/dev/urandom")?;
        f.read_exact(&mut buf)?;
    }
    #[cfg(not(unix))]
    {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
            .to_le_bytes();
        buf.copy_from_slice(&nanos);
    }
    let mut out = String::with_capacity(32);
    for b in buf {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    Ok(out)
}

#[derive(Default)]
struct ReaperSync {
    done: Mutex<bool>,
    cv: Condvar,
}

impl ReaperSync {
    fn mark_done(&self) {
        if let Ok(mut g) = self.done.lock() {
            *g = true;
            self.cv.notify_all();
        }
    }

    fn wait_timeout(&self, timeout: Duration) -> bool {
        let Ok(mut g) = self.done.lock() else {
            return false;
        };
        let deadline = Instant::now() + timeout;
        while !*g {
            let rem = deadline.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return false;
            }
            let Ok((next, wait_res)) = self.cv.wait_timeout(g, rem) else {
                return false;
            };
            g = next;
            if wait_res.timed_out() && !*g {
                return false;
            }
        }
        true
    }

    fn is_done(&self) -> bool {
        self.done.lock().is_ok_and(|g| *g)
    }
}

struct ActiveLaunch {
    rec: LaunchRecord,
    reaper_sync: Arc<ReaperSync>,
}

struct HostState {
    closed: bool,
    launches: Vec<ActiveLaunch>,
    completed: Vec<CompletionRecord>,
}

impl HostState {
    fn find_launch(
        &self,
        package: &str,
        launch_id: Option<&str>,
        process_name: Option<&str>,
    ) -> Option<&ActiveLaunch> {
        // Preserve primary-app indexing ahead of secondary activity processes.
        self.launches
            .iter()
            .filter(|l| l.rec.is_primary)
            .chain(self.launches.iter().filter(|l| !l.rec.is_primary))
            .find(|l| {
                l.rec.package == package
                    && launch_id.is_none_or(|id| l.rec.launch_id == id)
                    && process_name.is_none_or(|p| l.rec.process_name == p)
            })
    }

    fn has_primary(&self, package: &str) -> bool {
        self.launches
            .iter()
            .any(|l| l.rec.is_primary && l.rec.package == package)
    }
}

struct HeldResources {
    broker_done: std::sync::mpsc::Receiver<()>,
    _play: crate::launch_policy::LaunchPolicy,
    _leases: Vec<PackageLease>,
    _session_guard: Option<PackageSessionGuard>,
    _control_host_cleanup: Option<StdUnixStream>,
}

/// Shared multi-app session coordinator (`host_session.py:40-770`).
///
/// Async callers that supply an external Tokio runtime via `HostSessionOptions::tokio_handle` (or
/// construct `HostSession` inside an existing Tokio runtime context) **must** call
/// `HostSession::close_async().await` (or `HostSession::close()` outside an async runtime) before
/// dropping `HostSession`, because `Drop` can only run synchronous cleanup when `HostSession`
/// owns its internal runtime.
pub struct HostSession {
    inner: Arc<HostSessionInner>,
    owned_runtime: Option<tokio::runtime::Runtime>,
}

pub struct HostSessionInner {
    registry: PackageRegistry,
    broker: ServiceBroker,
    workers_offline: Arc<AtomicBool>,
    play: crate::launch_policy::SessionPolicies,
    library: Option<PathBuf>,
    shiraz_root: Option<PathBuf>,
    host_dir: Option<PathBuf>,
    work: PathBuf,
    tokio_handle: tokio::runtime::Handle,
    worker_launcher: Option<Arc<crate::launch_handle::WorkerLauncherFn>>,
    default_env_overlay: BTreeMap<String, String>,
    warm_pool: Mutex<Option<Arc<WarmArtPool>>>,
    state: Mutex<HostState>,
    changed: Arc<(Mutex<u64>, Condvar)>,
}

impl HostSession {
    /// Creates a new `HostSession` for `registry_dir`.
    pub fn new(registry_dir: &Path, opts: HostSessionOptions) -> Result<Self> {
        let library = match opts.library {
            Some(ref lib) => {
                let resolved = std::fs::canonicalize(lib).map_err(|_| {
                    SessionError::Format("Host library requires an apps directory".to_owned())
                })?;
                if !resolved.join("apps").is_dir() {
                    return Err(SessionError::Format(
                        "Host library requires an apps directory".to_owned(),
                    ));
                }
                Some(resolved)
            }
            None => None,
        };

        let registry = PackageRegistry::open(registry_dir)?;
        let uuid = random_hex_16()?;
        let fallback_work_base = || {
            registry
                .root()
                .parent()
                .unwrap_or_else(|| registry.root())
                .join("host-sessions")
        };
        let work_base = match opts.shiraz_root {
            Some(ref root) => {
                let candidate = root.join("build").join("host-sessions");
                let usable = match std::fs::symlink_metadata(&candidate) {
                    Ok(meta) => {
                        #[cfg(unix)]
                        let mode_ok = {
                            use std::os::unix::fs::MetadataExt;
                            (meta.mode() & 0o077) == 0
                        };
                        #[cfg(not(unix))]
                        let mode_ok = true;
                        !meta.file_type().is_symlink() && meta.is_dir() && mode_ok
                    }
                    Err(_) => true,
                };
                if usable {
                    candidate
                } else {
                    fallback_work_base()
                }
            }
            None => fallback_work_base(),
        };
        ensure_private_dir(&work_base)?;
        let work = work_base.join(uuid);
        ensure_private_dir(&work)?;

        let (tokio_handle, owned_runtime) = match opts.tokio_handle {
            Some(h) => (h, None),
            None => match tokio::runtime::Handle::try_current() {
                Ok(h) => (h, None),
                Err(_) => {
                    let rt = tokio::runtime::Builder::new_multi_thread()
                        .enable_all()
                        .build()?;
                    let h = rt.handle().clone();
                    (h, Some(rt))
                }
            },
        };

        let inner_slot: Arc<Mutex<Option<Weak<HostSessionInner>>>> = Arc::new(Mutex::new(None));
        let slot_for_act = Arc::clone(&inner_slot);
        let slot_for_term = Arc::clone(&inner_slot);

        let workers_offline = Arc::new(AtomicBool::new(false));
        let play = crate::launch_policy::SessionPolicies::new(opts.env_overlay.as_ref());
        let broker_spawner: Arc<dyn shiraz_broker::services::WorkerSpawner> =
            opts.worker_spawner.unwrap_or_else(|| {
                let mut spawner_env = opts.env_overlay.clone().unwrap_or_else(current_env);
                if let Some(ref root) = opts.shiraz_root {
                    shiraz_platform::nix_env::ensure_nix_runtime_env(&mut spawner_env, Some(root));
                }
                let mut spawner = crate::service_worker::RustWorkerSpawner::new(
                    opts.shiraz_root.clone(),
                    spawner_env,
                    work.join("workers"),
                );
                spawner.offline = Arc::clone(&workers_offline);
                spawner.play = play.clone();
                Arc::new(spawner)
            });

        let broker = ServiceBroker::with_options(
            registry.clone(),
            tokio_handle.clone(),
            BrokerOptions {
                activity_launcher: Some(Arc::new(move |identity, target| {
                    let slot = Arc::clone(&slot_for_act);
                    let id_clone = identity.clone();
                    let target_clone = target.clone();
                    Box::pin(async move {
                        let weak = slot.lock().ok().and_then(|g| g.clone()).ok_or_else(|| {
                            BrokerError::Runtime("Host session unavailable".into())
                        })?;
                        let inner = weak
                            .upgrade()
                            .ok_or_else(|| BrokerError::Runtime("Host session closed".into()))?;
                        inner
                            .admit_activity_async(&id_clone, &target_clone)
                            .await
                            .map_err(session_err_to_broker_err)
                    })
                })),
                process_terminator: Some(Arc::new(move |identity, pid| {
                    let weak = slot_for_term
                        .lock()
                        .ok()
                        .and_then(|g| g.clone())
                        .ok_or_else(|| BrokerError::Runtime("Host session unavailable".into()))?;
                    let inner = weak
                        .upgrade()
                        .ok_or_else(|| BrokerError::Runtime("Host session closed".into()))?;
                    inner
                        .terminate_process(identity, pid)
                        .map_err(session_err_to_broker_err)
                })),
                spawner: Some(broker_spawner),
                ..BrokerOptions::default()
            },
        );

        let inner = Arc::new(HostSessionInner {
            registry,
            broker,
            workers_offline,
            play,
            library,
            shiraz_root: opts.shiraz_root,
            host_dir: opts.host_dir,
            work,
            tokio_handle,
            worker_launcher: opts.worker_launcher,
            default_env_overlay: opts.env_overlay.unwrap_or_default(),
            warm_pool: Mutex::new(opts.warm_pool),
            state: Mutex::new(HostState {
                closed: false,
                launches: Vec::new(),
                completed: Vec::new(),
            }),
            changed: Arc::new((Mutex::new(0), Condvar::new())),
        });

        if let Ok(mut guard) = inner_slot.lock() {
            *guard = Some(Arc::downgrade(&inner));
        }

        Ok(Self {
            inner,
            owned_runtime,
        })
    }

    pub fn work_dir(&self) -> &Path {
        &self.inner.work
    }

    pub fn registry(&self) -> &PackageRegistry {
        &self.inner.registry
    }

    pub fn broker(&self) -> &ServiceBroker {
        &self.inner.broker
    }

    pub fn has_library(&self) -> bool {
        self.inner.library.is_some()
    }

    pub fn is_closed(&self) -> bool {
        self.inner.state.lock().is_ok_and(|g| g.closed)
    }

    pub fn set_warm_pool(&self, pool: Option<Arc<WarmArtPool>>) {
        if let Ok(mut g) = self.inner.warm_pool.lock() {
            *g = pool;
        }
    }

    pub fn enter(&self) -> Result<()> {
        let broker = self.inner.broker.clone();
        self.inner.tokio_handle.block_on(async move {
            broker.start_job_scheduler().await?;
            broker.start_sync_scheduler().await?;
            Ok(())
        })
    }

    pub async fn enter_async(&self) -> Result<()> {
        self.inner.broker.start_job_scheduler().await?;
        self.inner.broker.start_sync_scheduler().await?;
        Ok(())
    }

    pub fn start(
        &self,
        package: &str,
        expected_sha256: Option<&str>,
        settings: Option<LaunchSettings>,
        requester: Option<&Requester>,
        component: Option<&str>,
        launch_channel: Option<OwnedFd>,
    ) -> Result<String> {
        self.start_with_env(
            package,
            expected_sha256,
            settings,
            requester,
            component,
            launch_channel,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_with_env(
        &self,
        package: &str,
        expected_sha256: Option<&str>,
        settings: Option<LaunchSettings>,
        requester: Option<&Requester>,
        component: Option<&str>,
        launch_channel: Option<OwnedFd>,
        env_overlay: Option<&BTreeMap<String, String>>,
    ) -> Result<String> {
        let inner = Arc::clone(&self.inner);
        let pkg = package.to_owned();
        let sha = expected_sha256.map(str::to_owned);
        let req = requester.cloned();
        let comp = component.map(str::to_owned);
        let overlay = env_overlay.cloned();
        self.inner.tokio_handle.block_on(async move {
            inner
                .start_async(
                    &pkg,
                    sha.as_deref(),
                    settings,
                    req.as_ref(),
                    comp.as_deref(),
                    launch_channel,
                    overlay.as_ref(),
                )
                .await
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn start_async(
        &self,
        package: &str,
        expected_sha256: Option<&str>,
        settings: Option<LaunchSettings>,
        requester: Option<&Requester>,
        component: Option<&str>,
        launch_channel: Option<OwnedFd>,
        env_overlay: Option<&BTreeMap<String, String>>,
    ) -> Result<String> {
        self.inner
            .start_async(
                package,
                expected_sha256,
                settings,
                requester,
                component,
                launch_channel,
                env_overlay,
            )
            .await
    }

    pub fn collect(&self) -> Result<Vec<CompletionRecord>> {
        self.inner.collect()
    }

    pub fn stop(&self, package: &str, expected_launch_id: &str) -> Result<bool> {
        self.inner.stop(package, expected_launch_id)
    }

    pub fn retire(&self, package: &str, expected_sha256: &str, expected_uid: u32) -> Result<bool> {
        let inner = Arc::clone(&self.inner);
        let pkg = package.to_owned();
        let sha = expected_sha256.to_owned();
        self.inner
            .tokio_handle
            .block_on(async move { inner.retire_async(&pkg, &sha, expected_uid).await })
    }

    pub async fn retire_async(
        &self,
        package: &str,
        expected_sha256: &str,
        expected_uid: u32,
    ) -> Result<bool> {
        self.inner
            .retire_async(package, expected_sha256, expected_uid)
            .await
    }

    pub fn quiesce(&self, package: &str, expected_sha256: &str, expected_uid: u32) -> Result<bool> {
        let inner = Arc::clone(&self.inner);
        let pkg = package.to_owned();
        let sha = expected_sha256.to_owned();
        self.inner
            .tokio_handle
            .block_on(async move { inner.quiesce_async(&pkg, &sha, expected_uid).await })
    }

    pub async fn quiesce_async(
        &self,
        package: &str,
        expected_sha256: &str,
        expected_uid: u32,
    ) -> Result<bool> {
        self.inner
            .quiesce_async(package, expected_sha256, expected_uid)
            .await
    }

    pub fn resume(&self, package: &str, expected_sha256: &str, expected_uid: u32) -> Result<bool> {
        let inner = Arc::clone(&self.inner);
        let pkg = package.to_owned();
        let sha = expected_sha256.to_owned();
        self.inner
            .tokio_handle
            .block_on(async move { inner.resume_async(&pkg, &sha, expected_uid).await })
    }

    pub async fn resume_async(
        &self,
        package: &str,
        expected_sha256: &str,
        expected_uid: u32,
    ) -> Result<bool> {
        self.inner
            .resume_async(package, expected_sha256, expected_uid)
            .await
    }

    pub fn wait(&self, timeout: Option<Duration>) -> Result<SessionResult> {
        self.inner.wait(timeout)
    }

    pub fn running_packages(&self) -> Vec<String> {
        self.inner.running_packages()
    }

    pub fn running_app_pid(&self, package: &str) -> Option<u32> {
        self.inner.running_app_pid(package)
    }

    pub fn launch_info(&self, launch_id: &str) -> Option<(u32, PathBuf, Option<PathBuf>)> {
        self.inner.launch_info(launch_id)
    }

    pub fn close(&self) -> Result<()> {
        let inner = Arc::clone(&self.inner);
        self.inner
            .tokio_handle
            .block_on(async move { inner.close_async().await })
    }

    pub async fn close_async(&self) -> Result<()> {
        self.inner.close_async().await
    }
}

impl Drop for HostSession {
    /// Closes the session automatically when `HostSession` owns its Tokio runtime.
    ///
    /// When `owned_runtime` is `None` (external Tokio runtime), callers must invoke
    /// `close_async().await` before dropping `HostSession`.
    fn drop(&mut self) {
        if self.owned_runtime.is_some() && !self.is_closed() {
            let _ = self.close();
        }
    }
}

impl HostSessionInner {
    fn notify_changed(&self) {
        let (mu, cv) = &*self.changed;
        if let Ok(mut seq) = mu.lock() {
            *seq = seq.wrapping_add(1);
            cv.notify_all();
        }
    }

    fn terminate_process(&self, identity: &Identity, pid: i32) -> Result<()> {
        if pid <= 0 {
            return Err(SessionError::Permission(
                "Invalid process termination".to_owned(),
            ));
        }
        let target_pid = pid as u32;

        // Validate caller + broker state + lease + find target sibling launch.
        let (target_handle, target_sync, target_err) = {
            let guard = self
                .state
                .lock()
                .map_err(|_| SessionError::Runtime("Host lock poisoned".into()))?;
            if guard.closed {
                return Err(SessionError::Permission(
                    "Invalid process termination".to_owned(),
                ));
            }
            let proc_filter = identity
                .process_name
                .as_deref()
                .unwrap_or(&identity.package);
            let source = guard
                .find_launch(&identity.package, None, Some(proc_filter))
                .ok_or_else(|| {
                    SessionError::Permission("Process caller is no longer live".to_owned())
                })?;
            if source.rec.handle.poll()?.is_some() {
                return Err(SessionError::Permission(
                    "Process caller is no longer live".to_owned(),
                ));
            }
            if source.rec.identity.uid != identity.uid
                || source.rec.identity.sha256 != identity.sha256
            {
                return Err(SessionError::Permission(
                    "Process caller generation changed".to_owned(),
                ));
            }
            let source_launch_id = source.rec.launch_id.clone();

            {
                let b_guard = self
                    .broker
                    .inner
                    .state
                    .lock()
                    .map_err(|_| SessionError::Runtime("Broker lock poisoned".into()))?;
                if b_guard.closed || b_guard.quiesced.contains(&identity.package) {
                    return Err(SessionError::Permission(
                        "Process package unavailable".to_owned(),
                    ));
                }
            }

            let _lease = self.registry.lease(&identity.package, &identity.sha256)?;

            let mut matched = None;
            for item in &guard.launches {
                if item.rec.package != identity.package
                    || item.rec.launch_id == source_launch_id
                    || item.rec.handle.poll()?.is_some()
                    || item.rec.identity.uid != identity.uid
                    || item.rec.identity.sha256 != identity.sha256
                {
                    continue;
                }
                if item.rec.control.reported_pid()? == Some(target_pid) {
                    item.rec.control.terminate(target_pid)?;
                    matched = Some((
                        Arc::clone(&item.rec.handle),
                        Arc::clone(&item.reaper_sync),
                        Arc::clone(&item.rec.cleanup_error),
                    ));
                    break;
                }
            }
            matched.ok_or_else(|| {
                SessionError::Permission("Target is not a live owned package process".to_owned())
            })?
        };

        if target_handle
            .wait_timeout(Duration::from_secs(3))?
            .is_none()
        {
            return Err(SessionError::Runtime(
                "Owned process termination timed out".to_owned(),
            ));
        }
        if !target_sync.wait_timeout(Duration::from_secs(3)) {
            return Err(SessionError::Runtime(
                "Application reaper did not stop".to_owned(),
            ));
        }
        if let Ok(err_guard) = target_err.lock()
            && let Some(ref msg) = *err_guard
        {
            return Err(SessionError::Runtime(format!(
                "Application process cleanup failed: {msg}"
            )));
        }
        Ok(())
    }

    async fn admit_activity_async(
        &self,
        identity: &Identity,
        target: &Value,
    ) -> Result<StdUnixStream> {
        let (requester, settings) = {
            let guard = self
                .state
                .lock()
                .map_err(|_| SessionError::Runtime("Host lock poisoned".into()))?;
            if guard.closed {
                return Err(SessionError::Runtime("Host session closed".to_owned()));
            }
            let proc_filter = identity
                .process_name
                .as_deref()
                .unwrap_or(&identity.package);
            let source = guard
                .find_launch(&identity.package, None, Some(proc_filter))
                .ok_or_else(|| {
                    SessionError::Permission(
                        "Activity caller has no live host application".to_owned(),
                    )
                })?;
            if source.rec.handle.poll()?.is_some() {
                return Err(SessionError::Permission(
                    "Activity caller has no live host application".to_owned(),
                ));
            }
            if source.rec.identity.uid != identity.uid
                || source.rec.identity.sha256 != identity.sha256
            {
                return Err(SessionError::Permission(
                    "Activity caller launch identity changed".to_owned(),
                ));
            }
            let launch_id = shiraz_types::LaunchId::parse(&source.rec.launch_id)?;
            let requester = Requester {
                package: identity.package.clone(),
                launch_id,
            };
            // A secondary activity cannot relax the caller's network policy.
            // Never propagate an opt-out to a different APK. Diagnostics and
            // embedding channels stay with the original activity.
            let propagated = LaunchSettings {
                width: source.rec.settings.width,
                height: source.rec.settings.height,
                log_level: source.rec.settings.log_level,
                native_code: source.rec.settings.native_code,
                device_profile: source.rec.settings.device_profile.clone(),
                sandbox: true,
                allow_network: source.rec.settings.allow_network,
                ..LaunchSettings::default()
            };
            (requester, propagated)
        };

        let target_pkg = target
            .get("package")
            .and_then(Value::as_str)
            .ok_or_else(|| SessionError::Format("Missing target package".to_owned()))?;
        let target_sha = target
            .get("apk_sha256")
            .and_then(Value::as_str)
            .ok_or_else(|| SessionError::Format("Missing target sha256".to_owned()))?;
        let requested_component = target
            .get("requested_component")
            .and_then(Value::as_str)
            .ok_or_else(|| SessionError::Format("Missing requested component".to_owned()))?;

        let (caller, worker) = shiraz_broker::ipc::socketpair_cloexec()?;
        let worker_fd = OwnedFd::from(worker);
        self.start_async(
            target_pkg,
            Some(target_sha),
            Some(settings),
            Some(&requester),
            Some(requested_component),
            Some(worker_fd),
            None,
        )
        .await?;
        Ok(caller)
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_async(
        &self,
        package: &str,
        expected_sha256: Option<&str>,
        settings: Option<LaunchSettings>,
        requester: Option<&Requester>,
        component: Option<&str>,
        launch_channel: Option<OwnedFd>,
        env_overlay: Option<&BTreeMap<String, String>>,
    ) -> Result<String> {
        if let Some(ref ch) = launch_channel
            && (component.is_none() || ch.as_raw_fd() < 3)
        {
            return Err(SessionError::Format(
                "Launch channel requires an explicit activity".to_owned(),
            ));
        }
        if component.is_some() && (requester.is_none() || expected_sha256.is_none()) {
            return Err(SessionError::Permission(
                "Explicit activity requires a pinned target and active requester".to_owned(),
            ));
        }

        {
            let guard = self
                .state
                .lock()
                .map_err(|_| SessionError::Runtime("Host lock poisoned".into()))?;
            if guard.closed {
                return Err(SessionError::Runtime("Host session closed".to_owned()));
            }
            if let Some(req) = requester {
                let source = guard
                    .find_launch(&req.package, Some(req.launch_id.as_str()), None)
                    .ok_or_else(|| {
                        SessionError::Permission("Requester launch is no longer active".to_owned())
                    })?;
                if source.rec.handle.poll()?.is_some()
                    || source.rec.launch_id != req.launch_id.as_str()
                {
                    return Err(SessionError::Permission(
                        "Requester launch is no longer active".to_owned(),
                    ));
                }
                let caller = source.rec.identity.clone();
                let _lease = self.registry.lease(&req.package, &caller.sha256)?;
                if let Some(comp) = component {
                    let quiesced = self
                        .broker
                        .inner
                        .state
                        .lock()
                        .map_err(|_| SessionError::Runtime("Broker lock poisoned".into()))?
                        .quiesced
                        .contains(&req.package);
                    if quiesced {
                        return Err(SessionError::Permission(
                            "Activity requester unavailable".to_owned(),
                        ));
                    }
                    self.registry.resolve_activity(
                        i64::from(caller.uid),
                        &caller.sha256,
                        package,
                        comp,
                    )?;
                } else {
                    let target = self.registry.identity(package)?;
                    self.registry.authorize_launcher(
                        i64::from(caller.uid),
                        package,
                        &caller.sha256,
                        &target.sha256,
                    )?;
                }
            }
        }

        let identity = self.registry.identity(package)?;
        if let Some(exp) = expected_sha256
            && identity.sha256 != exp
        {
            return Err(SessionError::Permission(
                "Launch APK does not match expected content".to_owned(),
            ));
        }
        let inspect_env = if let Some(ov) = env_overlay {
            let mut merged = self.default_env_overlay.clone();
            for (k, v) in ov {
                merged.insert(k.clone(), v.clone());
            }
            merged
        } else {
            self.default_env_overlay.clone()
        };
        let apk = self
            .registry
            .launch_apk_with_env(package, &identity.sha256, &inspect_env)?;
        let report = inspect_apk_path_with_env_arc(&apk, true, &inspect_env)?;
        if report.apk_sha256 != identity.sha256 {
            return Err(SessionError::Format(
                "Registered launch identity changed".to_owned(),
            ));
        }
        let entry = if let Some(comp) = component {
            comp.to_owned()
        } else {
            report
                .manifest
                .launcher_activities
                .first()
                .and_then(|l| l.target.as_deref())
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    SessionError::Format("Host session app requires a launcher".to_owned())
                })?
                .to_owned()
        };
        let process_name = activity_process_name(&report.manifest, &entry)?;

        let settings = settings.unwrap_or_default();
        settings.validate()?;
        // A broker can start a receiver or job after its requesting activity
        // exits. Keep the strictest network setting for future workers in this
        // session, including deferred jobs.
        if !settings.allow_network {
            self.workers_offline.store(true, Ordering::Release);
        }
        let pkg_owned = package.to_owned();
        let sha_owned = identity.sha256.clone();
        let req_owned = requester.cloned();
        let comp_owned = component.map(str::to_owned);
        let overlay_owned = env_overlay.cloned();

        let launch_cell = Arc::new(Mutex::new(Some(launch_channel)));
        let cell_clone = Arc::clone(&launch_cell);

        self.broker
            .reserve_foreground_admission(
                package,
                &sha_owned,
                &process_name,
                Duration::from_secs(60),
                || {
                    let taken_channel = cell_clone.lock().ok().and_then(|mut g| g.take()).flatten();
                    let res = self.start_inner_sync(
                        &pkg_owned,
                        Some(&sha_owned),
                        settings,
                        req_owned.as_ref(),
                        comp_owned.as_deref(),
                        taken_channel,
                        overlay_owned.as_ref(),
                        Some((identity, apk, report)),
                    );
                    async move { res.map_err(session_err_to_broker_err) }
                },
            )
            .await
            .map_err(Into::into)
    }

    #[allow(clippy::too_many_arguments)]
    fn start_inner_sync(
        &self,
        package: &str,
        expected_sha256: Option<&str>,
        settings: LaunchSettings,
        requester: Option<&Requester>,
        component: Option<&str>,
        launch_channel: Option<OwnedFd>,
        env_overlay: Option<&BTreeMap<String, String>>,
        resolved: Option<(PackageIdentity, PathBuf, Arc<shiraz_apk::ApkReport>)>,
    ) -> Result<String> {
        settings.validate()?;
        if let Some(ref ch) = launch_channel
            && (component.is_none() || ch.as_raw_fd() < 3)
        {
            return Err(SessionError::Format(
                "Launch channel requires an explicit activity".to_owned(),
            ));
        }
        if component.is_some() && (requester.is_none() || expected_sha256.is_none()) {
            return Err(SessionError::Permission(
                "Explicit activity requires a pinned target and active requester".to_owned(),
            ));
        }

        let mut guard = self
            .state
            .lock()
            .map_err(|_| SessionError::Runtime("Host lock poisoned".into()))?;
        if guard.closed {
            return Err(SessionError::Runtime("Host session closed".to_owned()));
        }

        let mut caller_identity: Option<PackageIdentity> = None;
        if let Some(req) = requester {
            let source = guard
                .find_launch(&req.package, Some(req.launch_id.as_str()), None)
                .ok_or_else(|| {
                    SessionError::Permission("Requester launch is no longer active".to_owned())
                })?;
            if source.rec.handle.poll()?.is_some() || source.rec.launch_id != req.launch_id.as_str()
            {
                return Err(SessionError::Permission(
                    "Requester launch is no longer active".to_owned(),
                ));
            }
            caller_identity = Some(source.rec.identity.clone());
        }

        let identity = self.registry.identity(package)?;
        if let Some(exp) = expected_sha256
            && identity.sha256 != exp
        {
            return Err(SessionError::Format(
                "Registered launch identity changed".to_owned(),
            ));
        }

        let (apk, report) = match resolved {
            Some((res_id, res_apk, res_rep))
                if res_id.sha256 == identity.sha256 && res_id.uid == identity.uid =>
            {
                (res_apk, res_rep)
            }
            _ => {
                let mut merged = self.default_env_overlay.clone();
                if let Some(ov) = env_overlay {
                    for (k, v) in ov {
                        merged.insert(k.clone(), v.clone());
                    }
                }
                let apk = self
                    .registry
                    .launch_apk_with_env(package, &identity.sha256, &merged)?;
                let rep = inspect_apk_path_with_env_arc(&apk, true, &merged)?;
                (apk, rep)
            }
        };

        if report.apk_sha256 != identity.sha256
            || (component.is_none() && report.manifest.launcher_activities.is_empty())
        {
            return Err(SessionError::Format(
                "Host session app requires verified content and a launcher".to_owned(),
            ));
        }

        let launch_id = random_hex_16()?;
        let work = self.work.join(format!("{package}-{launch_id}"));
        ensure_private_dir(&work)?;

        let mut env = current_env();
        for (k, v) in &self.default_env_overlay {
            env.insert(k.clone(), v.clone());
        }
        if let Some(ov) = env_overlay {
            for (k, v) in ov {
                env.insert(k.clone(), v.clone());
            }
        }
        for key in SCRUBBED_SESSION_ENV {
            env.remove(key);
        }

        let mut inbox: Option<PathBuf> = None;
        if let Some(ref lib) = self.library {
            let sessions = lib.join("sessions");
            ensure_private_dir(&sessions)?;
            let inb = sessions.join(&launch_id);
            ensure_private_dir(&inb)?;
            env.insert(
                "SHIRAZ_LAUNCHER_APPS".to_owned(),
                lib.join("apps").to_string_lossy().into_owned(),
            );
            env.insert(
                "SHIRAZ_LAUNCHER_INBOX".to_owned(),
                inb.to_string_lossy().into_owned(),
            );
            inbox = Some(inb);
        }

        let start_res: Result<(LaunchRecord, Arc<ReaperSync>)> = (|| {
            let mut leases = vec![self.registry.lease(package, &identity.sha256)?];
            if let Some(comp) = component {
                let req = requester
                    .ok_or_else(|| SessionError::Permission("Missing requester".to_owned()))?;
                let caller = caller_identity.as_ref().ok_or_else(|| {
                    SessionError::Permission("Missing caller identity".to_owned())
                })?;
                {
                    let b_guard = self
                        .broker
                        .inner
                        .state
                        .lock()
                        .map_err(|_| SessionError::Runtime("Broker lock poisoned".into()))?;
                    if b_guard.closed || b_guard.quiesced.contains(req.package.as_str()) {
                        return Err(SessionError::Permission(
                            "Activity requester unavailable".to_owned(),
                        ));
                    }
                }
                leases.push(self.registry.lease(&req.package, &caller.sha256)?);
                let resolved_act = self.registry.resolve_activity(
                    i64::from(caller.uid),
                    &caller.sha256,
                    package,
                    comp,
                )?;
                if resolved_act.uid != identity.uid || resolved_act.apk_sha256 != identity.sha256 {
                    return Err(SessionError::Permission(
                        "Activity generation changed during admission".to_owned(),
                    ));
                }
                let entry = comp;
                let process_name = activity_process_name(&report.manifest, entry)?;
                if process_name != normalize_process_name(package, &resolved_act.process)? {
                    return Err(SessionError::Permission(
                        "Activity process identity changed during admission".to_owned(),
                    ));
                }
            } else if let Some(caller) = caller_identity.as_ref() {
                self.registry.authorize_launcher(
                    i64::from(caller.uid),
                    package,
                    &caller.sha256,
                    &identity.sha256,
                )?;
            }

            let entry = component.unwrap_or_else(|| {
                report.manifest.launcher_activities[0]
                    .target
                    .as_deref()
                    .unwrap_or("")
            });
            let process_name = activity_process_name(&report.manifest, entry)?;

            Self::reap_finished_locked(&mut guard, Some(package), Some(&process_name), true)?;
            if (component.is_none() && guard.has_primary(package))
                || guard.launches.len() >= MAX_HOST_APPS
            {
                return Err(SessionError::Format(
                    "Duplicate package or host session app limit".to_owned(),
                ));
            }
            if guard
                .find_launch(package, None, Some(&process_name))
                .is_some()
            {
                return Err(SessionError::Format(
                    "Activity process already owned; collect completed launches first".to_owned(),
                ));
            }

            let play =
                self.play
                    .acquire(&launch_id, package, &identity.sha256, env_overlay, &mut env)?;
            let (broker_stream, broker_done) =
                self.broker
                    .open_application_session(package, &identity.sha256, &process_name)?;
            let broker_fd = OwnedFd::from(broker_stream);

            let direct_launch = cfg!(any(target_os = "linux", target_os = "macos"))
                && env.get("SHIRAZ_DIRECT_LAUNCH").map(String::as_str) == Some("1")
                && component.is_none()
                && launch_channel.is_none()
                && !settings.sandbox
                && settings.embed.is_none()
                && settings.timeout.is_none();

            let (handle, controller, held): (
                Arc<dyn LaunchHandle>,
                ProcessController,
                HeldResources,
            ) = if direct_launch {
                let root = self
                    .shiraz_root
                    .clone()
                    .unwrap_or_else(|| PathBuf::from("."));
                let host = self
                    .host_dir
                    .clone()
                    .unwrap_or_else(|| root.join("context/art_standalone/out/host/linux-x86"));
                if settings.native_code {
                    env.insert("SHIRAZ_GUEST_LOADER".to_owned(), "1".to_owned());
                } else {
                    env.entry("SHIRAZ_GUEST_LOADER".to_owned())
                        .or_insert_with(|| "0".to_owned());
                }

                let warm_pool_enabled = env
                    .get("SHIRAZ_WARM_POOL")
                    .map(String::as_str)
                    .unwrap_or("1")
                    == "1";
                // An initialized ART cannot change its Build.VERSION or SDK.
                let default_sdk = shiraz_types::android::SdkLevel::default();
                let compatible_standby = env
                    .get(shiraz_types::android::SdkLevel::ENV)
                    .is_none_or(|value| value == &default_sdk.to_string())
                    && settings.device_profile.is_none()
                    && !env.contains_key("SHIRAZ_DEVICE_PROFILE_TEMPLATE");
                let warm_pool_arc = if warm_pool_enabled && compatible_standby {
                    self.warm_pool.lock().ok().and_then(|g| g.clone())
                } else {
                    None
                };
                let warm_pool_ready = warm_pool_arc.as_ref().is_some_and(|p| p.ready());

                let snapshot_path = settings.snapshot.as_ref().map(PathBuf::from);
                let device_profile_path = settings.device_profile.as_ref().map(PathBuf::from);

                let mut prep = prepare_direct_activity_ref(&DirectActivityRefOptions {
                    root: &root,
                    host: &host,
                    apk: &apk,
                    report: &report,
                    broker_fd: broker_fd.as_raw_fd(),
                    package_uid: identity.uid,
                    width: settings.width,
                    height: settings.height,
                    frames: settings.frames,
                    snapshot: snapshot_path.as_deref(),
                    log_level: settings.log_level,
                    device_profile: device_profile_path.as_deref(),
                    environ: &env,
                    system: None,
                    machine: None,
                    skip_cold_command: warm_pool_ready,
                })?;

                let run_stdout = prep.work_dir.join("stdout.log");
                let run_stderr = prep.work_dir.join("stderr.log");
                let out_file = File::create(&run_stdout)?;
                let err_file = File::create(&run_stderr)?;

                #[cfg(unix)]
                for (link_name, target) in
                    [("stdout.log", &run_stdout), ("stderr.log", &run_stderr)]
                {
                    let link_path = work.join(link_name);
                    let _ = std::fs::remove_file(&link_path);
                    std::os::unix::fs::symlink(target, &link_path)?;
                }

                let mut dispatched_child: Option<std::process::Child> = None;
                if let Some(ref pool) = warm_pool_arc
                    && (!pool.jit_disabled() || prep.app_aot_ready)
                {
                    let env_pairs: Vec<(String, String)> = prep
                        .env
                        .iter()
                        .filter(|(k, _)| {
                            k.as_str() != "SHIRAZ_BROKER_FD"
                                && (k.starts_with("SHIRAZ_")
                                    || k.starts_with("SDL_")
                                    || k.starts_with("WAYLAND_")
                                    || k.starts_with("DBUS_")
                                    || k.starts_with("ANDROID_")
                                    || k.starts_with("XDG_")
                                    || k.starts_with("BIONIC_")
                                    || k.starts_with("FONTCONFIG_")
                                    || k.starts_with("MTL_")
                                    || k.starts_with("VK_")
                                    || k.starts_with("MVK_")
                                    || matches!(k.as_str(), "HOME" | "TMPDIR"))
                        })
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    dispatched_child = pool.claim_and_dispatch(
                        &prep.data_dir,
                        &prep.app_lib,
                        &prep.cp_apk,
                        env_pairs,
                        prep.prop_pairs.clone(),
                        prep.activity_args.clone(),
                        broker_fd.as_fd(),
                        out_file.as_fd(),
                        err_file.as_fd(),
                    );
                }

                let child = match dispatched_child {
                    Some(c) => c,
                    None => {
                        if prep.command.is_empty() {
                            // Release the held package_session lock before rebuilding the full
                            // cold command (e.g. standby died mid-claim or app lacks AOT .odex).
                            let app_aot_ready = prep.app_aot_ready;
                            drop(prep);
                            if !app_aot_ready {
                                env.remove("SHIRAZ_ART_USE_JIT");
                            }
                            prep = prepare_direct_activity_ref(&DirectActivityRefOptions {
                                root: &root,
                                host: &host,
                                apk: &apk,
                                report: &report,
                                broker_fd: broker_fd.as_raw_fd(),
                                package_uid: identity.uid,
                                width: settings.width,
                                height: settings.height,
                                frames: settings.frames,
                                snapshot: snapshot_path.as_deref(),
                                log_level: settings.log_level,
                                device_profile: device_profile_path.as_deref(),
                                environ: &env,
                                system: None,
                                machine: None,
                                skip_cold_command: false,
                            })?;
                        }
                        #[cfg(target_os = "linux")]
                        let (inherited, _picker) = {
                            let mut inherited = vec![broker_fd.as_raw_fd()];
                            let picker =
                                shiraz_art::attach_file_picker(&mut prep.env, &mut inherited)?;
                            let camera = shiraz_art::attach_camera(
                                &mut prep.env,
                                &mut inherited,
                                package,
                                &report.manifest.permissions,
                            )?;
                            let microphone = shiraz_art::attach_microphone(
                                &mut prep.env,
                                &mut inherited,
                                &report.manifest.permissions,
                            )?;
                            (inherited, (picker, camera, microphone))
                        };
                        #[cfg(not(target_os = "linux"))]
                        let inherited = [broker_fd.as_raw_fd()];
                        let c = spawn_in_new_session(
                            &prep.command,
                            &prep.data_dir,
                            &prep.env,
                            out_file,
                            err_file,
                            &inherited,
                        )?;
                        boost_process_big_cores(c.id(), Duration::from_secs(3));
                        c
                    }
                };
                let pid = child.id();
                let handle: Arc<dyn LaunchHandle> = Arc::new(ChildLaunchHandle::new(child));
                let ctrl = ProcessController::from_direct(DirectProcessControl::new(pid));
                (
                    handle,
                    ctrl,
                    HeldResources {
                        broker_done,
                        _play: play,
                        _leases: leases,
                        _session_guard: Some(prep.session),
                        _control_host_cleanup: None,
                    },
                )
            } else {
                let (control_host, control_worker) = StdUnixStream::pair()?;
                let control_worker_fd = OwnedFd::from(control_worker);
                env.insert(
                    "SHIRAZ_PROCESS_CONTROL_FD".to_owned(),
                    control_worker_fd.as_raw_fd().to_string(),
                );
                let settings_json = serde_json::to_string(&settings)?;
                let launch_fd_raw = launch_channel.as_ref().map(|f| f.as_raw_fd());
                let req_obj = WorkerLaunchRequest {
                    registry_root: self.registry.root().to_path_buf(),
                    package: package.to_owned(),
                    sha256: identity.sha256.clone(),
                    broker_fd: broker_fd.as_raw_fd(),
                    control_worker_fd: control_worker_fd.as_raw_fd(),
                    settings_json,
                    component: component.map(str::to_owned),
                    launch_channel_fd: launch_fd_raw,
                    caller_uid: caller_identity.as_ref().map(|c| c.uid),
                    env: env.clone(),
                    work_dir: work.clone(),
                };

                let handle = if let Some(ref custom) = self.worker_launcher {
                    custom(&req_obj, broker_fd, control_worker_fd, launch_channel)?
                } else {
                    default_spawn_worker(
                        &req_obj,
                        &self.shiraz_root,
                        broker_fd,
                        control_worker_fd,
                        launch_channel,
                    )?
                };
                let control_host_dup = control_host.try_clone().ok();
                let proc_ctrl = ProcessControl::new(control_host)?;
                (
                    handle,
                    ProcessController::from_worker(proc_ctrl),
                    HeldResources {
                        broker_done,
                        _play: play,
                        _leases: leases,
                        _session_guard: None,
                        _control_host_cleanup: control_host_dup,
                    },
                )
            };

            let cleanup_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
            let reaper_sync = Arc::new(ReaperSync::default());
            let err_clone = Arc::clone(&cleanup_error);
            let sync_clone = Arc::clone(&reaper_sync);
            let handle_clone = Arc::clone(&handle);
            let term_flag = match &controller {
                ProcessController::Worker {
                    termination_flag, ..
                } => Arc::clone(termination_flag),
                ProcessController::Direct(_) => Arc::new(AtomicBool::new(false)),
            };
            let direct_ref = match &controller {
                ProcessController::Direct(d) => Some(Arc::clone(d)),
                ProcessController::Worker { .. } => None,
            };

            let reaper = spawn_reaper_thread(
                handle_clone,
                term_flag,
                direct_ref,
                held,
                err_clone,
                sync_clone,
                Arc::clone(&self.changed),
            )?;

            let is_primary =
                !guard.has_primary(package) && (component.is_none() || process_name == package);
            let rec = LaunchRecord {
                launch_id: launch_id.clone(),
                package: package.to_owned(),
                process_name,
                is_primary,
                work: work.clone(),
                handle,
                settings,
                control: controller,
                identity,
                inbox: inbox.clone(),
                cleanup_error,
                reaper: Some(reaper),
            };
            Ok((rec, reaper_sync))
        })();

        match start_res {
            Ok((rec, reaper_sync)) => {
                guard.launches.push(ActiveLaunch { rec, reaper_sync });
                drop(guard);
                self.notify_changed();
                Ok(launch_id)
            }
            Err(err) => {
                if let Some(inb) = inbox {
                    let _ = std::fs::remove_dir_all(inb);
                }
                Err(err)
            }
        }
    }

    fn reap_finished_locked(
        guard: &mut HostState,
        package: Option<&str>,
        process_name: Option<&str>,
        admission: bool,
    ) -> Result<()> {
        let mut idx = 0usize;
        while idx < guard.launches.len() {
            let matches = package.is_none_or(|p| guard.launches[idx].rec.package == p)
                && process_name.is_none_or(|n| guard.launches[idx].rec.process_name == n);
            if !matches {
                idx += 1;
                continue;
            }
            let Some(exit_status) = guard.launches[idx].rec.handle.poll()? else {
                idx += 1;
                continue;
            };
            if admission && guard.completed.len() >= MAX_COMPLETED_BACKLOG {
                return Err(SessionError::Format(
                    "Activity completion backlog requires collection".to_owned(),
                ));
            }
            let mut active = guard.launches.remove(idx);
            if !active.reaper_sync.wait_timeout(Duration::from_secs(3)) {
                return Err(SessionError::Runtime(
                    "Application reaper did not stop".to_owned(),
                ));
            }
            if let Some(jh) = active.rec.reaper.take() {
                let _ = jh.join();
            }
            if let Ok(err_g) = active.rec.cleanup_error.lock()
                && let Some(ref msg) = *err_g
            {
                return Err(SessionError::Runtime(format!(
                    "Application process cleanup failed: {msg}"
                )));
            }

            let term_reason =
                if exit_status == -9 && active.rec.control.group_termination_requested() {
                    Some("package_request".to_owned())
                } else {
                    None
                };
            active.rec.control.close();
            if let Some(ref inb) = active.rec.inbox {
                let _ = std::fs::remove_dir_all(inb);
            }
            guard.completed.push(CompletionRecord {
                package: active.rec.package,
                process_name: active.rec.process_name,
                launch_id: Some(active.rec.launch_id),
                exit_status,
                stdout: active
                    .rec
                    .work
                    .join("stdout.log")
                    .to_string_lossy()
                    .into_owned(),
                stderr: active
                    .rec
                    .work
                    .join("stderr.log")
                    .to_string_lossy()
                    .into_owned(),
                termination_reason: term_reason,
            });
        }
        Ok(())
    }

    fn collect(&self) -> Result<Vec<CompletionRecord>> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| SessionError::Runtime("Host lock poisoned".into()))?;
        if guard.closed {
            return Err(SessionError::Runtime("Host session closed".to_owned()));
        }
        Self::reap_finished_locked(&mut guard, None, None, false)?;
        Ok(std::mem::take(&mut guard.completed))
    }

    fn stop(&self, package: &str, expected_launch: &str) -> Result<bool> {
        let (handle, reaper_sync, cleanup_err) = {
            let guard = self
                .state
                .lock()
                .map_err(|_| SessionError::Runtime("Host lock poisoned".into()))?;
            if guard.closed {
                return Err(SessionError::Runtime("Host session closed".into()));
            }
            let Some(active) = guard.find_launch(package, Some(expected_launch), None) else {
                if guard.find_launch(package, None, None).is_some() {
                    return Err(SessionError::Format(
                        "Application launch changed since stop was prepared".to_owned(),
                    ));
                }
                return Ok(false);
            };
            if active.rec.launch_id != expected_launch {
                return Err(SessionError::Format(
                    "Application launch changed since stop was prepared".to_owned(),
                ));
            }
            if active.rec.handle.poll()?.is_some() {
                return Ok(false);
            }
            (
                Arc::clone(&active.rec.handle),
                Arc::clone(&active.reaper_sync),
                Arc::clone(&active.rec.cleanup_error),
            )
        };

        handle.signal_group_term()?;
        if handle.wait_timeout(Duration::from_secs(3))?.is_none() {
            handle.signal_group_kill()?;
            let _ = handle.wait_timeout(Duration::from_secs(3))?;
        }
        if !reaper_sync.wait_timeout(Duration::from_secs(3)) {
            return Err(SessionError::Runtime(
                "Application reaper did not stop".to_owned(),
            ));
        }
        if let Ok(err_g) = cleanup_err.lock()
            && let Some(ref msg) = *err_g
        {
            return Err(SessionError::Runtime(format!(
                "Application process cleanup failed: {msg}"
            )));
        }
        self.notify_changed();
        Ok(true)
    }

    async fn retire_async(
        &self,
        package: &str,
        expected_sha256: &str,
        expected_uid: u32,
    ) -> Result<bool> {
        if self
            .state
            .lock()
            .map_err(|_| SessionError::Runtime("Host lock poisoned".into()))?
            .closed
        {
            return Err(SessionError::Runtime("Host session closed".to_owned()));
        }

        let mut failure: Option<SessionError> = None;
        let retired = match self
            .broker
            .retire_package(package, expected_sha256, expected_uid)
            .await
        {
            Ok(r) => r,
            Err(BrokerError::RetirementCleanup(msg)) => {
                failure = Some(SessionError::RetirementCleanup(msg));
                false
            }
            Err(other) => return Err(other.into()),
        };

        let launch_ids: Vec<String> = {
            let guard = self
                .state
                .lock()
                .map_err(|_| SessionError::Runtime("Host lock poisoned".into()))?;
            guard
                .launches
                .iter()
                .filter(|l| l.rec.package == package)
                .map(|l| l.rec.launch_id.clone())
                .collect()
        };
        for lid in launch_ids {
            if let Err(err) = self.stop(package, &lid)
                && failure.is_none()
            {
                failure = Some(err);
            }
        }
        if let Some(err) = failure {
            return Err(err);
        }
        Ok(retired)
    }

    async fn quiesce_async(
        &self,
        package: &str,
        expected_sha256: &str,
        expected_uid: u32,
    ) -> Result<bool> {
        if self
            .state
            .lock()
            .map_err(|_| SessionError::Runtime("Host lock poisoned".into()))?
            .closed
        {
            return Err(SessionError::Runtime("Host session closed".into()));
        }

        let mut failure: Option<SessionError> = None;
        match self
            .broker
            .quiesce_package(package, expected_sha256, expected_uid)
            .await
        {
            Ok(_) => {}
            Err(BrokerError::QuiescenceCleanup(msg)) => {
                failure = Some(SessionError::QuiescenceCleanup(msg));
            }
            Err(other) => return Err(other.into()),
        }

        let launch_ids: Vec<String> = {
            let guard = self
                .state
                .lock()
                .map_err(|_| SessionError::Runtime("Host lock poisoned".into()))?;
            guard
                .launches
                .iter()
                .filter(|l| l.rec.package == package)
                .map(|l| l.rec.launch_id.clone())
                .collect()
        };
        for lid in launch_ids {
            if let Err(err) = self.stop(package, &lid)
                && failure.is_none()
            {
                failure = Some(err);
            }
        }
        if let Some(err) = failure {
            return Err(err);
        }
        Ok(true)
    }

    async fn resume_async(
        &self,
        package: &str,
        expected_sha256: &str,
        expected_uid: u32,
    ) -> Result<bool> {
        {
            let guard = self
                .state
                .lock()
                .map_err(|_| SessionError::Runtime("Host lock poisoned".into()))?;
            if guard.closed {
                return Err(SessionError::Runtime("Host session closed".to_owned()));
            }
            for item in &guard.launches {
                if item.rec.package == package
                    && (item.rec.handle.poll()?.is_none() || !item.reaper_sync.is_done())
                {
                    return Err(SessionError::Runtime(
                        "Package app cleanup is incomplete".to_owned(),
                    ));
                }
            }
        }
        let resumed = self
            .broker
            .resume_package(package, expected_sha256, expected_uid)
            .await?;
        Ok(resumed)
    }

    fn wait(&self, timeout: Option<Duration>) -> Result<SessionResult> {
        if let Some(t) = timeout
            && t.is_zero()
        {
            return Err(SessionError::Value(
                "Host session timeout must be positive".to_owned(),
            ));
        }
        let deadline = timeout.map(|t| Instant::now() + t);
        let (mu, cv) = &*self.changed;
        loop {
            let seq_before = mu.lock().map(|g| *g).unwrap_or(0);
            {
                let guard = self
                    .state
                    .lock()
                    .map_err(|_| SessionError::Runtime("Host lock poisoned".into()))?;
                let mut all_done = true;
                let mut apps = guard.completed.clone();
                for item in &guard.launches {
                    match item.rec.handle.poll()? {
                        Some(exit_status) => {
                            let reason = if exit_status == -9
                                && item.rec.control.group_termination_requested()
                            {
                                Some("package_request".to_owned())
                            } else {
                                None
                            };
                            apps.push(CompletionRecord {
                                package: item.rec.package.clone(),
                                process_name: item.rec.process_name.clone(),
                                launch_id: Some(item.rec.launch_id.clone()),
                                exit_status,
                                stdout: item
                                    .rec
                                    .work
                                    .join("stdout.log")
                                    .to_string_lossy()
                                    .into_owned(),
                                stderr: item
                                    .rec
                                    .work
                                    .join("stderr.log")
                                    .to_string_lossy()
                                    .into_owned(),
                                termination_reason: reason,
                            });
                        }
                        None => {
                            all_done = false;
                            break;
                        }
                    }
                }
                if all_done {
                    return Ok(SessionResult {
                        work: self.work.to_string_lossy().into_owned(),
                        apps,
                    });
                }
            }

            if let Some(dl) = deadline {
                let rem = dl.saturating_duration_since(Instant::now());
                if rem.is_zero() {
                    let _ = self.tokio_handle.block_on(self.close_async());
                    return Err(SessionError::Format(format!(
                        "Host session timed out; inspect {}",
                        self.work.display()
                    )));
                }
                if let Ok(g) = mu.lock()
                    && *g == seq_before
                {
                    let _ = cv.wait_timeout(g, rem.min(Duration::from_millis(50)));
                }
            } else if let Ok(g) = mu.lock()
                && *g == seq_before
            {
                let _ = cv.wait_timeout(g, Duration::from_millis(50));
            }
        }
    }

    fn running_packages(&self) -> Vec<String> {
        let Ok(guard) = self.state.lock() else {
            return Vec::new();
        };
        guard
            .launches
            .iter()
            .filter(|l| l.rec.is_primary)
            .map(|l| l.rec.package.clone())
            .collect()
    }

    fn running_app_pid(&self, package: &str) -> Option<u32> {
        let guard = self.state.lock().ok()?;
        guard
            .find_launch(package, None, None)
            .map(|l| l.rec.handle.pid())
    }

    fn launch_info(&self, launch_id: &str) -> Option<(u32, PathBuf, Option<PathBuf>)> {
        let guard = self.state.lock().ok()?;
        guard
            .launches
            .iter()
            .find(|l| l.rec.launch_id == launch_id)
            .map(|l| (l.rec.handle.pid(), l.rec.work.clone(), l.rec.inbox.clone()))
    }

    async fn close_async(&self) -> Result<()> {
        type CloseItem = (Arc<dyn LaunchHandle>, Arc<ReaperSync>, Option<PathBuf>);
        let snapshot: Vec<CloseItem> = {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| SessionError::Runtime("Host lock poisoned".into()))?;
            if guard.closed {
                return Ok(());
            }
            guard.closed = true;
            guard
                .launches
                .iter()
                .map(|l| {
                    (
                        Arc::clone(&l.rec.handle),
                        Arc::clone(&l.reaper_sync),
                        l.rec.inbox.clone(),
                    )
                })
                .collect()
        };

        // Signal SIGTERM to every live process group first so shutdown is parallel.
        for (handle, _, _) in &snapshot {
            if matches!(handle.poll(), Ok(None)) {
                let _ = handle.signal_group_term();
            }
        }
        let mut first_err: Option<SessionError> = None;
        for (handle, reaper_sync, _) in &snapshot {
            if matches!(handle.wait_timeout(Duration::from_secs(3)), Ok(None)) {
                let _ = handle.signal_group_kill();
                let _ = handle.wait_timeout(Duration::from_secs(3));
            }
            if !reaper_sync.wait_timeout(Duration::from_secs(3)) && first_err.is_none() {
                first_err = Some(SessionError::Runtime(
                    "Application reaper did not stop".to_owned(),
                ));
            }
        }

        if let Ok(mut pool_g) = self.warm_pool.lock()
            && let Some(pool) = pool_g.take()
        {
            pool.close();
        }

        if let Err(err) = self.broker.close().await
            && first_err.is_none()
        {
            first_err = Some(err.into());
        }

        for (handle, _, inbox) in &snapshot {
            if matches!(handle.poll(), Ok(Some(_)))
                && let Some(inb) = inbox
            {
                let _ = std::fs::remove_dir_all(inb);
            }
        }

        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(())
    }
}

fn spawn_reaper_thread(
    handle: Arc<dyn LaunchHandle>,
    term_flag: Arc<AtomicBool>,
    direct_ref: Option<Arc<DirectProcessControl>>,
    held: HeldResources,
    cleanup_error: Arc<Mutex<Option<String>>>,
    reaper_sync: Arc<ReaperSync>,
    changed: Arc<(Mutex<u64>, Condvar)>,
) -> Result<std::thread::JoinHandle<()>> {
    let jh = std::thread::Builder::new()
        .name("shiraz-app-reaper".to_owned())
        .spawn(move || {
            match handle.wait() {
                Ok(status) => {
                    let req_term = term_flag.load(Ordering::Acquire)
                        || direct_ref
                            .as_ref()
                            .is_some_and(|d| d.group_termination_requested());
                    let group_killed = status == -9 && req_term;
                    if status != 0 && !group_killed {
                        let _ = handle.signal_group_kill();
                    }
                }
                Err(err) => {
                    if let Ok(mut g) = cleanup_error.lock() {
                        *g = Some(err.to_string());
                    }
                }
            }
            // The async broker can observe EOF after waitpid returns. Do
            // not publish this launch as reusable while its process identity
            // is still retiring. Wait outside the host and broker locks, and
            // keep the reaper bounded if a descendant retained a descriptor.
            let retired = held.broker_done.recv_timeout(Duration::from_secs(2));
            drop(held);
            if matches!(retired, Err(std::sync::mpsc::RecvTimeoutError::Timeout))
                && let Ok(mut error) = cleanup_error.lock()
            {
                error.get_or_insert_with(|| {
                    "Broker session did not retire after child exit".to_owned()
                });
            }
            reaper_sync.mark_done();
            let (mu, cv) = &*changed;
            if let Ok(mut seq) = mu.lock() {
                *seq = seq.wrapping_add(1);
                cv.notify_all();
            }
        })?;
    Ok(jh)
}

fn default_spawn_worker(
    req: &WorkerLaunchRequest,
    shiraz_root: &Option<PathBuf>,
    broker_fd: OwnedFd,
    control_worker_fd: OwnedFd,
    launch_channel: Option<OwnedFd>,
) -> Result<Arc<dyn LaunchHandle>> {
    let out_file = File::create(req.work_dir.join("stdout.log"))?;
    let err_file = File::create(req.work_dir.join("stderr.log"))?;

    let mut pass_fds = vec![req.broker_fd, req.control_worker_fd];
    if let Some(lfd) = req.launch_channel_fd {
        pass_fds.push(lfd);
    }

    let mut cmd_argv: Vec<String> = Vec::new();
    if let Some(custom) = req.env.get("SHIRAZ_APP_WORKER").filter(|s| !s.is_empty()) {
        cmd_argv.push(custom.clone());
    } else {
        let cli = crate::service_worker::resolve_worker_cli(shiraz_root.as_deref(), &req.env)
            .ok_or_else(|| SessionError::Runtime("Activity worker requires shiraz-cli".into()))?;
        // The standalone CLI is static. Its loader is only for ART.
        if !cfg!(target_feature = "crt-static")
            && let Some(loader) = req
                .env
                .get("SHIRAZ_RUNTIME_LOADER")
                .filter(|s| !s.is_empty())
        {
            cmd_argv.push(loader.clone());
            if let Some(libs) = req
                .env
                .get("SHIRAZ_PREPEND_LIBRARY_PATH")
                .filter(|s| !s.is_empty())
            {
                cmd_argv.extend(["--library-path".into(), libs.clone()]);
            }
        }
        cmd_argv.extend([cli.to_string_lossy().into_owned(), "app-worker".into()]);
    }
    cmd_argv.push(req.registry_root.to_string_lossy().into_owned());
    cmd_argv.push(req.package.clone());
    cmd_argv.push(req.sha256.clone());
    cmd_argv.push(req.broker_fd.to_string());
    cmd_argv.push(req.settings_json.clone());
    if let Some(ref comp) = req.component {
        cmd_argv.push(comp.clone());
    }
    if let (Some(lfd), Some(cuid)) = (req.launch_channel_fd, req.caller_uid) {
        cmd_argv.push(lfd.to_string());
        cmd_argv.push(cuid.to_string());
    }

    let cwd = shiraz_root.as_deref().unwrap_or_else(|| Path::new("."));
    let child = spawn_in_new_session(&cmd_argv, cwd, &req.env, out_file, err_file, &pass_fds)?;
    drop(broker_fd);
    drop(control_worker_fd);
    drop(launch_channel);
    Ok(Arc::new(ChildLaunchHandle::new(child)))
}

fn spawn_in_new_session(
    command: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
    stdout_file: File,
    stderr_file: File,
    pass_fds: &[RawFd],
) -> Result<std::process::Child> {
    if command.is_empty() {
        return Err(SessionError::Format("Empty worker command".to_owned()));
    }
    let mut cmd = Command::new(&command[0]);
    cmd.args(&command[1..])
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file));

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let fds = pass_fds.to_vec();
        // SAFETY: Runs post-fork, pre-exec; calls only async-signal-safe `libc::setsid`
        // and `libc::fcntl` (`F_GETFD`/`F_SETFD`) on the pre-collected `fds` slice.
        unsafe {
            cmd.pre_exec(move || {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                for &fd in &fds {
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
    }
    #[cfg(not(unix))]
    let _ = pass_fds;

    Ok(cmd.spawn()?)
}

fn session_err_to_broker_err(err: SessionError) -> BrokerError {
    match err {
        SessionError::Permission(s) => BrokerError::Permission(s),
        SessionError::Format(s) => BrokerError::Format(s),
        SessionError::Value(s) => BrokerError::InvalidArgument(s),
        SessionError::Timeout(s) => BrokerError::Deadline(s),
        SessionError::QuiescenceCleanup(s) => BrokerError::QuiescenceCleanup(s),
        SessionError::RetirementCleanup(s) => BrokerError::RetirementCleanup(s),
        SessionError::Io(e) => BrokerError::Io(e),
        SessionError::Runtime(s) => BrokerError::Runtime(s),
        SessionError::Json(e) => BrokerError::Json(e),
    }
}

/// Validates a 64-hex SHA256 string (re-exported helper for callers).
pub fn is_valid_sha256(s: &str) -> bool {
    Sha256::parse(s).is_ok()
}

#[allow(dead_code)]
fn _touch_open_options(_o: &OpenOptions) {}
