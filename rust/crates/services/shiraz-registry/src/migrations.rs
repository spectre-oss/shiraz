// SPDX-License-Identifier: GPL-3.0-only
//! Idempotent forward SQLite schema initialization, `job_store`/`job_work` migrations,
//! and kernel `boot_id` / `CLOCK_BOOTTIME` reconciliation (`PRAGMA user_version = 20`).

#![forbid(unsafe_code)]

use std::collections::HashSet;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use shiraz_wire::job_definition::JobDefinition;

use crate::descriptors::{
    authenticator_owners_reconciled_tx, reconcile_authenticator_owners_tx,
    reconcile_sync_adapter_owners_tx, sync_adapter_owners_reconciled_tx,
};
use crate::error::{RegistryError, Result};
use crate::schema::REGISTRY_SCHEMA_VERSION;

const EXPECTED_TABLES: &[&str] = &[
    "packages",
    "permissions",
    "retired_uids",
    "authenticator_owners",
    "sync_adapter_owners",
    "accounts",
    "account_token_revisions",
    "custom_account_tokens",
    "account_change_revisions",
    "persisted_jobs",
    "persisted_job_claims",
    "job_recovery",
    "job_boot_state",
    "job_work_drains",
    "job_work_items",
    "pending_intent_tokens",
    "pending_sync_requests",
    "sync_request_claims",
    "sync_request_schedule",
];

const EXPECTED_TRIGGERS: &[&str] = &[
    "job_work_replace",
    "job_work_delete",
    "job_work_generation",
    "job_work_release",
    "job_work_drain_release",
];

