// SPDX-License-Identifier: GPL-3.0-only
//! Private registered Activity worker entry point (`src/shiraz/app_worker.py`).

use std::collections::BTreeMap;
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};

use shiraz_apk::inspect_apk_path_with_env;
use shiraz_art::{LaunchTargetKind, ProcessObserver, RunActivityOptions, art_runner::run_activity};
use shiraz_platform::paths::validate_embed_paths_host;
use shiraz_registry::PackageRegistry;
use shiraz_types::{LaunchSettings, normalize_settings};

use crate::error::{Result, SessionError};
use crate::process_control::supervise_process;

#[derive(Debug, Clone)]
pub struct WorkerRuntimePaths {
    pub root: PathBuf,
    pub host: PathBuf,
}

struct SuperviseGuard {
    control_fd: Arc<Mutex<Option<OwnedFd>>>,
}

impl Drop for SuperviseGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.control_fd.lock() {
            drop(guard.take());
        }
    }
}

/// Validates worker arguments, enrolled APK identity, inherited descriptors, and launches
/// `shiraz_art::run_activity` under `supervise_process` (`app_worker.py:15-55`).
pub fn run_app_worker(
    args: &[String],
    env_in: &BTreeMap<String, String>,
    paths: &WorkerRuntimePaths,
) -> Result<i32> {
    if !matches!(args.len(), 5 | 6 | 7 | 9) {
        return Err(SessionError::Value("Activity worker arguments".to_owned()));
    }

    let mut env = env_in.clone();
    let control_fd_str = env.remove("SHIRAZ_PROCESS_CONTROL_FD");
    let settings: LaunchSettings = if args.len() >= 6 {
        let raw: serde_json::Value = serde_json::from_str(&args[5])?;
        normalize_settings(Some(&raw))?
    } else {
        normalize_settings(None)?
    };

    env.insert(
        "SHIRAZ_GUEST_LOADER".to_owned(),
        if settings.native_code { "1" } else { "0" }.to_owned(),
    );
    if let Some(ref embed) = settings.embed {
        validate_embed_paths_host(embed)?;
        env.insert("SHIRAZ_LIVE_INPUT".to_owned(), embed.input.clone());
        env.insert("SHIRAZ_EMBED_FRAME".to_owned(), embed.frame.clone());
    }

    let registry_dir = Path::new(&args[1]);
    let package = &args[2];
    let sha256 = &args[3];
    let broker_fd: RawFd = args[4]
        .parse()
        .map_err(|_| SessionError::Format("Invalid inherited broker channel".to_owned()))?;
    if broker_fd < 3 {
        return Err(SessionError::Format(
            "Invalid inherited broker channel".to_owned(),
        ));
    }

    let launch_channel: Option<(RawFd, u32)> = if args.len() == 9 {
        let desc: RawFd = args[7]
            .parse()
            .map_err(|_| SessionError::Format("Invalid activity launch channel".to_owned()))?;
        let caller_uid: u32 = args[8]
            .parse()
            .map_err(|_| SessionError::Format("Invalid activity launch channel".to_owned()))?;
        if desc < 3 || desc == broker_fd || !(10000..=19999).contains(&caller_uid) {
            return Err(SessionError::Format(
                "Invalid activity launch channel".to_owned(),
            ));
        }
        Some((desc, caller_uid))
    } else {
        None
    };

    let control_fd: Option<RawFd> = if let Some(ref raw) = control_fd_str {
        let fd: RawFd = raw.parse().map_err(|_| {
            SessionError::Format("Invalid private process control descriptor".to_owned())
        })?;
        if fd < 3 || fd == broker_fd || launch_channel.is_some_and(|(lfd, _)| fd == lfd) {
            return Err(SessionError::Format(
                "Invalid private process control descriptor".to_owned(),
            ));
        }
        Some(fd)
    } else {
        None
    };

    let reg = PackageRegistry::open(registry_dir)?;
    let apk = reg.launch_apk_with_env(package, sha256, &env)?;
    let report = inspect_apk_path_with_env(&apk, true, &env)?;
    if report.apk_sha256 != *sha256 || report.manifest.package != *package {
        return Err(SessionError::Format(
            "Registered Activity identity changed".to_owned(),
        ));
    }

    let mut opts =
        RunActivityOptions::for_launcher(paths.root.clone(), paths.host.clone(), apk, report);
    opts.width = settings.width;
    opts.height = settings.height;
    opts.frames = settings.frames;
    opts.snapshot = settings.snapshot.map(PathBuf::from);
    opts.timeout = settings
        .timeout
        .map(|s| std::time::Duration::from_secs(s as u64));
    opts.log_level = settings.log_level;
    opts.device_profile = settings.device_profile.map(PathBuf::from);
    opts.registry = Some(registry_dir.to_path_buf());
    opts.sandbox = settings.sandbox;
    opts.allow_network = settings.allow_network;
    opts.broker_fd = Some(broker_fd);
    opts.package_uid = Some(reg.identity(package)?.uid);
    opts.environ = env;
    if args.len() >= 7 {
        opts.target = LaunchTargetKind::ExplicitActivity {
            component: args[6].clone(),
            activity_channel: launch_channel,
        };
    }

    let supervise_error: Arc<Mutex<Option<SessionError>>> = Arc::new(Mutex::new(None));
    let _supervise_guard = if let Some(cfd) = control_fd {
        // SAFETY: `cfd` was validated (`>= 3`, distinct from `broker_fd` and `launch_channel`)
        // and inherited for this worker's private `ProcessControl` channel.
        let owned = unsafe { OwnedFd::from_raw_fd(cfd) };
        let fd_slot = Arc::new(Mutex::new(Some(owned)));
        let guard = SuperviseGuard {
            control_fd: Arc::clone(&fd_slot),
        };
        opts.process_observer = Some(Arc::new(WorkerProcessObserver::new(
            fd_slot,
            Arc::clone(&supervise_error),
        )));
        Some(guard)
    } else {
        None
    };

    let activity_res = run_activity(&opts);
    if let Some(err) = supervise_error.lock().ok().and_then(|mut g| g.take()) {
        return Err(err);
    }
    Ok(activity_res?)
}

