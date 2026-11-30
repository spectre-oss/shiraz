// SPDX-License-Identifier: GPL-3.0-only
//! Application UID allocation (`10000..=19999`) and permanent retirement tracking.

#![forbid(unsafe_code)]

use rusqlite::Transaction;
use shiraz_types::limits::{UID_MAX, UID_MIN};

use crate::error::{RegistryError, Result};

pub const MIN_APP_UID: i64 = UID_MIN as i64;
pub const MAX_APP_UID: i64 = UID_MAX as i64;

/// Validates an application UID in `10000..=19999`.
pub fn validate_app_uid(uid: i64) -> Result<u32> {
    if !(MIN_APP_UID..=MAX_APP_UID).contains(&uid) {
        return Err(RegistryError::Format(
            "Invalid expected package UID".to_owned(),
        ));
    }
    Ok(uid as u32)
}

/// Validates a lookup/query UID in `0..=0x7FFF_FFFF` (`ValueError` parity).
pub fn validate_query_uid(uid: i64, context: &str) -> Result<i64> {
    if !(0..=i64::from(i32::MAX)).contains(&uid) {
        return Err(RegistryError::InvalidArgument(context.to_owned()));
    }
    Ok(uid)
}

/// Allocates the next monotonic UID across `packages UNION ALL retired_uids` inside a write tx.
pub(crate) fn allocate_uid_tx(tx: &Transaction<'_>) -> Result<i64> {
    let uid: i64 = tx.query_row(
        "SELECT COALESCE(MAX(uid), 9999) + 1 FROM (SELECT uid FROM packages UNION ALL SELECT uid FROM retired_uids)",
        [],
        |row| row.get(0),
    )?;
    if uid > MAX_APP_UID {
        return Err(RegistryError::CapacityExceeded(
            "Package UID capacity exceeded".to_owned(),
        ));
    }
    Ok(uid)
}

/// Records `uid` in `retired_uids` so it is never reallocated after retirement.
pub(crate) fn retire_uid_tx(tx: &Transaction<'_>, uid: i64) -> Result<()> {
    tx.execute("INSERT INTO retired_uids VALUES(?)", [uid])?;
    Ok(())
}
