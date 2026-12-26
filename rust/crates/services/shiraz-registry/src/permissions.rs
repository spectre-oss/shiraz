// SPDX-License-Identifier: GPL-3.0-only
//! Permission grants, signature comparisons, and dynamic broadcast receiver filtering.

#![forbid(unsafe_code)]

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use shiraz_types::is_valid_java_name;

use crate::error::{RegistryError, Result};
use crate::schema::{
    PackageRegistry, PackageRow, authenticate_caller_tx, fetch_package_by_name,
    fetch_package_by_uid, is_app_enabled, manifest_items,
};
use crate::uid::validate_query_uid;

pub const PERMISSION_GRANTED: i32 = 0;
pub const PERMISSION_DENIED: i32 = -1;
pub const SIGNATURE_MATCH: i32 = 0;
pub const SIGNATURE_NO_MATCH: i32 = -3;
pub const SIGNATURE_UNKNOWN_PACKAGE: i32 = -4;

const RECEIVER_NOT_EXPORTED_FLAG: i64 = 4;

/// Subject selector for `check_permission` and `compare_signatures`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubjectSelector<'a> {
    Package(&'a str),
    Uid(i64),
}

/// Broker-owned dynamic receiver registration candidate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DynamicReceiverCandidate {
    pub package: String,
    pub uid: i64,
    pub apk_sha256: String,
    pub flags: i64,
    pub permission: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Evaluates whether `subject` is granted `permission` inside an active SQLite transaction.
/// Returns `Ok(None)` if granted, or `Ok(Some(reason))` if denied.
pub(crate) fn permission_denial_tx(
    conn: &Connection,
    subject: Option<&PackageRow>,
    permission: &str,
) -> Result<Option<&'static str>> {
    let Some(subject) = subject else {
        return Ok(Some("Package unavailable"));
    };
    if !is_app_enabled(&subject.manifest)? {
        return Ok(Some("Package unavailable"));
    }
    let requested = manifest_items(&subject.manifest, "permissions")
        .iter()
        .any(|item| item.as_str() == Some(permission));
    if !requested {
        return Ok(Some("Caller did not request service permission"));
    }
    let rule: Option<(String, i64)> = conn
        .query_row(
            "SELECT owner, protection FROM permissions WHERE name=?",
            [permission],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((owner_pkg, protection)) = rule else {
        return Ok(Some("Service permission has no trusted definition"));
    };
    if protection == 2 {
        let owner_signers: Option<String> = conn
            .query_row(
                "SELECT signers FROM packages WHERE package=?",
                [&owner_pkg],
                |r| r.get(0),
            )
            .optional()?;
        if owner_signers.as_deref() != Some(subject.signers.as_str()) {
            return Ok(Some("Signature permission denied"));
        }
    } else if protection != 0 {
        return Ok(Some("Runtime or privileged permission grant unavailable"));
    }
    Ok(None)
}

impl PackageRegistry {
    /// Only the system installer may approve a requested installation. A
    /// manifest declaration alone never grants unattended install permission.
    pub fn can_request_package_install(
        &self,
        caller_uid: i64,
        caller_sha256: &str,
        package: &str,
    ) -> Result<bool> {
        self.declares_store_permission(
            caller_uid,
            caller_sha256,
            package,
            "android.permission.REQUEST_INSTALL_PACKAGES",
        )
    }

    /// The caller can request a host prompt, never grant itself consent.
    pub fn can_request_package_removal(
        &self,
        caller_uid: i64,
        caller_sha256: &str,
        package: &str,
    ) -> Result<bool> {
        self.declares_store_permission(
            caller_uid,
            caller_sha256,
            package,
            "android.permission.REQUEST_DELETE_PACKAGES",
        )
    }

    fn declares_store_permission(
        &self,
        caller_uid: i64,
        caller_sha256: &str,
        package: &str,
        permission: &str,
    ) -> Result<bool> {
        self.with_tx(|tx| {
            let caller = authenticate_caller_tx(tx, caller_uid, caller_sha256)?;
            Ok(caller.package == package
                && manifest_items(&caller.manifest, "permissions")
                    .iter()
                    .any(|p| p.as_str() == Some(permission)))
        })
    }

    /// Queries custom install-time grants (`0` granted, `-1` denied).
    pub fn check_permission(
        &self,
        caller_uid: i64,
        caller_sha256: &str,
        permission: &str,
        subject: SubjectSelector<'_>,
    ) -> Result<i32> {
        if !is_valid_java_name(permission) {
            return Err(RegistryError::InvalidArgument(
                "Invalid permission name".to_owned(),
            ));
        }
        match subject {
            SubjectSelector::Uid(uid) => {
                validate_query_uid(uid, "Invalid permission UID")?;
            }
            SubjectSelector::Package(pkg) => {
                if !is_valid_java_name(pkg) {
                    return Err(RegistryError::InvalidArgument(
                        "Invalid permission package".to_owned(),
                    ));
                }
            }
        }
        self.with_tx(|tx| {
            authenticate_caller_tx(tx, caller_uid, caller_sha256)?;
            let row = match subject {
                SubjectSelector::Uid(uid) => fetch_package_by_uid(tx, uid)?,
                SubjectSelector::Package(pkg) => fetch_package_by_name(tx, pkg)?,
            };
            let denial = permission_denial_tx(tx, row.as_ref(), permission)?;
            Ok(if denial.is_none() {
                PERMISSION_GRANTED
            } else {
                PERMISSION_DENIED
            })
        })
    }

