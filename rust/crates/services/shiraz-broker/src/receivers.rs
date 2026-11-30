// SPDX-License-Identifier: GPL-3.0-only
//! Broadcast receivers: `DynamicReceivers`, `ReceiverProcess`, and `LiveReceiverDelivery`
//! (`dynamic_receivers.py`, `receiver_process.py`, `live_receiver.py`).

use std::collections::{BTreeSet, HashMap};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream as StdUnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};
use shiraz_registry::{DynamicReceiverCandidate, IntentFilterQuery, PackageLease, PackageRegistry};
use shiraz_types::is_valid_java_name;
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;

use crate::error::{BrokerError, Result};
use crate::ipc::{
    DEFAULT_MAX_FRAME, Identity, MAX_PAYLOAD_BYTES, dup_std_stream, into_tokio_stream,
    is_lower_hex, random_hex_16, read_packet_async, read_payload_async, shutdown_fd,
    socketpair_cloexec, write_packet_async, write_payload_async, write_payload_sync,
};
use crate::services::{ServiceProcess, SessionOpenFn, WorkerSpawner, next_worker_id};

pub const MAX_DYNAMIC_REGS_PER_SESSION: usize = 1024;
pub const MAX_DYNAMIC_UNIQUE_RECEIVERS: usize = 256;
pub const MAX_DYNAMIC_BYTES_PER_SESSION: usize = 262_144;
pub const MAX_DYNAMIC_REG_BYTES: usize = 32_768;
pub const MAX_DYNAMIC_QUERY_FANOUT: usize = 256;
pub const MAX_BROKER_REPLY_BYTES: usize = 60_000;
pub const RECEIVER_LIFETIME: Duration = Duration::from_secs(30);

