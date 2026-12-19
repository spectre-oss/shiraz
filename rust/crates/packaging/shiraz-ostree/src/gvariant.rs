// SPDX-License-Identifier: GPL-3.0-only
//! Canonical GLib GVariant binary encoder and OSTree varuint64 helpers.

use crate::{OstreeError, Result};

/// Round `offset` up to the next multiple of `alignment`.
pub fn align_up(offset: usize, alignment: usize) -> usize {
    if alignment <= 1 {
        return offset;
    }
    let rem = offset % alignment;
    if rem == 0 {
        offset
    } else {
        offset + (alignment - rem)
    }
}

/// Append zero padding bytes to `buf` until its length is aligned to `alignment`.
pub fn pad_to(buf: &mut Vec<u8>, alignment: usize) {
    let target = align_up(buf.len(), alignment);
    if target > buf.len() {
        buf.resize(target, 0);
    }
}

/// Choose the minimal GVariant framing offset width (`1`, `2`, `4`, or `8` bytes).
pub fn offset_width(body_len: usize, n_offsets: usize) -> Result<usize> {
    let body = body_len as u64;
    let count = n_offsets as u64;
    for &(width, limit) in &[
        (1usize, 0xFFu64),
        (2, 0xFFFF),
        (4, 0xFFFF_FFFF),
        (8, u64::MAX),
    ] {
        if let Some(total) = count
            .checked_mul(width as u64)
            .and_then(|o| body.checked_add(o))
            && total <= limit
        {
            return Ok(width);
        }
    }
    Err(OstreeError::Overflow(
        "GVariant container exceeds 64-bit limit",
    ))
}

/// Append a little-endian framing offset of `width` (`1`, `2`, `4`, or `8`) bytes.
pub fn append_offset(buf: &mut Vec<u8>, value: usize, width: usize) -> Result<()> {
    let v = value as u64;
    match width {
        1 => buf.push(v as u8),
        2 => buf.extend_from_slice(&(v as u16).to_le_bytes()),
        4 => buf.extend_from_slice(&(v as u32).to_le_bytes()),
        8 => buf.extend_from_slice(&v.to_le_bytes()),
        _ => {
            return Err(OstreeError::InvalidLength {
                field: "GVariant offset width",
                detail: format!("unsupported width {width}"),
            });
        }
    }
    Ok(())
}

/// Serialized GLib GVariant value with type signature, alignment, and fixed-size flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GvValue {
    pub sig: String,
    pub align: usize,
    pub fixed: bool,
    pub data: Vec<u8>,
}

impl GvValue {
    /// Construct a raw GVariant value (e.g. pre-serialized `(yay)` delta part).
    pub fn raw(sig: impl Into<String>, align: usize, fixed: bool, data: Vec<u8>) -> Self {
        Self {
            sig: sig.into(),
            align,
            fixed,
            data,
        }
    }
}

/// Encode a GVariant byte (`y`).
pub fn gv_byte(val: u8) -> GvValue {
    GvValue::raw("y", 1, true, vec![val])
}

/// Encode a GVariant boolean (`b`).
pub fn gv_bool(val: bool) -> GvValue {
    GvValue::raw("b", 1, true, vec![if val { 1 } else { 0 }])
}

/// Encode a little-endian `uint32` (`u`).
pub fn gv_u32_le(val: u32) -> GvValue {
    GvValue::raw("u", 4, true, val.to_le_bytes().to_vec())
}

/// Encode a big-endian `uint32` (`u`, OSTree `GUINT32_TO_BE` convention).
pub fn gv_u32_be(val: u32) -> GvValue {
    GvValue::raw("u", 4, true, val.to_be_bytes().to_vec())
}

/// Encode a little-endian `uint64` (`t`).
pub fn gv_u64_le(val: u64) -> GvValue {
    GvValue::raw("t", 8, true, val.to_le_bytes().to_vec())
}

/// Encode a big-endian `uint64` (`t`, OSTree `GUINT64_TO_BE` convention).
pub fn gv_u64_be(val: u64) -> GvValue {
    GvValue::raw("t", 8, true, val.to_be_bytes().to_vec())
}

/// Encode a NUL-terminated UTF-8 string (`s`).
pub fn gv_string(text: &str) -> GvValue {
    let mut data = Vec::with_capacity(text.len() + 1);
    data.extend_from_slice(text.as_bytes());
    data.push(0);
    GvValue::raw("s", 1, false, data)
}

