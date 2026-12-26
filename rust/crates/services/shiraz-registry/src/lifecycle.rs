// SPDX-License-Identifier: GPL-3.0-only
//! Package retirement, authenticated package lookup, host listing, and enrolled `package_metadata`.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use shiraz_apk::{Manifest, application_metadata};
use shiraz_platform::paths::{current_env, xdg_data_home};
use shiraz_types::is_valid_java_name;

use crate::descriptors::{reconcile_authenticator_owners_tx, reconcile_sync_adapter_owners_tx};
use crate::error::{RegistryError, Result};
use crate::schema::{
    MAX_BROKER_REPLY_BYTES, MAX_STREAM_METADATA_BYTES, PackageRegistry, authenticate_caller_tx,
    fetch_package_by_name, is_lower_sha256_hex, parse_package_row,
};
use crate::uid::{retire_uid_tx, validate_app_uid, validate_query_uid};

const MAX_STANDARD_METADATA_KEYS: usize = 4096;
const MAX_STREAM_METADATA_KEYS: usize = 65_536;

/// Key selector for `PackageRegistry::lookup_package`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LookupKey<'a> {
    All,
    Uid(i64),
    Package(&'a str),
}

/// Public package identity pair returned by `lookup_package`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookupEntry {
    pub package: String,
    pub uid: u32,
}

/// Host-only package summary returned by `list_packages_host`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostPackageSummary {
    pub package: String,
    pub uid: u32,
    pub version: i64,
    pub apk_sha256: String,
    pub signers: String,
    pub manifest: Value,
}

fn default_data_apps_root(registry_root: &Path) -> PathBuf {
    if let Some(root) = std::env::var_os("SHIRAZ_DATA_ROOT").filter(|v| !v.is_empty()) {
        return PathBuf::from(root).join("data").join("apps");
    }
    let env = current_env();
    xdg_data_home(&env)
        .unwrap_or_else(|_| registry_root.to_path_buf())
        .join("shiraz")
        .join("data")
        .join("apps")
}

fn python_bool_str(b: bool) -> String {
    if b { "True" } else { "False" }.to_owned()
}

fn normalize_str_field(obj: &mut Map<String, Value>, key: &str) {
    let Some(val) = obj.get_mut(key) else {
        return;
    };
    match val {
        Value::Bool(b) => *val = Value::String(python_bool_str(*b)),
        Value::Number(n) => *val = Value::String(n.to_string()),
        _ => {}
    }
}

fn normalize_str_fields(obj: &mut Map<String, Value>, keys: &[&str]) {
    for &key in keys {
        normalize_str_field(obj, key);
    }
}

fn normalize_falsy_or_str_field(obj: &mut Map<String, Value>, key: &str) {
    let Some(val) = obj.get_mut(key) else {
        return;
    };
    match val {
        Value::Bool(false) => *val = Value::Null,
        Value::Bool(true) => *val = Value::String("True".to_owned()),
        Value::Number(n) => {
            let is_zero = n.as_i64() == Some(0)
                || n.as_u64() == Some(0)
                || n.as_f64().is_some_and(|f| f == 0.0);
            *val = if is_zero {
                Value::Null
            } else {
                Value::String(n.to_string())
            };
        }
        _ => {}
    }
}

fn ensure_array(obj: &mut Map<String, Value>, key: &str) {
    if !obj.contains_key(key) {
        obj.insert(key.to_owned(), Value::Array(Vec::new()));
    }
}

fn normalize_metadata_list(obj: &mut Map<String, Value>, key: &str) {
    ensure_array(obj, key);
    let Some(items) = obj.get_mut(key).and_then(Value::as_array_mut) else {
        return;
    };
    for item in items {
        let Some(map) = item.as_object_mut() else {
            continue;
        };
        normalize_str_fields(map, &["name", "kind"]);
        if let Some(val) = map.get_mut("value") {
            match val {
                Value::Bool(b) => *val = Value::String(python_bool_str(*b)),
                Value::Number(n) if n.as_i64().is_none() => *val = Value::String(n.to_string()),
                _ => {}
            }
        }
    }
}

fn normalize_filters(obj: &mut Map<String, Value>) {
    ensure_array(obj, "filters");
    let Some(items) = obj.get_mut("filters").and_then(Value::as_array_mut) else {
        return;
    };
    for item in items {
        let Some(map) = item.as_object_mut() else {
            continue;
        };
        if !map.contains_key("priority") {
            map.insert("priority".to_owned(), Value::String("0".to_owned()));
        } else {
            normalize_str_field(map, "priority");
        }
        for list_key in ["action", "category", "scheme", "mime"] {
            ensure_array(map, list_key);
        }
        if !map.contains_key("unsupported_data") {
            map.insert("unsupported_data".to_owned(), Value::Bool(false));
        }
    }
}

