// SPDX-License-Identifier: GPL-3.0-only
//! Installed app listing, disk label cache, and APK install/uninstall helpers (`spectre_daemon.py`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use shiraz_aot::{app_aot_ready, ensure_app_aot, framework_aot_ready};
use shiraz_apk::{inspect_apk_path_with_env, resolve_label};
use shiraz_desktop::{
    ensure_mime_apk_handler, extract_launcher_icon_png, remove_desktop_entry, write_desktop_entry,
};
use shiraz_platform::lock::{atomic_write_file, ensure_private_dir};
use shiraz_platform::paths::{xdg_cache_home, xdg_data_home};
use shiraz_registry::{ApkSignerVerifier, EnrollOptions, PackageRegistry, SignerVerifier};
use shiraz_types::Sha256;
use shiraz_wire::daemon_ipc::{InstalledAppSummary, InstalledReceipt, UninstalledReceipt};

use crate::status::{DaemonRuntimeError, Result};

/// Persistent disk-backed label cache (`$XDG_CACHE_HOME/shiraz/labels.json`).
#[derive(Debug, Default)]
pub struct LabelCache {
    entries: HashMap<(String, String), String>,
    loaded_paths: HashSet<PathBuf>,
}

impl LabelCache {
    pub fn cache_path(env: &BTreeMap<String, String>) -> Result<PathBuf> {
        Ok(xdg_cache_home(env)?.join("shiraz").join("labels.json"))
    }

    pub fn load_disk(&mut self, env: &BTreeMap<String, String>) {
        let Ok(path) = Self::cache_path(env) else {
            return;
        };
        if !self.loaded_paths.insert(path.clone()) {
            return;
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            return;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            return;
        }
        let Ok(raw) = std::fs::read_to_string(&path) else {
            return;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            return;
        };
        let Some(obj) = val.as_object() else {
            return;
        };
        for (entry_key, label_val) in obj {
            if let Some((pkg, sha)) = entry_key.split_once(':')
                && let Some(label) = label_val.as_str()
            {
                self.entries
                    .entry((pkg.to_owned(), sha.to_owned()))
                    .or_insert_with(|| label.to_owned());
            }
        }
    }

    pub fn get(&self, package: &str, sha256: &str) -> Option<&str> {
        self.entries
            .get(&(package.to_owned(), sha256.to_owned()))
            .map(String::as_str)
    }

    pub fn insert(&mut self, package: String, sha256: String, label: String) {
        self.entries.insert((package, sha256), label);
    }

    pub fn save_disk(&self, env: &BTreeMap<String, String>) {
        let Ok(path) = Self::cache_path(env) else {
            return;
        };
        if let Some(parent) = path.parent()
            && ensure_private_dir(parent).is_err()
        {
            return;
        }
        let mut sorted: BTreeMap<String, String> = BTreeMap::new();
        for ((pkg, sha), label) in &self.entries {
            sorted.insert(format!("{pkg}:{sha}"), label.clone());
        }
        let Ok(mut json_text) = serde_json::to_string(&sorted) else {
            return;
        };
        json_text.push('\n');
        let _ = atomic_write_file(&path, json_text.as_bytes(), 0o600, false);
    }
}

