// SPDX-License-Identifier: GPL-3.0-only
//! Persistent Tokio Unix socket server (`control.sock`), `HostSession` supervision,
//! Wayland display detection, and PID/inode-guarded graceful shutdown.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener as StdUnixListener, UnixStream as StdUnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use shiraz_aot::{
    BOOT_JARS, MemoryWarmer, aot_cache_root, app_aot_ready, art_isa, boot_image_ready,
    ensure_app_aot, ensure_boot_and_framework_aot, framework_aot_ready,
};
use shiraz_art::WarmArtPool;
use shiraz_desktop::ensure_mime_apk_handler;
use shiraz_platform::abi::{HostOs, host_out_dir};
use shiraz_platform::lock::{AdvisoryLock, LockMode, ensure_private_dir};
use shiraz_platform::nix_env::ensure_nix_runtime_env;
use shiraz_platform::paths::{
    control_socket_path, default_registry_dir, resolve_non_strict, status_json_path,
};
use shiraz_platform::perf_boost::boost_gpu_freq;
use shiraz_session::{HostSession, HostSessionOptions};
use shiraz_types::{LaunchSettings, normalize_settings};
use shiraz_wire::daemon_ipc::{
    ConfigureArgs, DaemonReply, DaemonRequest, DaemonState, DaemonStatus, InstalledAppSummary,
    LaunchArgs, MAX_REQUEST_BYTES,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::Notify;

use crate::apps::{LabelCache, install_app, list_installed_apps, uninstall_app};
use crate::optimizer::{
    OptimizationCoordinator, OptimizePassContext, run_optimization_pass, trigger_optimize_async,
};
use crate::resources::DaemonResourceHub;
use crate::status::{
    DaemonConfig, DaemonMutableState, DaemonRuntimeError, Result, publish_status,
    write_disabled_status_if_owner,
};

/// Discovers `(shiraz_root, host_dir)` from explicit overrides, `SHIRAZ_HOME`, `cwd`,
/// `current_exe()`, or `$HOME/shiraz`.
pub fn resolve_shiraz_paths(
    shiraz_root: Option<&Path>,
    host_dir: Option<&Path>,
    env: &BTreeMap<String, String>,
) -> (PathBuf, PathBuf) {
    let cwd = std::env::current_dir().ok();
    let exe = std::env::current_exe().ok();
    resolve_shiraz_paths_with(shiraz_root, host_dir, cwd.as_deref(), exe.as_deref(), env)
}

pub fn resolve_shiraz_paths_with(
    shiraz_root: Option<&Path>,
    host_dir: Option<&Path>,
    cwd: Option<&Path>,
    exe: Option<&Path>,
    env: &BTreeMap<String, String>,
) -> (PathBuf, PathBuf) {
    let is_root_dir = |cand: &Path| {
        cand.join("VERSION").is_file()
            && (cand.join("build").is_dir() || cand.join("context/art_standalone").is_dir())
    };

    let root = shiraz_root
        .map(PathBuf::from)
        .or_else(|| {
            env.get("SHIRAZ_HOME")
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .filter(|p| p.join("VERSION").is_file())
        })
        .or_else(|| {
            cwd.and_then(|dir| {
                dir.ancestors()
                    .find(|p| is_root_dir(p))
                    .map(Path::to_path_buf)
            })
        })
        .or_else(|| {
            exe.and_then(|p| {
                std::fs::canonicalize(p)
                    .ok()
                    .or_else(|| Some(p.to_path_buf()))
            })
            .and_then(|canon| {
                canon
                    .ancestors()
                    .find(|p| is_root_dir(p))
                    .map(Path::to_path_buf)
            })
        })
        .or_else(|| {
            env.get("HOME")
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    std::env::var_os("HOME")
                        .filter(|s| !s.is_empty())
                        .map(PathBuf::from)
                })
                .map(|home| home.join("shiraz"))
                .filter(|cand| is_root_dir(cand))
        })
        .unwrap_or_else(|| {
            cwd.map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."))
        });

    let os = HostOs::current().unwrap_or(HostOs::Linux);
    let host = host_dir
        .map(PathBuf::from)
        .unwrap_or_else(|| host_out_dir(Some(&root.join("context/art_standalone")), os));

    (root, host)
}

fn is_unix_socket(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|m| m.file_type().is_socket())
        .unwrap_or(false)
}

/// Resolves live `WAYLAND_DISPLAY` socket (`spectre_daemon._resolve_wayland_display`).
pub fn resolve_wayland_display(
    requested: Option<&str>,
    configured: &str,
    env: &BTreeMap<String, String>,
) -> String {
    let uid = rustix::process::getuid().as_raw();
    let rt_dir = env
        .get("XDG_RUNTIME_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(format!("/run/user/{uid}")));

    let env_wl = env.get("WAYLAND_DISPLAY").map(String::as_str).unwrap_or("");
    for raw in [
        requested.unwrap_or("").trim(),
        configured.trim(),
        env_wl.trim(),
    ] {
        if raw.is_empty() {
            continue;
        }
        let cand_path = Path::new(raw);
        let sock = if cand_path.is_absolute() {
            cand_path.to_path_buf()
        } else {
            rt_dir.join(cand_path)
        };
        if is_unix_socket(&sock) {
            return raw.to_owned();
        }
    }

    if let Ok(entries) = std::fs::read_dir(&rt_dir) {
        let mut sockets: Vec<(i128, String)> = Vec::new();
        for entry in entries.flatten() {
            let name_os = entry.file_name();
            let Some(name) = name_os.to_str() else {
                continue;
            };
            if !name.starts_with("wayland-") || name.ends_with(".lock") {
                continue;
            }
            if let Ok(meta) = std::fs::metadata(entry.path())
                && meta.file_type().is_socket()
            {
                let mtime_ns =
                    i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec());
                sockets.push((mtime_ns, name.to_owned()));
            }
        }
        if !sockets.is_empty() {
            sockets.sort_by(|a, b| b.cmp(a));
            return sockets[0].1.clone();
        }
    }

    let fallback = requested
        .filter(|s| !s.trim().is_empty())
        .or_else(|| (!configured.trim().is_empty()).then_some(configured))
        .unwrap_or(env_wl)
        .trim();
    fallback.to_owned()
}

type PathSig = Option<(u64, u64, i128)>;
type EntrySig = (String, PathSig, PathSig);

fn path_sig(path: &Path) -> PathSig {
    let meta = std::fs::metadata(path).ok()?;
    let mtime_ns = i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec());
    Some((meta.ino(), meta.len(), mtime_ns))
}

fn symlink_path_sig(path: &Path) -> PathSig {
    let meta = std::fs::symlink_metadata(path).ok()?;
    let mtime_ns = i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec());
    Some((meta.ino(), meta.len(), mtime_ns))
}

