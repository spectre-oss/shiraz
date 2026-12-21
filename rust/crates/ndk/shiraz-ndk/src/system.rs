// SPDX-License-Identifier: GPL-3.0-only
//! In-process performance, thermal and directory-backed OBB services.
//! Hints store workload information without changing host scheduling policy.
pub use shiraz_elf_loader::obb::ObbInfo;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkDuration {
    pub start_timestamp_ns: i64,
    pub total_ns: i64,
    pub cpu_ns: i64,
    pub gpu_ns: i64,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionConfig {
    threads: Vec<i32>,
    target_ns: i64,
    pub prefer_power_efficiency: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InvalidHint;

impl SessionConfig {
    pub fn set_threads(&mut self, threads: &[i32]) -> Result<(), InvalidHint> {
        if threads.is_empty() {
            return Err(InvalidHint);
        }
        self.threads = threads.to_vec();
        Ok(())
    }
    pub fn threads(&self) -> &[i32] {
        &self.threads
    }
    pub fn set_target(&mut self, target_ns: i64) -> Result<(), InvalidHint> {
        if target_ns <= 0 {
            return Err(InvalidHint);
        }
        self.target_ns = target_ns;
        Ok(())
    }
    pub fn target(&self) -> i64 {
        self.target_ns
    }
    pub fn create_session(&self) -> Result<HintSession, InvalidHint> {
        if self.threads.is_empty() || self.target_ns <= 0 {
            return Err(InvalidHint);
        }
        Ok(HintSession {
            config: self.clone(),
            last: None,
        })
    }
}
#[derive(Debug)]
pub struct HintSession {
    config: SessionConfig,
    last: Option<WorkDuration>,
}
impl HintSession {
    pub const PREFERRED_RATE_NS: i64 = 16_666_666;
    pub fn new(threads: &[i32], target_ns: i64) -> Result<Self, InvalidHint> {
        let mut config = SessionConfig::default();
        config.set_threads(threads)?;
        config.set_target(target_ns)?;
        config.create_session()
    }
    pub fn config(&self) -> &SessionConfig {
        &self.config
    }
    pub fn set_threads(&mut self, threads: &[i32]) -> Result<(), InvalidHint> {
        self.config.set_threads(threads)
    }
    pub fn set_target(&mut self, ns: i64) -> Result<(), InvalidHint> {
        self.config.set_target(ns)
    }
    pub fn prefer_power_efficiency(&mut self, enable: bool) {
        self.config.prefer_power_efficiency = enable;
    }
    pub fn report_actual(&mut self, ns: i64) -> Result<(), InvalidHint> {
        self.report(WorkDuration {
            total_ns: ns,
            ..Default::default()
        })
    }
    pub fn report(&mut self, work: WorkDuration) -> Result<(), InvalidHint> {
        if work.total_ns <= 0 || work.cpu_ns < 0 || work.gpu_ns < 0 {
            return Err(InvalidHint);
        }
        self.last = Some(work);
        Ok(())
    }
    pub fn last_work(&self) -> Option<WorkDuration> {
        self.last
    }
    pub fn reset(&mut self) {
        self.last = None;
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ThermalStatus {
    #[default]
    None,
    Light,
    Moderate,
    Severe,
    Critical,
    Emergency,
    Shutdown,
}
pub type Listener = Arc<dyn Fn(ThermalStatus) + Send + Sync>;

/// A host may feed current readings. Without a source the original desktop
/// defaults apply (no throttling, zero headroom value). No native sensor calls.
#[derive(Default)]
pub struct ThermalManager {
    status: ThermalStatus,
    headroom: f32,
    listeners: Vec<Listener>,
}
impl ThermalManager {
    pub const THRESHOLDS: [(ThermalStatus, f32); 5] = [
        (ThermalStatus::Light, 0.7),
        (ThermalStatus::Moderate, 0.85),
        (ThermalStatus::Severe, 1.0),
        (ThermalStatus::Critical, 1.15),
        (ThermalStatus::Emergency, 1.3),
    ];
    pub fn register(&mut self, listener: Listener) -> bool {
        if self.listeners.iter().any(|l| Arc::ptr_eq(l, &listener)) {
            return false;
        }
        self.listeners.push(listener);
        true
    }
    pub fn unregister(&mut self, listener: &Listener) -> bool {
        let n = self.listeners.len();
        self.listeners.retain(|l| !Arc::ptr_eq(l, listener));
        n != self.listeners.len()
    }
    pub fn status(&self) -> ThermalStatus {
        self.status
    }
    pub fn headroom(&self, forecast_seconds: i32) -> f32 {
        if (0..=60).contains(&forecast_seconds) {
            self.headroom
        } else {
            f32::NAN
        }
    }
    pub fn update(&mut self, status: ThermalStatus, headroom: f32) {
        self.headroom = headroom;
        if status != self.status {
            self.status = status;
            for listener in &self.listeners {
                listener(status);
            }
        }
    }
}

#[derive(Default)]
pub struct StorageManager {
    mounted: BTreeSet<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ObbState {
    Mounted = 1,
    Unmounted = 2,
    CouldNotMount = 21,
    NotMounted = 23,
    AlreadyMounted = 24,
}

impl StorageManager {
    /// Directory registration only. No raw image or encrypted loop mounts.
    pub fn mount(&mut self, path: &Path) -> ObbState {
        if !path.is_dir() {
            return ObbState::CouldNotMount;
        }
        if self.mounted.insert(path.to_owned()) {
            ObbState::Mounted
        } else {
            ObbState::AlreadyMounted
        }
    }
    pub fn unmount(&mut self, path: &Path) -> ObbState {
        if self.mounted.remove(path) {
            ObbState::Unmounted
        } else {
            ObbState::NotMounted
        }
    }
    pub fn is_mounted(&self, path: &Path) -> bool {
        self.mounted.contains(path)
    }
    pub fn mounted_path(&self, path: &Path) -> Option<&Path> {
        self.mounted.get(path).map(PathBuf::as_path)
    }
}
