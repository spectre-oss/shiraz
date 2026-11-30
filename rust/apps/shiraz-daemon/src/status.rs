// SPDX-License-Identifier: GPL-3.0-only
//! Daemon configuration, mutable runtime state, and atomic/PID-guarded `status.json` publishing.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use shiraz_platform::lock::{atomic_write_file, ensure_private_dir};
use shiraz_wire::daemon_ipc::{DaemonState, DaemonStatus};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DaemonRuntimeError {
    #[error("{0}")]
    Config(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Platform(#[from] shiraz_platform::PlatformError),
    #[error(transparent)]
    Wire(#[from] shiraz_wire::WireError),
    #[error(transparent)]
    Types(#[from] shiraz_types::Error),
    #[error(transparent)]
    Apk(#[from] shiraz_apk::ApkError),
    #[error(transparent)]
    Desktop(#[from] shiraz_desktop::DesktopError),
    #[error(transparent)]
    Registry(#[from] shiraz_registry::RegistryError),
    #[error(transparent)]
    Aot(#[from] shiraz_aot::AotError),
    #[error(transparent)]
    Art(#[from] shiraz_art::ArtError),
    #[error(transparent)]
    Session(#[from] shiraz_session::SessionError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, DaemonRuntimeError>;

#[derive(Debug, Clone)]
pub struct DaemonConfig {
    pub registry_dir: Option<PathBuf>,
    pub prewarm_memory: bool,
    pub aot_enabled: bool,
    pub sandbox: bool,
    pub width: i32,
    pub height: i32,
    pub scale: f64,
    pub shiraz_root: Option<PathBuf>,
    pub host_dir: Option<PathBuf>,
    pub env: BTreeMap<String, String>,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            registry_dir: None,
            prewarm_memory: true,
            aot_enabled: true,
            sandbox: true,
            width: 400,
            height: 765,
            scale: 1.0,
            shiraz_root: None,
            host_dir: None,
            env: shiraz_platform::paths::current_env(),
        }
    }
}

impl DaemonConfig {
    pub fn clamped_dimensions(width: i32, height: i32) -> (i32, i32) {
        (width.clamp(120, 8192), height.clamp(120, 8192))
    }

    pub fn normalized(mut self) -> Result<Self> {
        let (w, h) = Self::clamped_dimensions(self.width, self.height);
        self.width = w;
        self.height = h;
        if !self.scale.is_finite() || self.scale <= 0.0 {
            return Err(DaemonRuntimeError::Config(
                "Scale must be a positive finite number".to_owned(),
            ));
        }
        Ok(self)
    }
}

#[derive(Debug, Clone)]
pub struct DaemonMutableState {
    pub state: DaemonState,
    pub error_message: String,
    pub last_launch_ms: Option<u64>,
    pub prewarm_memory: bool,
    pub aot_enabled: bool,
    pub sandbox: bool,
    pub width: i32,
    pub height: i32,
    pub scale: f64,
    pub wayland_display: String,
    pub dbus_address: String,
    pub active_launches: HashMap<String, String>,
}

impl DaemonMutableState {
    pub fn from_config(cfg: &DaemonConfig) -> Self {
        Self {
            state: DaemonState::Starting,
            error_message: String::new(),
            last_launch_ms: None,
            prewarm_memory: cfg.prewarm_memory,
            aot_enabled: cfg.aot_enabled,
            sandbox: cfg.sandbox,
            width: cfg.width.clamp(120, 8192),
            height: cfg.height.clamp(120, 8192),
            scale: cfg.scale,
            wayland_display: cfg.env.get("WAYLAND_DISPLAY").cloned().unwrap_or_default(),
            dbus_address: cfg
                .env
                .get("DBUS_SESSION_BUS_ADDRESS")
                .cloned()
                .unwrap_or_default(),
            active_launches: HashMap::new(),
        }
    }
}

pub fn publish_status(status_path: &Path, status: &DaemonStatus) -> Result<()> {
    if let Some(parent) = status_path.parent() {
        ensure_private_dir(parent)?;
    }
    let encoded = status.encode_status_json()?;
    atomic_write_file(status_path, encoded.as_bytes(), 0o644, false)?;
    Ok(())
}

/// Writes `disabled` status to `status.json` only if no newer daemon PID currently owns it.
pub fn write_disabled_status_if_owner(
    status_path: &Path,
    status: &DaemonStatus,
    my_pid: u32,
) -> Result<bool> {
    let mut should_write = true;
    if let Ok(meta) = std::fs::symlink_metadata(status_path)
        && !meta.file_type().is_symlink()
        && meta.is_file()
        && let Ok(raw) = std::fs::read(status_path)
        && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&raw)
        && let Some(owner_pid) = val.get("pid").and_then(|v| v.as_u64())
        && owner_pid != u64::from(my_pid)
    {
        should_write = false;
    }
    if should_write {
        publish_status(status_path, status)?;
    }
    Ok(should_write)
}
