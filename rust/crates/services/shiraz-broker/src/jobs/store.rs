// SPDX-License-Identifier: GPL-3.0-only
//! Persistent job definitions, atomic due-job claims, and `job_work_items` queue
//! (`job_store.py`, `job_work.py`).

use std::collections::BTreeSet;

use rusqlite::{Connection, OptionalExtension, Transaction};
use serde_json::Value;
use shiraz_registry::{PackageRegistry, PackageRow, authenticate_job_caller_tx, authorize_job_tx};
use shiraz_wire::job_definition::JobDefinition;
use shiraz_wire::job_work::JobWorkItemWire;

use crate::error::{BrokerError, Result};
use crate::ipc::{is_lower_hex, random_hex_16};
use crate::jobs::constraints::elapsed_ms;
use crate::jobs::constraints::sample_clock;

pub const PER_PACKAGE_LIMIT: i64 = 100;
pub const GLOBAL_LIMIT: i64 = 4096;
pub const BOOT_PERMISSION: &str = "android.permission.RECEIVE_BOOT_COMPLETED";
pub const MAX_BACKOFF_MS: i64 = 18_000_000;

pub const WORK_MAX_PAYLOAD: usize = 32_768;
pub const WORK_PER_JOB_LIMIT: i64 = 128;
pub const WORK_PER_PACKAGE_LIMIT: i64 = 1024;
pub const WORK_GLOBAL_LIMIT: i64 = 4096;

#[derive(Debug, Clone)]
pub struct PersistedJobRecord {
    pub id: i32,
    pub owner_uid: i64,
    pub package: Option<String>,
    pub apk_sha256: String,
    pub revision: String,
    pub scheduled_at_ms: i64,
    pub next_run_at_ms: i64,
    pub next_run_elapsed_ms: i64,
    pub deadline_elapsed_ms: Option<i64>,
    pub attempts: i32,
    pub definition: JobDefinition,
    pub definition_json: Value,
}

#[derive(Debug, Clone)]
pub struct JobClaim {
    pub id: i32,
    pub owner_uid: i64,
    pub apk_sha256: String,
    pub revision: String,
    pub token: String,
    pub scheduled_at_ms: i64,
    pub next_run_at_ms: i64,
    pub next_run_elapsed_ms: i64,
    pub deadline_elapsed_ms: Option<i64>,
    pub attempts: i32,
    pub definition: JobDefinition,
    pub definition_json: Value,
}

pub fn initial_delay(def: &JobDefinition) -> i64 {
    if def.interval_ms != 0 {
        def.interval_ms - def.flex_ms
    } else if let Some(deadline) = def.deadline_ms {
        def.minimum_latency_ms.min(deadline)
    } else {
        def.minimum_latency_ms
    }
}

pub fn retry_delay(def: &JobDefinition, attempts: i32) -> Result<i64> {
    if attempts < 0 {
        return Err(BrokerError::InvalidArgument(
            "Invalid job retry attempts".to_owned(),
        ));
    }
    let multiplier: i128 = if def.backoff_policy == 0 {
        i128::from(attempts) + 1
    } else {
        1i128 << (attempts.min(31) as u32)
    };
    let prod = i128::from(def.initial_backoff_ms).saturating_mul(multiplier);
    Ok(prod.min(i128::from(MAX_BACKOFF_MS)) as i64)
}

pub fn validate_token(val: &str) -> Result<()> {
    if !is_lower_hex(val, 32) {
        return Err(BrokerError::InvalidArgument(
            "Invalid job revision or claim token".to_owned(),
        ));
    }
    Ok(())
}

