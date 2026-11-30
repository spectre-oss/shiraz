// SPDX-License-Identifier: GPL-3.0-only
//! Private host-to-worker sync dispatch binary payload codec (`sync_dispatch_wire.py`, `SyncDispatchRequest.java`).

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use shiraz_types::Sha256;
use shiraz_types::limits::{
    MAX_SYNC_DISPATCH_EXTRAS, MAX_SYNC_DISPATCH_FRAME_BYTES, MAX_SYNC_DISPATCH_STRING_BYTES,
    MAX_SYNC_REQUEST_JSON_BYTES,
};

use crate::error::{Result, WireError};

pub const OP_SYNC_DISPATCH: u32 = 3;
pub const MAX_STRING_BYTES: usize = MAX_SYNC_DISPATCH_STRING_BYTES;
pub const MAX_TEXT_CHARS: usize = 1024;
pub const MAX_EXTRA_STRING_CHARS: usize = 16_384;
pub const MAX_EXTRAS: usize = MAX_SYNC_DISPATCH_EXTRAS;
pub const MAX_FRAME_BYTES: usize = MAX_SYNC_DISPATCH_FRAME_BYTES;
pub const MAX_REQUEST_JSON_BYTES: usize = MAX_SYNC_REQUEST_JSON_BYTES;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SyncAccount {
    pub name: String,
    #[serde(rename = "type")]
    pub account_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SyncAdapter {
    pub package: String,
    pub component: String,
    pub authority: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SyncExtra {
    Null,
    Boolean(bool),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    String(String),
    Account(SyncAccount),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SyncExtraSerde {
    #[serde(rename = "type")]
    kind: String,
    value: serde_json::Value,
}

impl Serialize for SyncExtra {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let helper = match self {
            Self::Null => SyncExtraSerde {
                kind: "null".to_owned(),
                value: serde_json::Value::Null,
            },
            Self::Boolean(b) => SyncExtraSerde {
                kind: "boolean".to_owned(),
                value: serde_json::Value::Bool(*b),
            },
            Self::Int(i) => SyncExtraSerde {
                kind: "int".to_owned(),
                value: serde_json::Value::from(*i),
            },
            Self::Long(l) => SyncExtraSerde {
                kind: "long".to_owned(),
                value: serde_json::Value::from(*l),
            },
            Self::Float(f) => {
                if !f.is_finite() {
                    return Err(serde::ser::Error::custom("non-finite float extra"));
                }
                let num = serde_json::Number::from_f64(f64::from(*f))
                    .ok_or_else(|| serde::ser::Error::custom("non-finite float extra"))?;
                SyncExtraSerde {
                    kind: "float".to_owned(),
                    value: serde_json::Value::Number(num),
                }
            }
            Self::Double(d) => {
                if !d.is_finite() {
                    return Err(serde::ser::Error::custom("non-finite double extra"));
                }
                let num = serde_json::Number::from_f64(*d)
                    .ok_or_else(|| serde::ser::Error::custom("non-finite double extra"))?;
                SyncExtraSerde {
                    kind: "double".to_owned(),
                    value: serde_json::Value::Number(num),
                }
            }
            Self::String(s) => SyncExtraSerde {
                kind: "string".to_owned(),
                value: serde_json::Value::String(s.clone()),
            },
            Self::Account(acc) => SyncExtraSerde {
                kind: "account".to_owned(),
                value: serde_json::to_value(acc).map_err(serde::ser::Error::custom)?,
            },
        };
        helper.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for SyncExtra {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let helper = SyncExtraSerde::deserialize(deserializer)?;
        match helper.kind.as_str() {
            "null" => {
                if !helper.value.is_null() {
                    return Err(de::Error::custom("null extra requires null value"));
                }
                Ok(Self::Null)
            }
            "boolean" => helper
                .value
                .as_bool()
                .map(Self::Boolean)
                .ok_or_else(|| de::Error::custom("invalid boolean extra")),
            "int" => {
                if helper.value.is_boolean() || helper.value.is_f64() {
                    return Err(de::Error::custom("invalid int extra"));
                }
                let v = helper
                    .value
                    .as_i64()
                    .and_then(|n| i32::try_from(n).ok())
                    .ok_or_else(|| de::Error::custom("invalid int extra"))?;
                Ok(Self::Int(v))
            }
            "long" => {
                if helper.value.is_boolean() || helper.value.is_f64() {
                    return Err(de::Error::custom("invalid long extra"));
                }
                let v = helper
                    .value
                    .as_i64()
                    .ok_or_else(|| de::Error::custom("invalid long extra"))?;
                Ok(Self::Long(v))
            }
            "float" => {
                if helper.value.is_boolean() {
                    return Err(de::Error::custom("invalid float extra"));
                }
                let d = helper
                    .value
                    .as_f64()
                    .filter(|v| v.is_finite() && (*v as f32).is_finite())
                    .ok_or_else(|| de::Error::custom("invalid float extra"))?;
                Ok(Self::Float(d as f32))
            }
            "double" => {
                if helper.value.is_boolean() {
                    return Err(de::Error::custom("invalid double extra"));
                }
                let d = helper
                    .value
                    .as_f64()
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| de::Error::custom("invalid double extra"))?;
                Ok(Self::Double(d))
            }
            "string" => helper
                .value
                .as_str()
                .map(|s| Self::String(s.to_owned()))
                .ok_or_else(|| de::Error::custom("invalid string extra")),
            "account" => {
                let acc = SyncAccount::deserialize(helper.value).map_err(de::Error::custom)?;
                Ok(Self::Account(acc))
            }
            other => Err(de::Error::custom(format!(
                "unknown sync extra type: {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SyncDispatchClaim {
    pub request_id: Sha256,
    pub adapter: SyncAdapter,
    pub account: SyncAccount,
    pub extras: BTreeMap<String, SyncExtra>,
}

fn validate_nonempty_wire_str(s: &str) -> Result<()> {
    if s.is_empty() || s.contains('\0') || s.len() > MAX_STRING_BYTES {
        return Err(WireError::SyncDispatch(
            "Invalid sync dispatch string".to_owned(),
        ));
    }
    Ok(())
}

fn validate_account_text(s: &str, label: &str) -> Result<()> {
    if s.is_empty()
        || s.contains('\0')
        || s.chars().count() > MAX_TEXT_CHARS
        || s.len() > MAX_STRING_BYTES
    {
        return Err(WireError::SyncDispatch(format!("Invalid sync {label}")));
    }
    Ok(())
}

fn push_wire_str(out: &mut Vec<u8>, s: &str) -> Result<()> {
    validate_nonempty_wire_str(s)?;
    let raw = s.as_bytes();
    if out.len().saturating_add(4).saturating_add(raw.len()) > MAX_FRAME_BYTES {
        return Err(WireError::SyncDispatch(
            "Sync dispatch frame limit".to_owned(),
        ));
    }
    out.extend_from_slice(&(raw.len() as u32).to_be_bytes());
    out.extend_from_slice(raw);
    Ok(())
}

fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> Result<()> {
    if out.len().saturating_add(bytes.len()) > MAX_FRAME_BYTES {
        return Err(WireError::SyncDispatch(
            "Sync dispatch frame limit".to_owned(),
        ));
    }
    out.extend_from_slice(bytes);
    Ok(())
}

impl SyncDispatchClaim {
    pub fn validate(&self) -> Result<()> {
        validate_nonempty_wire_str(&self.adapter.package)?;
        validate_nonempty_wire_str(&self.adapter.component)?;
        validate_account_text(&self.adapter.authority, "authority")?;
        validate_account_text(&self.account.name, "account name")?;
        validate_account_text(self.account.type_str(), "account type")?;
        if self.extras.len() > MAX_EXTRAS {
            return Err(WireError::SyncDispatch(
                "Sync extras count limit".to_owned(),
            ));
        }
        let mut frame_len: usize = 4
            + (4 + self.request_id.as_str().len())
            + (4 + self.adapter.package.len())
            + (4 + self.adapter.component.len())
            + (4 + self.adapter.authority.len())
            + (4 + self.account.name.len())
            + (4 + self.account.account_type.len())
            + 4;
        for (key, extra) in &self.extras {
            validate_account_text(key, "extra key")?;
            frame_len = frame_len.saturating_add(4 + key.len() + 1);
            match extra {
                SyncExtra::Null => {}
                SyncExtra::Boolean(_) => frame_len = frame_len.saturating_add(1),
                SyncExtra::Int(_) => frame_len = frame_len.saturating_add(4),
                SyncExtra::Long(_) => frame_len = frame_len.saturating_add(8),
                SyncExtra::Float(v) => {
                    if !v.is_finite() {
                        return Err(WireError::SyncDispatch(
                            "Non-finite float sync extra".to_owned(),
                        ));
                    }
                    frame_len = frame_len.saturating_add(4);
                }
                SyncExtra::Double(v) => {
                    if !v.is_finite() {
                        return Err(WireError::SyncDispatch(
                            "Non-finite double sync extra".to_owned(),
                        ));
                    }
                    frame_len = frame_len.saturating_add(8);
                }
                SyncExtra::String(s) => {
                    if s.contains('\0')
                        || s.chars().count() > MAX_EXTRA_STRING_CHARS
                        || s.len() > MAX_STRING_BYTES
                    {
                        return Err(WireError::SyncDispatch(
                            "Invalid string sync extra".to_owned(),
                        ));
                    }
                    frame_len = frame_len.saturating_add(4 + s.len());
                }
                SyncExtra::Account(acc) => {
                    validate_account_text(&acc.name, "extra account name")?;
                    validate_account_text(&acc.account_type, "extra account type")?;
                    frame_len =
                        frame_len.saturating_add(4 + acc.name.len() + 4 + acc.account_type.len());
                }
            }
        }
        if frame_len > MAX_FRAME_BYTES {
            return Err(WireError::SyncDispatch(
                "Sync dispatch frame limit".to_owned(),
            ));
        }
        if python_sync_request_json_len(self)? > MAX_REQUEST_JSON_BYTES {
            return Err(WireError::SyncDispatch(
                "Sync request byte limit".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let mut out = Vec::with_capacity(256);
        out.extend_from_slice(&OP_SYNC_DISPATCH.to_be_bytes());
        push_wire_str(&mut out, self.request_id.as_str())?;
        push_wire_str(&mut out, &self.adapter.package)?;
        push_wire_str(&mut out, &self.adapter.component)?;
        push_wire_str(&mut out, &self.adapter.authority)?;
        push_wire_str(&mut out, &self.account.name)?;
        push_wire_str(&mut out, &self.account.account_type)?;
        push_bytes(&mut out, &(self.extras.len() as u32).to_be_bytes())?;

        for (key, extra) in &self.extras {
            push_wire_str(&mut out, key)?;
            match extra {
                SyncExtra::Null => push_bytes(&mut out, &[0])?,
                SyncExtra::Boolean(b) => push_bytes(&mut out, &[1, u8::from(*b)])?,
                SyncExtra::Int(v) => {
                    push_bytes(&mut out, &[2])?;
                    push_bytes(&mut out, &v.to_be_bytes())?;
                }
                SyncExtra::Long(v) => {
                    push_bytes(&mut out, &[3])?;
                    push_bytes(&mut out, &v.to_be_bytes())?;
                }
                SyncExtra::Float(v) => {
                    push_bytes(&mut out, &[4])?;
                    push_bytes(&mut out, &v.to_be_bytes())?;
                }
                SyncExtra::Double(v) => {
                    push_bytes(&mut out, &[5])?;
                    push_bytes(&mut out, &v.to_be_bytes())?;
                }
                SyncExtra::String(s) => {
                    push_bytes(&mut out, &[6])?;
                    let raw = s.as_bytes();
                    push_bytes(&mut out, &(raw.len() as u32).to_be_bytes())?;
                    push_bytes(&mut out, raw)?;
                }
                SyncExtra::Account(acc) => {
                    push_bytes(&mut out, &[7])?;
                    push_wire_str(&mut out, &acc.name)?;
                    push_wire_str(&mut out, &acc.account_type)?;
                }
            }
        }
        Ok(out)
    }

    pub fn decode(buf: &[u8]) -> Result<Self> {
        if buf.len() > MAX_FRAME_BYTES {
            return Err(WireError::SyncDispatch(
                "Sync dispatch frame limit".to_owned(),
            ));
        }
        let mut pos = 0usize;
        let op = read_u32(buf, &mut pos)?;
        if op != OP_SYNC_DISPATCH {
            return Err(WireError::SyncDispatch(
                "Invalid sync dispatch opcode".to_owned(),
            ));
        }
        let request_id_str = read_nonempty_str(buf, &mut pos)?;
        let request_id = Sha256::parse(&request_id_str)
            .map_err(|_| WireError::SyncDispatch("Invalid sync request identity".to_owned()))?;
        let package = read_nonempty_str(buf, &mut pos)?;
        let component = read_nonempty_str(buf, &mut pos)?;
        let authority = read_nonempty_str(buf, &mut pos)?;
        let acc_name = read_nonempty_str(buf, &mut pos)?;
        let acc_type = read_nonempty_str(buf, &mut pos)?;
        let extras_count = read_u32(buf, &mut pos)? as usize;
        if extras_count > MAX_EXTRAS {
            return Err(WireError::SyncDispatch(
                "Sync extras count limit".to_owned(),
            ));
        }

        let mut extras = BTreeMap::new();
        for _ in 0..extras_count {
            let key = read_nonempty_str(buf, &mut pos)?;
            if extras.contains_key(&key) {
                return Err(WireError::SyncDispatch(
                    "Duplicate sync extra key".to_owned(),
                ));
            }
            let tag = read_u8(buf, &mut pos)?;
            let val = match tag {
                0 => SyncExtra::Null,
                1 => {
                    let b = read_u8(buf, &mut pos)?;
                    if b > 1 {
                        return Err(WireError::SyncDispatch("Invalid sync boolean".to_owned()));
                    }
                    SyncExtra::Boolean(b == 1)
                }
                2 => SyncExtra::Int(read_i32(buf, &mut pos)?),
                3 => SyncExtra::Long(read_i64(buf, &mut pos)?),
                4 => {
                    let bits = read_u32(buf, &mut pos)?;
                    let f = f32::from_bits(bits);
                    if !f.is_finite() {
                        return Err(WireError::SyncDispatch("Non-finite sync float".to_owned()));
                    }
                    SyncExtra::Float(f)
                }
                5 => {
                    let bits = read_u64(buf, &mut pos)?;
                    let d = f64::from_bits(bits);
                    if !d.is_finite() {
                        return Err(WireError::SyncDispatch("Non-finite sync double".to_owned()));
                    }
                    SyncExtra::Double(d)
                }
                6 => {
                    let s = read_str_allow_empty(buf, &mut pos)?;
                    SyncExtra::String(s)
                }
                7 => {
                    let name = read_nonempty_str(buf, &mut pos)?;
                    let account_type = read_nonempty_str(buf, &mut pos)?;
                    SyncExtra::Account(SyncAccount { name, account_type })
                }
                _ => {
                    return Err(WireError::SyncDispatch("Unknown sync extra tag".to_owned()));
                }
            };
            extras.insert(key, val);
        }

        if pos != buf.len() {
            return Err(WireError::SyncDispatch(
                "Trailing bytes in sync dispatch frame".to_owned(),
            ));
        }
        let claim = Self {
            request_id,
            adapter: SyncAdapter {
                package,
                component,
                authority,
            },
            account: SyncAccount {
                name: acc_name,
                account_type: acc_type,
            },
            extras,
        };
        claim.validate()?;
        Ok(claim)
    }
}

impl SyncAccount {
    fn type_str(&self) -> &str {
        &self.account_type
    }
}

fn python_json_str_len(s: &str) -> usize {
    let mut len: usize = 2;
    for ch in s.chars() {
        let cp = ch as u32;
        let ch_len = match cp {
            0x08 | 0x09 | 0x0A | 0x0C | 0x0D | 0x22 | 0x5C => 2,
            0x00..=0x1F => 6,
            0x20..=0x7E => 1,
            0x7F..=0xFFFF => 6,
            _ => 12,
        };
        len = len.saturating_add(ch_len);
    }
    len
}

fn python_json_account_len(acc: &SyncAccount) -> usize {
    20usize
        .saturating_add(python_json_str_len(&acc.name))
        .saturating_add(python_json_str_len(&acc.account_type))
}

fn python_json_extra_len(extra: &SyncExtra) -> Result<usize> {
    let (kind_len, val_len) = match extra {
        SyncExtra::Null => (4usize, 4usize),
        SyncExtra::Boolean(b) => (7, if *b { 4 } else { 5 }),
        SyncExtra::Int(i) => (3, i.to_string().len()),
        SyncExtra::Long(l) => (4, l.to_string().len()),
        SyncExtra::Float(f) => {
            let formatted = crate::job_definition::format_python_f64(f64::from(*f))
                .map_err(|e| WireError::SyncDispatch(e.to_string()))?;
            (5, formatted.len())
        }
        SyncExtra::Double(d) => {
            let formatted = crate::job_definition::format_python_f64(*d)
                .map_err(|e| WireError::SyncDispatch(e.to_string()))?;
            (6, formatted.len())
        }
        SyncExtra::String(s) => (6, python_json_str_len(s)),
        SyncExtra::Account(acc) => (7, python_json_account_len(acc)),
    };
    Ok(23usize.saturating_add(kind_len).saturating_add(val_len))
}

fn python_sync_request_json_len(claim: &SyncDispatchClaim) -> Result<usize> {
    let mut len = 40usize
        .saturating_add(python_json_account_len(&claim.account))
        .saturating_add(python_json_str_len(&claim.adapter.authority))
        .saturating_add(2);
    for (idx, (key, extra)) in claim.extras.iter().enumerate() {
        if idx > 0 {
            len = len.saturating_add(2);
        }
        len = len
            .saturating_add(python_json_str_len(key))
            .saturating_add(2)
            .saturating_add(python_json_extra_len(extra)?);
    }
    Ok(len)
}

fn read_u8(buf: &[u8], pos: &mut usize) -> Result<u8> {
    if *pos >= buf.len() {
        return Err(WireError::SyncDispatch("Truncated sync frame".to_owned()));
    }
    let b = buf[*pos];
    *pos += 1;
    Ok(b)
}

fn read_u32(buf: &[u8], pos: &mut usize) -> Result<u32> {
    let end = pos
        .checked_add(4)
        .filter(|&e| e <= buf.len())
        .ok_or_else(|| WireError::SyncDispatch("Truncated sync frame".to_owned()))?;
    let val = u32::from_be_bytes([buf[*pos], buf[*pos + 1], buf[*pos + 2], buf[*pos + 3]]);
    *pos = end;
    Ok(val)
}

fn read_i32(buf: &[u8], pos: &mut usize) -> Result<i32> {
    Ok(read_u32(buf, pos)? as i32)
}

fn read_u64(buf: &[u8], pos: &mut usize) -> Result<u64> {
    let end = pos
        .checked_add(8)
        .filter(|&e| e <= buf.len())
        .ok_or_else(|| WireError::SyncDispatch("Truncated sync frame".to_owned()))?;
    let val = u64::from_be_bytes([
        buf[*pos],
        buf[*pos + 1],
        buf[*pos + 2],
        buf[*pos + 3],
        buf[*pos + 4],
        buf[*pos + 5],
        buf[*pos + 6],
        buf[*pos + 7],
    ]);
    *pos = end;
    Ok(val)
}

fn read_i64(buf: &[u8], pos: &mut usize) -> Result<i64> {
    Ok(read_u64(buf, pos)? as i64)
}

fn read_str_allow_empty(buf: &[u8], pos: &mut usize) -> Result<String> {
    let len = read_u32(buf, pos)? as usize;
    if len > MAX_STRING_BYTES {
        return Err(WireError::SyncDispatch(
            "Sync dispatch string limit".to_owned(),
        ));
    }
    let end = pos
        .checked_add(len)
        .filter(|&e| e <= buf.len())
        .ok_or_else(|| WireError::SyncDispatch("Truncated sync string".to_owned()))?;
    let s = std::str::from_utf8(&buf[*pos..end]).map_err(|_| WireError::InvalidUtf8)?;
    *pos = end;
    if s.contains('\0') {
        return Err(WireError::SyncDispatch(
            "NUL byte in sync string".to_owned(),
        ));
    }
    Ok(s.to_owned())
}

fn read_nonempty_str(buf: &[u8], pos: &mut usize) -> Result<String> {
    let s = read_str_allow_empty(buf, pos)?;
    if s.is_empty() {
        return Err(WireError::SyncDispatch(
            "Empty sync dispatch string".to_owned(),
        ));
    }
    Ok(s)
}
