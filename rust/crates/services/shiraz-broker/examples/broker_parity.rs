// SPDX-License-Identifier: GPL-3.0-only
//! Persistent NDJSON stdin/stdout differential parity driver for `shiraz-broker`,
//! plus a live `AF_UNIX` `1ZHS` + `SCM_RIGHTS` socket bridge to `ServiceBroker`.

use std::io::{self, BufRead, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::{UnixListener as StdUnixListener, UnixStream as StdUnixStream};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use shiraz_broker::accounts::AccountStore;
use shiraz_broker::error::{BrokerError, Result};
use shiraz_broker::ipc::{
    read_packet_async, read_packet_sync, socketpair_cloexec, write_packet_async, write_packet_sync,
};
use shiraz_broker::jobs::constraints::{
    deadline_expired, elapsed_ms, observe_storage, sample_clock, satisfied,
};
use shiraz_broker::jobs::handle_job_work;
use shiraz_broker::jobs::recovery::{
    LockCollector, create_lifetime, probe_lifetime, recover_claim, recovery_candidates,
    register_recovery, retire_lock,
};
use shiraz_broker::jobs::store::{JobClaim, JobStore};
use shiraz_broker::pending_intent::PendingIntentStore;
use shiraz_broker::server::{BrokerOptions, ServiceBroker};
use shiraz_broker::sync::SyncRequests;
use shiraz_broker::sync::dispatch::parse_outcome;
use shiraz_registry::PackageRegistry;
use shiraz_wire::base64;
use shiraz_wire::job_definition::JobDefinition;
use tokio::net::UnixListener as TokioUnixListener;
use tokio::runtime::Runtime;
use tokio::sync::Notify;

struct LiveBrokerHandle {
    rt: Runtime,
    broker: ServiceBroker,
    stop: Arc<Notify>,
    accept_task: Option<tokio::task::JoinHandle<()>>,
}

impl LiveBrokerHandle {
    fn shutdown(mut self) -> Result<()> {
        self.stop.notify_waiters();
        if let Some(t) = self.accept_task.take() {
            let _ = self.rt.block_on(t);
        }
        self.rt.block_on(self.broker.close())
    }
}

fn str_arg<'a>(val: &'a Value, key: &str) -> Result<&'a str> {
    val.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| BrokerError::InvalidArgument(format!("Missing string field {key}")))
}

fn i64_arg(val: &Value, key: &str) -> Result<i64> {
    val.get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| BrokerError::InvalidArgument(format!("Missing integer field {key}")))
}

fn open_reg(val: &Value) -> Result<PackageRegistry> {
    let root = str_arg(val, "registry_root")?;
    PackageRegistry::open(Path::new(root)).map_err(BrokerError::from)
}

fn job_record_to_json(rec: &shiraz_broker::jobs::store::PersistedJobRecord) -> Value {
    json!({
        "id": rec.id,
        "owner_uid": rec.owner_uid,
        "package": rec.package,
        "apk_sha256": rec.apk_sha256,
        "revision": rec.revision,
        "scheduled_at_ms": rec.scheduled_at_ms,
        "next_run_at_ms": rec.next_run_at_ms,
        "next_run_elapsed_ms": rec.next_run_elapsed_ms,
        "deadline_elapsed_ms": rec.deadline_elapsed_ms,
        "attempts": rec.attempts,
        "definition": rec.definition_json,
    })
}

fn job_claim_to_json(c: &JobClaim) -> Value {
    json!({
        "id": c.id,
        "owner_uid": c.owner_uid,
        "apk_sha256": c.apk_sha256,
        "revision": c.revision,
        "token": c.token,
        "scheduled_at_ms": c.scheduled_at_ms,
        "next_run_at_ms": c.next_run_at_ms,
        "next_run_elapsed_ms": c.next_run_elapsed_ms,
        "deadline_elapsed_ms": c.deadline_elapsed_ms,
        "attempts": c.attempts,
        "definition": c.definition_json,
    })
}

