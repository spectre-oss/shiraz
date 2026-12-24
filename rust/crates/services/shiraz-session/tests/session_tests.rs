// SPDX-License-Identifier: GPL-3.0-only
//! Unit and integration tests for `shiraz-session`.

#[path = "../../../../tests/fixtures/framework.rs"]
mod framework;
use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File};
use std::io::{BufReader, Read, Write};
use std::os::fd::{AsRawFd, IntoRawFd, OwnedFd};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use shiraz_art::art_command::runtime_inputs;
use shiraz_art::art_runner::art_sandbox_max_processes;
use shiraz_broker::ipc::{read_packet_sync, write_packet_sync};
use shiraz_registry::{EnrollOptions, PackageRegistry, StaticSignerVerifier};
use shiraz_session::admission::{AdmissionBroker, AdmissionJobDispatch, reserve_with};
use shiraz_session::app_worker::{WorkerRuntimePaths, run_app_worker};
use shiraz_session::host_control::{HostControlOps, IdentityReplyInfo, StartInfo, serve_with};
use shiraz_session::host_session::HostSession;
use shiraz_session::launch_handle::{
    ChildLaunchHandle, CompletionRecord, HostSessionOptions, LaunchHandle, MAX_HOST_APPS,
    SessionResult, session_exit_status,
};
use shiraz_session::process_control::{ProcessControl, supervise_process, supervise_process_with};
use shiraz_types::{HostOs, LaunchId, LaunchSettings, LogLevel, Sha256};
use shiraz_wire::host_control::Requester;
use zip::write::SimpleFileOptions;

fn minimal_dex() -> Vec<u8> {
    let mut dex = vec![0u8; 112];
    dex[0..8].copy_from_slice(b"dex\n035\0");
    dex[32..36].copy_from_slice(&112u32.to_le_bytes());
    dex[36..40].copy_from_slice(&112u32.to_le_bytes());
    dex[40..44].copy_from_slice(&0x12345678u32.to_le_bytes());
    dex
}

fn build_apk(path: &Path, package: &str) -> String {
    let manifest_xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
        <manifest xmlns:android=\"http://schemas.android.com/apk/res/android\" \
        package=\"{package}\" android:versionCode=\"1\" android:versionName=\"1.0\">\
        <uses-sdk android:minSdkVersion=\"24\" android:targetSdkVersion=\"27\" />\
        <application android:label=\"App {package}\">\
        <activity android:name=\".Main\" android:exported=\"true\">\
        <intent-filter>\
        <action android:name=\"android.intent.action.MAIN\" />\
        <category android:name=\"android.intent.category.LAUNCHER\" />\
        </intent-filter>\
        </activity>\
        </application>\
        </manifest>"
    );
    let file = File::create(path).expect("create apk");
    let mut zw = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zw.start_file("AndroidManifest.xml", opts)
        .expect("manifest");
    zw.write_all(manifest_xml.as_bytes()).expect("write");
    zw.start_file("classes.dex", opts).expect("dex");
    zw.write_all(&minimal_dex()).expect("write dex");
    zw.finish().expect("finish");

    let reg_dir = path.parent().expect("parent");
    let _ = reg_dir;
    String::new()
}

fn enroll_apk(reg: &PackageRegistry, tmp: &Path, package: &str) -> (u32, String) {
    let apk = tmp.join(format!("{package}.apk"));
    let _ = build_apk(&apk, package);
    let signer = Sha256::parse(&"a".repeat(64)).expect("sha");
    let verifier = StaticSignerVerifier::new(vec![signer]).expect("verifier");
    let rec = reg
        .enroll_with(&apk, &verifier, EnrollOptions::default())
        .expect("enroll");
    (rec.uid, rec.apk_sha256)
}

#[test]
fn test_session_exit_status_rules() {
    let ok = SessionResult {
        work: "/w".to_owned(),
        apps: vec![
            CompletionRecord {
                package: "a.b".to_owned(),
                process_name: "a.b".to_owned(),
                launch_id: None,
                exit_status: 0,
                stdout: "o".to_owned(),
                stderr: "e".to_owned(),
                termination_reason: None,
            },
            CompletionRecord {
                package: "c.d".to_owned(),
                process_name: "c.d".to_owned(),
                launch_id: None,
                exit_status: -9,
                stdout: "o".to_owned(),
                stderr: "e".to_owned(),
                termination_reason: Some("package_request".to_owned()),
            },
        ],
    };
    assert_eq!(session_exit_status(&ok), 0);

    let fail_crash = SessionResult {
        work: "/w".to_owned(),
        apps: vec![CompletionRecord {
            package: "c.d".to_owned(),
            process_name: "c.d".to_owned(),
            launch_id: None,
            exit_status: -9,
            stdout: "o".to_owned(),
            stderr: "e".to_owned(),
            termination_reason: Some("crash".to_owned()),
        }],
    };
    assert_eq!(session_exit_status(&fail_crash), 1);

    let fail_code = SessionResult {
        work: "/w".to_owned(),
        apps: vec![CompletionRecord {
            package: "c.d".to_owned(),
            process_name: "c.d".to_owned(),
            launch_id: None,
            exit_status: 2,
            stdout: "o".to_owned(),
            stderr: "e".to_owned(),
            termination_reason: None,
        }],
    };
    assert_eq!(session_exit_status(&fail_code), 1);
}

