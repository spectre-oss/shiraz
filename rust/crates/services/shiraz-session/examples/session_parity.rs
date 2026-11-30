// SPDX-License-Identifier: GPL-3.0-only
//! JSON stdin/stdout differential parity harness for `shiraz-session`.

use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufRead, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use shiraz_art::art_runner::art_sandbox_max_processes;
use shiraz_broker::ipc::{read_packet_sync, write_packet_sync};
use shiraz_session::admission::{AdmissionBroker, AdmissionJobDispatch, reserve_with};
use shiraz_session::host_control::{HostControlOps, IdentityReplyInfo, StartInfo, serve_with};
use shiraz_session::host_session::HostSession;
use shiraz_session::launch_handle::{
    CompletionRecord, HostSessionOptions, LaunchHandle, SessionResult, session_exit_status,
};
use shiraz_session::process_control::{ProcessControl, supervise_process, supervise_process_with};
use shiraz_types::{EmbedPaths, LaunchId, LaunchSettings, LogLevel, SandboxPolicy};
use shiraz_wire::host_control::Requester;

fn str_field<'a>(v: &'a Value, key: &str) -> Result<&'a str, String> {
    v.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string field {key}"))
}

fn handle_request(req: &Value) -> Value {
    let op = match req.get("op").and_then(Value::as_str) {
        Some(o) => o,
        None => return json!({"ok": false, "error": "missing op"}),
    };
    match dispatch_op(op, req) {
        Ok(v) => v,
        Err((kind, msg)) => json!({"ok": false, "error_kind": kind, "error": msg}),
    }
}

struct ParityJobDispatch {
    pkg: String,
    sha: String,
    proc_name: String,
    log: Arc<Mutex<Vec<String>>>,
}

impl AdmissionJobDispatch for ParityJobDispatch {
    fn package(&self) -> &str {
        &self.pkg
    }
    fn apk_sha256(&self) -> &str {
        &self.sha
    }
    fn process_name(&self) -> String {
        self.proc_name.clone()
    }
    fn stop_for_foreground(&self) {
        self.log.lock().expect("l").push("stop".to_owned());
    }
    fn drain(&self, _timeout: Duration) -> shiraz_session::Result<()> {
        self.log.lock().expect("l").push("drain".to_owned());
        Ok(())
    }
}

struct ParityAdmissionBroker {
    closed: bool,
    quiesced: Vec<String>,
    admissions: Mutex<HashMap<(String, String, String), u64>>,
    dispatches: Vec<Arc<ParityJobDispatch>>,
}

impl AdmissionBroker for ParityAdmissionBroker {
    fn acquire_reservation(
        &self,
        package: &str,
        sha256: &str,
        process: &str,
    ) -> shiraz_session::Result<(u64, Vec<Arc<dyn AdmissionJobDispatch>>)> {
        if self.closed || self.quiesced.iter().any(|p| p == package) {
            return Err(shiraz_session::SessionError::Runtime(
                "Foreground broker closed or package quiesced".to_owned(),
            ));
        }
        let key = (package.to_owned(), sha256.to_owned(), process.to_owned());
        let mut adm = self.admissions.lock().expect("adm");
        if adm.contains_key(&key) {
            return Err(shiraz_session::SessionError::Runtime(
                "Foreground process admission already pending".to_owned(),
            ));
        }
        adm.insert(key, 1);
        let matching = self
            .dispatches
            .iter()
            .filter(|d| {
                d.package() == package && d.apk_sha256() == sha256 && d.process_name() == process
            })
            .map(|d| Arc::clone(d) as Arc<dyn AdmissionJobDispatch>)
            .collect();
        Ok((1, matching))
    }

    fn release_reservation(&self, package: &str, sha256: &str, process: &str, token: u64) {
        let key = (package.to_owned(), sha256.to_owned(), process.to_owned());
        let mut adm = self.admissions.lock().expect("adm");
        if adm.get(&key).copied() == Some(token) {
            adm.remove(&key);
        }
    }
}

