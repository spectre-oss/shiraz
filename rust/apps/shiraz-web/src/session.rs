// SPDX-License-Identifier: GPL-3.0-only
//! Session state, APK library catalog, APK validation, attach-session heartbeat,
//! Shiraz runner subprocess lifecycle, logs, and event broadcasting.

use std::fs::{self, File};
use std::io::{self, Read};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::{broadcast, watch};
use zip::ZipArchive;

use crate::control::{self, ControlCommand, MAX_INPUT_COMMANDS};

/// Maximum accepted APK size (256 MiB, matching `go-server`).
pub const MAX_APK_BYTES: u64 = 256 << 20;

/// Maximum multipart framing overhead beyond `MAX_APK_BYTES` (1 MiB, matching `go-server`).
pub const MULTIPART_OVERHEAD_BYTES: u64 = 1 << 20;

/// Maximum run duration before killing the Shiraz child process group (30 minutes).
const RUN_TIMEOUT: Duration = Duration::from_secs(30 * 60);

/// Heartbeat expiry for `--attach-session` mode (matches `go-server/attach.go`).
const ATTACH_MAX_AGE: Duration = Duration::from_secs(15);

/// Event JSON object broadcast to connected WebRTC `"control"` data channels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerEvent {
    #[serde(rename = "type")]
    pub kind: String,
    pub message: String,
}

impl ServerEvent {
    pub fn new(kind: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            message: message.into(),
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self)
            .unwrap_or_else(|_| r#"{"type":"error","message":"encode failed"}"#.to_string())
    }
}

/// Entry returned by `GET /apps` (matching `go-server/library.go`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibraryApp {
    pub id: String,
    pub name: String,
    pub file: String,
    pub version: String,
    pub note: String,
    pub available: bool,
}

#[derive(Debug, Deserialize)]
struct CompatCatalog {
    #[serde(default, rename = "APKs", alias = "apks")]
    apks: Vec<CompatCatalogEntry>,
}

#[derive(Debug, Deserialize)]
struct CompatCatalogEntry {
    #[serde(default, rename = "File", alias = "file")]
    file: String,
    #[serde(default, rename = "Name", alias = "name")]
    name: String,
    #[serde(default, rename = "Version", alias = "version")]
    version: String,
}

struct SessionInner {
    running: bool,
    stopping: bool,
    app_name: String,
    frame: Option<PathBuf>,
    input: Option<PathBuf>,
    commands: usize,
    latest_log_dir: Option<PathBuf>,
    latest_run_started: Option<SystemTime>,
    active_runs: usize,
}

/// Shared application state across HTTP, WebRTC, and runner tasks.
pub struct AppState {
    pub root: PathBuf,
    pub attach: Option<PathBuf>,
    pub token: Option<String>,
    pub ice_ip: IpAddr,
    inner: Mutex<SessionInner>,
    events_tx: broadcast::Sender<String>,
    shutdown_tx: watch::Sender<bool>,
    shutdown_rx: watch::Receiver<bool>,
    runs_idle: tokio::sync::Notify,
}

/// Snapshot of session status sent to a newly opened WebRTC control channel.
#[derive(Debug, Clone)]
pub struct InitialChannelState {
    pub attached: bool,
    pub running: bool,
    pub app_name: String,
}

/// RAII guard that releases the `running` reservation if an upload/launch fails before spawning.
pub struct RunReservation {
    state: Arc<AppState>,
    committed: bool,
}

