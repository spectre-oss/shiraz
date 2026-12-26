// SPDX-License-Identifier: GPL-3.0-only
//! Per-session async `1ZHS` request dispatcher for all 60 `ServiceBroker` JSON operations
//! (`service_broker.py:335-1875`).

use std::collections::{BTreeSet, HashMap};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};
use shiraz_registry::{LookupKey, ProviderAccess, SubjectSelector};
use shiraz_types::is_valid_java_name;
use shiraz_wire::job_definition::JobDefinition;
use shiraz_wire::json_strict;
use tokio::net::UnixStream as TokioUnixStream;
use tokio::time::Instant;

use crate::accounts::{ACCOUNT_WATCH_LIMIT, AccountStore, AccountWatch};
use crate::error::{BrokerError, Result};
use crate::ipc::{
    DEFAULT_MAX_FRAME, Identity, dup_std_stream, is_lower_hex, random_hex_16, read_frame_async,
    shutdown_fd, socketpair_cloexec, write_frame_async, write_payload_async,
};
use crate::jobs::build_job_service_summary;
use crate::jobs::store::JobStore;
use crate::pending_intent::{PendingIntentStore, decode_pending_intent_blob};
use crate::receivers::{
    LiveReceiverDelivery, ReceiverProcess, parse_intent_filter_query, validate_dynamic_registration,
};
use crate::server::{
    BrokerInner, BrokerWorker, MAX_ACTIVITY_CHANNELS_PER_SESSION, MAX_BACKGROUND_PROCESSES,
    MAX_LEASES_PER_SESSION, MAX_REFS_PER_SERVICE, PendingRestart, StartTicketEntry,
};
use crate::services::{RESTART_DELAYS, ServiceProcess, next_stop_token};
use crate::sync::SyncRequests;

struct SessionLocals {
    owned: HashMap<String, BrokerWorker>,
    authenticator_channels: HashMap<String, StdUnixStream>,
    activity_channels: HashMap<String, StdUnixStream>,
    account_watches: HashMap<String, (u64, Arc<AccountWatch>)>,
}

impl SessionLocals {
    fn new() -> Self {
        Self {
            owned: HashMap::new(),
            authenticator_channels: HashMap::new(),
            activity_channels: HashMap::new(),
            account_watches: HashMap::new(),
        }
    }

    fn revoke_activity(&mut self, token: &str) {
        if let Some(ch) = self.activity_channels.remove(token) {
            shutdown_fd(ch.as_fd());
        }
    }

    fn revoke_authenticator(&mut self, lease: &str) {
        if let Some(ch) = self.authenticator_channels.remove(lease) {
            shutdown_fd(ch.as_fd());
        }
    }
}

fn revoke_start_tickets(inner: &BrokerInner, session_id: u64, lease: Option<&str>) {
    if let Ok(mut guard) = inner.state.lock() {
        guard.start_tickets.retain(|_, entry| {
            !(entry.session_id == session_id && lease.is_none_or(|l| entry.lease == l))
        });
    }
}

fn strict_i64(val: &Value, msg: &str) -> Result<i64> {
    if val.is_boolean() || val.is_f64() {
        return Err(BrokerError::InvalidArgument(msg.to_owned()));
    }
    val.as_i64()
        .ok_or_else(|| BrokerError::InvalidArgument(msg.to_owned()))
}

fn keys_set(obj: &Map<String, Value>) -> BTreeSet<&str> {
    obj.keys().map(String::as_str).collect()
}

fn find_worker_service(inner: &BrokerInner, identity: &Identity) -> Option<Arc<ServiceProcess>> {
    let wid = identity.worker_id?;
    let guard = inner.state.lock().ok()?;
    match guard.processes.get(&wid) {
        Some(BrokerWorker::Service(svc)) => Some(Arc::clone(svc)),
        _ => None,
    }
}

