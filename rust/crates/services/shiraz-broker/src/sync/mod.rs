// SPDX-License-Identifier: GPL-3.0-only
//! Durable sync requests (`sync_requests.py`) and scheduler/dispatcher submodules.

pub mod dispatch;
pub mod scheduler;

use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_registry::{PackageRegistry, parse_manifest_bool, selected_sync_adapters_tx};
use shiraz_types::Sha256;
use shiraz_wire::sync_dispatch::{SyncAccount, SyncAdapter, SyncDispatchClaim, SyncExtra};

use crate::accounts::validate_text;
use crate::error::{BrokerError, Result};
use crate::ipc::{random_hex_32, to_python_compact_json_ascii};

pub const MAX_PENDING_SYNC_GLOBAL: i64 = 1024;
pub const MAX_PENDING_SYNC_PER_UID: i64 = 128;
pub const MAX_SYNC_CLAIMS: usize = 32;
pub const MAX_SYNC_BACKOFF_MS: i64 = 86_400_000;
pub const BASE_SYNC_BACKOFF_MS: i64 = 30_000;

fn now_ms() -> Result<i64> {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| BrokerError::Runtime("Invalid host wall clock".to_owned()))?;
    i64::try_from(dur.as_millis())
        .map_err(|_| BrokerError::Runtime("Host wall clock overflow".to_owned()))
}

fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256Hasher::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.bytes().zip(b.bytes()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn app_enabled(manifest_raw: &str) -> Result<bool> {
    let manifest: Value = serde_json::from_str(manifest_raw)?;
    parse_manifest_bool(manifest.get("application_enabled"), true).map_err(BrokerError::from)
}

#[derive(Debug, Clone)]
pub struct PendingSyncRequest {
    pub request_id: String,
    pub caller_uid: i64,
    pub caller_sha256: String,
    pub account_revision: String,
    pub account: SyncAccount,
    pub account_owner_uid: i64,
    pub account_owner_sha256: String,
    pub adapter: Value,
    pub extras: Value,
}

#[derive(Debug, Clone)]
pub struct ClaimedSyncRequest {
    pub request: PendingSyncRequest,
    pub claim_token: String,
}

impl ClaimedSyncRequest {
    pub fn to_wire_claim(&self) -> Result<SyncDispatchClaim> {
        let adapter_obj = self
            .request
            .adapter
            .as_object()
            .ok_or_else(|| BrokerError::Format("Invalid sync adapter metadata".to_owned()))?;
        let package = adapter_obj
            .get("package")
            .and_then(Value::as_str)
            .ok_or_else(|| BrokerError::Format("Missing sync adapter package".to_owned()))?
            .to_owned();
        let component = adapter_obj
            .get("component")
            .and_then(Value::as_str)
            .ok_or_else(|| BrokerError::Format("Missing sync adapter component".to_owned()))?
            .to_owned();
        let authority = adapter_obj
            .get("authority")
            .and_then(Value::as_str)
            .ok_or_else(|| BrokerError::Format("Missing sync adapter authority".to_owned()))?
            .to_owned();

        let extras_map: BTreeMap<String, SyncExtra> =
            serde_json::from_value(self.request.extras.clone())?;

        Ok(SyncDispatchClaim {
            request_id: Sha256::parse(&self.request.request_id)?,
            adapter: SyncAdapter {
                package,
                component,
                authority,
            },
            account: self.request.account.clone(),
            extras: extras_map,
        })
    }
}

/// Validates a `request_sync` request object (`sync_requests.py:13-57`).
pub fn validate_sync_request(request: &Value) -> Result<()> {
    let obj = request
        .as_object()
        .ok_or_else(|| BrokerError::InvalidArgument("Invalid sync request fields".to_owned()))?;
    let actual: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
    if actual != BTreeSet::from(["account", "authority", "extras"]) {
        return Err(BrokerError::InvalidArgument(
            "Invalid sync request fields".to_owned(),
        ));
    }
    let acc_val = &obj["account"];
    if !acc_val.is_null() {
        let acc = acc_val
            .as_object()
            .ok_or_else(|| BrokerError::InvalidArgument("Invalid sync account".to_owned()))?;
        let acc_keys: BTreeSet<&str> = acc.keys().map(String::as_str).collect();
        if acc_keys != BTreeSet::from(["name", "type"]) {
            return Err(BrokerError::InvalidArgument(
                "Invalid sync account".to_owned(),
            ));
        }
        validate_text(&acc["name"], "name", false, 1024)?;
        validate_text(&acc["type"], "type", false, 1024)?;
    }
    validate_text(&obj["authority"], "sync authority", true, 1024)?;

    let extras = obj["extras"]
        .as_object()
        .ok_or_else(|| BrokerError::InvalidArgument("Sync extras count limit".to_owned()))?;
    if extras.len() > 128 {
        return Err(BrokerError::InvalidArgument(
            "Sync extras count limit".to_owned(),
        ));
    }
    for (key, item_val) in extras {
        validate_text(&Value::String(key.clone()), "sync extra key", false, 1024)?;
        let item = item_val
            .as_object()
            .ok_or_else(|| BrokerError::InvalidArgument("Invalid typed sync extra".to_owned()))?;
        let item_keys: BTreeSet<&str> = item.keys().map(String::as_str).collect();
        if item_keys != BTreeSet::from(["type", "value"]) {
            return Err(BrokerError::InvalidArgument(
                "Invalid typed sync extra".to_owned(),
            ));
        }
        let kind = item["type"].as_str().ok_or_else(|| {
            BrokerError::InvalidArgument("Invalid sync extra type or value".to_owned())
        })?;
        let val = &item["value"];
        let valid = match kind {
            "null" => val.is_null(),
            "boolean" => val.is_boolean(),
            "int" => {
                !val.is_boolean()
                    && !val.is_f64()
                    && val
                        .as_i64()
                        .is_some_and(|n| (i64::from(i32::MIN)..=i64::from(i32::MAX)).contains(&n))
            }
            "long" => !val.is_boolean() && !val.is_f64() && val.as_i64().is_some(),
            "float" => {
                !val.is_boolean()
                    && val
                        .as_f64()
                        .is_some_and(|f| f.is_finite() && f.abs() <= 3.402_823_466_385_288_6e38)
            }
            "double" => {
                !val.is_boolean()
                    && val
                        .as_f64()
                        .is_some_and(|f| f.is_finite() && f.abs() <= 1.797_693_134_862_315_7e308)
            }
            "string" => val
                .as_str()
                .is_some_and(|s| s.chars().count() <= 16_384 && !s.contains('\0')),
            "account" => {
                if let Some(sub) = val.as_object() {
                    let sub_keys: BTreeSet<&str> = sub.keys().map(String::as_str).collect();
                    sub_keys == BTreeSet::from(["name", "type"])
                        && validate_text(&sub["name"], "name", false, 1024).is_ok()
                        && validate_text(&sub["type"], "type", false, 1024).is_ok()
                } else {
                    false
                }
            }
            _ => false,
        };
        if !valid {
            return Err(BrokerError::InvalidArgument(
                "Invalid sync extra type or value".to_owned(),
            ));
        }
    }

    if serde_json::to_vec(request)?.len() > 32_768 {
        return Err(BrokerError::InvalidArgument(
            "Sync request byte limit".to_owned(),
        ));
    }
    Ok(())
}

fn to_reg_err(err: BrokerError) -> shiraz_registry::RegistryError {
    match err {
        BrokerError::Permission(m) => shiraz_registry::RegistryError::Permission(m),
        BrokerError::Format(m) => shiraz_registry::RegistryError::Format(m),
        BrokerError::InvalidArgument(m) | BrokerError::Capacity(m) => {
            shiraz_registry::RegistryError::InvalidArgument(m)
        }
        BrokerError::Registry(r) => r,
        BrokerError::Sqlite(s) => shiraz_registry::RegistryError::Sqlite(s),
        BrokerError::Json(j) => shiraz_registry::RegistryError::Json(j),
        BrokerError::Io(i) => shiraz_registry::RegistryError::Io(i),
        other => shiraz_registry::RegistryError::Format(other.to_string()),
    }
}

fn pending_tx(conn: &Connection) -> Result<Vec<PendingSyncRequest>> {
    let adapters = selected_sync_adapters_tx(conn)?;
    let mut stmt = conn.prepare(
        "SELECT request_id, caller_uid, payload FROM pending_sync_requests ORDER BY request_id",
    )?;
    let mut rows = stmt.query([])?;
    let mut raw_rows = Vec::new();
    while let Some(r) = rows.next()? {
        raw_rows.push((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
        ));
    }
    drop(rows);
    drop(stmt);

    let mut result = Vec::new();
    let mut to_delete = Vec::new();

    for (req_id, _uid, payload_raw) in raw_rows {
        let item: Value = match serde_json::from_str(&payload_raw) {
            Ok(v) => v,
            Err(_) => {
                to_delete.push(req_id);
                continue;
            }
        };
        let caller_uid = item.get("caller_uid").and_then(Value::as_i64).unwrap_or(-1);
        let caller_sha = item
            .get("caller_sha256")
            .and_then(Value::as_str)
            .unwrap_or("");
        let acc_rev = item
            .get("account_revision")
            .and_then(Value::as_str)
            .unwrap_or("");
        let acc_name = item
            .get("account")
            .and_then(|a| a.get("name"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let acc_type = item
            .get("account")
            .and_then(|a| a.get("type"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let acc_owner_uid = item
            .get("account_owner_uid")
            .and_then(Value::as_i64)
            .unwrap_or(-1);
        let acc_owner_sha = item
            .get("account_owner_sha256")
            .and_then(Value::as_str)
            .unwrap_or("");
        let adapter = item.get("adapter").cloned().unwrap_or(Value::Null);
        let extras = item.get("extras").cloned().unwrap_or(Value::Null);

        let caller_row: Option<(String, String, String)> = conn
            .query_row(
                "SELECT sha256, signers, manifest FROM packages WHERE uid=?",
                [caller_uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;

        let mut valid = false;
        if let Some((c_sha, c_signers, c_manifest)) = caller_row
            && c_sha == caller_sha
            && app_enabled(&c_manifest)?
        {
            let rev: Option<String> = conn
                .query_row(
                    "SELECT revision FROM account_change_revisions WHERE signers=?",
                    [&c_signers],
                    |r| r.get(0),
                )
                .optional()?;
            if acc_rev == rev.as_deref().unwrap_or("") {
                let owner_row: Option<(i64, String, String)> = conn
                    .query_row(
                        "SELECT p.uid, p.sha256, p.manifest FROM authenticator_owners o
                         JOIN packages p ON p.uid=o.uid AND p.package=o.package AND p.signers=o.signers
                         JOIN accounts a ON a.owner_uid=o.uid AND a.type=o.type
                         WHERE a.type=? AND a.name=? AND o.signers=?",
                        rusqlite::params![acc_type, acc_name, &c_signers],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                if let Some((o_uid, o_sha, o_manifest)) = owner_row
                    && o_uid == acc_owner_uid
                    && o_sha == acc_owner_sha
                    && app_enabled(&o_manifest)?
                    && adapters.iter().any(|a| a == &adapter)
                {
                    valid = true;
                }
            }
        }

        if valid {
            result.push(PendingSyncRequest {
                request_id: req_id,
                caller_uid,
                caller_sha256: caller_sha.to_owned(),
                account_revision: acc_rev.to_owned(),
                account: SyncAccount {
                    name: acc_name.to_owned(),
                    account_type: acc_type.to_owned(),
                },
                account_owner_uid: acc_owner_uid,
                account_owner_sha256: acc_owner_sha.to_owned(),
                adapter,
                extras,
            });
        } else {
            to_delete.push(req_id);
        }
    }

    for req_id in to_delete {
        conn.execute(
            "DELETE FROM pending_sync_requests WHERE request_id=?",
            [&req_id],
        )?;
        conn.execute(
            "DELETE FROM sync_request_schedule WHERE request_id=?",
            [&req_id],
        )?;
    }

    Ok(result)
}

/// Durable sync request store (`sync_requests.py`).
pub struct SyncRequests<'a> {
    registry: &'a PackageRegistry,
}

impl<'a> SyncRequests<'a> {
    pub fn new(registry: &'a PackageRegistry) -> Self {
        Self { registry }
    }

    pub fn enqueue(
        &self,
        caller_uid: i64,
        caller_sha256: &str,
        request: &Value,
    ) -> Result<Vec<String>> {
        validate_sync_request(request)?;
        self.registry
            .with_immediate_tx(|tx| {
                let caller: Option<(i64, String, String, String)> = tx
                    .query_row(
                        "SELECT uid, sha256, signers, manifest FROM packages WHERE uid=?",
                        [caller_uid],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                let Some((c_uid, c_sha, c_signers, c_manifest)) = caller else {
                    return Err(shiraz_registry::RegistryError::Permission(
                        "Caller package generation changed".to_owned(),
                    ));
                };
                if c_sha != caller_sha256 {
                    return Err(shiraz_registry::RegistryError::Permission(
                        "Caller package generation changed".to_owned(),
                    ));
                }
                if !app_enabled(&c_manifest).map_err(to_reg_err)? {
                    return Err(shiraz_registry::RegistryError::Permission(
                        "Caller package disabled".to_owned(),
                    ));
                }

                pending_tx(tx).map_err(to_reg_err)?;

                let req_acc = request.get("account").and_then(Value::as_object);
                let req_auth = request.get("authority").and_then(Value::as_str);
                let req_extras = &request["extras"];

                let mut stmt = tx.prepare(
                    "SELECT a.name, a.type, p.uid, p.sha256, p.manifest FROM accounts a
                     JOIN authenticator_owners o ON a.owner_uid=o.uid AND a.type=o.type
                     JOIN packages p ON p.package=o.package AND p.uid=o.uid AND p.signers=o.signers
                     WHERE o.signers=? ORDER BY a.type, a.name",
                )?;
                let mut rows = stmt.query([&c_signers])?;
                let mut accounts = Vec::new();
                while let Some(r) = rows.next()? {
                    let name: String = r.get(0)?;
                    let kind: String = r.get(1)?;
                    let owner_uid: i64 = r.get(2)?;
                    let owner_sha: String = r.get(3)?;
                    let manifest_raw: String = r.get(4)?;
                    if !app_enabled(&manifest_raw).map_err(to_reg_err)? {
                        continue;
                    }
                    if let Some(filter_acc) = req_acc {
                        let fnm = filter_acc["name"].as_str().unwrap_or("");
                        let ftp = filter_acc["type"].as_str().unwrap_or("");
                        if fnm != name || ftp != kind {
                            continue;
                        }
                    }
                    accounts.push((name, kind, owner_uid, owner_sha));
                }
                drop(rows);
                drop(stmt);

                let adapters = selected_sync_adapters_tx(tx)?;
                let rev: Option<String> = tx
                    .query_row(
                        "SELECT revision FROM account_change_revisions WHERE signers=?",
                        [&c_signers],
                        |r| r.get(0),
                    )
                    .optional()?;
                let rev_str = rev.unwrap_or_default();

                let mut identities = Vec::new();
                for (acc_name, acc_type, acc_uid, acc_sha) in &accounts {
                    for adapter in &adapters {
                        let ad_type = adapter.get("account_type").and_then(Value::as_str);
                        let ad_auth = adapter.get("authority").and_then(Value::as_str);
                        if ad_type != Some(acc_type.as_str()) {
                            continue;
                        }
                        if let Some(auth_filter) = req_auth
                            && ad_auth != Some(auth_filter)
                        {
                            continue;
                        }
                        let mut payload_map = Map::new();
                        payload_map.insert(
                            "account".to_owned(),
                            json!({"name": acc_name, "type": acc_type}),
                        );
                        payload_map.insert(
                            "account_owner_sha256".to_owned(),
                            Value::String(acc_sha.clone()),
                        );
                        payload_map.insert(
                            "account_owner_uid".to_owned(),
                            Value::Number((*acc_uid).into()),
                        );
                        payload_map.insert(
                            "account_revision".to_owned(),
                            Value::String(rev_str.clone()),
                        );
                        payload_map.insert("adapter".to_owned(), adapter.clone());
                        payload_map.insert(
                            "caller_sha256".to_owned(),
                            Value::String(c_sha.clone()),
                        );
                        payload_map.insert("caller_uid".to_owned(), Value::Number(c_uid.into()));
                        payload_map.insert("extras".to_owned(), req_extras.clone());

                        let encoded = to_python_compact_json_ascii(&Value::Object(payload_map))
                            .map_err(to_reg_err)?;
                        let key = sha256_hex(encoded.as_bytes());
                        let exists: Option<i64> = tx
                            .query_row(
                                "SELECT 1 FROM pending_sync_requests WHERE request_id=?",
                                [&key],
                                |r| r.get(0),
                            )
                            .optional()?;
                        if exists.is_some() {
                            tx.execute(
                                "UPDATE sync_request_claims SET rerun=1 WHERE request_id=?",
                                [&key],
                            )?;
                            tx.execute(
                                "UPDATE sync_request_schedule SET suspended=0 WHERE request_id=?",
                                [&key],
                            )?;
                        } else {
                            let (total, own): (i64, i64) = tx.query_row(
                                "SELECT COUNT(*), COALESCE(SUM(caller_uid=?), 0) FROM pending_sync_requests",
                                [c_uid],
                                |r| Ok((r.get(0)?, r.get(1)?)),
                            )?;
                            if total >= MAX_PENDING_SYNC_GLOBAL || own >= MAX_PENDING_SYNC_PER_UID {
                                return Err(shiraz_registry::RegistryError::InvalidArgument(
                                    "Pending sync request limit".to_owned(),
                                ));
                            }
                            tx.execute(
                                "INSERT INTO pending_sync_requests VALUES(?,?,?)",
                                rusqlite::params![&key, c_uid, &encoded],
                            )?;
                        }
                        identities.push(key);
                    }
                }
                Ok(identities)
            })
            .map_err(BrokerError::from)
    }

    pub fn pending(&self) -> Result<Vec<PendingSyncRequest>> {
        self.registry
            .with_immediate_tx(|tx| pending_tx(tx).map_err(to_reg_err))
            .map_err(BrokerError::from)
    }

    pub fn claim(
        &self,
        request_id: &str,
        now_ms_override: Option<i64>,
    ) -> Result<Option<ClaimedSyncRequest>> {
        let now = match now_ms_override {
            Some(t) => t,
            None => now_ms()?,
        };
        self.registry
            .with_immediate_tx(|tx| {
                let all_pending = pending_tx(tx).map_err(to_reg_err)?;
                let Some(selected) = all_pending
                    .into_iter()
                    .find(|item| item.request_id == request_id)
                else {
                    return Ok(None);
                };

                let sched: Option<(i64, i64)> = tx
                    .query_row(
                        "SELECT not_before_ms, suspended FROM sync_request_schedule WHERE request_id=?",
                        [request_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                if let Some((not_before, suspended)) = sched
                    && (suspended != 0 || not_before > now)
                {
                    return Ok(None);
                }

                let pkg = selected
                    .adapter
                    .get("package")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let comp = selected
                    .adapter
                    .get("component")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let allow_parallel = selected
                    .adapter
                    .get("allow_parallel_syncs")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);

                let service_json = serde_json::to_string(&json!([pkg, comp]))?;
                let account_json = serde_json::to_string(&json!({
                    "name": &selected.account.name,
                    "type": &selected.account.account_type,
                }))?;

                let mut stmt = tx.prepare(
                    "SELECT request_id, service, account, parallel FROM sync_request_claims",
                )?;
                let mut rows = stmt.query([])?;
                let mut active = Vec::new();
                while let Some(r) = rows.next()? {
                    active.push((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                    ));
                }
                drop(rows);
                drop(stmt);

                if active.len() >= MAX_SYNC_CLAIMS {
                    return Ok(None);
                }
                for (r_id, r_svc, r_acc, r_par) in active {
                    if r_id == request_id {
                        return Ok(None);
                    }
                    if r_svc == service_json
                        && (!allow_parallel || r_par == 0 || r_acc == account_json)
                    {
                        return Ok(None);
                    }
                }

                let token = random_hex_32().map_err(to_reg_err)?;
                tx.execute(
                    "INSERT INTO sync_request_claims VALUES(?,?,?,?,?,0)",
                    rusqlite::params![
                        request_id,
                        &token,
                        &service_json,
                        &account_json,
                        i64::from(allow_parallel),
                    ],
                )?;
                Ok(Some(ClaimedSyncRequest {
                    request: selected,
                    claim_token: token,
                }))
            })
            .map_err(BrokerError::from)
    }

    pub fn finish(
        &self,
        request_id: &str,
        token: &str,
        success: bool,
        status: Option<&str>,
        delay_until: i64,
        now_ms_override: Option<i64>,
    ) -> Result<bool> {
        let status_str = status.unwrap_or(if success { "succeeded" } else { "retry" });
        if !matches!(status_str, "succeeded" | "retry" | "failed" | "canceled")
            || success != (status_str == "succeeded")
        {
            return Err(BrokerError::InvalidArgument(
                "Inconsistent sync outcome".to_owned(),
            ));
        }
        if delay_until < 0 {
            return Err(BrokerError::InvalidArgument(
                "Invalid sync delay".to_owned(),
            ));
        }
        let now = match now_ms_override {
            Some(t) => t,
            None => now_ms()?,
        };

        self.registry
            .with_immediate_tx(|tx| {
                let claim_row: Option<(String, i64)> = tx
                    .query_row(
                        "SELECT token, rerun FROM sync_request_claims WHERE request_id=?",
                        [request_id],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((stored_tok, rerun)) = claim_row else {
                    return Ok(false);
                };
                if !constant_time_eq(&stored_tok, token) {
                    return Ok(false);
                }

                tx.execute(
                    "DELETE FROM sync_request_claims WHERE request_id=? AND token=?",
                    rusqlite::params![request_id, token],
                )?;

                if success && rerun == 0 {
                    tx.execute(
                        "DELETE FROM pending_sync_requests WHERE request_id=?",
                        [request_id],
                    )?;
                    tx.execute(
                        "DELETE FROM sync_request_schedule WHERE request_id=?",
                        [request_id],
                    )?;
                } else {
                    let still_pending: Option<i64> = tx
                        .query_row(
                            "SELECT 1 FROM pending_sync_requests WHERE request_id=?",
                            [request_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if still_pending.is_some() {
                        let prev_attempts: Option<i64> = tx
                            .query_row(
                                "SELECT attempts FROM sync_request_schedule WHERE request_id=?",
                                [request_id],
                                |r| r.get(0),
                            )
                            .optional()?;
                        let attempts = if success {
                            0
                        } else {
                            (prev_attempts.unwrap_or(0) + 1).min(32)
                        };
                        let backoff = if success {
                            0
                        } else {
                            let shift = u32::try_from((attempts - 1).clamp(0, 12)).unwrap_or(0);
                            (BASE_SYNC_BACKOFF_MS.saturating_mul(1i64 << shift))
                                .min(MAX_SYNC_BACKOFF_MS)
                        };
                        let delay_ms = delay_until.min(i64::MAX / 1000).saturating_mul(1000);
                        let not_before = now.saturating_add(backoff).max(delay_ms);
                        let suspended = i64::from(matches!(status_str, "failed" | "canceled"));
                        tx.execute(
                            "INSERT OR REPLACE INTO sync_request_schedule VALUES(?,?,?,?)",
                            rusqlite::params![request_id, attempts, not_before, suspended],
                        )?;
                    }
                }
                Ok(true)
            })
            .map_err(BrokerError::from)
    }
}