impl RunReservation {
    pub fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for RunReservation {
    fn drop(&mut self) {
        if !self.committed
            && let Ok(mut inner) = self.state.inner.lock()
        {
            inner.running = false;
        }
    }
}

impl AppState {
    pub fn new(
        root: PathBuf,
        attach: Option<PathBuf>,
        token: Option<String>,
        ice_ip: IpAddr,
    ) -> Arc<Self> {
        let (events_tx, _) = broadcast::channel(512);
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let token = token.filter(|t| !t.is_empty());
        Arc::new(Self {
            root,
            attach,
            token,
            ice_ip,
            inner: Mutex::new(SessionInner {
                running: false,
                stopping: false,
                app_name: String::new(),
                frame: None,
                input: None,
                commands: 0,
                latest_log_dir: None,
                latest_run_started: None,
                active_runs: 0,
            }),
            events_tx,
            shutdown_tx,
            shutdown_rx,
            runs_idle: tokio::sync::Notify::new(),
        })
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<String> {
        self.events_tx.subscribe()
    }

    pub fn shutdown_receiver(&self) -> watch::Receiver<bool> {
        self.shutdown_rx.clone()
    }

    pub fn broadcast(&self, event: ServerEvent) {
        let _ = self.events_tx.send(event.to_json());
    }

    pub fn initial_channel_state(&self) -> InitialChannelState {
        match self.inner.lock() {
            Ok(inner) => InitialChannelState {
                attached: self.attach.is_some(),
                running: inner.running,
                app_name: inner.app_name.clone(),
            },
            Err(_) => InitialChannelState {
                attached: self.attach.is_some(),
                running: false,
                app_name: String::new(),
            },
        }
    }

    pub fn current_frame_path(&self) -> Option<PathBuf> {
        self.inner.lock().ok().and_then(|inner| inner.frame.clone())
    }

    pub fn verify_bearer_token(&self, auth_header: Option<&str>) -> bool {
        let Some(expected) = self.token.as_deref() else {
            return true;
        };
        let Some(header) = auth_header else {
            return false;
        };
        let Some(provided) = header.strip_prefix("Bearer ") else {
            return false;
        };
        constant_time_eq(expected.as_bytes(), provided.as_bytes())
    }

    pub fn is_attached(&self) -> bool {
        self.attach.is_some()
    }

    pub fn reserve_run(self: &Arc<Self>) -> Result<RunReservation, &'static str> {
        let mut inner = self.inner.lock().map_err(|_| "internal state error")?;
        if self.attach.is_some() {
            return Err("uploads are disabled for an externally managed session");
        }
        if inner.running || inner.stopping {
            return Err("an APK is already running or server is stopping");
        }
        inner.running = true;
        Ok(RunReservation {
            state: Arc::clone(self),
            committed: false,
        })
    }

    /// Commit a reserved run and spawn the Shiraz runner task.
    pub fn accept_run(
        self: &Arc<Self>,
        reservation: RunReservation,
        dir: PathBuf,
        apk_path: PathBuf,
        name: String,
        digest: String,
    ) -> Result<(), &'static str> {
        {
            let mut inner = self.inner.lock().map_err(|_| "internal state error")?;
            if inner.stopping {
                inner.running = false;
                let _ = fs::remove_dir_all(&dir);
                return Err("server is shutting down");
            }
            inner.app_name = name.clone();
            inner.latest_log_dir = Some(self.root.join("build").join("runs").join(digest));
            inner.latest_run_started = Some(SystemTime::now());
            inner.active_runs += 1;
        }
        reservation.commit();
        self.broadcast(ServerEvent::new("app", name));
        let state = Arc::clone(self);
        tokio::spawn(async move {
            state.run_apk(dir, apk_path).await;
        });
        Ok(())
    }