fn dir_entries_sig(dir: &Path) -> Vec<EntrySig> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        out.push((name, path_sig(&path), symlink_path_sig(&path)));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn registry_db_sig(registry_dir: &Path) -> PathSig {
    let path = registry_dir.join("registry.sqlite");
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mtime_ns = i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec());
    Some((meta.ino(), meta.len(), mtime_ns))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppsCacheKey {
    db_sig: PathSig,
    boot_dir: PathSig,
    boot_fp: PathSig,
    boot_isa_dir: PathSig,
    boot_art: PathSig,
    boot_isa_entries: Vec<EntrySig>,
    boot_jars: Vec<PathSig>,
    fw_fp: PathSig,
    fw_jar: PathSig,
    dex2oat_bin: PathSig,
    stage_dir: PathSig,
    stage_entries: Vec<EntrySig>,
    stage_oat_dir: PathSig,
    stage_oat_isa_dir: PathSig,
    stage_oat_isa_entries: Vec<EntrySig>,
    apps_dir: PathSig,
    apps_entries: Vec<EntrySig>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusReplyCacheKey {
    state_gen: u64,
    apps_key: AppsCacheKey,
    running: Vec<String>,
    warm_pool_ready: bool,
    warm_ram_mb: usize,
    warm_files: usize,
}

pub struct ShirazDaemon {
    pub registry_dir: PathBuf,
    pub aot_root: PathBuf,
    pub root: PathBuf,
    pub host: PathBuf,
    pub sock_path: PathBuf,
    pub status_path: PathBuf,
    pub env: BTreeMap<String, String>,
    pub state: Mutex<DaemonMutableState>,
    pub warmer: Arc<MemoryWarmer>,
    pub warm_pool: Arc<WarmArtPool>,
    pub session: Arc<HostSession>,
    pub label_cache: Mutex<LabelCache>,
    pub apps_cache: Mutex<(Option<AppsCacheKey>, Vec<InstalledAppSummary>)>,
    pub apps_gen: AtomicU64,
    pub status_reply_cache: Mutex<(Option<StatusReplyCacheKey>, Vec<u8>)>,
    pub state_gen: AtomicU64,
    pub optimizer: Arc<OptimizationCoordinator>,
    pub resource_hub: Arc<DaemonResourceHub>,
    pub stop_flag: AtomicBool,
    pub shutdown_notify: Notify,
}

fn sort_json_value(val: serde_json::Value) -> serde_json::Value {
    match val {
        serde_json::Value::Object(map) => {
            let mut sorted: Vec<(String, serde_json::Value)> = map
                .into_iter()
                .map(|(k, v)| (k, sort_json_value(v)))
                .collect();
            sorted.sort_by(|a, b| a.0.cmp(&b.0));
            let mut out = serde_json::Map::with_capacity(sorted.len());
            for (k, v) in sorted {
                out.insert(k, v);
            }
            serde_json::Value::Object(out)
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(sort_json_value).collect())
        }
        other => other,
    }
}

impl ShirazDaemon {
    pub fn new(config: DaemonConfig, tokio_handle: tokio::runtime::Handle) -> Result<Arc<Self>> {
        let cfg = config.normalized()?;
        let (root, host) = resolve_shiraz_paths(
            cfg.shiraz_root.as_deref(),
            cfg.host_dir.as_deref(),
            &cfg.env,
        );
        let mut runtime_env = cfg.env.clone();
        // Resolve config afresh for each launch. A daemon can outlive a change
        // to the host's preferences, and unrelated workers have no launch grant.
        shiraz_play_services::Policy::Off.apply(&mut runtime_env);
        ensure_nix_runtime_env(&mut runtime_env, Some(&root));
        if cfg.aot_enabled {
            runtime_env
                .entry("SHIRAZ_ART_HEAP_MIN_FREE_MB".to_owned())
                .or_insert_with(|| "32".to_owned());
            runtime_env
                .entry("SHIRAZ_ART_HEAP_MAX_FREE_MB".to_owned())
                .or_insert_with(|| "128".to_owned());
            runtime_env
                .entry("SHIRAZ_ART_USE_JIT".to_owned())
                .or_insert_with(|| "0".to_owned());
        }
        if runtime_env
            .get("SHIRAZ_FORM_FACTOR")
            .map(String::as_str)
            .unwrap_or("mobile")
            == "mobile"
        {
            runtime_env
                .entry("SDL_VIDEO_WAYLAND_ALLOW_LIBDECOR".to_owned())
                .or_insert_with(|| "0".to_owned());
        }

        let registry_dir = match cfg.registry_dir.clone() {
            Some(p) => p,
            None => default_registry_dir(&runtime_env)?,
        };
        let aot_root = aot_cache_root(Some(&runtime_env))?;
        let sock_path = control_socket_path(&runtime_env)?;
        let status_path = status_json_path(&runtime_env)?;

        ensure_private_dir(&registry_dir)?;
        let _ = ensure_mime_apk_handler(&runtime_env);

        let warmer = Arc::new(MemoryWarmer::new());
        let session_opts = HostSessionOptions {
            shiraz_root: Some(root.clone()),
            host_dir: Some(host.clone()),
            tokio_handle: Some(tokio_handle),
            env_overlay: Some(runtime_env.clone()),
            ..HostSessionOptions::default()
        };
        let session = Arc::new(HostSession::new(&registry_dir, session_opts)?);

        let daemon_state = DaemonMutableState::from_config(&cfg);
        let warm_pool_env = runtime_env.clone();
        let resource_hub = Arc::new(DaemonResourceHub::new(&runtime_env));
        let daemon = Arc::new_cyclic(|weak: &std::sync::Weak<Self>| {
            let weak_for_wp = weak.clone();
            let warm_pool = Arc::new(WarmArtPool::with_env(
                root.clone(),
                host.clone(),
                Some(aot_root.clone()),
                Duration::from_millis(1900),
                Some(Arc::new(move || {
                    if let Some(d) = weak_for_wp.upgrade() {
                        let _ = d.publish_status_sync();
                    }
                })),
                Some(warm_pool_env),
            ));
            Self {
                registry_dir,
                aot_root,
                root,
                host,
                sock_path,
                status_path,
                env: runtime_env,
                state: Mutex::new(daemon_state),
                warmer,
                warm_pool,
                session: Arc::clone(&session),
                label_cache: Mutex::new(LabelCache::default()),
                apps_cache: Mutex::new((None, Vec::new())),
                apps_gen: AtomicU64::new(1),
                status_reply_cache: Mutex::new((None, Vec::new())),
                state_gen: AtomicU64::new(1),
                optimizer: Arc::new(OptimizationCoordinator::new()),
                resource_hub,
                stop_flag: AtomicBool::new(false),
                shutdown_notify: Notify::new(),
            }
        });
        session.set_warm_pool(Some(Arc::clone(&daemon.warm_pool)));
        Ok(daemon)
    }

    pub fn infer_package_for_pid(&self, pid: u32) -> Option<String> {
        let running = self.session.running_packages();
        if running.is_empty() {
            return None;
        }
        let mut candidates = Vec::new();
        for pkg in &running {
            if let Some(app_pid) = self.session.running_app_pid(pkg) {
                if app_pid == pid {
                    return Some(pkg.clone());
                }
                candidates.push((app_pid, pkg.clone()));
            }
        }
        let mut cur = pid;
        for _ in 0..6 {
            let Some(ppid) = read_proc_ppid(cur) else {
                break;
            };
            if ppid <= 1 {
                break;
            }
            for (app_pid, pkg) in &candidates {
                if *app_pid == ppid {
                    return Some(pkg.clone());
                }
            }
            cur = ppid;
        }
        None
    }

