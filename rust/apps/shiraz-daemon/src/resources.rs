// SPDX-License-Identifier: GPL-3.0-only
//! Daemon active resource tracking, bidirectional guest `resource_attach` channels,
//! and on-demand `StopResource` teardown coordination.

use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use shiraz_resources::{
    NewResourceLease, PlatformResourceBackend, ResourceConnection, ResourceError, ResourceFilter,
    ResourceKind, ResourceKindSummary, ResourceRegistry, ResourceState, backends::StopDispatcher,
    create_backend, detect_platform,
};
use shiraz_wire::daemon_ipc::MAX_REQUEST_BYTES;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::sync::{mpsc, oneshot};

use crate::server::ShirazDaemon;

struct GuestChannelState {
    #[allow(dead_code)]
    session_id: u64,
    pid: u32,
    tx: mpsc::UnboundedSender<String>,
    pending_stops: HashMap<String, oneshot::Sender<()>>,
}

#[derive(Default)]
struct GuestSessions {
    sessions: HashMap<u64, GuestChannelState>,
    conn_session: HashMap<String, u64>,
}

struct BackendFallbackDispatcher;

impl StopDispatcher for BackendFallbackDispatcher {
    fn request_guest_stop(&self, conn: &ResourceConnection) -> shiraz_resources::Result<()> {
        if conn.pid != std::process::id() {
            let proc_path = format!("/proc/{}", conn.pid);
            if !Path::new(&proc_path).exists() {
                return Ok(());
            }
        }
        Err(ResourceError::BackendFailed(format!(
            "No active guest control channel for {} (pid {})",
            conn.id, conn.pid
        )))
    }
}

pub struct DaemonResourceHub {
    pub registry: Arc<ResourceRegistry>,
    pub backend: Box<dyn PlatformResourceBackend>,
    guest_sessions: Mutex<GuestSessions>,
    next_session_id: AtomicU64,
}

impl DaemonResourceHub {
    pub fn new(env: &BTreeMap<String, String>) -> Self {
        let target = detect_platform(env);
        let backend = create_backend(target);
        Self {
            registry: ResourceRegistry::shared(),
            backend,
            guest_sessions: Mutex::new(GuestSessions::default()),
            next_session_id: AtomicU64::new(1),
        }
    }

    pub fn active_connections(&self) -> Vec<ResourceConnection> {
        self.registry.active_connections()
    }

    pub fn list_resources(
        &self,
        package: Option<String>,
        kind: Option<ResourceKind>,
    ) -> (Vec<ResourceConnection>, Vec<ResourceKindSummary>) {
        let filter = ResourceFilter {
            package,
            kind,
            ..Default::default()
        };
        let connections = self.registry.list(&filter);
        let summary = self.registry.summary(&filter);
        (connections, summary)
    }

    pub fn unregister_package(&self, package: &str) -> usize {
        let removed = self.registry.unregister_by_package(package);
        if !removed.is_empty() {
            let mut gs = self
                .guest_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for conn in &removed {
                gs.conn_session.remove(&conn.id);
            }
        }
        removed.len()
    }

    pub fn unregister_pid(&self, pid: u32) -> usize {
        let removed = self.registry.unregister_by_pid(pid);
        if !removed.is_empty() {
            let mut gs = self
                .guest_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for conn in &removed {
                gs.conn_session.remove(&conn.id);
            }
        }
        removed.len()
    }

    pub fn probe_devices(&self, kind: ResourceKind, env: &BTreeMap<String, String>) -> Vec<String> {
        self.backend.probe_devices(kind, env).unwrap_or_default()
    }

