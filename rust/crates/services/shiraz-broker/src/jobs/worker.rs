// SPDX-License-Identifier: GPL-3.0-only
//! `JobProcess` and `JobDispatch` (`job_process.py`, `job_dispatch.py`).

use std::collections::BTreeSet;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use shiraz_registry::PackageRegistry;
use shiraz_wire::job_definition::JobDefinition;
use tokio::sync::{Mutex as AsyncMutex, Notify, watch};

use crate::error::{BrokerError, Result};
use crate::ipc::{
    into_tokio_stream, read_packet_async, shutdown_fd, write_packet_async, write_packet_sync,
};
use crate::jobs::handle_job_work;
use crate::jobs::recovery::JobLifetime;
use crate::jobs::store::{JobClaim, JobStore};
use crate::services::{ServiceProcess, WorkerSpawner};

static NEXT_DISPATCH_ID: AtomicU64 = AtomicU64::new(1);

/// Broker callbacks needed by `JobProcess` and `JobDispatch` without circular imports.
pub trait BrokerJobContext: Send + Sync {
    fn registry(&self) -> &PackageRegistry;
    fn runtime_handle(&self) -> &tokio::runtime::Handle;
    fn open_job_session(
        &self,
        package: &str,
        apk_sha256: &str,
        process_name: &str,
    ) -> Result<(u64, StdUnixStream)>;
    fn abort_job_session(&self, session_id: u64);
    fn is_session_alive(&self, session_id: u64) -> bool;
    fn ready_notify(&self) -> &Arc<Notify>;
    fn remove_process(&self, worker_id: u64);
    fn remove_job_dispatch(&self, dispatch_id: u64);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobDispatchResult {
    pub applied: bool,
    pub retry: bool,
}

/// One broker-owned job execution (`job_process.py`).
pub struct JobProcess {
    pub inner: Arc<ServiceProcess>,
    pub definition: JobDefinition,
    pub definition_json: Value,
    pub timeout_secs: u64,
    pub deadline_expired: bool,
    pub work_claim: Option<JobClaim>,
    pub session_id: u64,
    done_rx: watch::Receiver<bool>,
    definition_sent_rx: watch::Receiver<bool>,
    cancelled: AtomicBool,
    terminal_cleanup_complete: AtomicBool,
    error: std::sync::Mutex<Option<String>>,
    retry: std::sync::Mutex<Option<bool>>,
    stop_reason: AtomicI32,
    stop_lock: AsyncMutex<()>,
    stop_requested: AtomicBool,
}

impl JobProcess {
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        ctx: Arc<dyn BrokerJobContext>,
        spawner: &dyn WorkerSpawner,
        service: Value,
        definition_val: &Value,
        timeout_secs: u64,
        lifetime_fd: Option<OwnedFd>,
        deadline_expired: bool,
        work_claim: Option<JobClaim>,
    ) -> Result<Arc<Self>> {
        if !(1..=600).contains(&timeout_secs) {
            return Err(BrokerError::InvalidArgument(
                "Job worker timeout must be 1..600 seconds".to_owned(),
            ));
        }
        let definition = JobDefinition::from_json_value(definition_val)?;
        if deadline_expired && definition.deadline_ms.is_none() {
            return Err(BrokerError::InvalidArgument(
                "Deadline expiry requires a deadline".to_owned(),
            ));
        }
        let svc_comp = service["component"].as_str().unwrap_or("").to_owned();
        if definition.component.as_str() != svc_comp {
            return Err(BrokerError::Permission(
                "Job worker component mismatch".to_owned(),
            ));
        }
        let svc_uid = service["uid"].as_i64().unwrap_or(-1);
        let svc_sha = service["apk_sha256"].as_str().unwrap_or("").to_owned();
        if let Some(ref wc) = work_claim
            && (wc.owner_uid != svc_uid || wc.apk_sha256 != svc_sha || wc.id != definition.id)
        {
            return Err(BrokerError::Permission(
                "Job work claim identity mismatch".to_owned(),
            ));
        }

        let captured_sid = Arc::new(AtomicU64::new(0));
        let cap_sid_clone = Arc::clone(&captured_sid);
        let cap_sid_abort = Arc::clone(&captured_sid);
        let ctx_open = Arc::clone(&ctx);
        let ctx_abort = Arc::clone(&ctx);
        let open_session_cb =
            move |pkg: &str, sha: &str, _worker_id: Option<u64>, proc_opt: Option<&str>| {
                let proc_name = proc_opt.unwrap_or(pkg);
                let (sid, stream) = ctx_open.open_job_session(pkg, sha, proc_name)?;
                cap_sid_clone.store(sid, Ordering::Release);
                Ok(stream)
            };

        let svc_expected = service.clone();
        let reg = ctx.registry();
        let inner = ServiceProcess::spawn_inner(
            reg,
            spawner,
            &open_session_cb,
            || {
                let sid = cap_sid_abort.load(Ordering::Acquire);
                if sid != 0 {
                    ctx_abort.abort_job_session(sid);
                }
            },
            service,
            "job",
            "shiraz.job_worker",
            None,
            false,
            Some(std::process::id()),
            lifetime_fd,
            || {
                let current = reg.authorize_job(svc_uid, &svc_sha, &svc_comp)?;
                let expected = crate::jobs::build_job_service_summary(
                    &current.package,
                    current.uid,
                    &current.apk_sha256,
                    &current.service,
                );
                if expected != svc_expected {
                    return Err(BrokerError::Permission(
                        "Job identity changed before launch".to_owned(),
                    ));
                }
                Ok(())
            },
        )?;

        let session_id = captured_sid.load(Ordering::Acquire);
        let (done_tx, done_rx) = watch::channel(false);
        let (def_tx, definition_sent_rx) = watch::channel(false);

        let proc_arc = Arc::new(Self {
            inner,
            definition,
            definition_json: definition_val.clone(),
            timeout_secs,
            deadline_expired,
            work_claim,
            session_id,
            done_rx,
            definition_sent_rx,
            cancelled: AtomicBool::new(false),
            terminal_cleanup_complete: AtomicBool::new(false),
            error: std::sync::Mutex::new(None),
            retry: std::sync::Mutex::new(None),
            stop_reason: AtomicI32::new(0),
            stop_lock: AsyncMutex::new(()),
            stop_requested: AtomicBool::new(false),
        });

        let this = Arc::clone(&proc_arc);
        let rt_handle = ctx.runtime_handle().clone();
        rt_handle.spawn(async move {
            this.reap_async(ctx, def_tx, done_tx).await;
        });

        Ok(proc_arc)
    }