fn strict_i64(val: &Value, msg: &str) -> Result<i64> {
    if val.is_boolean() || val.is_f64() {
        return Err(BrokerError::InvalidArgument(msg.to_owned()));
    }
    val.as_i64()
        .ok_or_else(|| BrokerError::InvalidArgument(msg.to_owned()))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DynamicFilter {
    pub action: Vec<String>,
    pub category: Vec<String>,
    pub mime: Vec<String>,
    pub scheme: Vec<String>,
    pub priority: i32,
}

impl DynamicFilter {
    pub fn matches(&self, action: &str, query: &IntentFilterQuery) -> bool {
        if !self.action.iter().any(|a| a == action) {
            return false;
        }
        let rule_json = json!({
            "action": &self.action,
            "category": &self.category,
            "mime": &self.mime,
            "scheme": &self.scheme,
            "priority": self.priority,
        });
        query.matches(&rule_json)
    }
}

#[derive(Debug, Clone)]
pub struct DynamicRegistration {
    pub receiver: String,
    pub filter: DynamicFilter,
    pub permission: Option<String>,
    pub flags: i64,
    pub size_bytes: usize,
}

/// Validates `register_dynamic_receiver` request (`dynamic_receivers.py:9-61`).
pub fn validate_dynamic_registration(request: &Value) -> Result<DynamicRegistration> {
    let obj = request.as_object().ok_or_else(|| {
        BrokerError::InvalidArgument("Invalid dynamic receiver registration fields".to_owned())
    })?;
    let actual: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
    if actual != BTreeSet::from(["op", "receiver", "filter", "permission", "flags"]) {
        return Err(BrokerError::InvalidArgument(
            "Invalid dynamic receiver registration fields".to_owned(),
        ));
    }

    let receiver = obj["receiver"].as_str().ok_or_else(|| {
        BrokerError::InvalidArgument("Invalid dynamic receiver identity".to_owned())
    })?;
    if !is_lower_hex(receiver, 32) {
        return Err(BrokerError::InvalidArgument(
            "Invalid dynamic receiver identity".to_owned(),
        ));
    }

    let permission = if obj["permission"].is_null() {
        None
    } else {
        let p = obj["permission"].as_str().ok_or_else(|| {
            BrokerError::InvalidArgument("Invalid dynamic receiver permission".to_owned())
        })?;
        if p.len() > 1024 || !is_valid_java_name(p) {
            return Err(BrokerError::InvalidArgument(
                "Invalid dynamic receiver permission".to_owned(),
            ));
        }
        Some(p.to_owned())
    };

    let flags = strict_i64(&obj["flags"], "Invalid dynamic receiver flags")?;
    if (flags & !7) != 0 || (flags & 6) == 6 || (flags & 5) == 5 {
        return Err(BrokerError::InvalidArgument(
            "Invalid dynamic receiver flags".to_owned(),
        ));
    }

    let filter_obj = obj["filter"].as_object().ok_or_else(|| {
        BrokerError::InvalidArgument("Unsupported dynamic receiver filter fields".to_owned())
    })?;
    let filter_keys: BTreeSet<&str> = filter_obj.keys().map(String::as_str).collect();
    if filter_keys != BTreeSet::from(["action", "category", "mime", "scheme", "priority"]) {
        return Err(BrokerError::InvalidArgument(
            "Unsupported dynamic receiver filter fields".to_owned(),
        ));
    }

    let prio_i64 = strict_i64(&filter_obj["priority"], "Invalid dynamic receiver priority")?;
    let priority = i32::try_from(prio_i64).map_err(|_| {
        BrokerError::InvalidArgument("Invalid dynamic receiver priority".to_owned())
    })?;

    let parse_str_list = |key: &str| -> Result<Vec<String>> {
        let arr = filter_obj[key].as_array().ok_or_else(|| {
            BrokerError::InvalidArgument("Invalid dynamic receiver filter values".to_owned())
        })?;
        if arr.len() > 128 {
            return Err(BrokerError::InvalidArgument(
                "Invalid dynamic receiver filter values".to_owned(),
            ));
        }
        let mut out = Vec::with_capacity(arr.len());
        let mut seen = BTreeSet::new();
        for item in arr {
            let s = item.as_str().ok_or_else(|| {
                BrokerError::InvalidArgument("Invalid dynamic receiver filter values".to_owned())
            })?;
            let chars = s.chars().count();
            if !(1..=4096).contains(&chars) {
                return Err(BrokerError::InvalidArgument(
                    "Invalid dynamic receiver filter values".to_owned(),
                ));
            }
            if !seen.insert(s) {
                return Err(BrokerError::InvalidArgument(
                    "Duplicate dynamic receiver filter values".to_owned(),
                ));
            }
            out.push(s.to_owned());
        }
        Ok(out)
    };

    let action = parse_str_list("action")?;
    let category = parse_str_list("category")?;
    let mime = parse_str_list("mime")?;
    let scheme = parse_str_list("scheme")?;

    for m in &mime {
        let mut parts = m.split('/');
        let p0 = parts.next().unwrap_or("");
        let p1 = parts.next().unwrap_or("");
        if parts.next().is_some()
            || p0.is_empty()
            || p1.is_empty()
            || (p0.contains('*') && m != "*/*")
            || (p1.contains('*') && p1 != "*")
        {
            return Err(BrokerError::InvalidArgument(
                "Invalid dynamic receiver MIME type".to_owned(),
            ));
        }
    }

    let encoded_len = crate::ipc::to_python_compact_json_ascii(request)?.len();
    if encoded_len > MAX_DYNAMIC_REG_BYTES {
        return Err(BrokerError::InvalidArgument(
            "Dynamic receiver registration byte limit".to_owned(),
        ));
    }

    Ok(DynamicRegistration {
        receiver: receiver.to_owned(),
        filter: DynamicFilter {
            action,
            category,
            mime,
            scheme,
            priority,
        },
        permission,
        flags,
        size_bytes: encoded_len,
    })
}

/// Validates and parses an `IntentFilterQuery` from dynamic/static receiver or service queries.
pub fn parse_intent_filter_query(obj: &Map<String, Value>) -> Result<IntentFilterQuery> {
    let mime = match obj.get("mime") {
        None => None,
        Some(Value::Null) => None,
        Some(Value::String(s)) => {
            if s.chars().count() > 4096 {
                return Err(BrokerError::InvalidArgument(
                    "Invalid service intent data".to_owned(),
                ));
            }
            Some(s.clone())
        }
        Some(_) => {
            return Err(BrokerError::InvalidArgument(
                "Invalid service intent data".to_owned(),
            ));
        }
    };
    let scheme = match obj.get("scheme") {
        None => None,
        Some(Value::Null) => None,
        Some(Value::String(s)) => {
            if s.chars().count() > 4096 {
                return Err(BrokerError::InvalidArgument(
                    "Invalid service intent data".to_owned(),
                ));
            }
            Some(s.clone())
        }
        Some(_) => {
            return Err(BrokerError::InvalidArgument(
                "Invalid service intent data".to_owned(),
            ));
        }
    };
    let has_data = match obj.get("has_data") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => {
            return Err(BrokerError::InvalidArgument(
                "Invalid service intent data presence".to_owned(),
            ));
        }
    };
    let categories = match obj.get("categories") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => {
            if arr.len() > 128 {
                return Err(BrokerError::InvalidArgument(
                    "Invalid service intent categories".to_owned(),
                ));
            }
            let mut out = Vec::with_capacity(arr.len());
            for v in arr {
                let s = v.as_str().ok_or_else(|| {
                    BrokerError::InvalidArgument("Invalid service intent categories".to_owned())
                })?;
                if s.is_empty() || s.chars().count() > 4096 {
                    return Err(BrokerError::InvalidArgument(
                        "Invalid service intent categories".to_owned(),
                    ));
                }
                out.push(s.to_owned());
            }
            out
        }
        Some(_) => {
            return Err(BrokerError::InvalidArgument(
                "Invalid service intent categories".to_owned(),
            ));
        }
    };
    let q = IntentFilterQuery {
        mime,
        scheme,
        has_data,
        categories,
    };
    q.validate()?;
    Ok(q)
}