    pub async fn stop_resources(
        &self,
        daemon: &Arc<ShirazDaemon>,
        connection_id: Option<String>,
        package: Option<String>,
        kind: Option<ResourceKind>,
    ) -> (Vec<String>, Vec<String>) {
        let filter = ResourceFilter {
            connection_id,
            package,
            kind,
            ..Default::default()
        };
        let targets = self.registry.mark_stopping(&filter);
        if targets.is_empty() {
            return (Vec::new(), Vec::new());
        }
        daemon.bump_state_gen();

        let mut waiters: Vec<(ResourceConnection, Option<oneshot::Receiver<()>>)> =
            Vec::with_capacity(targets.len());

        {
            let mut gs = self
                .guest_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for conn in targets {
                let mut rx_opt = None;
                if let Some(&sid) = gs.conn_session.get(&conn.id)
                    && let Some(ch) = gs.sessions.get_mut(&sid)
                {
                    let (tx_ack, rx_ack) = oneshot::channel();
                    ch.pending_stops.insert(conn.id.clone(), tx_ack);
                    let msg = format!(
                        "{}\n",
                        json!({
                            "op": "stop",
                            "connection_id": conn.id,
                            "kind": conn.kind.as_str(),
                        })
                    );
                    if ch.tx.send(msg).is_ok() {
                        rx_opt = Some(rx_ack);
                    } else {
                        ch.pending_stops.remove(&conn.id);
                    }
                }
                waiters.push((conn, rx_opt));
            }
        }

        let mut stopped_ids = Vec::new();
        let mut failed = Vec::new();

        for (conn, rx_opt) in waiters {
            if let Some(rx_ack) = rx_opt {
                match tokio::time::timeout(Duration::from_millis(1500), rx_ack).await {
                    Ok(Ok(())) => {
                        if let Some(current) = self.registry.get(&conn.id)
                            && current.state == ResourceState::Stopping
                        {
                            self.registry.finish_stop(&conn.id, false);
                        }
                        stopped_ids.push(conn.id);
                        continue;
                    }
                    Ok(Err(_)) | Err(_) => {
                        let mut gs = self
                            .guest_sessions
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        if let Some(&sid) = gs.conn_session.get(&conn.id)
                            && let Some(ch) = gs.sessions.get_mut(&sid)
                        {
                            ch.pending_stops.remove(&conn.id);
                        }
                    }
                }
            }

            // Channel was missing or timed out: invoke platform backend / process check fallback.
            if self
                .backend
                .stop_connection(&conn, &BackendFallbackDispatcher)
                .is_ok()
            {
                self.registry.finish_stop(&conn.id, true);
                stopped_ids.push(conn.id);
            } else {
                // If process no longer exists (non-self), prune cleanly; otherwise report failure.
                if conn.pid != std::process::id()
                    && !Path::new(&format!("/proc/{}", conn.pid)).exists()
                {
                    self.registry.finish_stop(&conn.id, true);
                    stopped_ids.push(conn.id);
                } else {
                    failed.push(conn.id);
                }
            }
        }

        daemon.bump_state_gen();
        let d_pub = Arc::clone(daemon);
        tokio::task::spawn_blocking(move || {
            let _ = d_pub.publish_status_sync();
        });

        (stopped_ids, failed)
    }