    pub fn terminal_cleanup_complete(&self) -> bool {
        self.terminal_cleanup_complete.load(Ordering::Acquire)
    }

    pub fn stop_reason(&self) -> i32 {
        self.stop_reason.load(Ordering::Acquire)
    }

    async fn reap_async(
        &self,
        ctx: Arc<dyn BrokerJobContext>,
        def_tx: watch::Sender<bool>,
        done_tx: watch::Sender<bool>,
    ) {
        let deadline = Instant::now() + Duration::from_secs(self.timeout_secs);
        let run_res: Result<(bool, i32)> = async {
            // Only the child owns control; keeping a parent copy hides EOF.
            drop(self.inner.take_control());

            let ep = self.inner.dup_endpoint()?;
            let tokio_ep = into_tokio_stream(ep)?;

            let launch = json!({
                "version": 1,
                "definition": &self.definition_json,
                "deadline_expired": self.deadline_expired,
            });
            write_packet_async(&tokio_ep, &launch, &[]).await?;
            let _ = def_tx.send(true);

            let final_pkt = loop {
                let rem = deadline
                    .saturating_duration_since(Instant::now())
                    .max(Duration::from_millis(1));
                let (pkt, _) = read_packet_async(&tokio_ep, Some(rem), 0).await?;
                let is_op = pkt.as_object().is_some_and(|m| m.contains_key("op"));
                if !is_op {
                    break pkt;
                }
                let reg = ctx.registry().clone();
                let claim = self.work_claim.clone();
                let resp = tokio::task::spawn_blocking(move || {
                    handle_job_work(&reg, claim.as_ref(), &pkt)
                })
                .await
                .map_err(|e| BrokerError::Runtime(e.to_string()))??;
                write_packet_async(&tokio_ep, &resp, &[]).await?;
            };

            let obj = final_pkt.as_object().ok_or_else(|| {
                BrokerError::InvalidArgument("Invalid job completion packet".to_owned())
            })?;
            let keys: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
            if keys != BTreeSet::from(["ok", "retry", "stop_reason"])
                || obj["ok"].as_bool() != Some(true)
                || !obj["retry"].is_boolean()
                || obj["stop_reason"].is_boolean()
                || obj["stop_reason"].is_f64()
            {
                return Err(BrokerError::InvalidArgument(
                    "Invalid job completion packet".to_owned(),
                ));
            }
            let retry_val = obj["retry"].as_bool().unwrap_or(true);
            let reason_i64 = obj["stop_reason"].as_i64().ok_or_else(|| {
                BrokerError::InvalidArgument("Invalid job completion packet".to_owned())
            })?;
            if !matches!(reason_i64, 0 | 9 | 14) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid job completion packet".to_owned(),
                ));
            }

            drop(tokio_ep);
            let rem = deadline
                .saturating_duration_since(Instant::now())
                .max(Duration::from_millis(1));
            let inner = Arc::clone(&self.inner);
            let status = tokio::task::spawn_blocking(move || inner.wait_child_timeout(rem))
                .await
                .map_err(|e| BrokerError::Runtime(e.to_string()))??;
            if status != Some(0) {
                return Err(BrokerError::Runtime(
                    "Job worker failed after completion packet".to_owned(),
                ));
            }
            Ok((retry_val, reason_i64 as i32))
        }
        .await;

        match run_res {
            Ok((retry_val, reason)) => {
                if let Ok(mut g) = self.retry.lock() {
                    *g = Some(retry_val);
                }
                self.stop_reason.store(reason, Ordering::Release);
            }
            Err(err) => {
                if let Ok(mut g) = self.error.lock() {
                    *g = Some(err.to_string());
                }
            }
        }

        // Terminal cleanup: close process + drain broker session (12s).
        let mut drained = false;
        let close_res = self.inner.close_arc().await;
        let drain_res = self.drain_session(&*ctx).await;
        match (close_res, drain_res) {
            (Ok(()), Ok(())) => {
                drained = true;
                self.terminal_cleanup_complete
                    .store(true, Ordering::Release);
            }
            (Err(e), _) | (_, Err(e)) => {
                if let Ok(mut g) = self.error.lock() {
                    *g = Some(e.to_string());
                }
            }
        }
        if drained && self.inner.meta.lock().is_ok_and(|m| m.cleanup_complete) {
            ctx.remove_process(self.inner.id);
        }
        let _ = done_tx.send(true);
    }

    async fn drain_session(&self, ctx: &dyn BrokerJobContext) -> Result<()> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
        let ready = ctx.ready_notify();
        loop {
            let notified = ready.notified();
            if !ctx.is_session_alive(self.session_id) {
                return Ok(());
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return Err(BrokerError::Runtime(
                    "Job broker session cleanup incomplete".to_owned(),
                ));
            }
            let _ = tokio::time::timeout_at(deadline, notified).await;
        }
    }

    pub async fn stop_for_constraints(&self) {
        self.request_stop(9).await;
    }

    pub async fn stop_for_foreground(&self) {
        self.request_stop(14).await;
    }

    async fn request_stop(&self, reason: i32) {
        {
            let _guard = self.stop_lock.lock().await;
            if self.stop_requested.load(Ordering::Acquire) || *self.done_rx.borrow() {
                return;
            }
            self.stop_requested.store(true, Ordering::Release);
        }

        let stop_attempt: Result<()> = async {
            let mut def_rx = self.definition_sent_rx.clone();
            tokio::time::timeout(Duration::from_secs(5), def_rx.wait_for(|&v| v))
                .await
                .map_err(|_| {
                    BrokerError::Deadline("Job definition delivery incomplete".to_owned())
                })?
                .map_err(|_| BrokerError::Runtime("Job definition watch closed".to_owned()))?;

            let ep = self.inner.dup_endpoint()?;
            tokio::task::spawn_blocking(move || {
                write_packet_sync(&ep, &json!({"stop_reason": reason}), &[])
            })
            .await
            .map_err(|e| BrokerError::Runtime(e.to_string()))??;

            let mut done_rx = self.done_rx.clone();
            if tokio::time::timeout(Duration::from_secs(5), done_rx.wait_for(|&v| v))
                .await
                .is_ok()
            {
                return Ok(());
            }
            Err(BrokerError::Deadline("Job stop grace expired".to_owned()))
        }
        .await;

        if stop_attempt.is_err() {
            let _ = self.close().await;
        }
    }

    pub async fn close(&self) -> Result<()> {
        self.cancelled.store(true, Ordering::Release);
        if let Ok(ep) = self.inner.dup_endpoint() {
            shutdown_fd(ep.as_fd());
        }
        self.inner.close_arc().await
    }

    pub async fn wait(&self, timeout: Option<Duration>) -> Result<bool> {
        let mut rx = self.done_rx.clone();
        match timeout {
            Some(dur) => {
                tokio::time::timeout(dur, rx.wait_for(|&v| v))
                    .await
                    .map_err(|_| BrokerError::Deadline("Job worker is still running".to_owned()))?
                    .map_err(|_| BrokerError::Runtime("Job worker channel closed".to_owned()))?;
            }
            None => {
                rx.wait_for(|&v| v)
                    .await
                    .map_err(|_| BrokerError::Runtime("Job worker channel closed".to_owned()))?;
            }
        }
        if let Ok(guard) = self.error.lock()
            && let Some(ref msg) = *guard
        {
            return Err(BrokerError::Runtime(format!(
                "Job execution failed; inspect worker evidence: {msg}"
            )));
        }
        if self.cancelled.load(Ordering::Acquire) {
            return Err(BrokerError::Runtime("Job worker was cancelled".to_owned()));
        }
        self.retry
            .lock()
            .ok()
            .and_then(|g| *g)
            .ok_or_else(|| BrokerError::Runtime("Job retry outcome missing".to_owned()))
    }
}