/// Per-session store of registered dynamic receivers (`service_broker.py:489-651`).
#[derive(Debug, Default)]
pub struct DynamicReceiverTable {
    sessions: HashMap<u64, HashMap<String, DynamicRegistration>>,
}

impl DynamicReceiverTable {
    pub fn register(&mut self, session_id: u64, reg: DynamicRegistration) -> Result<String> {
        let regs = self.sessions.entry(session_id).or_default();
        let owners: BTreeSet<&str> = regs.values().map(|r| r.receiver.as_str()).collect();
        let total_bytes: usize = regs.values().map(|r| r.size_bytes).sum();
        if regs.len() >= MAX_DYNAMIC_REGS_PER_SESSION
            || (!owners.contains(reg.receiver.as_str())
                && owners.len() >= MAX_DYNAMIC_UNIQUE_RECEIVERS)
            || total_bytes + reg.size_bytes > MAX_DYNAMIC_BYTES_PER_SESSION
        {
            return Err(BrokerError::InvalidArgument(
                "Dynamic receiver session capacity".to_owned(),
            ));
        }
        let token = random_hex_16()?;
        regs.insert(token.clone(), reg);
        Ok(token)
    }

    pub fn unregister(&mut self, session_id: u64, receiver: &str) -> Result<()> {
        let regs = self.sessions.get_mut(&session_id).ok_or_else(|| {
            BrokerError::InvalidArgument("Unknown session dynamic receiver".to_owned())
        })?;
        let tokens: Vec<String> = regs
            .iter()
            .filter(|&(_, r)| r.receiver == receiver)
            .map(|(tok, _)| tok.clone())
            .collect();
        if tokens.is_empty() {
            return Err(BrokerError::InvalidArgument(
                "Unknown session dynamic receiver".to_owned(),
            ));
        }
        for tok in tokens {
            regs.remove(&tok);
        }
        if regs.is_empty() {
            self.sessions.remove(&session_id);
        }
        Ok(())
    }

    pub fn remove_session(&mut self, session_id: u64) {
        self.sessions.remove(&session_id);
    }