#[test]
fn test_process_control_partial_invalid_and_supervise() {
    let (host, mut worker) = UnixStream::pair().expect("pair");
    let mut ctrl = ProcessControl::new(host).expect("ctrl");
    assert_eq!(ctrl.reported_pid().expect("none"), None);

    // Partial write: 1 byte then 3 bytes for PID 4242
    let pid_bytes = 4242u32.to_be_bytes();
    worker.write_all(&pid_bytes[..1]).expect("w1");
    assert_eq!(ctrl.reported_pid().expect("partial"), None);
    worker.write_all(&pid_bytes[1..]).expect("w2");
    assert_eq!(ctrl.reported_pid().expect("pid"), Some(4242));

    assert!(ctrl.terminate(9999).is_err());
    ctrl.terminate(4242).expect("terminate");
    assert!(ctrl.group_termination_requested());
    let mut cmd = [0u8; 1];
    std::io::Read::read_exact(&mut worker, &mut cmd).expect("read kill");
    assert_eq!(cmd[0], b'K');
    ctrl.close();

    // Out-of-range PID rejected
    let (host2, mut worker2) = UnixStream::pair().expect("pair2");
    let mut ctrl2 = ProcessControl::new(host2).expect("ctrl2");
    worker2.write_all(&0u32.to_be_bytes()).expect("zero");
    assert!(ctrl2.reported_pid().is_err());

    // Non-dedicated session rejected
    let (s1, _s2) = UnixStream::pair().expect("pair3");
    assert!(supervise_process(s1, 123, || Ok(())).is_err());

    // supervise_process_with skips session check for unit testing listener shutdown
    let (h4, mut w4) = UnixStream::pair().expect("pair4");
    let val = supervise_process_with(h4, 5150, false, || Ok(77)).expect("sup");
    assert_eq!(val, 77);
    let mut buf = [0u8; 4];
    std::io::Read::read_exact(&mut w4, &mut buf).expect("read pid");
    assert_eq!(u32::from_be_bytes(buf), 5150);
}

struct MockJobDispatch {
    pkg: String,
    sha: String,
    proc_name: String,
    stopped: AtomicBool,
    drained: AtomicBool,
}

impl AdmissionJobDispatch for MockJobDispatch {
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
        self.stopped.store(true, Ordering::Release);
    }
    fn drain(&self, _timeout: Duration) -> shiraz_session::Result<()> {
        self.drained.store(true, Ordering::Release);
        Ok(())
    }
}

struct MockBroker {
    lock: Mutex<()>,
    closed: AtomicBool,
    quiesced: Mutex<Vec<String>>,
    admissions: Mutex<HashMap<(String, String, String), u64>>,
    dispatches: Vec<Arc<MockJobDispatch>>,
}

impl AdmissionBroker for MockBroker {
    fn acquire_reservation(
        &self,
        package: &str,
        sha256: &str,
        process: &str,
    ) -> shiraz_session::Result<(u64, Vec<Arc<dyn AdmissionJobDispatch>>)> {
        let _g = self.lock.lock().expect("lock");
        if self.closed.load(Ordering::Acquire)
            || self
                .quiesced
                .lock()
                .expect("q")
                .iter()
                .any(|p| p == package)
        {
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
        let matching: Vec<Arc<dyn AdmissionJobDispatch>> = self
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
        let _g = self.lock.lock().expect("lock");
        let key = (package.to_owned(), sha256.to_owned(), process.to_owned());
        let mut adm = self.admissions.lock().expect("adm");
        if adm.get(&key).copied() == Some(token) {
            adm.remove(&key);
        }
    }
}

#[test]
fn test_foreground_admission_reserve_preempts_matching_and_releases() {
    let sha = "a".repeat(64);
    let d_match = Arc::new(MockJobDispatch {
        pkg: "org.fg.app".to_owned(),
        sha: sha.clone(),
        proc_name: "org.fg.app:bg".to_owned(),
        stopped: AtomicBool::new(false),
        drained: AtomicBool::new(false),
    });
    let d_other = Arc::new(MockJobDispatch {
        pkg: "org.fg.app".to_owned(),
        sha: sha.clone(),
        proc_name: "org.fg.app:other".to_owned(),
        stopped: AtomicBool::new(false),
        drained: AtomicBool::new(false),
    });
    let broker = MockBroker {
        lock: Mutex::new(()),
        closed: AtomicBool::new(false),
        quiesced: Mutex::new(Vec::new()),
        admissions: Mutex::new(HashMap::new()),
        dispatches: vec![Arc::clone(&d_match), Arc::clone(&d_other)],
    };

    let res = reserve_with(
        &broker,
        "org.fg.app",
        &sha,
        "org.fg.app:bg",
        Duration::from_secs(5),
        || {
            assert!(d_match.stopped.load(Ordering::Acquire));
            assert!(d_match.drained.load(Ordering::Acquire));
            assert!(!d_other.stopped.load(Ordering::Acquire));
            assert_eq!(broker.admissions.lock().expect("adm").len(), 1);
            Ok(42)
        },
    )
    .expect("reserve");
    assert_eq!(res, 42);
    assert!(broker.admissions.lock().expect("adm").is_empty());
}

struct FakeControlHost {
    running: Vec<String>,
    closed: bool,
}

impl HostControlOps for FakeControlHost {
    fn collect_events(&mut self) -> shiraz_session::Result<Vec<serde_json::Value>> {
        Ok(Vec::new())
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
            pid: 9001,
            launch_id: "0123456789abcdef0123456789abcdef".to_owned(),
            stdout: "/tmp/out.log".to_owned(),
            stderr: "/tmp/err.log".to_owned(),
            inbox: Some("/tmp/inbox".to_owned()),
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
        self.closed = true;
        Ok(())
    }
}

#[test]
fn test_host_control_serve_framing_and_operations() {
    let mut host = FakeControlHost {
        running: Vec::new(),
        closed: false,
    };
    let input = concat!(
        "{\"op\":\"start\",\"op\":\"start\"}\n", // duplicate key -> Invalid control request & continue
        "{\"op\":\"start\",\"package\":\"org.demo.app\",\"sha256\":\"",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "\"}\n",
        "{\"op\":\"status\"}\n",
        "{\"op\":\"identity\",\"package\":\"org.demo.app\"}\n",
        "{\"op\":\"stop\",\"package\":\"org.demo.app\",\"launch_id\":\"0123456789abcdef0123456789abcdef\"}\n",
        "{\"op\":\"shutdown\"}\n"
    );
    let mut out = Vec::new();
    serve_with(&mut host, true, BufReader::new(input.as_bytes()), &mut out).expect("serve");
    let text = String::from_utf8(out).expect("utf8");
    let lines: Vec<serde_json::Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).expect("json"))
        .collect();
    assert_eq!(lines[0], serde_json::json!({"ready": true, "protocol": 1}));
    assert_eq!(lines[1]["error"], "Invalid control request");
    assert_eq!(lines[2]["pid"], 9001);
    assert_eq!(lines[2]["inbox"], "/tmp/inbox");
    assert_eq!(lines[3]["running"], serde_json::json!(["org.demo.app"]));
    assert_eq!(lines[4]["found"], false);
    assert_eq!(lines[5]["stopped"], true);
    assert_eq!(lines[6]["ok"], true);
    assert!(host.closed);

    // Oversized frame (>4096B) replies Invalid control frame and terminates immediately
    let mut host2 = FakeControlHost {
        running: Vec::new(),
        closed: false,
    };
    let huge = format!("{{\"op\":\"{}\"}}\n", "x".repeat(4100));
    let mut out2 = Vec::new();
    serve_with(
        &mut host2,
        false,
        BufReader::new(huge.as_bytes()),
        &mut out2,
    )
    .expect("serve2");
    let text2 = String::from_utf8(out2).expect("utf8");
    let lines2: Vec<serde_json::Value> = text2
        .lines()
        .map(|l| serde_json::from_str(l).expect("json"))
        .collect();
    assert_eq!(lines2.len(), 2);
    assert_eq!(lines2[1]["error"], "Invalid control frame");
}

