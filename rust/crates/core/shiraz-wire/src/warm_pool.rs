// SPDX-License-Identifier: GPL-3.0-only
//! Warm ART pool handoff payload codec (`warm_pool.py` / `native/warm_pool.cpp`).

use shiraz_types::limits::{
    ARG_CAP, ENV_CAP, MAX_WARM_POOL_PAYLOAD, PROP_CAP, WARM_POOL_EXPECTED_FDS,
};

use crate::error::{Result, WireError};

pub const READY_BANNER: &[u8] = b"READY\n";
pub const EXPECTED_FDS: usize = WARM_POOL_EXPECTED_FDS;
pub const MAX_PAYLOAD_BYTES: usize = MAX_WARM_POOL_PAYLOAD;
pub const MAX_ENV_PAIRS: usize = ENV_CAP;
pub const MAX_PROP_PAIRS: usize = PROP_CAP;
pub const MAX_ACTIVITY_ARGS: usize = ARG_CAP;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarmPoolHandoff {
    pub data_dir: String,
    pub app_lib_dir: String,
    pub cp_apk: String,
    pub env_pairs: Vec<(String, String)>,
    pub prop_pairs: Vec<(String, String)>,
    pub activity_args: Vec<String>,
}

fn push_str(out: &mut Vec<u8>, s: &str) -> Result<()> {
    let raw = s.as_bytes();
    let len = u32::try_from(raw.len())
        .map_err(|_| WireError::WarmPool("Warm pool string exceeds u32".to_owned()))?;
    if out.len().saturating_add(4).saturating_add(raw.len()) > MAX_PAYLOAD_BYTES {
        return Err(WireError::WarmPool(
            "Warm pool payload exceeds 256 KiB limit".to_owned(),
        ));
    }
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(raw);
    Ok(())
}

fn push_u32(out: &mut Vec<u8>, v: usize) -> Result<()> {
    let val = u32::try_from(v)
        .map_err(|_| WireError::WarmPool("Warm pool count exceeds u32".to_owned()))?;
    if out.len().saturating_add(4) > MAX_PAYLOAD_BYTES {
        return Err(WireError::WarmPool(
            "Warm pool payload exceeds 256 KiB limit".to_owned(),
        ));
    }
    out.extend_from_slice(&val.to_be_bytes());
    Ok(())
}

pub fn encode_handoff_payload(payload: &WarmPoolHandoff) -> Result<Vec<u8>> {
    if payload.env_pairs.len() > MAX_ENV_PAIRS {
        return Err(WireError::WarmPool("Too many env pairs".to_owned()));
    }
    if payload.prop_pairs.len() > MAX_PROP_PAIRS {
        return Err(WireError::WarmPool("Too many property pairs".to_owned()));
    }
    if payload.activity_args.len() > MAX_ACTIVITY_ARGS {
        return Err(WireError::WarmPool("Too many activity args".to_owned()));
    }

    let mut out = Vec::new();
    push_str(&mut out, &payload.data_dir)?;
    push_str(&mut out, &payload.app_lib_dir)?;
    push_str(&mut out, &payload.cp_apk)?;

    push_u32(&mut out, payload.env_pairs.len())?;
    for (k, v) in &payload.env_pairs {
        push_str(&mut out, k)?;
        push_str(&mut out, v)?;
    }

    push_u32(&mut out, payload.prop_pairs.len())?;
    for (k, v) in &payload.prop_pairs {
        push_str(&mut out, k)?;
        push_str(&mut out, v)?;
    }

    push_u32(&mut out, payload.activity_args.len())?;
    for arg in &payload.activity_args {
        push_str(&mut out, arg)?;
    }

    Ok(out)
}

fn read_u32(buf: &[u8], pos: &mut usize) -> Result<u32> {
    let end = pos
        .checked_add(4)
        .filter(|&e| e <= buf.len())
        .ok_or_else(|| WireError::WarmPool("Truncated warm pool length".to_owned()))?;
    let val = u32::from_be_bytes([buf[*pos], buf[*pos + 1], buf[*pos + 2], buf[*pos + 3]]);
    *pos = end;
    Ok(val)
}

fn read_str(buf: &[u8], pos: &mut usize) -> Result<String> {
    let len = read_u32(buf, pos)? as usize;
    let end = pos
        .checked_add(len)
        .filter(|&e| e <= buf.len())
        .ok_or_else(|| WireError::WarmPool("Truncated warm pool string".to_owned()))?;
    let s = std::str::from_utf8(&buf[*pos..end]).map_err(|_| WireError::InvalidUtf8)?;
    *pos = end;
    Ok(s.to_owned())
}

pub fn decode_handoff_payload(buf: &[u8]) -> Result<WarmPoolHandoff> {
    if buf.len() > MAX_PAYLOAD_BYTES {
        return Err(WireError::WarmPool(
            "Warm pool payload exceeds 256 KiB limit".to_owned(),
        ));
    }
    let mut pos = 0usize;
    let data_dir = read_str(buf, &mut pos)?;
    let app_lib_dir = read_str(buf, &mut pos)?;
    let cp_apk = read_str(buf, &mut pos)?;

    let env_count = read_u32(buf, &mut pos)? as usize;
    if env_count > MAX_ENV_PAIRS {
        return Err(WireError::WarmPool("Env pair count exceeds cap".to_owned()));
    }
    let mut env_pairs = Vec::with_capacity(env_count);
    for _ in 0..env_count {
        let k = read_str(buf, &mut pos)?;
        let v = read_str(buf, &mut pos)?;
        env_pairs.push((k, v));
    }

    let prop_count = read_u32(buf, &mut pos)? as usize;
    if prop_count > MAX_PROP_PAIRS {
        return Err(WireError::WarmPool(
            "Property pair count exceeds cap".to_owned(),
        ));
    }
    let mut prop_pairs = Vec::with_capacity(prop_count);
    for _ in 0..prop_count {
        let k = read_str(buf, &mut pos)?;
        let v = read_str(buf, &mut pos)?;
        prop_pairs.push((k, v));
    }

    let arg_count = read_u32(buf, &mut pos)? as usize;
    if arg_count > MAX_ACTIVITY_ARGS {
        return Err(WireError::WarmPool(
            "Activity arg count exceeds cap".to_owned(),
        ));
    }
    let mut activity_args = Vec::with_capacity(arg_count);
    for _ in 0..arg_count {
        activity_args.push(read_str(buf, &mut pos)?);
    }

    if pos != buf.len() {
        return Err(WireError::WarmPool(
            "Trailing bytes in warm pool payload".to_owned(),
        ));
    }

    Ok(WarmPoolHandoff {
        data_dir,
        app_lib_dir,
        cp_apk,
        env_pairs,
        prop_pairs,
        activity_args,
    })
}