    pub fn has_registration(&self, session_id: u64, token: &str) -> bool {
        self.sessions
            .get(&session_id)
            .is_some_and(|regs| regs.contains_key(token))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn query(
        &self,
        registry: &PackageRegistry,
        caller_session: u64,
        caller: &Identity,
        identities: &HashMap<u64, Identity>,
        live_processes: &HashMap<(String, String, String), u64>,
        quiesced: &BTreeSet<String>,
        action: &str,
        target_package: Option<&str>,
        query: &IntentFilterQuery,
        recipient_permission: Option<&str>,
    ) -> Result<Vec<Value>> {
        let mut candidates: Vec<DynamicReceiverCandidate> = Vec::new();
        for (&owner_sid, regs) in &self.sessions {
            if owner_sid == caller_session {
                continue;
            }
            let Some(target) = identities.get(&owner_sid) else {
                continue;
            };
            if quiesced.contains(&target.package) {
                continue;
            }
            if let Some(pkg) = target_package
                && target.package != pkg
            {
                continue;
            }
            let Some(ref proc_name) = target.process_name else {
                continue;
            };
            let live_key = (
                target.package.clone(),
                target.sha256.clone(),
                proc_name.clone(),
            );
            if live_processes.get(&live_key).copied() != Some(owner_sid) {
                continue;
            }
            for (token, reg) in regs {
                if !reg.filter.matches(action, query) {
                    continue;
                }
                let mut extra = Map::new();
                extra.insert("process".to_owned(), Value::String(proc_name.clone()));
                extra.insert("receiver".to_owned(), Value::String(reg.receiver.clone()));
                extra.insert("registration".to_owned(), Value::String(token.clone()));
                extra.insert(
                    "priority".to_owned(),
                    Value::Number(reg.filter.priority.into()),
                );
                candidates.push(DynamicReceiverCandidate {
                    package: target.package.clone(),
                    uid: i64::from(target.uid),
                    apk_sha256: target.sha256.clone(),
                    flags: reg.flags,
                    permission: reg.permission.clone(),
                    extra,
                });
            }
        }

        let mut allowed = registry.filter_dynamic_receivers(
            i64::from(caller.uid),
            &caller.sha256,
            &candidates,
            recipient_permission,
        )?;

        allowed.sort_by(|a, b| {
            let pa = a.extra.get("priority").and_then(Value::as_i64).unwrap_or(0);
            let pb = b.extra.get("priority").and_then(Value::as_i64).unwrap_or(0);
            let ra = a
                .extra
                .get("registration")
                .and_then(Value::as_str)
                .unwrap_or("");
            let rb = b
                .extra
                .get("registration")
                .and_then(Value::as_str)
                .unwrap_or("");
            pb.cmp(&pa).then_with(|| ra.cmp(rb))
        });

        let mut seen_owners = BTreeSet::new();
        let mut chosen = Vec::new();
        for item in allowed {
            let proc_name = item
                .extra
                .get("process")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let receiver_id = item
                .extra
                .get("receiver")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let key = (
                item.package.clone(),
                item.apk_sha256.clone(),
                proc_name.clone(),
                receiver_id.clone(),
            );
            if !seen_owners.insert(key) {
                continue;
            }
            let registration = item
                .extra
                .get("registration")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let priority = item
                .extra
                .get("priority")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            chosen.push(json!({
                "package": item.package,
                "uid": item.uid,
                "apk_sha256": item.apk_sha256,
                "process": proc_name,
                "receiver": receiver_id,
                "registration": registration,
                "priority": priority,
            }));
        }

        if chosen.len() > MAX_DYNAMIC_QUERY_FANOUT
            || serde_json::to_vec(&json!({"ok": true, "receivers": &chosen}))?.len()
                > MAX_BROKER_REPLY_BYTES
        {
            return Err(BrokerError::InvalidArgument(
                "Dynamic receiver query fanout limit".to_owned(),
            ));
        }
        Ok(chosen)
    }
}

/// One-shot receiver worker (`receiver_process.py`).
pub struct ReceiverProcess {
    pub inner: Arc<ServiceProcess>,
    pub caller_uid: u32,
}

impl ReceiverProcess {
    pub fn spawn(
        registry: &PackageRegistry,
        spawner: &dyn WorkerSpawner,
        open_session: &SessionOpenFn,
        receiver: Value,
        caller_uid: u32,
        reauthorize: impl FnOnce() -> Result<Value>,
    ) -> Result<Arc<Self>> {
        Self::spawn_with_abort(
            registry,
            spawner,
            open_session,
            || {},
            receiver,
            caller_uid,
            reauthorize,
        )
    }

