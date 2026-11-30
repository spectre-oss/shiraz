// SPDX-License-Identifier: GPL-3.0-only
//! SQLite `PackageRegistry` connection management, schema constants, and manifest helpers.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use shiraz_apk::Manifest;
use shiraz_platform::PlatformError;
use shiraz_platform::lock::ensure_private_dir;

use crate::descriptors::{AuthenticatorDescriptor, SyncAdapterDescriptor};
use crate::error::{RegistryError, Result};
use crate::migrations;

pub const REGISTRY_SCHEMA_VERSION: i32 = 20;
pub const MAX_BROKER_REPLY_BYTES: usize = 60_000;
pub const MAX_STREAM_METADATA_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_QUERY_RECORDS: usize = 256;

/// Persistent SQLite-backed Android package identity and policy registry (`user_version = 20`).
#[derive(Clone)]
pub struct PackageRegistry {
    root: PathBuf,
    objects: PathBuf,
    leases: PathBuf,
    db_path: PathBuf,
    conn_pool: Arc<Mutex<Option<(u64, u64, Connection)>>>,
}

impl std::fmt::Debug for PackageRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PackageRegistry")
            .field("root", &self.root)
            .field("objects", &self.objects)
            .field("leases", &self.leases)
            .field("db_path", &self.db_path)
            .finish()
    }
}

fn file_dev_ino(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::symlink_metadata(path).ok()?;
        Some((meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let meta = std::fs::symlink_metadata(path).ok()?;
        Some((0, meta.len()))
    }
}

/// Enrolled manifest wrapper combining `shiraz_apk::Manifest` with optional descriptor arrays.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrolledManifest {
    #[serde(flatten)]
    pub manifest: Manifest,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub authenticators: Vec<AuthenticatorDescriptor>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sync_adapters: Vec<SyncAdapterDescriptor>,
}

/// Row loaded from the `packages` table.
#[derive(Debug, Clone)]
pub struct PackageRow {
    pub package: String,
    pub uid: i64,
    pub version: i64,
    pub sha256: String,
    pub signers: String,
    pub manifest: Value,
}

impl PackageRegistry {
    /// Opens (or creates) a `PackageRegistry` at `root`, validating `0o700` private directories,
    /// running forward migrations (`0..=20` -> `20`), boot reconciliation, and owner reconciliation.
    pub fn open(root: impl AsRef<Path>) -> Result<Self> {
        let root_path = root.as_ref().to_path_buf();
        ensure_private_dir(&root_path).map_err(|err| match err {
            PlatformError::InsecureDirectory(_) => {
                RegistryError::Format("Package registry must be a private directory".to_owned())
            }
            other => RegistryError::Platform(other),
        })?;

        let objects = root_path.join("apks");
        ensure_private_dir(&objects).map_err(|err| match err {
            PlatformError::InsecureDirectory(_) => RegistryError::Format(
                "Package registry apks must be a private directory".to_owned(),
            ),
            other => RegistryError::Platform(other),
        })?;

        let leases = root_path.join("leases");
        ensure_private_dir(&leases).map_err(|err| match err {
            PlatformError::InsecureDirectory(_) => {
                RegistryError::Format("Package leases require a private directory".to_owned())
            }
            other => RegistryError::Platform(other),
        })?;

        let db_path = root_path.join("registry.sqlite");
        let registry = Self {
            root: root_path,
            objects,
            leases,
            db_path,
            conn_pool: Arc::new(Mutex::new(None)),
        };

        let mut conn = registry.connect()?;
        migrations::initialize_and_migrate(&mut conn)?;
        drop(conn);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::symlink_metadata(&registry.db_path)?
                .permissions()
                .mode()
                & 0o777;
            if mode != 0o600 {
                let perms = std::fs::Permissions::from_mode(0o600);
                std::fs::set_permissions(&registry.db_path, perms)?;
            }
        }

        Ok(registry)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn objects_dir(&self) -> &Path {
        &self.objects
    }

    pub fn leases_dir(&self) -> &Path {
        &self.leases
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    /// Opens a SQLite connection configured with exact `PackageRegistry` PRAGMAs
    /// (`foreign_keys = 0`, `journal_mode = delete`, `synchronous = 2`, `busy_timeout = 10000`).
    pub fn connect(&self) -> Result<Connection> {
        let conn = Connection::open_with_flags(
            &self.db_path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
        )?;
        conn.busy_timeout(Duration::from_secs(10))?;
        conn.pragma_update(None, "foreign_keys", false)?;
        let journal_mode: String = conn.pragma_query_value(None, "journal_mode", |r| r.get(0))?;
        if !journal_mode.eq_ignore_ascii_case("delete") {
            let _: String = conn.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0))?;
        }
        conn.pragma_update(None, "synchronous", 2i64)?;
        Ok(conn)
    }

    fn with_pooled_conn<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        let dev_ino = file_dev_ino(&self.db_path);
        let mut conn = {
            let mut guard = self.conn_pool.lock().unwrap_or_else(|e| e.into_inner());
            match guard.take() {
                Some((d, i, c)) if dev_ino == Some((d, i)) => c,
                _ => self.connect()?,
            }
        };
        let res = f(&mut conn);
        if res.is_ok()
            && let Some((d, i)) = file_dev_ino(&self.db_path)
        {
            let mut guard = self.conn_pool.lock().unwrap_or_else(|e| e.into_inner());
            if guard.is_none() {
                *guard = Some((d, i, conn));
            }
        }
        res
    }

    /// Runs `f` inside a `BEGIN` (deferred) transaction and commits on `Ok`.
    pub fn with_tx<T>(&self, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        self.with_pooled_conn(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
            let result = f(&tx)?;
            tx.commit()?;
            Ok(result)
        })
    }

    /// Runs `f` inside a `BEGIN IMMEDIATE` write transaction and commits on `Ok`.
    pub fn with_immediate_tx<T>(&self, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        self.with_pooled_conn(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let result = f(&tx)?;
            tx.commit()?;
            Ok(result)
        })
    }
}

