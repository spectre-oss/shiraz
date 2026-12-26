// SPDX-License-Identifier: GPL-3.0-only
//! Pre-warmed standalone ART standby pool (`SOCK_SEQPACKET` + `SCM_RIGHTS` + `READY\n`
//! handshake) and `DirectProcessControl` (`src/shiraz/warm_pool.py`).

use std::collections::BTreeMap;
use std::fs::File;
use std::io::IoSlice;
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd, RawFd};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

use rustix::net::{
    AddressFamily, RecvFlags, SendAncillaryBuffer, SendAncillaryMessage, SendFlags, Shutdown,
    SocketFlags, SocketType, recv, sendmsg, shutdown, socketpair, sockopt,
};
use shiraz_aot::art_isa_for_machine;
use shiraz_platform::abi::current_machine;
use shiraz_platform::nix_env::ensure_nix_runtime_env;
use shiraz_types::HostOs;

pub use shiraz_platform::perf_boost::{boost_process_big_cores, detect_big_cpus};
pub use shiraz_wire::warm_pool::{READY_BANNER, WarmPoolHandoff, encode_handoff_payload};

use crate::art_command::{
    JARS, SENSITIVE_HOST_ENV, add_android_preloads, art_execution_options,
    compute_gc_and_boot_aot_args, detect_pipewire_alsa, runtime_inputs, staged_aot_substitution,
};
use crate::darwin::{DARWIN_FONTCONFIG_FILE, DARWIN_JARS, DARWIN_LIBRARIES};
use crate::error::{ArtError, Result};

/// Direct `ProcessControl`-compatible wrapper when `HostSession` owns `dalvikvm` directly
/// (`warm_pool.py:102-126`).
#[derive(Debug)]
pub struct DirectProcessControl {
    pid: u32,
    ended: AtomicBool,
    group_termination_requested: AtomicBool,
}

impl DirectProcessControl {
    pub fn new(pid: u32) -> Self {
        Self {
            pid,
            ended: AtomicBool::new(false),
            group_termination_requested: AtomicBool::new(false),
        }
    }

    pub fn reported_pid(&self) -> Option<u32> {
        if self.ended.load(Ordering::Acquire) {
            None
        } else {
            Some(self.pid)
        }
    }

    pub fn group_termination_requested(&self) -> bool {
        self.group_termination_requested.load(Ordering::Acquire)
    }

    pub fn terminate(&self, expected_pid: u32) -> Result<()> {
        if self.reported_pid() != Some(expected_pid) {
            return Err(ArtError::Permission(
                "Process identity unavailable or changed".to_owned(),
            ));
        }
        self.group_termination_requested
            .store(true, Ordering::Release);
        #[cfg(unix)]
        {
            if let Err(err) = killpg_signal(self.pid, rustix::process::Signal::KILL)
                && err != rustix::io::Errno::SRCH
            {
                self.group_termination_requested
                    .store(false, Ordering::Release);
                return Err(ArtError::Io(std::io::Error::from_raw_os_error(
                    err.raw_os_error(),
                )));
            }
        }
        Ok(())
    }

    pub fn close(&self) {
        self.ended.store(true, Ordering::Release);
    }
}

#[cfg(unix)]
fn killpg_signal(
    pgid: u32,
    sig: rustix::process::Signal,
) -> std::result::Result<(), rustix::io::Errno> {
    let raw_pid = i32::try_from(pgid).map_err(|_| rustix::io::Errno::INVAL)?;
    let Some(pid) = rustix::process::Pid::from_raw(raw_pid) else {
        return Err(rustix::io::Errno::INVAL);
    };
    rustix::process::kill_process_group(pid, sig)
}

/// Checks whether the native warm-pool JNI bridge and framework JARs exist (`warm_pool.py:163-174`).
pub fn warm_pool_available(root: &Path, system: Option<HostOs>) -> bool {
    let os_name = system.or_else(HostOs::current);
    let lib = match os_name {
        Some(HostOs::Linux) => root.join("build/libshiraz-warm-pool.so"),
        Some(HostOs::Darwin) => root.join(DARWIN_LIBRARIES).join("libshiraz-warm-pool.so"),
        _ => return false,
    };
    lib.is_file()
        && (root.join("build/shiraz-warm-pool.jar").is_file()
            || root.join("build/shiraz-framework.jar").is_file())
}

