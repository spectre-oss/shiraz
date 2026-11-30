// SPDX-License-Identifier: GPL-3.0-only
//! Shared Linux/freedesktop probing and teardown helpers for mobile and desktop profiles.

use std::collections::BTreeMap;
use std::path::Path;

use crate::backends::StopDispatcher;
use crate::error::Result;
use crate::types::{BackendCapabilities, BackendCapability, ResourceConnection, ResourceKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxProfile {
    Mobile,
    Desktop,
}

pub fn linux_capabilities(backend: &str, profile: LinuxProfile) -> BackendCapabilities {
    let mic_driver = match profile {
        LinuxProfile::Mobile => "pipewire-ucm2-hifi-mic",
        LinuxProfile::Desktop => "pipewire-pulse-alsa",
    };
    let cam_driver = match profile {
        LinuxProfile::Mobile => "v4l2-libcamera-pipewire",
        LinuxProfile::Desktop => "v4l2-pipewire",
    };
    let sensor_driver = match profile {
        LinuxProfile::Mobile => "iio-sensor-proxy",
        LinuxProfile::Desktop => "iio-sensor-proxy-optional",
    };

    BackendCapabilities {
        backend: backend.to_owned(),
        capabilities: vec![
            BackendCapability {
                kind: ResourceKind::Microphone,
                driver: mic_driver.to_owned(),
                supports_stop: true,
            },
            BackendCapability {
                kind: ResourceKind::Camera,
                driver: cam_driver.to_owned(),
                supports_stop: true,
            },
            BackendCapability {
                kind: ResourceKind::AudioOutput,
                driver: "pipewire-alsa".to_owned(),
                supports_stop: true,
            },
            BackendCapability {
                kind: ResourceKind::Location,
                driver: "geoclue2-xdg-portal".to_owned(),
                supports_stop: true,
            },
            BackendCapability {
                kind: ResourceKind::Sensor,
                driver: sensor_driver.to_owned(),
                supports_stop: true,
            },
            BackendCapability {
                kind: ResourceKind::Notification,
                driver: "freedesktop-notifications-dbus".to_owned(),
                supports_stop: true,
            },
            BackendCapability {
                kind: ResourceKind::WakeLock,
                driver: "systemd-logind-inhibit".to_owned(),
                supports_stop: true,
            },
            BackendCapability {
                kind: ResourceKind::Clipboard,
                driver: "wayland-sdl2-clipboard".to_owned(),
                supports_stop: true,
            },
            BackendCapability {
                kind: ResourceKind::VideoCodec,
                driver: "gstreamer-vaapi-v4l2".to_owned(),
                supports_stop: true,
            },
            BackendCapability {
                kind: ResourceKind::Speech,
                driver: "espeak-ng-pipewire-alsa".to_owned(),
                supports_stop: true,
            },
        ],
    }
}

fn has_pipewire_socket(env: &BTreeMap<String, String>) -> bool {
    if let Some(rt) = env.get("XDG_RUNTIME_DIR").filter(|s| !s.is_empty()) {
        return Path::new(rt).join("pipewire-0").exists();
    }
    false
}

fn read_alsa_cards() -> Vec<String> {
    let Ok(text) = std::fs::read_to_string("/proc/asound/cards") else {
        return Vec::new();
    };
    let mut cards = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        if let Some(first) = trimmed.chars().next()
            && first.is_ascii_digit()
            && let Some((_, rest)) = trimmed.split_once("]: ")
        {
            cards.push(rest.trim().to_owned());
        }
    }
    cards
}

pub fn probe_linux_devices(
    kind: ResourceKind,
    profile: LinuxProfile,
    env: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut devices = Vec::new();
    match kind {
        ResourceKind::Microphone => {
            if let Some(dev) = env
                .get("SHIRAZ_CAPTURE_AUDIO_DEVICE")
                .filter(|s| !s.is_empty())
            {
                devices.push(format!("alsa:{dev}"));
            }
            if has_pipewire_socket(env) {
                if profile == LinuxProfile::Mobile {
                    devices.push("pipewire:alsa_input.platform-sound.HiFi__Mic__source".to_owned());
                }
                devices.push("pipewire:default".to_owned());
            }
            for card in read_alsa_cards() {
                devices.push(format!("alsa:{card}"));
            }
        }
        ResourceKind::AudioOutput => {
            if let Some(dev) = env.get("SHIRAZ_AUDIO_DEVICE").filter(|s| !s.is_empty()) {
                devices.push(format!("alsa:{dev}"));
            }
            if has_pipewire_socket(env) {
                if profile == LinuxProfile::Mobile {
                    devices
                        .push("pipewire:alsa_output.platform-sound.HiFi__Speaker__sink".to_owned());
                }
                devices.push("pipewire:default".to_owned());
            }
            for card in read_alsa_cards() {
                devices.push(format!("alsa:{card}"));
            }
        }
        ResourceKind::Camera => {
            for idx in 0..64 {
                let dev = format!("/dev/video{idx}");
                if Path::new(&dev).exists() {
                    let sys_name = format!("/sys/class/video4linux/video{idx}/name");
                    if let Ok(label) = std::fs::read_to_string(sys_name) {
                        devices.push(format!("{dev} ({})", label.trim()));
                    } else {
                        devices.push(dev);
                    }
                }
            }
        }
        ResourceKind::Location => {
            if Path::new("/run/dbus/system_bus_socket").exists() {
                devices.push("dbus:org.freedesktop.GeoClue2".to_owned());
            }
            if env
                .get("DBUS_SESSION_BUS_ADDRESS")
                .is_some_and(|s| !s.is_empty())
            {
                devices.push("dbus:org.freedesktop.portal.Location".to_owned());
            }
        }
        ResourceKind::Sensor => {
            if let Ok(entries) = std::fs::read_dir("/sys/bus/iio/devices") {
                for entry in entries.flatten() {
                    let name_path = entry.path().join("name");
                    if let Ok(name) = std::fs::read_to_string(name_path) {
                        devices.push(format!("iio:{}", name.trim()));
                    }
                }
            }
        }
        ResourceKind::Notification => {
            if env
                .get("DBUS_SESSION_BUS_ADDRESS")
                .is_some_and(|s| !s.is_empty())
            {
                devices.push("dbus:org.freedesktop.Notifications".to_owned());
            }
        }
        ResourceKind::WakeLock => {
            if Path::new("/run/systemd/system").exists() {
                devices.push("dbus:org.freedesktop.login1".to_owned());
            }
        }
        ResourceKind::Clipboard => {
            if let Some(wl) = env.get("WAYLAND_DISPLAY").filter(|s| !s.is_empty()) {
                devices.push(format!("wayland:{wl}"));
            } else if let Some(disp) = env.get("DISPLAY").filter(|s| !s.is_empty()) {
                devices.push(format!("x11:{disp}"));
            }
        }
        ResourceKind::VideoCodec => {
            if let Ok(entries) = std::fs::read_dir("/dev/dri") {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.starts_with("renderD") {
                        devices.push(format!("/dev/dri/{name}"));
                    }
                }
            }
            devices.push("gstreamer:software".to_owned());
        }
        ResourceKind::Speech => {
            devices.push("espeak-ng".to_owned());
        }
    }
    devices
}

pub fn stop_linux_connection(
    conn: &ResourceConnection,
    dispatcher: &dyn StopDispatcher,
) -> Result<()> {
    dispatcher.request_guest_stop(conn)
}