    pub fn spawn_with_abort(
        registry: &PackageRegistry,
        spawner: &dyn WorkerSpawner,
        open_session: &SessionOpenFn,
        abort_session: impl FnOnce(),
        receiver: Value,
        caller_uid: u32,
        reauthorize: impl FnOnce() -> Result<Value>,
    ) -> Result<Arc<Self>> {
        let receiver_expected = receiver.clone();
        let inner = ServiceProcess::spawn_inner(
            registry,
            spawner,
            open_session,
            abort_session,
            receiver,
            "receiver",
            "shiraz.receiver_worker",
            Some(RECEIVER_LIFETIME),
            false,
            None,
            None,
            || {
                let current = reauthorize()?;
                if current != receiver_expected {
                    return Err(BrokerError::Permission(
                        "Receiver identity changed before launch".to_owned(),
                    ));
                }
                Ok(())
            },
        )?;
        Ok(Arc::new(Self { inner, caller_uid }))
    }

    pub fn open_endpoint(&self, caller_uid: u32) -> Result<StdUnixStream> {
        if caller_uid != self.caller_uid {
            return Err(BrokerError::Permission(
                "Receiver caller identity mismatch".to_owned(),
            ));
        }
        if self.inner.is_closed() {
            return Err(BrokerError::InvalidArgument(
                "Receiver worker already exited".to_owned(),
            ));
        }
        self.inner.dup_endpoint()
    }

    pub async fn finish(&self) -> Result<()> {
        let inner = Arc::clone(&self.inner);
        let status =
            tokio::task::spawn_blocking(move || inner.wait_child_timeout(Duration::from_secs(5)))
                .await
                .map_err(|e| BrokerError::Runtime(e.to_string()))??;
        let Some(code) = status else {
            return Err(BrokerError::Runtime(
                "Receiver teardown deadline exceeded".to_owned(),
            ));
        };
        if code != 0 {
            return Err(BrokerError::Runtime(
                "Receiver worker exited unsuccessfully".to_owned(),
            ));
        }
        Ok(())
    }