fn normalize_manifest_for_metadata(manifest: &mut Value) {
    let Some(root) = manifest.as_object_mut() else {
        return;
    };
    normalize_str_fields(
        root,
        &[
            "shared_user_id",
            "version_name",
            "package",
            "application_class",
            "application_label",
            "application_enabled",
            "application_debuggable",
            "application_has_code",
            "application_uses_cleartext_traffic",
            "application_network_security_config",
        ],
    );
    for key in [
        "version_code",
        "version_code_major",
        "min_sdk",
        "target_sdk",
    ] {
        normalize_falsy_or_str_field(root, key);
    }
    for key in [
        "features",
        "feature_groups",
        "configurations",
        "instrumentation",
        "application_metadata",
        "activity_aliases",
        "launcher_activities",
        "services",
        "receivers",
        "providers",
        "activities",
        "defined_permissions",
        "permissions",
    ] {
        ensure_array(root, key);
    }

    if let Some(app_info) = root
        .get_mut("application_info")
        .and_then(Value::as_object_mut)
    {
        normalize_str_fields(
            app_info,
            &[
                "backupAgent",
                "manageSpaceActivity",
                "appComponentFactory",
                "permission",
                "processName",
                "taskAffinity",
                "compileSdkVersionCodename",
            ],
        );
    }

    normalize_metadata_list(root, "application_metadata");

    if let Some(items) = root.get_mut("features").and_then(Value::as_array_mut) {
        for item in items {
            if let Some(map) = item.as_object_mut() {
                normalize_str_field(map, "name");
            }
        }
    }
    if let Some(groups) = root.get_mut("feature_groups").and_then(Value::as_array_mut) {
        for group in groups {
            if let Some(items) = group.as_array_mut() {
                for item in items {
                    if let Some(map) = item.as_object_mut() {
                        normalize_str_field(map, "name");
                    }
                }
            }
        }
    }
    if let Some(items) = root
        .get_mut("launcher_activities")
        .and_then(Value::as_array_mut)
    {
        for item in items {
            if let Some(map) = item.as_object_mut() {
                normalize_str_fields(map, &["name", "target"]);
            }
        }
    }
    if let Some(items) = root
        .get_mut("defined_permissions")
        .and_then(Value::as_array_mut)
    {
        for item in items {
            if let Some(map) = item.as_object_mut() {
                normalize_str_field(map, "name");
            }
        }
    }
    if let Some(items) = root.get_mut("activities").and_then(Value::as_array_mut) {
        for item in items {
            if let Some(map) = item.as_object_mut() {
                normalize_str_fields(
                    map,
                    &[
                        "name",
                        "label",
                        "enabled",
                        "exported",
                        "directBootAware",
                        "process",
                        "permission",
                        "parentActivityName",
                    ],
                );
                normalize_filters(map);
                normalize_metadata_list(map, "metadata");
            }
        }
    }
    if let Some(items) = root
        .get_mut("activity_aliases")
        .and_then(Value::as_array_mut)
    {
        for item in items {
            if let Some(map) = item.as_object_mut() {
                normalize_str_fields(
                    map,
                    &["name", "target", "enabled", "exported", "permission"],
                );
                normalize_filters(map);
            }
        }
    }
    if let Some(items) = root.get_mut("services").and_then(Value::as_array_mut) {
        for item in items {
            if let Some(map) = item.as_object_mut() {
                normalize_str_fields(
                    map,
                    &[
                        "name",
                        "enabled",
                        "process",
                        "isolated",
                        "exported",
                        "permission",
                        "directBootAware",
                        "stopWithTask",
                        "externalService",
                        "singleUser",
                        "useAppZygote",
                        "allowSharedIsolatedProcess",
                    ],
                );
                normalize_filters(map);
                normalize_metadata_list(map, "metadata");
            }
        }
    }
    if let Some(items) = root.get_mut("receivers").and_then(Value::as_array_mut) {
        for item in items {
            if let Some(map) = item.as_object_mut() {
                normalize_str_fields(
                    map,
                    &[
                        "enabled",
                        "exported",
                        "permission",
                        "directBootAware",
                        "name",
                        "process",
                    ],
                );
                normalize_filters(map);
                normalize_metadata_list(map, "metadata");
            }
        }
    }
    if let Some(items) = root.get_mut("providers").and_then(Value::as_array_mut) {
        for item in items {
            if let Some(map) = item.as_object_mut() {
                normalize_str_fields(
                    map,
                    &[
                        "name",
                        "authorities",
                        "enabled",
                        "permission",
                        "readPermission",
                        "writePermission",
                        "exported",
                        "grantUriPermissions",
                        "multiprocess",
                        "initOrder",
                        "process",
                    ],
                );
                normalize_filters(map);
                normalize_metadata_list(map, "metadata");
            }
        }
    }
    if let Some(items) = root
        .get_mut("instrumentation")
        .and_then(Value::as_array_mut)
    {
        for item in items {
            if let Some(map) = item.as_object_mut() {
                normalize_str_fields(
                    map,
                    &[
                        "targetProcesses",
                        "handleProfiling",
                        "functionalTest",
                        "label",
                        "name",
                        "targetPackage",
                    ],
                );
                normalize_metadata_list(map, "metadata");
            }
        }
    }
}

