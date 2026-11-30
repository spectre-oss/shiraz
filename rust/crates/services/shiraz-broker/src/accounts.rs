// SPDX-License-Identifier: GPL-3.0-only
//! Transactional `AccountStore` (15 actions) and `AccountWatch` revision notices.

use std::collections::{BTreeMap, BTreeSet};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream as StdUnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_registry::{PackageRegistry, parse_manifest_bool};
use tokio::sync::{Mutex, Notify};
use tokio::task::JoinHandle;

use crate::error::{BrokerError, Result};
use crate::ipc::{
    Identity, into_tokio_stream, is_lower_hex, random_hex_16, shutdown_fd,
    to_python_compact_json_ascii, write_packet_async,
};

pub const ACCOUNT_WATCH_LIMIT: usize = 32;
const MAX_ACCOUNTS_PER_OWNER: i64 = 1024;
const MAX_CUSTOM_TOKENS_GLOBAL: i64 = 256;
const MAX_BROKER_REPLY_BYTES: usize = 60_000;

fn now_ms() -> Result<i64> {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| BrokerError::Runtime("Invalid host wall clock".to_owned()))?;
    i64::try_from(dur.as_millis())
        .map_err(|_| BrokerError::Runtime("Host wall clock overflow".to_owned()))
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

fn strict_int(val: &Value, low: i64, high: i64, msg: &str) -> Result<i64> {
    if val.is_boolean() || val.is_f64() {
        return Err(BrokerError::InvalidArgument(msg.to_owned()));
    }
    let n = val
        .as_i64()
        .ok_or_else(|| BrokerError::InvalidArgument(msg.to_owned()))?;
    if !(low..=high).contains(&n) {
        return Err(BrokerError::InvalidArgument(msg.to_owned()));
    }
    Ok(n)
}

pub fn validate_text(
    val: &Value,
    label: &str,
    nullable: bool,
    limit: usize,
) -> Result<Option<String>> {
    if val.is_null() && nullable {
        return Ok(None);
    }
    let s = val
        .as_str()
        .ok_or_else(|| BrokerError::InvalidArgument(format!("Invalid account {label}")))?;
    if (!nullable && s.is_empty()) || s.chars().count() > limit || s.contains('\0') {
        return Err(BrokerError::InvalidArgument(format!(
            "Invalid account {label}"
        )));
    }
    let encoded_len = serde_json::to_vec(s)?.len();
    if encoded_len > 32_768 {
        return Err(BrokerError::InvalidArgument(
            "Account value byte limit".to_owned(),
        ));
    }
    Ok(Some(s.to_owned()))
}

fn validate_string_map(val: &Value) -> Result<String> {
    let obj = val
        .as_object()
        .ok_or_else(|| BrokerError::InvalidArgument("Invalid account data map".to_owned()))?;
    if obj.len() > 128 {
        return Err(BrokerError::InvalidArgument(
            "Invalid account data map".to_owned(),
        ));
    }
    let mut clean = Map::new();
    for (k, v) in obj {
        if k.is_empty() || k.chars().count() > 1024 || k.contains('\0') {
            return Err(BrokerError::InvalidArgument(
                "Invalid account data key".to_owned(),
            ));
        }
        if serde_json::to_vec(k)?.len() > 32_768 {
            return Err(BrokerError::InvalidArgument(
                "Account value byte limit".to_owned(),
            ));
        }
        validate_text(v, "data value", true, 16_384)?;
        clean.insert(k.clone(), v.clone());
    }
    let encoded = serde_json::to_string(&clean)?;
    if encoded.len() > 32_768 {
        return Err(BrokerError::InvalidArgument(
            "Account data byte limit".to_owned(),
        ));
    }
    Ok(encoded)
}

fn encode_btree_map(map: &BTreeMap<String, Option<String>>) -> Result<String> {
    let mut obj = Map::new();
    for (k, v) in map {
        obj.insert(
            k.clone(),
            match v {
                Some(s) => Value::String(s.clone()),
                None => Value::Null,
            },
        );
    }
    let encoded = serde_json::to_string(&obj)?;
    if encoded.len() > 32_768 {
        return Err(BrokerError::InvalidArgument(
            "Account data byte limit".to_owned(),
        ));
    }
    Ok(encoded)
}

