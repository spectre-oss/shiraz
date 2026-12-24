// SPDX-License-Identifier: GPL-3.0-only
//! Daemon `control.sock` NDJSON and `status.json` codecs (`spectre_daemon.py`).

use serde::{Deserialize, Serialize};
use serde_json::Value;
use shiraz_types::limits::{MAX_DAEMON_REPLY_BYTES, MAX_DAEMON_REQUEST_BYTES};

use crate::error::{Result, WireError};
use crate::json_strict;

pub const MAX_REQUEST_BYTES: usize = MAX_DAEMON_REQUEST_BYTES;
pub const MAX_REPLY_BYTES: usize = MAX_DAEMON_REPLY_BYTES;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DaemonState {
    Starting,
    Warming,
    Ready,
    Disabled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledAppSummary {
    pub package: String,
    pub label: String,
    pub desktop_id: String,
    pub version: String,
    pub apk_sha256: String,
    pub aot_compiled: bool,
    pub running: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    Microphone,
    Camera,
    AudioOutput,
    Location,
    Sensor,
    Notification,
    WakeLock,
    Clipboard,
    VideoCodec,
    Speech,
}

impl ResourceKind {
    pub const ALL: &'static [Self] = &[
        Self::Microphone,
        Self::Camera,
        Self::AudioOutput,
        Self::Location,
        Self::Sensor,
        Self::Notification,
        Self::WakeLock,
        Self::Clipboard,
        Self::VideoCodec,
        Self::Speech,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Microphone => "microphone",
            Self::Camera => "camera",
            Self::AudioOutput => "audio_output",
            Self::Location => "location",
            Self::Sensor => "sensor",
            Self::Notification => "notification",
            Self::WakeLock => "wake_lock",
            Self::Clipboard => "clipboard",
            Self::VideoCodec => "video_codec",
            Self::Speech => "speech",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let normalized = raw.trim().to_ascii_lowercase().replace('-', "_");
        match normalized.as_str() {
            "microphone" | "mic" => Some(Self::Microphone),
            "camera" => Some(Self::Camera),
            "audio_output" => Some(Self::AudioOutput),
            "location" => Some(Self::Location),
            "sensor" => Some(Self::Sensor),
            "notification" => Some(Self::Notification),
            "wake_lock" | "wakelock" => Some(Self::WakeLock),
            "clipboard" => Some(Self::Clipboard),
            "video_codec" => Some(Self::VideoCodec),
            "speech" => Some(Self::Speech),
            _ => None,
        }
    }
}

impl std::fmt::Display for ResourceKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceState {
    InUse,
    Idle,
    Stopping,
}

impl ResourceState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::InUse => "in_use",
            Self::Idle => "idle",
            Self::Stopping => "stopping",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let normalized = raw.trim().to_ascii_lowercase().replace('-', "_");
        match normalized.as_str() {
            "in_use" => Some(Self::InUse),
            "idle" => Some(Self::Idle),
            "stopping" => Some(Self::Stopping),
            _ => None,
        }
    }
}

impl std::fmt::Display for ResourceState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceConnection {
    pub id: String,
    pub kind: ResourceKind,
    pub package: String,
    pub pid: u32,
    pub backend: String,
    pub device: String,
    pub state: ResourceState,
    pub opened_at_ms: u64,
    pub last_active_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_tag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceKindSummary {
    pub kind: ResourceKind,
    pub in_use: usize,
    pub idle: usize,
    pub stopping: usize,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub available: bool,
    pub state: DaemonState,
    pub pid: u32,
    pub warm_ram_mb: u64,
    pub warm_files: u64,
    pub warm_pool_ready: bool,
    pub aot_boot_ready: bool,
    pub aot_framework_ready: bool,
    pub prewarm_memory: bool,
    pub aot_enabled: bool,
    pub sandbox: bool,
    pub last_launch_ms: Option<u64>,
    pub error: String,
    pub running_packages: Vec<String>,
    pub installed_apps: Vec<InstalledAppSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_resources: Vec<ResourceConnection>,
}

fn sort_json_keys(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut sorted = std::collections::BTreeMap::new();
            for (k, v) in map {
                sorted.insert(k, sort_json_keys(v));
            }
            Value::Object(sorted.into_iter().collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sort_json_keys).collect()),
        other => other,
    }
}