/// Encode a byte array (`ay`).
pub fn gv_bytes(raw: &[u8]) -> GvValue {
    GvValue::raw("ay", 1, false, raw.to_vec())
}

/// Encode a boxed variant (`v`) containing `child`.
pub fn gv_variant(child: &GvValue) -> GvValue {
    let mut data = Vec::with_capacity(child.data.len() + 1 + child.sig.len());
    data.extend_from_slice(&child.data);
    data.push(0);
    data.extend_from_slice(child.sig.as_bytes());
    GvValue::raw("v", 8, false, data)
}

/// Encode a GVariant tuple (`(...)`). Framing offsets are written in reverse order.
pub fn gv_tuple(items: &[GvValue], sig: Option<&str>) -> Result<GvValue> {
    if items.is_empty() {
        return Ok(GvValue::raw("()", 1, true, vec![0]));
    }
    let align = items.iter().map(|it| it.align).max().unwrap_or(1);
    let fixed = items.iter().all(|it| it.fixed);
    let computed_sig = match sig {
        Some(s) => s.to_string(),
        None => {
            let mut s = String::from("(");
            for item in items {
                s.push_str(&item.sig);
            }
            s.push(')');
            s
        }
    };
    let mut buf = Vec::new();
    let mut offsets = Vec::new();
    let last_idx = items.len() - 1;
    for (i, item) in items.iter().enumerate() {
        pad_to(&mut buf, item.align);
        buf.extend_from_slice(&item.data);
        if !item.fixed && i < last_idx {
            offsets.push(buf.len());
        }
    }
    if fixed {
        pad_to(&mut buf, align);
    } else if !offsets.is_empty() {
        let width = offset_width(buf.len(), offsets.len())?;
        for &offset in offsets.iter().rev() {
            append_offset(&mut buf, offset, width)?;
        }
    }
    Ok(GvValue::raw(computed_sig, align, fixed, buf))
}

/// Encode a GVariant dictionary entry (`{kv}`).
pub fn gv_dict_entry(key: &GvValue, value: &GvValue) -> Result<GvValue> {
    let sig = format!("{{{}{}}}", key.sig, value.sig);
    gv_tuple(&[key.clone(), value.clone()], Some(&sig))
}

/// Encode a GVariant array (`aT`). Framing offsets for variable-width elements
/// are written in forward order.
pub fn gv_array(
    elem_sig: &str,
    elem_align: usize,
    elem_fixed: bool,
    items: &[GvValue],
) -> Result<GvValue> {
    let sig = format!("a{elem_sig}");
    if items.is_empty() {
        return Ok(GvValue::raw(sig, elem_align, false, Vec::new()));
    }
    let mut buf = Vec::new();
    if elem_fixed {
        for item in items {
            buf.extend_from_slice(&item.data);
        }
        return Ok(GvValue::raw(sig, elem_align, false, buf));
    }
    let mut offsets = Vec::with_capacity(items.len());
    for item in items {
        pad_to(&mut buf, elem_align);
        buf.extend_from_slice(&item.data);
        offsets.push(buf.len());
    }
    let width = offset_width(buf.len(), offsets.len())?;
    for offset in offsets {
        append_offset(&mut buf, offset, width)?;
    }
    Ok(GvValue::raw(sig, elem_align, false, buf))
}

/// Encode an unsigned 64-bit integer using OSTree's varuint64 (LEB128) format.
pub fn ostree_varuint64(mut n: u64) -> Vec<u8> {
    let mut out = Vec::with_capacity(10);
    loop {
        let byte = (n & 0x7F) as u8;
        n >>= 7;
        if n != 0 {
            out.push(byte | 0x80);
        } else {
            out.push(byte);
            break;
        }
    }
    out
}

/// Decode an OSTree varuint64 (LEB128) from the start of `data`, returning `(value, bytes_read)`.
pub fn read_ostree_varuint64(data: &[u8]) -> Result<(u64, usize)> {
    let mut result = 0u64;
    let mut shift = 0u32;
    for (idx, &byte) in data.iter().enumerate() {
        let chunk = (byte & 0x7F) as u64;
        if shift >= 64 || (shift == 63 && chunk > 1) {
            return Err(OstreeError::Overflow("varuint64 exceeds 64 bits"));
        }
        result |= chunk << shift;
        if (byte & 0x80) == 0 {
            return Ok((result, idx + 1));
        }
        shift += 7;
    }
    Err(OstreeError::Truncated("unterminated varuint64"))
}