    /// Compares verified signer sets for two packages or UIDs (`0` match, `-3` mismatch, `-4` unknown).
    pub fn compare_signatures(
        &self,
        caller_uid: i64,
        caller_sha256: &str,
        first: SubjectSelector<'_>,
        second: SubjectSelector<'_>,
    ) -> Result<i32> {
        let (first_col, first_val, second_col, second_val) = match (first, second) {
            (SubjectSelector::Package(a), SubjectSelector::Package(b)) => {
                if !is_valid_java_name(a) || !is_valid_java_name(b) {
                    return Err(RegistryError::InvalidArgument(
                        "Invalid package name".to_owned(),
                    ));
                }
                (
                    "package",
                    rusqlite::types::Value::Text(a.to_owned()),
                    "package",
                    rusqlite::types::Value::Text(b.to_owned()),
                )
            }
            (SubjectSelector::Uid(a), SubjectSelector::Uid(b)) => {
                validate_query_uid(a, "Invalid package UID")?;
                validate_query_uid(b, "Invalid package UID")?;
                (
                    "uid",
                    rusqlite::types::Value::Integer(a),
                    "uid",
                    rusqlite::types::Value::Integer(b),
                )
            }
            _ => {
                return Err(RegistryError::InvalidArgument(
                    "Invalid signature selector".to_owned(),
                ));
            }
        };

        self.with_tx(|tx| {
            authenticate_caller_tx(tx, caller_uid, caller_sha256)?;
            let sql1 = format!("SELECT signers FROM packages WHERE {first_col}=?");
            let sql2 = format!("SELECT signers FROM packages WHERE {second_col}=?");
            let s1: Option<String> = tx.query_row(&sql1, [first_val], |r| r.get(0)).optional()?;
            let s2: Option<String> = tx.query_row(&sql2, [second_val], |r| r.get(0)).optional()?;
            match (s1, s2) {
                (Some(a), Some(b)) => Ok(if a == b {
                    SIGNATURE_MATCH
                } else {
                    SIGNATURE_NO_MATCH
                }),
                _ => Ok(SIGNATURE_UNKNOWN_PACKAGE),
            }
        })
    }

    /// Filters broker-owned dynamic receiver candidates in a single snapshot transaction.
    pub fn filter_dynamic_receivers(
        &self,
        caller_uid: i64,
        caller_sha256: &str,
        candidates: &[DynamicReceiverCandidate],
        recipient_permission: Option<&str>,
    ) -> Result<Vec<DynamicReceiverCandidate>> {
        if let Some(perm) = recipient_permission
            && !is_valid_java_name(perm)
        {
            return Err(RegistryError::InvalidArgument(
                "Invalid receiver permission".to_owned(),
            ));
        }

        self.with_tx(|tx| {
            let caller = authenticate_caller_tx(tx, caller_uid, caller_sha256)?;
            let mut targets: HashMap<String, Option<PackageRow>> = HashMap::new();
            let mut grants: HashMap<(i64, Option<String>), bool> = HashMap::new();
            let mut allowed = Vec::new();

            let mut check_grant = |subject: &PackageRow, perm: Option<&str>| -> Result<bool> {
                let key = (subject.uid, perm.map(str::to_owned));
                if let Some(&cached) = grants.get(&key) {
                    return Ok(cached);
                }
                let granted = match perm {
                    None => true,
                    Some(p) => permission_denial_tx(tx, Some(subject), p)?.is_none(),
                };
                grants.insert(key, granted);
                Ok(granted)
            };

            for item in candidates {
                if !targets.contains_key(&item.package) {
                    let row = fetch_package_by_name(tx, &item.package)?;
                    targets.insert(item.package.clone(), row);
                }
                let Some(target) = targets.get(&item.package).and_then(Option::as_ref) else {
                    continue;
                };
                if target.uid != item.uid || target.sha256 != item.apk_sha256 {
                    continue;
                }
                if !is_app_enabled(&target.manifest)? {
                    continue;
                }
                if caller.uid != target.uid && (item.flags & RECEIVER_NOT_EXPORTED_FLAG) != 0 {
                    continue;
                }
                if !check_grant(&caller, item.permission.as_deref())?
                    || !check_grant(target, recipient_permission)?
                {
                    continue;
                }
                allowed.push(item.clone());
            }
            Ok(allowed)
        })
    }
}