impl PackageRegistry {
    /// Revokes an enrolled generation, permanently reserves its UID, removes owned permissions
    /// and persisted jobs, and reconciles authenticator/sync-adapter owners while retaining APKs.
    pub fn retire(&self, package: &str, expected_sha256: &str, expected_uid: i64) -> Result<bool> {
        self.retire_generation(package, expected_sha256, expected_uid)
    }

    /// Serialize desktop cleanup with enrollment. Do not remove the icon for
    /// a different generation installed while the user was reading the prompt.
    pub fn retire_when_idle(
        &self,
        package: &str,
        expected_sha256: &str,
        expected_uid: i64,
        after_retire: impl FnOnce(),
    ) -> Result<bool> {
        let _lock = self.generation_lock(package, true)?;
        let retired = self.retire_generation(package, expected_sha256, expected_uid)?;
        if retired {
            after_retire();
        }
        Ok(retired)
    }

    fn retire_generation(
        &self,
        package: &str,
        expected_sha256: &str,
        expected_uid: i64,
    ) -> Result<bool> {
        if !is_valid_java_name(package) {
            return Err(RegistryError::Format("Invalid package identity".to_owned()));
        }
        if !is_lower_sha256_hex(expected_sha256) {
            return Err(RegistryError::Format(
                "Invalid expected APK digest".to_owned(),
            ));
        }
        let expected_uid_u32 = validate_app_uid(expected_uid)?;

        self.with_immediate_tx(|tx| {
            let row: Option<(i64, String)> = tx
                .query_row(
                    "SELECT uid, sha256 FROM packages WHERE package=?",
                    [package],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((uid, sha256)) = row else {
                return Ok(false);
            };
            if sha256 != expected_sha256 || uid != i64::from(expected_uid_u32) {
                return Err(RegistryError::Format(
                    "Registered package changed since retirement was prepared".to_owned(),
                ));
            }
            retire_uid_tx(tx, uid)?;
            tx.execute("DELETE FROM permissions WHERE owner=?", [package])?;
            tx.execute("DELETE FROM packages WHERE package=?", [package])?;
            tx.execute("DELETE FROM persisted_jobs WHERE owner_uid=?", [uid])?;
            reconcile_authenticator_owners_tx(tx)?;
            reconcile_sync_adapter_owners_tx(tx)?;
            Ok(true)
        })
    }

    /// Authenticated installed package lookup (`package_registry.py:440`).
    pub fn lookup_package(
        &self,
        caller_uid: i64,
        caller_sha256: &str,
        key: LookupKey<'_>,
    ) -> Result<Vec<LookupEntry>> {
        match key {
            LookupKey::All => {}
            LookupKey::Uid(uid) => {
                validate_query_uid(uid, "Invalid package UID")?;
            }
            LookupKey::Package(pkg) => {
                if !is_valid_java_name(pkg) {
                    return Err(RegistryError::InvalidArgument(
                        "Invalid package name".to_owned(),
                    ));
                }
            }
        }

        self.with_tx(|tx| {
            authenticate_caller_tx(tx, caller_uid, caller_sha256)?;
            let mut result = Vec::new();
            match key {
                LookupKey::All => {
                    let mut stmt =
                        tx.prepare("SELECT package, uid FROM packages ORDER BY package")?;
                    let mut rows = stmt.query([])?;
                    while let Some(row) = rows.next()? {
                        result.push(LookupEntry {
                            package: row.get(0)?,
                            uid: row.get::<_, i64>(1)? as u32,
                        });
                    }
                }
                LookupKey::Uid(uid) => {
                    let mut stmt = tx.prepare("SELECT package, uid FROM packages WHERE uid=?")?;
                    let mut rows = stmt.query([uid])?;
                    while let Some(row) = rows.next()? {
                        result.push(LookupEntry {
                            package: row.get(0)?,
                            uid: row.get::<_, i64>(1)? as u32,
                        });
                    }
                }
                LookupKey::Package(pkg) => {
                    let mut stmt =
                        tx.prepare("SELECT package, uid FROM packages WHERE package=?")?;
                    let mut rows = stmt.query([pkg])?;
                    while let Some(row) = rows.next()? {
                        result.push(LookupEntry {
                            package: row.get(0)?,
                            uid: row.get::<_, i64>(1)? as u32,
                        });
                    }
                }
            }
            let reply_len = serde_json::to_vec(&json!({"ok": true, "packages": &result}))?.len();
            if reply_len > MAX_BROKER_REPLY_BYTES {
                return Err(RegistryError::Format(
                    "Package enumeration exceeds reply size limit".to_owned(),
                ));
            }
            Ok(result)
        })
    }

    /// Host-side unfiltered enumeration of enrolled packages ordered by package name.
    pub fn list_packages_host(&self) -> Result<Vec<HostPackageSummary>> {
        self.with_tx(|tx| {
            let mut stmt = tx.prepare(
                "SELECT package, uid, version, sha256, signers, manifest FROM packages ORDER BY package",
            )?;
            let mut rows = stmt.query([])?;
            let mut out = Vec::new();
            while let Some(raw_row) = rows.next()? {
                let row = parse_package_row(raw_row)?;
                out.push(HostPackageSummary {
                    package: row.package,
                    uid: row.uid as u32,
                    version: row.version,
                    apk_sha256: row.sha256,
                    signers: row.signers,
                    manifest: row.manifest,
                });
            }
            Ok(out)
        })
    }

    /// Authenticated enrolled manifest metadata facts using the default host data root.
    pub fn package_metadata(
        &self,
        caller_uid: i64,
        caller_sha256: &str,
        package: &str,
        stream: bool,
    ) -> Result<Option<BTreeMap<String, String>>> {
        let data_apps = default_data_apps_root(self.root());
        self.package_metadata_with_data_root(caller_uid, caller_sha256, package, &data_apps, stream)
    }

    /// Authenticated enrolled manifest metadata facts with an explicit `data/apps` parent dir.
    pub fn package_metadata_with_data_root(
        &self,
        caller_uid: i64,
        caller_sha256: &str,
        package: &str,
        data_apps_root: &Path,
        stream: bool,
    ) -> Result<Option<BTreeMap<String, String>>> {
        if !is_valid_java_name(package) {
            return Err(RegistryError::InvalidArgument(
                "Invalid package name".to_owned(),
            ));
        }

        self.with_tx(|tx| {
            authenticate_caller_tx(tx, caller_uid, caller_sha256)?;
            let Some(mut target) = fetch_package_by_name(tx, package)? else {
                return Ok(None);
            };
            normalize_manifest_for_metadata(&mut target.manifest);
            let manifest: Manifest = serde_json::from_value(target.manifest)?;
            let source_path = self.objects_dir().join(format!("{}.apk", target.sha256));
            let resolved_source = std::fs::canonicalize(&source_path).unwrap_or(source_path);
            let data_dir = data_apps_root.join(package);

            let raw_facts = application_metadata(
                &manifest,
                &resolved_source.to_string_lossy(),
                &data_dir.to_string_lossy(),
            )?;
            let mut facts: BTreeMap<String, String> = raw_facts
                .into_iter()
                .filter_map(|(k, v)| v.map(|s| (k, s)))
                .collect();
            facts.insert("uid".to_owned(), target.uid.to_string());
            facts.insert("sha256".to_owned(), target.sha256);

            if stream {
                let bytes = serde_json::to_vec(&facts)?.len();
                if facts.len() > MAX_STREAM_METADATA_KEYS || bytes > MAX_STREAM_METADATA_BYTES {
                    return Err(RegistryError::Format(
                        "Registered package metadata exceeds aggregate limit".to_owned(),
                    ));
                }
                return Ok(Some(facts));
            }
            let frame_bytes = serde_json::to_vec(&json!({"ok": true, "metadata": &facts}))?.len();
            if facts.len() > MAX_STANDARD_METADATA_KEYS || frame_bytes > MAX_BROKER_REPLY_BYTES {
                return Err(RegistryError::Format(
                    "Registered package metadata exceeds broker frame limit".to_owned(),
                ));
            }
            Ok(Some(facts))
        })
    }
}
