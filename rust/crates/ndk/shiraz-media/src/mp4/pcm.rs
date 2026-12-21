// SPDX-License-Identifier: GPL-3.0-only
//! Uncompressed MP4 stores one sample per interleaved audio frame. Rust
//! callers submit and receive packets, so the index can remain small.
use super::{Error, MediaFormat, Result, Tag};

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub frame_bytes: u32,
    pub bits: u8,
    pub little_endian: bool,
    pub tag: Tag,
}

impl Layout {
    pub fn from_format(format: &MediaFormat) -> Result<Self> {
        let channels =
            u16::try_from(format.i32("channel-count").unwrap_or(2)).map_err(|_| Error::Invalid)?;
        if channels == 0 {
            return Err(Error::Invalid);
        }
        let (tag, bits) = match format.i32("pcm-encoding").unwrap_or(2) {
            2 => (*b"ipcm", 16),
            3 => (*b"raw ", 8),
            4 => (*b"fpcm", 32),
            21 => (*b"ipcm", 24),
            22 => (*b"ipcm", 32),
            _ => return Err(Error::Unsupported),
        };
        Ok(Self {
            frame_bytes: u32::from(channels) * u32::from(bits / 8),
            tag,
            bits,
            little_endian: format.i32("pcm-big-endian") != Some(1),
        })
    }

    pub fn read(
        format: &mut MediaFormat,
        tag: &Tag,
        bits: u16,
        config: Option<&[u8]>,
    ) -> Result<()> {
        let (encoding, big_endian) = match tag {
            b"raw " if bits == 8 => (3, false),
            b"sowt" | b"twos" if bits == 16 => (2, tag == b"twos"),
            b"fpcm" | b"ipcm" => {
                let [0, 0, 0, 0, flag @ 0..=1, depth] = config.ok_or(Error::Malformed)? else {
                    return Err(Error::Malformed);
                };
                let encoding = match (tag, *depth) {
                    (b"ipcm", 16) => 2,
                    (b"ipcm", 24) => 21,
                    (b"ipcm", 32) => 22,
                    (b"fpcm", 32) => 4,
                    _ => return Err(Error::Unsupported),
                };
                (encoding, *flag == 0)
            }
            // Older Shiraz files used "raw " for arbitrary packets with
            // unspecified layout. Keep those packets opaque.
            _ => return Ok(()),
        };
        format.set_i32("pcm-encoding", encoding);
        format.set_i32("pcm-big-endian", i32::from(big_endian));
        Ok(())
    }
}
