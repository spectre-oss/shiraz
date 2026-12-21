// SPDX-License-Identifier: GPL-3.0-only
//! Android OBB v1 footer. Only the bounded trailer is read, regardless of image size.
use std::io::{self, ErrorKind::InvalidData, Read, Seek, SeekFrom};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObbInfo {
    pub package_name: String,
    pub version: i32,
    pub flags: i32,
}

impl ObbInfo {
    pub fn scan(mut file: impl Read + Seek) -> io::Result<Self> {
        let mut tail = [0; 8];
        let pos = file.seek(SeekFrom::End(-8))?;
        file.read_exact(&mut tail)?;
        let [size, magic] = tail.as_chunks::<4>().0 else {
            return Err(InvalidData.into());
        };
        let size = u32::from_le_bytes(*size);
        if u32::from_le_bytes(*magic) != 0x01039983
            || !(16..=32768).contains(&size)
            || u64::from(size) > pos
        {
            return Err(InvalidData.into());
        }
        file.seek(SeekFrom::Start(pos - u64::from(size)))?;
        let mut footer = [0; 16];
        file.read_exact(&mut footer)?;
        let [sig, version, flags, len] = footer.as_chunks::<4>().0 else {
            return Err(InvalidData.into());
        };
        let n = u32::from_le_bytes(*len);
        if u32::from_le_bytes(*sig) != 1 || n > size - 16 || n == 0 {
            return Err(InvalidData.into());
        }
        let mut package = vec![0; n as usize];
        file.read_exact(&mut package)?;
        if package.contains(&0) {
            return Err(InvalidData.into());
        }
        Ok(Self {
            version: i32::from_le_bytes(*version),
            flags: i32::from_le_bytes(*flags),
            package_name: String::from_utf8(package).map_err(|_| InvalidData)?,
        })
    }
}