/// Broker-owned due-job finalizer (`job_dispatch.py:18-118`).
pub struct JobDispatch {
    pub id: u64,
    pub claim: JobClaim,
    pub worker: Arc<JobProcess>,
    pub package: String,
    pub deadline_expired: AtomicBool,
    lifetime: std::sync::Mutex<Option<JobLifetime>>,
    completion_lock: AsyncMutex<()>,
    constraint_stopped: AtomicBool,
    foreground_stopped: AtomicBool,
    done_rx: watch::Receiver<bool>,
    result: std::sync::Mutex<Option<JobDispatchResult>>,
    error: std::sync::Mutex<Option<String>>,
}

impl JobDispatch {
    pub fn start_supervisor(
        ctx: Arc<dyn BrokerJobContext>,
        claim: JobClaim,
        worker: Arc<JobProcess>,
        lifetime: Option<JobLifetime>,
        package: String,
        deadline_expired: bool,
    ) -> Arc<Self> {
        let id = NEXT_DISPATCH_ID.fetch_add(1, Ordering::Relaxed);
        let (done_tx, done_rx) = watch::channel(false);
        let disp = Arc::new(Self {
            id,
            claim,
            worker,
            package,
            deadline_expired: AtomicBool::new(deadline_expired),
            lifetime: std::sync::Mutex::new(lifetime),
            completion_lock: AsyncMutex::new(()),
            constraint_stopped: AtomicBool::new(false),
            foreground_stopped: AtomicBool::new(false),
            done_rx,
            result: std::sync::Mutex::new(None),
            error: std::sync::Mutex::new(None),
        });

        let this = Arc::clone(&disp);
        let rt_handle = ctx.runtime_handle().clone();
        rt_handle.spawn(async move {
            this.finalize_async(ctx, done_tx).await;
        });
        disp
    }