    pub fn reap_and_prune_launches(&self) -> usize {
        let records = self.session.collect().unwrap_or_default();
        let count = records.len();
        if count > 0 {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            for rec in records {
                self.resource_hub.unregister_package(&rec.package);
                if let Some(lid) = rec.launch_id
                    && st.active_launches.get(&rec.package).map(String::as_str) == Some(&lid)
                {
                    st.active_launches.remove(&rec.package);
                }
            }
            self.bump_state_gen();
        }
        count
    }

    pub fn current_apps_cache_key(&self) -> AppsCacheKey {
        static CACHED_ISA: OnceLock<Option<&'static str>> = OnceLock::new();
        let isa = *CACHED_ISA.get_or_init(|| art_isa().ok());
        let boot_dir_path = self.aot_root.join("boot");
        let stage_dir_path = self.aot_root.join("stage");
        let stage_oat_dir_path = stage_dir_path.join("oat");
        let apps_dir_path = self.aot_root.join("apps");

        let boot_isa_dir_path = isa.map(|i| boot_dir_path.join(i));
        let stage_oat_isa_dir_path = isa.map(|i| stage_oat_dir_path.join(i));
        let boot_jars_dir = self.host.join("framework");

        let boot_isa_dir = boot_isa_dir_path.as_deref().and_then(path_sig);
        let stage_dir = path_sig(&stage_dir_path);
        let stage_oat_isa_dir = stage_oat_isa_dir_path.as_deref().and_then(path_sig);
        let apps_dir = path_sig(&apps_dir_path);

        AppsCacheKey {
            db_sig: registry_db_sig(&self.registry_dir),
            boot_dir: path_sig(&boot_dir_path),
            boot_fp: path_sig(&boot_dir_path.join("fingerprint.json")),
            boot_isa_dir,
            boot_art: boot_isa_dir_path
                .as_deref()
                .filter(|_| boot_isa_dir.is_some())
                .and_then(|d| path_sig(&d.join("boot.art"))),
            boot_isa_entries: if boot_isa_dir.is_some() {
                boot_isa_dir_path
                    .as_deref()
                    .map(dir_entries_sig)
                    .unwrap_or_default()
            } else {
                Vec::new()
            },
            boot_jars: BOOT_JARS
                .iter()
                .map(|name| path_sig(&boot_jars_dir.join(name)))
                .collect(),
            fw_fp: path_sig(&stage_dir_path.join("framework.fingerprint.json")),
            fw_jar: path_sig(&self.root.join("build").join("shiraz-framework.jar")),
            dex2oat_bin: path_sig(&self.host.join("bin").join("dex2oat")),
            stage_dir,
            stage_entries: if stage_dir.is_some() {
                dir_entries_sig(&stage_dir_path)
            } else {
                Vec::new()
            },
            stage_oat_dir: path_sig(&stage_oat_dir_path),
            stage_oat_isa_dir,
            stage_oat_isa_entries: if stage_oat_isa_dir.is_some() {
                stage_oat_isa_dir_path
                    .as_deref()
                    .map(dir_entries_sig)
                    .unwrap_or_default()
            } else {
                Vec::new()
            },
            apps_dir,
            apps_entries: if apps_dir.is_some() {
                dir_entries_sig(&apps_dir_path)
            } else {
                Vec::new()
            },
        }
    }

    fn current_status_reply_key(&self, state_gen: u64, running: &[String]) -> StatusReplyCacheKey {
        StatusReplyCacheKey {
            state_gen,
            apps_key: self.current_apps_cache_key(),
            running: running.to_vec(),
            warm_pool_ready: self.warm_pool.ready(),
            warm_ram_mb: self.warmer.warm_ram_mb(),
            warm_files: self.warmer.warm_files(),
        }
    }

    pub fn status_snapshot_sync(&self) -> DaemonStatus {
        self.reap_and_prune_launches();
        let mut running = self.session.running_packages();
        running.sort();
        running.dedup();

        let (state_val, error_msg, last_launch_ms, prewarm_memory, aot_enabled, sandbox) = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (
                st.state,
                st.error_message.clone(),
                st.last_launch_ms,
                st.prewarm_memory,
                st.aot_enabled,
                st.sandbox,
            )
        };

        let pre_apps_gen = self.apps_gen.load(Ordering::Acquire);
        let apps_key = self.current_apps_cache_key();
        let apps = match apps_key.db_sig {
            None => Vec::new(),
            Some(_) => {
                let cached = {
                    let guard = self.apps_cache.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.0.as_ref() == Some(&apps_key)
                        && self.apps_gen.load(Ordering::Acquire) == pre_apps_gen
                    {
                        Some(guard.1.clone())
                    } else {
                        None
                    }
                };
                match cached {
                    Some(mut list) => {
                        for item in &mut list {
                            item.running = running.binary_search(&item.package).is_ok();
                        }
                        list
                    }
                    None => {
                        let pre_key = self.current_apps_cache_key();
                        let fresh = {
                            let mut cache =
                                self.label_cache.lock().unwrap_or_else(|e| e.into_inner());
                            list_installed_apps(
                                &self.registry_dir,
                                &self.aot_root,
                                &self.root,
                                &self.host,
                                &running,
                                &mut cache,
                                &self.env,
                            )
                        };
                        let post_key = self.current_apps_cache_key();
                        let mut guard = self.apps_cache.lock().unwrap_or_else(|e| e.into_inner());
                        if self.apps_gen.load(Ordering::Acquire) == pre_apps_gen
                            && post_key == pre_key
                        {
                            *guard = (Some(post_key), fresh.clone());
                        } else {
                            guard.0 = None;
                        }
                        fresh
                    }
                }
            }
        };

        let (aot_boot_ready, aot_framework_ready) = if aot_enabled {
            (
                boot_image_ready(Some(&self.aot_root), &self.host),
                framework_aot_ready(Some(&self.aot_root), &self.root, &self.host),
            )
        } else {
            (
                self.aot_root.join("boot/fingerprint.json").is_file()
                    && boot_image_ready(Some(&self.aot_root), &self.host),
                self.aot_root
                    .join("stage/framework.fingerprint.json")
                    .is_file()
                    && framework_aot_ready(Some(&self.aot_root), &self.root, &self.host),
            )
        };

