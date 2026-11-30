// SPDX-License-Identifier: GPL-3.0-only
//! Trusted host sync dispatch (`sync_dispatch.py`).

use std::collections::BTreeSet;
use std::future::Future;
use std::os::fd::AsFd;
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use shiraz_registry::PackageRegistry;

use crate::error::{BrokerError, Result};
use crate::ipc::{into_tokio_stream, read_packet_async, shutdown_fd};
use crate::services::ServiceProcess;
use crate::sync::{ClaimedSyncRequest, SyncRequests};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncStatus {
    Succeeded,
    Retry,
    Failed,
    Canceled,
}

impl SyncStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Succeeded => "succeeded",
            Self::Retry => "retry",
            Self::Failed => "failed",
            Self::Canceled => "canceled",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncDispatchOutcome {
    pub status: SyncStatus,
    pub delay_until: i64,
    pub applied: bool,
}

pub type AcquireWorkerFuture<'a> = Pin<
    Box<
        dyn Future<Output = Result<Option<(ClaimedSyncRequest, Arc<ServiceProcess>, String)>>>
            + Send
            + 'a,
    >,
>;
pub type ReleaseWorkerFuture<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// Callbacks connecting `sync::dispatch::run` to `ServiceBroker` without circular imports.
pub trait SyncDispatchHost: Send + Sync {
    fn registry(&self) -> &PackageRegistry;
    fn is_closed(&self) -> bool;
    fn acquire_sync_worker<'a>(&'a self, request_id: &'a str) -> AcquireWorkerFuture<'a>;
    fn release_sync_worker<'a>(
        &'a self,
        worker: &'a Arc<ServiceProcess>,
    ) -> ReleaseWorkerFuture<'a>;
}

/// Validates and maps the 9-field sync worker reply (`sync_dispatch.py:21-54`).
pub fn parse_outcome(reply: &Value) -> Result<(SyncStatus, i64)> {
    let obj = reply.as_object().ok_or_else(|| {
        BrokerError::InvalidArgument("Invalid or uncertain sync completion".to_owned())
    })?;
    let expected = BTreeSet::from([
        "ok",
        "canceled",
        "hard_error",
        "soft_error",
        "full_sync_requested",
        "more_records",
        "partial_sync_unavailable",
        "delay_until",
        "already_in_progress",
    ]);
    let actual: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
    if actual != expected || obj["ok"].as_bool() != Some(true) {
        return Err(BrokerError::InvalidArgument(
            "Invalid or uncertain sync completion".to_owned(),
        ));
    }
    for key in [
        "ok",
        "canceled",
        "hard_error",
        "soft_error",
        "full_sync_requested",
        "more_records",
        "partial_sync_unavailable",
        "already_in_progress",
    ] {
        if !obj[key].is_boolean() {
            return Err(BrokerError::InvalidArgument(
                "Invalid sync result flags".to_owned(),
            ));
        }
    }
    let delay_val = &obj["delay_until"];
    if delay_val.is_boolean() || delay_val.is_f64() {
        return Err(BrokerError::InvalidArgument(
            "Invalid sync delay".to_owned(),
        ));
    }
    let delay_until = delay_val
        .as_i64()
        .filter(|&n| n >= 0)
        .ok_or_else(|| BrokerError::InvalidArgument("Invalid sync delay".to_owned()))?;

    let status = if obj["canceled"].as_bool() == Some(true) {
        SyncStatus::Canceled
    } else if obj["hard_error"].as_bool() == Some(true) {
        SyncStatus::Failed
    } else if obj["soft_error"].as_bool() == Some(true)
        || obj["full_sync_requested"].as_bool() == Some(true)
        || obj["more_records"].as_bool() == Some(true)
        || obj["partial_sync_unavailable"].as_bool() == Some(true)
        || obj["already_in_progress"].as_bool() == Some(true)
    {
        SyncStatus::Retry
    } else {
        SyncStatus::Succeeded
    };
    Ok((status, delay_until))
}

