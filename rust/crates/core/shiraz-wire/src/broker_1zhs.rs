// SPDX-License-Identifier: GPL-3.0-only
//! `1ZHS` (`0x315A4853`) bounded broker wire codec (`broker_wire.py`).

use serde_json::Value;
use shiraz_types::limits::{BROKER_MAGIC, MAX_BROKER_DESCRIPTORS, MAX_FRAME, MAX_ZHS_BYTES};

use crate::error::{Result, WireError};
use crate::json_strict;

pub const MAGIC: u32 = BROKER_MAGIC;
pub const HEADER_SIZE: usize = 12;
pub const DEFAULT_MAX_FRAME: usize = MAX_FRAME;
pub const MAX_PAYLOAD_LIMIT: usize = MAX_ZHS_BYTES;
pub const MAX_DESCRIPTORS: usize = MAX_BROKER_DESCRIPTORS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameHeader {
    pub size: u32,
    pub fd_count: u32,
}

fn validate_limits(max_bytes: usize, max_descriptors: usize) -> Result<()> {
    if !(1..=MAX_PAYLOAD_LIMIT).contains(&max_bytes) {
        return Err(WireError::BrokerFrame(format!(
            "Payload limit out of bounds: {max_bytes}"
        )));
    }
    if max_descriptors > MAX_DESCRIPTORS {
        return Err(WireError::BrokerFrame(format!(
            "Broker descriptor limit out of bounds: {max_descriptors}"
        )));
    }
    Ok(())
}

pub fn encode_header(
    size: u32,
    fd_count: u32,
    max_bytes: usize,
    max_descriptors: usize,
) -> Result<[u8; HEADER_SIZE]> {
    validate_limits(max_bytes, max_descriptors)?;
    if size == 0 || (size as usize) > max_bytes || (fd_count as usize) > max_descriptors {
        return Err(WireError::BrokerFrame(
            "Broker frame header out of bounds".to_owned(),
        ));
    }
    let mut out = [0u8; HEADER_SIZE];
    out[0..4].copy_from_slice(&MAGIC.to_le_bytes());
    out[4..8].copy_from_slice(&size.to_le_bytes());
    out[8..12].copy_from_slice(&fd_count.to_le_bytes());
    Ok(out)
}

pub fn decode_header(
    header: &[u8],
    max_bytes: usize,
    max_descriptors: usize,
) -> Result<FrameHeader> {
    validate_limits(max_bytes, max_descriptors)?;
    if header.len() != HEADER_SIZE {
        return Err(WireError::BrokerFrame(
            "Invalid broker header length".to_owned(),
        ));
    }
    let magic = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    let fd_count = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    if magic != MAGIC
        || size == 0
        || (size as usize) > max_bytes
        || (fd_count as usize) > max_descriptors
    {
        return Err(WireError::BrokerFrame(
            "Invalid broker frame header".to_owned(),
        ));
    }
    Ok(FrameHeader { size, fd_count })
}

pub fn encode_payload(payload: &[u8], fd_count: u32, max_bytes: usize) -> Result<Vec<u8>> {
    let size = u32::try_from(payload.len())
        .map_err(|_| WireError::BrokerFrame("Payload exceeds u32".to_owned()))?;
    let header = encode_header(size, fd_count, max_bytes, MAX_DESCRIPTORS)?;
    let mut out = Vec::with_capacity(HEADER_SIZE + payload.len());
    out.extend_from_slice(&header);
    out.extend_from_slice(payload);
    Ok(out)
}

pub fn encode_packet(value: &Value, fd_count: u32, max_bytes: usize) -> Result<Vec<u8>> {
    let payload = json_strict::to_compact_json_bytes(value)?;
    encode_payload(&payload, fd_count, max_bytes)
}

pub fn decode_payload(
    frame: &[u8],
    max_bytes: usize,
    max_descriptors: usize,
) -> Result<(&[u8], u32)> {
    if frame.len() < HEADER_SIZE {
        return Err(WireError::BrokerFrame("Truncated broker header".to_owned()));
    }
    let header = decode_header(&frame[..HEADER_SIZE], max_bytes, max_descriptors)?;
    let expected = HEADER_SIZE + header.size as usize;
    if frame.len() != expected {
        return Err(WireError::BrokerFrame(
            "Broker payload length mismatch".to_owned(),
        ));
    }
    Ok((&frame[HEADER_SIZE..], header.fd_count))
}

pub fn decode_packet(
    frame: &[u8],
    max_bytes: usize,
    max_descriptors: usize,
) -> Result<(Value, u32)> {
    let (payload, fd_count) = decode_payload(frame, max_bytes, max_descriptors)?;
    let value = json_strict::parse_strict_value(payload)?;
    Ok((value, fd_count))
}