    /// Begin graceful shutdown and wait for active runs (up to `timeout`).
    pub async fn shutdown(&self, timeout: Duration) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.stopping = true;
        }
        let _ = self.shutdown_tx.send(true);
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let remaining = self.inner.lock().map(|i| i.active_runs).unwrap_or(0);
            if remaining == 0 {
                return;
            }
            if tokio::time::timeout_at(deadline, self.runs_idle.notified())
                .await
                .is_err()
            {
                return;
            }
        }
    }

    /// Validate and send a control command to the running session's live input file.
    pub fn send_input(&self, cmd: &ControlCommand) -> Result<(), String> {
        let line = control::format_input_line(cmd).map_err(|e| e.to_string())?;
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "internal state error".to_string())?;
        if !inner.running {
            return Err("no running app".to_string());
        }
        let Some(input_path) = inner.input.clone() else {
            return Err("no running app".to_string());
        };
        if let Some(attach_dir) = self.attach.as_deref()
            && !attached_alive(attach_dir, SystemTime::now())
        {
            return Err("no running app".to_string());
        }
        if inner.commands >= MAX_INPUT_COMMANDS {
            return Err("input command limit reached".to_string());
        }
        let added = control::append_input_line(&input_path, &line).map_err(|e| e.to_string())?;
        inner.commands += added;
        Ok(())
    }

    /// List library apps matching `go-server/library.go`.
    pub fn list_apps(&self) -> Vec<LibraryApp> {
        let mut apps = vec![LibraryApp {
            id: "probe".to_string(),
            name: "Android API Probe".to_string(),
            file: "build/android-api-probe/api-probe-unsigned.apk".to_string(),
            version: String::new(),
            note: "200 checks and manual procedures. Some APIs remain unsupported.".to_string(),
            available: false,
        }];

        let catalog_path = self.root.join("config").join("compatibility-apks.json");
        if let Ok(data) = fs::read(&catalog_path)
            && let Ok(catalog) = serde_json::from_slice::<CompatCatalog>(&data)
        {
            for (i, entry) in catalog.apks.into_iter().enumerate() {
                let p = Path::new(&entry.file);
                let is_basename =
                    p.file_name().and_then(|s| s.to_str()) == Some(entry.file.as_str());
                let is_apk = p
                    .extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| ext == "apk");
                if !is_basename || !is_apk {
                    continue;
                }
                apps.push(LibraryApp {
                    id: format!("corpus-{i}"),
                    name: entry.name,
                    version: entry.version,
                    file: format!("context/apks/{}", entry.file),
                    note: "Compatibility test APK. Successful launch and functionality are not guaranteed."
                        .to_string(),
                    available: false,
                });
            }
        }

        for app in &mut apps {
            let full = self.root.join(&app.file);
            app.available = fs::metadata(full)
                .map(|m| m.is_file() && m.len() > 0 && m.len() <= MAX_APK_BYTES)
                .unwrap_or(false);
        }

        apps
    }

    /// Read saved logs (`runner.log`, `stdout.log`, `stderr.log`) for the latest run.
    pub fn read_saved_logs(&self) -> Option<String> {
        let (log_dir, started) = {
            let inner = self.inner.lock().ok()?;
            (inner.latest_log_dir.clone()?, inner.latest_run_started?)
        };

        let mut out = String::new();
        for name in ["runner.log", "stdout.log", "stderr.log"] {
            let path = log_dir.join(name);
            let Ok(meta) = fs::metadata(&path) else {
                continue;
            };
            if let Ok(mtime) = meta.modified()
                && mtime < started
            {
                continue;
            }
            let Ok(content) = fs::read_to_string(&path) else {
                continue;
            };
            out.push('[');
            out.push_str(name);
            out.push_str("]\n");
            out.push_str(&content);
            out.push('\n');
        }
        Some(out)
    }

    /// Poll an externally managed `--attach-session` directory (matches `go-server/attach.go`).
    pub fn refresh_attached(&self, now: SystemTime) {
        let Some(dir) = self.attach.as_deref() else {
            return;
        };
        let active = attached_alive(dir, now);
        let changed = {
            let Ok(mut inner) = self.inner.lock() else {
                return;
            };
            let changed = inner.running != active;
            inner.running = active;
            if active {
                inner.input = Some(dir.join("input.txt"));
                inner.frame = Some(dir.join("frame.ppm"));
                inner.app_name = "Attached session".to_string();
                if changed {
                    inner.commands = 0;
                }
            } else {
                inner.input = None;
                inner.frame = None;
                inner.app_name.clear();
            }
            changed
        };
        if changed {
            if active {
                self.broadcast(ServerEvent::new("app", "Attached session"));
                self.broadcast(ServerEvent::new("status", "Running attached session"));
            } else {
                self.broadcast(ServerEvent::new("status", "Ready"));
            }
        }
    }

    /// Start background heartbeat polling for `--attach-session`.
    pub fn start_attach_monitor(self: &Arc<Self>) {
        if self.attach.is_none() {
            return;
        }
        self.refresh_attached(SystemTime::now());
        let state = Arc::clone(self);
        tokio::spawn(async move {
            let mut shutdown = state.shutdown_receiver();
            let mut ticker = tokio::time::interval(Duration::from_secs(1));
            loop {
                tokio::select! {
                    _ = shutdown.changed() => break,
                    _ = ticker.tick() => state.refresh_attached(SystemTime::now()),
                }
            }
        });
    }

    async fn run_apk(self: Arc<Self>, dir: PathBuf, apk_path: PathBuf) {
        struct RunGuard {
            state: Arc<AppState>,
            dir: PathBuf,
        }
        impl Drop for RunGuard {
            fn drop(&mut self) {
                if let Ok(mut inner) = self.state.inner.lock() {
                    inner.running = false;
                    inner.app_name.clear();
                    inner.input = None;
                    inner.frame = None;
                    inner.active_runs = inner.active_runs.saturating_sub(1);
                }
                let _ = fs::remove_dir_all(&self.dir);
                self.state.runs_idle.notify_waiters();
            }
        }

        let _guard = RunGuard {
            state: Arc::clone(&self),
            dir: dir.clone(),
        };

        let log_dir = self
            .inner
            .lock()
            .ok()
            .and_then(|i| i.latest_log_dir.clone());
        let Some(log_dir) = log_dir else {
            self.broadcast(ServerEvent::new("error", "missing log directory"));
            return;
        };
        if let Err(e) = fs::create_dir_all(&log_dir) {
            self.broadcast(ServerEvent::new("error", e.to_string()));
            return;
        }
        let log_path = log_dir.join("runner.log");
        let log_file = match tokio::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&log_path)
            .await
        {
            Ok(f) => Arc::new(tokio::sync::Mutex::new(f)),
            Err(e) => {
                self.broadcast(ServerEvent::new("error", e.to_string()));
                return;
            }
        };

        self.broadcast(ServerEvent::new("status", "Starting Shiraz"));

        let input_path = dir.join("input.txt");
        if let Err(e) = fs::write(&input_path, b"") {
            self.broadcast(ServerEvent::new("error", e.to_string()));
            return;
        }
        let frame_path = dir.join("frame.ppm");
        if let Ok(mut inner) = self.inner.lock() {
            inner.input = Some(input_path.clone());
            inner.frame = Some(frame_path.clone());
            inner.commands = 0;
        }

        let mut cmd = build_runner_command(&self.root, &apk_path, &frame_path, &input_path);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd.process_group(0);

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                self.broadcast(ServerEvent::new("error", e.to_string()));
                return;
            }
        };

        self.broadcast(ServerEvent::new("status", "Running"));

        let pid = child.id();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        let state_out = Arc::clone(&self);
        let log_out = Arc::clone(&log_file);
        let out_task = tokio::spawn(async move {
            if let Some(stdout) = stdout {
                stream_child_pipe(stdout, state_out, log_out).await;
            }
        });

        let state_err = Arc::clone(&self);
        let log_err = Arc::clone(&log_file);
        let err_task = tokio::spawn(async move {
            if let Some(stderr) = stderr {
                stream_child_pipe(stderr, state_err, log_err).await;
            }
        });

        let mut shutdown = self.shutdown_receiver();
        let mut timed_out = false;
        let exit_result = tokio::select! {
            res = child.wait() => Some(res),
            _ = tokio::time::sleep(RUN_TIMEOUT) => {
                timed_out = true;
                if let Some(p) = pid {
                    kill_process_group(p);
                }
                let _ = child.wait().await;
                None
            }
            _ = shutdown.changed() => {
                if let Some(p) = pid {
                    kill_process_group(p);
                }
                let _ = child.wait().await;
                None
            }
        };

        let _ = out_task.await;
        let _ = err_task.await;

        if timed_out {
            self.broadcast(ServerEvent::new("error", "Run timed out after 30 minutes"));
        } else if let Some(res) = exit_result {
            match res {
                Ok(status) if status.success() => {
                    self.broadcast(ServerEvent::new("status", "Shiraz exited successfully"));
                }
                Ok(status) => {
                    self.broadcast(ServerEvent::new(
                        "error",
                        format!("Shiraz exited: {status}"),
                    ));
                }
                Err(e) => {
                    self.broadcast(ServerEvent::new("error", format!("Shiraz exited: {e}")));
                }
            }
        }
    }
}

