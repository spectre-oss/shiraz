// SPDX-License-Identifier: GPL-3.0-only
//! Background page-cache warming, shared/per-app AOT compilation, and WarmArtPool coordination.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_aot::{
    MemoryWarmer, app_aot_ready, collect_warm_files, default_warm_max_bytes, ensure_app_aot,
    ensure_boot_and_framework_aot, ensure_warm_pool_aot,
};
use shiraz_apk::{inspect_apk_path_with_env, normalize_manifest_flags_with_env};
use shiraz_art::{WarmArtPool, activity_process_name, extract_native};
use shiraz_desktop::write_desktop_entry;
use shiraz_platform::abi::{Abi, native_abi};
use shiraz_platform::nix_env::ensure_nix_runtime_env;
use shiraz_registry::PackageRegistry;
use shiraz_types::Sha256;

use crate::apps::{LabelCache, list_installed_apps};
use crate::status::DaemonRuntimeError;

#[derive(Debug, Default)]
pub struct OptimizationCoordinator {
    running: AtomicBool,
    pending: AtomicBool,
    when_idle: AtomicBool,
    active_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

impl OptimizationCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Coalesce launch misses until the last guest exits. Do not start a
    /// compiler competing for CPU and memory with the first interactive frame.
    pub(crate) fn request_idle_pass(&self) {
        self.when_idle.store(true, Ordering::Release);
    }

    pub(crate) fn take_idle_pass(&self, idle: impl FnOnce() -> bool) -> bool {
        self.when_idle.load(Ordering::Acquire)
            && idle()
            && self.when_idle.swap(false, Ordering::AcqRel)
    }

    /// Attempts to start an optimization pass; returns `true` if caller acquired the slot.
    /// If already running, marks `pending` so the active runner performs one trailing pass.
    pub fn request_pass(&self) -> bool {
        if self
            .running
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            self.pending.store(false, Ordering::Release);
            true
        } else {
            self.pending.store(true, Ordering::Release);
            false
        }
    }

    pub fn finish_or_requeue(&self) -> bool {
        if self.pending.swap(false, Ordering::AcqRel) {
            true
        } else {
            self.running.store(false, Ordering::Release);
            false
        }
    }

    pub fn clear_running(&self) {
        self.pending.store(false, Ordering::Release);
        self.running.store(false, Ordering::Release);
    }

    pub async fn wait_idle(&self) {
        loop {
            let handle = {
                let mut guard = self.active_task.lock().unwrap_or_else(|e| e.into_inner());
                guard.take()
            };
            match handle {
                Some(jh) => {
                    let _ = jh.await;
                }
                None => break,
            }
        }
    }
}

pub struct OptimizePassContext<'a> {
    pub registry_dir: &'a Path,
    pub aot_root: &'a Path,
    pub root: &'a Path,
    pub host: &'a Path,
    pub prewarm_memory: bool,
    pub aot_enabled: bool,
    pub stop_flag: &'a AtomicBool,
    pub warmer: &'a MemoryWarmer,
    pub warm_pool: &'a WarmArtPool,
    pub label_cache: &'a Mutex<LabelCache>,
    pub env: &'a BTreeMap<String, String>,
    pub on_state: &'a dyn Fn(shiraz_wire::daemon_ipc::DaemonState, String),
    pub on_publish: &'a dyn Fn(),
    pub on_invalidate_apps: &'a dyn Fn(),
}

