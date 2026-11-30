// SPDX-License-Identifier: GPL-3.0-only
//! `SHZF` embedded frame export 4 KiB header codec (`include/shiraz/frame_export.hpp`).

use shiraz_types::limits::{
    SHZF_CAPACITY, SHZF_FLAG_DETACHED, SHZF_HEADER_SIZE, SHZF_MAGIC, SHZF_MAX_PIXELS,
    SHZF_MAX_SIDE, SHZF_VERSION,
};

use crate::error::{Result, WireError};

pub const MAGIC: u32 = SHZF_MAGIC;
pub const VERSION: u32 = SHZF_VERSION;
pub const HEADER_SIZE: usize = SHZF_HEADER_SIZE;
pub const MAX_SIDE: u32 = SHZF_MAX_SIDE;
pub const MAX_PIXELS: u64 = SHZF_MAX_PIXELS;
pub const CAPACITY: usize = SHZF_CAPACITY;
pub const FLAG_DETACHED: u32 = SHZF_FLAG_DETACHED;
pub const USED_HEADER_BYTES: usize = 36;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShzfHeader {
    pub version: u32,
    pub revision: u64,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub flags: u32,
    pub pid: u32,
}

impl ShzfHeader {
    pub fn is_detached(&self) -> bool {
        (self.flags & FLAG_DETACHED) != 0
    }

    pub fn validate(&self) -> Result<()> {
        if self.version != VERSION {
            return Err(WireError::Shzf("Unsupported SHZF version".to_owned()));
        }
        if self.width == 0 || self.height == 0 || self.width > MAX_SIDE || self.height > MAX_SIDE {
            return Err(WireError::Shzf("SHZF dimensions out of bounds".to_owned()));
        }
        let pixels = (self.width as u64) * (self.height as u64);
        if pixels > MAX_PIXELS {
            return Err(WireError::Shzf("SHZF pixel count exceeds 16M".to_owned()));
        }
        let min_stride = (self.width as u64) * 4;
        if (self.stride as u64) < min_stride {
            return Err(WireError::Shzf(
                "SHZF stride smaller than width * 4".to_owned(),
            ));
        }
        let byte_size = (self.stride as u64) * (self.height as u64);
        if byte_size > MAX_PIXELS * 4 {
            return Err(WireError::Shzf(
                "SHZF frame buffer exceeds 64 MiB".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<[u8; HEADER_SIZE]> {
        self.validate()?;
        let mut out = [0u8; HEADER_SIZE];
        out[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        out[4..8].copy_from_slice(&self.version.to_le_bytes());
        out[8..16].copy_from_slice(&self.revision.to_le_bytes());
        out[16..20].copy_from_slice(&self.width.to_le_bytes());
        out[20..24].copy_from_slice(&self.height.to_le_bytes());
        out[24..28].copy_from_slice(&self.stride.to_le_bytes());
        out[28..32].copy_from_slice(&self.flags.to_le_bytes());
        out[32..36].copy_from_slice(&self.pid.to_le_bytes());
        Ok(out)
    }

    pub fn decode(buf: &[u8]) -> Result<Self> {
        if buf.len() != HEADER_SIZE {
            return Err(WireError::Shzf("SHZF header must be 4096 bytes".to_owned()));
        }
        let magic = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
        if magic != MAGIC {
            return Err(WireError::Shzf("Invalid SHZF magic".to_owned()));
        }
        if buf[USED_HEADER_BYTES..HEADER_SIZE].iter().any(|&b| b != 0) {
            return Err(WireError::Shzf("Non-zero SHZF header padding".to_owned()));
        }
        let header = Self {
            version: u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]),
            revision: u64::from_le_bytes([
                buf[8], buf[9], buf[10], buf[11], buf[12], buf[13], buf[14], buf[15],
            ]),
            width: u32::from_le_bytes([buf[16], buf[17], buf[18], buf[19]]),
            height: u32::from_le_bytes([buf[20], buf[21], buf[22], buf[23]]),
            stride: u32::from_le_bytes([buf[24], buf[25], buf[26], buf[27]]),
            flags: u32::from_le_bytes([buf[28], buf[29], buf[30], buf[31]]),
            pid: u32::from_le_bytes([buf[32], buf[33], buf[34], buf[35]]),
        };
        header.validate()?;
        Ok(header)
    }
}