const BASE_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS packages(
    package TEXT PRIMARY KEY, uid INTEGER UNIQUE NOT NULL,
    version INTEGER NOT NULL, sha256 TEXT NOT NULL,
    signers TEXT NOT NULL, manifest TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS permissions(
    name TEXT PRIMARY KEY, owner TEXT NOT NULL, protection INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS retired_uids(uid INTEGER PRIMARY KEY);
CREATE TABLE IF NOT EXISTS authenticator_owners(
    type TEXT PRIMARY KEY, package TEXT NOT NULL, uid INTEGER NOT NULL, signers TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS sync_adapter_owners(
    authority TEXT NOT NULL, account_type TEXT NOT NULL,
    package TEXT NOT NULL, uid INTEGER NOT NULL, signers TEXT NOT NULL,
    PRIMARY KEY(authority,account_type));
CREATE TABLE IF NOT EXISTS accounts(
    owner_uid INTEGER NOT NULL, type TEXT NOT NULL, name TEXT NOT NULL,
    password TEXT, userdata TEXT NOT NULL, tokens TEXT NOT NULL,
    PRIMARY KEY(owner_uid,type,name));
CREATE TABLE IF NOT EXISTS account_token_revisions(
    owner_uid INTEGER NOT NULL,type TEXT NOT NULL,apk_sha256 TEXT NOT NULL,
    revision TEXT NOT NULL,PRIMARY KEY(owner_uid,type));
CREATE TABLE IF NOT EXISTS custom_account_tokens(
    owner_uid INTEGER NOT NULL,type TEXT NOT NULL,name TEXT NOT NULL,
    caller_uid INTEGER NOT NULL,caller_sha256 TEXT NOT NULL,key TEXT NOT NULL,
    owner_sha256 TEXT NOT NULL,token TEXT NOT NULL,expires_ms INTEGER NOT NULL,
    PRIMARY KEY(owner_uid,type,name,caller_uid,caller_sha256,key));
CREATE TABLE IF NOT EXISTS account_change_revisions(
    signers TEXT PRIMARY KEY, revision TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS persisted_jobs(
    owner_uid INTEGER NOT NULL, job_id INTEGER NOT NULL,
    apk_sha256 TEXT NOT NULL, revision TEXT NOT NULL,
    scheduled_at_ms INTEGER NOT NULL, definition TEXT NOT NULL,
    PRIMARY KEY(owner_uid,job_id));
CREATE TABLE IF NOT EXISTS persisted_job_claims(
    owner_uid INTEGER NOT NULL, job_id INTEGER NOT NULL,
    apk_sha256 TEXT NOT NULL, revision TEXT NOT NULL, token TEXT NOT NULL,
    PRIMARY KEY(owner_uid,job_id));
CREATE TABLE IF NOT EXISTS pending_intent_tokens(
    token TEXT PRIMARY KEY, owner_uid INTEGER NOT NULL,
    owner_sha256 TEXT NOT NULL, package TEXT NOT NULL,
    kind INTEGER NOT NULL, request_code INTEGER NOT NULL,
    flags INTEGER NOT NULL, filter_hash TEXT NOT NULL, payload BLOB NOT NULL,
    UNIQUE(owner_uid,kind,request_code,flags,filter_hash));
CREATE TABLE IF NOT EXISTS pending_sync_requests(
    request_id TEXT PRIMARY KEY, caller_uid INTEGER NOT NULL, payload TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS sync_request_claims(
    request_id TEXT PRIMARY KEY, token TEXT NOT NULL, service TEXT NOT NULL,
    account TEXT NOT NULL, parallel INTEGER NOT NULL, rerun INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS sync_request_schedule(
    request_id TEXT PRIMARY KEY, attempts INTEGER NOT NULL,
    not_before_ms INTEGER NOT NULL, suspended INTEGER NOT NULL);
"#;

const JOB_WORK_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS job_work_drains(token TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS job_work_items(
    work_id INTEGER PRIMARY KEY AUTOINCREMENT, owner_uid INTEGER NOT NULL,
    job_id INTEGER NOT NULL, payload BLOB NOT NULL,
    deliveries INTEGER NOT NULL DEFAULT 0, delivery_token TEXT);
CREATE INDEX IF NOT EXISTS job_work_owner ON job_work_items(owner_uid,job_id,work_id);
CREATE TRIGGER IF NOT EXISTS job_work_replace BEFORE INSERT ON persisted_jobs
    BEGIN DELETE FROM job_work_items WHERE owner_uid=NEW.owner_uid AND job_id=NEW.job_id; END;
CREATE TRIGGER IF NOT EXISTS job_work_delete AFTER DELETE ON persisted_jobs
    BEGIN DELETE FROM job_work_items WHERE owner_uid=OLD.owner_uid AND job_id=OLD.job_id; END;
CREATE TRIGGER IF NOT EXISTS job_work_generation AFTER UPDATE OF apk_sha256 ON persisted_jobs
    WHEN NEW.apk_sha256 != OLD.apk_sha256
    BEGIN DELETE FROM job_work_items WHERE owner_uid=OLD.owner_uid AND job_id=OLD.job_id; END;
CREATE TRIGGER IF NOT EXISTS job_work_release AFTER DELETE ON persisted_job_claims
    BEGIN UPDATE job_work_items SET delivery_token=NULL
    WHERE owner_uid=OLD.owner_uid AND job_id=OLD.job_id AND delivery_token=OLD.token; END;
CREATE TRIGGER IF NOT EXISTS job_work_drain_release AFTER DELETE ON persisted_job_claims
    BEGIN DELETE FROM job_work_drains WHERE token=OLD.token; END;
"#;

fn try_fast_read_only_verify(conn: &mut Connection) -> Result<bool> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;
    let incoming_version: i32 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if !(0..=REGISTRY_SCHEMA_VERSION).contains(&incoming_version) {
        return Err(RegistryError::Format(
            "Unsupported package registry schema".to_owned(),
        ));
    }
    if incoming_version != REGISTRY_SCHEMA_VERSION {
        return Ok(false);
    }

    let mut tables = HashSet::new();
    let mut indexes = HashSet::new();
    let mut triggers = HashSet::new();
    {
        let mut stmt =
            tx.prepare("SELECT type, name FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let kind: String = row.get(0)?;
            let name: String = row.get(1)?;
            match kind.as_str() {
                "table" => {
                    tables.insert(name);
                }
                "index" => {
                    indexes.insert(name);
                }
                "trigger" => {
                    triggers.insert(name);
                }
                _ => {}
            }
        }
    }
    if !EXPECTED_TABLES.iter().all(|t| tables.contains(*t))
        || !indexes.contains("job_work_owner")
        || !EXPECTED_TRIGGERS.iter().all(|t| triggers.contains(*t))
    {
        return Ok(false);
    }

    let mut job_cols = HashSet::new();
    {
        let mut stmt = tx.prepare("PRAGMA table_info(persisted_jobs)")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            job_cols.insert(row.get::<_, String>(1)?);
        }
    }
    for col in [
        "next_run_at_ms",
        "attempts",
        "next_run_elapsed_ms",
        "deadline_elapsed_ms",
    ] {
        if !job_cols.contains(col) {
            return Ok(false);
        }
    }
    let has_null_next_run: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM persisted_jobs WHERE next_run_at_ms IS NULL LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if has_null_next_run.is_some() {
        return Ok(false);
    }

    let identity = current_boot_identity()?;
    let previous: Option<String> = tx
        .query_row(
            "SELECT identity FROM job_boot_state WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let Some(prev) = previous else {
        return Ok(false);
    };
    validate_uuid_lower_nonzero(&prev, "Invalid recorded job boot identity")?;
    if prev != identity {
        return Ok(false);
    }

    for row in &load_persisted_jobs(&tx)? {
        validate_job_record(row)?;
    }

    if !authenticator_owners_reconciled_tx(&tx)? || !sync_adapter_owners_reconciled_tx(&tx)? {
        return Ok(false);
    }

    drop(tx);
    Ok(true)
}

/// Validates `PRAGMA user_version` (`0..=20`) and migrates the database to schema version 20.
pub(crate) fn initialize_and_migrate(conn: &mut Connection) -> Result<()> {
    if try_fast_read_only_verify(conn)? {
        return Ok(());
    }

    let incoming_version: i32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if !(0..=REGISTRY_SCHEMA_VERSION).contains(&incoming_version) {
        return Err(RegistryError::Format(
            "Unsupported package registry schema".to_owned(),
        ));
    }

    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

    tx.execute_batch(BASE_DDL)?;
    job_store_migrate(&tx)?;
    tx.execute_batch(JOB_WORK_DDL)?;
    reconcile_boot(&tx, incoming_version)?;
    reconcile_authenticator_owners_tx(&tx)?;
    reconcile_sync_adapter_owners_tx(&tx)?;
    tx.pragma_update(None, "user_version", REGISTRY_SCHEMA_VERSION)?;

    tx.commit()?;
    Ok(())
}

fn initial_delay(def: &JobDefinition) -> i64 {
    if def.interval_ms != 0 {
        def.interval_ms - def.flex_ms
    } else if let Some(deadline) = def.deadline_ms {
        def.minimum_latency_ms.min(deadline)
    } else {
        def.minimum_latency_ms
    }
}

fn job_store_migrate(conn: &Connection) -> Result<()> {
    conn.execute(
        "CREATE TABLE IF NOT EXISTS job_recovery (token TEXT PRIMARY KEY, device INTEGER NOT NULL, inode INTEGER NOT NULL)",
        [],
    )?;
    let mut stmt = conn.prepare("PRAGMA table_info(persisted_jobs)")?;
    let mut columns = HashSet::new();
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        columns.insert(name);
    }
    drop(rows);
    drop(stmt);

    if !columns.contains("next_run_at_ms") {
        conn.execute(
            "ALTER TABLE persisted_jobs ADD COLUMN next_run_at_ms INTEGER",
            [],
        )?;
    }
    if !columns.contains("attempts") {
        conn.execute(
            "ALTER TABLE persisted_jobs ADD COLUMN attempts INTEGER NOT NULL DEFAULT 0",
            [],
        )?;
    }
    for name in ["next_run_elapsed_ms", "deadline_elapsed_ms"] {
        if !columns.contains(name) {
            let sql = format!("ALTER TABLE persisted_jobs ADD COLUMN {name} INTEGER");
            conn.execute(&sql, [])?;
        }
    }

    let mut stmt = conn.prepare(
        "SELECT owner_uid, job_id, scheduled_at_ms, definition FROM persisted_jobs WHERE next_run_at_ms IS NULL",
    )?;
    let mut pending = Vec::new();
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        pending.push((
            row.get::<_, i64>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, String>(3)?,
        ));
    }
    drop(rows);
    drop(stmt);

    for (owner_uid, job_id, scheduled_at_ms, def_raw) in pending {
        let def = JobDefinition::decode_json(def_raw.as_bytes())?;
        if scheduled_at_ms < 0 {
            return Err(RegistryError::InvalidArgument(
                "Invalid job integer".to_owned(),
            ));
        }
        let next_run = scheduled_at_ms.saturating_add(initial_delay(&def));
        conn.execute(
            "UPDATE persisted_jobs SET next_run_at_ms=? WHERE owner_uid=? AND job_id=?",
            rusqlite::params![next_run, owner_uid, job_id],
        )?;
    }
    Ok(())
}

fn validate_uuid_lower_nonzero(raw: &str, err_msg: &str) -> Result<String> {
    if raw.len() != 36 {
        return Err(RegistryError::InvalidArgument(err_msg.to_owned()));
    }
    let bytes = raw.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if matches!(idx, 8 | 13 | 18 | 23) {
            if b != b'-' {
                return Err(RegistryError::InvalidArgument(err_msg.to_owned()));
            }
        } else if !matches!(b, b'0'..=b'9' | b'a'..=b'f') {
            return Err(RegistryError::InvalidArgument(err_msg.to_owned()));
        }
    }
    if raw == "00000000-0000-0000-0000-000000000000" {
        return Err(RegistryError::InvalidArgument(err_msg.to_owned()));
    }
    Ok(raw.to_owned())
}

/// Reads the kernel boot identity (`boot_id` on Linux, `kern.bootsessionuuid` on Darwin).
pub fn current_boot_identity() -> Result<String> {
    #[cfg(target_os = "linux")]
    let raw = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?;

    #[cfg(target_os = "macos")]
    let raw = {
        let output = std::process::Command::new("/usr/sbin/sysctl")
            .args(["-n", "kern.bootsessionuuid"])
            .output()?;
        if !output.status.success() {
            return Err(RegistryError::Format(
                "Failed to read Darwin kern.bootsessionuuid".to_owned(),
            ));
        }
        String::from_utf8(output.stdout).map_err(|_| {
            RegistryError::InvalidArgument("Invalid kernel boot identity".to_owned())
        })?
    };

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let raw: String = {
        return Err(RegistryError::Format(
            "Shared jobs require a supported kernel boot identity".to_owned(),
        ));
    };

    let normalized = raw.trim().to_ascii_lowercase();
    validate_uuid_lower_nonzero(&normalized, "Invalid kernel boot identity")
}

#[derive(Debug, Clone, Copy)]
struct ClockSample {
    wall_ms: i64,
    elapsed_ms: i64,
}

impl ClockSample {
    fn restore_target(self, wall_target_ms: i64) -> Result<i64> {
        if wall_target_ms < 0 {
            return Err(RegistryError::InvalidArgument(
                "Invalid job integer".to_owned(),
            ));
        }
        let delta = i128::from(wall_target_ms) - i128::from(self.wall_ms);
        let remaining = delta.max(0);
        let restored = (i128::from(self.elapsed_ms) + remaining).min(i128::from(i64::MAX));
        Ok(restored as i64)
    }
}

fn elapsed_clock_ms() -> Result<i64> {
    #[cfg(target_os = "linux")]
    let ts = rustix::time::clock_gettime(rustix::time::ClockId::Boottime);
    #[cfg(target_os = "macos")]
    let ts = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    return Err(RegistryError::Format(
        "Shared jobs require a supported elapsed clock".to_owned(),
    ));

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let nanos = i128::from(ts.tv_sec) * 1_000_000_000 + i128::from(ts.tv_nsec);
        if nanos < 0 {
            return Err(RegistryError::InvalidArgument(
                "Invalid host elapsed clock".to_owned(),
            ));
        }
        let ms = nanos / 1_000_000;
        if ms > i128::from(i64::MAX) {
            return Err(RegistryError::InvalidArgument(
                "Invalid host elapsed clock".to_owned(),
            ));
        }
        Ok(ms as i64)
    }
}

fn sample_job_clock() -> Result<ClockSample> {
    for _ in 0..3 {
        let before = elapsed_clock_ms()?;
        let wall_dur = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| RegistryError::InvalidArgument("Invalid host wall clock".to_owned()))?;
        let wall_ms_u128 = wall_dur.as_millis();
        if wall_ms_u128 > u128::from(i64::MAX as u64) {
            return Err(RegistryError::InvalidArgument(
                "Invalid host wall clock".to_owned(),
            ));
        }
        let wall_ms = wall_ms_u128 as i64;
        let after = elapsed_clock_ms()?;
        if after < before {
            return Err(RegistryError::Format(
                "Elapsed clock moved backwards".to_owned(),
            ));
        }
        if after - before <= 100 {
            return Ok(ClockSample {
                wall_ms,
                elapsed_ms: after,
            });
        }
    }
    Err(RegistryError::Format(
        "Cannot obtain bounded job clock sample".to_owned(),
    ))
}

