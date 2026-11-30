// SPDX-License-Identifier: GPL-3.0-only
//! Broker-lifetime `JobScheduler` (`job_scheduler.py`).

use std::collections::VecDeque;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use shiraz_registry::PackageRegistry;
use tokio::sync::{Mutex, Notify};
use tokio::task::JoinHandle;

use crate::error::{BrokerError, Result};
use crate::jobs::constraints::{deadline_expired, elapsed_ms, satisfied};
use crate::jobs::recovery::{LockCollector, recover_claim, recovery_candidates};
use crate::jobs::store::{GLOBAL_LIMIT, JobStore};
use crate::jobs::worker::JobDispatch;

pub const MAX_FAILURES: usize = 64;
pub const MAX_ACTIVE_DISPATCHES: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulerFailure {
    pub package: Option<String>,
    pub id: Option<i32>,
    pub error: String,
    pub message: String,
}

pub type DispatchJobFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Option<Arc<JobDispatch>>>> + Send + 'a>>;

/// Callbacks connecting `JobScheduler` to `ServiceBroker` without circular dependencies.
pub trait JobSchedulerHost: Send + Sync {
    fn registry(&self) -> &PackageRegistry;
    fn data_apps_root(&self) -> &PathBuf;
    fn is_closed(&self) -> bool;
    fn is_quiesced(&self, package: &str) -> bool;
    fn active_dispatches(&self) -> Vec<Arc<JobDispatch>>;
    fn active_dispatch_count(&self) -> usize;
    fn dispatch_persisted_job<'a>(
        &'a self,
        package: &'a str,
        owner_uid: i64,
        apk_sha256: &'a str,
        job_id: i32,
        revision: &'a str,
    ) -> DispatchJobFuture<'a>;
}

/// Periodic 1s job scheduler (`job_scheduler.py`).
pub struct JobScheduler {
    host: Arc<dyn JobSchedulerHost>,
    stop_flag: Arc<AtomicBool>,
    stop_notify: Arc<Notify>,
    failures: std::sync::Mutex<VecDeque<SchedulerFailure>>,
    lock_collector: Mutex<LockCollector>,
    recovery_cursor: Mutex<usize>,
    cursor: Mutex<usize>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl JobScheduler {
    pub fn new(host: Arc<dyn JobSchedulerHost>) -> Arc<Self> {
        let collector = LockCollector::new(host.registry().clone());
        Arc::new(Self {
            host,
            stop_flag: Arc::new(AtomicBool::new(false)),
            stop_notify: Arc::new(Notify::new()),
            failures: std::sync::Mutex::new(VecDeque::with_capacity(MAX_FAILURES)),
            lock_collector: Mutex::new(collector),
            recovery_cursor: Mutex::new(0),
            cursor: Mutex::new(0),
            task: Mutex::new(None),
        })
    }

    pub async fn start(self: &Arc<Self>, handle: &tokio::runtime::Handle) {
        let mut guard = self.task.lock().await;
        if guard.is_some() {
            return;
        }
        let this = Arc::clone(self);
        *guard = Some(handle.spawn(async move {
            this.run_loop().await;
        }));
    }

    pub fn signal_stop(&self) {
        self.stop_flag.store(true, Ordering::Release);
        self.stop_notify.notify_waiters();
    }

    pub fn is_stopped(&self) -> bool {
        self.stop_flag.load(Ordering::Acquire)
    }

    pub fn failures(&self) -> Vec<SchedulerFailure> {
        self.failures
            .lock()
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default()
    }

    fn record_failure(&self, package: Option<String>, id: Option<i32>, err: &BrokerError) {
        let msg: String = err.to_string().chars().take(1024).collect();
        let entry = SchedulerFailure {
            package,
            id,
            error: err.error_kind().to_owned(),
            message: msg,
        };
        if let Ok(mut q) = self.failures.lock() {
            if q.len() >= MAX_FAILURES {
                q.pop_front();
            }
            q.push_back(entry);
        }
    }

    pub async fn reconcile_running(&self) {
        if self.host.is_closed() || self.is_stopped() {
            return;
        }
        let running = self.host.active_dispatches();
        for run in running {
            if self.is_stopped() {
                return;
            }
            if run.is_done() {
                continue;
            }
            let reg = self.host.registry().clone();
            let uid = run.claim.owner_uid;
            let job_id = run.claim.id;
            let token = run.claim.token.clone();
            let current_res = tokio::task::spawn_blocking(move || {
                JobStore::new(&reg).claim_is_current(uid, job_id, &token)
            })
            .await;

            match current_res {
                Ok(Ok(false)) => {
                    let _ = run.worker.close().await;
                }
                Ok(Ok(true)) => {
                    let check_res = (|| -> Result<bool> {
                        let now = elapsed_ms()?;
                        let prev = run.deadline_expired.load(Ordering::Acquire);
                        let expired = prev
                            || deadline_expired(
                                i64::from(run.claim.attempts),
                                run.claim.deadline_elapsed_ms,
                                now,
                            )?;
                        run.deadline_expired.store(expired, Ordering::Release);
                        Ok(satisfied(
                            &run.claim.definition,
                            self.host.data_apps_root(),
                            &run.package,
                            expired,
                        ))
                    })();
                    match check_res {
                        Ok(false) => {
                            run.stop_for_constraints().await;
                        }
                        Ok(true) => {}
                        Err(e) => {
                            self.record_failure(None, Some(job_id), &e);
                        }
                    }
                }
                Ok(Err(e)) => {
                    self.record_failure(None, Some(job_id), &e);
                }
                Err(e) => {
                    self.record_failure(None, Some(job_id), &BrokerError::Runtime(e.to_string()));
                }
            }
        }
    }

    pub async fn recover_abandoned(&self) {
        let reg = self.host.registry().clone();
        let rows = match tokio::task::spawn_blocking(move || recovery_candidates(&reg)).await {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                self.record_failure(None, None, &e);
                return;
            }
            Err(e) => {
                self.record_failure(None, None, &BrokerError::Runtime(e.to_string()));
                return;
            }
        };
        if rows.is_empty() {
            *self.recovery_cursor.lock().await = 0;
            return;
        }
        let mut cursor = self.recovery_cursor.lock().await;
        let start = *cursor % rows.len();
        let count = rows.len().min(64);
        for offset in 0..count {
            if self.is_stopped() || self.host.is_closed() {
                return;
            }
            let idx = (start + offset) % rows.len();
            *cursor = (idx + 1) % rows.len();
            let row = &rows[idx];
            let reg = self.host.registry().clone();
            let uid = row.owner_uid;
            let job_id = row.job_id;
            let token = row.token.clone();
            match tokio::task::spawn_blocking(move || recover_claim(&reg, uid, job_id, &token))
                .await
            {
                Ok(Ok(_)) => {}
                Ok(Err(e)) => self.record_failure(None, Some(job_id), &e),
                Err(e) => {
                    self.record_failure(None, Some(job_id), &BrokerError::Runtime(e.to_string()))
                }
            }
        }
    }