/// Async session reactor loop (`service_broker.py:751-1875`).
pub async fn serve_session(
    inner: Arc<BrokerInner>,
    session_id: u64,
    server: TokioUnixStream,
    identity: Identity,
) {
    let mut locals = SessionLocals::new();

    loop {
        let request = match read_frame_async(&server, None).await {
            Ok(req) => req,
            Err(_) => break, // Transport error or EOF terminates session.
        };

        let op_name = request
            .as_object()
            .and_then(|o| o.get("op"))
            .and_then(Value::as_str)
            .map(str::to_owned);

        match dispatch_one(
            &inner,
            session_id,
            &server,
            &identity,
            &mut locals,
            &request,
        )
        .await
        {
            Ok(Some(DispatchOutcome::Single { reply, fd })) => {
                match json_strict::to_compact_json_bytes(&reply) {
                    Ok(bytes) if !bytes.is_empty() && bytes.len() <= DEFAULT_MAX_FRAME => {
                        let fds: Vec<BorrowedFd<'_>> = fd.iter().map(AsFd::as_fd).collect();
                        if write_payload_async(&server, &bytes, &fds, DEFAULT_MAX_FRAME)
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Ok(_) => {
                        drop(fd);
                        let err_reply = BrokerError::InvalidArgument(
                            "Broker reply size or descriptor count".to_owned(),
                        )
                        .to_reply_json(op_name.as_deref());
                        if write_frame_async(&server, &err_reply).await.is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        drop(fd);
                        let err_reply = BrokerError::InvalidArgument(err.to_string())
                            .to_reply_json(op_name.as_deref());
                        if write_frame_async(&server, &err_reply).await.is_err() {
                            break;
                        }
                    }
                }
            }
            Ok(Some(DispatchOutcome::Stream(replies))) => {
                let mut encoded_frames = Vec::with_capacity(replies.len());
                let mut frame_err: Option<BrokerError> = None;
                for reply in &replies {
                    match json_strict::to_compact_json_bytes(reply) {
                        Ok(bytes) if !bytes.is_empty() && bytes.len() <= DEFAULT_MAX_FRAME => {
                            encoded_frames.push(bytes);
                        }
                        Ok(_) => {
                            frame_err = Some(BrokerError::InvalidArgument(
                                "Broker reply size or descriptor count".to_owned(),
                            ));
                            break;
                        }
                        Err(err) => {
                            frame_err = Some(BrokerError::InvalidArgument(err.to_string()));
                            break;
                        }
                    }
                }
                if let Some(err) = frame_err {
                    let err_reply = err.to_reply_json(op_name.as_deref());
                    if write_frame_async(&server, &err_reply).await.is_err() {
                        break;
                    }
                } else {
                    let mut failed = false;
                    for bytes in &encoded_frames {
                        if write_payload_async(&server, bytes, &[], DEFAULT_MAX_FRAME)
                            .await
                            .is_err()
                        {
                            failed = true;
                            break;
                        }
                    }
                    if failed {
                        break;
                    }
                }
            }
            Ok(None) => {}
            Err(err) => {
                let reply = err.to_reply_json(op_name.as_deref());
                if write_frame_async(&server, &reply).await.is_err() {
                    break;
                }
            }
        }
    }

    // Session teardown (`finally` block of `ServiceBroker._serve`).
    revoke_start_tickets(&inner, session_id, None);
    inner.pending_intent_dispatch.revoke(session_id);

    let watches: Vec<(u64, Arc<AccountWatch>)> =
        locals.account_watches.drain().map(|(_, v)| v).collect();
    for (wid, watch) in watches {
        let _ = watch.close().await;
        if let Ok(mut guard) = inner.state.lock() {
            guard.account_watches.remove(&wid);
        }
    }

    let receiver_host = {
        let mut guard = inner.state.lock().ok();
        if let Some(ref mut g) = guard {
            g.dynamic_receivers.remove_session(session_id);
            g.receiver_hosts.remove(&session_id)
        } else {
            None
        }
    };
    if let Some(host) = receiver_host {
        shutdown_fd(host.as_fd());
        drop(host);
    }

    // Check if this session was the active service worker (`identity.worker`).
    let pending_restart = if let Some(wid) = identity.worker_id {
        let (pending, retire_worker) = {
            if let Ok(mut guard) = inner.state.lock() {
                let svc_opt = match guard.processes.get(&wid) {
                    Some(BrokerWorker::Service(s)) => Some(Arc::clone(s)),
                    _ => None,
                };
                if let Some(svc) = svc_opt {
                    let pending = BrokerInner::queue_service_restart(&mut guard, &svc, &identity);
                    let retire = if let Ok(mut meta) = svc.meta.lock() {
                        meta.started = false;
                        meta.references == 0
                            && guard.targets.get(&svc.key).is_some_and(|t| t.id == svc.id)
                    } else {
                        false
                    };
                    if retire || pending.is_some() {
                        guard.targets.remove(&svc.key);
                    }
                    if retire {
                        guard.processes.remove(&svc.id);
                    }
                    (pending, if retire { Some(svc) } else { None })
                } else {
                    (None, None)
                }
            } else {
                (None, None)
            }
        };

        if let Some(svc) = retire_worker {
            let _ = svc.close_arc().await;
        }
        pending
    } else {
        None
    };

    let act_keys: Vec<String> = locals.activity_channels.keys().cloned().collect();
    for k in act_keys {
        locals.revoke_activity(&k);
    }
    let auth_keys: Vec<String> = locals.authenticator_channels.keys().cloned().collect();
    for k in auth_keys {
        locals.revoke_authenticator(&k);
    }
    let owned_workers: Vec<BrokerWorker> = locals.owned.drain().map(|(_, v)| v).collect();
    for worker in owned_workers {
        inner.release_worker(&worker).await;
    }

    shutdown_fd(server.as_fd());
    drop(server);

    if let Ok(mut guard) = inner.state.lock() {
        guard.sessions.remove(&session_id);
        if let Some(ref pname) = identity.process_name {
            let pkey = (
                identity.package.clone(),
                identity.sha256.clone(),
                pname.clone(),
            );
            if guard.live_processes.get(&pkey).copied() == Some(session_id) {
                guard.live_processes.remove(&pkey);
            }
        }
        if let Some(pending) = pending_restart {
            let still_pending = !guard.closed
                && guard
                    .service_restarts
                    .get(&pending.old_worker.key)
                    .is_some_and(|p| p.restart_id == pending.restart_id);
            if still_pending {
                inner.spawn_restart_task_locked(&mut guard, pending);
            }
        }
        inner.ready.notify_waiters();
    }
}

enum DispatchOutcome {
    Single { reply: Value, fd: Option<OwnedFd> },
    Stream(Vec<Value>),
}

fn ok_reply(reply: Value) -> Result<Option<DispatchOutcome>> {
    Ok(Some(DispatchOutcome::Single { reply, fd: None }))
}

fn ok_fd(reply: Value, fd: OwnedFd) -> Result<Option<DispatchOutcome>> {
    Ok(Some(DispatchOutcome::Single {
        reply,
        fd: Some(fd),
    }))
}

async fn dispatch_one(
    inner: &Arc<BrokerInner>,
    session_id: u64,
    server: &TokioUnixStream,
    identity: &Identity,
    locals: &mut SessionLocals,
    request: &Value,
) -> Result<Option<DispatchOutcome>> {
    let obj = request
        .as_object()
        .ok_or_else(|| BrokerError::InvalidArgument("Invalid broker request fields".to_owned()))?;
    let op = obj
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| BrokerError::InvalidArgument("Unsupported broker operation".to_owned()))?;
    let keys = keys_set(obj);

    match op {
        "terminate_process" => {
            if keys != BTreeSet::from(["op", "pid"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid process termination request".to_owned(),
                ));
            }
            let pid = strict_i64(&obj["pid"], "Invalid process termination request")?;
            if !(1..=0x7FFF_FFFF).contains(&pid) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid process termination request".to_owned(),
                ));
            }
            let terminator = {
                let guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                let live_ok = identity.process_name.as_ref().is_some_and(|pn| {
                    guard.live_processes.get(&(
                        identity.package.clone(),
                        identity.sha256.clone(),
                        pn.clone(),
                    )) == Some(&session_id)
                });
                if guard.closed
                    || guard.quiesced.contains(&identity.package)
                    || inner.process_terminator.is_none()
                    || !live_ok
                {
                    return Err(BrokerError::Permission(
                        "Process caller unavailable".to_owned(),
                    ));
                }
                inner.process_terminator.as_ref().map(Arc::clone)
            };
            if let Some(term) = terminator {
                term(identity, pid as i32)?;
            }
            ok_reply(json!({"ok": true}))
        }

        "register_dynamic_receiver" => {
            let reg = validate_dynamic_registration(request)?;
            let token = {
                let mut guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                let live_ok = identity.process_name.as_ref().is_some_and(|pn| {
                    guard.live_processes.get(&(
                        identity.package.clone(),
                        identity.sha256.clone(),
                        pn.clone(),
                    )) == Some(&session_id)
                });
                if guard.closed || guard.quiesced.contains(&identity.package) || !live_ok {
                    return Err(BrokerError::Permission(
                        "Dynamic receiver requires a live host-assigned process".to_owned(),
                    ));
                }
                inner.registry.authenticate_process(
                    &identity.package,
                    identity.uid,
                    &identity.sha256,
                )?;
                guard.dynamic_receivers.register(session_id, reg)?
            };
            ok_reply(json!({"ok": true, "registration": token}))
        }

        "unregister_dynamic_receiver" => {
            if keys != BTreeSet::from(["op", "receiver"]) || !obj["receiver"].is_string() {
                return Err(BrokerError::InvalidArgument(
                    "Invalid dynamic receiver removal fields".to_owned(),
                ));
            }
            let receiver_id = obj["receiver"].as_str().unwrap_or("");
            let mut guard = inner
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            guard
                .dynamic_receivers
                .unregister(session_id, receiver_id)?;
            inner.ready.notify_waiters();
            ok_reply(json!({"ok": true}))
        }

        "query_dynamic_receivers" => {
            let receivers = query_dynamic_receivers(inner, session_id, identity, obj)?;
            ok_reply(json!({"ok": true, "receivers": receivers}))
        }

        "resolve_dynamic_receiver" => {
            let receiver = resolve_dynamic_receiver(inner, session_id, identity, obj)?;
            ok_reply(json!({"ok": true, "receiver": receiver}))
        }

        "open_dynamic_receiver" => {
            if locals.owned.len() >= MAX_LEASES_PER_SESSION {
                return Err(BrokerError::InvalidArgument(
                    "Dynamic receiver admission capacity".to_owned(),
                ));
            }
            {
                let guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                if guard.closed || guard.active_process_count() >= MAX_BACKGROUND_PROCESSES {
                    return Err(BrokerError::InvalidArgument(
                        "Dynamic receiver admission capacity".to_owned(),
                    ));
                }
            }
            let _caller_lease = inner.registry.lease(&identity.package, &identity.sha256)?;
            let deadline = Instant::now() + Duration::from_secs(5);
            let (receiver, host_dup, owner_sid) = loop {
                let notified = inner.ready.notified();
                let receiver = resolve_dynamic_receiver(inner, session_id, identity, obj)?;
                let target_key = (
                    receiver["package"].as_str().unwrap_or("").to_owned(),
                    receiver["apk_sha256"].as_str().unwrap_or("").to_owned(),
                    receiver["process"].as_str().unwrap_or("").to_owned(),
                );
                let host_opt = {
                    let guard = inner
                        .state
                        .lock()
                        .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                    if guard.closed || guard.active_process_count() >= MAX_BACKGROUND_PROCESSES {
                        return Err(BrokerError::InvalidArgument(
                            "Dynamic receiver admission capacity".to_owned(),
                        ));
                    }
                    guard
                        .live_processes
                        .get(&target_key)
                        .copied()
                        .and_then(|osid| {
                            guard
                                .receiver_hosts
                                .get(&osid)
                                .and_then(|s| dup_std_stream(s).ok().map(|d| (d, osid)))
                        })
                };
                if let Some((h, osid)) = host_opt {
                    break (receiver, h, osid);
                }
                let now = Instant::now();
                if now >= deadline {
                    return Err(BrokerError::Runtime(
                        "Dynamic receiver startup deadline exceeded".to_owned(),
                    ));
                }
                let _ = tokio::time::timeout_at(deadline, notified).await;
            };

            let req_clone = request.clone();
            let delivery = LiveReceiverDelivery::start(
                &inner.handle,
                &inner.registry,
                &receiver,
                true,
                &host_dup,
                || resolve_dynamic_receiver(inner, session_id, identity, obj),
                || {
                    if let Ok(mut g) = inner.state.lock()
                        && let Some(h) = g.receiver_hosts.remove(&owner_sid)
                    {
                        shutdown_fd(h.as_fd());
                    }
                },
            )?;
            let endpoint = delivery.open_endpoint()?;
            let lease = random_hex_16()?;
            let worker = BrokerWorker::LiveReceiver(delivery);
            let cap_exceeded = {
                let mut guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                if guard.closed || guard.active_process_count() >= MAX_BACKGROUND_PROCESSES {
                    true
                } else {
                    guard.processes.insert(worker.id(), worker.clone());
                    false
                }
            };
            if cap_exceeded {
                let _ = worker.close().await;
                return Err(BrokerError::InvalidArgument(
                    "Dynamic receiver admission capacity".to_owned(),
                ));
            }
            locals.owned.insert(lease.clone(), worker);
            let _ = req_clone;
            ok_fd(
                json!({"ok": true, "receiver": receiver, "lease": lease}),
                OwnedFd::from(endpoint),
            )
        }

        "register_receiver_host" => {
            if keys != BTreeSet::from(["op"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid receiver host registration fields".to_owned(),
                ));
            }
            let proc_name = identity.process_name.as_deref().ok_or_else(|| {
                BrokerError::Permission(
                    "Receiver host requires a live host-assigned process".to_owned(),
                )
            })?;
            {
                let guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                if guard.closed || guard.quiesced.contains(&identity.package) {
                    return Err(BrokerError::Permission(
                        "Receiver host requires a live host-assigned process".to_owned(),
                    ));
                }
                if guard.receiver_hosts.contains_key(&session_id) {
                    return Err(BrokerError::InvalidArgument(
                        "Receiver host already registered".to_owned(),
                    ));
                }
            }
            inner
                .registry
                .launch_apk(&identity.package, &identity.sha256)?;
            let (host, guest) = socketpair_cloexec()?;
            {
                let mut guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                if guard.closed || guard.quiesced.contains(&identity.package) {
                    return Err(BrokerError::Permission(
                        "Receiver host requires a live host-assigned process".to_owned(),
                    ));
                }
                if guard.receiver_hosts.contains_key(&session_id) {
                    return Err(BrokerError::InvalidArgument(
                        "Receiver host already registered".to_owned(),
                    ));
                }
                guard.receiver_hosts.insert(session_id, host);
                inner.ready.notify_waiters();
            }
            ok_fd(
                json!({"ok": true, "process": proc_name}),
                OwnedFd::from(guest),
            )
        }

        "service_restart_allowed" => {
            if keys != BTreeSet::from(["op"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid service restart authorization".to_owned(),
                ));
            }
            let worker = find_worker_service(inner, identity).ok_or_else(|| {
                BrokerError::Permission("Fresh unsuppressed worker required".to_owned())
            })?;
            let guard = inner
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            let is_target = guard
                .targets
                .get(&worker.key)
                .is_some_and(|t| t.id == worker.id);
            let mut meta = worker
                .meta
                .lock()
                .map_err(|_| BrokerError::Runtime("Worker meta lock poisoned".to_owned()))?;
            if guard.closed
                || meta.closed
                || meta.started
                || !is_target
                || guard.quiesced.contains(&identity.package)
                || meta.last_start_id != 0
                || meta.restart_permit_used
                || meta.restart_suppressed
            {
                return Err(BrokerError::Permission(
                    "Fresh unsuppressed worker required".to_owned(),
                ));
            }
            meta.restart_permit_used = true;
            ok_reply(json!({"ok": true}))
        }

        "service_start_accepted" => {
            if keys != BTreeSet::from(["op", "ticket", "start_id"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid service start ticket".to_owned(),
                ));
            }
            let ticket = strict_i64(&obj["ticket"], "Invalid service start ticket")?;
            let start_id = strict_i64(&obj["start_id"], "Invalid service start ticket")?;
            if !(1..=i64::MAX).contains(&ticket) || !(1..=i64::from(i32::MAX)).contains(&start_id) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid service start ticket".to_owned(),
                ));
            }
            let start_id_i32 = start_id as i32;
            let worker = find_worker_service(inner, identity).ok_or_else(|| {
                BrokerError::Permission("Current worker start ticket required".to_owned())
            })?;
            let mut guard = inner
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            let is_target = guard
                .targets
                .get(&worker.key)
                .is_some_and(|t| t.id == worker.id);
            let entry = guard.start_tickets.get(&ticket).cloned();
            let mut meta = worker
                .meta
                .lock()
                .map_err(|_| BrokerError::Runtime("Worker meta lock poisoned".to_owned()))?;
            if guard.closed
                || meta.closed
                || !meta.started
                || !is_target
                || guard.quiesced.contains(&identity.package)
                || entry.as_ref().is_none_or(|e| e.worker_id != worker.id)
            {
                return Err(BrokerError::Permission(
                    "Current worker start ticket required".to_owned(),
                ));
            }
            if start_id_i32 <= meta.last_accepted_start_id.max(meta.last_start_id) {
                return Err(BrokerError::InvalidArgument(
                    "Stale service start acceptance".to_owned(),
                ));
            }
            meta.restart_attempt = 0;
            meta.last_accepted_start_id = start_id_i32;
            guard.start_tickets.remove(&ticket);
            meta.last_start_ticket = ticket;
            meta.restart_mode = None;
            if let Some(e) = entry
                && meta.restart_stop_token == e.stop_token
            {
                meta.restart_suppressed = false;
            }
            ok_reply(json!({"ok": true}))
        }

        "service_start_finished" => {
            if keys != BTreeSet::from(["op", "start_id"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid service work completion".to_owned(),
                ));
            }
            let start_id = strict_i64(&obj["start_id"], "Invalid service work completion")?;
            if !(1..=i64::from(i32::MAX)).contains(&start_id) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid service work completion".to_owned(),
                ));
            }
            let start_id_i32 = start_id as i32;
            let worker = find_worker_service(inner, identity).ok_or_else(|| {
                BrokerError::Permission("Current started worker session required".to_owned())
            })?;
            let guard = inner
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            let is_target = guard
                .targets
                .get(&worker.key)
                .is_some_and(|t| t.id == worker.id);
            let mut meta = worker
                .meta
                .lock()
                .map_err(|_| BrokerError::Runtime("Worker meta lock poisoned".to_owned()))?;
            if guard.closed || meta.closed || !meta.started || !is_target {
                return Err(BrokerError::Permission(
                    "Current started worker session required".to_owned(),
                ));
            }
            if start_id_i32 > meta.last_accepted_start_id.max(meta.last_start_id) {
                return Err(BrokerError::InvalidArgument(
                    "Unaccepted service work completion".to_owned(),
                ));
            }
            meta.last_finished_start_id = meta.last_finished_start_id.max(start_id_i32);
            meta.start_state.finish(start_id_i32);
            ok_reply(json!({"ok": true}))
        }

        "service_start_completed" => {
            let restart_mode_raw = obj.get("restart_mode").and_then(|v| {
                if v.is_boolean() || v.is_f64() {
                    None
                } else {
                    v.as_i64()
                }
            });
            let expected_keys = if restart_mode_raw == Some(3) {
                BTreeSet::from(["op", "start_id", "restart_mode", "intent"])
            } else {
                BTreeSet::from(["op", "start_id", "restart_mode"])
            };
            if keys != expected_keys {
                return Err(BrokerError::InvalidArgument(
                    "Invalid service start completion".to_owned(),
                ));
            }
            let start_id = strict_i64(&obj["start_id"], "Invalid service start completion")?;
            let mode = restart_mode_raw.ok_or_else(|| {
                BrokerError::InvalidArgument("Invalid service start completion".to_owned())
            })?;
            if !(1..=i64::from(i32::MAX)).contains(&start_id) || !(0..=3).contains(&mode) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid service start completion".to_owned(),
                ));
            }
            let start_id_i32 = start_id as i32;
            let mode_u8 = mode as u8;
            let worker = find_worker_service(inner, identity).ok_or_else(|| {
                BrokerError::Permission("Current started worker session required".to_owned())
            })?;

            let guard = inner
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            let is_target = guard
                .targets
                .get(&worker.key)
                .is_some_and(|t| t.id == worker.id);
            let mut meta = worker
                .meta
                .lock()
                .map_err(|_| BrokerError::Runtime("Worker meta lock poisoned".to_owned()))?;
            if guard.closed || meta.closed || !meta.started || !is_target {
                return Err(BrokerError::Permission(
                    "Current started worker session required".to_owned(),
                ));
            }
            if start_id_i32 <= meta.last_start_id {
                return Err(BrokerError::InvalidArgument(
                    "Stale service start completion".to_owned(),
                ));
            }
            if mode_u8 == 3 {
                let encoded = obj["intent"].as_str().ok_or_else(|| {
                    BrokerError::InvalidArgument("Invalid service redelivery snapshot".to_owned())
                })?;
                meta.start_state.retain(start_id_i32, encoded)?;
            }
            meta.last_start_id = start_id_i32;
            if start_id_i32 >= meta.last_accepted_start_id {
                meta.restart_mode = Some(mode_u8);
            }
            ok_reply(json!({"ok": true}))
        }

        "service_started" => {
            if keys != BTreeSet::from(["op", "started"]) || !obj["started"].is_boolean() {
                return Err(BrokerError::InvalidArgument(
                    "Invalid service started state".to_owned(),
                ));
            }
            let started = obj["started"].as_bool().unwrap_or(false);
            let worker = find_worker_service(inner, identity).ok_or_else(|| {
                BrokerError::Permission("Current worker session required".to_owned())
            })?;
            let retire = {
                let mut guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                let is_target = guard
                    .targets
                    .get(&worker.key)
                    .is_some_and(|t| t.id == worker.id);
                let mut meta = worker
                    .meta
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Worker meta lock poisoned".to_owned()))?;
                if guard.closed || meta.closed || !is_target {
                    return Err(BrokerError::Permission(
                        "Current worker session required".to_owned(),
                    ));
                }
                meta.started = started;
                if !started {
                    meta.restart_mode = None;
                    meta.start_state.clear();
                }
                let retire = !started && meta.references == 0;
                if retire {
                    guard.targets.remove(&worker.key);
                    guard.processes.remove(&worker.id);
                }
                retire
            };
            // Reply FIRST before closing channel (`stopSelf` deadlock prevention).
            if write_frame_async(server, &json!({"ok": true}))
                .await
                .is_err()
            {
                if retire {
                    let _ = worker.close_arc().await;
                }
                return Ok(None);
            }
            if retire {
                let _ = worker.close_arc().await;
            }
            Ok(None)
        }

        "finish_receiver" => {
            if keys != BTreeSet::from(["op", "lease"]) || !obj["lease"].is_string() {
                return Err(BrokerError::InvalidArgument(
                    "Invalid receiver completion fields".to_owned(),
                ));
            }
            let lease = obj["lease"].as_str().unwrap_or("");
            let worker = locals.owned.get(lease).cloned();
            let res = match worker {
                Some(BrokerWorker::Receiver(ref rcv)) => rcv.finish().await,
                Some(BrokerWorker::LiveReceiver(ref live)) => live.finish().await,
                _ => {
                    return Err(BrokerError::InvalidArgument(
                        "Unknown receiver completion lease".to_owned(),
                    ));
                }
            };
            if let Some(w) = locals.owned.remove(lease) {
                inner.release_worker(&w).await;
            }
            res?;
            ok_reply(json!({"ok": true}))
        }

        "release_service" | "release_receiver" => {
            if keys != BTreeSet::from(["op", "lease"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid binding lease".to_owned(),
                ));
            }
            let lease = obj["lease"]
                .as_str()
                .filter(|s| s.len() == 32)
                .ok_or_else(|| BrokerError::InvalidArgument("Invalid binding lease".to_owned()))?
                .to_owned();
            let Some(released) = locals.owned.remove(&lease) else {
                return Err(BrokerError::InvalidArgument(
                    "Unknown session binding lease".to_owned(),
                ));
            };
            locals.revoke_authenticator(&lease);
            revoke_start_tickets(inner, session_id, Some(&lease));
            inner.release_worker(&released).await;
            ok_reply(json!({"ok": true}))
        }

        "check_permission" => {
            if keys != BTreeSet::from(["op", "permission", "kind", "subject"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid permission query fields".to_owned(),
                ));
            }
            let perm = obj["permission"].as_str().ok_or_else(|| {
                BrokerError::InvalidArgument("Invalid permission name".to_owned())
            })?;
            let kind = obj["kind"].as_str().ok_or_else(|| {
                BrokerError::InvalidArgument("Invalid permission selector".to_owned())
            })?;
            let res = match kind {
                "package" => {
                    let pkg = obj["subject"].as_str().ok_or_else(|| {
                        BrokerError::InvalidArgument("Invalid permission package".to_owned())
                    })?;
                    inner.registry.check_permission(
                        i64::from(identity.uid),
                        &identity.sha256,
                        perm,
                        SubjectSelector::Package(pkg),
                    )?
                }
                "uid" => {
                    let uid = strict_i64(&obj["subject"], "Invalid permission UID")?;
                    inner.registry.check_permission(
                        i64::from(identity.uid),
                        &identity.sha256,
                        perm,
                        SubjectSelector::Uid(uid),
                    )?
                }
                _ => {
                    return Err(BrokerError::InvalidArgument(
                        "Invalid permission selector".to_owned(),
                    ));
                }
            };
            ok_reply(json!({"ok": true, "result": res}))
        }

        "compare_signatures" => {
            if keys != BTreeSet::from(["op", "kind", "first", "second"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid signature comparison fields".to_owned(),
                ));
            }
            let kind = obj["kind"].as_str().ok_or_else(|| {
                BrokerError::InvalidArgument("Invalid signature selector".to_owned())
            })?;
            let verdict = match kind {
                "package" => {
                    let a = obj["first"].as_str().ok_or_else(|| {
                        BrokerError::InvalidArgument("Invalid package name".to_owned())
                    })?;
                    let b = obj["second"].as_str().ok_or_else(|| {
                        BrokerError::InvalidArgument("Invalid package name".to_owned())
                    })?;
                    inner.registry.compare_signatures(
                        i64::from(identity.uid),
                        &identity.sha256,
                        SubjectSelector::Package(a),
                        SubjectSelector::Package(b),
                    )?
                }
                "uid" => {
                    let a = strict_i64(&obj["first"], "Invalid package UID")?;
                    let b = strict_i64(&obj["second"], "Invalid package UID")?;
                    inner.registry.compare_signatures(
                        i64::from(identity.uid),
                        &identity.sha256,
                        SubjectSelector::Uid(a),
                        SubjectSelector::Uid(b),
                    )?
                }
                _ => {
                    return Err(BrokerError::InvalidArgument(
                        "Invalid signature selector".to_owned(),
                    ));
                }
            };
            ok_reply(json!({"ok": true, "result": verdict}))
        }

        "watch_accounts" => {
            if keys != BTreeSet::from(["op"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid account watch fields".to_owned(),
                ));
            }
            {
                let guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                if guard.closed || guard.quiesced.contains(&identity.package) {
                    return Err(BrokerError::Permission(
                        "Account watch caller unavailable".to_owned(),
                    ));
                }
                if !locals.account_watches.is_empty()
                    || guard.account_watches.len() >= ACCOUNT_WATCH_LIMIT
                {
                    return Err(BrokerError::InvalidArgument(
                        "Account watch capacity exceeded".to_owned(),
                    ));
                }
            }
            let snap = AccountStore::new(&inner.registry).operate(
                i64::from(identity.uid),
                &identity.sha256,
                &json!({"action": "snapshot"}),
            )?;
            let revision = snap["revision"]
                .as_str()
                .ok_or_else(|| BrokerError::Runtime("Missing snapshot revision".to_owned()))?
                .to_owned();
            let (host, guest) = socketpair_cloexec()?;
            let token = random_hex_16()?;
            let watch_id = crate::services::next_worker_id();
            let inner_check = Arc::clone(inner);
            let inner_exit = Arc::clone(inner);

            let watch = AccountWatch::spawn(
                &inner.handle,
                inner.registry.clone(),
                identity.clone(),
                host,
                revision.clone(),
                Arc::clone(&inner.ready),
                Arc::new(move |pkg| {
                    inner_check
                        .state
                        .lock()
                        .is_ok_and(|g| !g.closed && !g.quiesced.contains(pkg))
                }),
                Arc::new(move |wid| {
                    if let Ok(mut g) = inner_exit.state.lock() {
                        g.account_watches.remove(&wid);
                        inner_exit.ready.notify_waiters();
                    }
                }),
                watch_id,
            )?;

            let rejected = {
                let mut guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                if guard.closed
                    || guard.quiesced.contains(&identity.package)
                    || !locals.account_watches.is_empty()
                    || guard.account_watches.len() >= ACCOUNT_WATCH_LIMIT
                {
                    true
                } else {
                    guard.account_watches.insert(watch_id, Arc::clone(&watch));
                    false
                }
            };
            if rejected {
                let _ = watch.close().await;
                return Err(BrokerError::InvalidArgument(
                    "Account watch capacity exceeded".to_owned(),
                ));
            }
            locals
                .account_watches
                .insert(token.clone(), (watch_id, watch));
            ok_fd(
                json!({"ok": true, "lease": token, "revision": revision}),
                OwnedFd::from(guest),
            )
        }

        "unwatch_accounts" => {
            if keys != BTreeSet::from(["op", "lease"]) {
                return Err(BrokerError::InvalidArgument(
                    "Unknown account watch lease".to_owned(),
                ));
            }
            let lease = obj["lease"].as_str().ok_or_else(|| {
                BrokerError::InvalidArgument("Unknown account watch lease".to_owned())
            })?;
            let Some((wid, watch)) = locals.account_watches.remove(lease) else {
                return Err(BrokerError::InvalidArgument(
                    "Unknown account watch lease".to_owned(),
                ));
            };
            watch.close().await?;
            if let Ok(mut guard) = inner.state.lock() {
                guard.account_watches.remove(&wid);
            }
            ok_reply(json!({"ok": true}))
        }

        "account_operation" => {
            if keys != BTreeSet::from(["op", "request"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid account broker fields".to_owned(),
                ));
            }
            {
                let guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                if guard.closed || guard.quiesced.contains(&identity.package) {
                    return Err(BrokerError::Permission(
                        "Account caller unavailable".to_owned(),
                    ));
                }
            }
            let req_val = &obj["request"];
            let result = AccountStore::new(&inner.registry).operate(
                i64::from(identity.uid),
                &identity.sha256,
                req_val,
            )?;
            let action = req_val.get("action").and_then(Value::as_str);
            if matches!(action, Some("add" | "remove")) && result == Value::Bool(true) {
                inner.ready.notify_waiters();
            }
            ok_reply(json!({"ok": true, "result": result}))
        }

        "release_activity" => {
            if keys != BTreeSet::from(["op", "lease"]) {
                return Err(BrokerError::InvalidArgument(
                    "Unknown activity channel lease".to_owned(),
                ));
            }
            let lease = obj["lease"].as_str().ok_or_else(|| {
                BrokerError::InvalidArgument("Unknown activity channel lease".to_owned())
            })?;
            if !locals.activity_channels.contains_key(lease) {
                return Err(BrokerError::InvalidArgument(
                    "Unknown activity channel lease".to_owned(),
                ));
            }
            locals.revoke_activity(lease);
            ok_reply(json!({"ok": true}))
        }

        "open_activity" => {
            if keys
                != BTreeSet::from([
                    "op",
                    "package",
                    "component",
                    "expected_uid",
                    "expected_sha256",
                ])
            {
                return Err(BrokerError::InvalidArgument(
                    "Invalid activity admission fields".to_owned(),
                ));
            }
            let expected_uid = strict_i64(
                &obj["expected_uid"],
                "Invalid activity generation expectation",
            )?;
            let expected_sha = obj["expected_sha256"].as_str().ok_or_else(|| {
                BrokerError::InvalidArgument("Invalid activity generation expectation".to_owned())
            })?;
            let target_pkg = obj["package"].as_str().ok_or_else(|| {
                BrokerError::InvalidArgument("Invalid activity target".to_owned())
            })?;
            let target_comp = obj["component"].as_str().ok_or_else(|| {
                BrokerError::InvalidArgument("Invalid activity target".to_owned())
            })?;

            let Some(ref launcher) = inner.activity_launcher else {
                return Err(BrokerError::Runtime(
                    "Activity host unavailable or channel capacity reached".to_owned(),
                ));
            };
            if locals.activity_channels.len() >= MAX_ACTIVITY_CHANNELS_PER_SESSION {
                return Err(BrokerError::Runtime(
                    "Activity host unavailable or channel capacity reached".to_owned(),
                ));
            }

            let activity = {
                let guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                if guard.closed || guard.quiesced.contains(&identity.package) {
                    return Err(BrokerError::Permission(
                        "Activity caller unavailable".to_owned(),
                    ));
                }
                let resolved = inner.registry.resolve_activity(
                    i64::from(identity.uid),
                    &identity.sha256,
                    target_pkg,
                    target_comp,
                )?;
                if guard.quiesced.contains(&resolved.package)
                    || i64::from(resolved.uid) != expected_uid
                    || resolved.apk_sha256 != expected_sha
                {
                    return Err(BrokerError::Permission(
                        "Activity target changed or unavailable".to_owned(),
                    ));
                }
                serde_json::to_value(&resolved)?
            };

            // Invoke activity_launcher OUTSIDE broker lock!
            let admitted = launcher(identity, &activity).await?;
            let activity_lease = random_hex_16()?;
            let recheck_res: Result<()> = {
                let guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                let target_act_pkg = activity["package"].as_str().unwrap_or("");
                if guard.closed
                    || guard.quiesced.contains(&identity.package)
                    || guard.quiesced.contains(target_act_pkg)
                {
                    Err(BrokerError::Permission(
                        "Activity unavailable after admission".to_owned(),
                    ))
                } else {
                    let current = inner.registry.resolve_activity(
                        i64::from(identity.uid),
                        &identity.sha256,
                        target_pkg,
                        target_comp,
                    )?;
                    if serde_json::to_value(&current)? != activity {
                        Err(BrokerError::Permission(
                            "Activity changed during admission".to_owned(),
                        ))
                    } else {
                        Ok(())
                    }
                }
            };
            if let Err(err) = recheck_res {
                shutdown_fd(admitted.as_fd());
                return Err(err);
            }
            let duped = dup_std_stream(&admitted)?;
            locals
                .activity_channels
                .insert(activity_lease.clone(), duped);
            ok_fd(
                json!({"ok": true, "activity": activity, "lease": activity_lease}),
                OwnedFd::from(admitted),
            )
        }

        "resolve_activity" => {
            if keys != BTreeSet::from(["op", "package", "component"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid activity resolution fields".to_owned(),
                ));
            }
            let target_pkg = obj["package"].as_str().ok_or_else(|| {
                BrokerError::InvalidArgument("Invalid activity target".to_owned())
            })?;
            let target_comp = obj["component"].as_str().ok_or_else(|| {
                BrokerError::InvalidArgument("Invalid activity target".to_owned())
            })?;
            let guard = inner
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            if guard.closed || guard.quiesced.contains(&identity.package) {
                return Err(BrokerError::Permission(
                    "Activity caller unavailable".to_owned(),
                ));
            }
            let resolved = inner.registry.resolve_activity(
                i64::from(identity.uid),
                &identity.sha256,
                target_pkg,
                target_comp,
            )?;
            if guard.quiesced.contains(&resolved.package) {
                return Err(BrokerError::Permission(
                    "Activity target unavailable".to_owned(),
                ));
            }
            ok_reply(json!({"ok": true, "activity": resolved}))
        }

        "enqueue_job" | "schedule_job" | "cancel_job" | "get_job" | "list_job_ids"
        | "cancel_all_jobs" => {
            let reply = handle_job_op(inner, identity, request).await?;
            ok_reply(reply)
        }

        "resolve_job" | "validate_job" => {
            let validating = op == "validate_job";
            let expected = if validating {
                BTreeSet::from(["op", "definition"])
            } else {
                BTreeSet::from(["op", "component"])
            };
            if keys != expected {
                return Err(BrokerError::InvalidArgument(
                    "Invalid job resolution fields".to_owned(),
                ));
            }
            let def_parsed = if validating {
                Some(JobDefinition::from_json_value(&obj["definition"])?)
            } else {
                None
            };
            let comp = match def_parsed {
                Some(ref d) => d.component.as_str().to_owned(),
                None => obj["component"]
                    .as_str()
                    .ok_or_else(|| {
                        BrokerError::InvalidArgument("Invalid job service component".to_owned())
                    })?
                    .to_owned(),
            };
            let job = {
                let guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                if guard.closed || guard.quiesced.contains(&identity.package) {
                    return Err(BrokerError::Permission("Job caller unavailable".to_owned()));
                }
                let auth = inner.registry.authorize_job(
                    i64::from(identity.uid),
                    &identity.sha256,
                    &comp,
                )?;
                build_job_service_summary(&auth.package, auth.uid, &auth.apk_sha256, &auth.service)
            };
            if validating {
                let mut reply = json!({"ok": true, "job": job});
                if let Some(d) = def_parsed {
                    let bytes = d.to_canonical_json_bytes()?;
                    let normalized: Value = serde_json::from_slice(&bytes)?;
                    reply["definition"] = normalized;
                }
                ok_reply(reply)
            } else {
                ok_reply(json!({"ok": true, "job": job}))
            }
        }

        "resolve_authenticator" | "resolve_add_account" => {
            if keys != BTreeSet::from(["op", "type"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid authenticator resolution fields".to_owned(),
                ));
            }
            let acc_type = obj["type"]
                .as_str()
                .ok_or_else(|| BrokerError::InvalidArgument("Invalid account type".to_owned()))?;
            let guard = inner
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            if guard.closed || guard.quiesced.contains(&identity.package) {
                return Err(BrokerError::Permission(
                    "Authenticator caller unavailable".to_owned(),
                ));
            }
            let auth = if op == "resolve_add_account" {
                inner.registry.resolve_add_account(
                    i64::from(identity.uid),
                    &identity.sha256,
                    acc_type,
                )?
            } else {
                inner.registry.resolve_authenticator(
                    i64::from(identity.uid),
                    &identity.sha256,
                    acc_type,
                )?
            };
            let auth_pkg = auth.get("package").and_then(Value::as_str).unwrap_or("");
            if guard.quiesced.contains(auth_pkg) {
                return Err(BrokerError::Permission(
                    "Authenticator owner unavailable".to_owned(),
                ));
            }
            ok_reply(json!({"ok": true, "authenticator": auth}))
        }

        "list_authenticators" => {
            if keys != BTreeSet::from(["op"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid authenticator enumeration fields".to_owned(),
                ));
            }
            let guard = inner
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            if guard.closed || guard.quiesced.contains(&identity.package) {
                return Err(BrokerError::Permission(
                    "Authenticator caller unavailable".to_owned(),
                ));
            }
            let authenticators = inner
                .registry
                .list_authenticators(i64::from(identity.uid), &identity.sha256)?;
            ok_reply(json!({"ok": true, "authenticators": authenticators}))
        }

        "request_sync" => {
            if keys != BTreeSet::from(["op", "request"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid sync admission fields".to_owned(),
                ));
            }
            let guard = inner
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            if guard.closed || guard.quiesced.contains(&identity.package) {
                return Err(BrokerError::Permission(
                    "Sync caller unavailable".to_owned(),
                ));
            }
            let queued = SyncRequests::new(&inner.registry).enqueue(
                i64::from(identity.uid),
                &identity.sha256,
                &obj["request"],
            )?;
            ok_reply(json!({"ok": true, "queued": queued.len()}))
        }

        "list_sync_adapters" | "list_selected_sync_adapters" => {
            if keys != BTreeSet::from(["op"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid sync adapter enumeration fields".to_owned(),
                ));
            }
            let guard = inner
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            if guard.closed || guard.quiesced.contains(&identity.package) {
                return Err(BrokerError::Permission(
                    "Sync adapter caller unavailable".to_owned(),
                ));
            }
            let adapters = inner.registry.list_sync_adapters(
                i64::from(identity.uid),
                &identity.sha256,
                op == "list_selected_sync_adapters",
            )?;
            let filtered: Vec<Value> = adapters
                .into_iter()
                .filter(|item| {
                    item.get("package")
                        .and_then(Value::as_str)
                        .is_none_or(|p| !guard.quiesced.contains(p))
                })
                .collect();
            ok_reply(json!({"ok": true, "sync_adapters": filtered}))
        }

        "resolve_provider" => {
            if keys != BTreeSet::from(["op", "authority", "access"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid provider resolution fields".to_owned(),
                ));
            }
            let authority = obj["authority"].as_str().ok_or_else(|| {
                BrokerError::InvalidArgument("Invalid provider authority".to_owned())
            })?;
            let access = match obj["access"].as_str() {
                Some("read") => ProviderAccess::Read,
                Some("write") => ProviderAccess::Write,
                _ => {
                    return Err(BrokerError::InvalidArgument(
                        "Invalid provider access mode".to_owned(),
                    ));
                }
            };
            let guard = inner
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            if guard.closed || guard.quiesced.contains(&identity.package) {
                return Err(BrokerError::Permission(
                    "Provider caller unavailable".to_owned(),
                ));
            }
            let resolved = inner.registry.resolve_provider(
                i64::from(identity.uid),
                &identity.sha256,
                authority,
                access,
            )?;
            if guard.quiesced.contains(&resolved.package) {
                return Err(BrokerError::Permission(
                    "Provider owner unavailable".to_owned(),
                ));
            }
            let comp = resolved
                .provider
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let proc_name = resolved
                .provider
                .get("process")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(&resolved.package)
                .to_owned();
            let provider = json!({
                "package": resolved.package,
                "uid": resolved.uid,
                "apk_sha256": resolved.apk_sha256,
                "authority": resolved.authority,
                "access": resolved.access,
                "component": comp,
                "process": proc_name,
            });
            let reply = json!({"ok": true, "provider": provider});
            if serde_json::to_vec(&reply)?.len() > 60_000 {
                return Err(BrokerError::InvalidArgument(
                    "Provider resolution reply size limit".to_owned(),
                ));
            }
            ok_reply(reply)
        }

        "open_package_install" | "open_package_removal" => {
            if keys != BTreeSet::from(["op", "package"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid installation request".to_owned(),
                ));
            }
            let expected = obj["package"].as_str().ok_or_else(|| {
                BrokerError::InvalidArgument("Invalid installation target".to_owned())
            })?;
            let channel =
                crate::install::open(inner, identity, expected, op == "open_package_removal")?;
            ok_fd(json!({"ok":true}), channel)
        }
        "list_packages" => {
            if keys != BTreeSet::from(["op"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid package enumeration fields".to_owned(),
                ));
            }
            let packages = inner.registry.lookup_package(
                i64::from(identity.uid),
                &identity.sha256,
                LookupKey::All,
            )?;
            ok_reply(json!({"ok": true, "packages": packages}))
        }

        "lookup_package" => {
            let packages = if keys == BTreeSet::from(["op", "uid"]) {
                let uid = strict_i64(&obj["uid"], "Invalid package UID")?;
                inner.registry.lookup_package(
                    i64::from(identity.uid),
                    &identity.sha256,
                    LookupKey::Uid(uid),
                )?
            } else if keys == BTreeSet::from(["op", "package"]) {
                let pkg = obj["package"].as_str().ok_or_else(|| {
                    BrokerError::InvalidArgument("Invalid package name".to_owned())
                })?;
                inner.registry.lookup_package(
                    i64::from(identity.uid),
                    &identity.sha256,
                    LookupKey::Package(pkg),
                )?
            } else {
                return Err(BrokerError::InvalidArgument(
                    "Invalid package lookup fields".to_owned(),
                ));
            };
            ok_reply(json!({"ok": true, "packages": packages}))
        }

        "pending_intent_host" => {
            if keys != BTreeSet::from(["op"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid PendingIntent host fields".to_owned(),
                ));
            }
            {
                let guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                if guard.closed || guard.quiesced.contains(&identity.package) {
                    return Err(BrokerError::Permission(
                        "PendingIntent creator unavailable".to_owned(),
                    ));
                }
            }
            let callback = inner
                .pending_intent_dispatch
                .register(session_id, identity)?;
            ok_fd(json!({"ok": true}), OwnedFd::from(callback))
        }

        "pending_intent_references" => {
            if keys != BTreeSet::from(["op"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid PendingIntent reference fields".to_owned(),
                ));
            }
            {
                let guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                if guard.closed || guard.quiesced.contains(&identity.package) {
                    return Err(BrokerError::Permission(
                        "PendingIntent creator unavailable".to_owned(),
                    ));
                }
            }
            let refs = inner
                .pending_intent_dispatch
                .references(session_id, identity)?;
            ok_reply(json!({"ok": true, "references": refs}))
        }

        "pending_intent_live_obtain" => {
            if keys
                != BTreeSet::from([
                    "op",
                    "kind",
                    "request_code",
                    "identity",
                    "snapshot",
                    "flags",
                ])
            {
                return Err(BrokerError::InvalidArgument(
                    "Invalid live PendingIntent fields".to_owned(),
                ));
            }
            {
                let guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                if guard.closed || guard.quiesced.contains(&identity.package) {
                    return Err(BrokerError::Permission(
                        "PendingIntent creator unavailable".to_owned(),
                    ));
                }
            }
            let snapshot = obj["snapshot"].as_str().ok_or_else(|| {
                BrokerError::InvalidArgument("Invalid creator snapshot reference".to_owned())
            })?;
            let kind = strict_i64(&obj["kind"], "Invalid PendingIntent kind")?;
            let req_code = strict_i64(&obj["request_code"], "Invalid PendingIntent request code")?;
            let flags = strict_i64(&obj["flags"], "Invalid PendingIntent flags")?;
            let id_bytes = decode_pending_intent_blob(&obj["identity"], 8192)?;
            let res = inner.pending_intent_dispatch.obtain_live(
                session_id, identity, snapshot, kind, req_code, &id_bytes, flags,
            )?;
            ok_reply(json!({"ok": true, "pending_intent": res}))
        }

        "pending_intent_send" => {
            if keys != BTreeSet::from(["op", "token", "fill"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid PendingIntent send fields".to_owned(),
                ));
            }
            let fill = if obj["fill"].is_null() {
                None
            } else {
                Some(decode_pending_intent_blob(&obj["fill"], 32_768)?)
            };
            let token = obj["token"].as_str().ok_or_else(|| {
                BrokerError::InvalidArgument("Invalid PendingIntent capability".to_owned())
            })?;
            {
                let guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                if guard.closed || guard.quiesced.contains(&identity.package) {
                    return Err(BrokerError::Permission(
                        "PendingIntent sender unavailable".to_owned(),
                    ));
                }
                let facts = PendingIntentStore::new(&inner.registry).inspect(
                    i64::from(identity.uid),
                    &identity.sha256,
                    token,
                )?;
                if guard.quiesced.contains(&facts.package) {
                    return Err(BrokerError::Permission(
                        "PendingIntent creator unavailable".to_owned(),
                    ));
                }
            }
            let result_channel =
                inner
                    .pending_intent_dispatch
                    .send(&inner.handle, identity, token, fill)?;
            ok_fd(json!({"ok": true}), OwnedFd::from(result_channel))
        }

        "pending_intent_obtain" | "pending_intent_inspect" | "pending_intent_cancel" => {
            {
                let guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                if guard.closed || guard.quiesced.contains(&identity.package) {
                    return Err(BrokerError::Permission(
                        "PendingIntent caller unavailable".to_owned(),
                    ));
                }
            }
            let store = PendingIntentStore::new(&inner.registry);
            let facts_opt = if op == "pending_intent_obtain" {
                if keys
                    != BTreeSet::from([
                        "op",
                        "kind",
                        "request_code",
                        "identity",
                        "payload",
                        "flags",
                    ])
                {
                    return Err(BrokerError::InvalidArgument(
                        "Invalid PendingIntent registration fields".to_owned(),
                    ));
                }
                let kind = strict_i64(&obj["kind"], "Invalid PendingIntent kind")?;
                let req_code =
                    strict_i64(&obj["request_code"], "Invalid PendingIntent request code")?;
                let flags = strict_i64(&obj["flags"], "Invalid PendingIntent flags")?;
                let id_bytes = decode_pending_intent_blob(&obj["identity"], 8192)?;
                let pay_bytes = decode_pending_intent_blob(&obj["payload"], 32_768)?;
                store.obtain(
                    i64::from(identity.uid),
                    &identity.sha256,
                    kind,
                    req_code,
                    &id_bytes,
                    &pay_bytes,
                    flags,
                )?
            } else {
                if keys != BTreeSet::from(["op", "token"]) {
                    return Err(BrokerError::InvalidArgument(
                        "Invalid PendingIntent capability fields".to_owned(),
                    ));
                }
                let token = obj["token"].as_str().ok_or_else(|| {
                    BrokerError::InvalidArgument("Invalid PendingIntent capability".to_owned())
                })?;
                let facts = store.inspect(i64::from(identity.uid), &identity.sha256, token)?;
                if op == "pending_intent_cancel" {
                    store.cancel(i64::from(identity.uid), &identity.sha256, token)?;
                    None
                } else {
                    Some(facts)
                }
            };
            if let Some(ref f) = facts_opt
                && inner
                    .state
                    .lock()
                    .is_ok_and(|g| g.quiesced.contains(&f.package))
            {
                return Err(BrokerError::Permission(
                    "PendingIntent creator unavailable".to_owned(),
                ));
            }
            ok_reply(json!({"ok": true, "pending_intent": facts_opt}))
        }

        "package_metadata_stream" => {
            if keys != BTreeSet::from(["op", "package"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid package metadata fields".to_owned(),
                ));
            }
            let pkg = obj["package"]
                .as_str()
                .ok_or_else(|| BrokerError::InvalidArgument("Invalid package name".to_owned()))?;
            let facts = inner.registry.package_metadata_with_data_root(
                i64::from(identity.uid),
                &identity.sha256,
                pkg,
                &inner.data_apps_root,
                true,
            )?;
            let mut chunks: Vec<Value> = Vec::new();
            if let Some(map) = facts {
                let mut chunk = Map::new();
                let mut size = 0usize;
                for (k, v) in map {
                    let cost = serde_json::to_vec(&json!({&k: &v}))?.len();
                    if k.chars().count() > 4096 || v.chars().count() > 65_536 || cost > 48_000 {
                        return Err(BrokerError::InvalidArgument(
                            "Package metadata entry exceeds frame limit".to_owned(),
                        ));
                    }
                    if size + cost > 48_000 || chunk.len() >= 4096 {
                        chunks.push(Value::Object(std::mem::take(&mut chunk)));
                        size = 0;
                    }
                    chunk.insert(k, Value::String(v));
                    size += cost;
                }
                chunks.push(Value::Object(chunk));
            } else {
                chunks.push(Value::Null);
            }
            if chunks.len() > 512 {
                return Err(BrokerError::InvalidArgument(
                    "Package metadata stream limit".to_owned(),
                ));
            }
            let total_chunks = chunks.len();
            let mut replies = Vec::with_capacity(total_chunks);
            let mut aggregate_bytes = 0usize;
            for (idx, chunk) in chunks.into_iter().enumerate() {
                let r = json!({"ok": true, "metadata": chunk, "more": idx + 1 < total_chunks});
                aggregate_bytes += serde_json::to_vec(&r)?.len();
                if aggregate_bytes > 8 * 1024 * 1024 {
                    return Err(BrokerError::InvalidArgument(
                        "Package metadata aggregate wire limit".to_owned(),
                    ));
                }
                replies.push(r);
            }
            Ok(Some(DispatchOutcome::Stream(replies)))
        }

        "package_metadata" => {
            if keys != BTreeSet::from(["op", "package"]) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid package metadata fields".to_owned(),
                ));
            }
            let pkg = obj["package"]
                .as_str()
                .ok_or_else(|| BrokerError::InvalidArgument("Invalid package name".to_owned()))?;
            let facts = inner.registry.package_metadata_with_data_root(
                i64::from(identity.uid),
                &identity.sha256,
                pkg,
                &inner.data_apps_root,
                false,
            )?;
            ok_reply(json!({"ok": true, "metadata": facts}))
        }

        "query_receivers" => {
            let allowed = BTreeSet::from([
                "op",
                "package",
                "action",
                "mime",
                "scheme",
                "has_data",
                "categories",
                "recipient_permission",
            ]);
            if !keys.contains("op")
                || !keys.contains("package")
                || !keys.contains("action")
                || !keys.is_subset(&allowed)
            {
                return Err(BrokerError::InvalidArgument(
                    "Invalid receiver discovery fields".to_owned(),
                ));
            }
            let pkg = obj["package"].as_str().ok_or_else(|| {
                BrokerError::InvalidArgument("Invalid receiver package".to_owned())
            })?;
            let action = obj["action"].as_str().ok_or_else(|| {
                BrokerError::InvalidArgument("Invalid receiver action".to_owned())
            })?;
            let recip_perm = match obj.get("recipient_permission") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.as_str()),
                Some(_) => {
                    return Err(BrokerError::InvalidArgument(
                        "Invalid receiver permission".to_owned(),
                    ));
                }
            };
            let query = parse_intent_filter_query(obj)?;
            let receivers = {
                let guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                if guard.closed
                    || guard.quiesced.contains(&identity.package)
                    || guard.quiesced.contains(pkg)
                {
                    return Err(BrokerError::Permission(
                        "Broker closed or package quiesced".to_owned(),
                    ));
                }
                inner.registry.query_receivers(
                    i64::from(identity.uid),
                    pkg,
                    action,
                    &identity.sha256,
                    recip_perm,
                    &query,
                )?
            };
            ok_reply(json!({"ok": true, "receivers": receivers}))
        }

        "resolve_receiver" => {
            let receiver = resolve_receiver(inner, identity, obj)?;
            ok_reply(json!({"ok": true, "receiver": receiver}))
        }

        "open_receiver" => {
            if locals.owned.len() >= MAX_LEASES_PER_SESSION {
                return Err(BrokerError::InvalidArgument(
                    "Receiver lease limit or broker closed".to_owned(),
                ));
            }
            {
                let guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                if guard.closed {
                    return Err(BrokerError::InvalidArgument(
                        "Receiver lease limit or broker closed".to_owned(),
                    ));
                }
                if guard.active_process_count() >= MAX_BACKGROUND_PROCESSES {
                    return Err(BrokerError::InvalidArgument(
                        "Background process limit".to_owned(),
                    ));
                }
            }
            let _caller_lease = inner.registry.lease(&identity.package, &identity.sha256)?;
            let deadline = Instant::now() + Duration::from_secs(5);
            let (receiver, live_host) = loop {
                let notified = inner.ready.notified();
                let receiver = resolve_receiver(inner, identity, obj)?;
                let r_pkg = receiver["package"].as_str().unwrap_or("").to_owned();
                let r_sha = receiver["apk_sha256"].as_str().unwrap_or("").to_owned();
                let raw_proc = receiver["process"].as_str().unwrap_or(&r_pkg);
                let proc_name = if raw_proc.starts_with(':') {
                    format!("{r_pkg}{raw_proc}")
                } else {
                    raw_proc.to_owned()
                };
                let pkey = (r_pkg, r_sha, proc_name);
                enum LiveHostState {
                    Offline,
                    Ready(u64, StdUnixStream),
                    Starting,
                }
                let state = {
                    let guard = inner
                        .state
                        .lock()
                        .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                    if guard.closed || guard.active_process_count() >= MAX_BACKGROUND_PROCESSES {
                        return Err(BrokerError::InvalidArgument(
                            "Background process limit or broker closed".to_owned(),
                        ));
                    }
                    match guard.live_processes.get(&pkey).copied() {
                        None => LiveHostState::Offline,
                        Some(lsid) => match guard.receiver_hosts.get(&lsid) {
                            Some(h) => LiveHostState::Ready(lsid, dup_std_stream(h)?),
                            None => LiveHostState::Starting,
                        },
                    }
                };
                match state {
                    LiveHostState::Offline => break (receiver, None),
                    LiveHostState::Ready(lsid, h) => break (receiver, Some((lsid, h))),
                    LiveHostState::Starting => {
                        let now = Instant::now();
                        if now >= deadline {
                            return Err(BrokerError::Runtime(
                                "Target receiver startup deadline exceeded".to_owned(),
                            ));
                        }
                        let _ = tokio::time::timeout_at(deadline, notified).await;
                    }
                }
            };

            let (worker, endpoint) = if let Some((owner_sid, host_dup)) = live_host {
                let delivery = LiveReceiverDelivery::start(
                    &inner.handle,
                    &inner.registry,
                    &receiver,
                    false,
                    &host_dup,
                    || resolve_receiver(inner, identity, obj),
                    || {
                        if let Ok(mut g) = inner.state.lock()
                            && let Some(h) = g.receiver_hosts.remove(&owner_sid)
                        {
                            shutdown_fd(h.as_fd());
                        }
                    },
                )?;
                let ep = delivery.open_endpoint()?;
                (BrokerWorker::LiveReceiver(delivery), ep)
            } else {
                let last_sid = Arc::new(AtomicU64::new(0));
                let sid_cap = Arc::clone(&last_sid);
                let sid_abort = Arc::clone(&last_sid);
                let inner_open = Arc::clone(inner);
                let inner_abort = Arc::clone(inner);
                let open_cb = move |p: &str, s: &str, _wid: Option<u64>, pn: Option<&str>| {
                    let (sid, stream) = inner_open.open_session_internal(p, s, None, pn)?;
                    sid_cap.store(sid, Ordering::Release);
                    Ok(stream)
                };
                let abort_cb = move || {
                    inner_abort.abort_session(sid_abort.load(Ordering::Acquire));
                };
                let rcv = ReceiverProcess::spawn_with_abort(
                    &inner.registry,
                    &*inner.spawner,
                    &open_cb,
                    abort_cb,
                    receiver.clone(),
                    identity.uid,
                    || resolve_receiver(inner, identity, obj),
                )?;
                let ep = rcv.open_endpoint(identity.uid)?;
                (BrokerWorker::Receiver(rcv), ep)
            };

            let lease = random_hex_16()?;
            let cap_exceeded = {
                let mut guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                if guard.closed || guard.active_process_count() >= MAX_BACKGROUND_PROCESSES {
                    true
                } else {
                    guard.processes.insert(worker.id(), worker.clone());
                    false
                }
            };
            if cap_exceeded {
                let _ = worker.close().await;
                return Err(BrokerError::InvalidArgument(
                    "Background process limit or broker closed".to_owned(),
                ));
            }
            locals.owned.insert(lease.clone(), worker);
            ok_fd(
                json!({"ok": true, "receiver": receiver, "lease": lease}),
                OwnedFd::from(endpoint),
            )
        }

        "resolve_service" | "resolve_service_action" => {
            let service = resolve_service_like(inner, identity, obj)?;
            ok_reply(json!({"ok": true, "service": service}))
        }

        "open_service"
        | "open_existing_service"
        | "open_authenticator"
        | "open_add_account"
        | "open_service_for_start"
        | "open_service_for_stop" => {
            open_service_op(inner, session_id, identity, locals, obj).await
        }

        _ => Err(BrokerError::InvalidArgument(
            "Unsupported broker operation".to_owned(),
        )),
    }
}

