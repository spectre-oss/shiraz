// SPDX-License-Identifier: GPL-3.0-only
//! Persistent AOT cache locking and `dex2oat` compilation orchestration.

use std::collections::BTreeMap;
use std::fs::DirBuilder;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;
use shiraz_platform::lock::{AdvisoryLock, LockMode, atomic_symlink, atomic_write_file};
use shiraz_types::Sha256;

use crate::dex2oat::{
    Dex2OatRunner, SystemDex2OatRunner, build_app_invocation, build_boot_invocation,
    build_framework_invocation, build_warm_pool_invocation, dex2oat_env, physical_boot_classpath,
};
use crate::error::{AotError, Result};
use crate::fingerprint::{
    AppFingerprint, WarmPoolFingerprint, art_isa, build_boot_fingerprint, expected_boot_files,
    python_json_sha256, sha256_file_cached, staged_framework_fingerprint, verify_elf,
};
use crate::readiness::{read_json_value, resolve_cache_root};

pub use crate::readiness::{
    app_aot_ready, app_aot_ready_for_isa, boot_image_ready, boot_image_ready_for_isa,
    framework_aot_ready, framework_aot_ready_for_isa, warm_pool_aot_ready,
    warm_pool_aot_ready_for_isa,
};
pub use crate::warm_files::{
    WarmCollectConfig, collect_warm_files, collect_warm_files_with_config, default_warm_max_bytes,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootFrameworkResult {
    pub aot_dir: PathBuf,
    pub isa: String,
    pub boot_ready: bool,
    pub framework_ready: bool,
    pub boot_compiled: bool,
    pub framework_compiled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarmPoolAotResult {
    pub compiled: bool,
    pub ready: bool,
    pub odex: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppAotResult {
    pub apk_sha256: String,
    pub compiled: bool,
    pub ready: bool,
    pub compiler_filter: Option<String>,
    pub odex: PathBuf,
}

/// Creates `cache_root` (0o700 if absent) and acquires exclusive `.aot.lock`.
pub fn acquire_aot_lock(cache_root: &Path) -> Result<AdvisoryLock> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(cache_root)
        .map_err(|err| AotError::io(cache_root, err))?;
    Ok(AdvisoryLock::acquire(
        &cache_root.join(".aot.lock"),
        LockMode::Exclusive,
        true,
    )?)
}

fn write_json_atomic(path: &Path, value: &Value) -> Result<()> {
    let mut text = serde_json::to_string_pretty(value).map_err(|err| AotError::json(path, err))?;
    text.push('\n');
    atomic_write_file(path, text.as_bytes(), 0o644, false)?;
    Ok(())
}

/// Ensures shared ART boot image and `shiraz-framework.odex` are compiled and ready.
pub fn ensure_boot_and_framework_aot(
    cache_root: Option<&Path>,
    root: &Path,
    host: &Path,
    timeout: Duration,
) -> Result<BootFrameworkResult> {
    let runner = SystemDex2OatRunner;
    ensure_boot_and_framework_aot_with_runner(cache_root, root, host, timeout, &runner, None)
}

pub fn ensure_boot_and_framework_aot_with_runner<R: Dex2OatRunner>(
    cache_root: Option<&Path>,
    root: &Path,
    host: &Path,
    timeout: Duration,
    runner: &R,
    base_env: Option<&BTreeMap<String, String>>,
) -> Result<BootFrameworkResult> {
    let isa = art_isa()?;
    let cache = resolve_cache_root(cache_root)?;
    let compiler = host.join("bin").join("dex2oat");
    if !compiler.is_file() {
        return Err(AotError::MissingArtifact {
            kind: "dex2oat binary",
            path: compiler,
        });
    }
    let fw_jar = root.join("build").join("shiraz-framework.jar");
    if !fw_jar.is_file() {
        return Err(AotError::MissingArtifact {
            kind: "shiraz-framework.jar",
            path: fw_jar,
        });
    }

    let physical = physical_boot_classpath(host);
    let _lock = acquire_aot_lock(&cache)?;
    let boot_dir = cache.join("boot");
    let images = boot_dir.join(isa);
    let stage = cache.join("stage");
    let oat_dir = stage.join("oat").join(isa);
    let work = cache.join("work");
    let mut boot_compiled = false;
    let mut framework_compiled = false;

    if !boot_image_ready_for_isa(&cache, host, isa) {
        if images.exists() {
            std::fs::remove_dir_all(&images).map_err(|err| AotError::io(&images, err))?;
        }
        std::fs::create_dir_all(&images).map_err(|err| AotError::io(&images, err))?;
        let env = dex2oat_env(&work, host, root, &physical, base_env)?;
        let inv = build_boot_invocation(host, &images, isa, env);
        let log_path = work.join("boot.log");
        let code = run_stage("boot", runner, &inv, &log_path, timeout)?;
        if code != Some(0) {
            return Err(AotError::Dex2OatFailed {
                stage: "boot",
                exit_code: code,
                log_path,
            });
        }
        for path in expected_boot_files(&boot_dir, isa) {
            let meta = std::fs::metadata(&path).map_err(|_| AotError::MissingArtifact {
                kind: "boot image AOT artifact",
                path: path.clone(),
            })?;
            if !meta.is_file() || meta.len() == 0 {
                return Err(AotError::MissingArtifact {
                    kind: "boot image AOT artifact",
                    path,
                });
            }
        }
        let boot_fp = build_boot_fingerprint(host, isa)?;
        write_json_atomic(&boot_dir.join("fingerprint.json"), &boot_fp.to_value())?;
        boot_compiled = true;
    }

    if !framework_aot_ready_for_isa(&cache, root, host, isa) {
        std::fs::create_dir_all(&oat_dir).map_err(|err| AotError::io(&oat_dir, err))?;
        std::fs::create_dir_all(&stage).map_err(|err| AotError::io(&stage, err))?;
        let fw_link = stage.join("shiraz-framework.jar");
        atomic_symlink(&fw_link, &fw_jar)?;
        let framework_name = crate::fingerprint::framework_name(&stage);
        let input = stage.join(&framework_name);
        let odex_path = oat_dir.join(&framework_name).with_extension("odex");
        let env = dex2oat_env(&work, host, root, &physical, base_env)?;
        let inv = build_framework_invocation(host, &boot_dir, &stage, &input, &odex_path, isa, env);
        let log_path = work.join("framework.log");
        let code = run_stage("framework", runner, &inv, &log_path, timeout)?;
        if code != Some(0) {
            return Err(AotError::Dex2OatFailed {
                stage: "framework",
                exit_code: code,
                log_path,
            });
        }
        if !verify_elf(&odex_path) {
            return Err(AotError::InvalidElf(odex_path));
        }
        let boot_fp = build_boot_fingerprint(host, isa)?;
        let fw_fp = staged_framework_fingerprint(root, &boot_fp, &stage)?;
        write_json_atomic(&stage.join("framework.fingerprint.json"), &fw_fp)?;
        framework_compiled = true;
    }

    Ok(BootFrameworkResult {
        aot_dir: cache,
        isa: isa.to_owned(),
        boot_ready: true,
        framework_ready: true,
        boot_compiled,
        framework_compiled,
    })
}

/// Compiles `shiraz-warm-pool.jar` so standby ART never invokes `dex2oat` on startup.
pub fn ensure_warm_pool_aot(
    cache_root: Option<&Path>,
    root: &Path,
    host: &Path,
    timeout: Duration,
) -> Result<WarmPoolAotResult> {
    let runner = SystemDex2OatRunner;
    ensure_warm_pool_aot_with_runner(cache_root, root, host, timeout, &runner, None)
}

pub fn ensure_warm_pool_aot_with_runner<R: Dex2OatRunner>(
    cache_root: Option<&Path>,
    root: &Path,
    host: &Path,
    timeout: Duration,
    runner: &R,
    base_env: Option<&BTreeMap<String, String>>,
) -> Result<WarmPoolAotResult> {
    let wp_jar = root.join("build").join("shiraz-warm-pool.jar");
    if !wp_jar.is_file() {
        return Ok(WarmPoolAotResult {
            compiled: false,
            ready: false,
            odex: None,
        });
    }
    let isa = art_isa()?;
    let cache = resolve_cache_root(cache_root)?;
    ensure_boot_and_framework_aot_with_runner(Some(&cache), root, host, timeout, runner, base_env)?;

    let odex_path = cache
        .join("stage")
        .join("oat")
        .join(isa)
        .join("shiraz-warm-pool.odex");
    if warm_pool_aot_ready_for_isa(&cache, root, host, isa) {
        return Ok(WarmPoolAotResult {
            compiled: false,
            ready: true,
            odex: Some(odex_path),
        });
    }

    let physical = physical_boot_classpath(host);
    let _lock = acquire_aot_lock(&cache)?;
    if warm_pool_aot_ready_for_isa(&cache, root, host, isa) {
        return Ok(WarmPoolAotResult {
            compiled: false,
            ready: true,
            odex: Some(odex_path),
        });
    }

    let boot_dir = cache.join("boot");
    let stage = cache.join("stage");
    let oat_dir = stage.join("oat").join(isa);
    std::fs::create_dir_all(&oat_dir).map_err(|err| AotError::io(&oat_dir, err))?;
    let work = cache.join("work");
    let wp_link = stage.join("shiraz-warm-pool.jar");
    atomic_symlink(&wp_link, &wp_jar)?;
    let env = dex2oat_env(&work, host, root, &physical, base_env)?;
    let inv = build_warm_pool_invocation(host, &boot_dir, &stage, &wp_link, &odex_path, isa, env);
    let log_path = work.join("warm-pool.log");
    let code = run_stage("warm-pool", runner, &inv, &log_path, timeout)?;
    if code != Some(0) || !verify_elf(&odex_path) {
        let _ = std::fs::remove_file(&odex_path);
        let _ = std::fs::remove_file(oat_dir.join("shiraz-warm-pool.vdex"));
        return Err(AotError::Dex2OatFailed {
            stage: "warm-pool",
            exit_code: code,
            log_path,
        });
    }

    let fw_fp = read_json_value(&stage.join("framework.fingerprint.json"))?;
    let fw_hash = python_json_sha256(&fw_fp);
    let wp_fp = WarmPoolFingerprint {
        version: 1,
        warm_pool_sha256: sha256_file_cached(&wp_jar)?,
        framework_hash: fw_hash,
    };
    write_json_atomic(&stage.join("warm-pool.fingerprint.json"), &wp_fp.to_value())?;
    Ok(WarmPoolAotResult {
        compiled: true,
        ready: true,
        odex: Some(odex_path),
    })
}

/// Compiles an APK's DEX classes against the shared boot image and framework.
pub fn ensure_app_aot(
    apk_path: &Path,
    apk_sha256: &Sha256,
    cache_root: Option<&Path>,
    root: &Path,
    host: &Path,
    compiler_filter: &str,
    timeout: Duration,
) -> Result<AppAotResult> {
    let runner = SystemDex2OatRunner;
    ensure_app_aot_with_runner(
        apk_path,
        apk_sha256,
        cache_root,
        root,
        host,
        compiler_filter,
        timeout,
        &runner,
        None,
        true,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn ensure_app_aot_with_runner<R: Dex2OatRunner>(
    apk_path: &Path,
    apk_sha256: &Sha256,
    cache_root: Option<&Path>,
    root: &Path,
    host: &Path,
    compiler_filter: &str,
    timeout: Duration,
    runner: &R,
    base_env: Option<&BTreeMap<String, String>>,
    ensure_boot_fw: bool,
) -> Result<AppAotResult> {
    let isa = art_isa()?;
    let cache = resolve_cache_root(cache_root)?;
    if ensure_boot_fw {
        ensure_boot_and_framework_aot_with_runner(
            Some(&cache),
            root,
            host,
            timeout,
            runner,
            base_env,
        )?;
    }

    let sha = apk_sha256.as_str();
    let odex_path = cache
        .join("stage")
        .join("oat")
        .join(isa)
        .join(format!("{sha}.odex"));
    let fw_override = if ensure_boot_fw { None } else { Some(true) };
    if app_aot_ready_for_isa(apk_sha256, &cache, root, host, isa, fw_override) {
        return Ok(AppAotResult {
            apk_sha256: sha.to_owned(),
            compiled: false,
            ready: true,
            compiler_filter: None,
            odex: odex_path,
        });
    }

    let effective_filter = if compiler_filter == "speed-profile" {
        "speed"
    } else {
        compiler_filter
    };
    let physical = physical_boot_classpath(host);
    let _lock = acquire_aot_lock(&cache)?;
    if app_aot_ready_for_isa(apk_sha256, &cache, root, host, isa, fw_override) {
        return Ok(AppAotResult {
            apk_sha256: sha.to_owned(),
            compiled: false,
            ready: true,
            compiler_filter: None,
            odex: odex_path,
        });
    }

    let boot_dir = cache.join("boot");
    let stage = cache.join("stage");
    let oat_dir = stage.join("oat").join(isa);
    std::fs::create_dir_all(&oat_dir).map_err(|err| AotError::io(&oat_dir, err))?;
    let work = cache.join("work");
    let apk_link = stage.join(format!("{sha}.apk"));
    atomic_symlink(&apk_link, apk_path)?;
    let env = dex2oat_env(&work, host, root, &physical, base_env)?;
    let last_log = work.join(format!("app-{}.log", &sha[..12]));

    let mut filters = vec![effective_filter];
    if effective_filter != "quicken" {
        filters.push("quicken");
    }

    let mut used_filter: Option<&str> = None;
    let mut last_code: Option<i32> = None;
    let mut last_err: Option<AotError> = None;
    for (idx, &flt) in filters.iter().enumerate() {
        let inv = build_app_invocation(
            host,
            &boot_dir,
            &stage,
            &apk_link,
            &odex_path,
            isa,
            flt,
            env.clone(),
        );
        match run_stage("app", runner, &inv, &last_log, timeout) {
            Ok(code) => {
                last_code = code;
                if code == Some(0) && verify_elf(&odex_path) {
                    used_filter = Some(flt);
                    break;
                }
                let _ = std::fs::remove_file(&odex_path);
                let _ = std::fs::remove_file(oat_dir.join(format!("{sha}.vdex")));
            }
            Err(err @ AotError::Dex2OatTimedOut { .. }) => {
                let _ = std::fs::remove_file(&odex_path);
                let _ = std::fs::remove_file(oat_dir.join(format!("{sha}.vdex")));
                if idx + 1 < filters.len() {
                    last_err = Some(err);
                    continue;
                }
                return Err(err);
            }
            Err(err) => {
                let _ = std::fs::remove_file(&odex_path);
                let _ = std::fs::remove_file(oat_dir.join(format!("{sha}.vdex")));
                return Err(err);
            }
        }
    }

    let Some(used_filter) = used_filter else {
        let _ = std::fs::remove_file(&odex_path);
        let _ = std::fs::remove_file(oat_dir.join(format!("{sha}.vdex")));
        if let Some(err) = last_err
            && last_code.is_none()
        {
            return Err(err);
        }
        return Err(AotError::Dex2OatFailed {
            stage: "app",
            exit_code: last_code,
            log_path: last_log,
        });
    };

    let fw_fp = read_json_value(&stage.join("framework.fingerprint.json"))?;
    let fw_hash = python_json_sha256(&fw_fp);
    let app_fp = AppFingerprint {
        version: 1,
        apk_sha256: sha.to_owned(),
        framework_hash: fw_hash,
        compiler_filter: used_filter.to_owned(),
    };
    write_json_atomic(
        &stage.join(format!("{sha}.fingerprint.json")),
        &app_fp.to_value(),
    )?;

    Ok(AppAotResult {
        apk_sha256: sha.to_owned(),
        compiled: true,
        ready: true,
        compiler_filter: Some(used_filter.to_owned()),
        odex: odex_path,
    })
}

fn run_stage<R: Dex2OatRunner>(
    stage: &'static str,
    runner: &R,
    inv: &crate::dex2oat::Dex2OatInvocation,
    log_path: &Path,
    timeout: Duration,
) -> Result<Option<i32>> {
    match runner.run(inv, log_path, timeout) {
        Ok(code) => Ok(code),
        Err(AotError::Dex2OatTimedOut {
            timeout_secs,
            log_path,
            ..
        }) => Err(AotError::Dex2OatTimedOut {
            stage,
            timeout_secs,
            log_path,
        }),
        Err(other) => Err(other),
    }
}
