// SPDX-License-Identifier: GPL-3.0-only
//! Broker-owned bounded sync queue consumer (`sync_scheduler.py`).

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use shiraz_registry::PackageRegistry;
use tokio::sync::{Mutex, Notify};
use tokio::task::JoinHandle;

use crate::error::{BrokerError, Result};
use crate::sync::SyncRequests;
use crate::sync::dispatch::SyncDispatchOutcome;

pub const MAX_SYNC_FAILURES: usize = 64;

pub type DispatchSyncFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Option<SyncDispatchOutcome>>> + Send + 'a>>;

/// Callbacks connecting `SyncScheduler` to `ServiceBroker`.
pub trait SyncSchedulerHost: Send + Sync {
    fn registry(&self) -> &PackageRegistry;
    fn is_closed(&self) -> bool;
    fn dispatch_sync_request<'a>(&'a self, request_id: &'a str) -> DispatchSyncFuture<'a>;
}

/// Periodic 1s sync scheduler (`sync_scheduler.py`).
pub struct SyncScheduler {
    host: Arc<dyn SyncSchedulerHost>,
    stop_flag: Arc<AtomicBool>,
    stop_notify: Arc<Notify>,
    failures: std::sync::Mutex<VecDeque<String>>,
    cursor: Mutex<usize>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl SyncScheduler {
    pub fn new(host: Arc<dyn SyncSchedulerHost>) -> Arc<Self> {
        Arc::new(Self {
            host,
            stop_flag: Arc::new(AtomicBool::new(false)),
            stop_notify: Arc::new(Notify::new()),
            failures: std::sync::Mutex::new(VecDeque::with_capacity(MAX_SYNC_FAILURES)),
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

    pub fn failures(&self) -> Vec<String> {
        self.failures
            .lock()
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default()
    }

    fn record_failure(&self, err: &BrokerError) {
        // Store only error classification/type name, never account names, extras, or tokens.
        if let Ok(mut q) = self.failures.lock() {
            if q.len() >= MAX_SYNC_FAILURES {
                q.pop_front();
            }
            q.push_back(err.error_kind().to_owned());
        }
    }

    pub async fn tick(&self) {
        if self.is_stopped() || self.host.is_closed() {
            return;
        }
        let reg = self.host.registry().clone();
        let rows =
            match tokio::task::spawn_blocking(move || SyncRequests::new(&reg).pending()).await {
                Ok(Ok(r)) => r,
                Ok(Err(e)) => {
                    self.record_failure(&e);
                    return;
                }
                Err(e) => {
                    self.record_failure(&BrokerError::Runtime(e.to_string()));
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
            let idx = (start + offset) % rows.len();
            *cursor = (idx + 1) % rows.len();
            let req_id = &rows[idx].request_id;
            match self.host.dispatch_sync_request(req_id).await {
                Ok(Some(_)) => return, // One operation per turn.
                Ok(None) => continue,
                Err(e) => {
                    self.record_failure(&e);
                    return;
                }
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
                "Sync scheduler did not stop after worker cleanup".to_owned(),
            ));
        }
        Ok(())
    }
}
