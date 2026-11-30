// SPDX-License-Identifier: GPL-3.0-only
//! Canonical RFC 4648 base64 codec (no whitespace, strict padding bit verification).

use crate::error::{Result, WireError};

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

#[inline]
fn decode_sextet(b: u8) -> Option<u8> {
    match b {
        b'A'..=b'Z' => Some(b - b'A'),
        b'a'..=b'z' => Some(b - b'a' + 26),
        b'0'..=b'9' => Some(b - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

pub fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0];
        let b1 = *chunk.get(1).unwrap_or(&0);
        let b2 = *chunk.get(2).unwrap_or(&0);
        out.push(ALPHABET[(b0 >> 2) as usize] as char);
        out.push(ALPHABET[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(((b1 & 0x0F) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[(b2 & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Decodes a canonical non-empty RFC 4648 base64 string whose decoded length is `1..=max_decoded`.
pub fn decode_bounded(input: &str, max_decoded: usize) -> Result<Vec<u8>> {
    if max_decoded == 0 {
        return Err(WireError::InvalidBase64("zero decoded limit".to_owned()));
    }
    let bytes = input.as_bytes();
    let max_encoded = max_decoded.div_ceil(3) * 4;
    if bytes.is_empty() || bytes.len() > max_encoded || !bytes.len().is_multiple_of(4) {
        return Err(WireError::InvalidBase64(
            "invalid base64 length or bound".to_owned(),
        ));
    }

    let num_chunks = bytes.len() / 4;
    let mut out = Vec::with_capacity((bytes.len() / 4) * 3);

    let (chunks, _) = bytes.as_chunks::<4>();
    for (idx, chunk) in chunks.iter().enumerate() {
        let is_last = idx + 1 == num_chunks;
        let v0 = decode_sextet(chunk[0])
            .ok_or_else(|| WireError::InvalidBase64("invalid base64 character".to_owned()))?;
        let v1 = decode_sextet(chunk[1])
            .ok_or_else(|| WireError::InvalidBase64("invalid base64 character".to_owned()))?;

        match (chunk[2], chunk[3]) {
            (b'=', b'=') if is_last => {
                if (v1 & 0x0F) != 0 {
                    return Err(WireError::InvalidBase64(
                        "non-canonical base64 padding bits".to_owned(),
                    ));
                }
                out.push((v0 << 2) | (v1 >> 4));
            }
            (c2, b'=') if is_last && c2 != b'=' => {
                let v2 = decode_sextet(c2).ok_or_else(|| {
                    WireError::InvalidBase64("invalid base64 character".to_owned())
                })?;
                if (v2 & 0x03) != 0 {
                    return Err(WireError::InvalidBase64(
                        "non-canonical base64 padding bits".to_owned(),
                    ));
                }
                out.push((v0 << 2) | (v1 >> 4));
                out.push(((v1 & 0x0F) << 4) | (v2 >> 2));
            }
            (c2, c3) => {
                if c2 == b'=' || c3 == b'=' {
                    return Err(WireError::InvalidBase64(
                        "invalid base64 padding position".to_owned(),
                    ));
                }
                let v2 = decode_sextet(c2).ok_or_else(|| {
                    WireError::InvalidBase64("invalid base64 character".to_owned())
                })?;
                let v3 = decode_sextet(c3).ok_or_else(|| {
                    WireError::InvalidBase64("invalid base64 character".to_owned())
                })?;
                out.push((v0 << 2) | (v1 >> 4));
                out.push(((v1 & 0x0F) << 4) | (v2 >> 2));
                out.push(((v2 & 0x03) << 6) | v3);
            }
        }
    }

    if out.is_empty() || out.len() > max_decoded {
        return Err(WireError::InvalidBase64(
            "decoded payload size out of bounds".to_owned(),
        ));
    }
    Ok(out)
}