fn query_dynamic_receivers(
    inner: &BrokerInner,
    session_id: u64,
    identity: &Identity,
    obj: &Map<String, Value>,
) -> Result<Vec<Value>> {
    let keys = keys_set(obj);
    let allowed = BTreeSet::from([
        "op",
        "action",
        "package",
        "mime",
        "scheme",
        "has_data",
        "categories",
        "recipient_permission",
    ]);
    if !keys.contains("op") || !keys.contains("action") || !keys.is_subset(&allowed) {
        return Err(BrokerError::InvalidArgument(
            "Invalid dynamic receiver query fields".to_owned(),
        ));
    }
    let action = obj["action"].as_str().ok_or_else(|| {
        BrokerError::InvalidArgument("Invalid dynamic receiver action".to_owned())
    })?;
    if action.is_empty() || action.chars().count() > 4096 {
        return Err(BrokerError::InvalidArgument(
            "Invalid dynamic receiver action".to_owned(),
        ));
    }
    let target_package = match obj.get("package") {
        None | Some(Value::Null) => None,
        Some(Value::String(p)) => {
            if p.len() > 1024 || !is_valid_java_name(p) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid dynamic receiver package".to_owned(),
                ));
            }
            Some(p.as_str())
        }
        Some(_) => {
            return Err(BrokerError::InvalidArgument(
                "Invalid dynamic receiver package".to_owned(),
            ));
        }
    };
    let recip_perm = match obj.get("recipient_permission") {
        None | Some(Value::Null) => None,
        Some(Value::String(p)) => Some(p.as_str()),
        Some(_) => {
            return Err(BrokerError::InvalidArgument(
                "Invalid receiver permission".to_owned(),
            ));
        }
    };
    let query = parse_intent_filter_query(obj)?;

    let guard = inner
        .state
        .lock()
        .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
    if guard.closed || guard.quiesced.contains(&identity.package) {
        return Err(BrokerError::Permission(
            "Dynamic receiver caller unavailable".to_owned(),
        ));
    }
    let identities: HashMap<u64, Identity> = guard
        .sessions
        .iter()
        .map(|(&sid, rec)| (sid, rec.identity.clone()))
        .collect();
    guard.dynamic_receivers.query(
        &inner.registry,
        session_id,
        identity,
        &identities,
        &guard.live_processes,
        &guard.quiesced,
        action,
        target_package,
        &query,
        recip_perm,
    )
}

