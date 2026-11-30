// SPDX-License-Identifier: GPL-3.0-only
//! Host stdio control protocol (`protocol: 1`) codec (`host_control.py`).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use shiraz_types::limits::{
    HOST_CONTROL_PROTOCOL_VERSION, MAX_CONTROL_ERROR_LEN, MAX_HOST_CONTROL_LINE, UID_MAX, UID_MIN,
};
use shiraz_types::{LaunchId, LaunchSettings, Sha256, Uid, is_valid_java_name, normalize_settings};

use crate::error::{Result, WireError};
use crate::json_strict;

pub const PROTOCOL: u32 = HOST_CONTROL_PROTOCOL_VERSION;
pub const READY_BANNER: &str = "{\"ready\":true,\"protocol\":1}\n";
pub const MAX_LINE_BYTES: usize = MAX_HOST_CONTROL_LINE;
pub const MAX_ERROR_LEN: usize = MAX_CONTROL_ERROR_LEN;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Requester {
    pub package: String,
    pub launch_id: LaunchId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControlOp {
    Start {
        package: String,
        sha256: Sha256,
        requester: Option<Requester>,
        settings: LaunchSettings,
    },
    Stop {
        package: String,
        launch_id: LaunchId,
    },
    Retire {
        package: String,
        sha256: Sha256,
        uid: Uid,
    },
    Quiesce {
        package: String,
        sha256: Sha256,
        uid: Uid,
    },
    Resume {
        package: String,
        sha256: Sha256,
        uid: Uid,
    },
    Identity {
        package: String,
    },
    Status,
    Shutdown,
}

fn req_str<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    obj.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| WireError::InvalidControlRequest(format!("Missing or non-string {key}")))
}

fn validate_java_pkg(raw: &str) -> Result<String> {
    if !is_valid_java_name(raw) {
        return Err(WireError::InvalidControlRequest(
            "Invalid package".to_owned(),
        ));
    }
    Ok(raw.to_owned())
}

fn parse_strict_uid(val: &Value) -> Result<Uid> {
    if val.is_boolean() || val.is_f64() {
        return Err(WireError::InvalidControlRequest(
            "Invalid package UID".to_owned(),
        ));
    }
    let raw = val
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| WireError::InvalidControlRequest("Invalid package UID".to_owned()))?;
    if !(UID_MIN..=UID_MAX).contains(&raw) {
        return Err(WireError::InvalidControlRequest(
            "Invalid package UID".to_owned(),
        ));
    }
    Ok(Uid::new(raw)?)
}

fn parse_requester(val: &Value) -> Result<Requester> {
    let obj = val
        .as_object()
        .ok_or_else(|| WireError::InvalidControlRequest("Invalid requester identity".to_owned()))?;
    let keys: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
    if keys != BTreeSet::from(["launch_id", "package"]) {
        return Err(WireError::InvalidControlRequest(
            "Invalid requester identity".to_owned(),
        ));
    }
    let package = validate_java_pkg(req_str(obj, "package")?)?;
    let launch_id = LaunchId::parse(req_str(obj, "launch_id")?)
        .map_err(|_| WireError::InvalidControlRequest("Invalid requester launch_id".to_owned()))?;
    Ok(Requester { package, launch_id })
}