    pub async fn close(&self) -> Result<()> {
        self.inner.close_arc().await
    }
}

/// Live broadcast delivery relayed into an existing app process (`live_receiver.py`).
pub struct LiveReceiverDelivery {
    pub id: u64,
    pub key: (String, String, String),
    pub references: AtomicUsize,
    closed: AtomicBool,
    cleanup_complete: AtomicBool,
    endpoint: StdUnixStream,
    control_dup: StdUnixStream,
    target_dup: StdUnixStream,
    lease: std::sync::Mutex<Option<PackageLease>>,
    done_rx: watch::Receiver<bool>,
    failure: Arc<std::sync::Mutex<Option<String>>>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl LiveReceiverDelivery {
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        handle: &tokio::runtime::Handle,
        registry: &PackageRegistry,
        receiver: &Value,
        dynamic: bool,
        host_stream: &StdUnixStream,
        reauthorize: impl FnOnce() -> Result<Value>,
        on_host_error: impl FnOnce(),
    ) -> Result<Arc<Self>> {
        let pkg = receiver["package"]
            .as_str()
            .ok_or_else(|| BrokerError::InvalidArgument("Missing receiver package".to_owned()))?
            .to_owned();
        let sha = receiver["apk_sha256"]
            .as_str()
            .ok_or_else(|| BrokerError::InvalidArgument("Missing receiver sha256".to_owned()))?
            .to_owned();
        let component = if dynamic {
            let reg = receiver["registration"].as_str().ok_or_else(|| {
                BrokerError::InvalidArgument("Missing dynamic registration".to_owned())
            })?;
            format!("dynamic:{reg}")
        } else {
            receiver["component"]
                .as_str()
                .ok_or_else(|| {
                    BrokerError::InvalidArgument("Missing receiver component".to_owned())
                })?
                .to_owned()
        };

        let lease = registry.lease(&pkg, &sha)?;
        let current = reauthorize()?;
        if &current != receiver {
            return Err(BrokerError::Permission(
                "Live receiver identity changed".to_owned(),
            ));
        }

        let (control, endpoint) = socketpair_cloexec()?;
        let (target, guest) = socketpair_cloexec()?;
        let control_dup = dup_std_stream(&control)?;
        let target_dup = dup_std_stream(&target)?;

        if let Err(err) = write_payload_sync(
            host_stream,
            component.as_bytes(),
            &[guest.as_fd()],
            DEFAULT_MAX_FRAME,
        ) {
            on_host_error();
            shutdown_fd(control.as_fd());
            shutdown_fd(endpoint.as_fd());
            shutdown_fd(target.as_fd());
            shutdown_fd(guest.as_fd());
            return Err(err);
        }
        drop(guest);

        let _rt = handle.enter();
        let tokio_control = into_tokio_stream(control)?;
        let tokio_target = into_tokio_stream(target)?;
        let (done_tx, done_rx) = watch::channel(false);
        let failure = Arc::new(std::sync::Mutex::new(None));

        let failure_bg = Arc::clone(&failure);
        let control_shutdown = dup_std_stream(&control_dup)?;
        let target_shutdown = dup_std_stream(&target_dup)?;
        let endpoint_shutdown = dup_std_stream(&endpoint)?;

        let task = handle.spawn(async move {
            let res: Result<()> = async {
                let (payload, _) = read_payload_async(
                    &tokio_control,
                    Some(Duration::from_secs(15)),
                    0,
                    MAX_PAYLOAD_BYTES,
                )
                .await?;
                write_payload_async(&tokio_target, &payload, &[], MAX_PAYLOAD_BYTES).await?;
                let (result, _) =
                    read_packet_async(&tokio_target, Some(Duration::from_secs(15)), 0).await?;
                if result != json!({"ok": true}) {
                    return Err(BrokerError::InvalidArgument(
                        "Live receiver did not complete".to_owned(),
                    ));
                }
                write_packet_async(&tokio_control, &result, &[]).await?;
                Ok(())
            }
            .await;

            if let Err(err) = res
                && let Ok(mut guard) = failure_bg.lock()
            {
                *guard = Some(err.to_string());
            }
            shutdown_fd(control_shutdown.as_fd());
            shutdown_fd(target_shutdown.as_fd());
            shutdown_fd(endpoint_shutdown.as_fd());
            drop(tokio_control);
            drop(tokio_target);
            let _ = done_tx.send(true);
        });

        Ok(Arc::new(Self {
            id: next_worker_id(),
            key: (pkg, sha, component),
            references: AtomicUsize::new(1),
            closed: AtomicBool::new(false),
            cleanup_complete: AtomicBool::new(false),
            endpoint,
            control_dup,
            target_dup,
            lease: std::sync::Mutex::new(Some(lease)),
            done_rx,
            failure,
            task: Mutex::new(Some(task)),
        }))
    }

    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub fn open_endpoint(&self) -> Result<StdUnixStream> {
        if self.is_closed() {
            return Err(BrokerError::Runtime(
                "Live receiver delivery closed".to_owned(),
            ));
        }
        dup_std_stream(&self.endpoint)
    }

    pub async fn finish(&self) -> Result<()> {
        let mut rx = self.done_rx.clone();
        if tokio::time::timeout(Duration::from_secs(5), rx.wait_for(|&v| v))
            .await
            .is_err()
        {
            return Err(BrokerError::Runtime(
                "Live receiver completion deadline".to_owned(),
            ));
        }
        if let Ok(guard) = self.failure.lock()
            && let Some(ref msg) = *guard
        {
            return Err(BrokerError::Runtime(format!(
                "Live receiver delivery failed: {msg}"
            )));
        }
        Ok(())
    }

    pub async fn close(&self) -> Result<()> {
        if self.cleanup_complete.load(Ordering::Acquire) {
            return Ok(());
        }
        self.closed.store(true, Ordering::Release);
        shutdown_fd(self.control_dup.as_fd());
        shutdown_fd(self.endpoint.as_fd());
        shutdown_fd(self.target_dup.as_fd());

        let task_opt = self.task.lock().await.take();
        if let Some(task) = task_opt
            && tokio::time::timeout(Duration::from_secs(12), task)
                .await
                .is_err()
        {
            return Err(BrokerError::Runtime(
                "Live receiver relay did not stop".to_owned(),
            ));
        }

        if let Ok(mut guard) = self.lease.lock() {
            let _ = guard.take();
        }
        self.cleanup_complete.store(true, Ordering::Release);
        Ok(())
    }
}