/// Validates an `account_operation` request (`account_store.py:35-109`).
pub fn validate_request(request: &Value) -> Result<()> {
    let obj = request.as_object().ok_or_else(|| {
        BrokerError::InvalidArgument("Invalid account operation fields".to_owned())
    })?;
    let action = obj.get("action").and_then(Value::as_str).ok_or_else(|| {
        BrokerError::InvalidArgument("Invalid account operation fields".to_owned())
    })?;

    let expected: BTreeSet<&str> = match action {
        "snapshot" => BTreeSet::from(["action"]),
        "list" => BTreeSet::from(["action", "type"]),
        "invalidate" => BTreeSet::from(["action", "type", "value"]),
        "prepare_token" | "prepare_custom_token" => {
            BTreeSet::from(["action", "type", "name", "key"])
        }
        "commit_custom_token" => BTreeSet::from([
            "action",
            "type",
            "name",
            "key",
            "value",
            "expected_uid",
            "expected_sha256",
            "revision",
            "expires_ms",
        ]),
        "commit_token" => BTreeSet::from([
            "action",
            "type",
            "name",
            "key",
            "value",
            "expected_uid",
            "expected_sha256",
            "revision",
        ]),
        "add" => BTreeSet::from(["action", "name", "type", "password", "extras"]),
        "remove" | "get_password" => BTreeSet::from(["action", "name", "type"]),
        "set_password" => BTreeSet::from(["action", "name", "type", "value"]),
        "get_data" | "get_token" => BTreeSet::from(["action", "name", "type", "key"]),
        "set_data" | "set_token" => BTreeSet::from(["action", "name", "type", "key", "value"]),
        _ => {
            return Err(BrokerError::InvalidArgument(
                "Invalid account operation fields".to_owned(),
            ));
        }
    };

    let actual: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
    if actual != expected {
        return Err(BrokerError::InvalidArgument(
            "Invalid account operation fields".to_owned(),
        ));
    }

    if action == "snapshot" {
        return Ok(());
    }
    if let Some(name) = obj.get("name") {
        validate_text(name, "name", false, 1024)?;
    }
    validate_text(&obj["type"], "type", action == "list", 1024)?;
    if let Some(key) = obj.get("key") {
        validate_text(key, "key", false, 1024)?;
    }
    for field in ["password", "value"] {
        if let Some(val) = obj.get(field) {
            validate_text(val, field, true, 16_384)?;
        }
    }
    if let Some(extras) = obj.get("extras") {
        validate_string_map(extras)?;
    }
    if matches!(action, "commit_token" | "commit_custom_token") {
        strict_int(
            &obj["expected_uid"],
            10_000,
            19_999,
            "Invalid token owner expectation",
        )?;
        let expected_sha = obj["expected_sha256"].as_str().ok_or_else(|| {
            BrokerError::InvalidArgument("Invalid token generation expectation".to_owned())
        })?;
        let revision = obj["revision"].as_str().ok_or_else(|| {
            BrokerError::InvalidArgument("Invalid token generation expectation".to_owned())
        })?;
        if !is_lower_hex(expected_sha, 64) || !is_lower_hex(revision, 32) {
            return Err(BrokerError::InvalidArgument(
                "Invalid token generation expectation".to_owned(),
            ));
        }
        validate_text(&obj["value"], "token", false, 16_384)?;
        if action == "commit_custom_token" {
            strict_int(
                &obj["expires_ms"],
                0,
                i64::MAX,
                "Invalid custom token expiry",
            )?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct PkgInfo {
    uid: i64,
    sha256: String,
    signers: String,
    manifest: Value,
}

fn fetch_pkg_by_uid(conn: &Connection, uid: i64) -> Result<Option<PkgInfo>> {
    conn.query_row(
        "SELECT uid, sha256, signers, manifest FROM packages WHERE uid=?",
        [uid],
        |row| {
            let manifest_raw: String = row.get(3)?;
            let manifest: Value = serde_json::from_str(&manifest_raw).map_err(|err| {
                rusqlite::Error::FromSqlConversionFailure(
                    3,
                    rusqlite::types::Type::Text,
                    Box::new(err),
                )
            })?;
            Ok(PkgInfo {
                uid: row.get(0)?,
                sha256: row.get(1)?,
                signers: row.get(2)?,
                manifest,
            })
        },
    )
    .optional()
    .map_err(BrokerError::from)
}

fn fetch_pkg_by_name(conn: &Connection, pkg: &str) -> Result<Option<PkgInfo>> {
    conn.query_row(
        "SELECT uid, sha256, signers, manifest FROM packages WHERE package=?",
        [pkg],
        |row| {
            let manifest_raw: String = row.get(3)?;
            let manifest: Value = serde_json::from_str(&manifest_raw).map_err(|err| {
                rusqlite::Error::FromSqlConversionFailure(
                    3,
                    rusqlite::types::Type::Text,
                    Box::new(err),
                )
            })?;
            Ok(PkgInfo {
                uid: row.get(0)?,
                sha256: row.get(1)?,
                signers: row.get(2)?,
                manifest,
            })
        },
    )
    .optional()
    .map_err(BrokerError::from)
}

fn app_enabled(manifest: &Value) -> Result<bool> {
    parse_manifest_bool(manifest.get("application_enabled"), true).map_err(BrokerError::from)
}

fn token_revision(
    conn: &Connection,
    owner_uid: i64,
    account_type: &str,
    apk_sha256: &str,
) -> Result<String> {
    let existing: Option<(String, String)> = conn
        .query_row(
            "SELECT apk_sha256, revision FROM account_token_revisions WHERE owner_uid=? AND type=?",
            rusqlite::params![owner_uid, account_type],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((ref existing_sha, ref existing_rev)) = existing
        && existing_sha == apk_sha256
    {
        return Ok(existing_rev.clone());
    }
    let revision = random_hex_16()?;
    conn.execute(
        "INSERT OR REPLACE INTO account_token_revisions VALUES(?,?,?,?)",
        rusqlite::params![owner_uid, account_type, apk_sha256, &revision],
    )?;
    if existing.is_some() {
        conn.execute(
            "DELETE FROM custom_account_tokens WHERE owner_uid=? AND type=?",
            rusqlite::params![owner_uid, account_type],
        )?;
        conn.execute(
            "UPDATE accounts SET tokens='{}' WHERE owner_uid=? AND type=?",
            rusqlite::params![owner_uid, account_type],
        )?;
    }
    Ok(revision)
}

fn invalidate_revision(
    conn: &Connection,
    owner_uid: i64,
    account_type: &str,
    clear_custom: bool,
) -> Result<()> {
    if clear_custom {
        conn.execute(
            "DELETE FROM custom_account_tokens WHERE owner_uid=? AND type=?",
            rusqlite::params![owner_uid, account_type],
        )?;
    }
    let rev = random_hex_16()?;
    conn.execute(
        "UPDATE account_token_revisions SET revision=? WHERE owner_uid=? AND type=?",
        rusqlite::params![rev, owner_uid, account_type],
    )?;
    Ok(())
}

fn parse_json_str_map(raw: &str) -> Result<BTreeMap<String, Option<String>>> {
    let val: Value = serde_json::from_str(raw)?;
    let obj = val
        .as_object()
        .ok_or_else(|| BrokerError::Format("Corrupt account map".to_owned()))?;
    let mut out = BTreeMap::new();
    for (k, v) in obj {
        let opt = if v.is_null() {
            None
        } else {
            Some(
                v.as_str()
                    .ok_or_else(|| BrokerError::Format("Corrupt account map value".to_owned()))?
                    .to_owned(),
            )
        };
        out.insert(k.clone(), opt);
    }
    Ok(out)
}

fn operate(conn: &Connection, owner_uid: i64, obj: &Map<String, Value>) -> Result<Value> {
    let action = obj["action"].as_str().unwrap_or("");
    let acc_type = obj["type"].as_str().unwrap_or("");

    if action == "invalidate" {
        let Some(target_val) = obj["value"].as_str() else {
            return Ok(Value::Null);
        };
        invalidate_revision(conn, owner_uid, acc_type, true)?;
        let mut stmt =
            conn.prepare("SELECT name, tokens FROM accounts WHERE owner_uid=? AND type=?")?;
        let mut rows = stmt.query(rusqlite::params![owner_uid, acc_type])?;
        let mut updates = Vec::new();
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            let tokens_raw: String = row.get(1)?;
            let tokens = parse_json_str_map(&tokens_raw)?;
            let mut remaining = BTreeMap::new();
            let mut changed = false;
            for (k, v) in tokens {
                if v.as_deref() == Some(target_val) {
                    changed = true;
                } else {
                    remaining.insert(k, v);
                }
            }
            if changed {
                updates.push((name, encode_btree_map(&remaining)?));
            }
        }
        drop(rows);
        drop(stmt);
        for (name, encoded) in updates {
            conn.execute(
                "UPDATE accounts SET tokens=? WHERE owner_uid=? AND type=? AND name=?",
                rusqlite::params![encoded, owner_uid, acc_type, name],
            )?;
        }
        return Ok(Value::Null);
    }

    let name = obj["name"].as_str().unwrap_or("");
    let row: Option<(Option<String>, String, String)> = conn
        .query_row(
            "SELECT password, userdata, tokens FROM accounts WHERE owner_uid=? AND type=? AND name=?",
            rusqlite::params![owner_uid, acc_type, name],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;

    if action == "add" {
        if row.is_some() {
            return Ok(Value::Bool(false));
        }
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM accounts WHERE owner_uid=?",
            [owner_uid],
            |r| r.get(0),
        )?;
        if count >= MAX_ACCOUNTS_PER_OWNER {
            return Err(BrokerError::InvalidArgument(
                "Account capacity exceeded".to_owned(),
            ));
        }
        invalidate_revision(conn, owner_uid, acc_type, true)?;
        let password = obj["password"].as_str();
        let extras = validate_string_map(&obj["extras"])?;
        conn.execute(
            "INSERT INTO accounts VALUES(?,?,?,?,?,?)",
            rusqlite::params![owner_uid, acc_type, name, password, extras, "{}"],
        )?;
        return Ok(Value::Bool(true));
    }

    if action == "remove" {
        if row.is_none() {
            return Ok(Value::Bool(false));
        }
        invalidate_revision(conn, owner_uid, acc_type, true)?;
        conn.execute(
            "DELETE FROM accounts WHERE owner_uid=? AND type=? AND name=?",
            rusqlite::params![owner_uid, acc_type, name],
        )?;
        return Ok(Value::Bool(true));
    }

    let Some((password, userdata, tokens)) = row else {
        return Ok(Value::Null);
    };

    if action == "get_password" {
        return Ok(match password {
            Some(p) => Value::String(p),
            None => Value::Null,
        });
    }
    if action == "set_password" {
        invalidate_revision(conn, owner_uid, acc_type, true)?;
        let new_pw = obj["value"].as_str();
        conn.execute(
            "UPDATE accounts SET password=?, tokens='{}' WHERE owner_uid=? AND type=? AND name=?",
            rusqlite::params![new_pw, owner_uid, acc_type, name],
        )?;
        return Ok(Value::Null);
    }

    let is_data = action.ends_with("_data");
    let column = if is_data { "userdata" } else { "tokens" };
    let mut values = parse_json_str_map(if is_data { &userdata } else { &tokens })?;
    let key = obj["key"].as_str().unwrap_or("");

    if action.starts_with("get_") {
        return Ok(match values.get(key) {
            Some(Some(s)) => Value::String(s.clone()),
            _ => Value::Null,
        });
    }

    match obj["value"].as_str() {
        None => {
            values.remove(key);
        }
        Some(v) => {
            values.insert(key.to_owned(), Some(v.to_owned()));
        }
    }
    let encoded = encode_btree_map(&values)?;
    invalidate_revision(conn, owner_uid, acc_type, true)?;
    let sql = format!("UPDATE accounts SET {column}=? WHERE owner_uid=? AND type=? AND name=?");
    conn.execute(&sql, rusqlite::params![encoded, owner_uid, acc_type, name])?;
    Ok(Value::Null)
}

#[allow(clippy::too_many_arguments)]
fn custom_token_operation(
    conn: &Connection,
    owner_uid: i64,
    owner_sha256: &str,
    caller_uid: i64,
    caller_sha256: &str,
    revision: &str,
    custom: bool,
    obj: &Map<String, Value>,
) -> Result<Value> {
    let now = now_ms()?;
    conn.execute(
        "DELETE FROM custom_account_tokens WHERE expires_ms<=?",
        [now],
    )?;
    conn.execute(
        "DELETE FROM custom_account_tokens WHERE NOT EXISTS(
            SELECT 1 FROM packages p WHERE p.uid=custom_account_tokens.caller_uid
            AND p.sha256=custom_account_tokens.caller_sha256
        ) OR NOT EXISTS(
            SELECT 1 FROM authenticator_owners o JOIN packages p ON p.package=o.package
            AND p.uid=o.uid AND p.signers=o.signers WHERE o.uid=custom_account_tokens.owner_uid
            AND o.type=custom_account_tokens.type AND p.sha256=custom_account_tokens.owner_sha256
        )",
        [],
    )?;

    let acc_type = obj["type"].as_str().unwrap_or("");
    let acc_name = obj["name"].as_str().unwrap_or("");
    let key = obj["key"].as_str().unwrap_or("");
    let action = obj["action"].as_str().unwrap_or("");

    if action == "prepare_custom_token" {
        let row: Option<(String, i64)> = if custom {
            conn.query_row(
                "SELECT token, expires_ms FROM custom_account_tokens
                 WHERE owner_uid=? AND type=? AND name=? AND caller_uid=? AND caller_sha256=? AND key=? AND owner_sha256=?",
                rusqlite::params![
                    owner_uid,
                    acc_type,
                    acc_name,
                    caller_uid,
                    caller_sha256,
                    key,
                    owner_sha256
                ],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
        } else {
            None
        };
        let (token_val, exp_val) = match row {
            Some((t, e)) => (Value::String(t), Value::Number(e.into())),
            None => (Value::Null, Value::Null),
        };
        return Ok(json!({
            "owner_uid": owner_uid,
            "owner_sha256": owner_sha256,
            "revision": revision,
            "custom_tokens": custom,
            "token": token_val,
            "expires_ms": exp_val,
        }));
    }

    let expected_uid = obj["expected_uid"].as_i64().unwrap_or(-1);
    let expected_sha = obj["expected_sha256"].as_str().unwrap_or("");
    let req_rev = obj["revision"].as_str().unwrap_or("");
    let expires_ms = obj["expires_ms"].as_i64().unwrap_or(-1);

    if !custom
        || expected_uid != owner_uid
        || expected_sha != owner_sha256
        || req_rev != revision
        || expires_ms <= now
    {
        return Ok(Value::Bool(false));
    }

    let account_exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM accounts WHERE owner_uid=? AND type=? AND name=?",
            rusqlite::params![owner_uid, acc_type, acc_name],
            |r| r.get(0),
        )
        .optional()?;
    if account_exists.is_none() {
        return Ok(Value::Bool(false));
    }

    let existing: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM custom_account_tokens
             WHERE owner_uid=? AND type=? AND name=? AND caller_uid=? AND caller_sha256=? AND key=?",
            rusqlite::params![
                owner_uid,
                acc_type,
                acc_name,
                caller_uid,
                caller_sha256,
                key
            ],
            |r| r.get(0),
        )
        .optional()?;
    if existing.is_none() {
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM custom_account_tokens", [], |r| {
            r.get(0)
        })?;
        if count >= MAX_CUSTOM_TOKENS_GLOBAL {
            return Ok(Value::Bool(false));
        }
    }

    let tok_val = obj["value"].as_str().unwrap_or("");
    conn.execute(
        "INSERT OR REPLACE INTO custom_account_tokens VALUES(?,?,?,?,?,?,?,?,?)",
        rusqlite::params![
            owner_uid,
            acc_type,
            acc_name,
            caller_uid,
            caller_sha256,
            key,
            owner_sha256,
            tok_val,
            expires_ms
        ],
    )?;
    invalidate_revision(conn, owner_uid, acc_type, false)?;
    Ok(Value::Bool(true))
}