    async fn finalize_async(&self, ctx: Arc<dyn BrokerJobContext>, done_tx: watch::Sender<bool>) {
        let res: Result<()> = async {
            let (mut retry, failure) = match self.worker.wait(None).await {
                Ok(r) => (r, None),
                Err(e) => (true, Some(e)),
            };
            if !self.worker.terminal_cleanup_complete() {
                return Err(BrokerError::Runtime(format!(
                    "Job cleanup is incomplete; reservation retained{}",
                    failure
                        .as_ref()
                        .map(|e| format!(": {e}"))
                        .unwrap_or_default()
                )));
            }
            let _guard = self.completion_lock.lock().await;
            let stop_reason = self.worker.stop_reason();
            retry = retry
                || (self.constraint_stopped.load(Ordering::Acquire) && stop_reason != 9)
                || (self.foreground_stopped.load(Ordering::Acquire) && stop_reason == 14);

            let reg = ctx.registry().clone();
            let uid = self.claim.owner_uid;
            let job_id = self.claim.id;
            let token = self.claim.token.clone();
            let applied = tokio::task::spawn_blocking(move || {
                JobStore::new(&reg).complete_claim(uid, job_id, &token, retry)
            })
            .await
            .map_err(|e| BrokerError::Runtime(e.to_string()))??;

            if let Ok(mut g) = self.result.lock() {
                *g = Some(JobDispatchResult { applied, retry });
            }
            if let Some(fail) = failure {
                return Err(BrokerError::Runtime(format!(
                    "Job execution failed; terminal claim transition recorded: {fail}"
                )));
            }
            Ok(())
        }
        .await;

        if let Err(err) = res
            && let Ok(mut g) = self.error.lock()
        {
            *g = Some(err.to_string());
        }

        if self.result.lock().is_ok_and(|g| g.is_some()) {
            if let Ok(mut lt) = self.lifetime.lock()
                && let Some(mut l) = lt.take()
            {
                l.close();
            }
            ctx.remove_job_dispatch(self.id);
        }
        let _ = done_tx.send(true);
    }