/// Builds the command and base environment for one idle pre-warmed standby `dalvikvm`
/// (`warm_pool.py:177-368`).
pub fn build_standby_command(
    root: &Path,
    host: &Path,
    aot_dir: Option<&Path>,
    environ: Option<&BTreeMap<String, String>>,
    control_fd: RawFd,
    system: Option<HostOs>,
) -> Result<(Vec<String>, BTreeMap<String, String>)> {
    build_standby_command_with_machine(root, host, aot_dir, environ, control_fd, system, None)
}

/// `build_standby_command` with optional `machine` override for deterministic testing.
pub fn build_standby_command_with_machine(
    root: &Path,
    host: &Path,
    aot_dir: Option<&Path>,
    environ: Option<&BTreeMap<String, String>>,
    control_fd: RawFd,
    system: Option<HostOs>,
    machine_override: Option<&str>,
) -> Result<(Vec<String>, BTreeMap<String, String>)> {
    let mut env_in = match environ {
        Some(e) => e.clone(),
        None => shiraz_platform::paths::current_env(),
    };
    let os_name = system.unwrap_or_else(|| HostOs::current().unwrap_or(HostOs::Linux));
    let darwin = os_name == HostOs::Darwin;
    if !darwin {
        ensure_nix_runtime_env(&mut env_in, Some(root));
    }

    let execution_mode = if darwin {
        "interpreter".to_owned()
    } else {
        env_in
            .get("SHIRAZ_ART_MODE")
            .cloned()
            .unwrap_or_else(|| "jit".to_owned())
    };
    let mut execution_options = art_execution_options(&execution_mode)?;
    let sdk = shiraz_types::android::SdkLevel::default();
    let inputs = runtime_inputs(os_name, root, host, &execution_mode)?.for_sdk(root, sdk)?;
    let jar_list = if darwin { &DARWIN_JARS } else { &JARS };
    let boot = jar_list
        .iter()
        .map(|name| {
            host.join("framework")
                .join(name)
                .to_string_lossy()
                .into_owned()
        })
        .collect::<Vec<_>>()
        .join(":");

    let local_lib_dir = env_in
        .get("SHIRAZ_LOCAL_LIB_DIR")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(".local/lib"));
    let native_lib_dir = if darwin {
        root.join(DARWIN_LIBRARIES)
    } else {
        root.join("build")
    };

    let standby_work = root.join(if darwin {
        "build/macos/warm-pool"
    } else {
        "build/warm-pool"
    });
    for sub in ["android-data/dalvik-cache", "cache", "tmp", "home"] {
        std::fs::create_dir_all(standby_work.join(sub))?;
    }

    let mut env = env_in.clone();
    env.insert(
        "ANDROID_ROOT".to_owned(),
        host.to_string_lossy().into_owned(),
    );
    env.insert(
        "ANDROID_DATA".to_owned(),
        standby_work
            .join("android-data")
            .to_string_lossy()
            .into_owned(),
    );
    env.insert(
        "XDG_CACHE_HOME".to_owned(),
        standby_work.join("cache").to_string_lossy().into_owned(),
    );
    env.insert("BOOTCLASSPATH".to_owned(), boot.clone());
    env.insert(
        "SHIRAZ_FONT_DIR".to_owned(),
        root.join(".local/share/shiraz/fonts")
            .to_string_lossy()
            .into_owned(),
    );
    env.insert(
        "SHIRAZ_ANDROID_FONT_DIR".to_owned(),
        root.join(".local/share/shiraz/fonts")
            .to_string_lossy()
            .into_owned(),
    );
    env.insert(
        "XDG_DATA_DIRS".to_owned(),
        format!("{}:/usr/share", root.join(".local/share").display()),
    );

    if darwin {
        env.remove("LD_PRELOAD");
        env.remove("DYLD_INSERT_LIBRARIES");
        let fc_file = root.join(DARWIN_FONTCONFIG_FILE);
        env.insert(
            "FONTCONFIG_FILE".to_owned(),
            fc_file.to_string_lossy().into_owned(),
        );
        if let Some(p) = fc_file.parent() {
            env.insert(
                "FONTCONFIG_PATH".to_owned(),
                p.to_string_lossy().into_owned(),
            );
        }
        let angle_egl = root.join(DARWIN_LIBRARIES).join("libEGL.dylib");
        if angle_egl.is_file() && env.get("SHIRAZ_EGL_LIBRARY").is_none_or(String::is_empty) {
            env.insert(
                "SHIRAZ_EGL_LIBRARY".to_owned(),
                angle_egl.to_string_lossy().into_owned(),
            );
        }
        let egl_shim = root.join(DARWIN_LIBRARIES).join("libEGL_shim.so");
        if egl_shim.is_file() {
            env.entry("SHIRAZ_GUEST_EGL_SHIM".to_owned())
                .or_insert_with(|| egl_shim.to_string_lossy().into_owned());
        }
        env.entry("SHIRAZ_GUEST_ANDROID_LIB_DIR".to_owned())
            .or_insert_with(|| native_lib_dir.to_string_lossy().into_owned());
    } else {
        env.insert(
            "LD_LIBRARY_PATH".to_owned(),
            format!(
                "{}:{}:{}",
                host.join("lib64").display(),
                local_lib_dir.display(),
                native_lib_dir.display()
            ),
        );
    }

    for key in ["SDL_VIDEODRIVER", "SDL_RENDER_DRIVER"] {
        if let Some(val) = env.remove(key) {
            env.entry(format!("SHIRAZ_HOST_{key}")).or_insert(val);
        }
    }
    for key in SENSITIVE_HOST_ENV {
        if key != "SHIRAZ_GUEST_CACHE_CATALOG_FD" {
            env.remove(key);
        }
    }

    if !darwin
        && env.get("SHIRAZ_AUDIO_DEVICE").is_none_or(String::is_empty)
        && let Some(detected) = detect_pipewire_alsa(&env, root)
    {
        env.insert("SHIRAZ_AUDIO_DEVICE".to_owned(), detected.to_owned());
    }

    if !darwin {
        add_android_preloads(root, &mut env);
    }

    let machine = machine_override
        .map(str::to_owned)
        .unwrap_or_else(current_machine);
    let mut env_for_aot = env_in.clone();
    if let Some(dir) = aot_dir {
        env_for_aot.insert(
            "SHIRAZ_AOT_DIR".to_owned(),
            dir.to_string_lossy().into_owned(),
        );
    }

    let mut cp_framework = inputs.framework.clone();
    let mut bundled = false;
    let warm_jar = root.join("build/shiraz-warm-pool.jar");
    let mut cp_warm_jar = warm_jar.clone();
    let aot_dir_raw = env_for_aot
        .get("SHIRAZ_AOT_DIR")
        .map(|s| s.trim())
        .unwrap_or("");
    if !aot_dir_raw.is_empty()
        && !execution_options.iter().any(|o| o == "-Xint")
        && let Ok(isa) = art_isa_for_machine(&machine)
    {
        let (sfw, _) = staged_aot_substitution(aot_dir_raw, isa, &inputs.framework, None, None);
        let cache = Path::new(aot_dir_raw);
        let sdk_jar = crate::managed_sdk::compiled_framework(cache, isa, root, host, sdk);
        bundled = sdk_jar.is_some();
        cp_framework = sdk_jar.unwrap_or(sfw);
        let stage = cache.join("stage");
        let staged_wp = stage.join("shiraz-warm-pool.jar");
        if warm_jar.is_file()
            && staged_wp.exists()
            && stage
                .join("oat")
                .join(isa)
                .join("shiraz-warm-pool.odex")
                .is_file()
            && let (Ok(sw), Ok(w)) = (
                std::fs::canonicalize(&staged_wp),
                std::fs::canonicalize(&warm_jar),
            )
            && sw == w
        {
            cp_warm_jar = staged_wp;
        }
    }

    // Standby pool defaults: SHIRAZ_FAST_GC="1", SHIRAZ_CHECK_JNI="0".
    let (aot_args, gc_args, check_jni_args, trace_aot_args) =
        compute_gc_and_boot_aot_args(&env_for_aot, &execution_options, &machine, "1", "0");

    // When boot.art and shiraz-framework.odex are both active and the caller opts into
    // AOT-only execution (`SHIRAZ_ART_USE_JIT=0`), run ART without JIT init/code-cache
    // overhead (without `-Xint`, so native ARM64 AOT code executes at full speed).
    if !darwin
        && env_in.get("SHIRAZ_ART_USE_JIT").map(String::as_str) == Some("0")
        && !execution_options.iter().any(|o| o == "-Xint")
        && !aot_args.is_empty()
        && cp_framework != inputs.framework
    {
        execution_options = vec!["-Xusejit:false".to_owned()];
    }

    let trust_store: Vec<String> = env_in
        .get("SHIRAZ_JAVA_TRUST_STORE")
        .filter(|s| !s.is_empty())
        .map(|s| vec![format!("-Djavax.net.ssl.trustStore={s}")])
        .unwrap_or_default();
    let classpath = if warm_jar.is_file() {
        format!("{}:{}", cp_framework.display(), cp_warm_jar.display())
    } else {
        cp_framework.to_string_lossy().into_owned()
    };

    let mut command = vec![inputs.vm.to_string_lossy().into_owned()];
    command.extend(gc_args);
    command.push(format!("-Xbootclasspath:{boot}"));
    command.push("-Xnoimage-dex2oat".to_owned());
    command.extend(aot_args);
    command.extend(execution_options);
    command.extend(check_jni_args);
    command.extend(trace_aot_args);
    if !darwin {
        command.push(format!("-Xcompiler:{}", host.join("bin/dex2oat").display()));
    }
    if darwin && env_in.get("SHIRAZ_GUEST_LOADER").map(String::as_str) == Some("1") {
        let guest_bridge = root.join(DARWIN_LIBRARIES).join("libshiraz-guest.so");
        if guest_bridge.is_file()
            && let Ok(canon) = std::fs::canonicalize(guest_bridge)
        {
            command.push(format!("-XX:NativeBridge={}", canon.display()));
        }
    }
    command.extend(trust_store);
    command.push(format!(
        "-Djava.library.path={}:{}",
        host.join("lib64").display(),
        native_lib_dir.display()
    ));
    command.push(format!(
        "-Dshiraz.frameworkResources={}",
        inputs.framework_resources.display()
    ));
    command.push(format!(
        "-Dshiraz.speechData={}",
        root.join(".local/share").display()
    ));
    command.push("-cp".to_owned());
    // A standby process owns exactly one SDK. An app requesting a
    // different SDK is launched cold by the session dispatcher.
    let classpath = if bundled {
        classpath
    } else {
        let sdk_dex = crate::managed_sdk::stage(&standby_work, sdk, &inputs.framework)?;
        format!("{}:{classpath}", sdk_dex.display())
    };
    env.insert(shiraz_types::android::SdkLevel::ENV.into(), sdk.to_string());
    env.insert("SHIRAZ_ANDROID_RELEASE".into(), sdk.release().to_owned());
    command.push(classpath);
    command.push("shiraz.runtime.WarmPoolRunner".to_owned());
    command.push(control_fd.to_string());
    // Trailing marker so ServiceProcess recognizes the ART command prefix.
    command.push("shiraz.runtime.ActivityRunner".to_owned());

    if !darwin
        && let Some(loader) = env_in
            .get("SHIRAZ_RUNTIME_LOADER")
            .filter(|s| !s.is_empty())
        && !shiraz_platform::nix_env::is_script(&inputs.vm)
    {
        let ld_lib = env.remove("LD_LIBRARY_PATH").unwrap_or_default();
        let loader_parent = Path::new(loader)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut library_path = format!("{ld_lib}:{loader_parent}");
        if let Some(prepend) = env_in
            .get("SHIRAZ_PREPEND_LIBRARY_PATH")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            library_path = format!("{prepend}:{library_path}");
        }
        let preload = env.remove("LD_PRELOAD").unwrap_or_default();
        let mut wrapped = vec![loader.clone(), "--library-path".to_owned(), library_path];
        if !preload.is_empty() {
            wrapped.push("--preload".to_owned());
            wrapped.push(preload);
        }
        wrapped.extend(command);
        command = wrapped;
    }

    Ok((command, env))
}