fn handle_cmd(req: &Value, live: &mut Option<LiveBrokerHandle>) -> Result<Value> {
    let op = str_arg(req, "op")?;
    match op {
        "account_op" => {
            let reg = open_reg(req)?;
            let uid = i64_arg(req, "caller_uid")?;
            let sha = str_arg(req, "caller_sha256")?;
            let res = AccountStore::new(&reg).operate(uid, sha, &req["request"])?;
            Ok(json!({"ok": true, "result": res}))
        }

        "pi_obtain" => {
            let reg = open_reg(req)?;
            let uid = i64_arg(req, "caller_uid")?;
            let sha = str_arg(req, "caller_sha256")?;
            let kind = i64_arg(req, "kind")?;
            let req_code = i64_arg(req, "request_code")?;
            let flags = i64_arg(req, "flags")?;
            let id_bytes = base64::decode_bounded(str_arg(req, "identity_b64")?, 8192)?;
            let payload_bytes = base64::decode_bounded(str_arg(req, "payload_b64")?, 32_768)?;
            let res = PendingIntentStore::new(&reg).obtain(
                uid,
                sha,
                kind,
                req_code,
                &id_bytes,
                &payload_bytes,
                flags,
            )?;
            Ok(json!({"ok": true, "result": res}))
        }

        "pi_inspect" => {
            let reg = open_reg(req)?;
            let uid = i64_arg(req, "caller_uid")?;
            let sha = str_arg(req, "caller_sha256")?;
            let token = str_arg(req, "token")?;
            let res = PendingIntentStore::new(&reg).inspect(uid, sha, token)?;
            Ok(json!({"ok": true, "result": res}))
        }

        "pi_cancel" => {
            let reg = open_reg(req)?;
            let uid = i64_arg(req, "caller_uid")?;
            let sha = str_arg(req, "caller_sha256")?;
            let token = str_arg(req, "token")?;
            PendingIntentStore::new(&reg).cancel(uid, sha, token)?;
            Ok(json!({"ok": true}))
        }

        "pi_claim_send" => {
            let reg = open_reg(req)?;
            let uid = i64_arg(req, "caller_uid")?;
            let sha = str_arg(req, "caller_sha256")?;
            let token = str_arg(req, "token")?;
            let rec = PendingIntentStore::new(&reg).claim_send(uid, sha, token)?;
            Ok(json!({
                "ok": true,
                "result": {
                    "facts": rec.facts,
                    "payload_b64": base64::encode(&rec.payload),
                }
            }))
        }

        "job_put" => {
            let reg = open_reg(req)?;
            let uid = i64_arg(req, "caller_uid")?;
            let sha = str_arg(req, "caller_sha256")?;
            let replace_work = req
                .get("replace_work")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let rec = JobStore::new(&reg).put(uid, sha, &req["definition"], replace_work)?;
            Ok(json!({"ok": true, "job": job_record_to_json(&rec)}))
        }

        "job_list" => {
            let reg = open_reg(req)?;
            let uid = i64_arg(req, "caller_uid")?;
            let sha = str_arg(req, "caller_sha256")?;
            let rows = JobStore::new(&reg).listing(uid, sha)?;
            let list: Vec<Value> = rows.iter().map(job_record_to_json).collect();
            Ok(json!({"ok": true, "jobs": list}))
        }

        "job_due" => {
            let reg = open_reg(req)?;
            let limit = usize::try_from(i64_arg(req, "limit")?)
                .map_err(|_| BrokerError::InvalidArgument("Invalid limit".to_owned()))?;
            let rows = JobStore::new(&reg).due(limit)?;
            let list: Vec<Value> = rows.iter().map(job_record_to_json).collect();
            Ok(json!({"ok": true, "jobs": list}))
        }

        "job_claim" => {
            let reg = open_reg(req)?;
            let uid = i64_arg(req, "caller_uid")?;
            let sha = str_arg(req, "caller_sha256")?;
            let job_id = i32::try_from(i64_arg(req, "job_id")?)
                .map_err(|_| BrokerError::InvalidArgument("Invalid job_id".to_owned()))?;
            let rev = str_arg(req, "revision")?;
            let require_due = req
                .get("require_due")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let claim = JobStore::new(&reg).claim(uid, sha, job_id, rev, require_due)?;
            Ok(json!({"ok": true, "claim": claim.as_ref().map(job_claim_to_json)}))
        }

        "job_release_claim" => {
            let reg = open_reg(req)?;
            let uid = i64_arg(req, "uid")?;
            let job_id = i32::try_from(i64_arg(req, "job_id")?)
                .map_err(|_| BrokerError::InvalidArgument("Invalid job_id".to_owned()))?;
            let token = str_arg(req, "token")?;
            let released = JobStore::new(&reg).release_claim(uid, job_id, token)?;
            Ok(json!({"ok": true, "released": released}))
        }

        "job_complete_claim" => {
            let reg = open_reg(req)?;
            let uid = i64_arg(req, "uid")?;
            let job_id = i32::try_from(i64_arg(req, "job_id")?)
                .map_err(|_| BrokerError::InvalidArgument("Invalid job_id".to_owned()))?;
            let token = str_arg(req, "token")?;
            let retry = req
                .get("retry")
                .and_then(Value::as_bool)
                .ok_or_else(|| BrokerError::InvalidArgument("Missing retry bool".to_owned()))?;
            let completed = JobStore::new(&reg).complete_claim(uid, job_id, token, retry)?;
            Ok(json!({"ok": true, "completed": completed}))
        }

        "job_cancel" => {
            let reg = open_reg(req)?;
            let uid = i64_arg(req, "caller_uid")?;
            let sha = str_arg(req, "caller_sha256")?;
            let job_id = i32::try_from(i64_arg(req, "job_id")?)
                .map_err(|_| BrokerError::InvalidArgument("Invalid job_id".to_owned()))?;
            let removed = JobStore::new(&reg).cancel(uid, sha, job_id, None)?;
            Ok(json!({"ok": true, "removed": removed}))
        }

        "job_cancel_all" => {
            let reg = open_reg(req)?;
            let uid = i64_arg(req, "caller_uid")?;
            let sha = str_arg(req, "caller_sha256")?;
            let (removed, canceled_claims) = JobStore::new(&reg).cancel_all(uid, sha)?;
            let claims: Vec<String> = canceled_claims.into_iter().collect();
            Ok(json!({"ok": true, "removed": removed, "canceled_claims": claims}))
        }

        "job_work_enqueue" => {
            let reg = open_reg(req)?;
            let uid = i64_arg(req, "caller_uid")?;
            let sha = str_arg(req, "caller_sha256")?;
            let payload = base64::decode_bounded(str_arg(req, "payload_b64")?, 32_768)?;
            let (stored, wid) =
                JobStore::new(&reg).work_enqueue(uid, sha, &req["definition"], &payload)?;
            Ok(json!({"ok": true, "revision": stored.revision, "work_id": wid}))
        }

        "job_handle_work" => {
            let reg = open_reg(req)?;
            let claim_opt = if let Some(c) = req.get("claim").filter(|v| !v.is_null()) {
                let uid = i64_arg(c, "uid")?;
                let sha = str_arg(c, "sha256")?;
                let jid = i32::try_from(i64_arg(c, "id")?)
                    .map_err(|_| BrokerError::InvalidArgument("Invalid job_id".to_owned()))?;
                let tok = str_arg(c, "token")?;
                let list = JobStore::new(&reg).listing(uid, sha)?;
                let rec = list
                    .into_iter()
                    .find(|r| r.id == jid)
                    .ok_or_else(|| BrokerError::InvalidArgument("Job missing".to_owned()))?;
                Some(JobClaim {
                    id: jid,
                    owner_uid: uid,
                    apk_sha256: sha.to_owned(),
                    revision: rec.revision,
                    token: tok.to_owned(),
                    scheduled_at_ms: rec.scheduled_at_ms,
                    next_run_at_ms: rec.next_run_at_ms,
                    next_run_elapsed_ms: rec.next_run_elapsed_ms,
                    deadline_elapsed_ms: rec.deadline_elapsed_ms,
                    attempts: rec.attempts,
                    definition: rec.definition,
                    definition_json: rec.definition_json,
                })
            } else {
                None
            };
            let reply = handle_job_work(&reg, claim_opt.as_ref(), &req["request"])?;
            Ok(json!({"ok": true, "reply": reply}))
        }

        "job_sample_clock" => {
            let c = sample_clock()?;
            let now_e = elapsed_ms()?;
            Ok(json!({
                "ok": true,
                "elapsed_ms": now_e,
                "clock": {
                    "boot_id": c.boot_id,
                    "wall_ms": c.wall_ms,
                    "elapsed_ms": c.elapsed_ms,
                    "uncertainty_ms": c.uncertainty_ms,
                }
            }))
        }

        "job_observe_storage" => {
            let p = Path::new(str_arg(req, "path")?);
            let obs = observe_storage(p).map(|s| {
                json!({
                    "available_bytes": s.available_bytes,
                    "total_bytes": s.total_bytes,
                    "low_threshold_bytes": s.low_threshold_bytes,
                    "not_low": s.not_low(),
                })
            });
            Ok(json!({"ok": true, "storage": obs}))
        }

        "job_constraints" => {
            let attempts = i64_arg(req, "attempts")?;
            let dl_ms = req.get("deadline_elapsed_ms").and_then(Value::as_i64);
            let now_ms = i64_arg(req, "now_ms")?;
            let expired = deadline_expired(attempts, dl_ms, now_ms)?;
            let def = JobDefinition::from_json_value(&req["definition"])?;
            let data_apps = Path::new(str_arg(req, "data_apps_root")?);
            let pkg = str_arg(req, "package")?;
            let sat = satisfied(&def, data_apps, pkg, expired);
            Ok(json!({"ok": true, "deadline_expired": expired, "satisfied": sat}))
        }

        "job_recovery_flow" => {
            let reg = open_reg(req)?;
            let uid = i64_arg(req, "uid")?;
            let sha = str_arg(req, "sha256")?;
            let job_id = i32::try_from(i64_arg(req, "job_id")?)
                .map_err(|_| BrokerError::InvalidArgument("Invalid job_id".to_owned()))?;
            let rev = str_arg(req, "revision")?;
            let claim = JobStore::new(&reg)
                .claim(uid, sha, job_id, rev, false)?
                .ok_or_else(|| BrokerError::Runtime("Claim unavailable".to_owned()))?;
            let mut lt = create_lifetime(reg.root(), &claim.token)?;
            register_recovery(&reg, &claim, &lt)?;
            let cands_before = recovery_candidates(&reg)?.len();
            let probe_while_held = probe_lifetime(reg.root(), &claim.token)?.is_some();
            let recover_while_held = recover_claim(&reg, uid, job_id, &claim.token)?;
            lt.close();
            let recover_after_close = recover_claim(&reg, uid, job_id, &claim.token)?;
            let cands_after = recovery_candidates(&reg)?.len();
            let retired = retire_lock(&reg, &claim.token)?;
            let mut collector = LockCollector::new(reg);
            collector.tick()?;
            Ok(json!({
                "ok": true,
                "token": claim.token,
                "candidates_before": cands_before,
                "probe_while_held": probe_while_held,
                "recover_while_held": recover_while_held,
                "recover_after_close": recover_after_close,
                "candidates_after": cands_after,
                "retired": retired,
            }))
        }

        "sync_enqueue" => {
            let reg = open_reg(req)?;
            let uid = i64_arg(req, "caller_uid")?;
            let sha = str_arg(req, "caller_sha256")?;
            let ids = SyncRequests::new(&reg).enqueue(uid, sha, &req["request"])?;
            Ok(json!({"ok": true, "request_ids": ids}))
        }

        "sync_pending" => {
            let reg = open_reg(req)?;
            let rows = SyncRequests::new(&reg).pending()?;
            let out: Vec<Value> = rows
                .into_iter()
                .map(|r| {
                    json!({
                        "request_id": r.request_id,
                        "caller_uid": r.caller_uid,
                        "caller_sha256": r.caller_sha256,
                        "account_revision": r.account_revision,
                        "account": {"name": r.account.name, "type": r.account.account_type},
                        "account_owner_uid": r.account_owner_uid,
                        "account_owner_sha256": r.account_owner_sha256,
                        "adapter": r.adapter,
                        "extras": r.extras,
                    })
                })
                .collect();
            Ok(json!({"ok": true, "pending": out}))
        }

        "sync_claim" => {
            let reg = open_reg(req)?;
            let req_id = str_arg(req, "request_id")?;
            let now = req.get("now_ms").and_then(Value::as_i64);
            let cl = SyncRequests::new(&reg).claim(req_id, now)?;
            let val = cl.map(|c| {
                json!({
                    "request_id": c.request.request_id,
                    "claim_token": c.claim_token,
                    "account": {"name": c.request.account.name, "type": c.request.account.account_type},
                    "adapter": c.request.adapter,
                    "extras": c.request.extras,
                })
            });
            Ok(json!({"ok": true, "claim": val}))
        }

        "sync_finish" => {
            let reg = open_reg(req)?;
            let req_id = str_arg(req, "request_id")?;
            let token = str_arg(req, "token")?;
            let success = req
                .get("success")
                .and_then(Value::as_bool)
                .ok_or_else(|| BrokerError::InvalidArgument("Missing success bool".to_owned()))?;
            let status = req.get("status").and_then(Value::as_str);
            let delay_until = i64_arg(req, "delay_until")?;
            let now = req.get("now_ms").and_then(Value::as_i64);
            let applied =
                SyncRequests::new(&reg).finish(req_id, token, success, status, delay_until, now)?;
            Ok(json!({"ok": true, "applied": applied}))
        }

        "sync_parse_outcome" => {
            let (status, delay) = parse_outcome(&req["reply"])?;
            Ok(json!({"ok": true, "status": status.as_str(), "delay_until": delay}))
        }

        "wire_echo" => {
            let sock_path = str_arg(req, "socket_path")?;
            let stream = StdUnixStream::connect(sock_path)?;
            let (pkt, fds) = read_packet_sync(&stream, Some(Duration::from_secs(5)), 1)?;
            let mut fd_data_b64: Vec<String> = Vec::new();
            let mut echo_fd: Option<OwnedFd> = None;
            if let Some(first) = fds.into_iter().next() {
                let mut f = std::fs::File::from(first);
                let mut buf = Vec::new();
                f.read_to_end(&mut buf)?;
                fd_data_b64.push(base64::encode(&buf));
                let (a, mut b) = socketpair_cloexec()?;
                let reply_bytes = b"rust-1zhs-ack";
                b.write_all(reply_bytes)?;
                drop(b);
                echo_fd = Some(OwnedFd::from(a));
            }
            let reply = json!({"ok": true, "echo": pkt, "fd_data_b64": fd_data_b64});
            match echo_fd {
                Some(ref fd) => write_packet_sync(&stream, &reply, &[fd.as_fd()])?,
                None => write_packet_sync(&stream, &reply, &[])?,
            }
            Ok(json!({"ok": true}))
        }

        "broker_start" => {
            if live.is_some() {
                return Err(BrokerError::InvalidArgument(
                    "Live broker already running".to_owned(),
                ));
            }
            let reg = open_reg(req)?;
            let sock_path = str_arg(req, "socket_path")?.to_owned();
            let rt = Runtime::new()?;
            let opts = BrokerOptions {
                activity_launcher: Some(Arc::new(|_id, _act| {
                    Box::pin(async move {
                        let (a, mut b) = socketpair_cloexec()?;
                        let _ = b.write_all(b"activity-ok");
                        drop(b);
                        Ok(a)
                    })
                })),
                process_terminator: Some(Arc::new(|_id, pid| {
                    if pid == 9999 {
                        Err(BrokerError::Permission("Rejected pid".to_owned()))
                    } else {
                        Ok(())
                    }
                })),
                ..Default::default()
            };
            let broker = ServiceBroker::with_options(reg, rt.handle().clone(), opts);
            let std_listener = StdUnixListener::bind(&sock_path)?;
            std_listener.set_nonblocking(true)?;
            let stop = Arc::new(Notify::new());
            let stop_c = Arc::clone(&stop);
            let broker_c = broker.clone();
            let accept_task = rt.spawn(async move {
                let Ok(listener) = TokioUnixListener::from_std(std_listener) else {
                    return;
                };
                loop {
                    tokio::select! {
                        _ = stop_c.notified() => break,
                        res = listener.accept() => {
                            let Ok((conn, _)) = res else {
                                break;
                            };
                            if let Ok((hs, _)) = read_packet_async(&conn, Some(Duration::from_secs(5)), 0).await {
                                let pkg = hs["package"].as_str().unwrap_or("");
                                let sha = hs["apk_sha256"].as_str().unwrap_or("");
                                let pname = hs.get("process_name").and_then(Value::as_str);
                                match broker_c.open_session(pkg, sha, None, pname) {
                                    Ok(sess_sock) => {
                                        let _ = write_packet_async(
                                            &conn,
                                            &json!({"ok": true}),
                                            &[sess_sock.as_fd()],
                                        ).await;
                                    }
                                    Err(e) => {
                                        let _ = write_packet_async(
                                            &conn,
                                            &json!({"ok": false, "error_kind": e.error_kind(), "error": e.to_string()}),
                                            &[],
                                        ).await;
                                    }
                                }
                            }
                        }
                    }
                }
            });
            *live = Some(LiveBrokerHandle {
                rt,
                broker,
                stop,
                accept_task: Some(accept_task),
            });
            Ok(json!({"ok": true}))
        }

        "broker_quiesce" | "broker_resume" | "broker_retire" => {
            let Some(ref handle) = *live else {
                return Err(BrokerError::Runtime("Live broker not started".to_owned()));
            };
            let pkg = str_arg(req, "package")?;
            let sha = str_arg(req, "expected_sha256")?;
            let uid = u32::try_from(i64_arg(req, "expected_uid")?)
                .map_err(|_| BrokerError::InvalidArgument("Invalid expected_uid".to_owned()))?;
            let res = match op {
                "broker_quiesce" => handle
                    .rt
                    .block_on(handle.broker.quiesce_package(pkg, sha, uid))?,
                "broker_resume" => handle
                    .rt
                    .block_on(handle.broker.resume_package(pkg, sha, uid))?,
                "broker_retire" => handle
                    .rt
                    .block_on(handle.broker.retire_package(pkg, sha, uid))?,
                _ => false,
            };
            Ok(json!({"ok": true, "changed": res}))
        }

        "broker_stop" => {
            if let Some(handle) = live.take() {
                handle.shutdown()?;
            }
            Ok(json!({"ok": true}))
        }

        _ => Err(BrokerError::InvalidArgument(format!("Unknown op {op}"))),
    }
}

fn main() -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    let mut live: Option<LiveBrokerHandle> = None;

    for line in stdin.lock().lines() {
        let line = line?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(trimmed) {
            Ok(req) => match handle_cmd(&req, &mut live) {
                Ok(v) => v,
                Err(e) => {
                    let mut obj = e.to_reply_json(None);
                    if let Some(map) = obj.as_object_mut() {
                        map.insert(
                            "error_kind".to_owned(),
                            Value::String(e.error_kind().to_owned()),
                        );
                    }
                    obj
                }
            },
            Err(e) => json!({"ok": false, "error_kind": "json", "error": e.to_string()}),
        };
        let encoded = serde_json::to_string(&reply).unwrap_or_else(|_| {
            "{\"ok\":false,\"error\":\"JsonError\",\"message\":\"encode failed\"}".to_owned()
        });
        out.write_all(encoded.as_bytes())?;
        out.write_all(b"\n")?;
        out.flush()?;
    }

    if let Some(handle) = live.take() {
        let _ = handle.shutdown();
    }
    Ok(())
}