struct PersistedJobRow {
    owner_uid: i64,
    job_id: i64,
    scheduled_at_ms: i64,
    definition: String,
    next_run_at_ms: Option<i64>,
    attempts: i64,
    next_run_elapsed_ms: Option<i64>,
    deadline_elapsed_ms: Option<i64>,
}

fn load_persisted_jobs(conn: &Connection) -> Result<Vec<PersistedJobRow>> {
    let mut stmt = conn.prepare(
        "SELECT owner_uid, job_id, scheduled_at_ms, definition, next_run_at_ms, attempts, next_run_elapsed_ms, deadline_elapsed_ms FROM persisted_jobs",
    )?;
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(PersistedJobRow {
            owner_uid: row.get(0)?,
            job_id: row.get(1)?,
            scheduled_at_ms: row.get(2)?,
            definition: row.get(3)?,
            next_run_at_ms: row.get(4)?,
            attempts: row.get(5)?,
            next_run_elapsed_ms: row.get(6)?,
            deadline_elapsed_ms: row.get(7)?,
        });
    }
    Ok(out)
}

fn validate_job_record(row: &PersistedJobRow) -> Result<()> {
    let def = JobDefinition::decode_json(row.definition.as_bytes())?;
    if !(0..=i64::from(i32::MAX)).contains(&row.attempts) {
        return Err(RegistryError::InvalidArgument(
            "Invalid job integer".to_owned(),
        ));
    }
    let expected_deadline = row.attempts == 0 && def.deadline_ms.is_some();
    if row.deadline_elapsed_ms.is_some() != expected_deadline {
        return Err(RegistryError::InvalidArgument(
            "Invalid persisted job deadline state".to_owned(),
        ));
    }
    if row.scheduled_at_ms < 0
        || row.next_run_at_ms.is_none_or(|v| v < 0)
        || row.next_run_elapsed_ms.is_none_or(|v| v < 0)
        || row.deadline_elapsed_ms.is_some_and(|v| v < 0)
    {
        return Err(RegistryError::InvalidArgument(
            "Invalid job integer".to_owned(),
        ));
    }
    Ok(())
}

