// SPDX-License-Identifier: GPL-3.0-only
//! Elapsed boot clock (`CLOCK_BOOTTIME` / `CLOCK_MONOTONIC`) and job storage constraints
//! (`job_clock.py`, `job_constraints.py`).

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use shiraz_registry::current_boot_identity;
use shiraz_wire::job_definition::JobDefinition;

use crate::error::{BrokerError, Result};

pub const LOW_PERCENT: u128 = 5;
pub const MAX_LOW_BYTES: u128 = 500 * 1024 * 1024;

/// Host elapsed milliseconds (`CLOCK_BOOTTIME` on Linux, `CLOCK_MONOTONIC` on macOS).
pub fn elapsed_ms() -> Result<i64> {
    #[cfg(target_os = "linux")]
    let ts = rustix::time::clock_gettime(rustix::time::ClockId::Boottime);
    #[cfg(target_os = "macos")]
    let ts = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    return Err(BrokerError::Runtime(
        "Shared jobs require a supported elapsed clock".to_owned(),
    ));

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let nanos = i128::from(ts.tv_sec) * 1_000_000_000 + i128::from(ts.tv_nsec);
        if nanos < 0 {
            return Err(BrokerError::InvalidArgument(
                "Invalid host elapsed clock".to_owned(),
            ));
        }
        let ms = nanos / 1_000_000;
        if ms > i128::from(i64::MAX) {
            return Err(BrokerError::InvalidArgument(
                "Invalid host elapsed clock".to_owned(),
            ));
        }
        Ok(ms as i64)
    }
}

/// Paired wall/elapsed clock sample (`job_clock.py:36-66`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockSample {
    pub boot_id: String,
    pub wall_ms: i64,
    pub elapsed_ms: i64,
    pub uncertainty_ms: i64,
}

impl ClockSample {
    pub fn restore_target(&self, wall_target_ms: i64) -> Result<i64> {
        if wall_target_ms < 0 {
            return Err(BrokerError::InvalidArgument(
                "Invalid job timestamp".to_owned(),
            ));
        }
        let delta = i128::from(wall_target_ms) - i128::from(self.wall_ms);
        let remaining = delta.max(0);
        let restored = (i128::from(self.elapsed_ms) + remaining).min(i128::from(i64::MAX));
        Ok(restored as i64)
    }
}

/// Samples `boot_id`, `wall_ms`, and `elapsed_ms` with `<= 100ms` uncertainty (3 retries).
pub fn sample_clock() -> Result<ClockSample> {
    let boot_id = current_boot_identity()?;
    for _ in 0..3 {
        let before = elapsed_ms()?;
        let dur = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| BrokerError::InvalidArgument("Invalid host wall clock".to_owned()))?;
        let wall_u128 = dur.as_millis();
        if wall_u128 > u128::from(i64::MAX as u64) {
            return Err(BrokerError::InvalidArgument(
                "Invalid host wall clock".to_owned(),
            ));
        }
        let wall_ms = wall_u128 as i64;
        let after = elapsed_ms()?;
        if after < before {
            return Err(BrokerError::Runtime(
                "Elapsed clock moved backwards".to_owned(),
            ));
        }
        let uncertainty = after - before;
        if uncertainty <= 100 {
            return Ok(ClockSample {
                boot_id,
                wall_ms,
                elapsed_ms: after,
                uncertainty_ms: uncertainty,
            });
        }
    }
    Err(BrokerError::Runtime(
        "Cannot obtain bounded job clock sample".to_owned(),
    ))
}

/// Storage capacity observation (`job_constraints.py:20-59`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageObservation {
    pub measured_path: PathBuf,
    pub total_bytes: u128,
    pub available_bytes: u128,
    pub low_threshold_bytes: u128,
}

impl StorageObservation {
    pub fn not_low(&self) -> bool {
        self.available_bytes > self.low_threshold_bytes
    }
}

/// Resolves `data_path` (even if trailing components don't exist yet) and walks up ancestors
/// until an existing directory is found, then observes `statvfs`.
pub fn observe_storage(data_path: &Path) -> Option<StorageObservation> {
    let mut path = shiraz_platform::paths::resolve_non_strict(data_path).ok()?;
    loop {
        match rustix::fs::statvfs(&path) {
            Ok(info) => {
                if info.f_frsize == 0 || info.f_blocks == 0 || info.f_bavail > info.f_blocks {
                    return None;
                }
                let block_size = u128::from(info.f_frsize);
                let blocks = u128::from(info.f_blocks);
                let avail = u128::from(info.f_bavail);
                let total = block_size.checked_mul(blocks)?;
                let free = block_size.checked_mul(avail)?;
                let low_threshold = (total * LOW_PERCENT / 100).min(MAX_LOW_BYTES);
                return Some(StorageObservation {
                    measured_path: path,
                    total_bytes: total,
                    available_bytes: free,
                    low_threshold_bytes: low_threshold,
                });
            }
            Err(rustix::io::Errno::NOENT) => {
                let parent = path.parent()?.to_path_buf();
                if parent == path {
                    return None;
                }
                path = parent;
            }
            Err(_) => return None,
        }
    }
}

/// First-attempt override deadline check (`job_constraints.py:62-71`).
pub fn deadline_expired(
    attempts: i64,
    deadline_elapsed_ms: Option<i64>,
    now_ms: i64,
) -> Result<bool> {
    if now_ms < 0 || !(0..=i64::from(i32::MAX)).contains(&attempts) {
        return Err(BrokerError::InvalidArgument(
            "Invalid job constraint integer".to_owned(),
        ));
    }
    if let Some(d) = deadline_elapsed_ms
        && d < 0
    {
        return Err(BrokerError::InvalidArgument(
            "Invalid job deadline timestamp".to_owned(),
        ));
    }
    Ok(attempts == 0 && deadline_elapsed_ms.is_some_and(|d| now_ms >= d))
}

/// Evaluates job constraints against the app-data volume (`job_constraints.py:74-86`).
pub fn satisfied(
    definition: &JobDefinition,
    data_apps_root: &Path,
    package: &str,
    override_deadline_expired: bool,
) -> bool {
    if override_deadline_expired || !definition.requires_storage_not_low.unwrap_or(false) {
        return true;
    }
    let app_dir = data_apps_root.join(package);
    observe_storage(&app_dir).is_some_and(|obs| obs.not_low())
}
