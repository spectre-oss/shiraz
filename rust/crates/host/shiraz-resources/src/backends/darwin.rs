// SPDX-License-Identifier: GPL-3.0-only
//! macOS backend boundary (AVFoundation, CoreAudio, CoreLocation, UNUserNotificationCenter, IOKit).

use std::collections::BTreeMap;

use crate::backends::{PlatformResourceBackend, PlatformTarget, StopDispatcher};
use crate::error::Result;
use crate::types::{BackendCapabilities, BackendCapability, ResourceConnection, ResourceKind};

#[derive(Debug, Default, Clone, Copy)]
pub struct DarwinBackend;

impl PlatformResourceBackend for DarwinBackend {
    fn platform(&self) -> PlatformTarget {
        PlatformTarget::Darwin
    }

    fn backend_name(&self) -> &'static str {
        "darwin"
    }

    fn capabilities(&self) -> BackendCapabilities {
        BackendCapabilities {
            backend: self.backend_name().to_owned(),
            capabilities: vec![
                BackendCapability {
                    kind: ResourceKind::Microphone,
                    driver: "avfoundation-coreaudio".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::Camera,
                    driver: "avfoundation-capture".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::AudioOutput,
                    driver: "coreaudio-audiotoolbox".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::Location,
                    driver: "corelocation".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::Notification,
                    driver: "usernotifications".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::WakeLock,
                    driver: "iokit-pm-assertion".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::Clipboard,
                    driver: "nspasteboard".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::VideoCodec,
                    driver: "videotoolbox".to_owned(),
                    supports_stop: true,
                },
                BackendCapability {
                    kind: ResourceKind::Speech,
                    driver: "avspeechsynthesizer".to_owned(),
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
            ResourceKind::Microphone => vec!["coreaudio:default-input".to_owned()],
            ResourceKind::Camera => vec!["avfoundation:default-camera".to_owned()],
            ResourceKind::AudioOutput => vec!["coreaudio:default-output".to_owned()],
            ResourceKind::Location => vec!["corelocation".to_owned()],
            ResourceKind::Notification => vec!["usernotifications".to_owned()],
            ResourceKind::WakeLock => vec!["iokit".to_owned()],
            ResourceKind::Clipboard => vec!["nspasteboard".to_owned()],
            ResourceKind::VideoCodec => vec!["videotoolbox".to_owned()],
            ResourceKind::Speech => vec!["avspeechsynthesizer".to_owned()],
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