struct ParityFakeHost {
    running: Vec<String>,
    events: Vec<Value>,
}

impl HostControlOps for ParityFakeHost {
    fn collect_events(&mut self) -> shiraz_session::Result<Vec<Value>> {
        Ok(std::mem::take(&mut self.events))
    }
    fn start_app(
        &mut self,
        package: &str,
        _expected_sha256: &str,
        _settings: &LaunchSettings,
        _requester: Option<&Requester>,
    ) -> shiraz_session::Result<StartInfo> {
        self.running.push(package.to_owned());
        Ok(StartInfo {
            pid: 4242,
            launch_id: "abcdef0123456789abcdef0123456789".to_owned(),
            stdout: "/w/stdout.log".to_owned(),
            stderr: "/w/stderr.log".to_owned(),
            inbox: Some("/w/inbox".to_owned()),
        })
    }
    fn stop_app(&mut self, package: &str, _launch_id: &str) -> shiraz_session::Result<bool> {
        let before = self.running.len();
        self.running.retain(|p| p != package);
        Ok(self.running.len() != before)
    }
    fn retire_app(
        &mut self,
        _package: &str,
        _expected_sha256: &str,
        _expected_uid: u32,
    ) -> shiraz_session::Result<bool> {
        Ok(true)
    }
    fn quiesce_app(
        &mut self,
        _package: &str,
        _expected_sha256: &str,
        _expected_uid: u32,
    ) -> shiraz_session::Result<bool> {
        Ok(true)
    }
    fn resume_app(
        &mut self,
        _package: &str,
        _expected_sha256: &str,
        _expected_uid: u32,
    ) -> shiraz_session::Result<bool> {
        Ok(true)
    }
    fn identity_info(&mut self, _package: &str) -> shiraz_session::Result<IdentityReplyInfo> {
        Ok(IdentityReplyInfo {
            found: false,
            identity: None,
            quiesced: false,
        })
    }
    fn running_packages(&mut self) -> Vec<String> {
        self.running.clone()
    }
    fn close_host(&mut self) -> shiraz_session::Result<()> {
        Ok(())
    }
}

struct SimpleSyntheticWorker {
    pid: u32,
    done: AtomicBool,
}