fn resolve_dynamic_receiver(
    inner: &BrokerInner,
    session_id: u64,
    identity: &Identity,
    obj: &Map<String, Value>,
) -> Result<Value> {
    let keys = keys_set(obj);
    let required = BTreeSet::from(["op", "action", "registration", "expected_sha256"]);
    if !required.is_subset(&keys) {
        return Err(BrokerError::InvalidArgument(
            "Invalid dynamic receiver admission fields".to_owned(),
        ));
    }
    let token = obj["registration"].as_str().ok_or_else(|| {
        BrokerError::InvalidArgument("Invalid dynamic receiver admission identity".to_owned())
    })?;
    let expected = obj["expected_sha256"].as_str().ok_or_else(|| {
        BrokerError::InvalidArgument("Invalid dynamic receiver admission identity".to_owned())
    })?;
    if !is_lower_hex(token, 32) || !is_lower_hex(expected, 64) {
        return Err(BrokerError::InvalidArgument(
            "Invalid dynamic receiver admission identity".to_owned(),
        ));
    }
    let mut query_obj = Map::new();
    for (k, v) in obj {
        if k != "registration" && k != "expected_sha256" {
            query_obj.insert(k.clone(), v.clone());
        }
    }
    query_obj.insert(
        "op".to_owned(),
        Value::String("query_dynamic_receivers".to_owned()),
    );
    let candidates = query_dynamic_receivers(inner, session_id, identity, &query_obj)?;
    let matches: Vec<Value> = candidates
        .into_iter()
        .filter(|item| item.get("registration").and_then(Value::as_str) == Some(token))
        .collect();
    if matches.len() != 1 || matches[0].get("apk_sha256").and_then(Value::as_str) != Some(expected)
    {
        return Err(BrokerError::Permission(
            "Dynamic receiver registration changed or no longer permitted".to_owned(),
        ));
    }
    let receiver = matches.into_iter().next().ok_or_else(|| {
        BrokerError::Permission("Dynamic receiver process unavailable".to_owned())
    })?;
    let pkey = (
        receiver["package"].as_str().unwrap_or("").to_owned(),
        receiver["apk_sha256"].as_str().unwrap_or("").to_owned(),
        receiver["process"].as_str().unwrap_or("").to_owned(),
    );
    let guard = inner
        .state
        .lock()
        .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
    let owner = guard.live_processes.get(&pkey).copied();
    let has_reg = owner.is_some_and(|osid| guard.dynamic_receivers.has_registration(osid, token));
    if !has_reg {
        return Err(BrokerError::Permission(
            "Dynamic receiver process unavailable".to_owned(),
        ));
    }
    Ok(receiver)
}