struct SyntheticWorker {
    pid: u32,
    code: Mutex<Option<i32>>,
    done: AtomicBool,
}

impl LaunchHandle for SyntheticWorker {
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

#[test]
fn test_host_session_lifecycle_quiesce_resume_retire_and_caps() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let bad_lib = tmp.path().join("bad_lib");
    fs::create_dir_all(&bad_lib).expect("mkdir");
    assert!(
        HostSession::new(
            &tmp.path().join("reg_bad"),
            HostSessionOptions {
                library: Some(bad_lib),
                ..HostSessionOptions::default()
            }
        )
        .is_err()
    );

    let reg_dir = tmp.path().join("reg");
    let reg = PackageRegistry::open(&reg_dir).expect("open reg");
    let (uid, sha) = enroll_apk(&reg, tmp.path(), "org.host.app");

    let workers: Arc<Mutex<Vec<Arc<SyntheticWorker>>>> = Arc::new(Mutex::new(Vec::new()));
    let workers_clone = Arc::clone(&workers);

    let host = HostSession::new(
        &reg_dir,
        HostSessionOptions {
            worker_launcher: Some(Arc::new(move |req, b_fd, c_fd, _l_fd| {
                // Verify sensitive env was scrubbed and control/broker FDs are valid
                assert!(!req.env.contains_key("SHIRAZ_BROKER_FD"));
                assert!(b_fd.as_raw_fd() >= 3);
                assert!(c_fd.as_raw_fd() >= 3);
                drop(b_fd);
                drop(c_fd);
                let w = Arc::new(SyntheticWorker {
                    pid: 5000 + workers_clone.lock().expect("w").len() as u32,
                    code: Mutex::new(Some(0)),
                    done: AtomicBool::new(false),
                });
                workers_clone.lock().expect("w").push(Arc::clone(&w));
                Ok(w as Arc<dyn LaunchHandle>)
            })),
            ..HostSessionOptions::default()
        },
    )
    .expect("host");

    let mode = fs::metadata(host.work_dir())
        .expect("meta")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o700);
    host.enter().expect("enter");

    let lid = host
        .start("org.host.app", Some(&sha), None, None, None, None)
        .expect("start");
    assert_eq!(host.running_packages(), vec!["org.host.app"]);

    // Duplicate primary package rejected
    assert!(
        host.start("org.host.app", Some(&sha), None, None, None, None)
            .is_err()
    );

    // Stop cleanly
    assert!(host.stop("org.host.app", &lid).expect("stop"));
    let events = host.collect().expect("collect");
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].package, "org.host.app");
    assert_eq!(events[0].exit_status, 0);

    // Quiesce -> Resume -> Retire
    assert!(host.quiesce("org.host.app", &sha, uid).expect("quiesce"));
    assert!(
        host.start("org.host.app", Some(&sha), None, None, None, None)
            .is_err()
    );
    assert!(host.resume("org.host.app", &sha, uid).expect("resume"));
    assert!(host.retire("org.host.app", &sha, uid).expect("retire"));
    assert_eq!(MAX_HOST_APPS, 16);

    host.close().expect("close");
    assert!(host.is_closed());

    // Verify M3 RLIMIT_NPROC headroom helper is wired
    assert!(art_sandbox_max_processes(&BTreeMap::new()) >= 1);
}

