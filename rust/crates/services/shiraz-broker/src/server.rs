// SPDX-License-Identifier: GPL-3.0-only
//! Async `ServiceBroker` reactor, session lifecycle, package quiescence/retirement,
//! and scheduler/dispatch host integration (`service_broker.py`).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::future::Future;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream as StdUnixStream;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

use serde_json::{Value, json};
use shiraz_registry::PackageRegistry;
use shiraz_types::is_valid_java_name;
use tokio::sync::Notify;
use tokio::task::JoinHandle;

use crate::accounts::AccountWatch;
use crate::dispatch::{run_service_restart, serve_session};
use crate::error::{BrokerError, Result};
use crate::ipc::{Identity, into_tokio_stream, shutdown_fd, socketpair_cloexec};
use crate::jobs::constraints::{deadline_expired, elapsed_ms, satisfied};
use crate::jobs::foreground_admission;
use crate::jobs::recovery::{create_lifetime, register_recovery};
use crate::jobs::scheduler::{DispatchJobFuture, JobScheduler, JobSchedulerHost};
use crate::jobs::store::JobStore;
use crate::jobs::worker::{BrokerJobContext, JobDispatch, JobProcess};
use crate::pending_intent::PendingIntentDispatch;
use crate::receivers::{DynamicReceiverTable, LiveReceiverDelivery, ReceiverProcess};
use crate::services::{CommandWorkerSpawner, RESTART_DELAYS, ServiceProcess, WorkerSpawner};
use crate::sync::dispatch::{
    AcquireWorkerFuture, ReleaseWorkerFuture, SyncDispatchHost, SyncDispatchOutcome,
    run as run_sync_dispatch,
};
use crate::sync::scheduler::{DispatchSyncFuture, SyncScheduler, SyncSchedulerHost};
use crate::sync::{ClaimedSyncRequest, SyncRequests};

pub const MAX_SESSIONS: usize = 128;
pub const MAX_BACKGROUND_PROCESSES: usize = 16;
pub const MAX_JOB_AND_SYNC_PROCESSES: usize = 64;
pub const MAX_LEASES_PER_SESSION: usize = 32;
pub const MAX_ACTIVITY_CHANNELS_PER_SESSION: usize = 4;
pub const MAX_REFS_PER_SERVICE: usize = 64;

static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_RESTART_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_FG_TOKEN: AtomicU64 = AtomicU64::new(1);

pub fn next_restart_id() -> u64 {
    NEXT_RESTART_ID.fetch_add(1, Ordering::Relaxed)
}

pub type ActivityLauncher = Arc<
    dyn Fn(&Identity, &Value) -> Pin<Box<dyn Future<Output = Result<StdUnixStream>> + Send>>
        + Send
        + Sync,
>;

pub type ProcessTerminator = Arc<dyn Fn(&Identity, i32) -> Result<()> + Send + Sync>;

#[derive(Clone)]
pub enum BrokerWorker {
    Service(Arc<ServiceProcess>),
    Receiver(Arc<ReceiverProcess>),
    LiveReceiver(Arc<LiveReceiverDelivery>),
    Job(Arc<JobProcess>),
}

impl BrokerWorker {
    pub fn id(&self) -> u64 {
        match self {
            Self::Service(s) => s.id,
            Self::Receiver(r) => r.inner.id,
            Self::LiveReceiver(l) => l.id,
            Self::Job(j) => j.inner.id,
        }
    }

    pub fn key(&self) -> &(String, String, String) {
        match self {
            Self::Service(s) => &s.key,
            Self::Receiver(r) => &r.inner.key,
            Self::LiveReceiver(l) => &l.key,
            Self::Job(j) => &j.inner.key,
        }
    }

    pub fn is_closed(&self) -> bool {
        match self {
            Self::Service(s) => s.is_closed(),
            Self::Receiver(r) => r.inner.is_closed(),
            Self::LiveReceiver(l) => l.is_closed(),
            Self::Job(j) => j.inner.is_closed(),
        }
    }

    pub async fn close(&self) -> Result<()> {
        match self {
            Self::Service(s) => s.close_arc().await,
            Self::Receiver(r) => r.close().await,
            Self::LiveReceiver(l) => l.close().await,
            Self::Job(j) => j.close().await,
        }
    }
}

pub struct SessionRecord {
    pub shutdown_fd: StdUnixStream,
    pub task: JoinHandle<()>,
    pub identity: Identity,
}

#[derive(Clone)]
pub struct StartTicketEntry {
    pub session_id: u64,
    pub lease: String,
    pub worker_id: u64,
    pub stop_token: Option<u64>,
}

#[derive(Clone)]
pub struct PendingRestart {
    pub restart_id: u64,
    pub old_worker: Arc<ServiceProcess>,
    pub identity: Identity,
    pub attempt: usize,
}

pub struct BrokerState {
    pub sessions: HashMap<u64, SessionRecord>,
    pub live_processes: HashMap<(String, String, String), u64>,
    pub foreground_admissions: HashMap<(String, String, String), u64>,
    pub receiver_hosts: HashMap<u64, StdUnixStream>,
    pub dynamic_receivers: DynamicReceiverTable,
    pub account_watches: HashMap<u64, Arc<AccountWatch>>,
    pub processes: HashMap<u64, BrokerWorker>,
    pub job_dispatches: HashMap<u64, Arc<JobDispatch>>,
    pub targets: HashMap<(String, String, String), Arc<ServiceProcess>>,
    pub spawning_targets: HashSet<(String, String, String)>,
    pub start_tickets: HashMap<i64, StartTicketEntry>,
    pub next_start_ticket: i64,
    pub service_restarts: HashMap<(String, String, String), PendingRestart>,
    pub restart_tasks: HashMap<u64, JoinHandle<()>>,
    pub pending_retirements: HashMap<(String, u32, String), HashMap<u64, BrokerWorker>>,
    pub quiesced: BTreeSet<String>,
    pub closed: bool,
    pub job_scheduler: Option<Arc<JobScheduler>>,
    pub sync_scheduler: Option<Arc<SyncScheduler>>,
}

impl BrokerState {
    pub fn active_process_count(&self) -> usize {
        self.processes
            .values()
            .filter(|item| !item.is_closed())
            .count()
    }

    pub fn has_pending_retirement_for(&self, package: &str) -> bool {
        self.pending_retirements
            .keys()
            .any(|(pkg, _, _)| pkg == package)
    }
}

/// Builder / configuration options for `ServiceBroker`.
#[derive(Default)]
pub struct BrokerOptions {
    pub activity_launcher: Option<ActivityLauncher>,
    pub process_terminator: Option<ProcessTerminator>,
    pub spawner: Option<Arc<dyn WorkerSpawner>>,
    pub data_apps_root: Option<PathBuf>,
}

