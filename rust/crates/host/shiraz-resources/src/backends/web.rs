// SPDX-License-Identifier: GPL-3.0-only
//! Web/WASM backend boundary (WebRTC/MediaDevices, Web Audio, Geolocation, Notifications, WakeLock).

use std::collections::BTreeMap;

use crate::backends::{PlatformResourceBackend, PlatformTarget, StopDispatcher};
use crate::error::Result;
use crate::types::{BackendCapabilities, BackendCapability, ResourceConnection, ResourceKind};

#[derive(Debug, Default, Clone, Copy)]
pub struct WebBackend;

impl PlatformResourceBackend for WebBackend {
    fn platform(&self) -> PlatformTarget {
        PlatformTarget::Web
    }

    fn backend_name(&self) -> &'static str {
        "web"
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities {
            backend: self.backend_name().to_owned(),
            capabilities: vec![
                BackendCapability {
                    kind: ResourceKind::Microphone,
                    driver: "mediadevices-getusermedia".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::Camera,
                    driver: "mediadevices-getusermedia".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::AudioOutput,
                    driver: "webaudio-audiocontext".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::Location,
                    driver: "navigator-geolocation".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::Sensor,
                    driver: "generic-sensor-api".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::Notification,
                    driver: "web-notifications-api".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::WakeLock,
                    driver: "screen-wakelock-api".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::Clipboard,
                    driver: "async-clipboard-api".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::VideoCodec,
                    driver: "webcodecs".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::Speech,
                    driver: "webspeech-synthesis".to_owned(),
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
            ResourceKind::Microphone => vec!["web:audioinput:default".to_owned()],
            ResourceKind::Camera => vec!["web:videoinput:default".to_owned()],
            ResourceKind::AudioOutput => vec!["web:audiooutput:default".to_owned()],
            ResourceKind::Location => vec!["web:geolocation".to_owned()],
            ResourceKind::Sensor => vec!["web:sensors".to_owned()],
            ResourceKind::Notification => vec!["web:notifications".to_owned()],
            ResourceKind::WakeLock => vec!["web:wakelock".to_owned()],
            ResourceKind::Clipboard => vec!["web:clipboard".to_owned()],
            ResourceKind::VideoCodec => vec!["web:webcodecs".to_owned()],
            ResourceKind::Speech => vec!["web:speechsynthesis".to_owned()],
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