struct WorkerProcessObserver {
    control_fd: Arc<Mutex<Option<OwnedFd>>>,
    supervise_error: Arc<Mutex<Option<SessionError>>>,
}

impl WorkerProcessObserver {
    fn new(
        control_fd: Arc<Mutex<Option<OwnedFd>>>,
        supervise_error: Arc<Mutex<Option<SessionError>>>,
    ) -> Self {
        Self {
            control_fd,
            supervise_error,
        }
    }
}

impl ProcessObserver for WorkerProcessObserver {
    fn on_spawn(&self, pid: u32) -> shiraz_art::Result<Box<dyn std::any::Any + Send>> {
        let owned_fd = self
            .control_fd
            .lock()
            .map_err(|_| shiraz_art::ArtError::Format("control fd lock poisoned".into()))?
            .take()
            .ok_or_else(|| {
                shiraz_art::ArtError::Format("process control descriptor already claimed".into())
            })?;
        let stream = StdUnixStream::from(owned_fd);
        let (startup_tx, startup_rx) = mpsc::channel::<Result<()>>();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let sup_err = Arc::clone(&self.supervise_error);
        let join = std::thread::Builder::new()
            .name("shiraz-worker-supervise".to_owned())
            .spawn(move || {
                let mut startup_tx = Some(startup_tx);
                let res = supervise_process(stream, pid, || {
                    if let Some(tx) = startup_tx.take() {
                        let _ = tx.send(Ok(()));
                    }
                    let _ = done_rx.recv();
                    Ok(())
                });
                if let Err(err) = res {
                    if let Some(tx) = startup_tx.take() {
                        let _ = tx.send(Err(err));
                    } else if let Ok(mut g) = sup_err.lock() {
                        *g = Some(err);
                    }
                }
            })
            .map_err(shiraz_art::ArtError::Io)?;

        match startup_rx.recv() {
            Ok(Ok(())) => Ok(Box::new(SuperviseHandle {
                done_tx: Some(done_tx),
                join: Some(join),
            })),
            Ok(Err(err)) => {
                drop(done_tx);
                let _ = join.join();
                Err(shiraz_art::ArtError::Format(err.to_string()))
            }
            Err(_) => {
                drop(done_tx);
                let _ = join.join();
                Err(shiraz_art::ArtError::Format(
                    "Process control supervisor exited unexpectedly".to_owned(),
                ))
            }
        }
    }
}

struct SuperviseHandle {
    done_tx: Option<mpsc::Sender<()>>,
    join: Option<std::thread::JoinHandle<()>>,
}

impl Drop for SuperviseHandle {
    fn drop(&mut self) {
        self.done_tx.take();
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}