/// Shared state container for `ServiceBroker`.
pub struct BrokerInner {
    pub self_weak: OnceLock<Weak<BrokerInner>>,
    pub(crate) installer: OnceLock<crate::install::Installer>,
    pub registry: PackageRegistry,
    pub handle: tokio::runtime::Handle,
    pub spawner: Arc<dyn WorkerSpawner>,
    pub data_apps_root: PathBuf,
    pub activity_launcher: Option<ActivityLauncher>,
    pub process_terminator: Option<ProcessTerminator>,
    pub ready: Arc<Notify>,
    pub pending_intent_dispatch: Arc<PendingIntentDispatch>,
    pub state: std::sync::Mutex<BrokerState>,
}

/// Async Tokio `1ZHS` `ServiceBroker` (`service_broker.py:57-1917`).
#[derive(Clone)]
pub struct ServiceBroker {
    pub inner: Arc<BrokerInner>,
}

impl ServiceBroker {
    pub fn new(registry: PackageRegistry, handle: tokio::runtime::Handle) -> Self {
        Self::with_options(registry, handle, BrokerOptions::default())
    }

    pub fn with_options(
        registry: PackageRegistry,
        handle: tokio::runtime::Handle,
        opts: BrokerOptions,
    ) -> Self {
        let data_apps_root = opts.data_apps_root.unwrap_or_else(|| {
            if let Some(root) = std::env::var_os("SHIRAZ_DATA_ROOT").filter(|v| !v.is_empty()) {
                PathBuf::from(root).join("data").join("apps")
            } else {
                registry.root().join("data").join("apps")
            }
        });
        let spawner = opts
            .spawner
            .unwrap_or_else(|| Arc::new(CommandWorkerSpawner::default()));
        let pid_dispatch = Arc::new(PendingIntentDispatch::new(registry.clone()));

        let inner = Arc::new(BrokerInner {
            self_weak: OnceLock::new(),
            installer: OnceLock::new(),
            registry,
            handle,
            spawner,
            data_apps_root,
            activity_launcher: opts.activity_launcher,
            process_terminator: opts.process_terminator,
            ready: Arc::new(Notify::new()),
            pending_intent_dispatch: pid_dispatch,
            state: std::sync::Mutex::new(BrokerState {
                sessions: HashMap::new(),
                live_processes: HashMap::new(),
                foreground_admissions: HashMap::new(),
                receiver_hosts: HashMap::new(),
                dynamic_receivers: DynamicReceiverTable::default(),
                account_watches: HashMap::new(),
                processes: HashMap::new(),
                job_dispatches: HashMap::new(),
                targets: HashMap::new(),
                spawning_targets: HashSet::new(),
                start_tickets: HashMap::new(),
                next_start_ticket: 0,
                service_restarts: HashMap::new(),
                restart_tasks: HashMap::new(),
                pending_retirements: HashMap::new(),
                quiesced: BTreeSet::new(),
                closed: false,
                job_scheduler: None,
                sync_scheduler: None,
            }),
        });
        let _ = inner.self_weak.set(Arc::downgrade(&inner));
        Self { inner }
    }

    pub fn registry(&self) -> &PackageRegistry {
        &self.inner.registry
    }

    /// Trusted-launcher API (`service_broker.py:86-144`).
    pub fn open_session(
        &self,
        package: &str,
        apk_sha256: &str,
        worker: Option<&Arc<ServiceProcess>>,
        process_name: Option<&str>,
    ) -> Result<StdUnixStream> {
        let w_info = worker.map(|w| (w.id, w.key.0.as_str(), w.key.1.as_str()));
        let (_sid, client) =
            self.inner
                .open_session_internal(package, apk_sha256, w_info, process_name)?;
        Ok(client)
    }

    /// The process reaper must distinguish child exit from completion of
    /// broker cleanup. The notification follows release of this session's
    /// identity and owned workers. It cannot revoke a replacement session.
    pub fn open_application_session(
        &self,
        package: &str,
        apk_sha256: &str,
        process_name: &str,
    ) -> Result<(StdUnixStream, std::sync::mpsc::Receiver<()>)> {
        let (done, completion) = std::sync::mpsc::channel();
        let (_, client) = self.inner.open_session_tracked(
            package,
            apk_sha256,
            None,
            Some(process_name),
            Some(done),
        )?;
        Ok((client, completion))
    }

    pub async fn start_job_scheduler(&self) -> Result<Arc<JobScheduler>> {
        let sched = {
            let mut guard = self
                .inner
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            if guard.closed {
                return Err(BrokerError::Closed("Broker closed".to_owned()));
            }
            if let Some(ref existing) = guard.job_scheduler {
                return Ok(Arc::clone(existing));
            }
            let sched = JobScheduler::new(Arc::clone(&self.inner) as Arc<dyn JobSchedulerHost>);
            guard.job_scheduler = Some(Arc::clone(&sched));
            sched
        };
        sched.start(&self.inner.handle).await;
        Ok(sched)
    }

    pub async fn start_sync_scheduler(&self) -> Result<Arc<SyncScheduler>> {
        let sched = {
            let mut guard = self
                .inner
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            if guard.closed {
                return Err(BrokerError::Closed("Broker closed".to_owned()));
            }
            if let Some(ref existing) = guard.sync_scheduler {
                return Ok(Arc::clone(existing));
            }
            let sched = SyncScheduler::new(Arc::clone(&self.inner) as Arc<dyn SyncSchedulerHost>);
            guard.sync_scheduler = Some(Arc::clone(&sched));
            sched
        };
        sched.start(&self.inner.handle).await;
        Ok(sched)
    }

    pub async fn dispatch_persisted_job(
        &self,
        package: &str,
        owner_uid: i64,
        apk_sha256: &str,
        job_id: i32,
        revision: &str,
        timeout_secs: u64,
    ) -> Result<Option<Arc<JobDispatch>>> {
        self.inner
            .dispatch_persisted_job_impl(
                package,
                owner_uid,
                apk_sha256,
                job_id,
                revision,
                timeout_secs,
            )
            .await
    }