    pub fn is_done(&self) -> bool {
        *self.done_rx.borrow()
    }

    pub async fn stop_for_constraints(&self) {
        {
            let _guard = self.completion_lock.lock().await;
            if self.result.lock().is_ok_and(|g| g.is_some()) || *self.done_rx.borrow() {
                return;
            }
            self.constraint_stopped.store(true, Ordering::Release);
        }
        self.worker.stop_for_constraints().await;
    }

    pub async fn stop_for_foreground(&self) {
        {
            let _guard = self.completion_lock.lock().await;
            if self.result.lock().is_ok_and(|g| g.is_some()) || *self.done_rx.borrow() {
                return;
            }
            self.foreground_stopped.store(true, Ordering::Release);
        }
        self.worker.stop_for_foreground().await;
    }

    pub async fn wait(&self, timeout: Option<Duration>) -> Result<JobDispatchResult> {
        let mut rx = self.done_rx.clone();
        match timeout {
            Some(dur) => {
                tokio::time::timeout(dur, rx.wait_for(|&v| v))
                    .await
                    .map_err(|_| {
                        BrokerError::Deadline("Job completion is still pending".to_owned())
                    })?
                    .map_err(|_| {
                        BrokerError::Runtime("Job completion channel closed".to_owned())
                    })?;
            }
            None => {
                rx.wait_for(|&v| v).await.map_err(|_| {
                    BrokerError::Runtime("Job completion channel closed".to_owned())
                })?;
            }
        }
        if let Ok(guard) = self.error.lock()
            && let Some(ref msg) = *guard
        {
            return Err(BrokerError::Runtime(msg.clone()));
        }
        self.result
            .lock()
            .ok()
            .and_then(|g| *g)
            .ok_or_else(|| BrokerError::Runtime("Job completion result missing".to_owned()))
    }

    pub async fn drain(&self, timeout: Duration) -> Result<()> {
        let mut rx = self.done_rx.clone();
        tokio::time::timeout(timeout, rx.wait_for(|&v| v))
            .await
            .map_err(|_| {
                BrokerError::Deadline("Job completion supervisor did not stop".to_owned())
            })?
            .map_err(|_| BrokerError::Runtime("Job completion channel closed".to_owned()))?;
        if self.result.lock().is_ok_and(|g| g.is_none()) {
            let msg = self
                .error
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .unwrap_or_default();
            return Err(BrokerError::Runtime(format!(
                "Job completion failed; reservation retained: {msg}"
            )));
        }
        Ok(())
    }
}