pub fn decode_control_frame(line_bytes: &[u8]) -> Result<ControlOp> {
    if line_bytes.is_empty() || line_bytes.len() > MAX_LINE_BYTES || !line_bytes.ends_with(b"\n") {
        return Err(WireError::InvalidControlFrame);
    }
    let val = json_strict::parse_strict_value(line_bytes)
        .map_err(|e| WireError::InvalidControlRequest(e.to_string()))?;
    let obj = val.as_object().ok_or_else(|| {
        WireError::InvalidControlRequest("Control request must be an object".to_owned())
    })?;
    let op = obj
        .get("op")
        .and_then(Value::as_str)
        .ok_or_else(|| WireError::InvalidControlRequest("Missing control op".to_owned()))?;

    let mut expected: BTreeSet<&str> = match op {
        "start" => BTreeSet::from(["op", "package", "sha256"]),
        "stop" => BTreeSet::from(["op", "package", "launch_id"]),
        "retire" | "quiesce" | "resume" => BTreeSet::from(["op", "package", "sha256", "uid"]),
        "identity" => BTreeSet::from(["op", "package"]),
        "status" | "shutdown" => BTreeSet::from(["op"]),
        _ => {
            return Err(WireError::InvalidControlRequest(
                "Unsupported control request".to_owned(),
            ));
        }
    };
    if op == "start" && obj.contains_key("requester") {
        expected.insert("requester");
    }
    if op == "start" && obj.contains_key("settings") {
        expected.insert("settings");
    }
    let actual: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
    if actual != expected {
        return Err(WireError::InvalidControlRequest(
            "Unsupported control request fields".to_owned(),
        ));
    }

    match op {
        "start" => {
            let package = validate_java_pkg(req_str(obj, "package")?)?;
            let sha256 = Sha256::parse(req_str(obj, "sha256")?)
                .map_err(|_| WireError::InvalidControlRequest("Invalid APK digest".to_owned()))?;
            let requester = obj.get("requester").map(parse_requester).transpose()?;
            let settings = normalize_settings(obj.get("settings"))
                .map_err(|e| WireError::InvalidControlRequest(e.to_string()))?;
            Ok(ControlOp::Start {
                package,
                sha256,
                requester,
                settings,
            })
        }
        "stop" => {
            let package = validate_java_pkg(req_str(obj, "package")?)?;
            let launch_id = LaunchId::parse(req_str(obj, "launch_id")?).map_err(|_| {
                WireError::InvalidControlRequest("Invalid launch identity".to_owned())
            })?;
            Ok(ControlOp::Stop { package, launch_id })
        }
        "retire" | "quiesce" | "resume" => {
            let package = validate_java_pkg(req_str(obj, "package")?)?;
            let sha256 = Sha256::parse(req_str(obj, "sha256")?)
                .map_err(|_| WireError::InvalidControlRequest("Invalid APK digest".to_owned()))?;
            let uid_val = obj.get("uid").ok_or_else(|| {
                WireError::InvalidControlRequest("Invalid package UID".to_owned())
            })?;
            let uid = parse_strict_uid(uid_val)?;
            Ok(match op {
                "retire" => ControlOp::Retire {
                    package,
                    sha256,
                    uid,
                },
                "quiesce" => ControlOp::Quiesce {
                    package,
                    sha256,
                    uid,
                },
                _ => ControlOp::Resume {
                    package,
                    sha256,
                    uid,
                },
            })
        }
        "identity" => {
            let package = validate_java_pkg(req_str(obj, "package")?)?;
            Ok(ControlOp::Identity { package })
        }
        "status" => Ok(ControlOp::Status),
        "shutdown" => Ok(ControlOp::Shutdown),
        _ => unreachable!(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostIdentity {
    pub package: String,
    pub uid: Uid,
    pub sha256: Sha256,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaunchFinishedEvent {
    pub package: String,
    pub launch_id: LaunchId,
    pub pid: u32,
    pub returncode: Option<i32>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ControlReply {
    Error {
        finished: Option<Vec<Value>>,
        error: String,
    },
    Start {
        finished: Vec<Value>,
        pid: u32,
        launch_id: LaunchId,
        stdout: String,
        stderr: String,
        inbox: Option<String>,
    },
    Stop {
        finished: Vec<Value>,
        stopped: bool,
    },
    Retire {
        finished: Vec<Value>,
        retired: bool,
    },
    Quiesce {
        finished: Vec<Value>,
        quiesced: bool,
    },
    Resume {
        finished: Vec<Value>,
        resumed: bool,
    },
    Identity {
        finished: Vec<Value>,
        found: bool,
        identity: Option<HostIdentity>,
        quiesced: bool,
    },
    Status {
        finished: Vec<Value>,
        running: Vec<String>,
    },
    Shutdown {
        finished: Vec<Value>,
    },
}

impl ControlReply {
    pub fn encode_line(&self) -> Result<Vec<u8>> {
        let mut map = Map::new();
        match self {
            Self::Error { finished, error } => {
                map.insert("ok".into(), Value::Bool(false));
                if let Some(events) = finished {
                    map.insert("finished".into(), Value::Array(events.clone()));
                }
                let truncated: String = error.chars().take(MAX_ERROR_LEN).collect();
                map.insert("error".into(), Value::String(truncated));
            }
            Self::Start {
                finished,
                pid,
                launch_id,
                stdout,
                stderr,
                inbox,
            } => {
                map.insert("ok".into(), Value::Bool(true));
                map.insert("finished".into(), Value::Array(finished.clone()));
                map.insert("pid".into(), Value::from(*pid));
                map.insert(
                    "launch_id".into(),
                    Value::String(launch_id.as_str().to_owned()),
                );
                map.insert("stdout".into(), Value::String(stdout.clone()));
                map.insert("stderr".into(), Value::String(stderr.clone()));
                if let Some(inb) = inbox {
                    map.insert("inbox".into(), Value::String(inb.clone()));
                }
            }
            Self::Stop { finished, stopped } => {
                map.insert("ok".into(), Value::Bool(true));
                map.insert("finished".into(), Value::Array(finished.clone()));
                map.insert("stopped".into(), Value::Bool(*stopped));
            }
            Self::Retire { finished, retired } => {
                map.insert("ok".into(), Value::Bool(true));
                map.insert("finished".into(), Value::Array(finished.clone()));
                map.insert("retired".into(), Value::Bool(*retired));
            }
            Self::Quiesce { finished, quiesced } => {
                map.insert("ok".into(), Value::Bool(true));
                map.insert("finished".into(), Value::Array(finished.clone()));
                map.insert("quiesced".into(), Value::Bool(*quiesced));
            }
            Self::Resume { finished, resumed } => {
                map.insert("ok".into(), Value::Bool(true));
                map.insert("finished".into(), Value::Array(finished.clone()));
                map.insert("resumed".into(), Value::Bool(*resumed));
            }
            Self::Identity {
                finished,
                found,
                identity,
                quiesced,
            } => {
                map.insert("ok".into(), Value::Bool(true));
                map.insert("finished".into(), Value::Array(finished.clone()));
                map.insert("found".into(), Value::Bool(*found));
                map.insert(
                    "identity".into(),
                    match identity {
                        Some(id) => serde_json::to_value(id)
                            .map_err(|e| WireError::InvalidJson(e.to_string()))?,
                        None => Value::Null,
                    },
                );
                map.insert("quiesced".into(), Value::Bool(*quiesced));
            }
            Self::Status { finished, running } => {
                map.insert("ok".into(), Value::Bool(true));
                map.insert("finished".into(), Value::Array(finished.clone()));
                map.insert(
                    "running".into(),
                    Value::Array(running.iter().cloned().map(Value::String).collect()),
                );
            }
            Self::Shutdown { finished } => {
                map.insert("ok".into(), Value::Bool(true));
                map.insert("finished".into(), Value::Array(finished.clone()));
            }
        }
        let mut bytes = json_strict::to_compact_json_bytes(&Value::Object(map))?;
        bytes.push(b'\n');
        Ok(bytes)
    }
}
