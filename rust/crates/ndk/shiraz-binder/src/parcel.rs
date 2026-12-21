// SPDX-License-Identifier: GPL-3.0-only
//! Lengths are signed native-endian i32; -1 is null and 0 is an empty value.
//! File descriptors and Binder handles are indices into owned side tables.
use crate::{BAD_VALUE, Binder, NO_MEMORY, NOT_ENOUGH_DATA, Result, Status};
use std::fs::File;

#[derive(Default)]
pub struct Parcel {
    data: Vec<u8>,
    pos: usize,
    binders: Vec<Binder>,
    fds: Vec<File>,
}

macro_rules! numbers {
    ($($write:ident, $read:ident, $ty:ty);+ $(;)?) => {
        $(
            pub fn $write(&mut self, value: $ty) -> Result<()> {
                self.write(&value.to_ne_bytes())
            }
            pub fn $read(&mut self) -> Result<$ty> {
                let bytes = self.take(size_of::<$ty>())?;
                Ok(<$ty>::from_ne_bytes(bytes.try_into().map_err(|_| NOT_ENOUGH_DATA)?))
            }
        )+
    };
}

impl Parcel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.data
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    pub fn size(&self) -> usize {
        self.data.len()
    }

    pub fn set_position(&mut self, position: usize) -> Result<()> {
        if position > self.data.len() {
            return Err(BAD_VALUE);
        }
        self.pos = position;
        Ok(())
    }

    fn reserve(&mut self, count: usize) -> Result<usize> {
        let end = self
            .pos
            .checked_add(count)
            .filter(|n| *n <= i32::MAX as usize)
            .ok_or(BAD_VALUE)?;
        if end > self.size() {
            self.data
                .try_reserve(end - self.size())
                .map_err(|_| NO_MEMORY)?;
        }
        Ok(end)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        let end = self.reserve(bytes.len())?;
        if end > self.size() {
            self.data.resize(end, 0);
        }
        self.data[self.pos..end].copy_from_slice(bytes);
        self.pos = end;
        Ok(())
    }

    fn take(&mut self, count: usize) -> Result<&[u8]> {
        let end = self.pos.checked_add(count).ok_or(NOT_ENOUGH_DATA)?;
        let bytes = self.data.get(self.pos..end).ok_or(NOT_ENOUGH_DATA)?;
        self.pos = end;
        Ok(bytes)
    }

    numbers! {
        write_i32, read_i32, i32;
        write_u32, read_u32, u32;
        write_i64, read_i64, i64;
        write_u64, read_u64, u64;
        write_float, read_float, f32;
        write_double, read_double, f64;
        write_char, read_char, u16;
        write_byte, read_byte, i8;
    }

    pub fn write_bool(&mut self, value: bool) -> Result<()> {
        self.write_byte(value.into())
    }

    pub fn read_bool(&mut self) -> Result<bool> {
        Ok(self.read_byte()? != 0)
    }

    fn write_count(&mut self, count: usize, stride: usize) -> Result<()> {
        let length = i32::try_from(count).map_err(|_| BAD_VALUE)?;
        self.reserve(
            count
                .checked_mul(stride)
                .and_then(|n| n.checked_add(4))
                .ok_or(BAD_VALUE)?,
        )?;
        self.write_i32(length)
    }

    pub fn write_bytes(&mut self, value: Option<&[u8]>) -> Result<()> {
        let Some(bytes) = value else {
            return self.write_i32(-1);
        };
        self.write_count(bytes.len(), 1)?;
        self.write(bytes)
    }

    pub fn read_bytes(&mut self) -> Result<Option<&[u8]>> {
        let n = self.read_i32()?;
        if n < 0 {
            return Ok(None);
        }
        self.take(n as usize).map(Some)
    }

    pub fn write_string(&mut self, value: Option<&str>) -> Result<()> {
        self.write_bytes(value.map(str::as_bytes))
    }

    pub fn read_string(&mut self) -> Result<Option<&str>> {
        self.read_bytes()?
            .map(|s| std::str::from_utf8(s).map_err(|_| BAD_VALUE))
            .transpose()
    }

    pub fn write_i32_array(&mut self, value: Option<&[i32]>) -> Result<()> {
        let Some(values) = value else {
            return self.write_i32(-1);
        };
        self.write_count(values.len(), 4)?;
        for &v in values {
            self.write_i32(v)?;
        }
        Ok(())
    }

    pub fn read_i32_array(&mut self) -> Result<Option<Vec<i32>>> {
        let n = self.read_i32()?;
        if n < 0 {
            return Ok(None);
        }
        let bytes = self.take((n as usize).checked_mul(4).ok_or(BAD_VALUE)?)?;
        let mut values = Vec::new();
        values
            .try_reserve_exact(n as usize)
            .map_err(|_| NO_MEMORY)?;
        values.extend(
            bytes
                .as_chunks::<4>()
                .0
                .iter()
                .copied()
                .map(i32::from_ne_bytes),
        );
        Ok(Some(values))
    }

    pub fn write_binder(&mut self, value: Option<&Binder>) -> Result<()> {
        let Some(binder) = value else {
            return self.write_i32(-1);
        };
        self.binders.try_reserve(1).map_err(|_| NO_MEMORY)?;
        self.write_i32(i32::try_from(self.binders.len()).map_err(|_| BAD_VALUE)?)?;
        self.binders.push(binder.clone());
        Ok(())
    }

    pub fn read_binder(&mut self) -> Result<Option<Binder>> {
        let index = self.read_i32()?;
        if index < 0 {
            return Ok(None);
        }
        self.binders
            .get(index as usize)
            .cloned()
            .map(Some)
            .ok_or(BAD_VALUE)
    }

    /// Keep a file alive independently of its original owner. No native handle
    /// numbers or platform-specific bindings are needed.
    pub fn write_fd(&mut self, fd: Option<&File>) -> Result<()> {
        let Some(fd) = fd else {
            return self.write_i32(-1);
        };
        let copy = fd.try_clone().map_err(|_| BAD_VALUE)?;
        self.fds.try_reserve(1).map_err(|_| NO_MEMORY)?;
        self.write_i32(i32::try_from(self.fds.len()).map_err(|_| BAD_VALUE)?)?;
        self.fds.push(copy);
        Ok(())
    }

    pub fn read_fd(&mut self) -> Result<Option<File>> {
        let index = self.read_i32()?;
        if index < 0 {
            return Ok(None);
        }
        let fd = self.fds.get(index as usize).ok_or(BAD_VALUE)?;
        fd.try_clone().map(Some).map_err(|_| BAD_VALUE)
    }

    pub fn write_status(&mut self, status: &Status) -> Result<()> {
        self.write_i32(status.exception)?;
        if status.exception != 0 {
            self.write_string(Some(&status.message))?;
            self.write_i32(status.service_specific)?;
            self.write_i32(status.status)?;
        }
        Ok(())
    }

    pub fn read_status(&mut self) -> Result<Status> {
        let exception = self.read_i32()?;
        if exception == 0 {
            return Ok(Status::default());
        }
        Ok(Status {
            exception,
            message: self.read_string()?.unwrap_or_default().to_owned(),
            service_specific: self.read_i32()?,
            status: self.read_i32()?,
        })
    }
}
