// SPDX-License-Identifier: GPL-3.0-only
//! PendingIntent wire request, reply, status, and live reference codecs (`pending_intent_wire.py`, `PendingIntentWire.java`).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use shiraz_types::limits::{
    MAX_PENDING_INTENT_FILL_BYTES, MAX_PENDING_INTENT_IDENTITY_BYTES,
    MAX_PENDING_INTENT_PAYLOAD_BYTES, UID_MAX, UID_MIN,
};
use shiraz_types::{Sha256, Uid, is_valid_java_name};

use crate::base64;
use crate::error::{Result, WireError};
use crate::json_strict;

pub const IDENTITY_LIMIT: usize = MAX_PENDING_INTENT_IDENTITY_BYTES;
pub const PAYLOAD_LIMIT: usize = MAX_PENDING_INTENT_PAYLOAD_BYTES;
pub const FILL_LIMIT: usize = MAX_PENDING_INTENT_FILL_BYTES;
pub const MAX_STATUS_BYTES: usize = 4096;
pub const MAX_REPLY_BYTES: usize = 65_536;
pub const LIVE_PREFIX: &[u8; 15] = b"SHIRAZ-LIVE-PI\0";

pub const FLAG_ONE_SHOT: u32 = 0x4000_0000;
pub const FLAG_NO_CREATE: u32 = 0x2000_0000;
pub const FLAG_CANCEL_CURRENT: u32 = 0x1000_0000;
pub const FLAG_UPDATE_CURRENT: u32 = 0x0800_0000;
pub const FLAG_IMMUTABLE: u32 = 0x0400_0000;
pub const FLAG_MUTABLE: u32 = 0x0200_0000;
pub const IDENTITY_FLAGS: u32 = FLAG_ONE_SHOT | FLAG_IMMUTABLE | FLAG_MUTABLE;
pub const ALL_FLAGS: u32 =
    IDENTITY_FLAGS | FLAG_NO_CREATE | FLAG_CANCEL_CURRENT | FLAG_UPDATE_CURRENT;

pub fn validate_kind(kind: i64) -> Result<u8> {
    if !(0..=3).contains(&kind) {
        return Err(WireError::PendingIntent(
            "Invalid PendingIntent kind".to_owned(),
        ));
    }
    Ok(kind as u8)
}

pub fn validate_request_code(code: i64) -> Result<i32> {
    i32::try_from(code)
        .map_err(|_| WireError::PendingIntent("Invalid PendingIntent request code".to_owned()))
}

pub fn validate_flags(flags: i64) -> Result<u32> {
    let raw = u32::try_from(flags)
        .map_err(|_| WireError::PendingIntent("Invalid PendingIntent flags".to_owned()))?;
    if (raw & !ALL_FLAGS) != 0 || ((raw & FLAG_IMMUTABLE) != 0 && (raw & FLAG_MUTABLE) != 0) {
        return Err(WireError::PendingIntent(
            "Invalid PendingIntent flags".to_owned(),
        ));
    }
    Ok(raw)
}

