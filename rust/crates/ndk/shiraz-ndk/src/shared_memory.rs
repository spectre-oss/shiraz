// SPDX-License-Identifier: GPL-3.0-only
//! Fixed-size in-process memory. Cloning the region shares the bytes and
//! permission mask. Restriction affects future mappings only. There are no
//! transferable file descriptors or executable mappings.
use std::{
    ops::Range,
    sync::{
        Arc, RwLock,
        atomic::{AtomicU8, Ordering},
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidSize,
    OutOfRange,
    PermissionDenied,
    OutOfMemory,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    None = 0,
    Read = 1,
    Write = 2,
    ReadWrite = 3,
}

struct Region {
    name: String,
    size: usize,
    data: RwLock<Vec<u8>>,
    mask: AtomicU8,
}
#[derive(Clone)]
pub struct SharedMemory(Arc<Region>);
pub struct Mapping {
    region: Arc<Region>,
    range: Range<usize>,
    access: Access,
}
impl SharedMemory {
    pub fn new(name: Option<&str>, size: usize) -> Result<Self, Error> {
        if size == 0 || size > 256 * 1024 * 1024 {
            return Err(Error::InvalidSize);
        }
        let mut data = Vec::new();
        data.try_reserve_exact(size)
            .map_err(|_| Error::OutOfMemory)?;
        data.resize(size, 0);
        Ok(Self(Arc::new(Region {
            name: name.unwrap_or("shiraz-shared").to_owned(),
            size,
            data: RwLock::new(data),
            mask: AtomicU8::new(3),
        })))
    }
    pub fn name(&self) -> &str {
        &self.0.name
    }
    pub fn size(&self) -> usize {
        self.0.size
    }
    pub fn restrict(&self, access: Access) -> Result<(), Error> {
        let requested = access as u8;
        self.0
            .mask
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (requested & !current == 0).then_some(requested)
            })
            .map(|_| ())
            .map_err(|_| Error::PermissionDenied)
    }
    pub fn map(&self, range: Range<usize>, access: Access) -> Result<Mapping, Error> {
        if range.is_empty() || range.end > self.size() {
            return Err(Error::OutOfRange);
        }
        if access as u8 & !self.0.mask.load(Ordering::Acquire) != 0 {
            return Err(Error::PermissionDenied);
        }
        Ok(Mapping {
            region: self.0.clone(),
            range,
            access,
        })
    }
}
impl Mapping {
    pub fn size(&self) -> usize {
        self.range.len()
    }
    fn subrange(&self, offset: usize, len: usize) -> Result<Range<usize>, Error> {
        let end = offset
            .checked_add(len)
            .filter(|n| *n <= self.size())
            .ok_or(Error::OutOfRange)?;
        Ok(self.range.start + offset..self.range.start + end)
    }
    pub fn read(&self, offset: usize, dst: &mut [u8]) -> Result<(), Error> {
        if self.access as u8 & 1 == 0 {
            return Err(Error::PermissionDenied);
        }
        let range = self.subrange(offset, dst.len())?;
        dst.copy_from_slice(&self.region.data.read().unwrap()[range]);
        Ok(())
    }
    pub fn write(&self, offset: usize, src: &[u8]) -> Result<(), Error> {
        if self.access as u8 & 2 == 0 {
            return Err(Error::PermissionDenied);
        }
        let range = self.subrange(offset, src.len())?;
        self.region.data.write().unwrap()[range].copy_from_slice(src);
        Ok(())
    }
}