        DaemonStatus {
            available: true,
            state: state_val,
            pid: std::process::id(),
            warm_ram_mb: self.warmer.warm_ram_mb() as u64,
            warm_files: self.warmer.warm_files() as u64,
            warm_pool_ready: self.warm_pool.ready(),
            aot_boot_ready,
            aot_framework_ready,
            prewarm_memory,
            aot_enabled,
            sandbox,
            last_launch_ms,
            error: error_msg,
            running_packages: running,
            installed_apps: apps,
            active_resources: self.resource_hub.active_connections(),
        }
    }

    pub fn invalidate_apps_cache(&self) {
        let mut guard = self.apps_cache.lock().unwrap_or_else(|e| e.into_inner());
        guard.0 = None;
        self.apps_gen.fetch_add(1, Ordering::Release);
        self.state_gen.fetch_add(1, Ordering::Release);
    }

    pub fn bump_state_gen(&self) {
        self.state_gen.fetch_add(1, Ordering::Release);
    }

    pub fn fast_status_reply_bytes(&self) -> Option<Vec<u8>> {
        self.reap_and_prune_launches();
        let mut running = self.session.running_packages();
        running.sort();
        running.dedup();

        let pre_gen = self.state_gen.load(Ordering::Acquire);
        let pre_key = self.current_status_reply_key(pre_gen, &running);

        let cached_bytes = {
            let guard = self
                .status_reply_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if guard.0.as_ref() == Some(&pre_key) && !guard.1.is_empty() {
                Some(guard.1.clone())
            } else {
                None
            }
        };
        if let Some(b) = cached_bytes {
            return Some(b);
        }

        let snap = self.status_snapshot_sync();
        let post_gen = self.state_gen.load(Ordering::Acquire);
        #[derive(serde::Serialize)]
        struct StatusReplyWire<'a> {
            ok: bool,
            status: &'a DaemonStatus,
        }
        let raw_val = serde_json::to_value(&StatusReplyWire {
            ok: true,
            status: &snap,
        })
        .ok()?;
        let sorted_val = sort_json_value(raw_val);
        let mut bytes = serde_json::to_vec(&sorted_val).ok()?;
        bytes.push(b'\n');

        let post_key = self.current_status_reply_key(post_gen, &snap.running_packages);
        let mut guard = self
            .status_reply_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if pre_gen == post_gen && post_key == pre_key {
            *guard = (Some(post_key), bytes.clone());
        } else {
            guard.0 = None;
        }
        Some(bytes)
    }

    pub fn publish_status_sync(&self) -> Result<()> {
        // A takeover holds the exclusive lock until its own status is visible.
        // The retiring process must never wait for the caller stopping it.
        let _lock = match self.control_lock(LockMode::Shared, false) {
            Ok(lock) => lock,
            Err(shiraz_platform::PlatformError::LockBusy(_)) => return Ok(()),
            Err(err) => return Err(err.into()),
        };
        self.publish_status_locked()
    }

    fn publish_status_locked(&self) -> Result<()> {
        self.bump_state_gen();
        let snap = self.status_snapshot_sync();
        if !self.stop_flag.load(Ordering::Acquire) {
            return publish_status(&self.status_path, &snap);
        }

        // Worker callbacks can outlive the socket, including a replacement
        // in the same process. Only publish the final state of an idle path.
        if snap.state == DaemonState::Disabled {
            match std::fs::symlink_metadata(&self.sock_path) {
                Ok(_) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            write_disabled_status_if_owner(&self.status_path, &snap, std::process::id())?;
        }
        Ok(())
    }

    pub async fn status_snapshot_async(self: &Arc<Self>) -> DaemonStatus {
        let d = Arc::clone(self);
        tokio::task::spawn_blocking(move || d.status_snapshot_sync())
            .await
            .unwrap_or_else(|_| DaemonStatus {
                available: true,
                state: DaemonState::Ready,
                pid: std::process::id(),
                warm_ram_mb: 0,
                warm_files: 0,
                warm_pool_ready: false,
                aot_boot_ready: false,
                aot_framework_ready: false,
                prewarm_memory: false,
                aot_enabled: false,
                sandbox: true,
                last_launch_ms: None,
                error: "status snapshot task failed".to_owned(),
                running_packages: Vec::new(),
                installed_apps: Vec::new(),
                active_resources: Vec::new(),
            })
    }

    pub fn trigger_optimize(self: &Arc<Self>) {
        if self.stop_flag.load(Ordering::Acquire) {
            return;
        }
        let d = Arc::clone(self);
        let d_stop = Arc::clone(self);
        let coord = Arc::clone(&self.optimizer);
        let should_stop = Arc::new(move || d_stop.stop_flag.load(Ordering::Acquire));
        let run_once = Arc::new(move || {
            let (prewarm_memory, aot_enabled) = {
                let st = d.state.lock().unwrap_or_else(|e| e.into_inner());
                (st.prewarm_memory, st.aot_enabled)
            };
            let on_state = |new_state: DaemonState, err_msg: String| {
                let mut st = d.state.lock().unwrap_or_else(|e| e.into_inner());
                st.state = new_state;
                st.error_message = err_msg;
                d.bump_state_gen();
            };
            let on_publish = || {
                let _ = d.publish_status_sync();
            };
            let on_invalidate_apps = || {
                d.invalidate_apps_cache();
            };
            let ctx = OptimizePassContext {
                registry_dir: &d.registry_dir,
                aot_root: &d.aot_root,
                root: &d.root,
                host: &d.host,
                prewarm_memory,
                aot_enabled,
                stop_flag: &d.stop_flag,
                warmer: &d.warmer,
                warm_pool: &d.warm_pool,
                label_cache: &d.label_cache,
                env: &d.env,
                on_state: &on_state,
                on_publish: &on_publish,
                on_invalidate_apps: &on_invalidate_apps,
            };
            run_optimization_pass(&ctx);
        });
        trigger_optimize_async(coord, should_stop, run_once);
    }

    pub fn stop_package_sync(&self, package: &str) -> bool {
        let launch_id = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.active_launches.get(package).cloned()
        };
        let stopped = if let Some(lid) = launch_id {
            self.session.stop(package, &lid).unwrap_or(false)
        } else {
            false
        };
        self.resource_hub.unregister_package(package);
        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.active_launches.remove(package);
            self.bump_state_gen();
        }
        self.reap_and_prune_launches();
        let _ = self.publish_status_sync();
        stopped
    }

    pub fn stop_all_sync(&self) -> Vec<String> {
        let mut running = self.session.running_packages();
        let extra: Vec<String> = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.active_launches.keys().cloned().collect()
        };
        for p in extra {
            if !running.contains(&p) {
                running.push(p);
            }
        }
        running.sort();
        running.dedup();
        let mut stopped = Vec::new();
        for pkg in running {
            if self.stop_package_sync(&pkg) {
                stopped.push(pkg);
            }
        }
        stopped
    }

    async fn handle_launch(self: &Arc<Self>, args: LaunchArgs) -> DaemonReply {
        let package = args.package.trim().to_owned();
        if package.is_empty() {
            return DaemonReply::Error {
                error: "launch requires package".to_owned(),
            };
        }

        let existing_pid = if self.session.running_packages().is_empty() {
            None
        } else {
            let d = Arc::clone(self);
            let pkg_chk = package.clone();
            tokio::task::spawn_blocking(move || {
                d.reap_and_prune_launches();
                d.session.running_app_pid(&pkg_chk)
            })
            .await
            .ok()
            .flatten()
        };

        if let Some(_pid) = existing_pid {
            // If the compositor still had a visible window for this package, it focuses
            // that window directly without invoking `launch`. A `launch` request while
            // an old PID is still alive means the window was already closed (lingering
            // windowless background mode or slow teardown); stop it cleanly and relaunch.
            let d = Arc::clone(self);
            let pkg_stop = package.clone();
            let _ = tokio::task::spawn_blocking(move || d.stop_package_sync(&pkg_stop)).await;
        }

        let (def_w, def_h, def_sandbox, cfg_wl, dbus_addr, aot_enabled) = {
            let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            (
                st.width,
                st.height,
                st.sandbox,
                st.wayland_display.clone(),
                st.dbus_address.clone(),
                st.aot_enabled,
            )
        };

        let width = args.width.filter(|&w| w > 0).unwrap_or(def_w);
        let height = args.height.filter(|&h| h > 0).unwrap_or(def_h);
        let sandbox = args.sandbox.unwrap_or(def_sandbox);

        let wayland_display =
            resolve_wayland_display(args.wayland_display.as_deref(), &cfg_wl, &self.env);

        let form_factor = self
            .env
            .get("SHIRAZ_FORM_FACTOR")
            .cloned()
            .unwrap_or_else(|| "mobile".to_owned());

        // On first app open (or after a framework update), ensure both the
        // shared framework and this app's APK are AOT-compiled to native
        // machine code so runtime performance is full-speed native ARM64/x86_64
        // instead of falling back to the ART interpreter.
        let mut app_has_aot = false;
        if aot_enabled {
            let aot_root = self.aot_root.clone();
            let root = self.root.clone();
            let host = self.host.clone();
            let reg_dir = self.registry_dir.clone();
            let pkg_for_aot = package.clone();
            app_has_aot = tokio::task::spawn_blocking(move || {
                let mut fw_ready = framework_aot_ready(Some(&aot_root), &root, &host);
                if !fw_ready {
                    let t_fw = Instant::now();
                    match ensure_boot_and_framework_aot(
                        Some(&aot_root),
                        &root,
                        &host,
                        Duration::from_secs(180),
                    ) {
                        Ok(_) => {
                            eprintln!(
                                "shiraz-daemon: compiled framework AOT in {}ms",
                                t_fw.elapsed().as_millis()
                            );
                            fw_ready = true;
                        }
                        Err(err) => eprintln!("shiraz-daemon: framework AOT failed: {err}"),
                    }
                }
                let Ok(reg) = shiraz_registry::PackageRegistry::open(&reg_dir) else {
                    return false;
                };
                let Some(row) = reg
                    .list_packages_host()
                    .ok()
                    .and_then(|rows| rows.into_iter().find(|r| r.package == pkg_for_aot))
                else {
                    return false;
                };
                let Ok(sha) = shiraz_types::Sha256::parse(&row.apk_sha256) else {
                    return false;
                };
                if app_aot_ready(&sha, Some(&aot_root), &root, &host, Some(fw_ready)) {
                    return true;
                }
                let Ok(apk_path) = reg.launch_apk(&row.package, &row.apk_sha256) else {
                    return false;
                };
                let t_app = Instant::now();
                eprintln!(
                    "shiraz-daemon: compiling AOT on first open for {} ...",
                    pkg_for_aot
                );
                match ensure_app_aot(
                    &apk_path,
                    &sha,
                    Some(&aot_root),
                    &root,
                    &host,
                    "speed",
                    Duration::from_secs(240),
                ) {
                    Ok(_) => {
                        eprintln!(
                            "shiraz-daemon: compiled AOT for {} in {}ms",
                            pkg_for_aot,
                            t_app.elapsed().as_millis()
                        );
                        true
                    }
                    Err(err) => {
                        eprintln!(
                            "shiraz-daemon: AOT for {} failed (using JIT fallback): {err}",
                            pkg_for_aot
                        );
                        false
                    }
                }
            })
            .await
            .unwrap_or(false);
            if app_has_aot && let Ok(mut guard) = self.apps_cache.lock() {
                guard.0 = None;
            }
        }

        let mut launch_env = BTreeMap::new();
        if let Some(sdk) = args.use_sdk {
            launch_env.insert(shiraz_types::android::SdkLevel::ENV.into(), sdk.to_string());
        }
        match shiraz_play_services::Policy::resolve(&self.env, args.enable_google_services) {
            Ok(policy) => policy.apply(&mut launch_env),
            Err(error) => {
                return DaemonReply::Error {
                    error: error.to_string(),
                };
            }
        }
        launch_env.insert("SHIRAZ_ART_MODE".to_owned(), "jit".to_owned());
        launch_env.insert(
            "SHIRAZ_AOT_DIR".to_owned(),
            if aot_enabled {
                self.aot_root.to_string_lossy().into_owned()
            } else {
                String::new()
            },
        );
        launch_env.insert("SHIRAZ_CHECK_JNI".to_owned(), "0".to_owned());
        launch_env.insert("SHIRAZ_FAST_GC".to_owned(), "1".to_owned());
        if aot_enabled {
            launch_env.insert(
                "SHIRAZ_ART_HEAP_MIN_FREE_MB".to_owned(),
                self.env
                    .get("SHIRAZ_ART_HEAP_MIN_FREE_MB")
                    .cloned()
                    .unwrap_or_else(|| "32".to_owned()),
            );
            launch_env.insert(
                "SHIRAZ_ART_HEAP_MAX_FREE_MB".to_owned(),
                self.env
                    .get("SHIRAZ_ART_HEAP_MAX_FREE_MB")
                    .cloned()
                    .unwrap_or_else(|| "128".to_owned()),
            );
            launch_env.insert(
                "SHIRAZ_ART_USE_JIT".to_owned(),
                self.env
                    .get("SHIRAZ_ART_USE_JIT")
                    .cloned()
                    .unwrap_or_else(|| if app_has_aot { "0" } else { "1" }.to_owned()),
            );
        }
        launch_env.insert("SHIRAZ_FAST_INSPECT".to_owned(), "1".to_owned());
        launch_env.insert("SHIRAZ_CACHE_NATIVE_LIBS".to_owned(), "1".to_owned());
        launch_env.insert("SHIRAZ_DIRECT_LAUNCH".to_owned(), "1".to_owned());
        launch_env.insert("SHIRAZ_WARM_POOL".to_owned(), "1".to_owned());
        if form_factor == "mobile" && !self.env.contains_key("SDL_VIDEO_WAYLAND_ALLOW_LIBDECOR") {
            launch_env.insert(
                "SDL_VIDEO_WAYLAND_ALLOW_LIBDECOR".to_owned(),
                "0".to_owned(),
            );
        }
        launch_env.insert("SHIRAZ_FORM_FACTOR".to_owned(), form_factor);
        let wm_class = format!("{package}.Shiraz");
        launch_env.insert("SHIRAZ_PACKAGE".to_owned(), package.clone());
        launch_env.insert("SHIRAZ_DESKTOP_ENTRY".to_owned(), wm_class.clone());
        launch_env.insert("SDL_VIDEO_WAYLAND_WMCLASS".to_owned(), wm_class);
        if !wayland_display.is_empty() {
            launch_env.insert("WAYLAND_DISPLAY".to_owned(), wayland_display);
            if !self.env.contains_key("SDL_VIDEODRIVER")
                && !self.env.contains_key("SHIRAZ_HOST_SDL_VIDEODRIVER")
            {
                launch_env.insert("SDL_VIDEODRIVER".to_owned(), "wayland".to_owned());
            }
        }
        if !dbus_addr.is_empty() {
            launch_env.insert("DBUS_SESSION_BUS_ADDRESS".to_owned(), dbus_addr);
        }

        let mut settings_map = serde_json::Map::new();
        settings_map.insert("width".to_owned(), serde_json::Value::from(width));
        settings_map.insert("height".to_owned(), serde_json::Value::from(height));
        settings_map.insert("sandbox".to_owned(), serde_json::Value::Bool(sandbox));
        settings_map.insert("allow_network".to_owned(), serde_json::Value::Bool(true));
        if let Some(nc) = args.native_code {
            settings_map.insert("native_code".to_owned(), serde_json::Value::Bool(nc));
        }
        if let Some(frames) = args.frames {
            settings_map.insert("frames".to_owned(), serde_json::Value::from(frames));
        }
        if let Some(ref snap) = args.snapshot {
            let resolved = resolve_non_strict(Path::new(snap))
                .unwrap_or_else(|_| PathBuf::from(snap))
                .to_string_lossy()
                .into_owned();
            settings_map.insert("snapshot".to_owned(), serde_json::Value::String(resolved));
        }
        if let Some(timeout) = args.timeout {
            settings_map.insert("timeout".to_owned(), serde_json::Value::from(timeout));
        }
        let settings: LaunchSettings =
            match normalize_settings(Some(&serde_json::Value::Object(settings_map))) {
                Ok(s) => s,
                Err(err) => {
                    return DaemonReply::Error {
                        error: err.to_string(),
                    };
                }
            };

        tokio::task::spawn_blocking(|| {
            let _ = boost_gpu_freq(Duration::from_secs(3));
        });

        let t0 = Instant::now();
        let mut launch_res = self
            .session
            .start_async(
                &package,
                None,
                Some(settings.clone()),
                None,
                None,
                None,
                Some(&launch_env),
            )
            .await;
        for _ in 0..20 {
            match &launch_res {
                Err(err)
                    if err
                        .to_string()
                        .contains("already has a live broker session") =>
                {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    launch_res = self
                        .session
                        .start_async(
                            &package,
                            None,
                            Some(settings.clone()),
                            None,
                            None,
                            None,
                            Some(&launch_env),
                        )
                        .await;
                }
                _ => break,
            }
        }
        let launch_id = match launch_res {
            Ok(lid) => lid,
            Err(err) => {
                return DaemonReply::Error {
                    error: err.to_string(),
                };
            }
        };
        let launch_ms = t0.elapsed().as_millis() as u64;

        let pid = self
            .session
            .launch_info(&launch_id)
            .map(|(p, _, _)| p)
            .unwrap_or(0);

        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.last_launch_ms = Some(launch_ms);
            st.active_launches.insert(package.clone(), launch_id);
            self.bump_state_gen();
        }

        let d_pub = Arc::clone(self);
        tokio::task::spawn_blocking(move || {
            let _ = d_pub.publish_status_sync();
        });

        let aot_ready = boot_image_ready(Some(&self.aot_root), &self.host)
            && framework_aot_ready(Some(&self.aot_root), &self.root, &self.host);

        DaemonReply::LaunchStarted {
            package,
            pid: i32::try_from(pid).unwrap_or(i32::MAX),
            launch_ms,
            desktop_id: format!("{}.Shiraz.desktop", args.package.trim()),
            aot_ready,
        }
    }

    async fn handle_configure(self: &Arc<Self>, args: ConfigureArgs) -> DaemonReply {
        if let Some(s) = args.scale
            && (!s.is_finite() || s <= 0.0)
        {
            return DaemonReply::Error {
                error: "Scale must be a positive finite number".to_owned(),
            };
        }
        let mut need_opt = false;
        {
            let mut mutated = false;
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(val) = args.prewarm_memory
                && val != st.prewarm_memory
            {
                st.prewarm_memory = val;
                need_opt = true;
                mutated = true;
            }
            if let Some(val) = args.aot_enabled
                && val != st.aot_enabled
            {
                st.aot_enabled = val;
                need_opt = true;
                mutated = true;
            }
            if let Some(val) = args.sandbox {
                st.sandbox = val;
                mutated = true;
            }
            if let Some(w) = args.width
                && w > 0
            {
                st.width = w.clamp(120, 8192);
                mutated = true;
            }
            if let Some(h) = args.height
                && h > 0
            {
                st.height = h.clamp(120, 8192);
                mutated = true;
            }
            if let Some(s) = args.scale {
                st.scale = s;
                mutated = true;
            }
            if let Some(wl) = args.wayland_display
                && !wl.is_empty()
            {
                st.wayland_display = wl;
                mutated = true;
            }
            if let Some(dbus) = args.dbus_address
                && !dbus.is_empty()
            {
                st.dbus_address = dbus;
                mutated = true;
            }
            if mutated {
                self.bump_state_gen();
            }
        }
        if need_opt {
            self.trigger_optimize();
        } else {
            let d = Arc::clone(self);
            let _ = tokio::task::spawn_blocking(move || d.publish_status_sync()).await;
        }
        let status = self.status_snapshot_async().await;
        DaemonReply::Status {
            status: Box::new(status),
        }
    }

    pub async fn handle_request(self: &Arc<Self>, req: DaemonRequest) -> DaemonReply {
        match req {
            DaemonRequest::Status => {
                let status = self.status_snapshot_async().await;
                DaemonReply::Status {
                    status: Box::new(status),
                }
            }
            DaemonRequest::Configure(args) => self.handle_configure(args).await,
            DaemonRequest::Launch(args) => self.handle_launch(args).await,
            DaemonRequest::Stop { package } => {
                let d = Arc::clone(self);
                let pkg_clone = package.clone();
                let stopped = tokio::task::spawn_blocking(move || d.stop_package_sync(&pkg_clone))
                    .await
                    .unwrap_or(false);
                DaemonReply::Stop {
                    package: Some(package),
                    stopped,
                }
            }
            DaemonRequest::StopAll => {
                let d = Arc::clone(self);
                let stopped = tokio::task::spawn_blocking(move || d.stop_all_sync())
                    .await
                    .unwrap_or_default();
                DaemonReply::StopAll { stopped }
            }
            DaemonRequest::Install { apk, compile_aot } => {
                let d = Arc::clone(self);
                let default_aot = {
                    let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    st.aot_enabled
                };
                let do_aot = compile_aot.unwrap_or(default_aot);
                let res = tokio::task::spawn_blocking(move || {
                    install_app(
                        Path::new(&apk),
                        &d.registry_dir,
                        &d.aot_root,
                        &d.root,
                        &d.host,
                        do_aot,
                        &d.env,
                    )
                })
                .await;
                match res {
                    Ok(Ok(installed)) => {
                        self.invalidate_apps_cache();
                        self.trigger_optimize();
                        DaemonReply::Install { installed }
                    }
                    Ok(Err(err)) => DaemonReply::Error {
                        error: err.to_string(),
                    },
                    Err(err) => DaemonReply::Error {
                        error: err.to_string(),
                    },
                }
            }
            DaemonRequest::Uninstall { package } => {
                let d = Arc::clone(self);
                let res = tokio::task::spawn_blocking(move || {
                    let d_stop = Arc::clone(&d);
                    let stop_cb = move |pkg: &str| {
                        let _ = d_stop.stop_package_sync(pkg);
                    };
                    let uninst = uninstall_app(&package, &d.registry_dir, &d.env, Some(&stop_cb))?;
                    d.invalidate_apps_cache();
                    let _ = d.publish_status_sync();
                    Ok::<_, DaemonRuntimeError>(uninst)
                })
                .await;
                match res {
                    Ok(Ok(uninstalled)) => DaemonReply::Uninstall { uninstalled },
                    Ok(Err(err)) => DaemonReply::Error {
                        error: err.to_string(),
                    },
                    Err(err) => DaemonReply::Error {
                        error: err.to_string(),
                    },
                }
            }
            DaemonRequest::ListResources { package, kind } => {
                let (connections, summary) = self.resource_hub.list_resources(package, kind);
                DaemonReply::Resources {
                    connections,
                    summary,
                }
            }
            DaemonRequest::StopResource {
                connection_id,
                package,
                kind,
            } => {
                let (stopped_ids, failed) = self
                    .resource_hub
                    .stop_resources(self, connection_id, package, kind)
                    .await;
                DaemonReply::StopResource {
                    stopped_ids,
                    failed,
                }
            }
            DaemonRequest::Refresh => {
                self.invalidate_apps_cache();
                self.trigger_optimize();
                let status = self.status_snapshot_async().await;
                DaemonReply::Status {
                    status: Box::new(status),
                }
            }
            DaemonRequest::Shutdown => {
                self.stop_flag.store(true, Ordering::Release);
                self.shutdown_notify.notify_waiters();
                DaemonReply::Shutdown
            }
        }
    }

    async fn serve_client_with_prefix(
        self: Arc<Self>,
        mut stream: UnixStream,
        mut line_buf: Vec<u8>,
    ) {
        let mut chunk = [0u8; 4096];
        let already_complete = line_buf.contains(&b'\n') || line_buf.len() > MAX_REQUEST_BYTES;

        if !already_complete {
            let read_res = tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    let n = stream.read(&mut chunk).await?;
                    if n == 0 {
                        break;
                    }
                    let space_left = (MAX_REQUEST_BYTES + 1).saturating_sub(line_buf.len());
                    let take = n.min(space_left);
                    if let Some(nl) = chunk[..take].iter().position(|&b| b == b'\n') {
                        line_buf.extend_from_slice(&chunk[..=nl]);
                        break;
                    }
                    line_buf.extend_from_slice(&chunk[..take]);
                    if line_buf.len() > MAX_REQUEST_BYTES {
                        break;
                    }
                }
                Ok::<(), std::io::Error>(())
            })
            .await;

            if !matches!(read_res, Ok(Ok(()))) {
                return;
            }
        }

        if line_buf.is_empty() {
            return;
        }
        let (first_line, remainder) = match line_buf.iter().position(|&b| b == b'\n') {
            Some(pos) => (&line_buf[..pos], line_buf[pos + 1..].to_vec()),
            None => (line_buf.as_slice(), Vec::new()),
        };
        let trimmed = trim_ascii_ws(first_line);
        if trimmed.is_empty() {
            return;
        }

        if trimmed == br#"{"cmd":"status"}"# || trimmed == br#"{"cmd": "status"}"# {
            let d = Arc::clone(&self);
            if let Ok(Some(bytes)) =
                tokio::task::spawn_blocking(move || d.fast_status_reply_bytes()).await
            {
                let _ = stream.write_all(&bytes).await;
                return;
            }
        }

        if is_resource_attach_cmd(trimmed) {
            let hub = Arc::clone(&self.resource_hub);
            hub.serve_resource_attach(self, stream, trimmed.to_vec(), remainder)
                .await;
            return;
        }

        let reply = match DaemonRequest::decode_line(first_line) {
            Ok(req) => self.handle_request(req).await,
            Err(err) => DaemonReply::Error {
                error: err.to_string(),
            },
        };

        if let Ok(encoded) = reply.encode_line() {
            let _ = stream.write_all(&encoded).await;
            let _ = stream.flush().await;
        }
    }

    fn handle_accepted_std(
        self: &Arc<Self>,
        mut stream: StdUnixStream,
        tokio_handle: &tokio::runtime::Handle,
    ) {
        let _ = stream.set_nonblocking(true);
        let mut buf = [0u8; 256];
        let mut prefix = Vec::new();
        let mut read_res = stream.read(&mut buf);
        if matches!(&read_res, Err(e) if e.kind() == std::io::ErrorKind::WouldBlock) {
            let mut pfd = libc::pollfd {
                fd: stream.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: `pfd` points to a valid stack `pollfd` for the open `stream` FD.
            let prc = unsafe { libc::poll(&mut pfd, 1, 15) };
            if prc > 0 && (pfd.revents & libc::POLLIN) != 0 {
                read_res = stream.read(&mut buf);
            }
        }
        match read_res {
            Ok(0) => return,
            Ok(n) => {
                if let Some(nl) = buf[..n].iter().position(|&b| b == b'\n') {
                    let trimmed = trim_ascii_ws(&buf[..nl]);
                    if (trimmed == br#"{"cmd":"status"}"# || trimmed == br#"{"cmd": "status"}"#)
                        && let Some(bytes) = self.fast_status_reply_bytes()
                    {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                        let _ = stream.write_all(&bytes);
                        return;
                    }
                    prefix.extend_from_slice(&buf[..n]);
                } else {
                    prefix.extend_from_slice(&buf[..n]);
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(_) => return,
        }

        if let Ok(tokio_stream) = {
            let _guard = tokio_handle.enter();
            UnixStream::from_std(stream)
        } {
            let d_conn = Arc::clone(self);
            tokio_handle.spawn(async move {
                d_conn.serve_client_with_prefix(tokio_stream, prefix).await;
            });
        }
    }

    fn control_lock(
        &self,
        mode: LockMode,
        blocking: bool,
    ) -> shiraz_platform::Result<AdvisoryLock> {
        AdvisoryLock::acquire(
            &self.sock_path.with_file_name("control.sock.startup.lock"),
            mode,
            blocking,
        )
    }

    pub async fn serve_forever(self: Arc<Self>) -> Result<()> {
        let d_start = Arc::clone(&self);
        let (listener, sock_ino) =
            tokio::task::spawn_blocking(move || -> Result<(StdUnixListener, u64)> {
                if let Some(parent) = d_start.sock_path.parent() {
                    ensure_private_dir(parent)?;
                }
                let _startup_lock = d_start.control_lock(LockMode::Exclusive, true)?;

                if std::fs::symlink_metadata(&d_start.sock_path).is_ok() {
                    if let Ok(mut existing) = StdUnixStream::connect(&d_start.sock_path) {
                        let _ = existing.set_write_timeout(Some(Duration::from_millis(300)));
                        let _ = existing.set_read_timeout(Some(Duration::from_millis(300)));
                        let _ = existing.write_all(b"{\"cmd\":\"shutdown\"}\n");
                        let _ = existing.flush();
                        let mut reply = [0u8; 128];
                        let _ = existing.read(&mut reply);
                        drop(existing);

                        let wait_deadline = Instant::now() + Duration::from_millis(1500);
                        while Instant::now() < wait_deadline {
                            if std::fs::symlink_metadata(&d_start.sock_path).is_err() {
                                break;
                            }
                            if StdUnixStream::connect(&d_start.sock_path).is_err() {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(25));
                        }
                    }
                    if std::fs::symlink_metadata(&d_start.sock_path).is_ok() {
                        let _ = std::fs::remove_file(&d_start.sock_path);
                    }
                }

                let listener = StdUnixListener::bind(&d_start.sock_path)?;
                listener.set_nonblocking(true)?;
                std::fs::set_permissions(
                    &d_start.sock_path,
                    std::fs::Permissions::from_mode(0o600),
                )?;
                let sock_ino = std::fs::symlink_metadata(&d_start.sock_path)?.ino();
                let _ = d_start.publish_status_locked();
                Ok((listener, sock_ino))
            })
            .await
            .map_err(|e| {
                DaemonRuntimeError::Config(format!("Daemon startup task failed: {e}"))
            })??;

        self.trigger_optimize();

        // Background reaper loop (250 ms) polling HostSession::collect() and updating status.json.
        let d_reaper = Arc::clone(&self);
        let reaper_task = tokio::spawn(async move {
            let mut ticker = tokio::time::interval(Duration::from_millis(250));
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            while !d_reaper.stop_flag.load(Ordering::Acquire) {
                let notified = d_reaper.shutdown_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if d_reaper.stop_flag.load(Ordering::Acquire) {
                    break;
                }
                tokio::select! {
                    _ = ticker.tick() => {
                        if d_reaper.stop_flag.load(Ordering::Acquire) {
                            break;
                        }
                        let d_inner = Arc::clone(&d_reaper);
                        let _ = tokio::task::spawn_blocking(move || {
                            let reaped = d_inner.reap_and_prune_launches();
                            if reaped > 0 && !d_inner.stop_flag.load(Ordering::Acquire) {
                                let _ = d_inner.publish_status_sync();
                            }
                        }).await;
                    }
                    _ = &mut notified => break,
                }
            }
        });

        let (wake_read, mut wake_write) = StdUnixStream::pair()?;
        wake_read.set_nonblocking(true)?;
        wake_write.set_nonblocking(true)?;

        let tokio_handle = tokio::runtime::Handle::current();
        let d_accept = Arc::clone(&self);
        let accept_join = std::thread::Builder::new()
            .name("shiraz-ipc-accept".to_owned())
            .spawn(move || {
                'accept: while !d_accept.stop_flag.load(Ordering::Acquire) {
                    let mut fds = [
                        libc::pollfd {
                            fd: listener.as_raw_fd(),
                            events: libc::POLLIN,
                            revents: 0,
                        },
                        libc::pollfd {
                            fd: wake_read.as_raw_fd(),
                            events: libc::POLLIN,
                            revents: 0,
                        },
                    ];
                    // SAFETY: `fds` points to two valid `pollfd` entries for live open FDs (`listener`, `wake_read`).
                    let rc = unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
                    if rc < 0 {
                        let err = std::io::Error::last_os_error();
                        if err.kind() == std::io::ErrorKind::Interrupted {
                            continue;
                        }
                        break;
                    }
                    if d_accept.stop_flag.load(Ordering::Acquire)
                        || (fds[1].revents & (libc::POLLIN | libc::POLLHUP)) != 0
                    {
                        break;
                    }
                    loop {
                        match listener.accept() {
                            Ok((stream, _)) => {
                                d_accept.handle_accepted_std(stream, &tokio_handle);
                            }
                            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                                break;
                            }
                            Err(_) => break 'accept,
                        }
                    }
                }
                // Check ownership while the listener still pins its inode.
                // A successor holding the startup lock is waiting for us to
                // close. It owns removal of the old path, so never wait here.
                if let Ok(_lock) = d_accept.control_lock(LockMode::Shared, false)
                    && let Ok(meta) = std::fs::symlink_metadata(&d_accept.sock_path)
                    && meta.file_type().is_socket()
                    && meta.ino() == sock_ino
                {
                    let _ = std::fs::remove_file(&d_accept.sock_path);
                }
                drop(listener);
            })?;

        let mut sigterm =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        let mut sigint = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())?;

        if !self.stop_flag.load(Ordering::Acquire) {
            let notified = self.shutdown_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !self.stop_flag.load(Ordering::Acquire) {
                tokio::select! {
                    _ = sigterm.recv() => {
                        self.stop_flag.store(true, Ordering::Release);
                        self.shutdown_notify.notify_waiters();
                    }
                    _ = sigint.recv() => {
                        self.stop_flag.store(true, Ordering::Release);
                        self.shutdown_notify.notify_waiters();
                    }
                    _ = &mut notified => {}
                }
            }
        }

        self.stop_flag.store(true, Ordering::Release);
        self.shutdown_notify.notify_waiters();
        let _ = wake_write.write_all(&[1u8]);
        let _ = wake_write.shutdown(std::net::Shutdown::Both);
        let _ = tokio::task::spawn_blocking(move || {
            let _ = accept_join.join();
        })
        .await;
        let _ = reaper_task.await;
        self.optimizer.wait_idle().await;

        {
            let d = Arc::clone(&self);
            let _ = tokio::task::spawn_blocking(move || d.stop_all_sync()).await;
        }
        let _ = self.session.close_async().await;
        {
            let wp = Arc::clone(&self.warm_pool);
            let _ = tokio::task::spawn_blocking(move || wp.close()).await;
        }
        self.warmer.release();

        {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            st.state = DaemonState::Disabled;
            st.error_message.clear();
            self.bump_state_gen();
        }
        {
            let d = Arc::clone(&self);
            let _ = tokio::task::spawn_blocking(move || d.publish_status_sync()).await;
        }

        Ok(())
    }
}

pub async fn run_daemon(config: DaemonConfig) -> Result<()> {
    let handle = tokio::runtime::Handle::current();
    let daemon = ShirazDaemon::new(config, handle)?;
    daemon.serve_forever().await
}

fn trim_ascii_ws(mut bytes: &[u8]) -> &[u8] {
    while let Some((&first, rest)) = bytes.split_first() {
        if first.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    while let Some((&last, rest)) = bytes.split_last() {
        if last.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

fn is_resource_attach_cmd(trimmed: &[u8]) -> bool {
    let Ok(val) = serde_json::from_slice::<serde_json::Value>(trimmed) else {
        return false;
    };
    val.get("cmd")
        .and_then(serde_json::Value::as_str)
        .is_some_and(|c| c.trim().eq_ignore_ascii_case("resource_attach"))
}

fn read_proc_ppid(pid: u32) -> Option<u32> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rparen = text.rfind(')')?;
    let after = text.get(rparen + 2..)?;
    let mut parts = after.split_whitespace();
    let _state = parts.next()?;
    let ppid_str = parts.next()?;
    ppid_str.parse::<u32>().ok()
}