fn resolve_receiver(
    inner: &BrokerInner,
    identity: &Identity,
    obj: &Map<String, Value>,
) -> Result<Value> {
    let op = obj.get("op").and_then(Value::as_str).unwrap_or("");
    let keys = keys_set(obj);
    let allowed = BTreeSet::from([
        "op",
        "package",
        "component",
        "recipient_permission",
        "expected_sha256",
    ]);
    if !keys.contains("op")
        || !keys.contains("package")
        || !keys.contains("component")
        || !keys.is_subset(&allowed)
        || !matches!(op, "resolve_receiver" | "open_receiver")
    {
        return Err(BrokerError::InvalidArgument(
            "Invalid receiver resolution fields".to_owned(),
        ));
    }
    let target_pkg = obj["package"]
        .as_str()
        .ok_or_else(|| BrokerError::InvalidArgument("Invalid receiver identity".to_owned()))?;
    let target_comp = obj["component"]
        .as_str()
        .ok_or_else(|| BrokerError::InvalidArgument("Invalid receiver identity".to_owned()))?;
    if !is_valid_java_name(target_pkg) || !is_valid_java_name(target_comp) {
        return Err(BrokerError::InvalidArgument(
            "Invalid receiver identity".to_owned(),
        ));
    }
    let recip_perm = match obj.get("recipient_permission") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.as_str()),
        Some(_) => {
            return Err(BrokerError::InvalidArgument(
                "Invalid receiver permission".to_owned(),
            ));
        }
    };

    let guard = inner
        .state
        .lock()
        .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
    if guard.closed
        || guard.quiesced.contains(&identity.package)
        || guard.quiesced.contains(target_pkg)
    {
        return Err(BrokerError::Permission(
            "Broker closed or package quiesced".to_owned(),
        ));
    }
    let target_sha = match inner.registry.identity(target_pkg) {
        Ok(id) => Some(id.sha256),
        Err(shiraz_registry::RegistryError::Permission(_)) => None,
        Err(e) => return Err(BrokerError::Registry(e)),
    };
    if let Some(expected_val) = obj.get("expected_sha256") {
        let expected = expected_val.as_str().ok_or_else(|| {
            BrokerError::InvalidArgument("Invalid receiver discovery generation".to_owned())
        })?;
        if op != "open_receiver" || !is_lower_hex(expected, 64) {
            return Err(BrokerError::InvalidArgument(
                "Invalid receiver discovery generation".to_owned(),
            ));
        }
        if target_sha.as_deref() != Some(expected) {
            return Err(BrokerError::Permission(
                "Receiver changed after discovery".to_owned(),
            ));
        }
    }
    let auth = inner.registry.authorize_receiver(
        i64::from(identity.uid),
        target_pkg,
        target_comp,
        &identity.sha256,
        target_sha.as_deref(),
        recip_perm,
    )?;
    let comp_name = auth
        .receiver
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned();
    let proc_name = auth
        .receiver
        .get("process")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&auth.package)
        .to_owned();
    Ok(json!({
        "package": auth.package,
        "uid": auth.uid,
        "apk_sha256": auth.apk_sha256,
        "component": comp_name,
        "process": proc_name,
    }))
}