/// Host-authenticated account store over `PackageRegistry` SQLite tables.
pub struct AccountStore<'a> {
    registry: &'a PackageRegistry,
}

impl<'a> AccountStore<'a> {
    pub fn new(registry: &'a PackageRegistry) -> Self {
        Self { registry }
    }

    /// Executes one of the 15 `account_operation` actions (`package_registry.py:527-648`).
    pub fn operate(&self, caller_uid: i64, caller_sha256: &str, request: &Value) -> Result<Value> {
        validate_request(request)?;
        let obj = request.as_object().ok_or_else(|| {
            BrokerError::InvalidArgument("Invalid account operation fields".to_owned())
        })?;
        let action = obj["action"].as_str().unwrap_or("");

        if matches!(action, "list" | "snapshot") {
            return self
                .registry
                .with_tx(|tx| Self::operate_read_tx(tx, caller_uid, caller_sha256, obj, action))
                .map_err(BrokerError::from);
        }

        self.registry
            .with_immediate_tx(|tx| {
                Self::operate_write_tx(tx, caller_uid, caller_sha256, obj, action)
            })
            .map_err(BrokerError::from)
    }

    fn operate_read_tx(
        tx: &rusqlite::Transaction<'_>,
        caller_uid: i64,
        caller_sha256: &str,
        obj: &Map<String, Value>,
        action: &str,
    ) -> shiraz_registry::Result<Value> {
        let caller = fetch_pkg_by_uid(tx, caller_uid)
            .map_err(to_reg_err)?
            .ok_or_else(|| {
                shiraz_registry::RegistryError::Permission(
                    "Caller package generation changed".to_owned(),
                )
            })?;
        if caller.sha256 != caller_sha256 {
            return Err(shiraz_registry::RegistryError::Permission(
                "Caller package generation changed".to_owned(),
            ));
        }
        if !app_enabled(&caller.manifest).map_err(to_reg_err)? {
            return Err(shiraz_registry::RegistryError::Permission(
                "Caller package disabled".to_owned(),
            ));
        }
        let filter_type = obj.get("type").and_then(Value::as_str);
        let mut stmt = tx.prepare(
            "SELECT a.name, a.type, p.manifest FROM accounts a
             JOIN authenticator_owners o ON a.owner_uid=o.uid AND a.type=o.type
             JOIN packages p ON p.package=o.package AND p.uid=o.uid AND p.signers=o.signers
             WHERE o.signers=? AND (? IS NULL OR a.type=?) ORDER BY a.type, a.name",
        )?;
        let mut rows = stmt.query(rusqlite::params![caller.signers, filter_type, filter_type])?;
        let mut result = Vec::new();
        while let Some(row) = rows.next()? {
            let name: String = row.get(0)?;
            let kind: String = row.get(1)?;
            let manifest_raw: String = row.get(2)?;
            let manifest: Value = serde_json::from_str(&manifest_raw)?;
            if app_enabled(&manifest).map_err(to_reg_err)? {
                result.push(json!({"name": name, "type": kind}));
            }
        }
        if result.len() > 1024
            || serde_json::to_vec(&json!({"ok": true, "result": &result}))?.len()
                > MAX_BROKER_REPLY_BYTES
        {
            return Err(shiraz_registry::RegistryError::InvalidArgument(
                "Account enumeration reply limit".to_owned(),
            ));
        }
        if action == "snapshot" {
            let rev: Option<String> = tx
                .query_row(
                    "SELECT revision FROM account_change_revisions WHERE signers=?",
                    [&caller.signers],
                    |r| r.get(0),
                )
                .optional()?;
            let stamp = to_python_compact_json_ascii(&json!([rev.unwrap_or_default(), &result]))
                .map_err(to_reg_err)?;
            let digest = Sha256Hasher::digest(stamp.as_bytes());
            return Ok(json!({
                "revision": format_lower_hex(&digest),
                "accounts": result,
            }));
        }
        Ok(Value::Array(result))
    }

