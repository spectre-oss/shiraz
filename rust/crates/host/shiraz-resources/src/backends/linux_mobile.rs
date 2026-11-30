// SPDX-License-Identifier: GPL-3.0-only
//! Linux mobile backend (Wisp Wayland, PipeWire HiFi Mic/UCM2, V4L2/libcamera, GeoClue2, logind).

use std::collections::BTreeMap;

use crate::backends::linux_common::{
    LinuxProfile, linux_capabilities, probe_linux_devices, stop_linux_connection,
};
use crate::backends::{PlatformResourceBackend, PlatformTarget, StopDispatcher};
use crate::error::Result;
use crate::types::{BackendCapabilities, ResourceConnection, ResourceKind};

#[derive(Debug, Default, Clone, Copy)]
pub struct LinuxMobileBackend;

impl PlatformResourceBackend for LinuxMobileBackend {
    fn platform(&self) -> PlatformTarget {
        PlatformTarget::LinuxMobile
    }

    fn backend_name(&self) -> &'static str {
        "linux_mobile"
    }

    fn capabilities(&self) -> BackendCapabilities {
        linux_capabilities(self.backend_name(), LinuxProfile::Mobile)
    }

    fn probe_devices(
        &self,
        kind: ResourceKind,
        env: &BTreeMap<String, String>,
    ) -> Result<Vec<String>> {
        Ok(probe_linux_devices(kind, LinuxProfile::Mobile, env))
    }

    fn stop_connection(
        &self,
        conn: &ResourceConnection,
        dispatcher: &dyn StopDispatcher,
    ) -> Result<()> {
        stop_linux_connection(conn, dispatcher)
    }
}
