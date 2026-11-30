// SPDX-License-Identifier: GPL-3.0-only
//! Binary `SharedPreferences` `.spr` codec and path hashing (`HostPreferences.java`).

use std::collections::{BTreeMap, BTreeSet};

use shiraz_types::limits::{SPR_MAGIC, SPR_MAX_BYTES, SPR_MAX_ITEMS};

use crate::error::{Result, WireError};

pub const MAGIC: u32 = SPR_MAGIC;
pub const MAX_BYTES: usize = SPR_MAX_BYTES;
pub const MAX_ITEMS: usize = SPR_MAX_ITEMS;
pub const MAX_NAME_UTF16_UNITS: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SprValue {
    String(String),
    Int(i32),
    Long(i64),
    /// Raw IEEE-754 float bits (`Float.floatToRawIntBits` / `intBitsToFloat`).
    FloatBits(u32),
    Boolean(bool),
    StringSet(Vec<Option<String>>),
}

impl SprValue {
    pub fn from_f32(value: f32) -> Self {
        Self::FloatBits(value.to_bits())
    }

    pub fn as_f32(&self) -> Option<f32> {
        match *self {
            Self::FloatBits(bits) => Some(f32::from_bits(bits)),
            _ => None,
        }
    }
}

/// Computes the `.spr` relative file path for a preference store name (`HostPreferences.filename`).
pub fn spr_filename(name: &str) -> Result<String> {
    let units: Vec<u16> = name.encode_utf16().collect();
    if units.len() > MAX_NAME_UTF16_UNITS {
        return Err(WireError::Spr(
            "Preference name exceeds 512 UTF-16 code units".to_owned(),
        ));
    }
    use std::fmt::Write as _;
    let mut out = String::with_capacity(1 + units.len() * 4 + (units.len() / 30) * 2 + 4);
    out.push('n');
    for (idx, unit) in units.iter().enumerate() {
        if idx != 0 && idx.is_multiple_of(30) {
            out.push_str("/n");
        }
        let _ = write!(out, "{unit:04x}");
    }
    out.push_str(".spr");
    Ok(out)
}

fn push_utf16_str(out: &mut Vec<u8>, value: Option<&str>) -> Result<()> {
    let Some(text) = value else {
        if out.len().saturating_add(4) > MAX_BYTES {
            return Err(WireError::Spr("Preferences exceed size limit".to_owned()));
        }
        out.extend_from_slice(&(-1i32).to_be_bytes());
        return Ok(());
    };
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() > MAX_BYTES / 2 {
        return Err(WireError::Spr("Preference string too long".to_owned()));
    }
    let byte_len = 4usize.saturating_add(units.len().saturating_mul(2));
    if out.len().saturating_add(byte_len) > MAX_BYTES {
        return Err(WireError::Spr("Preferences exceed size limit".to_owned()));
    }
    out.extend_from_slice(&(units.len() as i32).to_be_bytes());
    for u in units {
        out.extend_from_slice(&u.to_be_bytes());
    }
    Ok(())
}

fn push_bytes(out: &mut Vec<u8>, bytes: &[u8]) -> Result<()> {
    if out.len().saturating_add(bytes.len()) > MAX_BYTES {
        return Err(WireError::Spr("Preferences exceed size limit".to_owned()));
    }
    out.extend_from_slice(bytes);
    Ok(())
}

pub fn encode_spr(values: &BTreeMap<String, SprValue>) -> Result<Vec<u8>> {
    if values.len() > MAX_ITEMS {
        return Err(WireError::Spr("Too many preference entries".to_owned()));
    }
    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(&MAGIC.to_be_bytes());
    out.extend_from_slice(&(values.len() as i32).to_be_bytes());

    for (key, val) in values {
        push_utf16_str(&mut out, Some(key))?;
        match val {
            SprValue::String(s) => {
                push_bytes(&mut out, &[1])?;
                push_utf16_str(&mut out, Some(s))?;
            }
            SprValue::Int(i) => {
                push_bytes(&mut out, &[2])?;
                push_bytes(&mut out, &i.to_be_bytes())?;
            }
            SprValue::Long(l) => {
                push_bytes(&mut out, &[3])?;
                push_bytes(&mut out, &l.to_be_bytes())?;
            }
            SprValue::FloatBits(bits) => {
                push_bytes(&mut out, &[4])?;
                push_bytes(&mut out, &bits.to_be_bytes())?;
            }
            SprValue::Boolean(b) => {
                push_bytes(&mut out, &[5, u8::from(*b)])?;
            }
            SprValue::StringSet(items) => {
                if items.len() > MAX_ITEMS {
                    return Err(WireError::Spr("Too many preference set items".to_owned()));
                }
                let mut seen = BTreeSet::new();
                for item in items {
                    if !seen.insert(item.as_deref()) {
                        return Err(WireError::Spr("Duplicate preference set item".to_owned()));
                    }
                }
                push_bytes(&mut out, &[6])?;
                push_bytes(&mut out, &(items.len() as i32).to_be_bytes())?;
                for item in items {
                    push_utf16_str(&mut out, item.as_deref())?;
                }
            }
        }
    }
    Ok(out)
}

