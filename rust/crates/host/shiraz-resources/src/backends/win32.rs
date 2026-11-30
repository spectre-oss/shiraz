// SPDX-License-Identifier: GPL-3.0-only
//! Windows backend boundary (WASAPI, MediaFoundation, WinRT Geolocation/Notifications, Win32 Power).

use std::collections::BTreeMap;

use crate::backends::{PlatformResourceBackend, PlatformTarget, StopDispatcher};
use crate::error::Result;
use crate::types::{BackendCapabilities, BackendCapability, ResourceConnection, ResourceKind};

#[derive(Debug, Default, Clone, Copy)]
pub struct Win32Backend;

impl PlatformResourceBackend for Win32Backend {
    fn platform(&self) -> PlatformTarget {
        PlatformTarget::Win32
    }

    fn backend_name(&self) -> &'static str {
        "win32"
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities {
            backend: self.backend_name().to_owned(),
            capabilities: vec![
                BackendCapability {
                    kind: ResourceKind::Microphone,
                    driver: "wasapi-capture".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::Camera,
                    driver: "media-foundation-capture".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::AudioOutput,
                    driver: "wasapi-render".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::Location,
                    driver: "winrt-geolocator".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::Notification,
                    driver: "winrt-toast".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::WakeLock,
                    driver: "win32-thread-execution-state".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::Clipboard,
                    driver: "win32-clipboard".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::VideoCodec,
                    driver: "media-foundation-mft".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::Speech,
                    driver: "sapi-winrt-speech".to_owned(),
                    supports_stop: true,
                },
            ],
        }
    }

    fn probe_devices(
        &self,
        kind: ResourceKind,
        _env: &BTreeMap<String, String>,
    ) -> Result<Vec<String>> {
        let items = match kind {
            ResourceKind::Microphone => vec!["wasapi:default-capture".to_owned()],
            ResourceKind::Camera => vec!["mediafoundation:default-video".to_owned()],
            ResourceKind::AudioOutput => vec!["wasapi:default-render".to_owned()],
            ResourceKind::Location => vec!["winrt:geolocator".to_owned()],
            ResourceKind::Notification => vec!["winrt:toast".to_owned()],
            ResourceKind::WakeLock => vec!["win32:execution-state".to_owned()],
            ResourceKind::Clipboard => vec!["win32:clipboard".to_owned()],
            ResourceKind::VideoCodec => vec!["mediafoundation:mft".to_owned()],
            ResourceKind::Speech => vec!["win32:sapi".to_owned()],
            ResourceKind::Sensor => Vec::new(),
        };
        Ok(items)
    }

    fn stop_connection(
        &self,
        conn: &ResourceConnection,
        dispatcher: &dyn StopDispatcher,
    ) -> Result<()> {
        dispatcher.request_guest_stop(conn)
    }
}