    pub async fn dispatch_sync_request(
        &self,
        request_id: &str,
        timeout: Duration,
    ) -> Result<Option<SyncDispatchOutcome>> {
        run_sync_dispatch(&*self.inner, request_id, timeout).await
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_job(
        &self,
        owner_uid: i64,
        apk_sha256: &str,
        definition_val: &Value,
        timeout_secs: u64,
        lifetime_fd: Option<std::os::fd::OwnedFd>,
        deadline_expired: bool,
        work_claim: Option<crate::jobs::store::JobClaim>,
    ) -> Result<Arc<JobProcess>> {
        self.inner.start_job_impl(
            owner_uid,
            apk_sha256,
            definition_val,
            timeout_secs,
            lifetime_fd,
            deadline_expired,
            work_claim,
        )
    }

    /// Preempts running `JobDispatch` instances matching `(package, sha256, process)` outside lock
    /// and holds a foreground admission reservation across `action` (`foreground_admission.py`).
    pub async fn reserve_foreground_admission<F, Fut, T>(
        &self,
        package: &str,
        sha256: &str,
        process: &str,
        timeout: Duration,
        action: F,
    ) -> Result<T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let key = (package.to_owned(), sha256.to_owned(), process.to_owned());
        let token = NEXT_FG_TOKEN.fetch_add(1, Ordering::Relaxed);
        let running = {
            let mut guard = self
                .inner
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            if guard.closed || guard.quiesced.contains(package) {
                return Err(BrokerError::Runtime(
                    "Foreground broker closed or package quiesced".to_owned(),
                ));
            }
            if guard.foreground_admissions.contains_key(&key) {
                return Err(BrokerError::Runtime(
                    "Foreground process admission already pending".to_owned(),
                ));
            }
            let mut matching = Vec::new();
            for disp in guard.job_dispatches.values() {
                let svc = &disp.worker.inner.service;
                let svc_pkg = svc.get("package").and_then(Value::as_str).unwrap_or("");
                let svc_sha = svc.get("apk_sha256").and_then(Value::as_str).unwrap_or("");
                let raw_proc = svc
                    .get("process")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(svc_pkg);
                let norm_proc = if raw_proc.starts_with(':') {
                    format!("{svc_pkg}{raw_proc}")
                } else {
                    raw_proc.to_owned()
                };
                if (svc_pkg, svc_sha, norm_proc.as_str()) == (package, sha256, process) {
                    matching.push(Arc::clone(disp));
                }
            }
            guard.foreground_admissions.insert(key.clone(), token);
            matching
        };

        let res = async {
            foreground_admission::preempt_and_drain(running, timeout).await?;
            action().await
        }
        .await;

        if let Ok(mut guard) = self.inner.state.lock()
            && guard.foreground_admissions.get(&key).copied() == Some(token)
        {
            guard.foreground_admissions.remove(&key);
        }
        res
    }

    pub async fn quiesce_package(
        &self,
        package: &str,
        expected_sha256: &str,
        expected_uid: u32,
    ) -> Result<bool> {
        self.inner
            .drain_package(package, expected_sha256, expected_uid, false)
            .await
    }

    pub async fn retire_package(
        &self,
        package: &str,
        expected_sha256: &str,
        expected_uid: u32,
    ) -> Result<bool> {
        self.inner
            .drain_package(package, expected_sha256, expected_uid, true)
            .await
    }

    pub async fn resume_package(
        &self,
        package: &str,
        expected_sha256: &str,
        expected_uid: u32,
    ) -> Result<bool> {
        let mut guard = self
            .inner
            .state
            .lock()
            .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
        if guard.closed {
            return Err(BrokerError::Closed("Broker closed".to_owned()));
        }
        let rec = self.inner.registry.identity(package)?;
        if rec.sha256 != expected_sha256 || rec.uid != expected_uid {
            return Err(BrokerError::Permission(
                "Package identity changed before resume".to_owned(),
            ));
        }
        if guard.has_pending_retirement_for(package) {
            return Err(BrokerError::Runtime(
                "Package cleanup is incomplete".to_owned(),
            ));
        }
        let resumed = guard.quiesced.remove(package);
        Ok(resumed)
    }

    /// Exact 8-step shutdown sequence (`service_broker.py:1876-1911`).
    pub async fn close(&self) -> Result<()> {
        let (sessions, processes, dispatches, restart_tasks, job_sched, sync_sched, watches) = {
            let mut guard = self
                .inner
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            guard.closed = true;
            guard.service_restarts.clear();
            let restart_tasks: Vec<(u64, JoinHandle<()>)> = guard.restart_tasks.drain().collect();
            self.inner.ready.notify_waiters();

            let sessions: Vec<(u64, SessionRecord)> = guard.sessions.drain().collect();
            let mut proc_map: HashMap<u64, BrokerWorker> = std::mem::take(&mut guard.processes);
            for ret_map in guard.pending_retirements.values() {
                for (wid, w) in ret_map {
                    proc_map.insert(*wid, w.clone());
                }
            }
            let processes: Vec<BrokerWorker> = proc_map.into_values().collect();
            let dispatches: Vec<Arc<JobDispatch>> =
                guard.job_dispatches.values().cloned().collect();
            let watches: Vec<Arc<AccountWatch>> = guard.account_watches.values().cloned().collect();
            let job_sched = guard.job_scheduler.clone();
            let sync_sched = guard.sync_scheduler.clone();

            if let Some(ref js) = job_sched {
                js.signal_stop();
            }
            if let Some(ref ss) = sync_sched {
                ss.signal_stop();
            }
            (
                sessions,
                processes,
                dispatches,
                restart_tasks,
                job_sched,
                sync_sched,
                watches,
            )
        };

        let _ = self.inner.pending_intent_dispatch.close().await;
        for watch in watches {
            let _ = watch.close().await;
        }
        for (_, rec) in &sessions {
            shutdown_fd(rec.shutdown_fd.as_fd());
        }
        for process in processes {
            let _ = process.close().await;
        }
        for (_, rec) in sessions {
            if tokio::time::timeout(Duration::from_secs(12), rec.task)
                .await
                .is_err()
            {
                return Err(BrokerError::Runtime(
                    "Broker control worker did not stop".to_owned(),
                ));
            }
        }
        for (_, task) in restart_tasks {
            if tokio::time::timeout(Duration::from_secs(15), task)
                .await
                .is_err()
            {
                return Err(BrokerError::Runtime(
                    "Service restart worker did not stop".to_owned(),
                ));
            }
        }
        if let Some(js) = job_sched {
            js.close().await?;
        }
        if let Some(ss) = sync_sched {
            ss.close().await?;
        }
        for disp in dispatches {
            disp.drain(Duration::from_secs(15)).await?;
        }
        Ok(())
    }
}