struct StandbyState {
    closed: bool,
    proc: Option<Child>,
    sock: Option<Arc<OwnedFd>>,
    ready: bool,
    spawning: bool,
    in_flight_active: bool,
    in_flight_sock: Option<Weak<OwnedFd>>,
}

struct StandbySync {
    state: Mutex<StandbyState>,
    cv: Condvar,
}

pub type StandbyCommandFn = dyn Fn(&Path, &Path, Option<&Path>, RawFd) -> Result<(Vec<String>, BTreeMap<String, String>)>
    + Send
    + Sync;

pub type StandbyCommandBuilder = Arc<StandbyCommandFn>;

/// Maintains 1 pre-booted idle `dalvikvm` standby for near-instant app launches
/// (`warm_pool.py:371-589`).
pub struct WarmArtPool {
    root: PathBuf,
    host: PathBuf,
    aot_dir: Option<PathBuf>,
    replenish_delay: Duration,
    on_ready: Option<Arc<dyn Fn() + Send + Sync>>,
    base_env: Option<BTreeMap<String, String>>,
    command_builder: Option<StandbyCommandBuilder>,
    sync: Arc<StandbySync>,
}

impl WarmArtPool {
    pub fn new(
        root: PathBuf,
        host: PathBuf,
        aot_dir: Option<PathBuf>,
        replenish_delay: Duration,
        on_ready: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        Self::with_command_builder(root, host, aot_dir, replenish_delay, on_ready, None)
    }