    pub async fn tick(&self) {
        self.reconcile_running().await;
        self.recover_abandoned().await;
        if !self.is_stopped() && !self.host.is_closed() {
            let mut collector = self.lock_collector.lock().await;
            if let Err(e) = collector.tick() {
                self.record_failure(None, None, &e);
            }
        }
        let reg = self.host.registry().clone();
        let rows = match tokio::task::spawn_blocking(move || {
            JobStore::new(&reg).due(GLOBAL_LIMIT as usize)
        })
        .await
        {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                self.record_failure(None, None, &e);
                return;
            }
            Err(e) => {
                self.record_failure(None, None, &BrokerError::Runtime(e.to_string()));
                return;
            }
        };
        if rows.is_empty() {
            *self.cursor.lock().await = 0;
            return;
        }

        let mut cursor = self.cursor.lock().await;
        let start = *cursor % rows.len();
        let count = rows.len().min(64);
        for offset in 0..count {
            if self.is_stopped() || self.host.is_closed() {
                return;
            }
            if self.host.active_dispatch_count() >= MAX_ACTIVE_DISPATCHES {
                return;
            }
            let idx = (start + offset) % rows.len();
            *cursor = (idx + 1) % rows.len();
            let row = &rows[idx];
            let Some(ref pkg) = row.package else {
                continue;
            };
            if self.host.is_quiesced(pkg) {
                continue;
            }
            if let Err(e) = self
                .host
                .dispatch_persisted_job(pkg, row.owner_uid, &row.apk_sha256, row.id, &row.revision)
                .await
            {
                self.record_failure(Some(pkg.clone()), Some(row.id), &e);
            }
        }
    }

    async fn run_loop(&self) {
        while !self.is_stopped() {
            self.tick().await;
            if self.is_stopped() {
                break;
            }
            tokio::select! {
                _ = self.stop_notify.notified() => break,
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        }
    }

    pub async fn close(&self) -> Result<()> {
        self.signal_stop();
        let task_opt = self.task.lock().await.take();
        if let Some(task) = task_opt
            && tokio::time::timeout(Duration::from_secs(15), task)
                .await
                .is_err()
        {
            return Err(BrokerError::Runtime(
                "Job scheduler did not stop".to_owned(),
            ));
        }
        self.lock_collector.lock().await.close();
        Ok(())
    }
}