pub fn normalize_process_name(package: &str, process_name: &str) -> Result<String> {
    if process_name.is_empty() || process_name.len() > 1024 {
        return Err(BrokerError::InvalidArgument(
            "Invalid host process identity".to_owned(),
        ));
    }
    if let Some(suffix) = process_name.strip_prefix(':') {
        if !is_valid_java_name(suffix) {
            return Err(BrokerError::InvalidArgument(
                "Invalid private process identity".to_owned(),
            ));
        }
        return Ok(format!("{package}:{suffix}"));
    }
    if let Some((prefix, suffix)) = process_name.split_once(':') {
        if prefix != package || !is_valid_java_name(suffix) {
            return Err(BrokerError::InvalidArgument(
                "Invalid private process identity".to_owned(),
            ));
        }
        return Ok(process_name.to_owned());
    }
    if !is_valid_java_name(process_name) {
        return Err(BrokerError::InvalidArgument(
            "Invalid host process identity".to_owned(),
        ));
    }
    Ok(process_name.to_owned())
}

impl BrokerInner {
    pub fn open_session_internal(
        self: &Arc<Self>,
        package: &str,
        apk_sha256: &str,
        worker: Option<(u64, &str, &str)>,
        process_name: Option<&str>,
    ) -> Result<(u64, StdUnixStream)> {
        self.open_session_tracked(package, apk_sha256, worker, process_name, None)
    }

    fn open_session_tracked(
        self: &Arc<Self>,
        package: &str,
        apk_sha256: &str,
        worker: Option<(u64, &str, &str)>,
        process_name: Option<&str>,
        done: Option<std::sync::mpsc::Sender<()>>,
    ) -> Result<(u64, StdUnixStream)> {
        let norm_proc = match process_name {
            Some(pn) => Some(normalize_process_name(package, pn)?),
            None => None,
        };
        if let Some((_, w_pkg, w_sha)) = worker
            && (w_pkg != package || w_sha != apk_sha256)
        {
            return Err(BrokerError::Permission(
                "Worker session identity mismatch".to_owned(),
            ));
        }

        let (server_std, client_std) = socketpair_cloexec()?;
        let server_shutdown = crate::ipc::dup_std_stream(&server_std)?;
        let _rt_guard = self.handle.enter();
        let tokio_server = into_tokio_stream(server_std)?;
        let sid = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);