    /// Creates a `WarmArtPool` with an explicit base environment (e.g. daemon NixOS runtime env).
    pub fn with_env(
        root: PathBuf,
        host: PathBuf,
        aot_dir: Option<PathBuf>,
        replenish_delay: Duration,
        on_ready: Option<Arc<dyn Fn() + Send + Sync>>,
        base_env: Option<BTreeMap<String, String>>,
    ) -> Self {
        let mut pool =
            Self::with_command_builder(root, host, aot_dir, replenish_delay, on_ready, None);
        pool.base_env = base_env;
        pool
    }

    /// Creates a `WarmArtPool` with an optional custom standby command builder (for isolated
    /// live `SOCK_SEQPACKET` + `SCM_RIGHTS` testing without a full ART tree).
    pub fn with_command_builder(
        root: PathBuf,
        host: PathBuf,
        aot_dir: Option<PathBuf>,
        replenish_delay: Duration,
        on_ready: Option<Arc<dyn Fn() + Send + Sync>>,
        command_builder: Option<StandbyCommandBuilder>,
    ) -> Self {
        Self {
            root,
            host,
            aot_dir,
            replenish_delay,
            on_ready,
            base_env: None,
            command_builder,
            sync: Arc::new(StandbySync {
                state: Mutex::new(StandbyState {
                    closed: false,
                    proc: None,
                    sock: None,
                    ready: false,
                    spawning: false,
                    in_flight_active: false,
                    in_flight_sock: None,
                }),
                cv: Condvar::new(),
            }),
        }
    }