fn build_runner_command(
    root: &Path,
    apk_path: &Path,
    frame_path: &Path,
    input_path: &Path,
) -> Command {
    let mut cmd = if let Ok(runner) = std::env::var("SHIRAZ_RUNNER")
        && !runner.is_empty()
    {
        let mut c = Command::new(runner);
        c.arg("run").arg(apk_path);
        c
    } else if root.join("src/shiraz/cli.py").is_file() {
        let mut c = Command::new("python3");
        c.arg("-m").arg("shiraz").arg("run").arg(apk_path);
        c.env("PYTHONPATH", root.join("src"));
        c
    } else {
        let mut c = Command::new("shiraz");
        c.arg("run").arg(apk_path);
        c
    };

    cmd.current_dir(root)
        .env("PYTHONUNBUFFERED", "1")
        .env("SDL_VIDEODRIVER", "dummy")
        .env("SDL_RENDER_DRIVER", "software")
        .env("SHIRAZ_PRESENT_SNAPSHOT", frame_path)
        .env("SHIRAZ_LIVE_INPUT", input_path);
    cmd
}

fn kill_process_group(pid: u32) {
    // SAFETY: `kill(-pid, SIGKILL)` targets only the child process group created with `process_group(0)`.
    if let Ok(pgid) = i32::try_from(pid) {
        unsafe {
            libc::kill(-pgid, libc::SIGKILL);
        }
    }
}