impl LaunchHandle for SimpleSyntheticWorker {
    fn pid(&self) -> u32 {
        self.pid
    }
    fn poll(&self) -> shiraz_session::Result<Option<i32>> {
        Ok(if self.done.load(Ordering::Acquire) {
            Some(0)
        } else {
            None
        })
    }
    fn wait(&self) -> shiraz_session::Result<i32> {
        while !self.done.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(0)
    }
    fn wait_timeout(&self, timeout: Duration) -> shiraz_session::Result<Option<i32>> {
        let start = std::time::Instant::now();
        while start.elapsed() < timeout {
            if let Some(c) = self.poll()? {
                return Ok(Some(c));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(None)
    }
    fn signal_group_term(&self) -> shiraz_session::Result<()> {
        self.done.store(true, Ordering::Release);
        Ok(())
    }
    fn signal_group_kill(&self) -> shiraz_session::Result<()> {
        self.done.store(true, Ordering::Release);
        Ok(())
    }
}

fn dispatch_op(op: &str, req: &Value) -> Result<Value, (&'static str, String)> {
    match op {
        "ping" => Ok(json!({"ok": true})),
        "session_exit_status" => {
            let apps_val = req
                .get("apps")
                .and_then(Value::as_array)
                .ok_or_else(|| ("value", "missing apps array".to_owned()))?;
            let apps = apps_val
                .iter()
                .map(|a| CompletionRecord {
                    package: a
                        .get("package")
                        .and_then(Value::as_str)
                        .unwrap_or("org.p")
                        .to_owned(),
                    process_name: a
                        .get("process_name")
                        .and_then(Value::as_str)
                        .unwrap_or("org.p")
                        .to_owned(),
                    launch_id: a
                        .get("launch_id")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    exit_status: a.get("exit_status").and_then(Value::as_i64).unwrap_or(0) as i32,
                    stdout: String::new(),
                    stderr: String::new(),
                    termination_reason: a
                        .get("termination_reason")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                })
                .collect();
            let code = session_exit_status(&SessionResult {
                work: "/w".to_owned(),
                apps,
            });
            Ok(json!({"ok": true, "status": code}))
        }
        "process_control_probe" => {
            let pid = req.get("pid").and_then(Value::as_u64).unwrap_or(100) as u32;
            let (host, mut worker) = UnixStream::pair().map_err(|e| ("os", e.to_string()))?;
            let mut ctrl =
                ProcessControl::new(host).map_err(|e| (e.error_kind(), e.to_string()))?;
            worker
                .write_all(&pid.to_be_bytes())
                .map_err(|e| ("os", e.to_string()))?;
            let reported = ctrl
                .reported_pid()
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            let terminate_pid = req
                .get("terminate_pid")
                .and_then(Value::as_u64)
                .unwrap_or(pid as u64) as u32;
            ctrl.terminate(terminate_pid)
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            let mut cmd = [0u8; 1];
            worker
                .read_exact(&mut cmd)
                .map_err(|e| ("os", e.to_string()))?;
            Ok(json!({
                "ok": true,
                "reported_pid": reported,
                "cmd": std::str::from_utf8(&cmd).unwrap_or(""),
                "group_termination_requested": ctrl.group_termination_requested(),
            }))
        }
        "process_control_supervise_non_session" => {
            let (s1, _s2) = UnixStream::pair().map_err(|e| ("os", e.to_string()))?;
            supervise_process(s1, 123, || Ok(())).map_err(|e| (e.error_kind(), e.to_string()))?;
            Ok(json!({"ok": true}))
        }
        "process_control_supervise_unit" => {
            let pid = req.get("pid").and_then(Value::as_u64).unwrap_or(555) as u32;
            let (h, mut w) = UnixStream::pair().map_err(|e| ("os", e.to_string()))?;
            let out = supervise_process_with(h, pid, false, || Ok("done"))
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            let mut buf = [0u8; 4];
            w.read_exact(&mut buf).map_err(|e| ("os", e.to_string()))?;
            Ok(json!({"ok": true, "pid_reported": u32::from_be_bytes(buf), "out": out}))
        }
        "admission_reserve_probe" => {
            let pkg = str_field(req, "package").map_err(|e| ("value", e))?;
            let sha = str_field(req, "sha256").map_err(|e| ("value", e))?;
            let proc_name = str_field(req, "process").map_err(|e| ("value", e))?;
            let quiesced = req
                .get("quiesced")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let log = Arc::new(Mutex::new(Vec::new()));
            let d = Arc::new(ParityJobDispatch {
                pkg: pkg.to_owned(),
                sha: sha.to_owned(),
                proc_name: proc_name.to_owned(),
                log: Arc::clone(&log),
            });
            let broker = ParityAdmissionBroker {
                closed: false,
                quiesced: if quiesced {
                    vec![pkg.to_owned()]
                } else {
                    Vec::new()
                },
                admissions: Mutex::new(HashMap::new()),
                dispatches: vec![d],
            };
            let inside = reserve_with(&broker, pkg, sha, proc_name, Duration::from_secs(5), || {
                Ok(broker.admissions.lock().expect("a").len())
            })
            .map_err(|e| (e.error_kind(), e.to_string()))?;
            let after = broker.admissions.lock().expect("a").len();
            let actions = log.lock().expect("l").clone();
            Ok(json!({
                "ok": true,
                "inside_count": inside,
                "after_count": after,
                "actions": actions,
            }))
        }
        "host_control_serve" => {
            let input = str_field(req, "input").map_err(|e| ("value", e))?;
            let has_lib = req
                .get("has_library")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mut host = ParityFakeHost {
                running: Vec::new(),
                events: Vec::new(),
            };
            let mut out = Vec::new();
            serve_with(
                &mut host,
                has_lib,
                io::BufReader::new(input.as_bytes()),
                &mut out,
            )
            .map_err(|e| (e.error_kind(), e.to_string()))?;
            let text = String::from_utf8_lossy(&out).into_owned();
            Ok(json!({"ok": true, "output": text}))
        }
        "host_session_lifecycle" => {
            let reg = PathBuf::from(str_field(req, "registry").map_err(|e| ("value", e))?);
            let pkg = str_field(req, "package").map_err(|e| ("value", e))?;
            let sha = str_field(req, "sha256").map_err(|e| ("value", e))?;
            let uid = req.get("uid").and_then(Value::as_u64).unwrap_or(10000) as u32;
            let host = HostSession::new(
                &reg,
                HostSessionOptions {
                    worker_launcher: Some(Arc::new(|_r, _b, _c, _l| {
                        Ok(Arc::new(SimpleSyntheticWorker {
                            pid: 7001,
                            done: AtomicBool::new(false),
                        }))
                    })),
                    ..HostSessionOptions::default()
                },
            )
            .map_err(|e| (e.error_kind(), e.to_string()))?;
            host.enter().map_err(|e| (e.error_kind(), e.to_string()))?;
            let lid = host
                .start(pkg, Some(sha), None, None, None, None)
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            let running = host.running_packages();
            let stopped = host
                .stop(pkg, &lid)
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            let events = host
                .collect()
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            let quiesced = host
                .quiesce(pkg, sha, uid)
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            let resumed = host
                .resume(pkg, sha, uid)
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            let retired = host
                .retire(pkg, sha, uid)
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            host.close().map_err(|e| (e.error_kind(), e.to_string()))?;
            Ok(json!({
                "ok": true,
                "running": running,
                "stopped": stopped,
                "events_count": events.len(),
                "quiesced": quiesced,
                "resumed": resumed,
                "retired": retired,
            }))
        }
        "host_session_explicit_activity_and_terminate" => {
            let reg = PathBuf::from(str_field(req, "registry").map_err(|e| ("value", e))?);
            let caller_pkg = str_field(req, "caller_package").map_err(|e| ("value", e))?;
            let caller_sha = str_field(req, "caller_sha256").map_err(|e| ("value", e))?;
            let target_pkg = str_field(req, "target_package").map_err(|e| ("value", e))?;
            let target_sha = str_field(req, "target_sha256").map_err(|e| ("value", e))?;
            let target_uid = req
                .get("target_uid")
                .and_then(Value::as_u64)
                .unwrap_or(10001) as u32;
            let target_comp = str_field(req, "target_component").map_err(|e| ("value", e))?;
            let sibling_comp = str_field(req, "sibling_component").map_err(|e| ("value", e))?;
            let profile_path = str_field(req, "profile_path").map_err(|e| ("value", e))?;
            let snapshot_path = str_field(req, "snapshot_path").map_err(|e| ("value", e))?;
            let embed_in = str_field(req, "embed_in").map_err(|e| ("value", e))?;
            let embed_frame = str_field(req, "embed_frame").map_err(|e| ("value", e))?;

            struct ParityCtlWorker {
                pid: u32,
                code: Mutex<Option<i32>>,
                done: AtomicBool,
            }
            impl LaunchHandle for ParityCtlWorker {
                fn pid(&self) -> u32 {
                    self.pid
                }
                fn poll(&self) -> shiraz_session::Result<Option<i32>> {
                    if self.done.load(Ordering::Acquire) {
                        return Ok(Some(self.code.lock().expect("c").unwrap_or(0)));
                    }
                    Ok(None)
                }
                fn wait(&self) -> shiraz_session::Result<i32> {
                    while !self.done.load(Ordering::Acquire) {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Ok(self.code.lock().expect("c").unwrap_or(0))
                }
                fn wait_timeout(&self, timeout: Duration) -> shiraz_session::Result<Option<i32>> {
                    let start = std::time::Instant::now();
                    while start.elapsed() < timeout {
                        if let Some(c) = self.poll()? {
                            return Ok(Some(c));
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Ok(None)
                }
                fn signal_group_term(&self) -> shiraz_session::Result<()> {
                    *self.code.lock().expect("c") = Some(0);
                    self.done.store(true, Ordering::Release);
                    Ok(())
                }
                fn signal_group_kill(&self) -> shiraz_session::Result<()> {
                    *self.code.lock().expect("c") = Some(-9);
                    self.done.store(true, Ordering::Release);
                    Ok(())
                }
            }

            #[derive(Clone)]
            struct LaunchRec {
                component: Option<String>,
                settings_json: String,
                has_launch_channel: bool,
                pid: u32,
                worker: Arc<ParityCtlWorker>,
                caller_broker: Arc<Mutex<Option<OwnedFd>>>,
            }

            let recs: Arc<Mutex<Vec<LaunchRec>>> = Arc::new(Mutex::new(Vec::new()));
            let recs_cb = Arc::clone(&recs);
            let caller_pkg_cb = caller_pkg.to_owned();

            let host = HostSession::new(
                &reg,
                HostSessionOptions {
                    worker_launcher: Some(Arc::new(move |wreq, b_fd, c_fd, l_fd| {
                        let mut list = recs_cb.lock().expect("recs");
                        let pid = 7500 + list.len() as u32;
                        let worker = Arc::new(ParityCtlWorker {
                            pid,
                            code: Mutex::new(Some(0)),
                            done: AtomicBool::new(false),
                        });
                        let w_ctl = Arc::clone(&worker);
                        let mut ctl = UnixStream::from(c_fd);
                        std::thread::spawn(move || {
                            let _ = ctl.write_all(&pid.to_be_bytes());
                            let _ = ctl.flush();
                            let mut cmd = [0u8; 1];
                            if let Ok(1) = ctl.read(&mut cmd)
                                && cmd[0] == b'K'
                            {
                                let _ = w_ctl.signal_group_kill();
                            }
                        });
                        let caller_broker =
                            if wreq.package == caller_pkg_cb && wreq.component.is_none() {
                                rustix::io::fcntl_dupfd_cloexec(&b_fd, 3).ok()
                            } else {
                                None
                            };
                        drop(b_fd);
                        let has_lfd = l_fd.is_some();
                        drop(l_fd);
                        list.push(LaunchRec {
                            component: wreq.component.clone(),
                            settings_json: wreq.settings_json.clone(),
                            has_launch_channel: has_lfd,
                            pid,
                            worker: Arc::clone(&worker),
                            caller_broker: Arc::new(Mutex::new(caller_broker)),
                        });
                        Ok(worker as Arc<dyn LaunchHandle>)
                    })),
                    ..HostSessionOptions::default()
                },
            )
            .map_err(|e| (e.error_kind(), e.to_string()))?;
            host.enter().map_err(|e| (e.error_kind(), e.to_string()))?;

            let caller_settings = LaunchSettings {
                width: 720,
                height: 1280,
                frames: Some(12),
                snapshot: Some(snapshot_path.to_owned()),
                timeout: Some(15),
                log_level: LogLevel::Debug,
                native_code: true,
                device_profile: Some(profile_path.to_owned()),
                sandbox: true,
                allow_network: false,
                embed: Some(EmbedPaths {
                    input: embed_in.to_owned(),
                    frame: embed_frame.to_owned(),
                }),
            };
            let caller_lid = host
                .start(
                    caller_pkg,
                    Some(caller_sha),
                    Some(caller_settings),
                    None,
                    None,
                    None,
                )
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            let req_obj = Requester {
                package: caller_pkg.to_owned(),
                launch_id: LaunchId::parse(&caller_lid).map_err(|e| ("value", e.to_string()))?,
            };

            let (_ch_a, ch_b) = UnixStream::pair().map_err(|e| ("os", e.to_string()))?;
            let direct_lid = host
                .start(
                    target_pkg,
                    Some(target_sha),
                    None,
                    Some(&req_obj),
                    Some(target_comp),
                    Some(OwnedFd::from(ch_b)),
                )
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            let direct_stopped = host
                .stop(target_pkg, &direct_lid)
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            let _ = host
                .collect()
                .map_err(|e| (e.error_kind(), e.to_string()))?;

            let broker_fd = recs
                .lock()
                .expect("r")
                .first()
                .and_then(|r| r.caller_broker.lock().expect("b").take())
                .ok_or_else(|| ("runtime", "missing caller broker fd".to_owned()))?;
            let broker_stream = UnixStream::from(broker_fd);

            write_packet_sync(
                &broker_stream,
                &json!({
                    "op": "open_activity",
                    "package": target_pkg,
                    "component": target_comp,
                    "expected_uid": target_uid,
                    "expected_sha256": target_sha,
                }),
                &[],
            )
            .map_err(|e| ("runtime", e.to_string()))?;
            let (open_reply, open_fds) =
                read_packet_sync(&broker_stream, Some(Duration::from_secs(5)), 1)
                    .map_err(|e| ("runtime", e.to_string()))?;
            drop(open_fds);

            let admitted_rec = recs.lock().expect("r").last().expect("adm").clone();
            let admitted_settings: Value = serde_json::from_str(&admitted_rec.settings_json)
                .map_err(|e| ("value", e.to_string()))?;

            let _sib_lid = host
                .start(
                    caller_pkg,
                    Some(caller_sha),
                    None,
                    Some(&req_obj),
                    Some(sibling_comp),
                    None,
                )
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            let sib_pid = recs.lock().expect("r").last().expect("sib").pid;
            std::thread::sleep(Duration::from_millis(30));

            write_packet_sync(
                &broker_stream,
                &json!({"op": "terminate_process", "pid": sib_pid}),
                &[],
            )
            .map_err(|e| ("runtime", e.to_string()))?;
            let (term_reply, _) = read_packet_sync(&broker_stream, Some(Duration::from_secs(5)), 1)
                .map_err(|e| ("runtime", e.to_string()))?;
            let events = host
                .collect()
                .map_err(|e| (e.error_kind(), e.to_string()))?;
            let sib_ev = events
                .iter()
                .find(|e| e.process_name.ends_with(":sibling"))
                .cloned()
                .ok_or_else(|| ("runtime", "missing sibling completion".to_owned()))?;
            let sib_sess_rc = session_exit_status(&SessionResult {
                work: host.work_dir().to_string_lossy().into_owned(),
                apps: vec![sib_ev.clone()],
            });

            drop(broker_stream);
            for item in recs.lock().expect("r").iter() {
                let _ = item.worker.signal_group_term();
            }
            host.close().map_err(|e| (e.error_kind(), e.to_string()))?;

            Ok(json!({
                "ok": true,
                "direct_stopped": direct_stopped,
                "open_reply": open_reply,
                "admitted_component": admitted_rec.component,
                "admitted_has_launch_channel": admitted_rec.has_launch_channel,
                "admitted_settings": admitted_settings,
                "terminate_reply": term_reply,
                "sibling_exit_status": sib_ev.exit_status,
                "sibling_termination_reason": sib_ev.termination_reason,
                "sibling_session_exit_status": sib_sess_rc,
            }))
        }
        "art_sandbox_nproc_policy" => {
            let pol = SandboxPolicy::new(
                shiraz_types::PackageName::parse("org.example.app")
                    .map_err(|e| ("value", e.to_string()))?,
                "/tmp/d".to_owned(),
                "/tmp/c".to_owned(),
            )
            .map_err(|e| ("value", e.to_string()))?;
            let live_max = art_sandbox_max_processes(&BTreeMap::new());
            Ok(json!({
                "ok": true,
                "default_policy_max_processes": pol.max_processes,
                "live_art_max_processes": live_max,
            }))
        }
        _ => Err(("value", format!("Unsupported session parity op: {op}"))),
    }
}

fn main() {
    let stdin = io::stdin();
    let mut stdout = io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(trimmed) {
            Ok(req) => handle_request(&req),
            Err(err) => json!({"ok": false, "error": format!("Invalid JSON: {err}")}),
        };
        let _ = writeln!(stdout, "{reply}");
        let _ = stdout.flush();
    }
}