/// Parses `b"SHIRAZ-LIVE-PI\0<64-hex-nonce>:<64-hex-snapshot>"`.
pub fn parse_live_reference(payload: &[u8]) -> Result<Option<(Sha256, Sha256)>> {
    if !payload.starts_with(LIVE_PREFIX) {
        return Ok(None);
    }
    let rest = &payload[LIVE_PREFIX.len()..];
    if rest.len() != 64 + 1 + 64 || rest[64] != b':' {
        return Err(WireError::PendingIntent(
            "Invalid live PendingIntent reference".to_owned(),
        ));
    }
    let nonce_str = std::str::from_utf8(&rest[..64])
        .map_err(|_| WireError::PendingIntent("Invalid live PendingIntent reference".to_owned()))?;
    let snap_str = std::str::from_utf8(&rest[65..])
        .map_err(|_| WireError::PendingIntent("Invalid live PendingIntent reference".to_owned()))?;
    let nonce = Sha256::parse(nonce_str)
        .map_err(|_| WireError::PendingIntent("Invalid live PendingIntent reference".to_owned()))?;
    let snapshot = Sha256::parse(snap_str)
        .map_err(|_| WireError::PendingIntent("Invalid live PendingIntent reference".to_owned()))?;
    Ok(Some((nonce, snapshot)))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingIntentRequest {
    Obtain {
        kind: u8,
        request_code: i32,
        identity: Vec<u8>,
        payload: Vec<u8>,
        flags: u32,
    },
    Inspect {
        token: Sha256,
    },
    Cancel {
        token: Sha256,
    },
}

fn strict_i64(val: &Value, label: &str) -> Result<i64> {
    if val.is_boolean() || val.is_f64() {
        return Err(WireError::PendingIntent(format!("Invalid {label}")));
    }
    val.as_i64()
        .ok_or_else(|| WireError::PendingIntent(format!("Invalid {label}")))
}

impl PendingIntentRequest {
    pub fn decode_json(bytes: &[u8]) -> Result<Self> {
        let val = json_strict::parse_strict_value(bytes)?;
        let obj = val
            .as_object()
            .ok_or_else(|| WireError::PendingIntent("Request must be an object".to_owned()))?;
        let op = obj
            .get("op")
            .and_then(Value::as_str)
            .ok_or_else(|| WireError::PendingIntent("Missing op".to_owned()))?;
        let actual: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
        match op {
            "pending_intent_obtain" => {
                let expected =
                    BTreeSet::from(["op", "kind", "request_code", "identity", "payload", "flags"]);
                if actual != expected {
                    return Err(WireError::PendingIntent(
                        "Invalid PendingIntent registration fields".to_owned(),
                    ));
                }
                let kind = validate_kind(strict_i64(&obj["kind"], "kind")?)?;
                let request_code =
                    validate_request_code(strict_i64(&obj["request_code"], "request_code")?)?;
                let flags = validate_flags(strict_i64(&obj["flags"], "flags")?)?;
                let id_b64 = obj["identity"]
                    .as_str()
                    .ok_or_else(|| WireError::PendingIntent("Invalid identity".to_owned()))?;
                let pay_b64 = obj["payload"]
                    .as_str()
                    .ok_or_else(|| WireError::PendingIntent("Invalid payload".to_owned()))?;
                let identity = base64::decode_bounded(id_b64, IDENTITY_LIMIT)?;
                let payload = base64::decode_bounded(pay_b64, PAYLOAD_LIMIT)?;
                Ok(Self::Obtain {
                    kind,
                    request_code,
                    identity,
                    payload,
                    flags,
                })
            }
            "pending_intent_inspect" | "pending_intent_cancel" => {
                if actual != BTreeSet::from(["op", "token"]) {
                    return Err(WireError::PendingIntent(
                        "Invalid PendingIntent capability fields".to_owned(),
                    ));
                }
                let token_raw = obj["token"]
                    .as_str()
                    .ok_or_else(|| WireError::PendingIntent("Invalid token".to_owned()))?;
                let token = Sha256::parse(token_raw).map_err(|_| {
                    WireError::PendingIntent("Invalid PendingIntent capability".to_owned())
                })?;
                if op == "pending_intent_inspect" {
                    Ok(Self::Inspect { token })
                } else {
                    Ok(Self::Cancel { token })
                }
            }
            _ => Err(WireError::PendingIntent(
                "Unknown PendingIntent operation".to_owned(),
            )),
        }
    }

    pub fn encode_json(&self) -> Result<Vec<u8>> {
        let mut map = Map::new();
        match self {
            Self::Obtain {
                kind,
                request_code,
                identity,
                payload,
                flags,
            } => {
                validate_kind(i64::from(*kind))?;
                validate_flags(i64::from(*flags))?;
                if identity.is_empty() || identity.len() > IDENTITY_LIMIT {
                    return Err(WireError::PendingIntent(
                        "Invalid PendingIntent filter identity".to_owned(),
                    ));
                }
                if payload.is_empty() || payload.len() > PAYLOAD_LIMIT {
                    return Err(WireError::PendingIntent(
                        "Invalid PendingIntent snapshot".to_owned(),
                    ));
                }
                map.insert("op".into(), Value::String("pending_intent_obtain".into()));
                map.insert("kind".into(), Value::from(*kind));
                map.insert("request_code".into(), Value::from(*request_code));
                map.insert("flags".into(), Value::from(*flags));
                map.insert("identity".into(), Value::String(base64::encode(identity)));
                map.insert("payload".into(), Value::String(base64::encode(payload)));
            }
            Self::Inspect { token } => {
                map.insert("op".into(), Value::String("pending_intent_inspect".into()));
                map.insert("token".into(), Value::String(token.as_str().to_owned()));
            }
            Self::Cancel { token } => {
                map.insert("op".into(), Value::String("pending_intent_cancel".into()));
                map.insert("token".into(), Value::String(token.as_str().to_owned()));
            }
        }
        json_strict::to_compact_json_bytes(&Value::Object(map))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingIntentFacts {
    pub token: Sha256,
    pub package: String,
    pub uid: Uid,
    pub sha256: Sha256,
    pub kind: u8,
    pub flags: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingIntentReply {
    Ok {
        pending_intent: Option<PendingIntentFacts>,
    },
    Err {
        canceled: bool,
        error: String,
    },
}

impl PendingIntentReply {
    pub fn encode_json(&self) -> Result<Vec<u8>> {
        let mut map = Map::new();
        match self {
            Self::Ok { pending_intent } => {
                map.insert("ok".into(), Value::Bool(true));
                let pi_val = match pending_intent {
                    Some(facts) => {
                        if !is_valid_java_name(&facts.package) {
                            return Err(WireError::PendingIntent(
                                "Invalid package in PendingIntentFacts".to_owned(),
                            ));
                        }
                        validate_kind(i64::from(facts.kind))?;
                        validate_flags(i64::from(facts.flags))?;
                        serde_json::to_value(facts)
                            .map_err(|e| WireError::PendingIntent(e.to_string()))?
                    }
                    None => Value::Null,
                };
                map.insert("pending_intent".into(), pi_val);
            }
            Self::Err { canceled, error } => {
                map.insert("ok".into(), Value::Bool(false));
                if *canceled {
                    map.insert("canceled".into(), Value::Bool(true));
                }
                map.insert("error".into(), Value::String(error.clone()));
            }
        }
        let bytes = json_strict::to_compact_json_bytes(&Value::Object(map))?;
        if bytes.len() > MAX_REPLY_BYTES {
            return Err(WireError::PendingIntent(
                "PendingIntent reply limit".to_owned(),
            ));
        }
        Ok(bytes)
    }

    pub fn decode_json(bytes: &[u8]) -> Result<Self> {
        if bytes.is_empty() || bytes.len() > MAX_REPLY_BYTES {
            return Err(WireError::PendingIntent(
                "PendingIntent reply limit".to_owned(),
            ));
        }
        let val = json_strict::parse_strict_value(bytes)?;
        let obj = val
            .as_object()
            .ok_or_else(|| WireError::PendingIntent("Reply must be an object".to_owned()))?;
        let ok = obj
            .get("ok")
            .and_then(Value::as_bool)
            .ok_or_else(|| WireError::PendingIntent("Missing PendingIntent status".to_owned()))?;

        for k in obj.keys() {
            if !matches!(k.as_str(), "ok" | "canceled" | "error" | "pending_intent") {
                return Err(WireError::PendingIntent(
                    "Unknown PendingIntent reply field".to_owned(),
                ));
            }
        }

        if !ok {
            if obj.contains_key("pending_intent") {
                return Err(WireError::PendingIntent(
                    "Invalid PendingIntent denial".to_owned(),
                ));
            }
            let error = obj
                .get("error")
                .and_then(Value::as_str)
                .ok_or_else(|| WireError::PendingIntent("Invalid PendingIntent denial".to_owned()))?
                .to_owned();
            let canceled = match obj.get("canceled") {
                None => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => {
                    return Err(WireError::PendingIntent(
                        "Invalid PendingIntent canceled flag".to_owned(),
                    ));
                }
            };
            return Ok(Self::Err { canceled, error });
        }

        if obj.contains_key("error")
            || obj.contains_key("canceled")
            || !obj.contains_key("pending_intent")
        {
            return Err(WireError::PendingIntent(
                "Invalid PendingIntent success".to_owned(),
            ));
        }
        let pi_val = &obj["pending_intent"];
        if pi_val.is_null() {
            return Ok(Self::Ok {
                pending_intent: None,
            });
        }
        let facts_obj = pi_val.as_object().ok_or_else(|| {
            WireError::PendingIntent("Invalid PendingIntent facts object".to_owned())
        })?;
        let keys: BTreeSet<&str> = facts_obj.keys().map(String::as_str).collect();
        if keys != BTreeSet::from(["token", "package", "uid", "sha256", "kind", "flags"]) {
            return Err(WireError::PendingIntent(
                "Missing or unknown PendingIntent facts".to_owned(),
            ));
        }
        let token = Sha256::parse(
            facts_obj["token"]
                .as_str()
                .ok_or_else(|| WireError::PendingIntent("Invalid token".to_owned()))?,
        )
        .map_err(|_| WireError::PendingIntent("Invalid token".to_owned()))?;
        let package = facts_obj["package"]
            .as_str()
            .filter(|s| is_valid_java_name(s))
            .ok_or_else(|| WireError::PendingIntent("Invalid package".to_owned()))?
            .to_owned();
        let sha256 = Sha256::parse(
            facts_obj["sha256"]
                .as_str()
                .ok_or_else(|| WireError::PendingIntent("Invalid sha256".to_owned()))?,
        )
        .map_err(|_| WireError::PendingIntent("Invalid sha256".to_owned()))?;
        let uid_i64 = strict_i64(&facts_obj["uid"], "uid")?;
        let uid_u32 = u32::try_from(uid_i64)
            .ok()
            .filter(|u| (UID_MIN..=UID_MAX).contains(u))
            .ok_or_else(|| WireError::PendingIntent("Invalid uid".to_owned()))?;
        let uid = Uid::new(uid_u32)?;
        let kind = validate_kind(strict_i64(&facts_obj["kind"], "kind")?)?;
        let flags = validate_flags(strict_i64(&facts_obj["flags"], "flags")?)?;
        Ok(Self::Ok {
            pending_intent: Some(PendingIntentFacts {
                token,
                package,
                uid,
                sha256,
                kind,
                flags,
            }),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum PendingIntentStatus {
    Success = 0,
    Canceled = 1,
    Rejected = 2,
    Uncertain = 3,
}

impl PendingIntentStatus {
    pub fn decode_json(bytes: &[u8], delivery: bool) -> Result<Self> {
        if bytes.is_empty() || bytes.len() > MAX_STATUS_BYTES {
            return Err(WireError::PendingIntent(
                "PendingIntent status limit".to_owned(),
            ));
        }
        let val = json_strict::parse_strict_value(bytes)?;
        let obj = val
            .as_object()
            .ok_or_else(|| WireError::PendingIntent("Status must be an object".to_owned()))?;

        let mut ok = None;
        let mut canceled = None;
        let mut uncertain = None;
        let mut error = None;

        for (k, v) in obj {
            match k.as_str() {
                "ok" => {
                    ok =
                        Some(v.as_bool().ok_or_else(|| {
                            WireError::PendingIntent("Invalid ok field".to_owned())
                        })?);
                }
                "canceled" => {
                    canceled = Some(v.as_bool().ok_or_else(|| {
                        WireError::PendingIntent("Invalid canceled field".to_owned())
                    })?);
                }
                "uncertain" if delivery => {
                    uncertain = Some(v.as_bool().ok_or_else(|| {
                        WireError::PendingIntent("Invalid uncertain field".to_owned())
                    })?);
                }
                "error" if !delivery => {
                    error = Some(v.as_str().ok_or_else(|| {
                        WireError::PendingIntent("Invalid error field".to_owned())
                    })?);
                }
                _ => {
                    return Err(WireError::PendingIntent(
                        "Unknown PendingIntent status".to_owned(),
                    ));
                }
            }
        }

        let ok =
            ok.ok_or_else(|| WireError::PendingIntent("Missing PendingIntent status".to_owned()))?;
        if ok {
            if obj.len() != 1 {
                return Err(WireError::PendingIntent(
                    "Invalid PendingIntent success".to_owned(),
                ));
            }
            return Ok(Self::Success);
        }
        if delivery {
            let c = canceled
                .ok_or_else(|| WireError::PendingIntent("Invalid delivery failure".to_owned()))?;
            let u = uncertain
                .ok_or_else(|| WireError::PendingIntent("Invalid delivery failure".to_owned()))?;
            if c && u {
                return Err(WireError::PendingIntent(
                    "Invalid delivery failure".to_owned(),
                ));
            }
            return Ok(if c {
                Self::Canceled
            } else if u {
                Self::Uncertain
            } else {
                Self::Rejected
            });
        }
        if error.is_none() {
            return Err(WireError::PendingIntent(
                "Missing PendingIntent denial".to_owned(),
            ));
        }
        Ok(if canceled == Some(true) {
            Self::Canceled
        } else {
            Self::Rejected
        })
    }
}