pub fn list_installed_apps(
    registry_dir: &Path,
    aot_root: &Path,
    root: &Path,
    host: &Path,
    running_packages: &[String],
    label_cache: &mut LabelCache,
    env: &BTreeMap<String, String>,
) -> Vec<InstalledAppSummary> {
    if !registry_dir.join("registry.sqlite").is_file() {
        return Vec::new();
    }
    label_cache.load_disk(env);
    let Ok(reg) = PackageRegistry::open(registry_dir) else {
        return Vec::new();
    };
    let Ok(rows) = reg.list_packages_host() else {
        return Vec::new();
    };
    let running_set: HashSet<&str> = running_packages.iter().map(String::as_str).collect();
    let fw_ready = framework_aot_ready(Some(aot_root), root, host);
    let mut cache_dirty = false;
    let mut out = Vec::new();

    for row in rows {
        let has_launchers = row
            .manifest
            .get("launcher_activities")
            .and_then(|v| v.as_array())
            .is_some_and(|arr| !arr.is_empty());
        if !has_launchers {
            continue;
        }
        let version_name = row
            .manifest
            .get("version_name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                row.manifest.get("version_code").and_then(|v| match v {
                    serde_json::Value::String(s) if !s.is_empty() => Some(s.clone()),
                    serde_json::Value::Number(n) => Some(n.to_string()),
                    _ => None,
                })
            })
            .unwrap_or_else(|| "Android".to_owned());

        let raw_label = row
            .manifest
            .get("application_label")
            .and_then(|v| v.as_str())
            .map(str::to_owned);
        let label = match raw_label {
            Some(l) if !l.is_empty() && !l.starts_with('@') => l,
            _ => {
                if let Some(cached) = label_cache.get(&row.package, &row.apk_sha256) {
                    cached.to_owned()
                } else {
                    let resolved = reg
                        .launch_apk(&row.package, &row.apk_sha256)
                        .ok()
                        .and_then(|apk| resolve_label(&apk).ok())
                        .filter(|s| !s.is_empty() && !s.starts_with('@'))
                        .unwrap_or_else(|| row.package.clone());
                    label_cache.insert(
                        row.package.clone(),
                        row.apk_sha256.clone(),
                        resolved.clone(),
                    );
                    cache_dirty = true;
                    resolved
                }
            }
        };

        let aot_compiled = Sha256::parse(&row.apk_sha256)
            .is_ok_and(|sha| app_aot_ready(&sha, Some(aot_root), root, host, Some(fw_ready)));

        out.push(InstalledAppSummary {
            package: row.package.clone(),
            label,
            desktop_id: format!("{}.Shiraz.desktop", row.package),
            version: version_name,
            apk_sha256: row.apk_sha256,
            aot_compiled,
            running: running_set.contains(row.package.as_str()),
        });
    }

    if cache_dirty {
        label_cache.save_disk(env);
    }
    out.sort_by(|a, b| {
        a.label
            .to_lowercase()
            .cmp(&b.label.to_lowercase())
            .then_with(|| a.package.cmp(&b.package))
    });
    out
}

