// SPDX-License-Identifier: GPL-3.0-only
//! Strict JSON parser rejecting duplicate object keys, NaN/Inf, trailing bytes, and excessive depth.

use std::fmt;

use serde::Serialize;
use serde::de::{self, DeserializeSeed, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};

use crate::error::{Result, WireError};

pub const DEFAULT_MAX_DEPTH: usize = 32;

pub struct StrictValueSeed {
    pub depth: usize,
    pub max_depth: usize,
}

impl StrictValueSeed {
    pub fn new(max_depth: usize) -> Self {
        Self {
            depth: 0,
            max_depth,
        }
    }
}

impl<'de> DeserializeSeed<'de> for StrictValueSeed {
    type Value = Value;

    fn deserialize<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for StrictValueSeed {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any valid JSON value with unique object keys")
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> std::result::Result<Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<Value, E> {
        Ok(Value::Number(Number::from(v)))
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Value, E> {
        Ok(Value::Number(Number::from(v)))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> std::result::Result<Value, E> {
        Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| de::Error::custom("non-finite JSON number"))
    }

    fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Value, E> {
        Ok(Value::String(v.to_owned()))
    }

    fn visit_string<E: de::Error>(self, v: String) -> std::result::Result<Value, E> {
        Ok(Value::String(v))
    }

    fn visit_none<E: de::Error>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_unit<E: de::Error>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Value, A::Error> {
        if self.depth >= self.max_depth {
            return Err(de::Error::custom("JSON nesting depth limit exceeded"));
        }
        let mut out = Vec::new();
        while let Some(item) = seq.next_element_seed(StrictValueSeed {
            depth: self.depth + 1,
            max_depth: self.max_depth,
        })? {
            out.push(item);
        }
        Ok(Value::Array(out))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
        if self.depth >= self.max_depth {
            return Err(de::Error::custom("JSON nesting depth limit exceeded"));
        }
        let mut out = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if out.contains_key(&key) {
                return Err(de::Error::custom(format!("Duplicate JSON field: {key}")));
            }
            let val = map.next_value_seed(StrictValueSeed {
                depth: self.depth + 1,
                max_depth: self.max_depth,
            })?;
            out.insert(key, val);
        }
        Ok(Value::Object(out))
    }
}

pub fn parse_strict_value(bytes: &[u8]) -> Result<Value> {
    parse_strict_value_with_depth(bytes, DEFAULT_MAX_DEPTH)
}

pub fn parse_strict_value_with_depth(bytes: &[u8], max_depth: usize) -> Result<Value> {
    let text = std::str::from_utf8(bytes).map_err(|_| WireError::InvalidUtf8)?;
    let mut de = serde_json::Deserializer::from_str(text);
    let value = StrictValueSeed::new(max_depth)
        .deserialize(&mut de)
        .map_err(|e| WireError::InvalidJson(e.to_string()))?;
    de.end()
        .map_err(|e| WireError::InvalidJson(e.to_string()))?;
    Ok(value)
}

pub fn to_compact_json_bytes<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|e| WireError::InvalidJson(e.to_string()))
}
