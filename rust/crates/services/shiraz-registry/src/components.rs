// SPDX-License-Identifier: GPL-3.0-only
//! Activity, launcher, receiver, service, job, and content-provider authorization & resolution.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashSet};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use shiraz_types::is_valid_java_name;

use crate::error::{RegistryError, Result};
use crate::permissions::permission_denial_tx;
use crate::schema::{
    PackageRegistry, PackageRow, authenticate_caller_tx, fetch_package_by_name,
    fetch_package_by_uid, is_app_enabled, is_lower_sha256_hex, manifest_items, parse_manifest_bool,
    parse_package_row,
};
use crate::uid::{MAX_APP_UID, MIN_APP_UID};

const BIND_JOB_SERVICE_PERM: &str = "android.permission.BIND_JOB_SERVICE";

/// Bounded intent-filter query matching `service_filter.py`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntentFilterQuery {
    pub mime: Option<String>,
    pub scheme: Option<String>,
    pub has_data: bool,
    pub categories: Vec<String>,
}

impl IntentFilterQuery {
    pub fn validate(&self) -> Result<()> {
        for val in [&self.mime, &self.scheme].into_iter().flatten() {
            if val.chars().count() > 4096 {
                return Err(RegistryError::InvalidArgument(
                    "Invalid service intent data".to_owned(),
                ));
            }
        }
        if self.scheme.is_some() && !self.has_data {
            return Err(RegistryError::InvalidArgument(
                "Invalid service intent data presence".to_owned(),
            ));
        }
        if self.categories.len() > 128
            || self
                .categories
                .iter()
                .any(|c| c.is_empty() || c.chars().count() > 4096)
        {
            return Err(RegistryError::InvalidArgument(
                "Invalid service intent categories".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn matches(&self, rule: &Value) -> bool {
        let rule_cats: HashSet<&str> = manifest_items(rule, "category")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        if !self
            .categories
            .iter()
            .all(|cat| rule_cats.contains(cat.as_str()))
        {
            return false;
        }
        let types: Vec<&str> = manifest_items(rule, "mime")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let schemes: Vec<&str> = manifest_items(rule, "scheme")
            .iter()
            .filter_map(Value::as_str)
            .collect();

        if types.is_empty() && schemes.is_empty() {
            return self.mime.is_none() && !self.has_data;
        }
        if !schemes.is_empty() {
            let s = self.scheme.as_deref().unwrap_or("");
            if !schemes.contains(&s) {
                return false;
            }
        } else if !matches!(
            self.scheme.as_deref(),
            None | Some("") | Some("content") | Some("file")
        ) {
            return false;
        }
        if types.is_empty() {
            return self.mime.is_none();
        }
        let Some(mime) = self.mime.as_deref() else {
            return false;
        };
        for candidate in types {
            if candidate == mime || candidate == "*/*" || mime == "*/*" {
                return true;
            }
            if let (Some((major, minor)), Some((other_major, other_minor))) =
                (mime.split_once('/'), candidate.split_once('/'))
                && !major.is_empty()
                && major == other_major
                && (minor == "*" || other_minor == "*")
            {
                return true;
            }
        }
        false
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedActivity {
    pub package: String,
    pub uid: u32,
    pub apk_sha256: String,
    pub requested_component: String,
    pub component: String,
    pub process: String,
    pub launch_mode: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizedLauncher {
    pub package: String,
    pub uid: u32,
    pub apk_sha256: String,
    pub component: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizedReceiver {
    pub package: String,
    pub uid: u32,
    pub apk_sha256: String,
    pub receiver: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueriedReceiver {
    pub package: String,
    pub uid: u32,
    pub apk_sha256: String,
    pub component: String,
    pub process: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizedService {
    pub package: String,
    pub uid: u32,
    pub apk_sha256: String,
    pub service: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderAccess {
    Read,
    Write,
}

impl ProviderAccess {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedProvider {
    pub package: String,
    pub uid: u32,
    pub apk_sha256: String,
    pub authority: String,
    pub access: String,
    pub provider: Value,
}

fn parse_filter_priority(rule: &Value, invalid_msg: &str, range_msg: &str) -> Result<i32> {
    let raw = match rule.get("priority") {
        None => 0i64,
        Some(Value::String(s)) => match s.trim().parse::<i64>() {
            Ok(v) => v,
            Err(err)
                if matches!(
                    err.kind(),
                    std::num::IntErrorKind::PosOverflow | std::num::IntErrorKind::NegOverflow
                ) =>
            {
                return Err(RegistryError::Format(range_msg.to_owned()));
            }
            Err(_) => return Err(RegistryError::Format(invalid_msg.to_owned())),
        },
        Some(Value::Number(n)) => n
            .as_i64()
            .ok_or_else(|| RegistryError::Format(invalid_msg.to_owned()))?,
        Some(_) => return Err(RegistryError::Format(invalid_msg.to_owned())),
    };
    if !(i64::from(i32::MIN)..=i64::from(i32::MAX)).contains(&raw) {
        return Err(RegistryError::Format(range_msg.to_owned()));
    }
    Ok(raw as i32)
}

fn is_json_truthy(val: &Value) -> bool {
    match val {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i != 0
            } else if let Some(u) = n.as_u64() {
                u != 0
            } else {
                n.as_f64().is_none_or(|f| f != 0.0)
            }
        }
        Value::String(s) => !s.is_empty(),
        Value::Array(arr) => !arr.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

fn sdk_is_at_most_16(digits: &str) -> bool {
    let trimmed = digits.trim_start_matches('0');
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.len() > 2 {
        return false;
    }
    trimmed.parse::<u8>().is_ok_and(|n| n <= 16)
}

fn is_valid_provider_authority(authority: &str) -> bool {
    !authority.is_empty()
        && authority.len() <= 1024
        && authority
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn receiver_denial_tx(
    conn: &Connection,
    caller: &PackageRow,
    target: &PackageRow,
    receiver: &Value,
    recipient_permission: Option<&str>,
) -> Result<Option<&'static str>> {
    if caller.uid != target.uid {
        if !parse_manifest_bool(receiver.get("exported"), false)? {
            return Ok(Some("Receiver is not exported"));
        }
        if let Some(perm) = receiver.get("permission").and_then(Value::as_str)
            && !perm.is_empty()
            && let Some(denial) = permission_denial_tx(conn, Some(caller), perm)?
        {
            return Ok(Some(denial));
        }
    }
    match recipient_permission {
        Some(perm) if !perm.is_empty() => permission_denial_tx(conn, Some(target), perm),
        _ => Ok(None),
    }
}

/// Validates and authenticates a job caller inside an active transaction (`package_registry.py:1289`).
pub fn authenticate_job_caller_tx(
    conn: &Connection,
    caller_uid: i64,
    caller_sha256: &str,
) -> Result<PackageRow> {
    if !(MIN_APP_UID..=MAX_APP_UID).contains(&caller_uid) {
        return Err(RegistryError::InvalidArgument(
            "Invalid job caller UID".to_owned(),
        ));
    }
    if !is_lower_sha256_hex(caller_sha256) {
        return Err(RegistryError::InvalidArgument(
            "Invalid job caller generation".to_owned(),
        ));
    }
    let caller = fetch_package_by_uid(conn, caller_uid)?;
    let Some(caller) = caller else {
        return Err(RegistryError::Permission(
            "Job caller generation unavailable".to_owned(),
        ));
    };
    if caller.sha256 != caller_sha256 {
        return Err(RegistryError::Permission(
            "Job caller generation unavailable".to_owned(),
        ));
    }
    if !is_app_enabled(&caller.manifest)? {
        return Err(RegistryError::Permission("Job caller disabled".to_owned()));
    }
    Ok(caller)
}

/// Authorizes an own-package `JobService` inside an active transaction (`package_registry.py:1301`).
pub fn authorize_job_tx(
    conn: &Connection,
    caller: &PackageRow,
    component: &str,
    caller_sha256: &str,
) -> Result<AuthorizedService> {
    if !is_valid_java_name(component) {
        return Err(RegistryError::InvalidArgument(
            "Invalid job service component".to_owned(),
        ));
    }
    let result = authorize_service_tx(
        conn,
        Some(caller),
        Some(caller),
        component,
        Some(caller_sha256),
    )?;
    if parse_manifest_bool(result.service.get("isolated"), false)?
        || parse_manifest_bool(result.service.get("externalService"), false)?
    {
        return Err(RegistryError::Format(
            "Isolated/external service processes are unsupported".to_owned(),
        ));
    }
    if result.service.get("permission").and_then(Value::as_str) != Some(BIND_JOB_SERVICE_PERM) {
        return Err(RegistryError::Permission(
            "Job service requires BIND_JOB_SERVICE".to_owned(),
        ));
    }
    Ok(result)
}

pub(crate) fn authorize_service_tx(
    conn: &Connection,
    caller: Option<&PackageRow>,
    target: Option<&PackageRow>,
    component: &str,
    caller_sha256: Option<&str>,
) -> Result<AuthorizedService> {
    let Some(caller) = caller else {
        return Err(RegistryError::Permission(
            "Unknown caller package".to_owned(),
        ));
    };
    if let Some(expected_sha) = caller_sha256
        && caller.sha256 != expected_sha
    {
        return Err(RegistryError::Permission(
            "Caller package generation changed".to_owned(),
        ));
    }
    if !is_app_enabled(&caller.manifest)? {
        return Err(RegistryError::Permission(
            "Caller package disabled".to_owned(),
        ));
    }
    let Some(target) = target else {
        return Err(RegistryError::ServiceUnavailable(
            "Unknown target package".to_owned(),
        ));
    };
    if !is_app_enabled(&target.manifest)? {
        return Err(RegistryError::ServiceUnavailable(
            "Target package disabled".to_owned(),
        ));
    }
    let services: Vec<&Value> = manifest_items(&target.manifest, "services")
        .iter()
        .filter(|item| item.get("name").and_then(Value::as_str) == Some(component))
        .collect();
    if services.len() != 1 || !parse_manifest_bool(services[0].get("enabled"), true)? {
        return Err(RegistryError::ServiceUnavailable(
            "Service unavailable".to_owned(),
        ));
    }
    let service = services[0];
    let _ = parse_manifest_bool(service.get("isolated"), false)?;
    if parse_manifest_bool(service.get("externalService"), false)? {
        return Err(RegistryError::Format(
            "External service processes are unsupported".to_owned(),
        ));
    }
    if caller.uid != target.uid {
        if !parse_manifest_bool(service.get("exported"), false)? {
            return Err(RegistryError::Permission(
                "Service is not exported".to_owned(),
            ));
        }
        if let Some(perm) = service.get("permission").and_then(Value::as_str)
            && !perm.is_empty()
            && let Some(denial) = permission_denial_tx(conn, Some(caller), perm)?
        {
            return Err(RegistryError::Permission(denial.to_owned()));
        }
    }
    Ok(AuthorizedService {
        package: target.package.clone(),
        uid: target.uid as u32,
        apk_sha256: target.sha256.clone(),
        service: service.clone(),
    })
}

impl PackageRegistry {
    /// Authorizes an explicit activity or activity-alias target (`package_registry.py:1004`).
    pub fn resolve_activity(
        &self,
        caller_uid: i64,
        caller_sha256: &str,
        target_package: &str,
        component: &str,
    ) -> Result<ResolvedActivity> {
        if !is_valid_java_name(target_package) || !is_valid_java_name(component) {
            return Err(RegistryError::InvalidArgument(
                "Invalid activity target".to_owned(),
            ));
        }
        self.with_tx(|tx| {
            let caller = fetch_package_by_uid(tx, caller_uid)?;
            let target = fetch_package_by_name(tx, target_package)?;
            let (Some(caller), Some(target)) = (caller, target) else {
                return Err(RegistryError::Permission(
                    "Activity caller or target unavailable".to_owned(),
                ));
            };
            if caller.sha256 != caller_sha256 {
                return Err(RegistryError::Permission(
                    "Activity caller or target unavailable".to_owned(),
                ));
            }
            if !is_app_enabled(&caller.manifest)? || !is_app_enabled(&target.manifest)? {
                return Err(RegistryError::Permission("Package disabled".to_owned()));
            }
            let activities = manifest_items(&target.manifest, "activities");
            let aliases_all = manifest_items(&target.manifest, "activity_aliases");
            let direct: Vec<&Value> = activities
                .iter()
                .filter(|item| item.get("name").and_then(Value::as_str) == Some(component))
                .collect();
            let aliases: Vec<&Value> = aliases_all
                .iter()
                .filter(|item| item.get("name").and_then(Value::as_str) == Some(component))
                .collect();
            if direct.len() + aliases.len() != 1 {
                return Err(RegistryError::Permission("Activity unavailable".to_owned()));
            }
            let policy = if !direct.is_empty() {
                direct[0]
            } else {
                aliases[0]
            };
            if !parse_manifest_bool(policy.get("enabled"), true)? {
                return Err(RegistryError::Permission("Activity disabled".to_owned()));
            }
            let activity = if !aliases.is_empty() {
                let target_name = policy.get("target").and_then(Value::as_str);
                let resolved: Vec<&Value> = activities
                    .iter()
                    .filter(|item| item.get("name").and_then(Value::as_str) == target_name)
                    .collect();
                if resolved.len() != 1 {
                    return Err(RegistryError::Permission(
                        "Activity alias target unavailable".to_owned(),
                    ));
                }
                resolved[0]
            } else {
                direct[0]
            };
            if caller.uid != target.uid {
                if !parse_manifest_bool(policy.get("exported"), false)? {
                    return Err(RegistryError::Permission(
                        "Activity is not exported".to_owned(),
                    ));
                }
                if let Some(perm) = policy.get("permission").and_then(Value::as_str)
                    && !perm.is_empty()
                    && let Some(denial) = permission_denial_tx(tx, Some(&caller), perm)?
                {
                    return Err(RegistryError::Permission(denial.to_owned()));
                }
            }
            let comp_name = activity
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(component)
                .to_owned();
            let process = activity
                .get("process")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(&target.package)
                .to_owned();
            let launch_mode = activity
                .get("launch_mode")
                .and_then(Value::as_i64)
                .unwrap_or(0) as i32;
            Ok(ResolvedActivity {
                package: target.package,
                uid: target.uid as u32,
                apk_sha256: target.sha256,
                requested_component: component.to_owned(),
                component: comp_name,
                process,
                launch_mode,
            })
        })
    }

    /// Authorizes the default launcher activity or launcher alias (`package_registry.py:1061`).
    pub fn authorize_launcher(
        &self,
        caller_uid: i64,
        target_package: &str,
        caller_sha256: &str,
        target_sha256: &str,
    ) -> Result<AuthorizedLauncher> {
        self.with_tx(|tx| {
            let caller = fetch_package_by_uid(tx, caller_uid)?;
            let target = fetch_package_by_name(tx, target_package)?;
            let (Some(caller), Some(target)) = (caller, target) else {
                return Err(RegistryError::Permission(
                    "Unknown caller or target package".to_owned(),
                ));
            };
            if caller.sha256 != caller_sha256 || target.sha256 != target_sha256 {
                return Err(RegistryError::Permission(
                    "Launch package generation changed".to_owned(),
                ));
            }
            if !is_app_enabled(&caller.manifest)? || !is_app_enabled(&target.manifest)? {
                return Err(RegistryError::Permission("Package disabled".to_owned()));
            }
            let launchers = manifest_items(&target.manifest, "launcher_activities");
            let Some(launcher) = launchers.first() else {
                return Err(RegistryError::Permission(
                    "Package has no launcher".to_owned(),
                ));
            };
            let Some(launcher_target) = launcher
                .get("target")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                return Err(RegistryError::Permission(
                    "Package has no launcher".to_owned(),
                ));
            };
            let activities = manifest_items(&target.manifest, "activities");
            let matching_activities: Vec<&Value> = activities
                .iter()
                .filter(|item| item.get("name").and_then(Value::as_str) == Some(launcher_target))
                .collect();
            if matching_activities.len() != 1 {
                return Err(RegistryError::Permission(
                    "Launcher activity unavailable".to_owned(),
                ));
            }
            let launcher_name = launcher.get("name").and_then(Value::as_str);
            let policy = if launcher_name != Some(launcher_target) {
                let aliases: Vec<&Value> = manifest_items(&target.manifest, "activity_aliases")
                    .iter()
                    .filter(|item| {
                        item.get("name").and_then(Value::as_str) == launcher_name
                            && item.get("target").and_then(Value::as_str) == Some(launcher_target)
                    })
                    .collect();
                if aliases.len() != 1 {
                    return Err(RegistryError::Format(
                        "Launcher alias policy is unavailable".to_owned(),
                    ));
                }
                aliases[0]
            } else {
                matching_activities[0]
            };
            if !parse_manifest_bool(policy.get("enabled"), true)? {
                return Err(RegistryError::Permission(
                    "Launcher activity unavailable".to_owned(),
                ));
            }
            if caller.uid != target.uid {
                if !parse_manifest_bool(policy.get("exported"), false)? {
                    return Err(RegistryError::Permission(
                        "Launcher activity is not exported".to_owned(),
                    ));
                }
                if let Some(perm) = policy.get("permission").and_then(Value::as_str)
                    && !perm.is_empty()
                    && let Some(denial) = permission_denial_tx(tx, Some(&caller), perm)?
                {
                    return Err(RegistryError::Permission(denial.to_owned()));
                }
            }
            Ok(AuthorizedLauncher {
                package: target.package,
                uid: target.uid as u32,
                apk_sha256: target.sha256,
                component: launcher_target.to_owned(),
            })
        })
    }

    /// Authorizes an explicit broadcast receiver component (`package_registry.py:1122`).
    pub fn authorize_receiver(
        &self,
        caller_uid: i64,
        target_package: &str,
        component: &str,
        caller_sha256: &str,
        target_sha256: Option<&str>,
        recipient_permission: Option<&str>,
    ) -> Result<AuthorizedReceiver> {
        if let Some(perm) = recipient_permission
            && !is_valid_java_name(perm)
        {
            return Err(RegistryError::InvalidArgument(
                "Invalid receiver permission".to_owned(),
            ));
        }
        self.with_tx(|tx| {
            let Some(caller) = fetch_package_by_uid(tx, caller_uid)? else {
                return Err(RegistryError::Permission(
                    "Unknown caller package".to_owned(),
                ));
            };
            if caller.sha256 != caller_sha256 {
                return Err(RegistryError::Permission(
                    "Broadcast package generation changed".to_owned(),
                ));
            }
            if !is_app_enabled(&caller.manifest)? {
                return Err(RegistryError::Permission(
                    "Caller package disabled".to_owned(),
                ));
            }
            let target = match (fetch_package_by_name(tx, target_package)?, target_sha256) {
                (None, Some(_)) => {
                    return Err(RegistryError::Permission(
                        "Broadcast package generation changed".to_owned(),
                    ));
                }
                (None, None) => {
                    return Err(RegistryError::ReceiverFiltered(
                        "Target package unavailable".to_owned(),
                    ));
                }
                (Some(t), Some(expected)) if t.sha256 == expected => t,
                (Some(_), _) => {
                    return Err(RegistryError::Permission(
                        "Broadcast package generation changed".to_owned(),
                    ));
                }
            };
            if !is_app_enabled(&target.manifest)? {
                return Err(RegistryError::ReceiverFiltered(
                    "Target package disabled".to_owned(),
                ));
            }
            let receivers: Vec<&Value> = manifest_items(&target.manifest, "receivers")
                .iter()
                .filter(|item| item.get("name").and_then(Value::as_str) == Some(component))
                .collect();
            if receivers.len() > 1 {
                return Err(RegistryError::Format(
                    "Ambiguous receiver declaration".to_owned(),
                ));
            }
            if receivers.is_empty() || !parse_manifest_bool(receivers[0].get("enabled"), true)? {
                return Err(RegistryError::ReceiverFiltered(
                    "Receiver unavailable".to_owned(),
                ));
            }
            let receiver = receivers[0];
            if let Some(denial) =
                receiver_denial_tx(tx, &caller, &target, receiver, recipient_permission)?
            {
                return Err(RegistryError::ReceiverFiltered(denial.to_owned()));
            }
            Ok(AuthorizedReceiver {
                package: target.package,
                uid: target.uid as u32,
                apk_sha256: target.sha256,
                receiver: receiver.clone(),
            })
        })
    }

    /// Discovers eligible package-scoped manifest broadcast receivers (`package_registry.py:1192`).
    pub fn query_receivers(
        &self,
        caller_uid: i64,
        target_package: &str,
        action: &str,
        caller_sha256: &str,
        recipient_permission: Option<&str>,
        query: &IntentFilterQuery,
    ) -> Result<Vec<QueriedReceiver>> {
        if !is_valid_java_name(target_package) {
            return Err(RegistryError::InvalidArgument(
                "Invalid receiver package".to_owned(),
            ));
        }
        if action.is_empty() || action.chars().count() > 1024 {
            return Err(RegistryError::InvalidArgument(
                "Invalid receiver action".to_owned(),
            ));
        }
        if let Some(perm) = recipient_permission
            && !is_valid_java_name(perm)
        {
            return Err(RegistryError::InvalidArgument(
                "Invalid receiver permission".to_owned(),
            ));
        }
        query.validate()?;

        self.with_tx(|tx| {
            let caller = authenticate_caller_tx(tx, caller_uid, caller_sha256)?;
            let Some(target) = fetch_package_by_name(tx, target_package)? else {
                return Ok(Vec::new());
            };
            if !is_app_enabled(&target.manifest)? {
                return Ok(Vec::new());
            }
            let receivers = manifest_items(&target.manifest, "receivers");
            if receivers.len() > 256 {
                return Err(RegistryError::Format(
                    "Invalid receiver declaration count or duplicates".to_owned(),
                ));
            }
            let mut seen_names = HashSet::with_capacity(receivers.len());
            for item in receivers {
                let Some(name) = item.get("name").and_then(Value::as_str) else {
                    return Err(RegistryError::Format(
                        "Invalid receiver declaration count or duplicates".to_owned(),
                    ));
                };
                if !seen_names.insert(name) {
                    return Err(RegistryError::Format(
                        "Invalid receiver declaration count or duplicates".to_owned(),
                    ));
                }
            }

            let mut candidates: Vec<(i32, &Value)> = Vec::new();
            for receiver in receivers {
                if !parse_manifest_bool(receiver.get("enabled"), true)? {
                    continue;
                }
                if receiver_denial_tx(tx, &caller, &target, receiver, recipient_permission)?
                    .is_some()
                {
                    continue;
                }
                let mut max_prio: Option<i32> = None;
                for rule in manifest_items(receiver, "filters") {
                    let has_action = manifest_items(rule, "action")
                        .iter()
                        .any(|a| a.as_str() == Some(action));
                    if !has_action || !query.matches(rule) {
                        continue;
                    }
                    if rule
                        .get("unsupported_data")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                    {
                        return Err(RegistryError::Format(
                            "Receiver authority/path matching is unsupported".to_owned(),
                        ));
                    }
                    let val = parse_filter_priority(
                        rule,
                        "Invalid receiver filter priority",
                        "Receiver filter priority out of range",
                    )?;
                    max_prio = Some(max_prio.map_or(val, |cur| cur.max(val)));
                }
                if let Some(prio) = max_prio {
                    candidates.push((prio, receiver));
                }
            }
            candidates.sort_by(|(p1, r1), (p2, r2)| {
                let n1 = r1.get("name").and_then(Value::as_str).unwrap_or("");
                let n2 = r2.get("name").and_then(Value::as_str).unwrap_or("");
                p2.cmp(p1).then_with(|| n1.cmp(n2))
            });
            Ok(candidates
                .into_iter()
                .map(|(_, receiver)| {
                    let comp = receiver
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    let process = receiver
                        .get("process")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&target.package)
                        .to_owned();
                    QueriedReceiver {
                        package: target.package.clone(),
                        uid: target.uid as u32,
                        apk_sha256: target.sha256.clone(),
                        component: comp,
                        process,
                    }
                })
                .collect())
        })
    }

    /// Authorizes an explicit service component (`package_registry.py:1409`).
    pub fn authorize_service(
        &self,
        caller_uid: i64,
        target_package: &str,
        component: &str,
        caller_sha256: Option<&str>,
    ) -> Result<AuthorizedService> {
        self.with_tx(|tx| {
            let caller = fetch_package_by_uid(tx, caller_uid)?;
            let target = fetch_package_by_name(tx, target_package)?;
            authorize_service_tx(
                tx,
                caller.as_ref(),
                target.as_ref(),
                component,
                caller_sha256,
            )
        })
    }

    /// Resolves a package-scoped implicit service intent (`package_registry.py:1419`).
    pub fn resolve_service_action(
        &self,
        caller_uid: i64,
        target_package: &str,
        action: &str,
        caller_sha256: &str,
        query: &IntentFilterQuery,
    ) -> Result<AuthorizedService> {
        if !is_valid_java_name(target_package) {
            return Err(RegistryError::InvalidArgument(
                "Invalid service package".to_owned(),
            ));
        }
        if action.is_empty() || action.chars().count() > 1024 {
            return Err(RegistryError::InvalidArgument(
                "Invalid service action".to_owned(),
            ));
        }
        query.validate()?;

        self.with_tx(|tx| {
            let caller = authenticate_caller_tx(tx, caller_uid, caller_sha256)?;
            let Some(target) = fetch_package_by_name(tx, target_package)? else {
                return Err(RegistryError::ServiceUnavailable(
                    "Unknown target package".to_owned(),
                ));
            };
            if !is_app_enabled(&target.manifest)? {
                return Err(RegistryError::ServiceUnavailable(
                    "Target package disabled".to_owned(),
                ));
            }
            let mut candidates: BTreeMap<String, i32> = BTreeMap::new();
            for service in manifest_items(&target.manifest, "services") {
                if !parse_manifest_bool(service.get("enabled"), true)? {
                    continue;
                }
                for rule in manifest_items(service, "filters") {
                    let has_action = manifest_items(rule, "action")
                        .iter()
                        .any(|a| a.as_str() == Some(action));
                    if !has_action || !query.matches(rule) {
                        continue;
                    }
                    if rule
                        .get("unsupported_data")
                        .and_then(Value::as_bool)
                        .unwrap_or(false)
                    {
                        return Err(RegistryError::Format(
                            "Service authority/path matching is unsupported".to_owned(),
                        ));
                    }
                    let priority = parse_filter_priority(
                        rule,
                        "Invalid service filter priority",
                        "Service filter priority out of range",
                    )?;
                    let name = service
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    candidates
                        .entry(name)
                        .and_modify(|cur| *cur = (*cur).max(priority))
                        .or_insert(priority);
                }
            }
            let Some(&max_prio) = candidates.values().max() else {
                return Err(RegistryError::ServiceUnavailable(
                    "No matching service".to_owned(),
                ));
            };
            let best: Vec<String> = candidates
                .into_iter()
                .filter_map(|(name, prio)| (prio == max_prio).then_some(name))
                .collect();
            if best.len() != 1 {
                return Err(RegistryError::Format(
                    "Ambiguous service action resolution".to_owned(),
                ));
            }
            authorize_service_tx(
                tx,
                Some(&caller),
                Some(&target),
                &best[0],
                Some(caller_sha256),
            )
        })
    }

    /// Authorizes an own-package `JobService` (`package_registry.py:1272`).
    pub fn authorize_job(
        &self,
        caller_uid: i64,
        caller_sha256: &str,
        component: &str,
    ) -> Result<AuthorizedService> {
        if !is_valid_java_name(component) {
            return Err(RegistryError::InvalidArgument(
                "Invalid job service component".to_owned(),
            ));
        }
        self.with_tx(|tx| {
            let caller = authenticate_job_caller_tx(tx, caller_uid, caller_sha256)?;
            authorize_job_tx(tx, &caller, component, caller_sha256)
        })
    }

    /// Authorizes a whole-provider read/write authority lookup (`package_registry.py:1351`).
    pub fn resolve_provider(
        &self,
        caller_uid: i64,
        caller_sha256: &str,
        authority: &str,
        access: ProviderAccess,
    ) -> Result<ResolvedProvider> {
        if !is_valid_provider_authority(authority) {
            return Err(RegistryError::InvalidArgument(
                "Invalid provider authority".to_owned(),
            ));
        }
        self.with_tx(|tx| {
            let caller = authenticate_caller_tx(tx, caller_uid, caller_sha256)?;
            let mut stmt = tx
                .prepare("SELECT package, uid, version, sha256, signers, manifest FROM packages")?;
            let mut rows = stmt.query([])?;
            let mut matches: Vec<(PackageRow, Value)> = Vec::new();
            while let Some(raw_row) = rows.next()? {
                let row = parse_package_row(raw_row)?;
                if !is_app_enabled(&row.manifest)? {
                    continue;
                }
                for provider in manifest_items(&row.manifest, "providers") {
                    let authorities = provider
                        .get("authorities")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if authorities.split(';').any(|a| a == authority)
                        && parse_manifest_bool(provider.get("enabled"), true)?
                    {
                        matches.push((row.clone(), provider.clone()));
                    }
                }
            }
            if matches.len() != 1 {
                return Err(RegistryError::Permission(
                    "Provider authority unavailable or ambiguous".to_owned(),
                ));
            }
            let (target, provider) = matches.into_iter().next().ok_or_else(|| {
                RegistryError::Permission("Provider authority unavailable or ambiguous".to_owned())
            })?;
            if target.uid != caller.uid {
                if provider
                    .get("access_metadata_version")
                    .and_then(Value::as_i64)
                    != Some(1)
                {
                    return Err(RegistryError::Permission(
                        "Provider access metadata requires package re-enrollment".to_owned(),
                    ));
                }
                let sdk_val = target
                    .manifest
                    .get("target_sdk")
                    .filter(|v| is_json_truthy(v))
                    .or_else(|| target.manifest.get("min_sdk").filter(|v| is_json_truthy(v)));
                let default_exported = match sdk_val {
                    None => true,
                    Some(Value::String(s))
                        if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) =>
                    {
                        sdk_is_at_most_16(s)
                    }
                    Some(_) => {
                        return Err(RegistryError::Format(
                            "Unresolved provider target SDK".to_owned(),
                        ));
                    }
                };
                if !parse_manifest_bool(provider.get("exported"), default_exported)? {
                    return Err(RegistryError::Permission(
                        "Provider is not exported".to_owned(),
                    ));
                }
                if provider
                    .get("has_path_permissions")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    return Err(RegistryError::Permission(
                        "Path-scoped provider authorization requires URI-aware access".to_owned(),
                    ));
                }
                let perm_key = match access {
                    ProviderAccess::Read => "readPermission",
                    ProviderAccess::Write => "writePermission",
                };
                if let Some(perm) = provider.get(perm_key).and_then(Value::as_str)
                    && !perm.is_empty()
                    && let Some(denial) = permission_denial_tx(tx, Some(&caller), perm)?
                {
                    return Err(RegistryError::Permission(denial.to_owned()));
                }
            }
            Ok(ResolvedProvider {
                package: target.package,
                uid: target.uid as u32,
                apk_sha256: target.sha256,
                authority: authority.to_owned(),
                access: access.as_str().to_owned(),
                provider,
            })
        })
    }
}