#[test]
fn test_direct_launch_gate_and_app_worker_validation() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().canonicalize().expect("canon");
    let reg_dir = root.join("reg");
    let reg = PackageRegistry::open(&reg_dir).expect("open reg");
    let (_uid, sha) = enroll_apk(&reg, &root, "org.gate.app");

    // 1. app_worker validation
    let paths = WorkerRuntimePaths {
        root: root.clone(),
        host: root.join("host"),
    };
    let bad_argc = vec!["w".to_owned(), "r".to_owned()];
    assert!(run_app_worker(&bad_argc, &BTreeMap::new(), &paths).is_err());

    let mut bad_ctl_env = BTreeMap::new();
    bad_ctl_env.insert("SHIRAZ_PROCESS_CONTROL_FD".to_owned(), "2".to_owned());
    let args_ok_len = vec![
        "w".to_owned(),
        reg_dir.to_string_lossy().into_owned(),
        "org.gate.app".to_owned(),
        sha.clone(),
        "5".to_owned(),
        "{}".to_owned(),
    ];
    assert!(run_app_worker(&args_ok_len, &bad_ctl_env, &paths).is_err());

    // Equal control_fd and broker_fd rejected
    let mut dup_ctl_env = BTreeMap::new();
    dup_ctl_env.insert("SHIRAZ_PROCESS_CONTROL_FD".to_owned(), "5".to_owned());
    assert!(run_app_worker(&args_ok_len, &dup_ctl_env, &paths).is_err());

    // 2. HostSession direct_launch gate: sandbox=true routes to worker even with SHIRAZ_DIRECT_LAUNCH=1
    let worker_invoked = Arc::new(AtomicBool::new(false));
    let worker_flag = Arc::clone(&worker_invoked);
    let host = HostSession::new(
        &reg_dir,
        HostSessionOptions {
            shiraz_root: Some(root),
            worker_launcher: Some(Arc::new(move |_req, b_fd, c_fd, _l_fd| {
                worker_flag.store(true, Ordering::Release);
                drop(b_fd);
                drop(c_fd);
                Ok(Arc::new(SyntheticWorker {
                    pid: 6001,
                    code: Mutex::new(Some(0)),
                    done: AtomicBool::new(false),
                }) as Arc<dyn LaunchHandle>)
            })),
            ..HostSessionOptions::default()
        },
    )
    .expect("host");
    host.enter().expect("enter");

    let mut ov = BTreeMap::new();
    ov.insert("SHIRAZ_DIRECT_LAUNCH".to_owned(), "1".to_owned());
    let sandbox_settings = LaunchSettings {
        sandbox: true,
        ..LaunchSettings::default()
    };
    let lid = host
        .start_with_env(
            "org.gate.app",
            Some(&sha),
            Some(sandbox_settings),
            None,
            None,
            None,
            Some(&ov),
        )
        .expect("start sandboxed");
    assert!(worker_invoked.load(Ordering::Acquire));
    assert!(host.stop("org.gate.app", &lid).expect("stop"));
    host.close().expect("close");
}

fn build_multi_activity_apk(path: &Path, package: &str, extra_activities: &str) {
    let manifest_xml = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
        <manifest xmlns:android=\"http://schemas.android.com/apk/res/android\" \
        package=\"{package}\" android:versionCode=\"1\" android:versionName=\"1.0\">\
        <uses-sdk android:minSdkVersion=\"24\" android:targetSdkVersion=\"27\" />\
        <application android:label=\"App {package}\">\
        <activity android:name=\".Main\" android:exported=\"true\">\
        <intent-filter>\
        <action android:name=\"android.intent.action.MAIN\" />\
        <category android:name=\"android.intent.category.LAUNCHER\" />\
        </intent-filter>\
        </activity>\
        {extra_activities}\
        </application>\
        </manifest>"
    );
    let file = File::create(path).expect("create apk");
    let mut zw = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zw.start_file("AndroidManifest.xml", opts)
        .expect("manifest");
    zw.write_all(manifest_xml.as_bytes()).expect("write");
    zw.start_file("classes.dex", opts).expect("dex");
    zw.write_all(&minimal_dex()).expect("write dex");
    zw.finish().expect("finish");
}

fn enroll_multi_apk(
    reg: &PackageRegistry,
    tmp: &Path,
    package: &str,
    extra_activities: &str,
) -> (u32, String) {
    let apk = tmp.join(format!("{package}.apk"));
    build_multi_activity_apk(&apk, package, extra_activities);
    let signer = Sha256::parse(&"a".repeat(64)).expect("sha");
    let verifier = StaticSignerVerifier::new(vec![signer]).expect("verifier");
    let rec = reg
        .enroll_with(&apk, &verifier, EnrollOptions::default())
        .expect("enroll");
    (rec.uid, rec.apk_sha256)
}

#[test]
fn test_child_launch_handle_real_process_no_deadlock() {
    // 1. Direct ChildLaunchHandle concurrency: reaper thread in wait(), caller in poll/wait_timeout/signal
    let child = std::process::Command::new("sleep")
        .arg("30")
        .spawn()
        .expect("spawn sleep");
    let handle = Arc::new(ChildLaunchHandle::new(child));
    let h_reap = Arc::clone(&handle);
    let reaper = std::thread::spawn(move || h_reap.wait());

    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(handle.poll().expect("poll live"), None);
    assert_eq!(
        handle
            .wait_timeout(Duration::from_millis(40))
            .expect("wait_timeout live"),
        None
    );
    handle.signal_group_term().expect("sigterm");
    // Note: `sleep` above shares test pgid unless setsid, so also fall back to child PID SIGTERM if needed
    let _ = rustix::process::kill_process(
        rustix::process::Pid::from_raw(handle.pid() as i32).expect("pid"),
        rustix::process::Signal::TERM,
    );
    let code = handle
        .wait_timeout(Duration::from_secs(2))
        .expect("wait_timeout exited")
        .expect("exited");
    assert_ne!(code, 0);
    assert_eq!(reaper.join().expect("join").expect("wait ok"), code);
    assert_eq!(handle.poll().expect("poll cached"), Some(code));

    // 2. HostSession with real OS child workers via SHIRAZ_APP_WORKER
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().canonicalize().expect("canon");
    let reg_dir = root.join("reg");
    let reg = PackageRegistry::open(&reg_dir).expect("open reg");
    let (_uid, sha) = enroll_apk(&reg, &root, "org.real.app");

    let worker_bin = root.join("mock_worker.sh");
    fs::write(&worker_bin, "#!/bin/sh\nsleep 30\n").expect("write script");
    fs::set_permissions(&worker_bin, fs::Permissions::from_mode(0o755)).expect("chmod");

    let mut ov = BTreeMap::new();
    ov.insert(
        "SHIRAZ_APP_WORKER".to_owned(),
        worker_bin.to_string_lossy().into_owned(),
    );

    let host = HostSession::new(
        &reg_dir,
        HostSessionOptions {
            shiraz_root: Some(root.clone()),
            env_overlay: Some(ov.clone()),
            ..HostSessionOptions::default()
        },
    )
    .expect("host");
    host.enter().expect("enter");

    let lid = host
        .start("org.real.app", Some(&sha), None, None, None, None)
        .expect("start real");
    let pid1 = host.running_app_pid("org.real.app").expect("pid1");
    assert!(host.collect().expect("collect while running").is_empty());
    assert!(host.stop("org.real.app", &lid).expect("stop real"));
    let ev = host.collect().expect("collect after stop");
    assert_eq!(ev.len(), 1);
    assert_eq!(
        rustix::process::test_kill_process(
            rustix::process::Pid::from_raw(pid1 as i32).expect("pid1")
        ),
        Err(rustix::io::Errno::SRCH)
    );

    // Timeout on live child must not deadlock and must close cleanly
    let _lid2 = host
        .start("org.real.app", Some(&sha), None, None, None, None)
        .expect("start real 2");
    let pid2 = host.running_app_pid("org.real.app").expect("pid2");
    assert!(host.wait(Some(Duration::from_millis(80))).is_err());
    assert!(host.is_closed());
    assert_eq!(
        rustix::process::test_kill_process(
            rustix::process::Pid::from_raw(pid2 as i32).expect("pid2")
        ),
        Err(rustix::io::Errno::SRCH)
    );

    // Close directly on live child without stop()
    let host2 = HostSession::new(
        &reg_dir,
        HostSessionOptions {
            shiraz_root: Some(root),
            env_overlay: Some(ov),
            ..HostSessionOptions::default()
        },
    )
    .expect("host2");
    host2.enter().expect("enter2");
    host2
        .start("org.real.app", Some(&sha), None, None, None, None)
        .expect("start real 3");
    let pid3 = host2.running_app_pid("org.real.app").expect("pid3");
    host2.close().expect("close2");
    assert_eq!(
        rustix::process::test_kill_process(
            rustix::process::Pid::from_raw(pid3 as i32).expect("pid3")
        ),
        Err(rustix::io::Errno::SRCH)
    );
}

