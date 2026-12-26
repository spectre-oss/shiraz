// SPDX-License-Identifier: GPL-3.0-only
//! Stat-cached AOT readiness predicates (`boot`, `framework`, `warm-pool`, `<sha256>.odex`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde_json::Value;
use shiraz_types::Sha256;

use crate::error::{AotError, Result};
use crate::fingerprint::{
    BOOT_JARS, aot_cache_root, art_isa, build_boot_fingerprint, expected_boot_files,
    python_json_sha256, sdk_overlay_name, sha256_file_cached, staged_framework_fingerprint,
    stat_sig, verify_elf,
};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PathMetaSig {
    ino: u64,
    len: u64,
    mtime_ns: i128,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PathState {
    target: Option<PathMetaSig>,
    link: Option<PathMetaSig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct LinkState {
    target: Option<PathMetaSig>,
    link: Option<PathMetaSig>,
    canonical: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct BootKey {
    cache: PathBuf,
    host: PathBuf,
    isa: String,
    marker: PathState,
    compiler: PathState,
    boot_jars: Vec<PathState>,
    boot_files: Vec<PathState>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct FrameworkKey {
    boot: BootKey,
    root: PathBuf,
    marker: PathState,
    odex: PathState,
    vdex: PathState,
    fw_jar: LinkState,
    fw_link: LinkState,
    sdk: PathState,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct WarmPoolKey {
    framework: FrameworkKey,
    marker: PathState,
    fw_marker: PathState,
    odex: PathState,
    vdex: PathState,
    wp_jar: LinkState,
    wp_link: LinkState,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct AppKey {
    cache: PathBuf,
    isa: String,
    apk_sha256: String,
    marker: PathState,
    fw_marker: PathState,
    odex: PathState,
    vdex: PathState,
    apk_link: LinkState,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum ReadyCacheKey {
    Boot(Box<BootKey>),
    Framework(Box<FrameworkKey>),
    WarmPool(Box<WarmPoolKey>),
    App(Box<AppKey>),
}

static READY_CACHE: OnceLock<Mutex<HashMap<ReadyCacheKey, bool>>> = OnceLock::new();

fn meta_to_sig(meta: &std::fs::Metadata) -> PathMetaSig {
    #[cfg(unix)]
    let (ino, mtime_ns) = {
        use std::os::unix::fs::MetadataExt;
        (
            meta.ino(),
            i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec()),
        )
    };
    #[cfg(not(unix))]
    let (ino, mtime_ns) = (
        0,
        meta.modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as i128)
            .unwrap_or(0),
    );
    PathMetaSig {
        ino,
        len: meta.len(),
        mtime_ns,
    }
}

fn path_state(path: &Path) -> PathState {
    PathState {
        target: std::fs::metadata(path).ok().map(|m| meta_to_sig(&m)),
        link: std::fs::symlink_metadata(path)
            .ok()
            .map(|m| meta_to_sig(&m)),
    }
}

fn link_state(path: &Path) -> LinkState {
    LinkState {
        target: std::fs::metadata(path).ok().map(|m| meta_to_sig(&m)),
        link: std::fs::symlink_metadata(path)
            .ok()
            .map(|m| meta_to_sig(&m)),
        canonical: std::fs::canonicalize(path).ok(),
    }
}

fn ready_cache_get(key: &ReadyCacheKey) -> Option<bool> {
    READY_CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(key)
        .copied()
}

fn ready_cache_set(key: ReadyCacheKey, val: bool) -> bool {
    READY_CACHE
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, val);
    val
}

fn compute_boot_key(cache: &Path, host: &Path, isa: &str) -> Option<BootKey> {
    let boot_dir = cache.join("boot");
    let marker = path_state(&boot_dir.join("fingerprint.json"));
    marker.target.as_ref()?;
    let compiler = path_state(&host.join("bin").join("dex2oat"));
    let boot_jars = BOOT_JARS
        .iter()
        .map(|name| path_state(&host.join("framework").join(name)))
        .collect();
    let boot_files = expected_boot_files(&boot_dir, isa)
        .into_iter()
        .map(|p| path_state(&p))
        .collect();
    Some(BootKey {
        cache: cache.to_path_buf(),
        host: host.to_path_buf(),
        isa: isa.to_owned(),
        marker,
        compiler,
        boot_jars,
        boot_files,
    })
}

fn compute_framework_key(
    cache: &Path,
    root: &Path,
    host: &Path,
    isa: &str,
) -> Option<FrameworkKey> {
    let boot = compute_boot_key(cache, host, isa)?;
    let stage = cache.join("stage");
    let marker = path_state(&stage.join("framework.fingerprint.json"));
    let output = stage
        .join("oat")
        .join(isa)
        .join(crate::fingerprint::framework_name(&stage));
    let odex = path_state(&output.with_extension("odex"));
    let vdex = path_state(&output.with_extension("vdex"));
    let fw_jar = link_state(&root.join("build").join("shiraz-framework.jar"));
    if marker.target.is_none()
        || odex.target.is_none()
        || vdex.target.is_none()
        || fw_jar.target.is_none()
    {
        return None;
    }
    let fw_link = link_state(&stage.join("shiraz-framework.jar"));
    Some(FrameworkKey {
        boot,
        root: root.to_path_buf(),
        marker,
        odex,
        vdex,
        fw_jar,
        fw_link,
        sdk: path_state(&stage.join(sdk_overlay_name())),
    })
}

fn compute_warm_pool_key(cache: &Path, root: &Path, host: &Path, isa: &str) -> Option<WarmPoolKey> {
    let framework = compute_framework_key(cache, root, host, isa)?;
    let stage = cache.join("stage");
    let marker = path_state(&stage.join("warm-pool.fingerprint.json"));
    let fw_marker = path_state(&stage.join("framework.fingerprint.json"));
    let odex = path_state(&stage.join("oat").join(isa).join("shiraz-warm-pool.odex"));
    let vdex = path_state(&stage.join("oat").join(isa).join("shiraz-warm-pool.vdex"));
    let wp_jar = link_state(&root.join("build").join("shiraz-warm-pool.jar"));
    if marker.target.is_none()
        || fw_marker.target.is_none()
        || odex.target.is_none()
        || vdex.target.is_none()
        || wp_jar.target.is_none()
    {
        return None;
    }
    let wp_link = link_state(&stage.join("shiraz-warm-pool.jar"));
    Some(WarmPoolKey {
        framework,
        marker,
        fw_marker,
        odex,
        vdex,
        wp_jar,
        wp_link,
    })
}

fn compute_app_key(sha: &str, cache: &Path, isa: &str) -> Option<AppKey> {
    let stage = cache.join("stage");
    let marker = path_state(&stage.join(format!("{sha}.fingerprint.json")));
    let fw_marker = path_state(&stage.join("framework.fingerprint.json"));
    let odex = path_state(&stage.join("oat").join(isa).join(format!("{sha}.odex")));
    let vdex = path_state(&stage.join("oat").join(isa).join(format!("{sha}.vdex")));
    if marker.target.is_none()
        || fw_marker.target.is_none()
        || odex.target.is_none()
        || vdex.target.is_none()
    {
        return None;
    }
    let apk_link = link_state(&stage.join(format!("{sha}.apk")));
    Some(AppKey {
        cache: cache.to_path_buf(),
        isa: isa.to_owned(),
        apk_sha256: sha.to_owned(),
        marker,
        fw_marker,
        odex,
        vdex,
        apk_link,
    })
}

pub(crate) fn read_json_value(path: &Path) -> Result<Value> {
    let text = std::fs::read_to_string(path).map_err(|err| AotError::io(path, err))?;
    serde_json::from_str(&text).map_err(|err| AotError::json(path, err))
}

pub(crate) fn resolve_cache_root(cache_root: Option<&Path>) -> Result<PathBuf> {
    match cache_root {
        Some(p) => Ok(p.to_path_buf()),
        None => aot_cache_root(None),
    }
}

/// Checks whether the ART boot image for the current host ISA is valid and up to date.
pub fn boot_image_ready(cache_root: Option<&Path>, host: &Path) -> bool {
    let Ok(isa) = art_isa() else {
        return false;
    };
    let Ok(cache) = resolve_cache_root(cache_root) else {
        return false;
    };
    boot_image_ready_for_isa(&cache, host, isa)
}

fn evaluate_boot_ready(cache: &Path, host: &Path, isa: &str) -> Option<bool> {
    let boot_dir = cache.join("boot");
    let marker = boot_dir.join("fingerprint.json");
    let stored = read_json_value(&marker).ok()?;
    let expected = build_boot_fingerprint(host, isa).ok()?;
    if stored != expected.to_value() {
        return Some(false);
    }
    for path in expected_boot_files(&boot_dir, isa) {
        let Ok(meta) = std::fs::metadata(&path) else {
            return Some(false);
        };
        if !meta.is_file() || meta.len() == 0 {
            return Some(false);
        }
        if path.extension().and_then(|e| e.to_str()) == Some("oat") && !verify_elf(&path) {
            return Some(false);
        }
    }
    Some(true)
}

pub fn boot_image_ready_for_isa(cache: &Path, host: &Path, isa: &str) -> bool {
    for _ in 0..2 {
        let Some(pre_key) = compute_boot_key(cache, host, isa) else {
            return false;
        };
        let cache_key = ReadyCacheKey::Boot(Box::new(pre_key.clone()));
        if let Some(cached) = ready_cache_get(&cache_key) {
            return cached;
        }
        let Some(val) = evaluate_boot_ready(cache, host, isa) else {
            return false;
        };
        if compute_boot_key(cache, host, isa).as_ref() == Some(&pre_key) {
            return ready_cache_set(cache_key, val);
        }
    }
    false
}

/// Checks whether `shiraz-framework.odex` for the current host ISA is valid and up to date.
pub fn framework_aot_ready(cache_root: Option<&Path>, root: &Path, host: &Path) -> bool {
    let Ok(isa) = art_isa() else {
        return false;
    };
    let Ok(cache) = resolve_cache_root(cache_root) else {
        return false;
    };
    framework_aot_ready_for_isa(&cache, root, host, isa)
}

fn evaluate_framework_ready(cache: &Path, root: &Path, host: &Path, isa: &str) -> Option<bool> {
    let stage = cache.join("stage");
    let marker = stage.join("framework.fingerprint.json");
    let output = stage
        .join("oat")
        .join(isa)
        .join(crate::fingerprint::framework_name(&stage));
    let odex = output.with_extension("odex");
    let vdex = output.with_extension("vdex");
    let fw_jar = root.join("build").join("shiraz-framework.jar");

    let boot_fp = build_boot_fingerprint(host, isa).ok()?;
    let stored = read_json_value(&marker).ok()?;
    let expected = staged_framework_fingerprint(root, &boot_fp, &stage).ok()?;
    if stored != expected {
        return Some(false);
    }

    let fw_link = stage.join("shiraz-framework.jar");
    let ok = fw_link.exists()
        && std::fs::canonicalize(&fw_link).ok() == std::fs::canonicalize(&fw_jar).ok()
        && verify_elf(&odex)
        && stat_sig(&vdex).is_some_and(|s| s.0 > 0);
    Some(ok)
}

pub fn framework_aot_ready_for_isa(cache: &Path, root: &Path, host: &Path, isa: &str) -> bool {
    if !boot_image_ready_for_isa(cache, host, isa) {
        return false;
    }
    for _ in 0..2 {
        let Some(pre_key) = compute_framework_key(cache, root, host, isa) else {
            return false;
        };
        let cache_key = ReadyCacheKey::Framework(Box::new(pre_key.clone()));
        if let Some(cached) = ready_cache_get(&cache_key) {
            return cached;
        }
        let Some(val) = evaluate_framework_ready(cache, root, host, isa) else {
            return false;
        };
        if compute_framework_key(cache, root, host, isa).as_ref() == Some(&pre_key) {
            return ready_cache_set(cache_key, val);
        }
    }
    false
}

/// Checks whether `shiraz-warm-pool.odex` for the current host ISA is valid and up to date.
pub fn warm_pool_aot_ready(cache_root: Option<&Path>, root: &Path, host: &Path) -> bool {
    let Ok(isa) = art_isa() else {
        return false;
    };
    let Ok(cache) = resolve_cache_root(cache_root) else {
        return false;
    };
    warm_pool_aot_ready_for_isa(&cache, root, host, isa)
}

fn evaluate_warm_pool_ready(cache: &Path, root: &Path, isa: &str) -> Option<bool> {
    let wp_jar = root.join("build").join("shiraz-warm-pool.jar");
    let stage = cache.join("stage");
    let marker = stage.join("warm-pool.fingerprint.json");
    let fw_marker = stage.join("framework.fingerprint.json");
    let odex = stage.join("oat").join(isa).join("shiraz-warm-pool.odex");
    let vdex = stage.join("oat").join(isa).join("shiraz-warm-pool.vdex");

    let fw_fp = read_json_value(&fw_marker).ok()?;
    let expected_fw_hash = python_json_sha256(&fw_fp);
    let stored = read_json_value(&marker).ok()?;
    let wp_sha = sha256_file_cached(&wp_jar).ok()?;
    if stored.get("warm_pool_sha256").and_then(Value::as_str) != Some(wp_sha.as_str())
        || stored.get("framework_hash").and_then(Value::as_str) != Some(expected_fw_hash.as_str())
    {
        return Some(false);
    }

    let wp_link = stage.join("shiraz-warm-pool.jar");
    let ok = wp_link.exists()
        && std::fs::canonicalize(&wp_link).ok() == std::fs::canonicalize(&wp_jar).ok()
        && verify_elf(&odex)
        && stat_sig(&vdex).is_some_and(|s| s.0 > 0);
    Some(ok)
}

pub fn warm_pool_aot_ready_for_isa(cache: &Path, root: &Path, host: &Path, isa: &str) -> bool {
    let wp_jar = root.join("build").join("shiraz-warm-pool.jar");
    if stat_sig(&wp_jar).is_none() {
        return false;
    }
    if !framework_aot_ready_for_isa(cache, root, host, isa) {
        return false;
    }
    for _ in 0..2 {
        let Some(pre_key) = compute_warm_pool_key(cache, root, host, isa) else {
            return false;
        };
        let cache_key = ReadyCacheKey::WarmPool(Box::new(pre_key.clone()));
        if let Some(cached) = ready_cache_get(&cache_key) {
            return cached;
        }
        let Some(val) = evaluate_warm_pool_ready(cache, root, isa) else {
            return false;
        };
        if compute_warm_pool_key(cache, root, host, isa).as_ref() == Some(&pre_key) {
            return ready_cache_set(cache_key, val);
        }
    }
    false
}

/// Checks whether `<apk_sha256>.odex` for the current host ISA is valid and up to date.
pub fn app_aot_ready(
    apk_sha256: &Sha256,
    cache_root: Option<&Path>,
    root: &Path,
    host: &Path,
    framework_ready: Option<bool>,
) -> bool {
    let Ok(isa) = art_isa() else {
        return false;
    };
    let Ok(cache) = resolve_cache_root(cache_root) else {
        return false;
    };
    app_aot_ready_for_isa(apk_sha256, &cache, root, host, isa, framework_ready)
}

fn evaluate_app_ready(sha: &str, cache: &Path, isa: &str) -> Option<bool> {
    let stage = cache.join("stage");
    let marker = stage.join(format!("{sha}.fingerprint.json"));
    let fw_marker = stage.join("framework.fingerprint.json");
    let odex = stage.join("oat").join(isa).join(format!("{sha}.odex"));
    let vdex = stage.join("oat").join(isa).join(format!("{sha}.vdex"));

    let fw_fp = read_json_value(&fw_marker).ok()?;
    let stored = read_json_value(&marker).ok()?;
    let expected_fw_hash = python_json_sha256(&fw_fp);
    if stored.get("apk_sha256").and_then(Value::as_str) != Some(sha)
        || stored.get("framework_hash").and_then(Value::as_str) != Some(expected_fw_hash.as_str())
    {
        return Some(false);
    }

    let apk_link = stage.join(format!("{sha}.apk"));
    let ok = apk_link.exists() && verify_elf(&odex) && stat_sig(&vdex).is_some_and(|s| s.0 > 0);
    Some(ok)
}

pub fn app_aot_ready_for_isa(
    apk_sha256: &Sha256,
    cache: &Path,
    root: &Path,
    host: &Path,
    isa: &str,
    framework_ready: Option<bool>,
) -> bool {
    let fw_ok = match framework_ready {
        Some(v) => v,
        None => framework_aot_ready_for_isa(cache, root, host, isa),
    };
    if !fw_ok {
        return false;
    }
    let sha = apk_sha256.as_str();
    for _ in 0..2 {
        let Some(pre_key) = compute_app_key(sha, cache, isa) else {
            return false;
        };
        let cache_key = ReadyCacheKey::App(Box::new(pre_key.clone()));
        if let Some(cached) = ready_cache_get(&cache_key) {
            return cached;
        }
        let Some(val) = evaluate_app_ready(sha, cache, isa) else {
            return false;
        };
        if compute_app_key(sha, cache, isa).as_ref() == Some(&pre_key) {
            return ready_cache_set(cache_key, val);
        }
    }
    false
}