fn require_boot_permission(caller: &PackageRow) -> Result<()> {
    let has_perm = caller
        .manifest
        .get("permissions")
        .and_then(Value::as_array)
        .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some(BOOT_PERMISSION)));
    if !has_perm {
        return Err(BrokerError::Permission(
            "Persisted jobs require RECEIVE_BOOT_COMPLETED".to_owned(),
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn build_record(
    owner_uid: i64,
    package: Option<String>,
    job_id: i64,
    apk_sha256: String,
    revision: String,
    scheduled_at_ms: i64,
    def_raw: &str,
    next_run_at_ms: Option<i64>,
    attempts: i64,
    next_run_elapsed_ms: Option<i64>,
    deadline_elapsed_ms: Option<i64>,
) -> Result<PersistedJobRecord> {
    let id = i32::try_from(job_id)
        .map_err(|_| BrokerError::InvalidArgument("Invalid job ID".to_owned()))?;
    let def = JobDefinition::decode_json(def_raw.as_bytes())?;
    let def_json: Value = serde_json::from_str(def_raw)?;
    let attempts_i32 = i32::try_from(attempts)
        .ok()
        .filter(|&n| n >= 0)
        .ok_or_else(|| BrokerError::InvalidArgument("Invalid job attempts".to_owned()))?;
    let expected_deadline = attempts_i32 == 0 && def.deadline_ms.is_some();
    if deadline_elapsed_ms.is_some() != expected_deadline {
        return Err(BrokerError::InvalidArgument(
            "Invalid persisted job deadline state".to_owned(),
        ));
    }
    let next_run_at = next_run_at_ms
        .filter(|&v| v >= 0)
        .ok_or_else(|| BrokerError::InvalidArgument("Invalid next_run_at_ms".to_owned()))?;
    let next_run_elapsed = next_run_elapsed_ms
        .filter(|&v| v >= 0)
        .ok_or_else(|| BrokerError::InvalidArgument("Invalid next_run_elapsed_ms".to_owned()))?;
    if scheduled_at_ms < 0 || deadline_elapsed_ms.is_some_and(|v| v < 0) {
        return Err(BrokerError::InvalidArgument(
            "Invalid job timestamp".to_owned(),
        ));
    }
    Ok(PersistedJobRecord {
        id,
        owner_uid,
        package,
        apk_sha256,
        revision,
        scheduled_at_ms,
        next_run_at_ms: next_run_at,
        next_run_elapsed_ms: next_run_elapsed,
        deadline_elapsed_ms,
        attempts: attempts_i32,
        definition: def,
        definition_json: def_json,
    })
}

type RawJobRow = (
    i64,
    String,
    String,
    i64,
    String,
    Option<i64>,
    i64,
    Option<i64>,
    Option<i64>,
);

type RawWorkRow = (i64, i64, i64, Vec<u8>, i64, Option<String>);

fn fetch_job_row(conn: &Connection, uid: i64, job_id: i32) -> Result<Option<PersistedJobRecord>> {
    let row: Option<RawJobRow> = conn
        .query_row(
            "SELECT job_id, apk_sha256, revision, scheduled_at_ms, definition, next_run_at_ms, attempts, next_run_elapsed_ms, deadline_elapsed_ms
             FROM persisted_jobs WHERE owner_uid=? AND job_id=?",
            rusqlite::params![uid, i64::from(job_id)],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                ))
            },
        )
        .optional()?;
    row.map(|r| build_record(uid, None, r.0, r.1, r.2, r.3, &r.4, r.5, r.6, r.7, r.8))
        .transpose()
}

fn to_reg_err(err: BrokerError) -> shiraz_registry::RegistryError {
    match err {
        BrokerError::Permission(m) => shiraz_registry::RegistryError::Permission(m),
        BrokerError::Format(m) => shiraz_registry::RegistryError::Format(m),
        BrokerError::InvalidArgument(m) | BrokerError::Capacity(m) => {
            shiraz_registry::RegistryError::InvalidArgument(m)
        }
        BrokerError::Registry(r) => r,
        BrokerError::Wire(w) => shiraz_registry::RegistryError::Wire(w),
        BrokerError::Sqlite(s) => shiraz_registry::RegistryError::Sqlite(s),
        BrokerError::Json(j) => shiraz_registry::RegistryError::Json(j),
        BrokerError::Io(i) => shiraz_registry::RegistryError::Io(i),
        other => shiraz_registry::RegistryError::Format(other.to_string()),
    }
}

/// Host-only SQLite job store & work-item store (`job_store.py`, `job_work.py`).
pub struct JobStore<'a> {
    registry: &'a PackageRegistry,
}

impl<'a> JobStore<'a> {
    pub fn new(registry: &'a PackageRegistry) -> Self {
        Self { registry }
    }

    pub fn put(
        &self,
        uid: i64,
        sha256: &str,
        definition_val: &Value,
        allow_nonpersisted: bool,
    ) -> Result<PersistedJobRecord> {
        let def = JobDefinition::from_json_value(definition_val)?;
        if !def.persisted && !allow_nonpersisted {
            return Err(BrokerError::InvalidArgument(
                "Persistent store requires a persisted job".to_owned(),
            ));
        }
        self.registry
            .with_immediate_tx(|tx| Self::put_in_tx(tx, uid, sha256, &def).map_err(to_reg_err))
            .map_err(BrokerError::from)
    }