fn reconcile_boot(conn: &Connection, incoming_version: i32) -> Result<()> {
    let identity = current_boot_identity()?;
    conn.execute(
        "CREATE TABLE IF NOT EXISTS job_boot_state (singleton INTEGER PRIMARY KEY CHECK(singleton=1), identity TEXT NOT NULL)",
        [],
    )?;
    let previous: Option<String> = conn
        .query_row(
            "SELECT identity FROM job_boot_state WHERE singleton=1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(ref prev) = previous {
        validate_uuid_lower_nonzero(prev, "Invalid recorded job boot identity")?;
    }
    let changed = previous.as_ref().is_some_and(|prev| prev != &identity);
    if changed {
        for row in load_persisted_jobs(conn)? {
            let def = JobDefinition::decode_json(row.definition.as_bytes())?;
            if !def.persisted {
                conn.execute(
                    "DELETE FROM persisted_jobs WHERE owner_uid=? AND job_id=?",
                    rusqlite::params![row.owner_uid, row.job_id],
                )?;
            }
        }
        conn.execute("DELETE FROM persisted_job_claims", [])?;
        conn.execute("DELETE FROM job_recovery", [])?;
    }
    let legacy = incoming_version < 13;
    if previous.is_none() && !legacy {
        let has_jobs: Option<i64> = conn
            .query_row("SELECT 1 FROM persisted_jobs LIMIT 1", [], |r| r.get(0))
            .optional()?;
        if has_jobs.is_some() {
            return Err(RegistryError::InvalidArgument(
                "Elapsed job timing has no recorded boot identity".to_owned(),
            ));
        }
    }

    let rows = load_persisted_jobs(conn)?;
    let restore: Vec<&PersistedJobRow> = rows
        .iter()
        .filter(|row| changed || (legacy && row.next_run_elapsed_ms.is_none()))
        .collect();
    if !restore.is_empty() {
        let clock = sample_job_clock()?;
        for row in restore {
            let def = JobDefinition::decode_json(row.definition.as_bytes())?;
            let next_run_at = row
                .next_run_at_ms
                .ok_or_else(|| RegistryError::InvalidArgument("Invalid job integer".to_owned()))?;
            let due = clock.restore_target(next_run_at)?;
            let deadline = if row.attempts == 0 {
                if let Some(deadline_ms) = def.deadline_ms {
                    if row.scheduled_at_ms < 0 {
                        return Err(RegistryError::InvalidArgument(
                            "Invalid job integer".to_owned(),
                        ));
                    }
                    Some(clock.restore_target(row.scheduled_at_ms.saturating_add(deadline_ms))?)
                } else {
                    None
                }
            } else {
                None
            };
            conn.execute(
                "UPDATE persisted_jobs SET next_run_elapsed_ms=?, deadline_elapsed_ms=? WHERE owner_uid=? AND job_id=?",
                rusqlite::params![due, deadline, row.owner_uid, row.job_id],
            )?;
        }
    }

    for row in &load_persisted_jobs(conn)? {
        validate_job_record(row)?;
    }
    conn.execute(
        "INSERT OR REPLACE INTO job_boot_state VALUES(1, ?)",
        [&identity],
    )?;
    Ok(())
}