fn resolve_service_like(
    inner: &BrokerInner,
    identity: &Identity,
    obj: &Map<String, Value>,
) -> Result<Value> {
    let op = obj.get("op").and_then(Value::as_str).unwrap_or("");
    let keys = keys_set(obj);
    {
        let guard = inner
            .state
            .lock()
            .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
        let target_pkg = obj.get("package").and_then(Value::as_str);
        if guard.quiesced.contains(&identity.package)
            || target_pkg.is_some_and(|p| guard.quiesced.contains(p))
        {
            return Err(BrokerError::Permission(
                "Package is quiesced for update".to_owned(),
            ));
        }
    }

    if matches!(op, "open_authenticator" | "open_add_account") {
        if keys != BTreeSet::from(["op", "type", "expected_uid", "expected_sha256"]) {
            return Err(BrokerError::InvalidArgument(
                "Invalid authenticator admission fields".to_owned(),
            ));
        }
        let expected_uid = strict_i64(&obj["expected_uid"], "Invalid authenticator generation")?;
        let expected_sha = obj["expected_sha256"].as_str().ok_or_else(|| {
            BrokerError::InvalidArgument("Invalid authenticator generation".to_owned())
        })?;
        if !(10_000..=19_999).contains(&expected_uid) || expected_sha.len() != 64 {
            return Err(BrokerError::InvalidArgument(
                "Invalid authenticator generation".to_owned(),
            ));
        }
        let acc_type = obj["type"]
            .as_str()
            .ok_or_else(|| BrokerError::InvalidArgument("Invalid account type".to_owned()))?;
        let guard = inner
            .state
            .lock()
            .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
        let result = if op == "open_add_account" {
            inner.registry.resolve_add_account(
                i64::from(identity.uid),
                &identity.sha256,
                acc_type,
            )?
        } else {
            inner.registry.resolve_authenticator(
                i64::from(identity.uid),
                &identity.sha256,
                acc_type,
            )?
        };
        let res_pkg = result["package"].as_str().unwrap_or("");
        if guard.quiesced.contains(&identity.package) || guard.quiesced.contains(res_pkg) {
            return Err(BrokerError::Permission(
                "Authenticator caller or owner unavailable".to_owned(),
            ));
        }
        if result["uid"].as_i64() != Some(expected_uid)
            || result["apk_sha256"].as_str() != Some(expected_sha)
        {
            return Err(BrokerError::Permission(
                "Authenticator generation changed".to_owned(),
            ));
        }
        return Ok(json!({
            "package": result["package"],
            "uid": result["uid"],
            "apk_sha256": result["apk_sha256"],
            "component": result["component"],
            "process": result["process"],
        }));
    }

    if op == "resolve_service_action" {
        let allowed = BTreeSet::from([
            "op",
            "package",
            "action",
            "mime",
            "scheme",
            "has_data",
            "categories",
        ]);
        if !keys.contains("op")
            || !keys.contains("package")
            || !keys.contains("action")
            || !keys.is_subset(&allowed)
        {
            return Err(BrokerError::InvalidArgument(
                "Invalid service action fields".to_owned(),
            ));
        }
        let pkg = obj["package"]
            .as_str()
            .ok_or_else(|| BrokerError::InvalidArgument("Invalid service package".to_owned()))?;
        let action = obj["action"]
            .as_str()
            .ok_or_else(|| BrokerError::InvalidArgument("Invalid service action".to_owned()))?;
        let query = parse_intent_filter_query(obj)?;
        let auth = inner.registry.resolve_service_action(
            i64::from(identity.uid),
            pkg,
            action,
            &identity.sha256,
            &query,
        )?;
        return Ok(build_job_service_summary(
            &auth.package,
            auth.uid,
            &auth.apk_sha256,
            &auth.service,
        ));
    }

    if keys != BTreeSet::from(["op", "package", "component"]) {
        return Err(BrokerError::InvalidArgument(
            "Invalid broker request fields".to_owned(),
        ));
    }
    if !matches!(
        op,
        "resolve_service"
            | "open_service"
            | "open_existing_service"
            | "open_service_for_start"
            | "open_service_for_stop"
    ) {
        return Err(BrokerError::InvalidArgument(
            "Unsupported broker operation".to_owned(),
        ));
    }
    let pkg = obj["package"]
        .as_str()
        .filter(|s| (1..=1024).contains(&s.len()))
        .ok_or_else(|| BrokerError::InvalidArgument("Invalid service identity".to_owned()))?;
    let comp = obj["component"]
        .as_str()
        .filter(|s| (1..=1024).contains(&s.len()))
        .ok_or_else(|| BrokerError::InvalidArgument("Invalid service identity".to_owned()))?;

    let auth = inner.registry.authorize_service(
        i64::from(identity.uid),
        pkg,
        comp,
        Some(&identity.sha256),
    )?;
    Ok(build_job_service_summary(
        &auth.package,
        auth.uid,
        &auth.apk_sha256,
        &auth.service,
    ))
}

struct SpawnReservation {
    inner: Arc<BrokerInner>,
    key: Option<(String, String, String)>,
}

impl SpawnReservation {
    fn disarm(&mut self) {
        self.key = None;
    }
}

impl Drop for SpawnReservation {
    fn drop(&mut self) {
        if let Some(key) = self.key.take()
            && let Ok(mut guard) = self.inner.state.lock()
        {
            guard.spawning_targets.remove(&key);
            self.inner.ready.notify_waiters();
        }
    }
}

