// SPDX-License-Identifier: GPL-3.0-only
//! Linux desktop backend (PipeWire/PulseAudio, XDG Portal, freedesktop Notifications, logind).

use std::collections::BTreeMap;

use crate::backends::linux_common::{
    LinuxProfile, linux_capabilities, probe_linux_devices, stop_linux_connection,
};
use crate::backends::{PlatformResourceBackend, PlatformTarget, StopDispatcher};
use crate::error::Result;
use crate::types::{BackendCapabilities, ResourceConnection, ResourceKind};

#[derive(Debug, Default, Clone, Copy)]
pub struct LinuxDesktopBackend;

impl PlatformResourceBackend for LinuxDesktopBackend {
    fn platform(&self) -> PlatformTarget {
        PlatformTarget::LinuxDesktop
    }

    fn backend_name(&self) -> &'static str {
        "linux_desktop"
    }

    fn capabilities(&self) -> BackendCapabilities {
        linux_capabilities(self.backend_name(), LinuxProfile::Desktop)
    }

    fn probe_devices(
        &self,
        kind: ResourceKind,
        env: &BTreeMap<String, String>,
    ) -> Result<Vec<String>> {
        Ok(probe_linux_devices(kind, LinuxProfile::Desktop, env))
    }

    fn stop_connection(
        &self,
        conn: &ResourceConnection,
        dispatcher: &dyn StopDispatcher,
    ) -> Result<()> {
        stop_linux_connection(conn, dispatcher)
    }
}