        let identity = {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            if guard.quiesced.contains(package) {
                return Err(BrokerError::Runtime(
                    "Package is quiesced for update".to_owned(),
                ));
            }
            if guard.has_pending_retirement_for(package) {
                return Err(BrokerError::Runtime(
                    "Package retirement cleanup is incomplete".to_owned(),
                ));
            }
            let record = self.registry.identity(package)?;
            if record.sha256 != apk_sha256 {
                return Err(BrokerError::Permission(
                    "Launch APK does not match enrolled package".to_owned(),
                ));
            }
            let identity = Identity {
                package: record.package,
                uid: record.uid,
                sha256: record.sha256,
                worker_id: worker.map(|(id, _, _)| id),
                process_name: norm_proc.clone(),
            };
            if let Some(ref pname) = norm_proc {
                let pkey = (package.to_owned(), apk_sha256.to_owned(), pname.clone());
                if guard.live_processes.contains_key(&pkey) {
                    return Err(BrokerError::Runtime(
                        "Android process already has a live broker session".to_owned(),
                    ));
                }
                guard.live_processes.insert(pkey, sid);
            }
            if guard.closed {
                if let Some(ref pname) = norm_proc {
                    guard.live_processes.remove(&(
                        package.to_owned(),
                        apk_sha256.to_owned(),
                        pname.clone(),
                    ));
                }
                return Err(BrokerError::Closed("Broker closed".to_owned()));
            }
            if guard.sessions.len() >= MAX_SESSIONS {
                if let Some(ref pname) = norm_proc {
                    guard.live_processes.remove(&(
                        package.to_owned(),
                        apk_sha256.to_owned(),
                        pname.clone(),
                    ));
                }
                return Err(BrokerError::Runtime("Broker session limit".to_owned()));
            }

            let inner_bg = Arc::clone(self);
            let id_bg = identity.clone();
            let task = self.handle.spawn(async move {
                serve_session(inner_bg, sid, tokio_server, id_bg).await;
                if let Some(done) = done {
                    let _ = done.send(());
                }
            });

            guard.sessions.insert(
                sid,
                SessionRecord {
                    shutdown_fd: server_shutdown,
                    task,
                    identity: identity.clone(),
                },
            );
            identity
        };
        let _ = identity;
        Ok((sid, client_std))
    }

    pub fn abort_session(&self, session_id: u64) {
        if session_id == 0 {
            return;
        }
        self.pending_intent_dispatch.revoke(session_id);
        if let Ok(mut guard) = self.state.lock() {
            if let Some(rec) = guard.sessions.remove(&session_id) {
                shutdown_fd(rec.shutdown_fd.as_fd());
                rec.task.abort();
                if let Some(ref pname) = rec.identity.process_name {
                    let pkey = (
                        rec.identity.package.clone(),
                        rec.identity.sha256.clone(),
                        pname.clone(),
                    );
                    if guard.live_processes.get(&pkey).copied() == Some(session_id) {
                        guard.live_processes.remove(&pkey);
                    }
                }
                guard.dynamic_receivers.remove_session(session_id);
                if let Some(host) = guard.receiver_hosts.remove(&session_id) {
                    shutdown_fd(host.as_fd());
                }
            }
            guard
                .start_tickets
                .retain(|_, entry| entry.session_id != session_id);
            self.ready.notify_waiters();
        }
    }

    pub async fn drain_package(
        self: &Arc<Self>,
        package: &str,
        expected_sha256: &str,
        expected_uid: u32,
        retire: bool,
    ) -> Result<bool> {
        let retirement_key = (package.to_owned(), expected_uid, expected_sha256.to_owned());
        let (retired, sessions, processes) = {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            if guard.closed {
                return Err(BrokerError::Closed("Broker closed".to_owned()));
            }
            let retired = if retire {
                self.registry
                    .retire(package, expected_sha256, i64::from(expected_uid))?
            } else {
                let rec = self.registry.identity(package)?;
                if rec.sha256 != expected_sha256 || rec.uid != expected_uid {
                    return Err(BrokerError::Permission(
                        "Package identity changed before quiescence".to_owned(),
                    ));
                }
                guard.quiesced.insert(package.to_owned());
                self.ready.notify_waiters();
                true
            };

            guard
                .service_restarts
                .retain(|k, _| k.0 != package || k.1 != expected_sha256);
            self.ready.notify_waiters();

            let sids: Vec<u64> = guard
                .sessions
                .iter()
                .filter_map(|(&sid, rec)| {
                    (rec.identity.package == package
                        && rec.identity.uid == expected_uid
                        && rec.identity.sha256 == expected_sha256)
                        .then_some(sid)
                })
                .collect();
            let mut sessions = Vec::with_capacity(sids.len());
            for sid in sids {
                if let Some(rec) = guard.sessions.remove(&sid) {
                    sessions.push(rec);
                }
            }

            let mut proc_map: HashMap<u64, BrokerWorker> = HashMap::new();
            let matching_pids: Vec<u64> = guard
                .processes
                .iter()
                .filter_map(|(&wid, w)| {
                    (w.key().0 == package && w.key().1 == expected_sha256).then_some(wid)
                })
                .collect();
            for wid in matching_pids {
                if let Some(w) = guard.processes.remove(&wid) {
                    if let BrokerWorker::Service(ref svc) = w
                        && guard.targets.get(&svc.key).is_some_and(|t| t.id == svc.id)
                    {
                        guard.targets.remove(&svc.key);
                    }
                    proc_map.insert(wid, w);
                }
            }
            if let Some(prev) = guard.pending_retirements.get(&retirement_key) {
                for (wid, w) in prev {
                    proc_map.insert(*wid, w.clone());
                }
            }
            guard
                .pending_retirements
                .insert(retirement_key.clone(), proc_map.clone());
            let processes: Vec<BrokerWorker> = proc_map.into_values().collect();
            (retired, sessions, processes)
        };

        let _ = self.pending_intent_dispatch.close().await;
        for rec in &sessions {
            shutdown_fd(rec.shutdown_fd.as_fd());
        }

        let mut failures: Vec<String> = Vec::new();
        for process in processes {
            match process.close().await {
                Ok(()) => {
                    if let Ok(mut guard) = self.state.lock()
                        && let Some(ret_map) = guard.pending_retirements.get_mut(&retirement_key)
                    {
                        ret_map.remove(&process.id());
                    }
                }
                Err(e) => failures.push(e.to_string()),
            }
        }
        for rec in sessions {
            if tokio::time::timeout(Duration::from_secs(12), rec.task)
                .await
                .is_err()
            {
                failures.push("Retired package control worker did not stop".to_owned());
            }
        }

        if failures.is_empty() {
            if let Ok(mut guard) = self.state.lock() {
                guard.pending_retirements.remove(&retirement_key);
                if retire {
                    guard.quiesced.remove(package);
                }
                self.ready.notify_waiters();
            }
            return Ok(retired);
        }

        if retire {
            Err(BrokerError::RetirementCleanup(
                "Package revoked; retirement cleanup is incomplete".to_owned(),
            ))
        } else {
            Err(BrokerError::QuiescenceCleanup(
                "Package quiesced; cleanup is incomplete".to_owned(),
            ))
        }
    }

    pub async fn release_worker(&self, worker: &BrokerWorker) {
        let last = match worker {
            BrokerWorker::Service(svc) => {
                let mut guard = match self.state.lock() {
                    Ok(g) => g,
                    Err(_) => return,
                };
                let last = {
                    let Ok(mut meta) = svc.meta.lock() else {
                        return;
                    };
                    meta.references = meta.references.saturating_sub(1);
                    meta.references == 0 && !meta.started
                };
                if last && guard.targets.get(&svc.key).is_some_and(|t| t.id == svc.id) {
                    guard.targets.remove(&svc.key);
                }
                last
            }
            BrokerWorker::Receiver(rcv) => {
                let Ok(mut meta) = rcv.inner.meta.lock() else {
                    return;
                };
                meta.references = meta.references.saturating_sub(1);
                meta.references == 0 && !meta.started
            }
            BrokerWorker::LiveReceiver(live) => {
                let prev = live.references.fetch_sub(1, Ordering::AcqRel);
                prev <= 1
            }
            BrokerWorker::Job(job) => {
                let Ok(mut meta) = job.inner.meta.lock() else {
                    return;
                };
                meta.references = meta.references.saturating_sub(1);
                meta.references == 0 && !meta.started
            }
        };

        if last {
            let _ = worker.close().await;
            if let Ok(mut guard) = self.state.lock() {
                guard.processes.remove(&worker.id());
                self.ready.notify_waiters();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn start_job_impl(
        self: &Arc<Self>,
        owner_uid: i64,
        apk_sha256: &str,
        definition_val: &Value,
        timeout_secs: u64,
        lifetime_fd: Option<std::os::fd::OwnedFd>,
        deadline_expired: bool,
        work_claim: Option<crate::jobs::store::JobClaim>,
    ) -> Result<Arc<JobProcess>> {
        let def = shiraz_wire::job_definition::JobDefinition::from_json_value(definition_val)?;
        let (service, pkg, closed_or_quiesced, pending_retire, proc_cap) = {
            let guard = self
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            if guard.closed {
                return Err(BrokerError::Closed("Broker closed".to_owned()));
            }
            let auth =
                self.registry
                    .authorize_job(owner_uid, apk_sha256, def.component.as_str())?;
            let quiesced = guard.quiesced.contains(&auth.package);
            let pending_retire = guard.has_pending_retirement_for(&auth.package);
            let count = guard.processes.len();
            let svc_val = crate::jobs::build_job_service_summary(
                &auth.package,
                auth.uid,
                &auth.apk_sha256,
                &auth.service,
            );
            (svc_val, auth.package, quiesced, pending_retire, count)
        };
        if closed_or_quiesced {
            return Err(BrokerError::Permission("Job package quiesced".to_owned()));
        }
        if pending_retire {
            return Err(BrokerError::Runtime(
                "Package is quiesced / retiring".to_owned(),
            ));
        }
        if proc_cap >= MAX_JOB_AND_SYNC_PROCESSES {
            return Err(BrokerError::Runtime("Broker worker limit".to_owned()));
        }

        let job_proc = JobProcess::spawn(
            Arc::clone(self) as Arc<dyn BrokerJobContext>,
            &*self.spawner,
            service,
            definition_val,
            timeout_secs,
            lifetime_fd,
            deadline_expired,
            work_claim,
        )?;

        let post_err: Option<BrokerError> = match self.state.lock() {
            Ok(mut guard) => {
                if guard.closed {
                    Some(BrokerError::Closed("Broker closed".to_owned()))
                } else if guard.quiesced.contains(&pkg) || guard.has_pending_retirement_for(&pkg) {
                    Some(BrokerError::Runtime(
                        "Package is quiesced / retiring".to_owned(),
                    ))
                } else if guard.processes.len() >= MAX_JOB_AND_SYNC_PROCESSES {
                    Some(BrokerError::Runtime(
                        "Broker process limit exceeded".to_owned(),
                    ))
                } else if let Err(err) =
                    self.registry
                        .authorize_job(owner_uid, apk_sha256, def.component.as_str())
                {
                    Some(BrokerError::from(err))
                } else {
                    guard
                        .processes
                        .insert(job_proc.inner.id, BrokerWorker::Job(Arc::clone(&job_proc)));
                    None
                }
            }
            Err(_) => Some(BrokerError::Runtime("Broker lock poisoned".to_owned())),
        };
        if let Some(err) = post_err {
            let _ = job_proc.inner.close_blocking();
            self.abort_session(job_proc.session_id);
            return Err(err);
        }
        Ok(job_proc)
    }

    pub async fn dispatch_persisted_job_impl(
        self: &Arc<Self>,
        package: &str,
        owner_uid: i64,
        apk_sha256: &str,
        job_id: i32,
        revision: &str,
        timeout_secs: u64,
    ) -> Result<Option<Arc<JobDispatch>>> {
        if !(1..=600).contains(&timeout_secs) {
            return Err(BrokerError::InvalidArgument(
                "Job worker timeout must be 1..600 seconds".to_owned(),
            ));
        }

        let precheck = {
            let guard = self
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            if guard.closed || guard.quiesced.contains(package) {
                return Err(BrokerError::Runtime(
                    "Job broker closed or package quiesced".to_owned(),
                ));
            }
            if guard.processes.len() >= MAX_JOB_AND_SYNC_PROCESSES
                || guard.job_dispatches.len() >= MAX_JOB_AND_SYNC_PROCESSES
                || guard.has_pending_retirement_for(package)
            {
                return Ok(None);
            }
            true
        };
        let _ = precheck;

        let lease = self.registry.lease(package, apk_sha256)?;
        if i64::from(lease.identity().uid) != owner_uid {
            return Err(BrokerError::Permission(
                "Job owner identity mismatch".to_owned(),
            ));
        }

        let store = JobStore::new(&self.registry);
        let rows = store.listing(owner_uid, apk_sha256)?;
        let Some(current) = rows
            .into_iter()
            .find(|r| r.id == job_id && r.revision == revision)
        else {
            return Ok(None);
        };

        let is_deadline_expired = deadline_expired(
            i64::from(current.attempts),
            current.deadline_elapsed_ms,
            elapsed_ms()?,
        )?;
        if !satisfied(
            &current.definition,
            &self.data_apps_root,
            package,
            is_deadline_expired,
        ) {
            return Ok(None);
        }

        let auth = self.registry.authorize_job(
            owner_uid,
            apk_sha256,
            current.definition.component.as_str(),
        )?;
        let raw_proc = auth
            .service
            .get("process")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or(package);
        let norm_proc = if raw_proc.starts_with(':') {
            format!("{package}{raw_proc}")
        } else {
            raw_proc.to_owned()
        };

        {
            let guard = self
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            if guard.closed || guard.quiesced.contains(package) {
                return Err(BrokerError::Runtime(
                    "Job broker closed or package quiesced".to_owned(),
                ));
            }
            if guard.processes.len() >= MAX_JOB_AND_SYNC_PROCESSES
                || guard.job_dispatches.len() >= MAX_JOB_AND_SYNC_PROCESSES
                || guard.has_pending_retirement_for(package)
            {
                return Ok(None);
            }
            let pkey = (package.to_owned(), apk_sha256.to_owned(), norm_proc);
            if guard.live_processes.contains_key(&pkey)
                || guard.foreground_admissions.contains_key(&pkey)
            {
                return Ok(None);
            }
        }

        let Some(claim) = store.claim(owner_uid, apk_sha256, job_id, revision, true)? else {
            return Ok(None);
        };

        let claim_val = json!({
            "id": claim.id,
            "owner_uid": claim.owner_uid,
            "apk_sha256": claim.apk_sha256,
            "revision": claim.revision,
            "token": claim.token,
        });

        let mut lifetime_opt = None;
        let launch_res: Result<Arc<JobDispatch>> = (|| {
            let lifetime = create_lifetime(self.registry.root(), &claim.token)?;
            lifetime_opt = Some(lifetime);
            let lt_ref = lifetime_opt
                .as_ref()
                .ok_or_else(|| BrokerError::Runtime("Lifetime missing".to_owned()))?;
            register_recovery(&self.registry, &claim, lt_ref)?;
            let lt_dup = lt_ref.dup_fd()?;
            let worker = self.start_job_impl(
                owner_uid,
                apk_sha256,
                &claim.definition_json,
                timeout_secs,
                Some(lt_dup),
                is_deadline_expired,
                Some(claim.clone()),
            )?;
            let lt_taken = lifetime_opt.take();
            let disp = JobDispatch::start_supervisor(
                Arc::clone(self) as Arc<dyn BrokerJobContext>,
                claim.clone(),
                worker,
                lt_taken,
                package.to_owned(),
                is_deadline_expired,
            );
            let mut guard = self
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            guard.job_dispatches.insert(disp.id, Arc::clone(&disp));
            Ok(disp)
        })();

        drop(lease);
        match launch_res {
            Ok(disp) => Ok(Some(disp)),
            Err(err) => {
                if let Some(mut lt) = lifetime_opt {
                    lt.close();
                }
                Err(BrokerError::JobLaunch {
                    claim: claim_val,
                    source: Box::new(err),
                })
            }
        }
    }

    pub fn spawn_restart_task_locked(
        self: &Arc<Self>,
        guard: &mut BrokerState,
        pending: PendingRestart,
    ) {
        if guard.closed {
            return;
        }
        let rid = pending.restart_id;
        let this = Arc::clone(self);
        let task = self.handle.spawn(async move {
            run_service_restart(this, pending).await;
        });
        guard.restart_tasks.insert(rid, task);
    }

    pub fn spawn_restart_task(self: &Arc<Self>, pending: PendingRestart) {
        if let Ok(mut guard) = self.state.lock() {
            self.spawn_restart_task_locked(&mut guard, pending);
        }
    }

    pub fn queue_service_restart(
        guard: &mut BrokerState,
        worker: &Arc<ServiceProcess>,
        identity: &Identity,
    ) -> Option<PendingRestart> {
        let Ok(meta) = worker.meta.lock() else {
            return None;
        };
        let attempt = meta.restart_attempt;
        let mode = meta.restart_mode;
        let redeliver = mode == Some(3) && !meta.start_state.intents.is_empty();
        if guard.closed
            || guard.quiesced.contains(&identity.package)
            || !guard
                .targets
                .get(&worker.key)
                .is_some_and(|t| t.id == worker.id)
            || !meta.started
            || !(mode == Some(1) || redeliver)
            || meta.restart_suppressed
            || !worker.service.is_object()
            || attempt >= RESTART_DELAYS.len()
        {
            return None;
        }
        let pending = PendingRestart {
            restart_id: next_restart_id(),
            old_worker: Arc::clone(worker),
            identity: identity.clone(),
            attempt: attempt + 1,
        };
        guard
            .service_restarts
            .insert(worker.key.clone(), pending.clone());
        Some(pending)
    }
}

impl BrokerJobContext for BrokerInner {
    fn registry(&self) -> &PackageRegistry {
        &self.registry
    }

    fn runtime_handle(&self) -> &tokio::runtime::Handle {
        &self.handle
    }

    fn open_job_session(
        &self,
        package: &str,
        apk_sha256: &str,
        process_name: &str,
    ) -> Result<(u64, StdUnixStream)> {
        let arc = self
            .self_weak
            .get()
            .and_then(Weak::upgrade)
            .ok_or_else(|| BrokerError::Runtime("Broker inner unavailable".to_owned()))?;
        arc.open_session_internal(package, apk_sha256, None, Some(process_name))
    }

    fn abort_job_session(&self, session_id: u64) {
        self.abort_session(session_id);
    }

    fn is_session_alive(&self, session_id: u64) -> bool {
        self.state
            .lock()
            .is_ok_and(|g| g.sessions.contains_key(&session_id))
    }

    fn ready_notify(&self) -> &Arc<Notify> {
        &self.ready
    }

    fn remove_process(&self, worker_id: u64) {
        if let Ok(mut g) = self.state.lock() {
            g.processes.remove(&worker_id);
            self.ready.notify_waiters();
        }
    }

    fn remove_job_dispatch(&self, dispatch_id: u64) {
        if let Ok(mut g) = self.state.lock() {
            g.job_dispatches.remove(&dispatch_id);
        }
    }
}

impl JobSchedulerHost for BrokerInner {
    fn registry(&self) -> &PackageRegistry {
        &self.registry
    }

    fn data_apps_root(&self) -> &PathBuf {
        &self.data_apps_root
    }

    fn is_closed(&self) -> bool {
        self.state.lock().is_ok_and(|g| g.closed)
    }

    fn is_quiesced(&self, package: &str) -> bool {
        self.state
            .lock()
            .is_ok_and(|g| g.quiesced.contains(package))
    }

    fn active_dispatches(&self) -> Vec<Arc<JobDispatch>> {
        self.state
            .lock()
            .map(|g| g.job_dispatches.values().cloned().collect())
            .unwrap_or_default()
    }

    fn active_dispatch_count(&self) -> usize {
        self.state
            .lock()
            .map(|g| g.job_dispatches.len())
            .unwrap_or(0)
    }

    fn dispatch_persisted_job<'a>(
        &'a self,
        package: &'a str,
        owner_uid: i64,
        apk_sha256: &'a str,
        job_id: i32,
        revision: &'a str,
    ) -> DispatchJobFuture<'a> {
        Box::pin(async move {
            let arc = self
                .self_weak
                .get()
                .and_then(Weak::upgrade)
                .ok_or_else(|| BrokerError::Runtime("Broker inner unavailable".to_owned()))?;
            arc.dispatch_persisted_job_impl(package, owner_uid, apk_sha256, job_id, revision, 60)
                .await
        })
    }
}

