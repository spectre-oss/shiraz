// SPDX-License-Identifier: GPL-3.0-only
//! Random access to bounded file ranges, in-memory media and custom readers.
//! Callbacks can own their state or borrow it for the source's lifetime.
use crate::{Error, Result};
use std::io::{Cursor, Read, Seek, SeekFrom};

pub trait ReadAt {
    fn size(&self) -> Result<u64>;
    fn available_size(&self, offset: u64) -> Result<u64> {
        Ok(self.size()?.saturating_sub(offset))
    }
    fn read_at(&mut self, offset: u64, dst: &mut [u8]) -> Result<usize>;
    fn close(&mut self) {}
}

struct Segment<R> {
    reader: R,
    start: u64,
    size: u64,
}
impl<R: Read + Seek> ReadAt for Segment<R> {
    fn size(&self) -> Result<u64> {
        Ok(self.size)
    }
    fn read_at(&mut self, offset: u64, dst: &mut [u8]) -> Result<usize> {
        let count = (dst.len() as u64).min(self.size.saturating_sub(offset)) as usize;
        if count == 0 {
            return Ok(0);
        }
        self.reader.seek(SeekFrom::Start(self.start + offset))?;
        Ok(self.reader.read(&mut dst[..count])?)
    }
}

pub struct DataSource<'a> {
    inner: Option<Box<dyn ReadAt + 'a>>,
    size: u64,
}
impl<'a> DataSource<'a> {
    pub fn new(mut source: impl ReadAt + 'a) -> Result<Self> {
        match source.size() {
            Ok(size) => Ok(Self {
                inner: Some(Box::new(source)),
                size,
            }),
            Err(err) => {
                source.close();
                Err(err)
            }
        }
    }
    pub fn from_bytes(bytes: &'a [u8]) -> Self {
        let size = bytes.len() as u64;
        Self {
            inner: Some(Box::new(Segment {
                reader: Cursor::new(bytes),
                start: 0,
                size,
            })),
            size,
        }
    }
    /// Takes ownership of a seekable stream. Offsets in the media are relative to start.
    pub fn from_reader(
        mut reader: impl Read + Seek + 'a,
        start: u64,
        length: Option<u64>,
    ) -> Result<Self> {
        let remaining = reader
            .seek(SeekFrom::End(0))?
            .checked_sub(start)
            .ok_or(Error::OutOfRange)?;
        let size = length.unwrap_or(remaining);
        if size > remaining {
            return Err(Error::OutOfRange);
        }
        Self::new(Segment {
            reader,
            start,
            size,
        })
    }
    pub fn size(&self) -> u64 {
        self.size
    }
    pub fn available_size(&self, offset: u64) -> Result<u64> {
        Ok(self
            .inner
            .as_ref()
            .ok_or(Error::Closed)?
            .available_size(offset)?
            .min(self.size.saturating_sub(offset)))
    }
    pub fn read_at(&mut self, offset: u64, dst: &mut [u8]) -> Result<usize> {
        let reader = self.inner.as_mut().ok_or(Error::Closed)?;
        let len = (dst.len() as u64).min(self.size.saturating_sub(offset)) as usize;
        if len == 0 {
            return Ok(0);
        }
        let n = reader.read_at(offset, &mut dst[..len])?;
        if n > len {
            return Err(Error::Malformed);
        }
        Ok(n)
    }
    pub fn read_exact_at(&mut self, mut offset: u64, mut dst: &mut [u8]) -> Result<()> {
        if offset > self.size || dst.len() as u64 > self.size - offset {
            return Err(Error::Malformed);
        }
        while !dst.is_empty() {
            let n = self.read_at(offset, dst)?;
            if n == 0 {
                return Err(Error::Malformed);
            }
            offset += n as u64;
            dst = &mut dst[n..];
        }
        Ok(())
    }
    pub fn close(&mut self) {
        if let Some(mut reader) = self.inner.take() {
            reader.close()
        }
    }
}
impl Drop for DataSource<'_> {
    fn drop(&mut self) {
        self.close()
    }
}