async fn stream_child_pipe<R: tokio::io::AsyncRead + Unpin>(
    pipe: R,
    state: Arc<AppState>,
    log_file: Arc<tokio::sync::Mutex<tokio::fs::File>>,
) {
    let mut reader = BufReader::new(pipe);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) => break,
            Ok(_) => {
                let trimmed = line.trim_end_matches(['\r', '\n']);
                {
                    let mut f = log_file.lock().await;
                    let _ = f.write_all(trimmed.as_bytes()).await;
                    let _ = f.write_all(b"\n").await;
                }
                state.broadcast(ServerEvent::new("log", trimmed));
            }
            Err(e) => {
                state.broadcast(ServerEvent::new("error", e.to_string()));
                break;
            }
        }
    }
}

/// Validate that a session attachment directory is a real directory (not a symlink).
pub fn validate_attach_dir(dir: &Path) -> Result<PathBuf, String> {
    let abs = if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| e.to_string())?
            .join(dir)
    };
    let meta = fs::symlink_metadata(&abs).map_err(|e| e.to_string())?;
    if !meta.file_type().is_dir() || meta.file_type().is_symlink() {
        return Err("attachment must be a real directory".to_string());
    }
    Ok(abs)
}

/// Returns true if the external supervisor's `active` heartbeat file is fresh (<15s old).
pub fn attached_alive(dir: &Path, now: SystemTime) -> bool {
    let Ok(meta) = fs::symlink_metadata(dir.join("active")) else {
        return false;
    };
    if !meta.file_type().is_file() {
        return false;
    }
    let Ok(mtime) = meta.modified() else {
        return false;
    };
    match now.duration_since(mtime) {
        Ok(age) => age < ATTACH_MAX_AGE,
        Err(err) => err.duration() <= Duration::from_secs(1),
    }
}

/// Validate that a file is a ZIP archive containing both `AndroidManifest.xml` and `classes.dex`.
pub fn valid_apk(path: &Path) -> Result<(), String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut archive = ZipArchive::new(file).map_err(|e| e.to_string())?;
    let mut has_manifest = false;
    let mut has_dex = false;
    for i in 0..archive.len() {
        let entry = archive.by_index_raw(i).map_err(|e| e.to_string())?;
        match entry.name() {
            "AndroidManifest.xml" => has_manifest = true,
            "classes.dex" => has_dex = true,
            _ => {}
        }
        if has_manifest && has_dex {
            return Ok(());
        }
    }
    Err("APK needs AndroidManifest.xml and classes.dex".to_string())
}

/// Copy up to `MAX_APK_BYTES` from `reader` into `dest_path`, returning `(bytes_written, sha256_hex)`.
pub fn copy_bounded_apk<R: Read>(mut reader: R, dest_path: &Path) -> Result<(u64, String), String> {
    let mut out = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(dest_path)
        .map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        let n = reader.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > MAX_APK_BYTES {
            drop(out);
            let _ = fs::remove_file(dest_path);
            return Err("oversized APK".to_string());
        }
        use std::io::Write as _;
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        hasher.update(&buf[..n]);
    }
    if total == 0 {
        drop(out);
        let _ = fs::remove_file(dest_path);
        return Err("empty APK".to_string());
    }
    Ok((total, hex_lower(&hasher.finalize())))
}

