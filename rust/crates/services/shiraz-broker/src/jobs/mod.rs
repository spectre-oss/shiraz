// SPDX-License-Identifier: GPL-3.0-only
//! Shared jobs subsystem (`job_requests.py`, `job_work_wire.py`, `foreground_admission.py`).

pub mod constraints;
pub mod recovery;
pub mod scheduler;
pub mod store;
pub mod worker;

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{Value, json};
use shiraz_registry::PackageRegistry;
use shiraz_wire::base64;
use shiraz_wire::job_work::{JobWorkReply, JobWorkRequest};

use crate::error::{BrokerError, Result};
use crate::jobs::store::{JobClaim, JobStore, WORK_MAX_PAYLOAD};
use crate::jobs::worker::JobDispatch;

/// Private job-worker work-queue handler (`job_work_wire.py`).
pub fn handle_job_work(
    registry: &PackageRegistry,
    claim: Option<&JobClaim>,
    request: &Value,
) -> Result<Value> {
    let encoded = serde_json::to_vec(request)?;
    let parsed = JobWorkRequest::decode_json(&encoded)
        .map_err(|e| BrokerError::InvalidArgument(e.to_string()))?;
    let Some(claim) = claim else {
        return Err(BrokerError::Permission(
            "Job work requires a host-owned claim".to_owned(),
        ));
    };
    let store = JobStore::new(registry);
    let uid = claim.owner_uid;
    let job_id = claim.id;
    let token = &claim.token;

    let reply = match parsed {
        JobWorkRequest::WorkComplete { id } => {
            let completed = store.work_complete(uid, job_id, token, id)?;
            let drained = completed && store.work_seal_drained(uid, job_id, token)?;
            JobWorkReply::Complete { completed, drained }
        }
        JobWorkRequest::WorkDequeue => {
            if let Some(item) = store.work_dequeue(uid, job_id, token)? {
                JobWorkReply::Dequeue {
                    item: Some(item),
                    drained: false,
                }
            } else {
                let drained = store.work_seal_drained(uid, job_id, token)?;
                JobWorkReply::Dequeue {
                    item: None,
                    drained,
                }
            }
        }
    };
    let reply_bytes = reply
        .encode_json()
        .map_err(|e| BrokerError::InvalidArgument(e.to_string()))?;
    Ok(serde_json::from_slice(&reply_bytes)?)
}

/// Validates and decodes a guest job work payload (`job_requests.py:38-43`).
pub fn decode_job_work_payload(val: &Value) -> Result<Vec<u8>> {
    let encoded = val
        .as_str()
        .ok_or_else(|| BrokerError::InvalidArgument("Invalid job work payload".to_owned()))?;
    if encoded.len() > 43_692 {
        return Err(BrokerError::InvalidArgument(
            "Invalid job work payload".to_owned(),
        ));
    }
    base64::decode_bounded(encoded, WORK_MAX_PAYLOAD)
        .map_err(|_| BrokerError::InvalidArgument("Invalid job work payload".to_owned()))
}

/// Validates a job request op and field set (`job_requests.py:19-32`).
pub fn parse_job_request_fields(request: &Value) -> Result<(&str, Option<i32>)> {
    let obj = request
        .as_object()
        .ok_or_else(|| BrokerError::InvalidArgument("Invalid persisted job request".to_owned()))?;
    let op = obj
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| BrokerError::InvalidArgument("Invalid persisted job request".to_owned()))?;
    let expected: BTreeSet<&str> = match op {
        "schedule_job" => BTreeSet::from(["op", "definition"]),
        "enqueue_job" => BTreeSet::from(["op", "definition", "payload"]),
        "list_job_ids" | "cancel_all_jobs" => BTreeSet::from(["op"]),
        "cancel_job" | "get_job" => BTreeSet::from(["op", "id"]),
        _ => {
            return Err(BrokerError::InvalidArgument(
                "Invalid persisted job request".to_owned(),
            ));
        }
    };
    let actual: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
    if actual != expected {
        return Err(BrokerError::InvalidArgument(
            "Invalid persisted job request".to_owned(),
        ));
    }
    let job_id = if let Some(id_val) = obj.get("id") {
        if id_val.is_boolean() || id_val.is_f64() {
            return Err(BrokerError::InvalidArgument(
                "Invalid job integer".to_owned(),
            ));
        }
        let n = id_val
            .as_i64()
            .and_then(|v| i32::try_from(v).ok())
            .ok_or_else(|| BrokerError::InvalidArgument("Invalid job integer".to_owned()))?;
        Some(n)
    } else {
        None
    };
    Ok((op, job_id))
}