#[test]
fn test_explicit_activity_open_activity_and_terminate_sibling_process() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().canonicalize().expect("canon");
    let reg_dir = root.join("reg");
    let reg = PackageRegistry::open(&reg_dir).expect("open reg");

    let (_caller_uid, caller_sha) = enroll_multi_apk(
        &reg,
        &root,
        "org.caller.app",
        "<activity android:name=\".Sibling\" android:exported=\"false\" android:process=\":sibling\" />",
    );
    let (target_uid, target_sha) = enroll_multi_apk(
        &reg,
        &root,
        "org.target.app",
        "<activity android:name=\".Second\" android:exported=\"true\" android:process=\":second\" />",
    );

    #[derive(Clone)]
    struct RecordedLaunch {
        package: String,
        component: Option<String>,
        settings_json: String,
        has_launch_channel: bool,
        pid: u32,
        worker: Arc<SyntheticWorker>,
        broker_fd_dup: Arc<Mutex<Option<OwnedFd>>>,
    }

    let launches: Arc<Mutex<Vec<RecordedLaunch>>> = Arc::new(Mutex::new(Vec::new()));
    let launches_clone = Arc::clone(&launches);

    let host = HostSession::new(
        &reg_dir,
        HostSessionOptions {
            shiraz_root: Some(root.clone()),
            worker_launcher: Some(Arc::new(move |req, b_fd, c_fd, l_fd| {
                let mut list = launches_clone.lock().expect("launches");
                let pid = 8100 + list.len() as u32;
                let worker = Arc::new(SyntheticWorker {
                    pid,
                    code: Mutex::new(Some(0)),
                    done: AtomicBool::new(false),
                });

                // Wire control_worker_fd so ProcessControl::reported_pid & terminate(b'K') work
                let w_ctl = Arc::clone(&worker);
                let mut ctl_stream = UnixStream::from(c_fd);
                std::thread::spawn(move || {
                    let _ = ctl_stream.write_all(&pid.to_be_bytes());
                    let _ = ctl_stream.flush();
                    let mut cmd = [0u8; 1];
                    if let Ok(1) = ctl_stream.read(&mut cmd)
                        && cmd[0] == b'K'
                    {
                        let _ = w_ctl.signal_group_kill();
                    }
                });

                let b_dup = if req.package == "org.caller.app" && req.component.is_none() {
                    rustix::io::fcntl_dupfd_cloexec(&b_fd, 3).ok()
                } else {
                    None
                };
                drop(b_fd);
                let has_lfd = l_fd.is_some();
                drop(l_fd);

                list.push(RecordedLaunch {
                    package: req.package.clone(),
                    component: req.component.clone(),
                    settings_json: req.settings_json.clone(),
                    has_launch_channel: has_lfd,
                    pid,
                    worker: Arc::clone(&worker),
                    broker_fd_dup: Arc::new(Mutex::new(b_dup)),
                });
                Ok(worker as Arc<dyn LaunchHandle>)
            })),
            ..HostSessionOptions::default()
        },
    )
    .expect("host");
    host.enter().expect("enter");

    let embed_in = root.join("embed_in.bin");
    let embed_frame = root.join("embed_frame.bin");
    fs::write(&embed_in, b"").expect("in");
    fs::write(&embed_frame, b"").expect("frame");
    let profile_path = root
        .join("config/app.properties")
        .to_string_lossy()
        .into_owned();
    let caller_settings = LaunchSettings {
        width: 720,
        height: 1280,
        frames: Some(12),
        snapshot: Some(root.join("snap.ppm").to_string_lossy().into_owned()),
        timeout: Some(15),
        log_level: LogLevel::Debug,
        native_code: true,
        device_profile: Some(profile_path.clone()),
        sandbox: true,
        allow_network: false,
        embed: Some(shiraz_types::EmbedPaths {
            input: embed_in.to_string_lossy().into_owned(),
            frame: embed_frame.to_string_lossy().into_owned(),
        }),
    };

    let caller_lid = host
        .start(
            "org.caller.app",
            Some(&caller_sha),
            Some(caller_settings),
            None,
            None,
            None,
        )
        .expect("start caller");

    let req = Requester {
        package: "org.caller.app".to_owned(),
        launch_id: LaunchId::parse(&caller_lid).expect("lid"),
    };

    // 1. Direct HostSession::start with component = Some(...)
    let (_ch_a, ch_b) = UnixStream::pair().expect("act pair");
    let direct_act_lid = host
        .start(
            "org.target.app",
            Some(&target_sha),
            None,
            Some(&req),
            Some("org.target.app.Second"),
            Some(OwnedFd::from(ch_b)),
        )
        .expect("explicit activity start");
    assert!(
        host.stop("org.target.app", &direct_act_lid)
            .expect("stop direct act")
    );
    let _ = host.collect().expect("collect direct act");

    // 2. ServiceBroker 1ZHS open_activity -> admit_activity_async over caller's broker_fd
    let caller_broker_fd = {
        let list = launches.lock().expect("l");
        list[0]
            .broker_fd_dup
            .lock()
            .expect("b")
            .take()
            .expect("caller broker fd")
    };
    let caller_broker_stream = UnixStream::from(caller_broker_fd);

    write_packet_sync(
        &caller_broker_stream,
        &serde_json::json!({
            "op": "open_activity",
            "package": "org.target.app",
            "component": "org.target.app.Second",
            "expected_uid": target_uid,
            "expected_sha256": target_sha,
        }),
        &[],
    )
    .expect("write open_activity");
    let (reply, fds) = read_packet_sync(&caller_broker_stream, Some(Duration::from_secs(5)), 1)
        .expect("read reply");
    assert_eq!(reply["ok"], true, "reply={reply}");
    assert_eq!(fds.len(), 1);
    drop(fds);

    // Verify only the 5 propagated settings were forwarded to the admitted activity
    let admitted = {
        let list = launches.lock().expect("l");
        list.last().expect("admitted").clone()
    };
    assert_eq!(admitted.package, "org.target.app");
    assert_eq!(admitted.component.as_deref(), Some("org.target.app.Second"));
    assert!(admitted.has_launch_channel);
    let prop_settings: LaunchSettings =
        serde_json::from_str(&admitted.settings_json).expect("settings json");
    assert_eq!(prop_settings.width, 720);
    assert_eq!(prop_settings.height, 1280);
    assert_eq!(prop_settings.log_level, LogLevel::Debug);
    assert!(prop_settings.native_code);
    assert_eq!(
        prop_settings.device_profile.as_deref(),
        Some(profile_path.as_str())
    );
    assert_eq!(prop_settings.frames, None);
    assert_eq!(prop_settings.snapshot, None);
    assert_eq!(prop_settings.timeout, None);
    assert!(prop_settings.sandbox);
    assert!(!prop_settings.allow_network);
    assert_eq!(prop_settings.embed, None);

    // 3. Sibling process of same package + 1ZHS terminate_process
    let _sib_lid = host
        .start(
            "org.caller.app",
            Some(&caller_sha),
            None,
            Some(&req),
            Some("org.caller.app.Sibling"),
            None,
        )
        .expect("start sibling");
    let sibling_pid = {
        let list = launches.lock().expect("l");
        list.last().expect("sib").pid
    };

    // Wait briefly for sibling's control thread to send its 4-byte BE PID
    std::thread::sleep(Duration::from_millis(30));

    write_packet_sync(
        &caller_broker_stream,
        &serde_json::json!({
            "op": "terminate_process",
            "pid": sibling_pid,
        }),
        &[],
    )
    .expect("write terminate_process");
    let (term_reply, _) = read_packet_sync(&caller_broker_stream, Some(Duration::from_secs(5)), 1)
        .expect("term reply");
    assert_eq!(term_reply["ok"], true, "term_reply={term_reply}");

    let events = host.collect().expect("collect sibling");
    let sib_ev = events
        .iter()
        .find(|e| e.process_name == "org.caller.app:sibling")
        .expect("sibling completion");
    assert_eq!(sib_ev.exit_status, -9);
    assert_eq!(
        sib_ev.termination_reason.as_deref(),
        Some("package_request")
    );
    assert_eq!(
        session_exit_status(&SessionResult {
            work: host.work_dir().to_string_lossy().into_owned(),
            apps: vec![sib_ev.clone()],
        }),
        0
    );

    drop(caller_broker_stream);
    // Mark remaining synthetic workers done and close
    for item in launches.lock().expect("l").iter() {
        let _ = item.worker.signal_group_term();
    }
    host.close().expect("close");
}