async fn open_service_op(
    inner: &Arc<BrokerInner>,
    session_id: u64,
    identity: &Identity,
    locals: &mut SessionLocals,
    obj: &Map<String, Value>,
) -> Result<Option<DispatchOutcome>> {
    let op = obj.get("op").and_then(Value::as_str).unwrap_or("");
    let _pre_resolve = resolve_service_like(inner, identity, obj)?;

    if locals.owned.len() >= MAX_LEASES_PER_SESSION {
        return Err(BrokerError::InvalidArgument(
            "Service lease limit or broker closed".to_owned(),
        ));
    }

    let deadline_20s = Instant::now() + Duration::from_secs(20);
    let mut restart_cancelled = false;
    enum LoopResult {
        Ready {
            service: Value,
            restart_cancelled: bool,
            process_opt: Option<Arc<ServiceProcess>>,
            lease_opt: Option<String>,
            ticket_opt: Option<i64>,
        },
        NeedSpawn {
            service: Value,
            key: (String, String, String),
            restart_cancelled: bool,
            reservation: SpawnReservation,
        },
    }

    let loop_res = loop {
        let notified = inner.ready.notified();
        enum WaitReason {
            None,
            Spawning,
            Restart,
        }
        let (wait_reason, outcome) = {
            let mut guard = inner
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            if guard.closed {
                return Err(BrokerError::InvalidArgument(
                    "Service lease limit or broker closed".to_owned(),
                ));
            }
            let service = resolve_service_like_unlocked_note(inner, &guard, identity, obj)?;
            let key = (
                service["package"].as_str().unwrap_or("").to_owned(),
                service["apk_sha256"].as_str().unwrap_or("").to_owned(),
                service["component"].as_str().unwrap_or("").to_owned(),
            );
            if guard.spawning_targets.contains(&key) {
                (WaitReason::Spawning, None)
            } else {
                if matches!(op, "open_service_for_stop" | "open_service_for_start")
                    && guard.service_restarts.remove(&key).is_some()
                {
                    restart_cancelled = true;
                    inner.ready.notify_waiters();
                }
                if op == "open_service" && guard.service_restarts.contains_key(&key) {
                    (WaitReason::Restart, None)
                } else {
                    let mut proc_opt = guard.targets.get(&key).cloned();
                    if let Some(ref p) = proc_opt
                        && op == "open_service_for_stop"
                        && let Ok(mut meta) = p.meta.lock()
                    {
                        meta.restart_suppressed = true;
                        meta.restart_stop_token = Some(next_stop_token());
                    }
                    if let Some(ref p) = proc_opt
                        && (!p.is_alive())
                    {
                        proc_opt = None;
                    }
                    let is_spawn_op = matches!(
                        op,
                        "open_service"
                            | "open_authenticator"
                            | "open_add_account"
                            | "open_service_for_start"
                    );
                    if proc_opt.is_none() && is_spawn_op {
                        if guard.active_process_count() >= MAX_BACKGROUND_PROCESSES {
                            return Err(BrokerError::InvalidArgument(
                                "Service process limit".to_owned(),
                            ));
                        }
                        guard.spawning_targets.insert(key.clone());
                        let reservation = SpawnReservation {
                            inner: Arc::clone(inner),
                            key: Some(key.clone()),
                        };
                        (
                            WaitReason::None,
                            Some(LoopResult::NeedSpawn {
                                service,
                                key,
                                restart_cancelled,
                                reservation,
                            }),
                        )
                    } else if let Some(ref p) = proc_opt {
                        let mut meta = p.meta.lock().map_err(|_| {
                            BrokerError::Runtime("Worker meta lock poisoned".to_owned())
                        })?;
                        if meta.references >= MAX_REFS_PER_SERVICE {
                            return Err(BrokerError::InvalidArgument(
                                "Shared service client limit".to_owned(),
                            ));
                        }
                        meta.references += 1;
                        let lease = random_hex_16()?;
                        let ticket = if op == "open_service_for_start" {
                            if guard.next_start_ticket == i64::MAX {
                                meta.references -= 1;
                                return Err(BrokerError::Runtime(
                                    "Service start ticket limit".to_owned(),
                                ));
                            }
                            guard.next_start_ticket += 1;
                            let t = guard.next_start_ticket;
                            let stop_tok = meta.restart_stop_token;
                            drop(meta);
                            guard.start_tickets.insert(
                                t,
                                StartTicketEntry {
                                    session_id,
                                    lease: lease.clone(),
                                    worker_id: p.id,
                                    stop_token: stop_tok,
                                },
                            );
                            Some(t)
                        } else {
                            None
                        };
                        (
                            WaitReason::None,
                            Some(LoopResult::Ready {
                                service,
                                restart_cancelled,
                                process_opt: Some(Arc::clone(p)),
                                lease_opt: Some(lease),
                                ticket_opt: ticket,
                            }),
                        )
                    } else {
                        (
                            WaitReason::None,
                            Some(LoopResult::Ready {
                                service,
                                restart_cancelled,
                                process_opt: None,
                                lease_opt: None,
                                ticket_opt: None,
                            }),
                        )
                    }
                }
            }
        };

        if let Some(res) = outcome {
            break res;
        }
        let now = Instant::now();
        if now >= deadline_20s {
            let msg = match wait_reason {
                WaitReason::Restart => "Service restart admission deadline",
                WaitReason::Spawning | WaitReason::None => "Service spawn admission deadline",
            };
            return Err(BrokerError::Runtime(msg.to_owned()));
        }
        let _ = tokio::time::timeout_at(deadline_20s, notified).await;
    };

    let (service, restart_cancelled, process_opt, lease_opt, ticket_opt) = match loop_res {
        LoopResult::Ready {
            service,
            restart_cancelled,
            process_opt,
            lease_opt,
            ticket_opt,
        } => (
            service,
            restart_cancelled,
            process_opt,
            lease_opt,
            ticket_opt,
        ),
        LoopResult::NeedSpawn {
            service,
            key,
            restart_cancelled,
            mut reservation,
        } => {
            let last_sid = Arc::new(AtomicU64::new(0));
            let sid_cap = Arc::clone(&last_sid);
            let sid_abort = Arc::clone(&last_sid);
            let inner_open = Arc::clone(inner);
            let inner_abort = Arc::clone(inner);
            let open_cb = move |p: &str, s: &str, wid: Option<u64>, pn: Option<&str>| {
                let w_info = wid.map(|id| (id, p, s));
                let (sid, stream) = inner_open.open_session_internal(p, s, w_info, pn)?;
                sid_cap.store(sid, Ordering::Release);
                Ok(stream)
            };
            let abort_cb = move || {
                inner_abort.abort_session(sid_abort.load(Ordering::Acquire));
            };
            let spawned = ServiceProcess::spawn_service_with_abort(
                &inner.registry,
                &*inner.spawner,
                &open_cb,
                abort_cb,
                service.clone(),
            )?;

            let mut discard_spawned: Option<Arc<ServiceProcess>> = None;
            let mut deferred_err: Option<BrokerError> = None;
            let post = {
                let mut guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                guard.spawning_targets.remove(&key);
                reservation.disarm();
                inner.ready.notify_waiters();

                if guard.closed {
                    discard_spawned = Some(spawned);
                    (None, None, None)
                } else {
                    let mut revalidated = Ok(());
                    if let Err(err) = resolve_service_like_unlocked_note(
                        inner, &guard, identity, obj,
                    )
                    .and_then(|cur| {
                        if cur != service || guard.has_pending_retirement_for(&key.0) {
                            Err(BrokerError::Permission(
                                "Service changed or unavailable during launch".to_owned(),
                            ))
                        } else {
                            Ok(())
                        }
                    }) {
                        revalidated = Err(err);
                    }

                    if let Err(err) = revalidated {
                        discard_spawned = Some(spawned);
                        deferred_err = Some(err);
                        (None, None, None)
                    } else if let Some(existing) =
                        guard.targets.get(&key).filter(|p| p.is_alive()).cloned()
                    {
                        discard_spawned = Some(spawned);
                        let mut meta = existing.meta.lock().map_err(|_| {
                            BrokerError::Runtime("Worker meta lock poisoned".to_owned())
                        })?;
                        if meta.references >= MAX_REFS_PER_SERVICE {
                            deferred_err = Some(BrokerError::InvalidArgument(
                                "Shared service client limit".to_owned(),
                            ));
                            (None, None, None)
                        } else {
                            meta.references += 1;
                            let lease = random_hex_16()?;
                            if op == "open_service_for_start" {
                                if guard.next_start_ticket == i64::MAX {
                                    meta.references -= 1;
                                    deferred_err = Some(BrokerError::Runtime(
                                        "Service start ticket limit".to_owned(),
                                    ));
                                    (None, None, None)
                                } else {
                                    guard.next_start_ticket += 1;
                                    let t = guard.next_start_ticket;
                                    let stop_tok = meta.restart_stop_token;
                                    drop(meta);
                                    guard.start_tickets.insert(
                                        t,
                                        StartTicketEntry {
                                            session_id,
                                            lease: lease.clone(),
                                            worker_id: existing.id,
                                            stop_token: stop_tok,
                                        },
                                    );
                                    (Some(existing), Some(lease), Some(t))
                                }
                            } else {
                                drop(meta);
                                (Some(existing), Some(lease), None)
                            }
                        }
                    } else if guard.active_process_count() >= MAX_BACKGROUND_PROCESSES {
                        discard_spawned = Some(spawned);
                        deferred_err = Some(BrokerError::InvalidArgument(
                            "Service process limit".to_owned(),
                        ));
                        (None, None, None)
                    } else {
                        guard.targets.insert(key.clone(), Arc::clone(&spawned));
                        guard
                            .processes
                            .insert(spawned.id, BrokerWorker::Service(Arc::clone(&spawned)));
                        let mut meta = spawned.meta.lock().map_err(|_| {
                            BrokerError::Runtime("Worker meta lock poisoned".to_owned())
                        })?;
                        meta.references += 1;
                        let lease = random_hex_16()?;
                        if op == "open_service_for_start" {
                            if guard.next_start_ticket == i64::MAX {
                                meta.references -= 1;
                                drop(meta);
                                guard.targets.remove(&key);
                                guard.processes.remove(&spawned.id);
                                discard_spawned = Some(spawned);
                                deferred_err = Some(BrokerError::Runtime(
                                    "Service start ticket limit".to_owned(),
                                ));
                                (None, None, None)
                            } else {
                                guard.next_start_ticket += 1;
                                let t = guard.next_start_ticket;
                                let stop_tok = meta.restart_stop_token;
                                drop(meta);
                                guard.start_tickets.insert(
                                    t,
                                    StartTicketEntry {
                                        session_id,
                                        lease: lease.clone(),
                                        worker_id: spawned.id,
                                        stop_token: stop_tok,
                                    },
                                );
                                (Some(spawned), Some(lease), Some(t))
                            }
                        } else {
                            drop(meta);
                            (Some(spawned), Some(lease), None)
                        }
                    }
                }
            };

            if let Some(dup) = discard_spawned {
                let _ = dup.close_arc().await;
            }
            if let Some(err) = deferred_err {
                return Err(err);
            }
            (service, restart_cancelled, post.0, post.1, post.2)
        }
    };

    let Some(proc_ref) = process_opt else {
        if matches!(op, "open_existing_service" | "open_service_for_stop") {
            let mut reply = json!({"ok": true, "service": service, "absent": true});
            if op == "open_service_for_stop" && restart_cancelled {
                reply["restart_cancelled"] = Value::Bool(true);
            }
            return ok_reply(reply);
        }
        return Err(BrokerError::Closed("Broker closed".to_owned()));
    };

    let lease = lease_opt.unwrap_or_default();
    let worker = BrokerWorker::Service(Arc::clone(&proc_ref));
    locals.owned.insert(lease.clone(), worker.clone());

    let ep_res: Result<StdUnixStream> = async {
        if matches!(op, "open_authenticator" | "open_add_account") {
            let acc_type = obj["type"].as_str().unwrap_or("");
            let ep = if op == "open_add_account" {
                proc_ref
                    .open_add_account_endpoint(identity.uid, &identity.package, acc_type)
                    .await?
            } else {
                proc_ref.open_authenticator_endpoint(identity.uid).await?
            };
            let valid = {
                let guard = inner
                    .state
                    .lock()
                    .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
                !guard.closed
                    && !proc_ref.is_closed()
                    && resolve_service_like_unlocked_note(inner, &guard, identity, obj)? == service
            };
            if !valid {
                shutdown_fd(ep.as_fd());
                return Err(BrokerError::Permission(
                    "Authenticator admission revoked".to_owned(),
                ));
            }
            let dup = dup_std_stream(&ep)?;
            locals.authenticator_channels.insert(lease.clone(), dup);
            Ok(ep)
        } else if let Some(ticket) = ticket_opt {
            proc_ref.open_start_endpoint(identity.uid, ticket).await
        } else {
            proc_ref.open_endpoint(identity.uid).await
        }
    }
    .await;

    match ep_res {
        Ok(ep) => ok_fd(
            json!({"ok": true, "service": service, "lease": lease}),
            OwnedFd::from(ep),
        ),
        Err(err) => {
            locals.revoke_authenticator(&lease);
            locals.owned.remove(&lease);
            revoke_start_tickets(inner, session_id, Some(&lease));
            inner.release_worker(&worker).await;
            Err(err)
        }
    }
}

