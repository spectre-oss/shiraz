// SPDX-License-Identifier: GPL-3.0-only
//! Shared, CPU-backed storage. Passing a handle through a Rust channel shares
//! the original pixels. It does not duplicate an OS handle or serialize pointers.
use crate::{Error, Rect, Result, pixels, zeroes};
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard, mpsc};

pub const CPU_READ: u64 = 3;
pub const CPU_WRITE: u64 = 0x30;
pub const GPU_SAMPLED_IMAGE: u64 = 0x100;
pub const GPU_COLOR_OUTPUT: u64 = 0x200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Rgba8888 = 1,
    Rgbx8888 = 2,
    Rgb565 = 4,
}
impl Format {
    pub fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Rgb565 => 2,
            _ => 4,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Descriptor {
    pub width: u32,
    pub height: u32,
    pub layers: u32,
    pub format: Format,
    pub usage: u64,
}
impl Descriptor {
    pub fn rgba(width: u32, height: u32, usage: u64) -> Self {
        Self {
            width,
            height,
            layers: 1,
            format: Format::Rgba8888,
            usage,
        }
    }
    pub fn stride(self) -> u32 {
        self.width
    }
    pub fn size(self) -> Result<usize> {
        if self.layers != 1
            || self.usage & !0x3ff != 0
            || !matches!(self.usage & 0xf, 0 | 2 | 3)
            || !matches!((self.usage >> 4) & 0xf, 0 | 2 | 3)
        {
            return Err(Error::Invalid);
        }
        Ok(pixels(self.width, self.height)? * self.format.bytes_per_pixel())
    }
    pub fn is_supported(self) -> bool {
        self.size().is_ok()
    }
}

#[derive(Clone, Debug)]
pub struct HardwareBuffer {
    desc: Descriptor,
    bytes: Arc<RwLock<Vec<u8>>>,
}

/// The slice view cannot resize the allocation or escape its lock.
pub struct ReadLock<'a>(RwLockReadGuard<'a, Vec<u8>>);
impl Deref for ReadLock<'_> {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}
pub struct WriteLock<'a>(RwLockWriteGuard<'a, Vec<u8>>);
impl Deref for WriteLock<'_> {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}
impl DerefMut for WriteLock<'_> {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

impl HardwareBuffer {
    pub fn allocate(desc: Descriptor) -> Result<Self> {
        let bytes = zeroes(desc.size()?)?;
        Ok(Self {
            desc,
            bytes: Arc::new(RwLock::new(bytes)),
        })
    }
    pub fn describe(&self) -> Descriptor {
        self.desc
    }
    pub fn same_allocation(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.bytes, &other.bytes)
    }
    fn validate(&self, rect: Option<Rect>, mask: u64) -> Result<()> {
        if rect.is_some_and(|r| !r.within(self.desc.width, self.desc.height)) {
            return Err(Error::Invalid);
        }
        if self.desc.usage & mask == 0 {
            return Err(Error::PermissionDenied);
        }
        Ok(())
    }
    pub fn read(&self, rect: Option<Rect>) -> Result<ReadLock<'_>> {
        self.validate(rect, 0xf)?;
        self.bytes.try_read().map(ReadLock).map_err(|_| Error::Busy)
    }
    pub fn write(&self, rect: Option<Rect>) -> Result<WriteLock<'_>> {
        self.validate(rect, 0xf0)?;
        self.bytes
            .try_write()
            .map(WriteLock)
            .map_err(|_| Error::Busy)
    }
    pub fn send_handle(&self, channel: &mpsc::Sender<Self>) -> Result<()> {
        channel.send(self.clone()).map_err(|_| Error::Closed)
    }
    pub fn receive_handle(channel: &mpsc::Receiver<Self>) -> Result<Self> {
        channel.recv().map_err(|_| Error::Closed)
    }
    pub(crate) fn upload(&self, bytes: &[u8]) -> Result<()> {
        if bytes.len() != self.desc.size()? {
            return Err(Error::Invalid);
        }
        self.bytes
            .try_write()
            .map_err(|_| Error::Busy)?
            .copy_from_slice(bytes);
        Ok(())
    }
}