#[test]
fn test_app_worker_supervise_error_and_pre_spawn_control_fd_close() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().canonicalize().expect("canon");
    let host = root.join("context/art_standalone/out/host/linux-x86");
    let reg_dir = root.join("reg");
    let reg = PackageRegistry::open(&reg_dir).expect("open reg");
    let (_uid, sha) = enroll_apk(&reg, &root, "org.werr.app");
    let paths = WorkerRuntimePaths {
        root: root.clone(),
        host: host.clone(),
    };

    // 1. Pre-spawn failure (missing ART inputs): SuperviseGuard must close control_fd cleanly
    let (mut host_ctl1, worker_ctl1) = UnixStream::pair().expect("ctl pair 1");
    let (_host_b1, worker_b1) = UnixStream::pair().expect("broker pair 1");
    let mut env1 = BTreeMap::new();
    env1.insert(
        "SHIRAZ_PROCESS_CONTROL_FD".to_owned(),
        worker_ctl1.into_raw_fd().to_string(),
    );
    let args1 = vec![
        "w".to_owned(),
        reg_dir.to_string_lossy().into_owned(),
        "org.werr.app".to_owned(),
        sha.clone(),
        worker_b1.as_raw_fd().to_string(),
        "{}".to_owned(),
    ];
    assert!(run_app_worker(&args1, &env1, &paths).is_err());
    host_ctl1
        .set_read_timeout(Some(Duration::from_millis(200)))
        .expect("timeout");
    let mut probe_buf = [0u8; 1];
    assert_eq!(
        host_ctl1.read(&mut probe_buf).expect("eof on closed ctl"),
        0,
        "control_fd leaked after pre-spawn failure"
    );

    // 2. Non-dedicated-session error in supervise_process propagates out of run_app_worker
    fs::write(root.join("VERSION"), "9.9.9\n").expect("version");
    let inputs = runtime_inputs(HostOs::Linux, &root, &host, "jit").expect("inputs");
    for p in inputs.required {
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("mkdir");
        }
        fs::write(&p, b"stub").expect("write stub");
    }
    framework::write(&root);
    fs::write(host.join("bin/dalvikvm64"), "#!/bin/sh\nsleep 10\n").expect("vm");
    fs::set_permissions(
        host.join("bin/dalvikvm64"),
        fs::Permissions::from_mode(0o755),
    )
    .expect("chmod");

    let (_host_ctl2, worker_ctl2) = UnixStream::pair().expect("ctl pair 2");
    let (_host_b2, worker_b2) = UnixStream::pair().expect("broker pair 2");
    let mut env2 = BTreeMap::new();
    env2.insert("PATH".to_owned(), "/usr/bin:/bin".to_owned());
    env2.insert(
        "XDG_CONFIG_HOME".to_owned(),
        root.join("cfg").to_string_lossy().into_owned(),
    );
    env2.insert(
        "SHIRAZ_PROCESS_CONTROL_FD".to_owned(),
        worker_ctl2.into_raw_fd().to_string(),
    );
    let args2 = vec![
        "w".to_owned(),
        reg_dir.to_string_lossy().into_owned(),
        "org.werr.app".to_owned(),
        sha,
        worker_b2.as_raw_fd().to_string(),
        // This VM is a shell stub. Exercise the process observer directly,
        // without requiring a separately installed sandbox helper.
        r#"{"sandbox":false}"#.to_owned(),
    ];
    let err = run_app_worker(&args2, &env2, &paths).expect_err("non-session must fail");
    assert!(
        err.to_string()
            .contains("Process control requires a dedicated worker session"),
        "unexpected error: {err}"
    );
}