pub fn run_optimization_pass(ctx: &OptimizePassContext<'_>) {
    if ctx.stop_flag.load(Ordering::Acquire) {
        return;
    }
    let mut nix_env = ctx.env.clone();
    ensure_nix_runtime_env(&mut nix_env, Some(ctx.root));
    if ctx.stop_flag.load(Ordering::Acquire) {
        return;
    }
    (ctx.on_state)(shiraz_wire::daemon_ipc::DaemonState::Warming, String::new());
    if !ctx.stop_flag.load(Ordering::Acquire) {
        (ctx.on_publish)();
    }

    let result: std::result::Result<bool, DaemonRuntimeError> = (|| {
        let mut compiled_or_extracted = false;

        if ctx.prewarm_memory {
            let files = collect_warm_files(
                Some(ctx.aot_root),
                ctx.root,
                ctx.host,
                default_warm_max_bytes(),
            );
            ctx.warmer.warm(&files);
            if !ctx.stop_flag.load(Ordering::Acquire) {
                (ctx.on_publish)();
            }
        } else {
            ctx.warmer.release();
        }

        if ctx.aot_enabled && !ctx.stop_flag.load(Ordering::Acquire) {
            shiraz_art::prepare_aot_sdk(ctx.aot_root, ctx.root)?;
            let boot_res = ensure_boot_and_framework_aot(
                Some(ctx.aot_root),
                ctx.root,
                ctx.host,
                Duration::from_secs(300),
            )?;
            if boot_res.boot_compiled || boot_res.framework_compiled {
                compiled_or_extracted = true;
            }
            if let Ok(wp_res) = ensure_warm_pool_aot(
                Some(ctx.aot_root),
                ctx.root,
                ctx.host,
                Duration::from_secs(300),
            ) && wp_res.compiled
            {
                compiled_or_extracted = true;
            }
            if compiled_or_extracted {
                (ctx.on_invalidate_apps)();
            }
            if !ctx.stop_flag.load(Ordering::Acquire) {
                (ctx.on_publish)();
            }

            if (ctx.prewarm_memory || ctx.aot_enabled) && !ctx.stop_flag.load(Ordering::Acquire) {
                ctx.warm_pool.ensure_standby_async(Duration::ZERO);
            }

            if let Ok(reg) = PackageRegistry::open(ctx.registry_dir) {
                let apps = {
                    let mut cache = ctx.label_cache.lock().unwrap_or_else(|e| e.into_inner());
                    list_installed_apps(
                        ctx.registry_dir,
                        ctx.aot_root,
                        ctx.root,
                        ctx.host,
                        &[],
                        &mut cache,
                        ctx.env,
                    )
                };
                let target_arch = if native_abi(None) == Some(Abi::X86_64) {
                    "x86_64"
                } else {
                    "aarch64"
                };

                for app in apps {
                    if ctx.stop_flag.load(Ordering::Acquire) {
                        break;
                    }
                    let Ok(apk) = reg.launch_apk_with_env(&app.package, &app.apk_sha256, &nix_env)
                    else {
                        continue;
                    };
                    let Ok(report) = inspect_apk_path_with_env(&apk, true, &nix_env) else {
                        continue;
                    };
                    let Ok(manifest) =
                        normalize_manifest_flags_with_env(&apk, &report.manifest, &nix_env)
                    else {
                        continue;
                    };

                    if !report.native_abis.is_empty()
                        && let Some(first_launcher) = manifest.launcher_activities.first()
                        && let Some(target) = first_launcher.target.as_deref()
                        && let Ok(proc_name) = activity_process_name(&manifest, target)
                    {
                        let mut hasher = Sha256Hasher::new();
                        hasher.update(proc_name.as_bytes());
                        let proc_hash = format_lower_hex(&hasher.finalize());
                        let work = ctx
                            .root
                            .join("build")
                            .join("runs")
                            .join(&app.apk_sha256)
                            .join("processes")
                            .join(&proc_hash);
                        let app_lib = work.join("app_lib");
                        let stamp = work.join(".app_lib.stamp");
                        let expected = format!("{}:{target_arch}", app.apk_sha256);
                        let already_staged = app_lib.is_dir()
                            && stamp.is_file()
                            && std::fs::read_to_string(&stamp)
                                .ok()
                                .is_some_and(|s| s.trim() == expected)
                            && std::fs::read_dir(&app_lib)
                                .ok()
                                .is_some_and(|mut it| it.next().is_some());
                        if !already_staged && std::fs::create_dir_all(&work).is_ok() {
                            if app_lib.exists() {
                                let _ = std::fs::remove_dir_all(&app_lib);
                            }
                            if extract_native(&apk, &app_lib, target_arch, None).is_ok() {
                                let _ = std::fs::write(&stamp, format!("{expected}\n"));
                                compiled_or_extracted = true;
                            }
                        }
                    }

                    if let Ok(sha) = Sha256::parse(&app.apk_sha256)
                        && !app_aot_ready(&sha, Some(ctx.aot_root), ctx.root, ctx.host, None)
                        && ensure_app_aot(
                            &apk,
                            &sha,
                            Some(ctx.aot_root),
                            ctx.root,
                            ctx.host,
                            "speed-profile",
                            Duration::from_secs(300),
                        )
                        .is_ok()
                    {
                        compiled_or_extracted = true;
                        let _ = write_desktop_entry(
                            &app.package,
                            &app.label,
                            Some(&app.version),
                            true,
                            ctx.env,
                        );
                    }
                }
            }
        }

        if ctx.prewarm_memory && compiled_or_extracted && !ctx.stop_flag.load(Ordering::Acquire) {
            let files = collect_warm_files(
                Some(ctx.aot_root),
                ctx.root,
                ctx.host,
                default_warm_max_bytes(),
            );
            ctx.warmer.warm(&files);
        }

        if (ctx.prewarm_memory || ctx.aot_enabled) && !ctx.stop_flag.load(Ordering::Acquire) {
            ctx.warm_pool.ensure_standby_async(Duration::ZERO);
        }

        Ok(compiled_or_extracted)
    })();

    match result {
        Ok(compiled_or_extracted) => {
            if compiled_or_extracted {
                (ctx.on_invalidate_apps)();
            }
            if !ctx.stop_flag.load(Ordering::Acquire) {
                (ctx.on_state)(shiraz_wire::daemon_ipc::DaemonState::Ready, String::new());
                (ctx.on_publish)();
            }
        }
        Err(err) => {
            if !ctx.stop_flag.load(Ordering::Acquire) {
                // Keep daemon usable in JIT mode even if AOT failed.
                (ctx.on_state)(shiraz_wire::daemon_ipc::DaemonState::Ready, err.to_string());
                (ctx.on_publish)();
            }
        }
    }
}

fn format_lower_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn trigger_optimize_async(
    coordinator: Arc<OptimizationCoordinator>,
    should_stop: Arc<dyn Fn() -> bool + Send + Sync>,
    run_once: Arc<dyn Fn() + Send + Sync>,
) {
    let mut task_guard = coordinator
        .active_task
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if !coordinator.request_pass() {
        return;
    }
    let coord = Arc::clone(&coordinator);
    let jh = tokio::task::spawn_blocking(move || {
        loop {
            if should_stop() {
                coord.clear_running();
                break;
            }
            run_once();
            if should_stop() || !coord.finish_or_requeue() {
                if should_stop() {
                    coord.clear_running();
                }
                break;
            }
        }
    });
    *task_guard = Some(jh);
}

#[cfg(test)]
mod tests {
    use super::OptimizationCoordinator;

    #[test]
    fn idle_passes_coalesce_and_wait_for_all_guests() {
        let coordinator = OptimizationCoordinator::new();
        assert!(!coordinator.take_idle_pass(|| panic!("unnecessary guest lookup")));
        coordinator.request_idle_pass();
        coordinator.request_idle_pass();
        assert!(!coordinator.take_idle_pass(|| false));
        assert!(coordinator.take_idle_pass(|| true));
        assert!(!coordinator.take_idle_pass(|| true));
    }
}