    pub fn put_in_tx(
        tx: &Transaction<'_>,
        uid: i64,
        sha256: &str,
        def: &JobDefinition,
    ) -> Result<PersistedJobRecord> {
        let caller = authenticate_job_caller_tx(tx, uid, sha256)?;
        if def.persisted {
            require_boot_permission(&caller)?;
        }
        authorize_job_tx(tx, &caller, def.component.as_str(), sha256)?;

        let existing: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM persisted_jobs WHERE owner_uid=? AND job_id=?",
                rusqlite::params![uid, i64::from(def.id)],
                |r| r.get(0),
            )
            .optional()?;
        if existing.is_none() {
            let pkg_count: i64 = tx.query_row(
                "SELECT count(*) FROM persisted_jobs WHERE owner_uid=?",
                [uid],
                |r| r.get(0),
            )?;
            if pkg_count >= PER_PACKAGE_LIMIT {
                return Err(BrokerError::InvalidArgument(
                    "Persisted job package limit".to_owned(),
                ));
            }
            let global_count: i64 =
                tx.query_row("SELECT count(*) FROM persisted_jobs", [], |r| r.get(0))?;
            if global_count >= GLOBAL_LIMIT {
                return Err(BrokerError::InvalidArgument(
                    "Persisted job global limit".to_owned(),
                ));
            }
        }

        let revision = random_hex_16()?;
        let clock = sample_clock()?;
        let scheduled_at = clock.wall_ms;
        let delay = initial_delay(def);
        let next_run_at = scheduled_at.saturating_add(delay);
        let next_run_elapsed = clock.elapsed_ms.saturating_add(delay);
        let deadline_elapsed = def.deadline_ms.map(|d| clock.elapsed_ms.saturating_add(d));
        let def_bytes = def.to_canonical_json_bytes()?;
        let def_str = std::str::from_utf8(&def_bytes)
            .map_err(|_| BrokerError::InvalidArgument("Non-UTF-8 job definition".to_owned()))?;

        tx.execute(
            "INSERT OR REPLACE INTO persisted_jobs
             (owner_uid, job_id, apk_sha256, revision, scheduled_at_ms, definition, next_run_at_ms, attempts, next_run_elapsed_ms, deadline_elapsed_ms)
             VALUES(?,?,?,?,?,?,?,?,?,?)",
            rusqlite::params![
                uid,
                i64::from(def.id),
                sha256,
                &revision,
                scheduled_at,
                def_str,
                next_run_at,
                0i64,
                next_run_elapsed,
                deadline_elapsed,
            ],
        )?;