    pub async fn serve_resource_attach(
        self: Arc<Self>,
        daemon: Arc<ShirazDaemon>,
        mut stream: UnixStream,
        first_line: Vec<u8>,
        initial_remainder: Vec<u8>,
    ) {
        let cred = match rustix::net::sockopt::socket_peercred(&stream) {
            Ok(c) => c,
            Err(err) => {
                let _ = write_json_line(
                    &mut stream,
                    &json!({"ok": false, "error": format!("SO_PEERCRED failed: {err}")}),
                )
                .await;
                return;
            }
        };
        if cred.uid != rustix::process::getuid() {
            let _ = write_json_line(
                &mut stream,
                &json!({"ok": false, "error": "Unauthorized peer UID"}),
            )
            .await;
            return;
        }

        let header = match serde_json::from_slice::<Value>(&first_line) {
            Ok(v) if v.is_object() => v,
            _ => {
                let _ = write_json_line(
                    &mut stream,
                    &json!({"ok": false, "error": "Invalid resource_attach payload"}),
                )
                .await;
                return;
            }
        };

        let peer_pid = u32::try_from(cred.pid.as_raw_nonzero().get())
            .ok()
            .filter(|&p| p > 0);
        let declared_pid = header
            .get("pid")
            .and_then(Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|&p| p > 0);
        let Some(pid) = peer_pid.or(declared_pid) else {
            let _ = write_json_line(
                &mut stream,
                &json!({"ok": false, "error": "resource_attach requires valid pid"}),
            )
            .await;
            return;
        };

        let raw_pkg = header
            .get("package")
            .and_then(Value::as_str)
            .map(normalize_package_name)
            .unwrap_or_default();
        let session_package = if !raw_pkg.is_empty() {
            raw_pkg
        } else {
            daemon.infer_package_for_pid(pid).unwrap_or_default()
        };

        let ack_line = format!(
            "{}\n",
            json!({
                "ok": true,
                "op": "resource_attach",
                "pid": pid,
                "package": session_package,
                "backend": self.backend.backend_name(),
            })
        );
        if stream.write_all(ack_line.as_bytes()).await.is_err() || stream.flush().await.is_err() {
            return;
        }

        let session_id = self.next_session_id.fetch_add(1, Ordering::Relaxed);
        let (tx, mut rx) = mpsc::unbounded_channel::<String>();
        {
            let mut gs = self
                .guest_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            gs.sessions.insert(
                session_id,
                GuestChannelState {
                    session_id,
                    pid,
                    tx: tx.clone(),
                    pending_stops: HashMap::new(),
                },
            );
        }

        let (read_half, mut write_half) = stream.into_split();
        let writer_task = tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                if write_half.write_all(msg.as_bytes()).await.is_err() {
                    break;
                }
                if write_half.flush().await.is_err() {
                    break;
                }
            }
        });

        let mut reader = BufReader::new(Cursor::new(initial_remainder).chain(read_half));
        let mut owned_ids: Vec<String> = Vec::new();
        let mut line_buf = Vec::with_capacity(512);

        loop {
            line_buf.clear();
            let mut eof = false;
            loop {
                let avail = match reader.fill_buf().await {
                    Ok(b) => b,
                    Err(_) => {
                        eof = true;
                        break;
                    }
                };
                if avail.is_empty() {
                    eof = true;
                    break;
                }
                if let Some(nl) = avail.iter().position(|&b| b == b'\n') {
                    line_buf.extend_from_slice(&avail[..nl]);
                    reader.consume(nl + 1);
                    break;
                }
                let take = avail
                    .len()
                    .min(MAX_REQUEST_BYTES.saturating_sub(line_buf.len()));
                line_buf.extend_from_slice(&avail[..take]);
                reader.consume(take);
                if line_buf.len() >= MAX_REQUEST_BYTES {
                    break;
                }
            }
            if eof && line_buf.is_empty() {
                break;
            }
            let text = match std::str::from_utf8(&line_buf) {
                Ok(s) => s.trim(),
                Err(_) => break,
            };
            if text.is_empty() {
                if eof {
                    break;
                }
                continue;
            }
            let msg = match serde_json::from_str::<Value>(text) {
                Ok(v) if v.is_object() => v,
                _ => {
                    let _ = tx.send(
                        json!({"ok": false, "error": "Invalid resource message JSON"}).to_string()
                            + "\n",
                    );
                    if eof {
                        break;
                    }
                    continue;
                }
            };

            self.handle_guest_message(
                &daemon,
                session_id,
                pid,
                &session_package,
                &tx,
                &mut owned_ids,
                &msg,
            );

            if eof {
                break;
            }
        }

        // Clean up channel & leases owned by this session on EOF / disconnect.
        let mut removed_any = false;
        let still_attached_pid = {
            let mut gs = self
                .guest_sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            gs.sessions.remove(&session_id);
            for id in &owned_ids {
                gs.conn_session.remove(id);
            }
            gs.sessions.values().any(|ch| ch.pid == pid)
        };
        for id in owned_ids {
            if self.registry.unregister(&id).is_some() {
                removed_any = true;
            }
        }
        // Only sweep remaining leases by pid if no other session remains attached for this pid.
        if !still_attached_pid {
            let orphaned = self.registry.unregister_by_pid(pid);
            if !orphaned.is_empty() {
                removed_any = true;
                let mut gs = self
                    .guest_sessions
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                for conn in orphaned {
                    gs.conn_session.remove(&conn.id);
                }
            }
        }
        if removed_any {
            daemon.bump_state_gen();
            let d_pub = Arc::clone(&daemon);
            tokio::task::spawn_blocking(move || {
                let _ = d_pub.publish_status_sync();
            });
        }

        drop(tx);
        let _ = writer_task.await;
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_guest_message(
        &self,
        daemon: &Arc<ShirazDaemon>,
        session_id: u64,
        pid: u32,
        session_package: &str,
        tx: &mpsc::UnboundedSender<String>,
        owned_ids: &mut Vec<String>,
        msg: &Value,
    ) {
        let op = msg
            .get("op")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();

        match op.as_str() {
            "register" => {
                let Some(kind_raw) = msg.get("kind").and_then(Value::as_str) else {
                    let _ = tx.send(
                        json!({"ok": false, "error": "register requires kind"}).to_string() + "\n",
                    );
                    return;
                };
                let Some(kind) = ResourceKind::parse(kind_raw) else {
                    let _ = tx.send(
                        json!({"ok": false, "error": format!("Unknown resource kind: {kind_raw}")})
                            .to_string()
                            + "\n",
                    );
                    return;
                };
                let msg_pkg = msg
                    .get("package")
                    .and_then(Value::as_str)
                    .map(normalize_package_name)
                    .unwrap_or_default();
                let package = if !msg_pkg.is_empty() {
                    msg_pkg
                } else if !session_package.is_empty() {
                    session_package.to_owned()
                } else {
                    daemon
                        .infer_package_for_pid(pid)
                        .unwrap_or_else(|| format!("pid:{pid}"))
                };
                let backend = msg
                    .get("backend")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| self.backend.backend_name())
                    .to_owned();
                let device = msg
                    .get("device")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("default")
                    .to_owned();
                let state = msg
                    .get("state")
                    .and_then(Value::as_str)
                    .and_then(ResourceState::parse)
                    .unwrap_or(ResourceState::InUse);
                let owner_tag = msg
                    .get("owner_tag")
                    .and_then(Value::as_str)
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty());

                match self.registry.register(NewResourceLease {
                    kind,
                    package,
                    pid,
                    backend,
                    device,
                    state,
                    owner_tag,
                }) {
                    Ok(conn) => {
                        {
                            let mut gs = self
                                .guest_sessions
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            gs.conn_session.insert(conn.id.clone(), session_id);
                        }
                        owned_ids.push(conn.id.clone());
                        daemon.bump_state_gen();
                        let d_pub = Arc::clone(daemon);
                        tokio::task::spawn_blocking(move || {
                            let _ = d_pub.publish_status_sync();
                        });
                        let _ = tx.send(
                            json!({
                                "ok": true,
                                "op": "registered",
                                "connection_id": conn.id,
                                "state": conn.state,
                            })
                            .to_string()
                                + "\n",
                        );
                    }
                    Err(err) => {
                        let _ = tx.send(
                            json!({"ok": false, "error": err.to_string()}).to_string() + "\n",
                        );
                    }
                }
            }
            "state" => {
                let Some(id) = msg.get("connection_id").and_then(Value::as_str) else {
                    let _ = tx.send(
                        json!({"ok": false, "error": "state requires connection_id"}).to_string()
                            + "\n",
                    );
                    return;
                };
                let Some(state) = msg
                    .get("state")
                    .and_then(Value::as_str)
                    .and_then(ResourceState::parse)
                else {
                    let _ = tx.send(
                        json!({"ok": false, "error": "state requires valid state"}).to_string()
                            + "\n",
                    );
                    return;
                };
                match self.registry.update_state(id, state) {
                    Ok(conn) => {
                        daemon.bump_state_gen();
                        let _ = tx.send(
                            json!({
                                "ok": true,
                                "op": "state",
                                "connection_id": conn.id,
                                "state": conn.state,
                            })
                            .to_string()
                                + "\n",
                        );
                    }
                    Err(err) => {
                        let _ = tx.send(
                            json!({"ok": false, "error": err.to_string()}).to_string() + "\n",
                        );
                    }
                }
            }
            "heartbeat" => {
                if let Some(id) = msg.get("connection_id").and_then(Value::as_str) {
                    let _ = self.registry.heartbeat(id);
                }
            }
            "unregister" => {
                let Some(id) = msg.get("connection_id").and_then(Value::as_str) else {
                    return;
                };
                let owned = {
                    let mut gs = self
                        .guest_sessions
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    if gs.conn_session.get(id) == Some(&session_id) {
                        gs.conn_session.remove(id);
                        true
                    } else {
                        false
                    }
                };
                if owned {
                    if self.registry.unregister(id).is_some() {
                        owned_ids.retain(|x| x != id);
                        daemon.bump_state_gen();
                        let d_pub = Arc::clone(daemon);
                        tokio::task::spawn_blocking(move || {
                            let _ = d_pub.publish_status_sync();
                        });
                    }
                    self.complete_pending_stop(session_id, id);
                }
                let _ = tx.send(
                    json!({"ok": owned, "op": "unregistered", "connection_id": id}).to_string()
                        + "\n",
                );
            }
            "stopped" => {
                let Some(id) = msg.get("connection_id").and_then(Value::as_str) else {
                    return;
                };
                let owned = {
                    let gs = self
                        .guest_sessions
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    gs.conn_session.get(id) == Some(&session_id)
                };
                if !owned {
                    return;
                }
                if self.registry.finish_stop(id, false).is_some() {
                    daemon.bump_state_gen();
                }
                self.complete_pending_stop(session_id, id);
            }
            _ => {
                let _ = tx.send(
                    json!({"ok": false, "error": format!("Unknown resource op: {op:?}")})
                        .to_string()
                        + "\n",
                );
            }
        }
    }

    fn complete_pending_stop(&self, session_id: u64, id: &str) {
        let mut gs = self
            .guest_sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(ch) = gs.sessions.get_mut(&session_id)
            && let Some(waiter) = ch.pending_stops.remove(id)
        {
            let _ = waiter.send(());
        }
    }
}

fn normalize_package_name(raw: &str) -> String {
    let trimmed = raw.trim();
    trimmed
        .strip_suffix(".Shiraz")
        .unwrap_or(trimmed)
        .to_owned()
}

async fn write_json_line(stream: &mut UnixStream, val: &Value) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(val).unwrap_or_else(|_| b"{}".to_vec());
    line.push(b'\n');
    stream.write_all(&line).await?;
    stream.flush().await
}