#[test]
fn test_retire_quiesce_stop_error_propagation_and_rust_activity_worker() {
    struct FailingStopWorker {
        pid: u32,
        done: AtomicBool,
    }
    impl LaunchHandle for FailingStopWorker {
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
            Err(shiraz_session::SessionError::Runtime(
                "injected stop error".to_owned(),
            ))
        }
        fn signal_group_kill(&self) -> shiraz_session::Result<()> {
            self.done.store(true, Ordering::Release);
            Ok(())
        }
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().canonicalize().expect("canon");
    let reg_dir = root.join("reg");
    let reg = PackageRegistry::open(&reg_dir).expect("open reg");
    let (uid, sha) = enroll_apk(&reg, &root, "org.stoperr.app");

    let handles: Arc<Mutex<Vec<Arc<FailingStopWorker>>>> = Arc::new(Mutex::new(Vec::new()));
    let h_clone = Arc::clone(&handles);
    let host = HostSession::new(
        &reg_dir,
        HostSessionOptions {
            worker_launcher: Some(Arc::new(move |_req, b_fd, c_fd, _l_fd| {
                drop(b_fd);
                drop(c_fd);
                let w = Arc::new(FailingStopWorker {
                    pid: 9200,
                    done: AtomicBool::new(false),
                });
                h_clone.lock().expect("h").push(Arc::clone(&w));
                Ok(w as Arc<dyn LaunchHandle>)
            })),
            ..HostSessionOptions::default()
        },
    )
    .expect("host");
    host.enter().expect("enter");

    host.start("org.stoperr.app", Some(&sha), None, None, None, None)
        .expect("start");
    let q_err = host
        .quiesce("org.stoperr.app", &sha, uid)
        .expect_err("quiesce must propagate stop error");
    assert!(q_err.to_string().contains("injected stop error"), "{q_err}");

    let r_err = host
        .retire("org.stoperr.app", &sha, uid)
        .expect_err("retire must propagate stop error");
    assert!(r_err.to_string().contains("injected stop error"), "{r_err}");

    for w in handles.lock().expect("h").iter() {
        let _ = w.signal_group_kill();
    }
    host.close().expect("close");

    let worker_root = root.join("worker-root");
    let bin = worker_root.join("bin-rust");
    fs::create_dir_all(&bin).unwrap();
    let cli = bin.join("shiraz-cli");
    fs::write(&cli, "#!/bin/sh\ntest \"$1\" = app-worker\n").unwrap();
    fs::set_permissions(&cli, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let session = HostSession::new(
        &reg_dir,
        HostSessionOptions {
            shiraz_root: Some(worker_root),
            env_overlay: Some(BTreeMap::from([
                (
                    "SHIRAZ_WORKER_CLI".into(),
                    cli.to_string_lossy().into_owned(),
                ),
                ("SHIRAZ_RUNTIME_LOADER".into(), String::new()),
            ])),
            ..HostSessionOptions::default()
        },
    )
    .unwrap();
    session.enter().unwrap();
    let (_, sha) = enroll_apk(&reg, &root, "org.rustworker.app");
    session
        .start("org.rustworker.app", Some(&sha), None, None, None, None)
        .unwrap();
    let result = session.wait(Some(Duration::from_secs(5))).unwrap();
    assert_eq!(result.apps[0].exit_status, 0);
    session.close().unwrap();
}

#[test]
fn rust_worker_spawner_invokes_cli_service_worker_with_fd_and_env_hygiene() {
    use shiraz_broker::services::{WorkerSpawnSpec, WorkerSpawner};
    use shiraz_session::service_worker::{
        RustWorkerSpawner, run_job_worker, run_receiver_worker, run_service_worker,
    };

    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let work_base = root.join("workers");
    let reg_dir = root.join("reg");
    let _reg = PackageRegistry::open(&reg_dir).expect("open reg");

    // Fake shiraz-cli binary verifying argv, inherited FDs, setsid, and scrubbed env vars.
    let fake_cli = root.join("shiraz-cli");
    let capture = root.join("captured_worker.json");
    let script = format!(
        r#"#!/usr/bin/env python3
import json, os, sys
ctrl = int(sys.argv[6])
sess = int(sys.argv[7])
os.write(ctrl, b"CTRL_OK")
os.write(sess, b"SESS_OK")
info = {{
    "argv": sys.argv[1:],
    "sid_eq_pid": os.getsid(0) == os.getpid(),
    "pgrp_eq_pid": os.getpgrp() == os.getpid(),
    "broker_fd_present": "SHIRAZ_BROKER_FD" in os.environ,
    "apps_present": "SHIRAZ_LAUNCHER_APPS" in os.environ,
    "inbox_present": "SHIRAZ_LAUNCHER_INBOX" in os.environ,
    "custom_env": os.environ.get("SHIRAZ_CUSTOM_MARKER", ""),
}}
with open({:?}, "w") as f:
    json.dump(info, f)
print("WORKER_STDOUT")
"#,
        capture.to_string_lossy()
    );
    fs::write(&fake_cli, script).expect("write fake cli");
    fs::set_permissions(&fake_cli, fs::Permissions::from_mode(0o755)).expect("chmod");

    let mut env = BTreeMap::new();
    env.insert("PATH".to_owned(), "/usr/bin:/bin".to_owned());
    env.insert("SHIRAZ_BROKER_FD".to_owned(), "99".to_owned());
    env.insert("SHIRAZ_LAUNCHER_APPS".to_owned(), "leak".to_owned());
    env.insert("SHIRAZ_LAUNCHER_INBOX".to_owned(), "/tmp/leak".to_owned());
    env.insert("SHIRAZ_CUSTOM_MARKER".to_owned(), "rust-ok".to_owned());

    let spawner = RustWorkerSpawner::new(None, env, work_base.clone()).with_cli_bin(fake_cli);

    let (ctrl_parent, ctrl_child) = UnixStream::pair().expect("ctrl pair");
    let (sess_parent, sess_child) = UnixStream::pair().expect("sess pair");
    let ctrl_fd_num = ctrl_child.as_raw_fd();
    let sess_fd_num = sess_child.as_raw_fd();

    let mut handle = spawner
        .spawn(WorkerSpawnSpec {
            worker_kind: "service".to_owned(),
            worker_module: "shiraz.service_worker".to_owned(),
            registry_root: reg_dir.clone(),
            package: "org.demo.svc".to_owned(),
            apk_sha256: "a".repeat(64),
            component: "org.demo.svc.MySvc".to_owned(),
            control_fd: OwnedFd::from(ctrl_child),
            session_fd: OwnedFd::from(sess_child),
            parent_pid: None,
            lifetime_fd: None,
        })
        .expect("spawn");

    let code = handle
        .wait_timeout(Duration::from_secs(5))
        .expect("wait")
        .expect("exited");
    assert_eq!(code, 0);

    let mut cbuf = [0u8; 16];
    let mut sbuf = [0u8; 16];
    let mut cp = ctrl_parent;
    let mut sp = sess_parent;
    let cn = cp.read(&mut cbuf).expect("read ctrl");
    let sn = sp.read(&mut sbuf).expect("read sess");
    assert_eq!(&cbuf[..cn], b"CTRL_OK");
    assert_eq!(&sbuf[..sn], b"SESS_OK");

    let info: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&capture).expect("read capture")).expect("json");
    assert_eq!(
        info["argv"],
        serde_json::json!([
            "service-worker",
            reg_dir.to_string_lossy(),
            "org.demo.svc",
            "a".repeat(64),
            "org.demo.svc.MySvc",
            ctrl_fd_num.to_string(),
            sess_fd_num.to_string()
        ])
    );
    assert_eq!(info["sid_eq_pid"], serde_json::json!(true));
    assert_eq!(info["pgrp_eq_pid"], serde_json::json!(true));
    assert_eq!(info["broker_fd_present"], serde_json::json!(false));
    assert_eq!(info["apps_present"], serde_json::json!(false));
    assert_eq!(info["inbox_present"], serde_json::json!(false));
    assert_eq!(info["custom_env"], serde_json::json!("rust-ok"));

    // Verify worker log files were created in work_base.
    let log_dirs: Vec<_> = fs::read_dir(&work_base)
        .expect("read work_base")
        .map(|e| e.unwrap().path())
        .collect();
    assert_eq!(log_dirs.len(), 1);
    assert!(
        fs::read_to_string(log_dirs[0].join("stdout.log"))
            .unwrap()
            .contains("WORKER_STDOUT")
    );

    // Argument validation checks for all three Rust worker entrypoints.
    let paths = WorkerRuntimePaths {
        root: root.to_path_buf(),
        host: root.to_path_buf(),
    };
    let empty_env = BTreeMap::new();
    assert!(run_service_worker(&["service-worker".into()], &empty_env, &paths).is_err());
    assert!(run_receiver_worker(&["receiver-worker".into()], &empty_env, &paths).is_err());
    assert!(run_job_worker(&["job-worker".into()], &empty_env, &paths).is_err());
    assert!(
        run_service_worker(
            &[
                "service-worker".into(),
                reg_dir.to_string_lossy().into_owned(),
                "p".into(),
                "s".into(),
                "c".into(),
                "5".into(),
                "5".into(),
            ],
            &empty_env,
            &paths,
        )
        .is_err()
    );
}
