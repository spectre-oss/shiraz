// SPDX-License-Identifier: GPL-3.0-only
//! `SHZMAP2\0` Darwin dyld cache mapping catalog codec (`darwin_maps.py` / `darwin_cache_mapping_catalog.py`).

use shiraz_types::limits::{
    MAX_DARWIN_CATALOG_BYTES, MAX_DARWIN_CATALOG_ENTRIES, MAX_DARWIN_CATALOG_PATH_BYTES,
};

use crate::error::{Result, WireError};

pub const MAGIC: &[u8; 8] = b"SHZMAP2\0";
pub const HEADER_SIZE: usize = 28;
pub const ENTRY_FIXED_SIZE: usize = 44;
pub const MAX_MAPPINGS: usize = MAX_DARWIN_CATALOG_ENTRIES;
pub const MAX_CATALOG_BYTES: usize = MAX_DARWIN_CATALOG_BYTES;
pub const MAX_PATH_BYTES: usize = MAX_DARWIN_CATALOG_PATH_BYTES;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShzMapping {
    pub vm_start: u64,
    pub size: u64,
    pub file_offset: u64,
    pub st_dev: u64,
    pub st_ino: u64,
    pub path: Vec<u8>,
}

impl ShzMapping {
    pub fn validate(&self) -> Result<()> {
        if self.size == 0 || self.vm_start.checked_add(self.size).is_none() {
            return Err(WireError::ShzMap("Invalid mapping range".to_owned()));
        }
        if self.st_dev > u32::MAX as u64 || self.st_ino == 0 {
            return Err(WireError::ShzMap("Invalid cache file identity".to_owned()));
        }
        if self.path.is_empty()
            || self.path.len() > MAX_PATH_BYTES
            || self.path[0] != b'/'
            || self.path.contains(&0)
        {
            return Err(WireError::ShzMap("Invalid cache pathname".to_owned()));
        }
        Ok(())
    }

    pub fn path_str(&self) -> Option<&str> {
        std::str::from_utf8(&self.path).ok()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShzMapCatalog {
    pub uuid: [u8; 16],
    pub mappings: Vec<ShzMapping>,
}

impl ShzMapCatalog {
    pub fn validate(&self) -> Result<()> {
        if self.uuid == [0u8; 16] {
            return Err(WireError::ShzMap("Zero cache UUID".to_owned()));
        }
        if self.mappings.is_empty() || self.mappings.len() > MAX_MAPPINGS {
            return Err(WireError::ShzMap("Invalid mapping count".to_owned()));
        }
        for entry in &self.mappings {
            entry.validate()?;
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let mut out =
            Vec::with_capacity(HEADER_SIZE + self.mappings.len() * (ENTRY_FIXED_SIZE + 32));
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&self.uuid);
        out.extend_from_slice(&(self.mappings.len() as u32).to_le_bytes());

        for entry in &self.mappings {
            let entry_len = ENTRY_FIXED_SIZE + entry.path.len();
            if out.len().saturating_add(entry_len) > MAX_CATALOG_BYTES {
                return Err(WireError::ShzMap("Named catalog too large".to_owned()));
            }
            out.extend_from_slice(&entry.vm_start.to_le_bytes());
            out.extend_from_slice(&entry.size.to_le_bytes());
            out.extend_from_slice(&entry.file_offset.to_le_bytes());
            out.extend_from_slice(&entry.st_dev.to_le_bytes());
            out.extend_from_slice(&entry.st_ino.to_le_bytes());
            out.extend_from_slice(&(entry.path.len() as u32).to_le_bytes());
            out.extend_from_slice(&entry.path);
        }
        Ok(out)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < HEADER_SIZE || bytes.len() > MAX_CATALOG_BYTES {
            return Err(WireError::ShzMap("Invalid catalog byte length".to_owned()));
        }
        if &bytes[0..8] != MAGIC {
            return Err(WireError::ShzMap("Invalid SHZMAP2 magic".to_owned()));
        }
        let mut uuid = [0u8; 16];
        uuid.copy_from_slice(&bytes[8..24]);
        if uuid == [0u8; 16] {
            return Err(WireError::ShzMap("Zero cache UUID".to_owned()));
        }
        let count = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]) as usize;
        if count == 0 || count > MAX_MAPPINGS {
            return Err(WireError::ShzMap("Invalid mapping count".to_owned()));
        }

        let mut pos = HEADER_SIZE;
        let mut mappings = Vec::with_capacity(count);
        for _ in 0..count {
            if pos
                .checked_add(ENTRY_FIXED_SIZE)
                .is_none_or(|e| e > bytes.len())
            {
                return Err(WireError::ShzMap("Truncated SHZMAP2 entry".to_owned()));
            }
            let vm_start = read_u64_le(&bytes[pos..pos + 8]);
            let size = read_u64_le(&bytes[pos + 8..pos + 16]);
            let file_offset = read_u64_le(&bytes[pos + 16..pos + 24]);
            let st_dev = read_u64_le(&bytes[pos + 24..pos + 32]);
            let st_ino = read_u64_le(&bytes[pos + 32..pos + 40]);
            let path_len = u32::from_le_bytes([
                bytes[pos + 40],
                bytes[pos + 41],
                bytes[pos + 42],
                bytes[pos + 43],
            ]) as usize;
            pos += ENTRY_FIXED_SIZE;

            if path_len == 0 || path_len > MAX_PATH_BYTES {
                return Err(WireError::ShzMap("Invalid cache path length".to_owned()));
            }
            let path_end = pos
                .checked_add(path_len)
                .filter(|&e| e <= bytes.len())
                .ok_or_else(|| WireError::ShzMap("Truncated cache path".to_owned()))?;
            let path = bytes[pos..path_end].to_vec();
            pos = path_end;

            let mapping = ShzMapping {
                vm_start,
                size,
                file_offset,
                st_dev,
                st_ino,
                path,
            };
            mapping.validate()?;
            mappings.push(mapping);
        }

        if pos != bytes.len() {
            return Err(WireError::ShzMap(
                "Trailing bytes in SHZMAP2 catalog".to_owned(),
            ));
        }
        Ok(Self { uuid, mappings })
    }
}

#[inline]
fn read_u64_le(slice: &[u8]) -> u64 {
    u64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ])
}