fn read_i32(buf: &[u8], pos: &mut usize) -> Result<i32> {
    let end = pos
        .checked_add(4)
        .filter(|&e| e <= buf.len())
        .ok_or_else(|| WireError::Spr("Truncated .spr integer".to_owned()))?;
    let val = i32::from_be_bytes([buf[*pos], buf[*pos + 1], buf[*pos + 2], buf[*pos + 3]]);
    *pos = end;
    Ok(val)
}

fn read_u32(buf: &[u8], pos: &mut usize) -> Result<u32> {
    let end = pos
        .checked_add(4)
        .filter(|&e| e <= buf.len())
        .ok_or_else(|| WireError::Spr("Truncated .spr u32".to_owned()))?;
    let val = u32::from_be_bytes([buf[*pos], buf[*pos + 1], buf[*pos + 2], buf[*pos + 3]]);
    *pos = end;
    Ok(val)
}

fn read_i64(buf: &[u8], pos: &mut usize) -> Result<i64> {
    let end = pos
        .checked_add(8)
        .filter(|&e| e <= buf.len())
        .ok_or_else(|| WireError::Spr("Truncated .spr i64".to_owned()))?;
    let val = i64::from_be_bytes([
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

fn read_u8(buf: &[u8], pos: &mut usize) -> Result<u8> {
    if *pos >= buf.len() {
        return Err(WireError::Spr("Truncated .spr byte".to_owned()));
    }
    let b = buf[*pos];
    *pos += 1;
    Ok(b)
}

fn read_utf16_str(buf: &[u8], pos: &mut usize) -> Result<Option<String>> {
    let count = read_i32(buf, pos)?;
    if count == -1 {
        return Ok(None);
    }
    let remaining = buf.len().saturating_sub(*pos);
    if count < 0 || (count as usize) > remaining / 2 {
        return Err(WireError::Spr(
            "Invalid preference string length".to_owned(),
        ));
    }
    let char_count = count as usize;
    let byte_len = char_count * 2;
    let end = *pos + byte_len;
    let mut units = Vec::with_capacity(char_count);
    let (pairs, _) = buf[*pos..end].as_chunks::<2>();
    for pair in pairs {
        units.push(u16::from_be_bytes([pair[0], pair[1]]));
    }
    *pos = end;
    let text = String::from_utf16(&units)
        .map_err(|_| WireError::Spr("Invalid UTF-16 in preference string".to_owned()))?;
    Ok(Some(text))
}

fn read_count(buf: &[u8], pos: &mut usize) -> Result<usize> {
    let count = read_i32(buf, pos)?;
    let remaining = buf.len().saturating_sub(*pos);
    if count < 0 || (count as usize) > MAX_ITEMS || (count as usize) > remaining {
        return Err(WireError::Spr("Invalid preference item count".to_owned()));
    }
    Ok(count as usize)
}

pub fn decode_spr(bytes: &[u8]) -> Result<BTreeMap<String, SprValue>> {
    if bytes.len() > MAX_BYTES {
        return Err(WireError::Spr(
            "Preference file exceeds size limit".to_owned(),
        ));
    }
    let mut pos = 0usize;
    let magic = read_u32(bytes, &mut pos)?;
    if magic != MAGIC {
        return Err(WireError::Spr("Unknown preference format".to_owned()));
    }
    let entries = read_count(bytes, &mut pos)?;
    let mut out = BTreeMap::new();
    for _ in 0..entries {
        let key = read_utf16_str(bytes, &mut pos)?
            .ok_or_else(|| WireError::Spr("Null preference key".to_owned()))?;
        let tag = read_u8(bytes, &mut pos)?;
        let value = match tag {
            1 => {
                let s = read_utf16_str(bytes, &mut pos)?
                    .ok_or_else(|| WireError::Spr("Null preference string".to_owned()))?;
                SprValue::String(s)
            }
            2 => SprValue::Int(read_i32(bytes, &mut pos)?),
            3 => SprValue::Long(read_i64(bytes, &mut pos)?),
            4 => SprValue::FloatBits(read_u32(bytes, &mut pos)?),
            5 => {
                let b = read_u8(bytes, &mut pos)?;
                if b > 1 {
                    return Err(WireError::Spr("Invalid preference boolean".to_owned()));
                }
                SprValue::Boolean(b == 1)
            }
            6 => {
                let count = read_count(bytes, &mut pos)?;
                let mut seen = BTreeSet::new();
                let mut items = Vec::with_capacity(count);
                for _ in 0..count {
                    let item = read_utf16_str(bytes, &mut pos)?;
                    if !seen.insert(item.clone()) {
                        return Err(WireError::Spr("Duplicate preference set item".to_owned()));
                    }
                    items.push(item);
                }
                SprValue::StringSet(items)
            }
            _ => return Err(WireError::Spr("Unknown preference type".to_owned())),
        };
        if out.contains_key(&key) {
            return Err(WireError::Spr("Duplicate preference key".to_owned()));
        }
        out.insert(key, value);
    }
    if pos != bytes.len() {
        return Err(WireError::Spr("Trailing preference data".to_owned()));
    }
    Ok(out)
}