fn claim_to_json(claim: &ClaimedSyncRequest) -> Value {
    json!({
        "request_id": claim.request.request_id,
        "claim_token": claim.claim_token,
        "adapter": claim.request.adapter,
        "account": {
            "name": claim.request.account.name,
            "type": claim.request.account.account_type,
        },
    })
}

/// Dispatches one queued sync request (`sync_dispatch.py:57-154`).
pub async fn run(
    host: &dyn SyncDispatchHost,
    request_id: &str,
    timeout: Duration,
) -> Result<Option<SyncDispatchOutcome>> {
    if timeout.is_zero() || timeout > Duration::from_secs(600) {
        return Err(BrokerError::InvalidArgument(
            "Invalid sync dispatch timeout".to_owned(),
        ));
    }
    let Some((claim, worker, adapter_sha)) = host.acquire_sync_worker(request_id).await? else {
        return Ok(None);
    };

    let wire_claim = match claim.to_wire_claim() {
        Ok(c) => c,
        Err(err) => {
            host.release_sync_worker(&worker).await;
            let retained = !worker.meta.lock().is_ok_and(|m| m.cleanup_complete);
            if !retained {
                let _ = SyncRequests::new(host.registry()).finish(
                    request_id,
                    &claim.claim_token,
                    false,
                    None,
                    0,
                    None,
                );
            }
            return Err(BrokerError::SyncDispatch {
                claim: claim_to_json(&claim),
                retained,
                source: Box::new(err),
            });
        }
    };

    let exec_res: Result<(SyncStatus, i64)> = async {
        let channel_std = worker.dispatch_sync(&wire_claim, &adapter_sha).await?;
        let channel = into_tokio_stream(channel_std)?;
        let deadline = Instant::now() + timeout;

        let reply = loop {
            let reg = host.registry().clone();
            let req_id_owned = request_id.to_owned();
            let still_pending = tokio::task::spawn_blocking(move || {
                SyncRequests::new(&reg)
                    .pending()
                    .map(|list| list.into_iter().any(|item| item.request_id == req_id_owned))
            })
            .await
            .map_err(|e| BrokerError::Runtime(e.to_string()))??;

            if host.is_closed() || !still_pending {
                shutdown_fd(channel.as_fd());
                return Err(BrokerError::Runtime(
                    "Sync operation invalidated during execution".to_owned(),
                ));
            }
            let now = Instant::now();
            if now >= deadline {
                shutdown_fd(channel.as_fd());
                return Err(BrokerError::Deadline("Sync completion deadline".to_owned()));
            }
            let rem = deadline - now;
            let step = rem.min(Duration::from_secs(1));
            match tokio::time::timeout(step, channel.readable()).await {
                Err(_) => continue,
                Ok(Err(e)) => {
                    shutdown_fd(channel.as_fd());
                    return Err(BrokerError::Io(e));
                }
                Ok(Ok(())) => {
                    let (pkt, _) = read_packet_async(&channel, Some(rem), 0).await?;
                    shutdown_fd(channel.as_fd());
                    break pkt;
                }
            }
        };

        parse_outcome(&reply)
    }
    .await;

    host.release_sync_worker(&worker).await;

    match exec_res {
        Err(err) => {
            let retained = !worker.meta.lock().is_ok_and(|m| m.cleanup_complete);
            if !retained {
                let _ = SyncRequests::new(host.registry()).finish(
                    request_id,
                    &claim.claim_token,
                    false,
                    None,
                    0,
                    None,
                );
            }
            Err(BrokerError::SyncDispatch {
                claim: claim_to_json(&claim),
                retained,
                source: Box::new(err),
            })
        }
        Ok((status, delay_until)) => {
            let reg = host.registry().clone();
            let req_id = request_id.to_owned();
            let tok = claim.claim_token.clone();
            let applied = tokio::task::spawn_blocking(move || {
                SyncRequests::new(&reg).finish(
                    &req_id,
                    &tok,
                    status == SyncStatus::Succeeded,
                    Some(status.as_str()),
                    delay_until,
                    None,
                )
            })
            .await
            .map_err(|e| BrokerError::Runtime(e.to_string()))??;
            Ok(Some(SyncDispatchOutcome {
                status,
                delay_until,
                applied,
            }))
        }
    }
}