/// Parses a boolean manifest flag (`"true"`, `"1"`, `true`, `"false"`, `"0"`, `false`, or `None` -> `default`).
pub fn parse_manifest_bool(val: Option<&Value>, default: bool) -> Result<bool> {
    match val {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(Value::String(s)) if s == "true" || s == "1" => Ok(true),
        Some(Value::String(s)) if s == "false" || s == "0" => Ok(false),
        _ => Err(RegistryError::Format(
            "Resource-based package flags require resolution".to_owned(),
        )),
    }
}

/// Computes the 64-bit composite Android version code `(version_code_major << 32) | version_code`.
pub fn manifest_version_code(manifest: &Value) -> Result<i64> {
    fn parse_part(manifest: &Value, key: &str) -> Result<i64> {
        let raw_val = manifest.get(key);
        let owned: String;
        let s = match raw_val {
            None | Some(Value::Null) => "0",
            Some(Value::String(text)) => {
                if text.is_empty() {
                    "0"
                } else {
                    text.as_str()
                }
            }
            Some(Value::Number(num)) => {
                owned = num.to_string();
                owned.as_str()
            }
            Some(_) => {
                return Err(RegistryError::Format("Invalid version code".to_owned()));
            }
        };
        let parsed = if let Some(hex) = s.strip_prefix("0x") {
            if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(RegistryError::Format("Invalid version code".to_owned()));
            }
            i64::from_str_radix(hex, 16)
                .map_err(|_| RegistryError::Format("Invalid version code".to_owned()))?
        } else {
            s.parse::<i64>()
                .map_err(|_| RegistryError::Format("Invalid version code".to_owned()))?
        };
        if !(0..=0x7FFF_FFFF).contains(&parsed) {
            return Err(RegistryError::Format(
                "Version code out of range".to_owned(),
            ));
        }
        Ok(parsed)
    }

    let major = parse_part(manifest, "version_code_major")?;
    let minor = parse_part(manifest, "version_code")?;
    Ok((major << 32) | minor)
}

pub(crate) fn is_lower_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub(crate) fn parse_package_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<PackageRow> {
    let manifest_str: String = row.get("manifest")?;
    let manifest: Value = serde_json::from_str(&manifest_str).map_err(|err| {
        rusqlite::Error::FromSqlConversionFailure(5, rusqlite::types::Type::Text, Box::new(err))
    })?;
    Ok(PackageRow {
        package: row.get("package")?,
        uid: row.get("uid")?,
        version: row.get("version")?,
        sha256: row.get("sha256")?,
        signers: row.get("signers")?,
        manifest,
    })
}

pub(crate) fn fetch_package_by_uid(conn: &Connection, uid: i64) -> Result<Option<PackageRow>> {
    conn.query_row(
        "SELECT package, uid, version, sha256, signers, manifest FROM packages WHERE uid=?",
        [uid],
        parse_package_row,
    )
    .optional()
    .map_err(RegistryError::from)
}

pub(crate) fn fetch_package_by_name(
    conn: &Connection,
    package: &str,
) -> Result<Option<PackageRow>> {
    conn.query_row(
        "SELECT package, uid, version, sha256, signers, manifest FROM packages WHERE package=?",
        [package],
        parse_package_row,
    )
    .optional()
    .map_err(RegistryError::from)
}

pub(crate) fn is_app_enabled(manifest: &Value) -> Result<bool> {
    parse_manifest_bool(manifest.get("application_enabled"), true)
}

pub(crate) fn authenticate_caller_tx(
    conn: &Connection,
    caller_uid: i64,
    caller_sha256: &str,
) -> Result<PackageRow> {
    let caller = fetch_package_by_uid(conn, caller_uid)?;
    let Some(caller) = caller else {
        return Err(RegistryError::Permission(
            "Caller package generation changed".to_owned(),
        ));
    };
    if caller.sha256 != caller_sha256 {
        return Err(RegistryError::Permission(
            "Caller package generation changed".to_owned(),
        ));
    }
    if !is_app_enabled(&caller.manifest)? {
        return Err(RegistryError::Permission(
            "Caller package disabled".to_owned(),
        ));
    }
    Ok(caller)
}

pub(crate) fn manifest_items<'a>(manifest: &'a Value, key: &str) -> &'a [Value] {
    manifest
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}