/// Observes `persisted_job_claims` after job mutation/teardown to compute `cleanup_pending`
/// (`job_requests.py:92-109`).
pub fn observe_cleanup_pending(
    registry: &PackageRegistry,
    uid: i64,
    op: &str,
    job_id: Option<i32>,
    new_revision: Option<&str>,
    canceled_claims: &BTreeSet<String>,
) -> bool {
    let res = registry.with_tx(|tx| {
        if op == "cancel_all_jobs" {
            let mut stmt =
                tx.prepare("SELECT token FROM persisted_job_claims WHERE owner_uid=?")?;
            let mut rows = stmt.query([uid])?;
            while let Some(row) = rows.next()? {
                let tok: String = row.get(0)?;
                if canceled_claims.contains(&tok) {
                    return Ok(true);
                }
            }
            Ok(false)
        } else {
            let Some(jid) = job_id else {
                return Ok(false);
            };
            let claim_rev: Option<String> = tx
                .query_row(
                    "SELECT revision FROM persisted_job_claims WHERE owner_uid=? AND job_id=?",
                    rusqlite::params![uid, i64::from(jid)],
                    |r| r.get(0),
                )
                .ok();
            Ok(claim_rev.is_some_and(|r| Some(r.as_str()) != new_revision))
        }
    });
    res.unwrap_or(true)
}

/// Computes `cleanup_pending` reply helper for `schedule_job`/`enqueue_job`/`cancel_*`.
pub async fn finalize_obsolete_dispatches(
    registry: &PackageRegistry,
    uid: i64,
    op: &str,
    job_id: Option<i32>,
    new_revision: Option<&str>,
    canceled_claims: &BTreeSet<String>,
    obsolete: Vec<Arc<JobDispatch>>,
) -> bool {
    let mut cleanup_pending = false;
    for run in obsolete {
        if run.worker.close().await.is_err() {
            cleanup_pending = true;
        }
        if !run.worker.terminal_cleanup_complete() {
            cleanup_pending = true;
        }
    }
    let reg = registry.clone();
    let rev_owned = new_revision.map(str::to_owned);
    let claims_owned = canceled_claims.clone();
    let op_owned = op.to_owned();
    let db_pending = tokio::task::spawn_blocking(move || {
        observe_cleanup_pending(
            &reg,
            uid,
            &op_owned,
            job_id,
            rev_owned.as_deref(),
            &claims_owned,
        )
    })
    .await
    .unwrap_or(true);
    cleanup_pending || db_pending
}

pub fn build_job_service_summary(package: &str, uid: u32, sha256: &str, service: &Value) -> Value {
    let comp = service.get("name").and_then(Value::as_str).unwrap_or("");
    let proc_name = crate::services::resolve_service_process_name(package, comp, service);
    json!({
        "package": package,
        "uid": uid,
        "apk_sha256": sha256,
        "component": comp,
        "process": proc_name,
    })
}

/// Foreground admission preemption (`foreground_admission.py`).
pub mod foreground_admission {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use crate::error::Result;
    use crate::jobs::worker::JobDispatch;

    /// Preempts running `JobDispatch` instances matching `(package, sha256, process)`
    /// (`stop_reason = 14`) and drains them outside the broker lock.
    pub async fn preempt_and_drain(
        running: Vec<Arc<JobDispatch>>,
        timeout: Duration,
    ) -> Result<()> {
        let deadline = Instant::now() + timeout;
        for dispatch in running {
            dispatch.stop_for_foreground().await;
            let rem = deadline.saturating_duration_since(Instant::now());
            dispatch.drain(rem).await?;
        }
        Ok(())
    }
}