    fn operate_write_tx(
        tx: &rusqlite::Transaction<'_>,
        caller_uid: i64,
        caller_sha256: &str,
        obj: &Map<String, Value>,
        action: &str,
    ) -> shiraz_registry::Result<Value> {
        let caller = fetch_pkg_by_uid(tx, caller_uid)
            .map_err(to_reg_err)?
            .ok_or_else(|| {
                shiraz_registry::RegistryError::Permission(
                    "Caller package generation changed".to_owned(),
                )
            })?;
        if caller.sha256 != caller_sha256 {
            return Err(shiraz_registry::RegistryError::Permission(
                "Caller package generation changed".to_owned(),
            ));
        }
        if !app_enabled(&caller.manifest).map_err(to_reg_err)? {
            return Err(shiraz_registry::RegistryError::Permission(
                "Caller package disabled".to_owned(),
            ));
        }

        let acc_type = obj["type"].as_str().unwrap_or("");
        let owner: Option<(String, i64, String)> = tx
            .query_row(
                "SELECT package, uid, signers FROM authenticator_owners WHERE type=?",
                [acc_type],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((o_pkg, o_uid, o_signers)) = owner else {
            return Err(shiraz_registry::RegistryError::Permission(
                "Caller does not manage this account type".to_owned(),
            ));
        };
        if caller.signers != o_signers {
            return Err(shiraz_registry::RegistryError::Permission(
                "Caller does not manage this account type".to_owned(),
            ));
        }
        let current = fetch_pkg_by_name(tx, &o_pkg)
            .map_err(to_reg_err)?
            .ok_or_else(|| {
                shiraz_registry::RegistryError::Permission(
                    "Authenticator owner unavailable".to_owned(),
                )
            })?;
        if current.uid != o_uid || current.signers != o_signers {
            return Err(shiraz_registry::RegistryError::Permission(
                "Authenticator owner unavailable".to_owned(),
            ));
        }
        if !app_enabled(&current.manifest).map_err(to_reg_err)? {
            return Err(shiraz_registry::RegistryError::Permission(
                "Authenticator owner disabled".to_owned(),
            ));
        }

        let revision = token_revision(tx, o_uid, acc_type, &current.sha256).map_err(to_reg_err)?;

        if matches!(
            action,
            "prepare_token" | "commit_token" | "prepare_custom_token" | "commit_custom_token"
        ) {
            let descriptors: Vec<&Value> = current
                .manifest
                .get("authenticators")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter(|item| item.get("type").and_then(Value::as_str) == Some(acc_type))
                        .collect()
                })
                .unwrap_or_default();
            if descriptors.len() != 1 {
                return Err(shiraz_registry::RegistryError::Permission(
                    "Authenticator descriptor unavailable".to_owned(),
                ));
            }
            let custom = descriptors[0]
                .get("custom_tokens")
                .and_then(Value::as_bool)
                .unwrap_or(false);

            if matches!(action, "prepare_custom_token" | "commit_custom_token") {
                return custom_token_operation(
                    tx,
                    o_uid,
                    &current.sha256,
                    caller_uid,
                    caller_sha256,
                    &revision,
                    custom,
                    obj,
                )
                .map_err(to_reg_err);
            }
            if action == "prepare_token" {
                let token = if custom {
                    Value::Null
                } else {
                    let mut sub = obj.clone();
                    sub.insert("action".to_owned(), Value::String("get_token".to_owned()));
                    operate(tx, o_uid, &sub).map_err(to_reg_err)?
                };
                return Ok(json!({
                    "owner_uid": o_uid,
                    "owner_sha256": current.sha256,
                    "revision": revision,
                    "custom_tokens": custom,
                    "token": token,
                }));
            }
            // commit_token
            let expected_uid = obj["expected_uid"].as_i64().unwrap_or(-1);
            let expected_sha = obj["expected_sha256"].as_str().unwrap_or("");
            let req_rev = obj["revision"].as_str().unwrap_or("");
            if custom
                || expected_uid != o_uid
                || expected_sha != current.sha256
                || req_rev != revision
            {
                return Ok(Value::Bool(false));
            }
            let exists: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM accounts WHERE owner_uid=? AND type=? AND name=?",
                    rusqlite::params![o_uid, acc_type, obj["name"].as_str().unwrap_or("")],
                    |r| r.get(0),
                )
                .optional()?;
            if exists.is_none() {
                return Ok(Value::Bool(false));
            }
            let mut sub = Map::new();
            sub.insert("action".to_owned(), Value::String("set_token".to_owned()));
            sub.insert("name".to_owned(), obj["name"].clone());
            sub.insert("type".to_owned(), obj["type"].clone());
            sub.insert("key".to_owned(), obj["key"].clone());
            sub.insert("value".to_owned(), obj["value"].clone());
            operate(tx, o_uid, &sub).map_err(to_reg_err)?;
            return Ok(Value::Bool(true));
        }

        let result = operate(tx, o_uid, obj).map_err(to_reg_err)?;
        if matches!(action, "add" | "remove") && result == Value::Bool(true) {
            let new_rev = random_hex_16().map_err(to_reg_err)?;
            tx.execute(
                "INSERT OR REPLACE INTO account_change_revisions VALUES(?,?)",
                rusqlite::params![caller.signers, new_rev],
            )?;
        }
        Ok(result)
    }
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