    pub fn ready(&self) -> bool {
        let Ok(mut guard) = self.sync.state.lock() else {
            return false;
        };
        if guard.closed || !guard.ready || guard.sock.is_none() {
            return false;
        }
        match guard.proc.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => false,
        }
    }

    /// Returns `true` when standby VMs are configured for AOT-only execution (`SHIRAZ_ART_USE_JIT=0`).
    pub fn jit_disabled(&self) -> bool {
        self.base_env
            .as_ref()
            .and_then(|e| e.get("SHIRAZ_ART_USE_JIT"))
            .map(String::as_str)
            == Some("0")
    }

    /// Spawns a standby `dalvikvm` asynchronously after `delay`.
    pub fn ensure_standby_async(&self, delay: Duration) {
        if self.command_builder.is_none() && !warm_pool_available(&self.root, None) {
            return;
        }
        {
            let Ok(mut guard) = self.sync.state.lock() else {
                return;
            };
            if guard.closed || guard.spawning {
                return;
            }
            if let Some(ref mut proc) = guard.proc
                && matches!(proc.try_wait(), Ok(None))
            {
                return;
            }
            guard.spawning = true;
        }

        let root = self.root.clone();
        let host = self.host.clone();
        let aot_dir = self.aot_dir.clone();
        let on_ready = self.on_ready.clone();
        let base_env = self.base_env.clone();
        let command_builder = self.command_builder.clone();
        let sync = Arc::clone(&self.sync);

        let spawn_res = std::thread::Builder::new()
            .name("shiraz-warm-art-pool".to_owned())
            .spawn(move || {
                struct ResetSpawning(Arc<StandbySync>);
                impl Drop for ResetSpawning {
                    fn drop(&mut self) {
                        if let Ok(mut g) = self.0.state.lock() {
                            g.spawning = false;
                            self.0.cv.notify_all();
                        }
                    }
                }
                let _reset = ResetSpawning(Arc::clone(&sync));

                if !delay.is_zero() {
                    let deadline = Instant::now() + delay;
                    if let Ok(mut guard) = sync.state.lock() {
                        while !guard.closed {
                            let rem = deadline.saturating_duration_since(Instant::now());
                            if rem.is_zero() {
                                break;
                            }
                            let Ok((next, _)) = sync.cv.wait_timeout(guard, rem) else {
                                return;
                            };
                            guard = next;
                        }
                        if guard.closed {
                            return;
                        }
                    }
                }

                let _ = spawn_standby_inner(
                    &root,
                    &host,
                    aot_dir.as_deref(),
                    on_ready.as_deref(),
                    base_env.as_ref(),
                    command_builder.as_deref(),
                    &sync,
                );
            });
        if spawn_res.is_err()
            && let Ok(mut guard) = self.sync.state.lock()
        {
            guard.spawning = false;
            self.sync.cv.notify_all();
        }
    }

    /// Synchronous standby spawn helper (also useful for deterministic tests).
    pub fn spawn_standby_sync(&self) -> Result<()> {
        if self.command_builder.is_none() && !warm_pool_available(&self.root, None) {
            return Err(ArtError::Format("Warm ART pool unavailable".to_owned()));
        }
        spawn_standby_inner(
            &self.root,
            &self.host,
            self.aot_dir.as_deref(),
            self.on_ready.as_deref(),
            self.base_env.as_ref(),
            self.command_builder.as_deref(),
            &self.sync,
        )
    }

    /// Atomically claims the ready standby and delivers the launch handoff + 3 FDs over `SCM_RIGHTS`.
    #[allow(clippy::too_many_arguments)]
    pub fn claim_and_dispatch(
        &self,
        data_dir: &Path,
        app_lib_dir: &Path,
        cp_apk: &Path,
        env_pairs: Vec<(String, String)>,
        prop_pairs: Vec<(String, String)>,
        activity_args: Vec<String>,
        broker_fd: BorrowedFd<'_>,
        stdout_fd: BorrowedFd<'_>,
        stderr_fd: BorrowedFd<'_>,
    ) -> Option<Child> {
        let (mut proc, sock) = {
            let mut guard = self.sync.state.lock().ok()?;
            if guard.closed || !guard.ready {
                return None;
            }
            let proc_alive = guard
                .proc
                .as_mut()
                .is_some_and(|c| matches!(c.try_wait(), Ok(None)));
            if !proc_alive || guard.sock.is_none() {
                return None;
            }
            guard.ready = false;
            let proc = guard.proc.take()?;
            let sock = guard.sock.take()?;
            (proc, sock)
        };

        let payload = match encode_handoff_payload(&WarmPoolHandoff {
            data_dir: data_dir.to_string_lossy().into_owned(),
            app_lib_dir: app_lib_dir.to_string_lossy().into_owned(),
            cp_apk: cp_apk.to_string_lossy().into_owned(),
            env_pairs,
            prop_pairs,
            activity_args,
        }) {
            Ok(p) => p,
            Err(_) => {
                kill_and_reap(&mut proc);
                self.ensure_standby_async(self.replenish_delay);
                return None;
            }
        };

        let pid = proc.id();
        boost_process_big_cores(pid, Duration::from_secs(3));

        let send_res =
            send_handoff_with_fds(sock.as_fd(), &payload, [broker_fd, stdout_fd, stderr_fd]);
        drop(sock);

        if send_res.is_err() {
            kill_and_reap(&mut proc);
            self.ensure_standby_async(self.replenish_delay);
            return None;
        }

        self.ensure_standby_async(self.replenish_delay);
        Some(proc)
    }

    pub fn close(&self) {
        let (proc, sock, in_flight) = {
            let Ok(mut guard) = self.sync.state.lock() else {
                return;
            };
            guard.closed = true;
            guard.ready = false;
            let proc = guard.proc.take();
            let sock = guard.sock.take();
            let in_flight = guard.in_flight_sock.take().and_then(|w| w.upgrade());
            self.sync.cv.notify_all();
            (proc, sock, in_flight)
        };
        drop(sock);
        if let Some(ref s) = in_flight {
            let _ = shutdown(s.as_fd(), Shutdown::Both);
        }
        if let Some(mut child) = proc {
            terminate_process_group(&mut child);
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        if let Ok(mut guard) = self.sync.state.lock() {
            while guard.in_flight_active {
                let rem = deadline.saturating_duration_since(Instant::now());
                if rem.is_zero() {
                    break;
                }
                let Ok((next, _)) = self.sync.cv.wait_timeout(guard, rem) else {
                    break;
                };
                guard = next;
            }
        }
    }
}