pub fn strict_abi_from_env(env: &BTreeMap<String, String>) -> bool {
    env.get("SHIRAZ_STRICT_ABI")
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

#[allow(clippy::too_many_arguments)]
pub fn install_app(
    apk_path: &Path,
    registry_dir: &Path,
    aot_root: &Path,
    root: &Path,
    host: &Path,
    compile_aot: bool,
    env: &BTreeMap<String, String>,
) -> Result<InstalledReceipt> {
    install_app_with_verifier(
        apk_path,
        registry_dir,
        aot_root,
        root,
        host,
        compile_aot,
        env,
        &ApkSignerVerifier,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn install_app_with_verifier(
    apk_path: &Path,
    registry_dir: &Path,
    aot_root: &Path,
    root: &Path,
    host: &Path,
    compile_aot: bool,
    env: &BTreeMap<String, String>,
    verifier: &dyn SignerVerifier,
) -> Result<InstalledReceipt> {
    let apk = std::fs::canonicalize(apk_path).unwrap_or_else(|_| apk_path.to_path_buf());
    if !apk.is_file() {
        return Err(DaemonRuntimeError::Config(format!(
            "APK not found: {}",
            apk.display()
        )));
    }
    let reg = PackageRegistry::open(registry_dir)?;
    let strict_abi = strict_abi_from_env(env);
    let enrolled =
        reg.enroll_with_strict_abi(&apk, verifier, EnrollOptions::default(), strict_abi)?;
    publish_app(&reg, enrolled, aot_root, root, host, compile_aot, env)
}

pub(crate) fn publish_app(
    reg: &PackageRegistry,
    enrolled: shiraz_registry::EnrolledPackage,
    aot_root: &Path,
    root: &Path,
    host: &Path,
    compile_aot: bool,
    env: &BTreeMap<String, String>,
) -> Result<InstalledReceipt> {
    let enrolled_apk = reg.launch_apk_with_env(&enrolled.package, &enrolled.apk_sha256, env)?;
    let report = inspect_apk_path_with_env(&enrolled_apk, true, env)?;
    let manifest = &report.manifest;
    let version_name = manifest
        .version_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .or(manifest.version_code.as_deref().filter(|s| !s.is_empty()))
        .unwrap_or("Android")
        .to_owned();
    let label = resolve_label(&enrolled_apk)
        .ok()
        .or_else(|| manifest.application_label.clone())
        .filter(|s| !s.is_empty() && !s.starts_with('@'))
        .unwrap_or_else(|| enrolled.package.clone());

    let icon_dest = xdg_data_home(env)?
        .join("icons")
        .join("hicolor")
        .join("256x256")
        .join("apps")
        .join(format!("{}.Shiraz.png", enrolled.package));
    extract_launcher_icon_png(&enrolled_apk, &icon_dest, &label)?;

    let mut aot_compiled = false;
    let mut aot_error = None;
    if compile_aot {
        match Sha256::parse(&enrolled.apk_sha256) {
            Ok(_) if let Err(err) = shiraz_art::prepare_aot_sdk(aot_root, root) => {
                aot_error = Some(err.to_string());
            }
            Ok(sha) => {
                match ensure_app_aot(
                    &enrolled_apk,
                    &sha,
                    Some(aot_root),
                    root,
                    host,
                    "speed",
                    Duration::from_secs(300),
                ) {
                    Ok(_) => aot_compiled = true,
                    Err(err) => aot_error = Some(err.to_string()),
                }
            }
            Err(err) => aot_error = Some(err.to_string()),
        }
    }

    let desktop_path = write_desktop_entry(
        &enrolled.package,
        &label,
        Some(&version_name),
        aot_compiled,
        env,
    )?;
    ensure_mime_apk_handler(env)?;

    let desktop_id = desktop_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| format!("{}.Shiraz.desktop", enrolled.package));

    Ok(InstalledReceipt {
        package: enrolled.package,
        label,
        version: version_name,
        apk_sha256: enrolled.apk_sha256,
        uid: enrolled.uid,
        desktop_id,
        desktop_file: desktop_path.to_string_lossy().into_owned(),
        icon_file: icon_dest.to_string_lossy().into_owned(),
        aot_compiled,
        aot_error,
    })
}

pub fn uninstall_app(
    package: &str,
    registry_dir: &Path,
    env: &BTreeMap<String, String>,
    stop_running: Option<&dyn Fn(&str)>,
) -> Result<UninstalledReceipt> {
    if package.trim().is_empty() {
        return Err(DaemonRuntimeError::Config(
            "uninstall requires package".to_owned(),
        ));
    }
    if let Some(cb) = stop_running {
        cb(package);
    }

    let removed_paths = remove_desktop_entry(package, env)?;
    let removed: Vec<String> = removed_paths
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();

    let mut retired = false;
    let db_path = registry_dir.join("registry.sqlite");
    if std::fs::symlink_metadata(&db_path).is_ok() {
        let reg = PackageRegistry::open(registry_dir)?;
        match reg.identity(package) {
            Ok(ident) => {
                retired = reg.retire(package, &ident.sha256, i64::from(ident.uid))?;
            }
            Err(shiraz_registry::RegistryError::Permission(_)) => {
                retired = false;
            }
            Err(err) => return Err(err.into()),
        }
    }

    Ok(UninstalledReceipt {
        package: package.to_owned(),
        retired,
        removed,
    })
}