        fetch_job_row(tx, uid, def.id)?
            .ok_or_else(|| BrokerError::Runtime("Inserted job row missing".to_owned()))
    }

    pub fn listing(&self, uid: i64, sha256: &str) -> Result<Vec<PersistedJobRecord>> {
        self.registry
            .with_tx(|tx| {
                let caller = authenticate_job_caller_tx(tx, uid, sha256)?;
                let mut stmt = tx.prepare(
                    "SELECT job_id, apk_sha256, revision, scheduled_at_ms, definition, next_run_at_ms, attempts, next_run_elapsed_ms, deadline_elapsed_ms
                     FROM persisted_jobs WHERE owner_uid=? ORDER BY job_id",
                )?;
                let mut rows = stmt.query([uid])?;
                let mut out = Vec::new();
                while let Some(row) = rows.next()? {
                    let rec = build_record(
                        uid,
                        None,
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        &row.get::<_, String>(4)?,
                        row.get(5)?,
                        row.get(6)?,
                        row.get(7)?,
                        row.get(8)?,
                    )
                    .map_err(to_reg_err)?;
                    if rec.apk_sha256 != sha256 {
                        return Err(shiraz_registry::RegistryError::Permission(
                            "Persisted job generation mismatch".to_owned(),
                        ));
                    }
                    if rec.definition.persisted {
                        require_boot_permission(&caller).map_err(to_reg_err)?;
                    }
                    authorize_job_tx(tx, &caller, rec.definition.component.as_str(), sha256)?;
                    out.push(rec);
                }
                Ok(out)
            })
            .map_err(BrokerError::from)
    }

    pub fn cancel(
        &self,
        uid: i64,
        sha256: &str,
        job_id: i32,
        expected_revision: Option<&str>,
    ) -> Result<bool> {
        if let Some(rev) = expected_revision {
            validate_token(rev)?;
        }
        self.registry
            .with_immediate_tx(|tx| {
                authenticate_job_caller_tx(tx, uid, sha256)?;
                let changed = if let Some(rev) = expected_revision {
                    tx.execute(
                        "DELETE FROM persisted_jobs WHERE owner_uid=? AND job_id=? AND apk_sha256=? AND revision=?",
                        rusqlite::params![uid, i64::from(job_id), sha256, rev],
                    )?
                } else {
                    tx.execute(
                        "DELETE FROM persisted_jobs WHERE owner_uid=? AND job_id=? AND apk_sha256=?",
                        rusqlite::params![uid, i64::from(job_id), sha256],
                    )?
                };
                Ok(changed != 0)
            })
            .map_err(BrokerError::from)
    }

    pub fn cancel_all(&self, uid: i64, sha256: &str) -> Result<(bool, BTreeSet<String>)> {
        self.registry
            .with_immediate_tx(|tx| {
                authenticate_job_caller_tx(tx, uid, sha256)?;
                let mut stmt =
                    tx.prepare("SELECT token FROM persisted_job_claims WHERE owner_uid=?")?;
                let mut rows = stmt.query([uid])?;
                let mut claims = BTreeSet::new();
                while let Some(row) = rows.next()? {
                    claims.insert(row.get::<_, String>(0)?);
                }
                drop(rows);
                drop(stmt);
                let removed =
                    tx.execute("DELETE FROM persisted_jobs WHERE owner_uid=?", [uid])? != 0;
                Ok((removed, claims))
            })
            .map_err(BrokerError::from)
    }

    pub fn due(&self, limit: usize) -> Result<Vec<PersistedJobRecord>> {
        if !(1..=(GLOBAL_LIMIT as usize)).contains(&limit) {
            return Err(BrokerError::InvalidArgument(
                "Invalid due jobs limit".to_owned(),
            ));
        }
        let now_elapsed = elapsed_ms()?;
        self.registry
            .with_tx(|tx| {
                let mut stmt = tx.prepare(
                    "SELECT j.owner_uid, p.package, j.job_id, j.apk_sha256, j.revision, j.scheduled_at_ms, j.definition, j.next_run_at_ms, j.attempts, j.next_run_elapsed_ms, j.deadline_elapsed_ms
                     FROM persisted_jobs j
                     JOIN packages p ON p.uid=j.owner_uid AND p.sha256=j.apk_sha256
                     WHERE j.next_run_elapsed_ms<=? AND NOT EXISTS(
                         SELECT 1 FROM persisted_job_claims c WHERE c.owner_uid=j.owner_uid AND c.job_id=j.job_id
                     )
                     ORDER BY j.next_run_elapsed_ms, j.owner_uid, j.job_id LIMIT ?",
                )?;
                let mut rows = stmt.query(rusqlite::params![now_elapsed, GLOBAL_LIMIT])?;
                let mut out = Vec::new();
                while let Some(row) = rows.next()? {
                    let uid: i64 = row.get(0)?;
                    let pkg: String = row.get(1)?;
                    let rec = build_record(
                        uid,
                        Some(pkg),
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        &row.get::<_, String>(6)?,
                        row.get(7)?,
                        row.get(8)?,
                        row.get(9)?,
                        row.get(10)?,
                    )
                    .map_err(to_reg_err)?;

                    let auth_res = (|| -> shiraz_registry::Result<()> {
                        let caller = authenticate_job_caller_tx(tx, uid, &rec.apk_sha256)?;
                        if rec.definition.persisted {
                            require_boot_permission(&caller).map_err(to_reg_err)?;
                        }
                        authorize_job_tx(
                            tx,
                            &caller,
                            rec.definition.component.as_str(),
                            &rec.apk_sha256,
                        )?;
                        Ok(())
                    })();
                    match auth_res {
                        Ok(()) => {
                            out.push(rec);
                            if out.len() == limit {
                                break;
                            }
                        }
                        Err(shiraz_registry::RegistryError::Permission(_)) => continue,
                        Err(e) => return Err(e),
                    }
                }
                Ok(out)
            })
            .map_err(BrokerError::from)
    }

    pub fn claim(
        &self,
        uid: i64,
        sha256: &str,
        job_id: i32,
        expected_revision: &str,
        require_due: bool,
    ) -> Result<Option<JobClaim>> {
        validate_token(expected_revision)?;
        let now_elapsed = if require_due {
            Some(elapsed_ms()?)
        } else {
            None
        };
        self.registry
            .with_immediate_tx(|tx| {
                let caller = authenticate_job_caller_tx(tx, uid, sha256)?;
                let Some(rec) = fetch_job_row(tx, uid, job_id).map_err(to_reg_err)? else {
                    return Ok(None);
                };
                if rec.revision != expected_revision || rec.apk_sha256 != sha256 {
                    return Ok(None);
                }
                if rec.definition.persisted {
                    require_boot_permission(&caller).map_err(to_reg_err)?;
                }
                authorize_job_tx(tx, &caller, rec.definition.component.as_str(), sha256)?;
                if let Some(now) = now_elapsed
                    && rec.next_run_elapsed_ms > now
                {
                    return Ok(None);
                }
                let already_claimed: Option<i64> = tx
                    .query_row(
                        "SELECT 1 FROM persisted_job_claims WHERE owner_uid=? AND job_id=?",
                        rusqlite::params![uid, i64::from(job_id)],
                        |r| r.get(0),
                    )
                    .optional()?;
                if already_claimed.is_some() {
                    return Ok(None);
                }
                let claim_count: i64 =
                    tx.query_row("SELECT count(*) FROM persisted_job_claims", [], |r| {
                        r.get(0)
                    })?;
                if claim_count >= GLOBAL_LIMIT {
                    return Err(shiraz_registry::RegistryError::InvalidArgument(
                        "Persisted job claim limit".to_owned(),
                    ));
                }
                let token = random_hex_16().map_err(to_reg_err)?;
                tx.execute(
                    "INSERT INTO persisted_job_claims VALUES(?,?,?,?,?)",
                    rusqlite::params![uid, i64::from(job_id), sha256, expected_revision, &token],
                )?;
                Ok(Some(JobClaim {
                    id: rec.id,
                    owner_uid: rec.owner_uid,
                    apk_sha256: rec.apk_sha256,
                    revision: rec.revision,
                    token,
                    scheduled_at_ms: rec.scheduled_at_ms,
                    next_run_at_ms: rec.next_run_at_ms,
                    next_run_elapsed_ms: rec.next_run_elapsed_ms,
                    deadline_elapsed_ms: rec.deadline_elapsed_ms,
                    attempts: rec.attempts,
                    definition: rec.definition,
                    definition_json: rec.definition_json,
                }))
            })
            .map_err(BrokerError::from)
    }

    pub fn claim_is_current(&self, uid: i64, job_id: i32, token: &str) -> Result<bool> {
        if !(10_000..=19_999).contains(&uid) {
            return Err(BrokerError::InvalidArgument("Invalid job UID".to_owned()));
        }
        validate_token(token)?;
        self.registry
            .with_tx(|tx| {
                let row: Option<i64> = tx
                    .query_row(
                        "SELECT 1 FROM persisted_job_claims c JOIN persisted_jobs j
                         ON j.owner_uid=c.owner_uid AND j.job_id=c.job_id
                         AND j.apk_sha256=c.apk_sha256 AND j.revision=c.revision
                         WHERE c.owner_uid=? AND c.job_id=? AND c.token=?",
                        rusqlite::params![uid, i64::from(job_id), token],
                        |r| r.get(0),
                    )
                    .optional()?;
                Ok(row.is_some())
            })
            .map_err(BrokerError::from)
    }

    pub fn release_claim(&self, uid: i64, job_id: i32, token: &str) -> Result<bool> {
        if !(10_000..=19_999).contains(&uid) {
            return Err(BrokerError::InvalidArgument("Invalid job UID".to_owned()));
        }
        validate_token(token)?;
        self.registry
            .with_immediate_tx(|tx| {
                let removed = tx.execute(
                    "DELETE FROM persisted_job_claims WHERE owner_uid=? AND job_id=? AND token=?",
                    rusqlite::params![uid, i64::from(job_id), token],
                )? != 0;
                if removed {
                    tx.execute("DELETE FROM job_recovery WHERE token=?", [token])?;
                }
                Ok(removed)
            })
            .map_err(BrokerError::from)
    }

    pub fn complete_claim(&self, uid: i64, job_id: i32, token: &str, retry: bool) -> Result<bool> {
        if !(10_000..=19_999).contains(&uid) {
            return Err(BrokerError::InvalidArgument("Invalid job UID".to_owned()));
        }
        validate_token(token)?;
        self.registry
            .with_immediate_tx(|tx| {
                let owned: Option<(String, String)> = tx
                    .query_row(
                        "SELECT apk_sha256, revision FROM persisted_job_claims
                         WHERE owner_uid=? AND job_id=? AND token=?",
                        rusqlite::params![uid, i64::from(job_id), token],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )
                    .optional()?;
                let Some((claim_sha, claim_rev)) = owned else {
                    return Ok(false);
                };

                let job_opt = fetch_job_row(tx, uid, job_id).map_err(to_reg_err)?;
                let current = job_opt
                    .as_ref()
                    .is_some_and(|j| j.revision == claim_rev && j.apk_sha256 == claim_sha);

                if let Some(rec) = job_opt
                    && current
                {
                    let caller = authenticate_job_caller_tx(tx, uid, &claim_sha)?;
                    if rec.definition.persisted {
                        require_boot_permission(&caller).map_err(to_reg_err)?;
                    }
                    authorize_job_tx(
                        tx,
                        &caller,
                        rec.definition.component.as_str(),
                        &claim_sha,
                    )?;
                    let (remaining, delivered): (i64, i64) = tx.query_row(
                        "SELECT count(*), count(delivery_token) FROM job_work_items WHERE owner_uid=? AND job_id=?",
                        rusqlite::params![uid, i64::from(job_id)],
                        |r| Ok((r.get(0)?, r.get(1)?)),
                    )?;
                    let work_retry = retry || delivered > 0;
                    if work_retry || rec.definition.interval_ms != 0 || remaining > 0 {
                        let delay = if work_retry {
                            retry_delay(&rec.definition, rec.attempts).map_err(to_reg_err)?
                        } else {
                            rec.definition.interval_ms
                        };
                        let attempts = if work_retry {
                            rec.attempts.saturating_add(1)
                        } else {
                            0
                        };
                        let clock = sample_clock().map_err(to_reg_err)?;
                        let new_rev = random_hex_16().map_err(to_reg_err)?;
                        tx.execute(
                            "UPDATE persisted_jobs
                             SET revision=?, next_run_at_ms=?, next_run_elapsed_ms=?, deadline_elapsed_ms=NULL, attempts=?
                             WHERE owner_uid=? AND job_id=?",
                            rusqlite::params![
                                new_rev,
                                clock.wall_ms.saturating_add(delay),
                                clock.elapsed_ms.saturating_add(delay),
                                i64::from(attempts),
                                uid,
                                i64::from(job_id),
                            ],
                        )?;
                    } else {
                        tx.execute(
                            "DELETE FROM persisted_jobs WHERE owner_uid=? AND job_id=?",
                            rusqlite::params![uid, i64::from(job_id)],
                        )?;
                    }
                }

                tx.execute(
                    "DELETE FROM persisted_job_claims WHERE owner_uid=? AND job_id=? AND token=?",
                    rusqlite::params![uid, i64::from(job_id), token],
                )?;
                tx.execute("DELETE FROM job_recovery WHERE token=?", [token])?;
                Ok(current)
            })
            .map_err(BrokerError::from)
    }

    // -----------------------------------------------------------------------
    // Job Work Items (`job_work.py`)
    // -----------------------------------------------------------------------

    fn work_insert_tx(tx: &Transaction<'_>, uid: i64, job_id: i32, payload: &[u8]) -> Result<i32> {
        let per_job: i64 = tx.query_row(
            "SELECT count(*) FROM job_work_items WHERE owner_uid=? AND job_id=?",
            rusqlite::params![uid, i64::from(job_id)],
            |r| r.get(0),
        )?;
        let per_pkg: i64 = tx.query_row(
            "SELECT count(*) FROM job_work_items WHERE owner_uid=?",
            [uid],
            |r| r.get(0),
        )?;
        let global: i64 = tx.query_row("SELECT count(*) FROM job_work_items", [], |r| r.get(0))?;
        if per_job >= WORK_PER_JOB_LIMIT
            || per_pkg >= WORK_PER_PACKAGE_LIMIT
            || global >= WORK_GLOBAL_LIMIT
        {
            return Err(BrokerError::InvalidArgument(
                "Job work queue capacity exceeded".to_owned(),
            ));
        }
        tx.execute(
            "INSERT INTO job_work_items(owner_uid, job_id, payload) VALUES(?,?,?)",
            rusqlite::params![uid, i64::from(job_id), payload],
        )?;
        let rowid = tx.last_insert_rowid();
        i32::try_from(rowid)
            .ok()
            .filter(|&n| n >= 1)
            .ok_or_else(|| BrokerError::InvalidArgument("Invalid work_id".to_owned()))
    }

    pub fn work_append(
        &self,
        uid: i64,
        sha256: &str,
        job_id: i32,
        revision: &str,
        payload: &[u8],
    ) -> Result<i32> {
        validate_token(revision)?;
        if payload.is_empty() || payload.len() > WORK_MAX_PAYLOAD {
            return Err(BrokerError::InvalidArgument(
                "Invalid job work payload size".to_owned(),
            ));
        }
        self.registry
            .with_immediate_tx(|tx| {
                let caller = authenticate_job_caller_tx(tx, uid, sha256)?;
                let rec = fetch_job_row(tx, uid, job_id).map_err(to_reg_err)?;
                let Some(rec) = rec else {
                    return Err(shiraz_registry::RegistryError::Permission(
                        "Job work generation changed".to_owned(),
                    ));
                };
                if rec.apk_sha256 != sha256 || rec.revision != revision {
                    return Err(shiraz_registry::RegistryError::Permission(
                        "Job work generation changed".to_owned(),
                    ));
                }
                authorize_job_tx(tx, &caller, rec.definition.component.as_str(), sha256)?;
                if rec.definition.persisted || rec.definition.interval_ms != 0 {
                    return Err(shiraz_registry::RegistryError::InvalidArgument(
                        "Intent work requires a nonpersisted one-off job".to_owned(),
                    ));
                }
                Self::work_insert_tx(tx, uid, job_id, payload).map_err(to_reg_err)
            })
            .map_err(BrokerError::from)
    }

    pub fn work_enqueue(
        &self,
        uid: i64,
        sha256: &str,
        definition_val: &Value,
        payload: &[u8],
    ) -> Result<(PersistedJobRecord, i32)> {
        let def = JobDefinition::from_json_value(definition_val)?;
        if def.persisted || def.interval_ms != 0 {
            return Err(BrokerError::InvalidArgument(
                "Intent work requires a nonpersisted one-off job".to_owned(),
            ));
        }
        if payload.is_empty() || payload.len() > WORK_MAX_PAYLOAD {
            return Err(BrokerError::InvalidArgument(
                "Invalid job work payload size".to_owned(),
            ));
        }
        self.registry
            .with_immediate_tx(|tx| {
                let caller = authenticate_job_caller_tx(tx, uid, sha256)?;
                authorize_job_tx(tx, &caller, def.component.as_str(), sha256)?;
                let existing = fetch_job_row(tx, uid, def.id).map_err(to_reg_err)?;
                let stored = if let Some(stored) = existing {
                    if stored.apk_sha256 != sha256 {
                        return Err(shiraz_registry::RegistryError::Permission(
                            "Job work package generation changed".to_owned(),
                        ));
                    }
                    let drained: Option<i64> = tx
                        .query_row(
                            "SELECT 1 FROM persisted_job_claims c JOIN job_work_drains d ON c.token=d.token
                             WHERE c.owner_uid=? AND c.job_id=?",
                            rusqlite::params![uid, i64::from(def.id)],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if stored.definition != def || drained.is_some() {
                        let mut stmt = tx.prepare(
                            "SELECT work_id, owner_uid, job_id, payload, deliveries, delivery_token
                             FROM job_work_items WHERE owner_uid=? AND job_id=? ORDER BY work_id",
                        )?;
                        let mut rows =
                            stmt.query(rusqlite::params![uid, i64::from(def.id)])?;
                        let mut items: Vec<RawWorkRow> = Vec::new();
                        while let Some(r) = rows.next()? {
                            items.push((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                            ));
                        }
                        drop(rows);
                        drop(stmt);

                        let replaced = Self::put_in_tx(tx, uid, sha256, &def).map_err(to_reg_err)?;
                        for item in items {
                            tx.execute(
                                "INSERT INTO job_work_items VALUES(?,?,?,?,?,?)",
                                rusqlite::params![
                                    item.0, item.1, item.2, item.3, item.4, item.5
                                ],
                            )?;
                        }
                        replaced
                    } else {
                        stored
                    }
                } else {
                    Self::put_in_tx(tx, uid, sha256, &def).map_err(to_reg_err)?
                };
                let work_id = Self::work_insert_tx(tx, uid, def.id, payload).map_err(to_reg_err)?;
                Ok((stored, work_id))
            })
            .map_err(BrokerError::from)
    }

    fn work_current_tx(
        tx: &Transaction<'_>,
        uid: i64,
        job_id: i32,
        token: &str,
        allow_drained: bool,
    ) -> Result<()> {
        if !(10_000..=19_999).contains(&uid) {
            return Err(BrokerError::InvalidArgument("Invalid job UID".to_owned()));
        }
        validate_token(token)?;
        let row: Option<(String, String)> = tx
            .query_row(
                "SELECT j.apk_sha256, j.definition FROM persisted_jobs j
                 JOIN persisted_job_claims c ON j.owner_uid=c.owner_uid AND j.job_id=c.job_id
                 AND j.apk_sha256=c.apk_sha256 AND j.revision=c.revision
                 WHERE c.owner_uid=? AND c.job_id=? AND c.token=?",
                rusqlite::params![uid, i64::from(job_id), token],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((sha, def_raw)) = row else {
            return Err(BrokerError::Permission(
                "Job work claim is not current".to_owned(),
            ));
        };
        let caller = authenticate_job_caller_tx(tx, uid, &sha)?;
        let def = JobDefinition::decode_json(def_raw.as_bytes())?;
        authorize_job_tx(tx, &caller, def.component.as_str(), &sha)?;
        if !allow_drained {
            let drained: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM job_work_drains WHERE token=?",
                    [token],
                    |r| r.get(0),
                )
                .optional()?;
            if drained.is_some() {
                return Err(BrokerError::Permission(
                    "Job work claim has finished draining".to_owned(),
                ));
            }
        }
        Ok(())
    }

    pub fn work_seal_drained(&self, uid: i64, job_id: i32, token: &str) -> Result<bool> {
        self.registry
            .with_immediate_tx(|tx| {
                Self::work_current_tx(tx, uid, job_id, token, true).map_err(to_reg_err)?;
                let any_item: Option<i64> = tx
                    .query_row(
                        "SELECT 1 FROM job_work_items WHERE owner_uid=? AND job_id=?",
                        rusqlite::params![uid, i64::from(job_id)],
                        |r| r.get(0),
                    )
                    .optional()?;
                if any_item.is_some() {
                    return Ok(false);
                }
                tx.execute("INSERT OR IGNORE INTO job_work_drains VALUES(?)", [token])?;
                Ok(true)
            })
            .map_err(BrokerError::from)
    }

    pub fn work_dequeue(
        &self,
        uid: i64,
        job_id: i32,
        token: &str,
    ) -> Result<Option<JobWorkItemWire>> {
        self.registry
            .with_immediate_tx(|tx| {
                Self::work_current_tx(tx, uid, job_id, token, false).map_err(to_reg_err)?;
                let row: Option<(i64, i64, Vec<u8>)> = tx
                    .query_row(
                        "SELECT work_id, deliveries, payload FROM job_work_items
                         WHERE owner_uid=? AND job_id=? AND delivery_token IS NULL
                         ORDER BY work_id LIMIT 1",
                        rusqlite::params![uid, i64::from(job_id)],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .optional()?;
                let Some((work_id, deliveries, payload)) = row else {
                    return Ok(None);
                };
                let count = i32::try_from(deliveries + 1)
                    .ok()
                    .filter(|&n| n >= 1)
                    .ok_or_else(|| {
                        shiraz_registry::RegistryError::InvalidArgument(
                            "Invalid delivery count".to_owned(),
                        )
                    })?;
                let id_i32 = i32::try_from(work_id).map_err(|_| {
                    shiraz_registry::RegistryError::InvalidArgument("Invalid work_id".to_owned())
                })?;
                tx.execute(
                    "UPDATE job_work_items SET deliveries=?, delivery_token=? WHERE work_id=?",
                    rusqlite::params![i64::from(count), token, work_id],
                )?;
                Ok(Some(JobWorkItemWire {
                    id: id_i32,
                    deliveries: count,
                    payload,
                }))
            })
            .map_err(BrokerError::from)
    }

    pub fn work_complete(&self, uid: i64, job_id: i32, token: &str, work_id: i32) -> Result<bool> {
        if work_id < 1 {
            return Err(BrokerError::InvalidArgument(
                "Invalid job work id".to_owned(),
            ));
        }
        self.registry
            .with_immediate_tx(|tx| {
                Self::work_current_tx(tx, uid, job_id, token, false).map_err(to_reg_err)?;
                let changed = tx.execute(
                    "DELETE FROM job_work_items
                     WHERE owner_uid=? AND job_id=? AND delivery_token=? AND work_id=?",
                    rusqlite::params![uid, i64::from(job_id), token, i64::from(work_id)],
                )?;
                Ok(changed == 1)
            })
            .map_err(BrokerError::from)
    }
}
