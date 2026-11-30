// SPDX-License-Identifier: GPL-3.0-only
//! Private job-worker work queue wire codec (`job_work_wire.py`).

use std::collections::BTreeSet;

use serde_json::{Map, Value};
use shiraz_types::limits::MAX_JOB_DEFINITION_BYTES;

use crate::base64;
use crate::error::{Result, WireError};
use crate::json_strict;

pub const MAX_PAYLOAD: usize = MAX_JOB_DEFINITION_BYTES;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobWorkRequest {
    WorkDequeue,
    WorkComplete { id: i32 },
}

impl JobWorkRequest {
    pub fn decode_json(bytes: &[u8]) -> Result<Self> {
        let val = json_strict::parse_strict_value(bytes)?;
        let obj = val
            .as_object()
            .ok_or_else(|| WireError::JobWork("Invalid job work operation".to_owned()))?;
        let op = obj
            .get("op")
            .and_then(Value::as_str)
            .ok_or_else(|| WireError::JobWork("Invalid job work operation".to_owned()))?;
        let actual: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
        match op {
            "work_dequeue" => {
                if actual != BTreeSet::from(["op"]) {
                    return Err(WireError::JobWork("Invalid job work fields".to_owned()));
                }
                Ok(Self::WorkDequeue)
            }
            "work_complete" => {
                if actual != BTreeSet::from(["op", "id"]) {
                    return Err(WireError::JobWork("Invalid job work fields".to_owned()));
                }
                let id_val = &obj["id"];
                if id_val.is_boolean() || id_val.is_f64() {
                    return Err(WireError::JobWork("Invalid job work id".to_owned()));
                }
                let id = id_val
                    .as_i64()
                    .and_then(|n| i32::try_from(n).ok())
                    .filter(|&n| n >= 1)
                    .ok_or_else(|| WireError::JobWork("Invalid job work id".to_owned()))?;
                Ok(Self::WorkComplete { id })
            }
            _ => Err(WireError::JobWork("Invalid job work operation".to_owned())),
        }
    }

    pub fn encode_json(&self) -> Result<Vec<u8>> {
        let mut map = Map::new();
        match self {
            Self::WorkDequeue => {
                map.insert("op".into(), Value::String("work_dequeue".into()));
            }
            Self::WorkComplete { id } => {
                if *id < 1 {
                    return Err(WireError::JobWork("Invalid job work id".to_owned()));
                }
                map.insert("op".into(), Value::String("work_complete".into()));
                map.insert("id".into(), Value::from(*id));
            }
        }
        json_strict::to_compact_json_bytes(&Value::Object(map))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobWorkItemWire {
    pub id: i32,
    pub deliveries: i32,
    pub payload: Vec<u8>,
}

impl JobWorkItemWire {
    pub fn to_json_value(&self) -> Result<Value> {
        if self.id < 1 || self.deliveries < 0 {
            return Err(WireError::JobWork("Invalid job work item ID".to_owned()));
        }
        if self.payload.is_empty() || self.payload.len() > MAX_PAYLOAD {
            return Err(WireError::JobWork(
                "Invalid job work payload size".to_owned(),
            ));
        }
        let mut map = Map::new();
        map.insert("id".into(), Value::from(self.id));
        map.insert("deliveries".into(), Value::from(self.deliveries));
        map.insert(
            "payload".into(),
            Value::String(base64::encode(&self.payload)),
        );
        Ok(Value::Object(map))
    }

    pub fn from_json_value(val: &Value) -> Result<Self> {
        let obj = val
            .as_object()
            .ok_or_else(|| WireError::JobWork("Invalid job work item".to_owned()))?;
        let keys: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
        if keys != BTreeSet::from(["id", "deliveries", "payload"]) {
            return Err(WireError::JobWork(
                "Invalid job work item fields".to_owned(),
            ));
        }
        let id = strict_i32(&obj["id"])
            .filter(|&n| n >= 1)
            .ok_or_else(|| WireError::JobWork("Invalid job work item id".to_owned()))?;
        let deliveries = strict_i32(&obj["deliveries"])
            .filter(|&n| n >= 0)
            .ok_or_else(|| WireError::JobWork("Invalid deliveries count".to_owned()))?;
        let b64 = obj["payload"]
            .as_str()
            .ok_or_else(|| WireError::JobWork("Invalid payload".to_owned()))?;
        let payload = base64::decode_bounded(b64, MAX_PAYLOAD)?;
        Ok(Self {
            id,
            deliveries,
            payload,
        })
    }
}

fn strict_i32(val: &Value) -> Option<i32> {
    if val.is_boolean() || val.is_f64() {
        return None;
    }
    val.as_i64().and_then(|n| i32::try_from(n).ok())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobWorkReply {
    Dequeue {
        item: Option<JobWorkItemWire>,
        drained: bool,
    },
    Complete {
        completed: bool,
        drained: bool,
    },
}

impl JobWorkReply {
    pub fn encode_json(&self) -> Result<Vec<u8>> {
        let mut map = Map::new();
        map.insert("ok".into(), Value::Bool(true));
        match self {
            Self::Dequeue { item, drained } => {
                let item_val = match item {
                    Some(w) => w.to_json_value()?,
                    None => Value::Null,
                };
                map.insert("item".into(), item_val);
                map.insert("drained".into(), Value::Bool(*drained));
            }
            Self::Complete { completed, drained } => {
                map.insert("completed".into(), Value::Bool(*completed));
                map.insert("drained".into(), Value::Bool(*drained));
            }
        }
        json_strict::to_compact_json_bytes(&Value::Object(map))
    }

    pub fn decode_dequeue_json(bytes: &[u8]) -> Result<Self> {
        let val = json_strict::parse_strict_value(bytes)?;
        let obj = val
            .as_object()
            .ok_or_else(|| WireError::JobWork("Invalid reply".to_owned()))?;
        let keys: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
        if keys != BTreeSet::from(["ok", "item", "drained"]) || obj["ok"].as_bool() != Some(true) {
            return Err(WireError::JobWork("Invalid dequeue reply".to_owned()));
        }
        let drained = obj["drained"]
            .as_bool()
            .ok_or_else(|| WireError::JobWork("Invalid drained flag".to_owned()))?;
        let item = if obj["item"].is_null() {
            None
        } else {
            Some(JobWorkItemWire::from_json_value(&obj["item"])?)
        };
        Ok(Self::Dequeue { item, drained })
    }

    pub fn decode_complete_json(bytes: &[u8]) -> Result<Self> {
        let val = json_strict::parse_strict_value(bytes)?;
        let obj = val
            .as_object()
            .ok_or_else(|| WireError::JobWork("Invalid reply".to_owned()))?;
        let keys: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
        if keys != BTreeSet::from(["ok", "completed", "drained"])
            || obj["ok"].as_bool() != Some(true)
        {
            return Err(WireError::JobWork("Invalid complete reply".to_owned()));
        }
        let completed = obj["completed"]
            .as_bool()
            .ok_or_else(|| WireError::JobWork("Invalid completed flag".to_owned()))?;
        let drained = obj["drained"]
            .as_bool()
            .ok_or_else(|| WireError::JobWork("Invalid drained flag".to_owned()))?;
        Ok(Self::Complete { completed, drained })
    }
}