fn resolve_service_like_unlocked_note(
    inner: &BrokerInner,
    guard: &crate::server::BrokerState,
    identity: &Identity,
    obj: &Map<String, Value>,
) -> Result<Value> {
    let op = obj.get("op").and_then(Value::as_str).unwrap_or("");
    let target_pkg = obj.get("package").and_then(Value::as_str);
    if guard.quiesced.contains(&identity.package)
        || target_pkg.is_some_and(|p| guard.quiesced.contains(p))
    {
        return Err(BrokerError::Permission(
            "Package is quiesced for update".to_owned(),
        ));
    }
    if matches!(op, "open_authenticator" | "open_add_account") {
        let expected_uid = strict_i64(&obj["expected_uid"], "Invalid authenticator generation")?;
        let expected_sha = obj["expected_sha256"].as_str().unwrap_or("");
        let acc_type = obj["type"].as_str().unwrap_or("");
        let result = if op == "open_add_account" {
            inner.registry.resolve_add_account(
                i64::from(identity.uid),
                &identity.sha256,
                acc_type,
            )?
        } else {
            inner.registry.resolve_authenticator(
                i64::from(identity.uid),
                &identity.sha256,
                acc_type,
            )?
        };
        let res_pkg = result["package"].as_str().unwrap_or("");
        if guard.quiesced.contains(&identity.package) || guard.quiesced.contains(res_pkg) {
            return Err(BrokerError::Permission(
                "Authenticator caller or owner unavailable".to_owned(),
            ));
        }
        if result["uid"].as_i64() != Some(expected_uid)
            || result["apk_sha256"].as_str() != Some(expected_sha)
        {
            return Err(BrokerError::Permission(
                "Authenticator generation changed".to_owned(),
            ));
        }
        return Ok(json!({
            "package": result["package"],
            "uid": result["uid"],
            "apk_sha256": result["apk_sha256"],
            "component": result["component"],
            "process": result["process"],
        }));
    }
    let pkg = obj["package"].as_str().unwrap_or("");
    let comp = obj["component"].as_str().unwrap_or("");
    let auth = inner.registry.authorize_service(
        i64::from(identity.uid),
        pkg,
        comp,
        Some(&identity.sha256),
    )?;
    Ok(build_job_service_summary(
        &auth.package,
        auth.uid,
        &auth.apk_sha256,
        &auth.service,
    ))
}

async fn handle_job_op(
    inner: &Arc<BrokerInner>,
    identity: &Identity,
    request: &Value,
) -> Result<Value> {
    let (op, job_id_opt) = crate::jobs::parse_job_request_fields(request)?;
    let obj = request
        .as_object()
        .ok_or_else(|| BrokerError::InvalidArgument("Invalid persisted job request".to_owned()))?;
    let uid = i64::from(identity.uid);
    let sha = &identity.sha256;

    enum Mutation {
        ImmediateReply(Value),
        Teardown {
            reply: Value,
            job_id: Option<i32>,
            revision: Option<String>,
            canceled_claims: BTreeSet<String>,
            obsolete: Vec<Arc<crate::jobs::worker::JobDispatch>>,
        },
    }

    let mutation = {
        let guard = inner
            .state
            .lock()
            .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
        if guard.closed || guard.quiesced.contains(&identity.package) {
            return Err(BrokerError::Permission("Job caller unavailable".to_owned()));
        }
        let store = JobStore::new(&inner.registry);
        match op {
            "list_job_ids" => {
                let jobs = store.listing(uid, sha)?;
                let ids: Vec<i32> = jobs.into_iter().map(|j| j.id).collect();
                Mutation::ImmediateReply(json!({"ok": true, "ids": ids}))
            }
            "get_job" => {
                let target_id = job_id_opt.unwrap_or(0);
                let jobs = store.listing(uid, sha)?;
                let def = jobs
                    .into_iter()
                    .find(|j| j.id == target_id)
                    .map(|j| j.definition_json)
                    .unwrap_or(Value::Null);
                Mutation::ImmediateReply(json!({"ok": true, "definition": def}))
            }
            "enqueue_job" | "schedule_job" => {
                let stored = if op == "enqueue_job" {
                    let payload = crate::jobs::decode_job_work_payload(&obj["payload"])?;
                    store
                        .work_enqueue(uid, sha, &obj["definition"], &payload)?
                        .0
                } else {
                    store.put(uid, sha, &obj["definition"], true)?
                };
                let obsolete: Vec<_> = guard
                    .job_dispatches
                    .values()
                    .filter(|run| {
                        run.claim.owner_uid == uid
                            && run.claim.id == stored.id
                            && run.claim.apk_sha256 == *sha
                            && run.claim.revision != stored.revision
                    })
                    .cloned()
                    .collect();
                Mutation::Teardown {
                    reply: json!({"ok": true, "revision": &stored.revision}),
                    job_id: Some(stored.id),
                    revision: Some(stored.revision),
                    canceled_claims: BTreeSet::new(),
                    obsolete,
                }
            }
            "cancel_job" => {
                let target_id = job_id_opt.unwrap_or(0);
                let removed = store.cancel(uid, sha, target_id, None)?;
                let obsolete: Vec<_> = guard
                    .job_dispatches
                    .values()
                    .filter(|run| {
                        run.claim.owner_uid == uid
                            && run.claim.id == target_id
                            && run.claim.apk_sha256 == *sha
                    })
                    .cloned()
                    .collect();
                Mutation::Teardown {
                    reply: json!({"ok": true, "removed": removed}),
                    job_id: Some(target_id),
                    revision: None,
                    canceled_claims: BTreeSet::new(),
                    obsolete,
                }
            }
            "cancel_all_jobs" => {
                let (removed, canceled_claims) = store.cancel_all(uid, sha)?;
                let obsolete: Vec<_> = guard
                    .job_dispatches
                    .values()
                    .filter(|run| {
                        run.claim.owner_uid == uid && canceled_claims.contains(&run.claim.token)
                    })
                    .cloned()
                    .collect();
                Mutation::Teardown {
                    reply: json!({"ok": true, "removed": removed}),
                    job_id: None,
                    revision: None,
                    canceled_claims,
                    obsolete,
                }
            }
            _ => {
                return Err(BrokerError::InvalidArgument(
                    "Invalid persisted job request".to_owned(),
                ));
            }
        }
    };

    match mutation {
        Mutation::ImmediateReply(r) => Ok(r),
        Mutation::Teardown {
            mut reply,
            job_id,
            revision,
            canceled_claims,
            obsolete,
        } => {
            let pending = crate::jobs::finalize_obsolete_dispatches(
                &inner.registry,
                uid,
                op,
                job_id,
                revision.as_deref(),
                &canceled_claims,
                obsolete,
            )
            .await;
            reply["cleanup_pending"] = Value::Bool(pending);
            Ok(reply)
        }
    }
}

/// Executes crash-recovery restart for a sticky or redelivery service (`service_broker.py:674-731`).
pub async fn run_service_restart(inner: Arc<BrokerInner>, pending: PendingRestart) {
    let old = Arc::clone(&pending.old_worker);
    let key = old.key.clone();
    let restart_id = pending.restart_id;

    let _ = old.close_arc().await;

    let delay = RESTART_DELAYS[pending.attempt - 1];
    let deadline = Instant::now() + delay;
    loop {
        let notified = inner.ready.notified();
        let still_pending = inner.state.lock().is_ok_and(|g| {
            !g.closed
                && g.service_restarts
                    .get(&key)
                    .is_some_and(|p| p.restart_id == restart_id)
        });
        if !still_pending {
            break;
        }
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let _ = tokio::time::timeout_at(deadline, notified).await;
    }

    struct RestartPrep {
        svc: Value,
        frame: Option<Vec<u8>>,
        max_sid: Option<i32>,
        reservation: SpawnReservation,
    }
    let prep: Option<RestartPrep> = {
        let mut guard = match inner.state.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        let still_pending = !guard.closed
            && guard
                .service_restarts
                .get(&key)
                .is_some_and(|p| p.restart_id == restart_id);
        let old_suppressed = old.meta.lock().is_ok_and(|m| m.restart_suppressed);
        if !still_pending
            || old_suppressed
            || guard.quiesced.contains(&pending.identity.package)
            || guard.targets.contains_key(&key)
            || guard.spawning_targets.contains(&key)
            || guard.has_pending_retirement_for(&pending.identity.package)
            || guard.active_process_count() >= MAX_BACKGROUND_PROCESSES
        {
            None
        } else {
            let auth = inner.registry.authorize_service(
                i64::from(pending.identity.uid),
                &pending.identity.package,
                &key.2,
                Some(&pending.identity.sha256),
            );
            match auth {
                Ok(a) => {
                    let svc =
                        build_job_service_summary(&a.package, a.uid, &a.apk_sha256, &a.service);
                    if svc != old.service {
                        None
                    } else {
                        guard.spawning_targets.insert(key.clone());
                        let reservation = SpawnReservation {
                            inner: Arc::clone(&inner),
                            key: Some(key.clone()),
                        };
                        let old_meta = old.meta.lock().ok();
                        let (frame, max_sid) = match old_meta {
                            Some(ref m) if m.restart_mode == Some(3) => {
                                let max_id = m.start_state.intents.keys().copied().max();
                                (m.start_state.restart_frame().ok(), max_id)
                            }
                            _ => (None, None),
                        };
                        Some(RestartPrep {
                            svc,
                            frame,
                            max_sid,
                            reservation,
                        })
                    }
                }
                Err(_) => None,
            }
        }
    };

    let mut replacement_opt: Option<Arc<ServiceProcess>> = None;
    let outcome: Result<()> = async {
        let Some(RestartPrep {
            svc,
            frame: frame_opt,
            max_sid,
            mut reservation,
        }) = prep
        else {
            return Ok(());
        };
        let last_sid = Arc::new(AtomicU64::new(0));
        let sid_cap = Arc::clone(&last_sid);
        let sid_abort = Arc::clone(&last_sid);
        let inner_open = Arc::clone(&inner);
        let inner_abort = Arc::clone(&inner);
        let open_cb = move |p: &str, s: &str, wid: Option<u64>, pn: Option<&str>| {
            let w_info = wid.map(|id| (id, p, s));
            let (sid, stream) = inner_open.open_session_internal(p, s, w_info, pn)?;
            sid_cap.store(sid, Ordering::Release);
            Ok(stream)
        };
        let abort_cb = move || {
            inner_abort.abort_session(sid_abort.load(Ordering::Acquire));
        };
        let replacement = ServiceProcess::spawn_service_with_abort(
            &inner.registry,
            &*inner.spawner,
            &open_cb,
            abort_cb,
            svc,
        )?;
        if let Ok(mut meta) = replacement.meta.lock() {
            meta.restart_attempt = pending.attempt;
            if let Some(max_id) = max_sid {
                meta.last_accepted_start_id = max_id;
            }
        }
        let aborted = {
            let mut guard = inner
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("Broker lock poisoned".to_owned()))?;
            guard.spawning_targets.remove(&key);
            reservation.disarm();
            inner.ready.notify_waiters();
            if guard.closed
                || !guard
                    .service_restarts
                    .get(&key)
                    .is_some_and(|p| p.restart_id == restart_id)
                || guard.targets.contains_key(&key)
                || guard.active_process_count() >= MAX_BACKGROUND_PROCESSES
            {
                true
            } else {
                guard.targets.insert(key.clone(), Arc::clone(&replacement));
                guard.processes.insert(
                    replacement.id,
                    BrokerWorker::Service(Arc::clone(&replacement)),
                );
                guard.service_restarts.remove(&key);
                false
            }
        };
        if aborted {
            let _ = replacement.close_arc().await;
            return Ok(());
        }
        replacement_opt = Some(Arc::clone(&replacement));

        match frame_opt {
            None => replacement.restart_sticky().await?,
            Some(frame) => replacement.restart_redelivery(frame).await?,
        }
        Ok(())
    }
    .await;

    if outcome.is_err()
        && let Some(rep) = replacement_opt
    {
        if let Ok(mut meta) = rep.meta.lock() {
            meta.restart_suppressed = true;
        }
        if let Ok(mut guard) = inner.state.lock() {
            if guard.targets.get(&key).is_some_and(|t| t.id == rep.id) {
                guard.targets.remove(&key);
            }
            guard.processes.remove(&rep.id);
        }
        let _ = rep.close_arc().await;
    }

    if let Ok(mut guard) = inner.state.lock() {
        if guard
            .service_restarts
            .get(&key)
            .is_some_and(|p| p.restart_id == restart_id)
        {
            guard.service_restarts.remove(&key);
        }
        guard.restart_tasks.remove(&restart_id);
        inner.ready.notify_waiters();
    }
}