impl SyncSchedulerHost for BrokerInner {
    fn registry(&self) -> &PackageRegistry {
        &self.registry
    }

    fn is_closed(&self) -> bool {
        self.state.lock().is_ok_and(|g| g.closed)
    }

    fn dispatch_sync_request<'a>(&'a self, request_id: &'a str) -> DispatchSyncFuture<'a> {
        Box::pin(async move { run_sync_dispatch(self, request_id, Duration::from_secs(30)).await })
    }
}

struct SyncSpawnReservation {
    inner: Arc<BrokerInner>,
    key: Option<(String, String, String)>,
}

impl SyncSpawnReservation {
    fn disarm(&mut self) {
        self.key = None;
    }
}

impl Drop for SyncSpawnReservation {
    fn drop(&mut self) {
        if let Some(key) = self.key.take()
            && let Ok(mut guard) = self.inner.state.lock()
        {
            guard.spawning_targets.remove(&key);
            self.inner.ready.notify_waiters();
        }
    }
}

impl SyncDispatchHost for BrokerInner {
    fn registry(&self) -> &PackageRegistry {
        &self.registry
    }

    fn is_closed(&self) -> bool {
        self.state.lock().is_ok_and(|g| g.closed)
    }

    fn acquire_sync_worker<'a>(&'a self, request_id: &'a str) -> AcquireWorkerFuture<'a> {
        Box::pin(async move {
            let arc = self
                .self_weak
                .get()
                .and_then(Weak::upgrade)
                .ok_or_else(|| BrokerError::Runtime("Broker inner unavailable".to_owned()))?;

            let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
            let (pkg, sha, key, adapter, claim, existing_worker, mut reservation) = loop {
                let notified = self.ready.notified();
                struct SyncAcquireReady {
                    pkg: String,
                    sha: String,
                    key: (String, String, String),
                    adapter: Value,
                    claim: ClaimedSyncRequest,
                    existing_worker: Option<Arc<ServiceProcess>>,
                    reservation: Option<SyncSpawnReservation>,
                }
                enum Step {
                    Wait,
                    Done(Box<SyncAcquireReady>),
                    None,
                }
                let step = {
                    let mut guard = self
                        .state
                        .lock()
                        .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                    if guard.closed {
                        return Err(BrokerError::Closed("Sync broker closed".to_owned()));
                    }
                    let pending = SyncRequests::new(&self.registry)
                        .pending()?
                        .into_iter()
                        .find(|item| item.request_id == request_id);
                    let Some(pending) = pending else {
                        return Ok(None);
                    };
                    let adapter = pending.adapter.clone();
                    let pkg = adapter["package"].as_str().unwrap_or("").to_owned();
                    let sha = adapter["apk_sha256"].as_str().unwrap_or("").to_owned();
                    let comp = adapter["component"].as_str().unwrap_or("").to_owned();
                    let raw_proc = adapter["process"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&pkg);
                    let norm_proc = if raw_proc.starts_with(':') {
                        format!("{pkg}{raw_proc}")
                    } else {
                        raw_proc.to_owned()
                    };

                    if guard.quiesced.contains(&pkg) || guard.has_pending_retirement_for(&pkg) {
                        Step::None
                    } else {
                        let key = (pkg.clone(), sha.clone(), comp);
                        if guard.spawning_targets.contains(&key) {
                            Step::Wait
                        } else {
                            let existing_worker =
                                guard.targets.get(&key).filter(|w| !w.is_closed()).cloned();

                            if let Some(ref w) = existing_worker {
                                if w.meta
                                    .lock()
                                    .is_ok_and(|m| m.references >= MAX_REFS_PER_SERVICE)
                                {
                                    Step::None
                                } else {
                                    let Some(claim) = SyncRequests::new(&self.registry)
                                        .claim(request_id, None)?
                                    else {
                                        return Ok(None);
                                    };
                                    if claim.request.adapter != adapter {
                                        let _ = SyncRequests::new(&self.registry).finish(
                                            request_id,
                                            &claim.claim_token,
                                            false,
                                            None,
                                            0,
                                            None,
                                        );
                                        Step::None
                                    } else {
                                        Step::Done(Box::new(SyncAcquireReady {
                                            pkg,
                                            sha,
                                            key,
                                            adapter,
                                            claim,
                                            existing_worker,
                                            reservation: None,
                                        }))
                                    }
                                }
                            } else {
                                let pkey = (pkg.clone(), sha.clone(), norm_proc);
                                if guard.live_processes.contains_key(&pkey)
                                    || guard.processes.len() >= MAX_JOB_AND_SYNC_PROCESSES
                                {
                                    Step::None
                                } else {
                                    let Some(claim) = SyncRequests::new(&self.registry)
                                        .claim(request_id, None)?
                                    else {
                                        return Ok(None);
                                    };
                                    if claim.request.adapter != adapter {
                                        let _ = SyncRequests::new(&self.registry).finish(
                                            request_id,
                                            &claim.claim_token,
                                            false,
                                            None,
                                            0,
                                            None,
                                        );
                                        Step::None
                                    } else {
                                        guard.spawning_targets.insert(key.clone());
                                        let res = SyncSpawnReservation {
                                            inner: Arc::clone(&arc),
                                            key: Some(key.clone()),
                                        };
                                        Step::Done(Box::new(SyncAcquireReady {
                                            pkg,
                                            sha,
                                            key,
                                            adapter,
                                            claim,
                                            existing_worker: None,
                                            reservation: Some(res),
                                        }))
                                    }
                                }
                            }
                        }
                    }
                };

                match step {
                    Step::None => return Ok(None),
                    Step::Wait => {
                        let now = tokio::time::Instant::now();
                        if now >= deadline {
                            return Ok(None);
                        }
                        let _ = tokio::time::timeout_at(deadline, notified).await;
                    }
                    Step::Done(ready) => {
                        let SyncAcquireReady {
                            pkg,
                            sha,
                            key,
                            adapter,
                            claim,
                            existing_worker,
                            reservation,
                        } = *ready;
                        break (pkg, sha, key, adapter, claim, existing_worker, reservation);
                    }
                }
            };

            if let Some(worker) = existing_worker {
                if let Ok(mut meta) = worker.meta.lock() {
                    meta.references += 1;
                }
                return Ok(Some((claim, worker, sha)));
            }

            let claim_val = json!({
                "request_id": claim.request.request_id,
                "claim_token": claim.claim_token,
                "adapter": claim.request.adapter,
            });

            let last_sid = Arc::new(AtomicU64::new(0));
            let sid_cap = Arc::clone(&last_sid);
            let sid_abort = Arc::clone(&last_sid);
            let arc_for_session = Arc::clone(&arc);
            let arc_for_abort = Arc::clone(&arc);
            let open_cb = move |p: &str, s: &str, wid: Option<u64>, pn: Option<&str>| {
                let w_info = wid.map(|id| (id, p, s));
                let (sid, stream) = arc_for_session.open_session_internal(p, s, w_info, pn)?;
                sid_cap.store(sid, Ordering::Release);
                Ok(stream)
            };
            let abort_cb = move || {
                arc_for_abort.abort_session(sid_abort.load(Ordering::Acquire));
            };
            let spawned = match ServiceProcess::spawn_service_with_abort(
                &self.registry,
                &*self.spawner,
                &open_cb,
                abort_cb,
                adapter,
            ) {
                Ok(w) => w,
                Err(err) => {
                    return Err(BrokerError::SyncDispatch {
                        claim: claim_val,
                        retained: true,
                        source: Box::new(err),
                    });
                }
            };

            enum PostSpawn {
                Use(Arc<ServiceProcess>),
                DiscardAndUse(Arc<ServiceProcess>),
                DiscardNone,
                DiscardAborted,
            }

            let post = {
                let mut g2 = self
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                g2.spawning_targets.remove(&key);
                if let Some(ref mut r) = reservation {
                    r.disarm();
                }
                self.ready.notify_waiters();

                if g2.closed || g2.quiesced.contains(&pkg) || g2.has_pending_retirement_for(&pkg) {
                    PostSpawn::DiscardAborted
                } else if let Some(existing) =
                    g2.targets.get(&key).filter(|w| !w.is_closed()).cloned()
                {
                    let ok = existing.meta.lock().is_ok_and(|mut m| {
                        if m.references < MAX_REFS_PER_SERVICE {
                            m.references += 1;
                            true
                        } else {
                            false
                        }
                    });
                    if ok {
                        PostSpawn::DiscardAndUse(existing)
                    } else {
                        PostSpawn::DiscardNone
                    }
                } else if g2.processes.len() >= MAX_JOB_AND_SYNC_PROCESSES {
                    PostSpawn::DiscardNone
                } else {
                    g2.targets.insert(key, Arc::clone(&spawned));
                    g2.processes
                        .insert(spawned.id, BrokerWorker::Service(Arc::clone(&spawned)));
                    if let Ok(mut meta) = spawned.meta.lock() {
                        meta.references += 1;
                    }
                    PostSpawn::Use(Arc::clone(&spawned))
                }
            };

            match post {
                PostSpawn::Use(w) => Ok(Some((claim, w, sha))),
                PostSpawn::DiscardAndUse(existing) => {
                    let _ = spawned.close_arc().await;
                    Ok(Some((claim, existing, sha)))
                }
                PostSpawn::DiscardNone | PostSpawn::DiscardAborted => {
                    let close_res = spawned.close_arc().await;
                    let retained = close_res.is_err()
                        || !spawned.meta.lock().is_ok_and(|m| m.cleanup_complete);
                    if !retained {
                        let _ = SyncRequests::new(&self.registry).finish(
                            request_id,
                            &claim.claim_token,
                            false,
                            None,
                            0,
                            None,
                        );
                    }
                    if matches!(post, PostSpawn::DiscardAborted) {
                        Err(BrokerError::SyncDispatch {
                            claim: claim_val,
                            retained,
                            source: Box::new(BrokerError::Closed(
                                "Sync broker closed or package quiesced".to_owned(),
                            )),
                        })
                    } else {
                        Ok(None)
                    }
                }
            }
        })
    }

    fn release_sync_worker<'a>(
        &'a self,
        worker: &'a Arc<ServiceProcess>,
    ) -> ReleaseWorkerFuture<'a> {
        let bw = BrokerWorker::Service(Arc::clone(worker));
        Box::pin(async move {
            self.release_worker(&bw).await;
        })
    }
}
