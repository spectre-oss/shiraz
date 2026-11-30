// SPDX-License-Identifier: GPL-3.0-only
//! Platform resource backend boundary and runtime backend factory.

pub mod darwin;
pub mod linux_common;
pub mod linux_desktop;
pub mod linux_mobile;
pub mod web;
pub mod win32;

use std::collections::BTreeMap;

use crate::error::Result;
use crate::types::{BackendCapabilities, ResourceConnection, ResourceKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlatformTarget {
    LinuxMobile,
    LinuxDesktop,
    Darwin,
    Win32,
    Web,
}

impl PlatformTarget {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LinuxMobile => "linux_mobile",
            Self::LinuxDesktop => "linux_desktop",
            Self::Darwin => "darwin",
            Self::Win32 => "win32",
            Self::Web => "web",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let normalized = raw.trim().to_ascii_lowercase().replace('-', "_");
        match normalized.as_str() {
            "linux_mobile" | "mobile" => Some(Self::LinuxMobile),
            "linux_desktop" | "desktop" => Some(Self::LinuxDesktop),
            "darwin" | "macos" => Some(Self::Darwin),
            "win32" | "windows" => Some(Self::Win32),
            "web" | "wasm" | "wasm32" => Some(Self::Web),
            _ => None,
        }
    }
}

pub trait StopDispatcher: Send + Sync {
    fn request_guest_stop(&self, conn: &ResourceConnection) -> Result<()>;
}

pub trait PlatformResourceBackend: Send + Sync {
    fn platform(&self) -> PlatformTarget;
    fn backend_name(&self) -> &'static str;
    fn capabilities(&self) -> BackendCapabilities;
    fn probe_devices(
        &self,
        kind: ResourceKind,
        env: &BTreeMap<String, String>,
    ) -> Result<Vec<String>>;
    fn stop_connection(
        &self,
        conn: &ResourceConnection,
        dispatcher: &dyn StopDispatcher,
    ) -> Result<()>;
}

pub fn detect_platform(env: &BTreeMap<String, String>) -> PlatformTarget {
    for key in ["SHIRAZ_RESOURCE_BACKEND", "SHIRAZ_PLATFORM"] {
        if let Some(raw) = env.get(key)
            && let Some(target) = PlatformTarget::parse(raw)
        {
            return target;
        }
    }

    #[cfg(target_arch = "wasm32")]
    {
        PlatformTarget::Web
    }
    #[cfg(target_os = "macos")]
    {
        PlatformTarget::Darwin
    }
    #[cfg(target_os = "windows")]
    {
        PlatformTarget::Win32
    }
    #[cfg(all(
        not(target_arch = "wasm32"),
        not(target_os = "macos"),
        not(target_os = "windows")
    ))]
    {
        let form = env
            .get("SHIRAZ_FORM_FACTOR")
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
        if form == "desktop" {
            PlatformTarget::LinuxDesktop
        } else {
            PlatformTarget::LinuxMobile
        }
    }
}

pub fn create_backend(target: PlatformTarget) -> Box<dyn PlatformResourceBackend> {
    match target {
        PlatformTarget::LinuxMobile => Box::new(linux_mobile::LinuxMobileBackend),
        PlatformTarget::LinuxDesktop => Box::new(linux_desktop::LinuxDesktopBackend),
        PlatformTarget::Darwin => Box::new(darwin::DarwinBackend),
        PlatformTarget::Win32 => Box::new(win32::Win32Backend),
        PlatformTarget::Web => Box::new(web::WebBackend),
    }
}