/// Create a unique temporary directory under `<root>/build/<prefix>...`.
pub fn create_run_temp_dir(root: &Path, prefix: &str) -> io::Result<PathBuf> {
    let build_dir = root.join("build");
    fs::create_dir_all(&build_dir)?;
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for attempt in 0..32u32 {
        let candidate = build_dir.join(format!("{prefix}{}-{nanos}-{attempt}", std::process::id()));
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to create unique temp directory",
    ))
}

/// Lowercase hex encoding helper.
pub fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Constant-time byte slice equality check for bearer token authentication.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    let max_len = a.len().max(b.len());
    for i in 0..max_len {
        let ba = a.get(i).copied().unwrap_or(0);
        let bb = b.get(i).copied().unwrap_or(0);
        diff |= usize::from(ba ^ bb);
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::Ipv4Addr;
    use std::os::unix::fs::symlink;

    pub fn write_test_apk(path: &Path, include_manifest: bool, include_dex: bool) {
        let file = File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let opts = zip::write::SimpleFileOptions::default();
        if include_manifest {
            zip.start_file("AndroidManifest.xml", opts).unwrap();
            zip.write_all(b"manifest").unwrap();
        }
        if include_dex {
            zip.start_file("classes.dex", opts).unwrap();
            zip.write_all(b"dex").unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn valid_apk_checks_required_entries() {
        let dir = tempfile::tempdir().unwrap();
        let ok = dir.path().join("ok.apk");
        let missing_dex = dir.path().join("nodex.apk");
        let missing_manifest = dir.path().join("nomf.apk");
        write_test_apk(&ok, true, true);
        write_test_apk(&missing_dex, true, false);
        write_test_apk(&missing_manifest, false, true);

        assert!(valid_apk(&ok).is_ok());
        assert!(valid_apk(&missing_dex).is_err());
        assert!(valid_apk(&missing_manifest).is_err());
    }

    #[test]
    fn constant_time_eq_and_bearer_auth() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(
            dir.path().to_path_buf(),
            None,
            Some("secret-token".to_string()),
            IpAddr::V4(Ipv4Addr::LOCALHOST),
        );
        assert!(state.verify_bearer_token(Some("Bearer secret-token")));
        assert!(!state.verify_bearer_token(Some("Bearer wrong-token")));
        assert!(!state.verify_bearer_token(Some("Basic secret-token")));
        assert!(!state.verify_bearer_token(None));

        let open = AppState::new(
            dir.path().to_path_buf(),
            None,
            None,
            IpAddr::V4(Ipv4Addr::LOCALHOST),
        );
        assert!(open.verify_bearer_token(None));
    }

    #[test]
    fn attached_session_checks_real_dir_and_heartbeat() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("link");
        symlink(dir.path(), &link).unwrap();
        assert!(validate_attach_dir(dir.path()).is_ok());
        assert!(validate_attach_dir(&link).is_err());

        let active = dir.path().join("active");
        assert!(!attached_alive(dir.path(), SystemTime::now()));
        fs::write(&active, b"").unwrap();
        assert!(attached_alive(dir.path(), SystemTime::now()));
        assert!(!attached_alive(
            dir.path(),
            SystemTime::now() + Duration::from_secs(20)
        ));
    }

    #[test]
    fn library_lists_probe_and_filters_traversal() {
        let dir = tempfile::tempdir().unwrap();
        let cfg_dir = dir.path().join("config");
        fs::create_dir_all(&cfg_dir).unwrap();
        fs::write(
            cfg_dir.join("compatibility-apks.json"),
            r#"{"APKs":[
                {"File":"good.apk","Name":"Good App","Version":"1.0"},
                {"File":"../escape.apk","Name":"Evil","Version":"1.0"},
                {"File":"notapk.txt","Name":"Text","Version":"1.0"}
            ]}"#,
        )
        .unwrap();
        let state = AppState::new(
            dir.path().to_path_buf(),
            None,
            None,
            IpAddr::V4(Ipv4Addr::LOCALHOST),
        );
        let apps = state.list_apps();
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].id, "probe");
        assert_eq!(apps[1].id, "corpus-0");
        assert_eq!(apps[1].name, "Good App");
        assert!(!apps[1].available);
    }
}