impl DaemonStatus {
    pub fn encode_status_json(&self) -> Result<String> {
        let val = serde_json::to_value(self).map_err(|e| WireError::DaemonIpc(e.to_string()))?;
        let sorted = sort_json_keys(val);
        let mut s = serde_json::to_string_pretty(&sorted)
            .map_err(|e| WireError::DaemonIpc(e.to_string()))?;
        s.push('\n');
        Ok(s)
    }

    pub fn decode_status_json(bytes: &[u8]) -> Result<Self> {
        let val = json_strict::parse_strict_value(bytes)?;
        serde_json::from_value(val).map_err(|e| WireError::DaemonIpc(e.to_string()))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ConfigureArgs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prewarm_memory: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub aot_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wayland_display: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dbus_address: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchArgs {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub use_sdk: Option<shiraz_types::android::SdkLevel>,
    pub package: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frames: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_code: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_google_services: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wayland_display: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DaemonRequest {
    Status,
    Configure(ConfigureArgs),
    Launch(LaunchArgs),
    Stop {
        package: String,
    },
    StopAll,
    Install {
        apk: String,
        compile_aot: Option<bool>,
    },
    Uninstall {
        package: String,
    },
    ListResources {
        package: Option<String>,
        kind: Option<ResourceKind>,
    },
    StopResource {
        connection_id: Option<String>,
        package: Option<String>,
        kind: Option<ResourceKind>,
    },
    Refresh,
    Shutdown,
}

impl DaemonRequest {
    pub fn to_json_value(&self) -> Result<Value> {
        let mut obj = serde_json::Map::new();
        match self {
            Self::Status => {
                obj.insert("cmd".into(), Value::String("status".into()));
            }
            Self::Configure(args) => {
                let v =
                    serde_json::to_value(args).map_err(|e| WireError::DaemonIpc(e.to_string()))?;
                if let Value::Object(map) = v {
                    obj = map;
                }
                obj.insert("cmd".into(), Value::String("configure".into()));
            }
            Self::Launch(args) => {
                if args.package.trim().is_empty() {
                    return Err(WireError::DaemonIpc("launch requires package".to_owned()));
                }
                let v =
                    serde_json::to_value(args).map_err(|e| WireError::DaemonIpc(e.to_string()))?;
                if let Value::Object(map) = v {
                    obj = map;
                }
                obj.insert("cmd".into(), Value::String("launch".into()));
            }
            Self::Stop { package } => {
                if package.trim().is_empty() {
                    return Err(WireError::DaemonIpc("stop requires package".to_owned()));
                }
                obj.insert("cmd".into(), Value::String("stop".into()));
                obj.insert("package".into(), Value::String(package.clone()));
            }
            Self::StopAll => {
                obj.insert("cmd".into(), Value::String("stop_all".into()));
            }
            Self::Install { apk, compile_aot } => {
                obj.insert("cmd".into(), Value::String("install".into()));
                obj.insert("apk".into(), Value::String(apk.clone()));
                if let Some(ca) = compile_aot {
                    obj.insert("compile_aot".into(), Value::Bool(*ca));
                }
            }
            Self::Uninstall { package } => {
                obj.insert("cmd".into(), Value::String("uninstall".into()));
                obj.insert("package".into(), Value::String(package.clone()));
            }
            Self::ListResources { package, kind } => {
                obj.insert("cmd".into(), Value::String("list_resources".into()));
                if let Some(pkg) = package {
                    obj.insert("package".into(), Value::String(pkg.clone()));
                }
                if let Some(k) = kind {
                    obj.insert("kind".into(), Value::String(k.as_str().to_owned()));
                }
            }
            Self::StopResource {
                connection_id,
                package,
                kind,
            } => {
                obj.insert("cmd".into(), Value::String("stop_resource".into()));
                if let Some(cid) = connection_id {
                    obj.insert("connection_id".into(), Value::String(cid.clone()));
                }
                if let Some(pkg) = package {
                    obj.insert("package".into(), Value::String(pkg.clone()));
                }
                if let Some(k) = kind {
                    obj.insert("kind".into(), Value::String(k.as_str().to_owned()));
                }
            }
            Self::Refresh => {
                obj.insert("cmd".into(), Value::String("refresh".into()));
            }
            Self::Shutdown => {
                obj.insert("cmd".into(), Value::String("shutdown".into()));
            }
        }
        Ok(Value::Object(obj))
    }

    pub fn encode_line(&self) -> Result<Vec<u8>> {
        let val = self.to_json_value()?;
        let mut bytes = json_strict::to_compact_json_bytes(&val)?;
        bytes.push(b'\n');
        if bytes.len() > MAX_REQUEST_BYTES {
            return Err(WireError::DaemonIpc(
                "Daemon request exceeds 64 KiB".to_owned(),
            ));
        }
        Ok(bytes)
    }

    pub fn decode_line(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_REQUEST_BYTES {
            return Err(WireError::DaemonIpc(
                "Daemon request exceeds 64 KiB".to_owned(),
            ));
        }
        let line = bytes.split(|&b| b == b'\n').next().unwrap_or(bytes);
        let trimmed = std::str::from_utf8(line)
            .map_err(|_| WireError::InvalidUtf8)?
            .trim();
        if trimmed.is_empty() {
            return Err(WireError::DaemonIpc("Empty daemon request".to_owned()));
        }
        let val = json_strict::parse_strict_value(trimmed.as_bytes())?;
        let mut obj = match val {
            Value::Object(m) => m,
            _ => {
                return Err(WireError::DaemonIpc(
                    "JSON request must be an object".to_owned(),
                ));
            }
        };
        let cmd_raw = obj
            .remove("cmd")
            .and_then(|v| match v {
                Value::String(s) => Some(s),
                Value::Null => Some(String::new()),
                _ => None,
            })
            .unwrap_or_default();
        let cmd = cmd_raw.trim().to_ascii_lowercase();
        match cmd.as_str() {
            "status" => Ok(Self::Status),
            "configure" => {
                let mut args: ConfigureArgs = serde_json::from_value(Value::Object(obj))
                    .map_err(|e| WireError::DaemonIpc(e.to_string()))?;
                if let Some(w) = args.width.filter(|&w| w > 0) {
                    args.width = Some(w.clamp(120, 8192));
                }
                if let Some(h) = args.height.filter(|&h| h > 0) {
                    args.height = Some(h.clamp(120, 8192));
                }
                if let Some(scale) = args.scale
                    && (!scale.is_finite() || scale <= 0.0)
                {
                    return Err(WireError::DaemonIpc(
                        "Scale must be a positive finite number".to_owned(),
                    ));
                }
                Ok(Self::Configure(args))
            }
            "launch" => {
                let args: LaunchArgs = serde_json::from_value(Value::Object(obj))
                    .map_err(|e| WireError::DaemonIpc(e.to_string()))?;
                if args.package.trim().is_empty() {
                    return Err(WireError::DaemonIpc("launch requires package".to_owned()));
                }
                Ok(Self::Launch(args))
            }
            "stop" => {
                let pkg = obj
                    .get("package")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| WireError::DaemonIpc("stop requires package".to_owned()))?;
                Ok(Self::Stop {
                    package: pkg.to_owned(),
                })
            }
            "stop_all" | "stop-all" => Ok(Self::StopAll),
            "install" => {
                let apk = obj
                    .get("apk")
                    .and_then(Value::as_str)
                    .ok_or_else(|| WireError::DaemonIpc("install requires apk".to_owned()))?
                    .to_owned();
                let compile_aot = match obj.get("compile_aot") {
                    None => None,
                    Some(Value::Null) => Some(false),
                    Some(Value::Bool(b)) => Some(*b),
                    Some(_) => {
                        return Err(WireError::DaemonIpc("Invalid compile_aot".to_owned()));
                    }
                };
                Ok(Self::Install { apk, compile_aot })
            }
            "uninstall" => {
                let package = obj
                    .get("package")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or_default()
                    .to_owned();
                Ok(Self::Uninstall { package })
            }
            "list_resources" | "list-resources" => {
                let package = parse_optional_nonempty_str(&obj, "package")?;
                let kind = parse_optional_resource_kind(&obj, "kind")?;
                Ok(Self::ListResources { package, kind })
            }
            "stop_resource" | "stop-resource" => {
                let connection_id = parse_optional_nonempty_str(&obj, "connection_id")?;
                let package = parse_optional_nonempty_str(&obj, "package")?;
                let kind = parse_optional_resource_kind(&obj, "kind")?;
                Ok(Self::StopResource {
                    connection_id,
                    package,
                    kind,
                })
            }
            "refresh" => Ok(Self::Refresh),
            "shutdown" => Ok(Self::Shutdown),
            _ => Err(WireError::DaemonIpc(format!(
                "Unknown daemon command: {cmd:?}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledReceipt {
    pub package: String,
    pub label: String,
    pub version: String,
    pub apk_sha256: String,
    pub uid: u32,
    pub desktop_id: String,
    pub desktop_file: String,
    pub icon_file: String,
    pub aot_compiled: bool,
    pub aot_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UninstalledReceipt {
    pub package: String,
    pub retired: bool,
    pub removed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonReply {
    Error {
        error: String,
    },
    Status {
        status: Box<DaemonStatus>,
    },
    LaunchAlreadyRunning {
        package: String,
        pid: i32,
    },
    LaunchStarted {
        package: String,
        pid: i32,
        launch_ms: u64,
        desktop_id: String,
        aot_ready: bool,
    },
    Stop {
        package: Option<String>,
        stopped: bool,
    },
    StopAll {
        stopped: Vec<String>,
    },
    Install {
        installed: InstalledReceipt,
    },
    Uninstall {
        uninstalled: UninstalledReceipt,
    },
    Resources {
        connections: Vec<ResourceConnection>,
        summary: Vec<ResourceKindSummary>,
    },
    StopResource {
        stopped_ids: Vec<String>,
        failed: Vec<String>,
    },
    Shutdown,
}

impl DaemonReply {
    pub fn to_json_value(&self) -> Result<Value> {
        let mut map = serde_json::Map::new();
        match self {
            Self::Error { error } => {
                map.insert("ok".into(), Value::Bool(false));
                map.insert("error".into(), Value::String(error.clone()));
            }
            Self::Status { status } => {
                map.insert("ok".into(), Value::Bool(true));
                map.insert(
                    "status".into(),
                    serde_json::to_value(status)
                        .map_err(|e| WireError::DaemonIpc(e.to_string()))?,
                );
            }
            Self::LaunchAlreadyRunning { package, pid } => {
                map.insert("ok".into(), Value::Bool(true));
                map.insert("package".into(), Value::String(package.clone()));
                map.insert("pid".into(), Value::from(*pid));
                map.insert("already_running".into(), Value::Bool(true));
            }
            Self::LaunchStarted {
                package,
                pid,
                launch_ms,
                desktop_id,
                aot_ready,
            } => {
                map.insert("ok".into(), Value::Bool(true));
                map.insert("package".into(), Value::String(package.clone()));
                map.insert("pid".into(), Value::from(*pid));
                map.insert("launch_ms".into(), Value::from(*launch_ms));
                map.insert("desktop_id".into(), Value::String(desktop_id.clone()));
                map.insert("aot_ready".into(), Value::Bool(*aot_ready));
            }
            Self::Stop { package, stopped } => {
                map.insert("ok".into(), Value::Bool(true));
                if let Some(pkg) = package {
                    map.insert("package".into(), Value::String(pkg.clone()));
                }
                map.insert("stopped".into(), Value::Bool(*stopped));
            }
            Self::StopAll { stopped } => {
                map.insert("ok".into(), Value::Bool(true));
                map.insert(
                    "stopped".into(),
                    Value::Array(stopped.iter().cloned().map(Value::String).collect()),
                );
            }
            Self::Install { installed } => {
                map.insert("ok".into(), Value::Bool(true));
                map.insert(
                    "installed".into(),
                    serde_json::to_value(installed)
                        .map_err(|e| WireError::DaemonIpc(e.to_string()))?,
                );
            }
            Self::Uninstall { uninstalled } => {
                map.insert("ok".into(), Value::Bool(true));
                map.insert(
                    "uninstalled".into(),
                    serde_json::to_value(uninstalled)
                        .map_err(|e| WireError::DaemonIpc(e.to_string()))?,
                );
            }
            Self::Resources {
                connections,
                summary,
            } => {
                map.insert("ok".into(), Value::Bool(true));
                map.insert(
                    "connections".into(),
                    serde_json::to_value(connections)
                        .map_err(|e| WireError::DaemonIpc(e.to_string()))?,
                );
                map.insert(
                    "summary".into(),
                    serde_json::to_value(summary)
                        .map_err(|e| WireError::DaemonIpc(e.to_string()))?,
                );
            }
            Self::StopResource {
                stopped_ids,
                failed,
            } => {
                map.insert("ok".into(), Value::Bool(failed.is_empty()));
                map.insert(
                    "stopped_ids".into(),
                    Value::Array(stopped_ids.iter().cloned().map(Value::String).collect()),
                );
                map.insert(
                    "failed".into(),
                    Value::Array(failed.iter().cloned().map(Value::String).collect()),
                );
            }
            Self::Shutdown => {
                map.insert("ok".into(), Value::Bool(true));
                map.insert("shutting_down".into(), Value::Bool(true));
            }
        }
        Ok(Value::Object(map))
    }

    pub fn encode_line(&self) -> Result<Vec<u8>> {
        let val = self.to_json_value()?;
        let mut bytes = json_strict::to_compact_json_bytes(&val)?;
        bytes.push(b'\n');
        if bytes.len() > MAX_REPLY_BYTES {
            return Err(WireError::DaemonIpc(
                "Daemon reply exceeds 2 MiB".to_owned(),
            ));
        }
        Ok(bytes)
    }

    pub fn decode_line_value(bytes: &[u8]) -> Result<Value> {
        if bytes.len() > MAX_REPLY_BYTES {
            return Err(WireError::DaemonIpc(
                "Daemon reply exceeds 2 MiB".to_owned(),
            ));
        }
        let line = bytes.split(|&b| b == b'\n').next().unwrap_or(bytes);
        let trimmed = std::str::from_utf8(line)
            .map_err(|_| WireError::InvalidUtf8)?
            .trim();
        if trimmed.is_empty() {
            return Err(WireError::DaemonIpc(
                "Empty reply from Shiraz daemon".to_owned(),
            ));
        }
        let val = json_strict::parse_strict_value(trimmed.as_bytes())?;
        if !val.is_object() {
            return Err(WireError::DaemonIpc(
                "Invalid JSON reply from Shiraz daemon".to_owned(),
            ));
        }
        Ok(val)
    }
}

fn parse_optional_nonempty_str(
    obj: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<String>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                Err(WireError::DaemonIpc(format!("Invalid empty {key} filter")))
            } else {
                Ok(Some(trimmed.to_owned()))
            }
        }
        Some(_) => Err(WireError::DaemonIpc(format!(
            "Invalid {key}: expected string"
        ))),
    }
}

fn parse_optional_resource_kind(
    obj: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<ResourceKind>> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(raw)) => ResourceKind::parse(raw)
            .map(Some)
            .ok_or_else(|| WireError::DaemonIpc(format!("Unknown resource kind: {raw:?}"))),
        Some(_) => Err(WireError::DaemonIpc(format!(
            "Invalid {key}: expected resource kind string"
        ))),
    }
}