/// Callback predicate checked by `AccountWatch` under broker state without circular dependency.
pub type WatchStateCheck = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// Session-owned account change revision watcher (`account_watch.py`).
pub struct AccountWatch {
    stopped: Arc<AtomicBool>,
    stop_notify: Arc<Notify>,
    shutdown_fd_raw: Arc<Mutex<Option<StdUnixStream>>>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl AccountWatch {
    pub const LIMIT: usize = ACCOUNT_WATCH_LIMIT;

    /// Spawns the async `AccountWatch` task. Caller keeps `guest` FD and drops it after sending.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        handle: &tokio::runtime::Handle,
        registry: PackageRegistry,
        identity: Identity,
        host_stream: StdUnixStream,
        initial_revision: String,
        broker_ready: Arc<Notify>,
        is_active: WatchStateCheck,
        on_exit: Arc<dyn Fn(u64) + Send + Sync>,
        watch_id: u64,
    ) -> Result<Arc<Self>> {
        let shutdown_copy = crate::ipc::dup_std_stream(&host_stream)?;
        let _rt = handle.enter();
        let tokio_stream = into_tokio_stream(host_stream)?;
        let stopped = Arc::new(AtomicBool::new(false));
        let stop_notify = Arc::new(Notify::new());
        let shutdown_fd_raw = Arc::new(Mutex::new(Some(shutdown_copy)));

        let stopped_bg = Arc::clone(&stopped);
        let stop_notify_bg = Arc::clone(&stop_notify);
        let task = handle.spawn(async move {
            let mut revision = initial_revision;
            let mut buf = [0u8; 1];
            loop {
                if stopped_bg.load(Ordering::Acquire) {
                    break;
                }
                // Notice endpoint is receive-only for guest; EOF or any inbound bytes revoke it.
                match tokio_stream.try_read(&mut buf) {
                    Ok(_) => break,
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(_) => break,
                }
                if !is_active(&identity.package) {
                    break;
                }
                let reg = registry.clone();
                let uid = i64::from(identity.uid);
                let sha = identity.sha256.clone();
                let snap_res = tokio::task::spawn_blocking(move || {
                    AccountStore::new(&reg).operate(uid, &sha, &json!({"action": "snapshot"}))
                })
                .await;
                let next_rev = match snap_res {
                    Ok(Ok(val)) => match val.get("revision").and_then(Value::as_str) {
                        Some(r) => r.to_owned(),
                        None => break,
                    },
                    _ => break,
                };
                if next_rev == revision {
                    tokio::select! {
                        _ = stop_notify_bg.notified() => break,
                        _ = tokio_stream.readable() => {
                            // Peer wrote bytes or closed socket.
                            match tokio_stream.try_read(&mut buf) {
                                Ok(_) => break,
                                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => continue,
                                Err(_) => break,
                            }
                        }
                        _ = broker_ready.notified() => continue,
                        _ = tokio::time::sleep(Duration::from_secs(1)) => continue,
                    }
                }
                revision = next_rev;
                if write_packet_async(&tokio_stream, &json!({"revision": &revision}), &[])
                    .await
                    .is_err()
                {
                    break;
                }
            }
            stopped_bg.store(true, Ordering::Release);
            shutdown_fd(tokio_stream.as_fd());
            drop(tokio_stream);
            on_exit(watch_id);
        });

        Ok(Arc::new(Self {
            stopped,
            stop_notify,
            shutdown_fd_raw,
            task: Mutex::new(Some(task)),
        }))
    }

    pub async fn close(&self) -> Result<()> {
        self.stopped.store(true, Ordering::Release);
        if let Some(s) = self.shutdown_fd_raw.lock().await.take() {
            shutdown_fd(s.as_fd());
        }
        self.stop_notify.notify_waiters();
        let handle = self.task.lock().await.take();
        if let Some(h) = handle {
            match tokio::time::timeout(Duration::from_secs(12), h).await {
                Ok(_) => {}
                Err(_) => {
                    return Err(BrokerError::Runtime(
                        "Account watch did not stop".to_owned(),
                    ));
                }
            }
        }
        Ok(())
    }
}