impl Drop for WarmArtPool {
    fn drop(&mut self) {
        self.close();
    }
}

fn spawn_standby_inner(
    root: &Path,
    host: &Path,
    aot_dir: Option<&Path>,
    on_ready: Option<&(dyn Fn() + Send + Sync)>,
    base_env: Option<&BTreeMap<String, String>>,
    command_builder: Option<&StandbyCommandFn>,
    sync: &StandbySync,
) -> Result<()> {
    struct ResetInFlight<'a>(&'a StandbySync);
    impl Drop for ResetInFlight<'_> {
        fn drop(&mut self) {
            if let Ok(mut g) = self.0.state.lock() {
                g.in_flight_active = false;
                g.in_flight_sock = None;
                self.0.cv.notify_all();
            }
        }
    }

    {
        let mut guard = sync
            .state
            .lock()
            .map_err(|_| ArtError::Format("Warm pool lock poisoned".to_owned()))?;
        while guard.in_flight_active && !guard.closed {
            guard = sync
                .cv
                .wait(guard)
                .map_err(|_| ArtError::Format("Warm pool lock poisoned".to_owned()))?;
        }
        if guard.closed {
            return Ok(());
        }
        if let Some(ref mut proc) = guard.proc
            && matches!(proc.try_wait(), Ok(None))
        {
            return Ok(());
        }
        guard.in_flight_active = true;
    }
    let in_flight_guard = ResetInFlight(sync);

    let sock_type = if cfg!(target_os = "linux") {
        SocketType::SEQPACKET
    } else {
        SocketType::STREAM
    };
    let (parent_sock, child_sock) =
        socketpair(AddressFamily::UNIX, sock_type, SocketFlags::CLOEXEC, None)
            .map_err(|e| ArtError::Io(std::io::Error::from_raw_os_error(e.raw_os_error())))?;
    let parent_sock = Arc::new(parent_sock);

    let child_raw = child_sock.as_raw_fd();
    let (command, env) = match command_builder {
        Some(builder) => builder(root, host, aot_dir, child_raw)?,
        None => build_standby_command(root, host, aot_dir, base_env, child_raw, None)?,
    };
    if command.is_empty() {
        return Err(ArtError::Format(
            "Empty warm pool standby command".to_owned(),
        ));
    }

    let standby_log = root.join("build/warm-pool/standby.log");
    if let Some(parent) = standby_log.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let log_out = File::create(&standby_log)?;
    let log_err = log_out.try_clone()?;

    #[cfg(target_os = "linux")]
    let (env, inherited, _picker) = {
        let mut env = env;
        let mut inherited = vec![child_raw];
        let picker = if command_builder.is_none() {
            Some(crate::attach_file_picker(&mut env, &mut inherited)?)
        } else {
            None
        };
        (env, inherited, picker)
    };
    #[cfg(not(target_os = "linux"))]
    let inherited = [child_raw];

    let mut cmd = Command::new(&command[0]);
    cmd.args(&command[1..])
        .current_dir(root)
        .env_clear()
        .envs(&env)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_out))
        .stderr(Stdio::from(log_err));

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: Runs post-fork, pre-exec; calls only async-signal-safe `libc::setsid()`
        // and `libc::fcntl` (`F_GETFD`/`F_SETFD`) on the pre-collected socket descriptors.
        unsafe {
            cmd.pre_exec(move || {
                if libc::setsid() == -1 {
                    return Err(std::io::Error::last_os_error());
                }
                for &fd in &inherited {
                    let flags = libc::fcntl(fd, libc::F_GETFD);
                    if flags == -1
                        || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) == -1
                    {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
    }

    let mut child = cmd.spawn()?;
    drop(child_sock);

    {
        let mut guard = sync
            .state
            .lock()
            .map_err(|_| ArtError::Format("Warm pool lock poisoned".to_owned()))?;
        if guard.closed {
            drop(guard);
            drop(parent_sock);
            kill_and_reap(&mut child);
            return Err(ArtError::Format(
                "Warm pool closed during standby spawn".to_owned(),
            ));
        }
        guard.in_flight_sock = Some(Arc::downgrade(&parent_sock));
    }

    let handshake_res: Result<()> = (|| {
        sockopt::set_socket_timeout(
            parent_sock.as_fd(),
            sockopt::Timeout::Recv,
            Some(Duration::from_secs(8)),
        )
        .map_err(|e| ArtError::Io(std::io::Error::from_raw_os_error(e.raw_os_error())))?;
        let mut buf = [0u8; 64];
        let mut filled = 0usize;
        if cfg!(target_os = "linux") {
            let (n, _) = recv(parent_sock.as_fd(), &mut buf, RecvFlags::empty())
                .map_err(|e| ArtError::Io(std::io::Error::from_raw_os_error(e.raw_os_error())))?;
            filled = n;
        } else {
            while filled < READY_BANNER.len() {
                let (n, _) = recv(parent_sock.as_fd(), &mut buf[filled..], RecvFlags::empty())
                    .map_err(|e| {
                        ArtError::Io(std::io::Error::from_raw_os_error(e.raw_os_error()))
                    })?;
                if n == 0 {
                    break;
                }
                filled += n;
            }
        }
        let still_alive = matches!(child.try_wait(), Ok(None));
        if &buf[..filled] != READY_BANNER || !still_alive {
            return Err(ArtError::Format(format!(
                "Warm standby failed readiness handshake: {:?}",
                &buf[..filled]
            )));
        }
        sockopt::set_socket_timeout(
            parent_sock.as_fd(),
            sockopt::Timeout::Recv,
            Some(Duration::from_secs(2)),
        )
        .map_err(|e| ArtError::Io(std::io::Error::from_raw_os_error(e.raw_os_error())))?;
        sockopt::set_socket_timeout(
            parent_sock.as_fd(),
            sockopt::Timeout::Send,
            Some(Duration::from_secs(2)),
        )
        .map_err(|e| ArtError::Io(std::io::Error::from_raw_os_error(e.raw_os_error())))?;
        Ok(())
    })();

    if let Err(err) = handshake_res {
        if let Ok(mut guard) = sync.state.lock() {
            guard.in_flight_sock = None;
        }
        drop(parent_sock);
        kill_and_reap(&mut child);
        return Err(err);
    }

    let mut child_opt = Some(child);
    let mut sock_opt = Some(parent_sock);
    enum StoreOutcome {
        Stored,
        Closed,
        AlreadyAlive,
    }
    let outcome = {
        let mut guard = sync
            .state
            .lock()
            .map_err(|_| ArtError::Format("Warm pool lock poisoned".to_owned()))?;
        guard.in_flight_sock = None;
        if guard.closed {
            StoreOutcome::Closed
        } else if guard
            .proc
            .as_mut()
            .is_some_and(|p| matches!(p.try_wait(), Ok(None)))
        {
            StoreOutcome::AlreadyAlive
        } else {
            guard.proc = child_opt.take();
            guard.sock = sock_opt.take();
            guard.ready = true;
            StoreOutcome::Stored
        }
    };

    match outcome {
        StoreOutcome::Closed => {
            drop(sock_opt.take());
            if let Some(mut orphan) = child_opt.take() {
                kill_and_reap(&mut orphan);
            }
            return Err(ArtError::Format(
                "Warm pool closed during standby spawn".to_owned(),
            ));
        }
        StoreOutcome::AlreadyAlive => {
            drop(sock_opt.take());
            if let Some(mut duplicate) = child_opt.take() {
                kill_and_reap(&mut duplicate);
            }
            drop(in_flight_guard);
            return Ok(());
        }
        StoreOutcome::Stored => {}
    }

    drop(in_flight_guard);
    if let Some(cb) = on_ready {
        cb();
    }
    Ok(())
}

fn send_handoff_with_fds(
    sock: BorrowedFd<'_>,
    payload: &[u8],
    fds: [BorrowedFd<'_>; 3],
) -> std::io::Result<usize> {
    let iov = [IoSlice::new(payload)];
    let mut cmsg_space = [MaybeUninit::<u8>::uninit(); 64];
    let mut ancillary = SendAncillaryBuffer::new(&mut cmsg_space);
    if !ancillary.push(SendAncillaryMessage::ScmRights(&fds)) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Failed to pack SCM_RIGHTS",
        ));
    }
    sendmsg(sock, &iov, &mut ancillary, SendFlags::empty())
        .map_err(|e| std::io::Error::from_raw_os_error(e.raw_os_error()))
}

fn kill_and_reap(child: &mut Child) {
    #[cfg(unix)]
    {
        if matches!(child.try_wait(), Ok(None)) {
            let _ = killpg_signal(child.id(), rustix::process::Signal::KILL);
        }
    }
    #[cfg(not(unix))]
    {
        let _ = child.kill();
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline {
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn terminate_process_group(child: &mut Child) {
    if !matches!(child.try_wait(), Ok(None)) {
        return;
    }
    #[cfg(unix)]
    {
        let _ = killpg_signal(child.id(), rustix::process::Signal::TERM);
    }
    #[cfg(not(unix))]
    {
        let _ = child.kill();
    }
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline {
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    kill_and_reap(child);
}
