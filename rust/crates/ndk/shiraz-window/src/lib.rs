// SPDX-License-Identifier: GPL-3.0-only
//! Safe CPU surfaces for Rust producers and consumers. Handles are cloned to
//! acquire and dropped to release. These APIs never import native addresses,
//! reserve GPU memory or call platform window libraries.
#![forbid(unsafe_code)]
pub mod buffer;
pub mod fence;
pub mod reader;
mod window;
pub use window::{Consumer, Frame, NativeWindow, WindowLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Unsupported,
    OutOfMemory,
    Busy,
    StaleFrame,
    Closed,
    NoBuffer,
    MaxImagesAcquired,
    PermissionDenied,
    Timeout,
    Corrupt,
    Incomplete,
    EndOfStream,
}
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}
impl Rect {
    pub fn full(width: u32, height: u32) -> Self {
        Self {
            left: 0,
            top: 0,
            right: width as i32,
            bottom: height as i32,
        }
    }
    pub fn within(self, width: u32, height: u32) -> bool {
        self.left >= 0
            && self.top >= 0
            && self.right >= self.left
            && self.bottom >= self.top
            && self.right as u32 <= width
            && self.bottom as u32 <= height
    }
    pub fn is_empty(self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }
}

fn pixels(width: u32, height: u32) -> Result<usize> {
    if !(1..=8192).contains(&width)
        || !(1..=8192).contains(&height)
        || width * height > 16 * 1024 * 1024
    {
        return Err(Error::Invalid);
    }
    Ok((width * height) as usize)
}

fn zeroes(len: usize) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(len)
        .map_err(|_| Error::OutOfMemory)?;
    bytes.resize(len, 0);
    Ok(bytes)
}

pub(crate) fn timestamp_ns() -> u64 {
    use std::{sync::OnceLock, time::Instant};
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH
        .get_or_init(Instant::now)
        .elapsed()
        .as_nanos()
        .saturating_add(1)
        .min(u64::MAX as u128) as u64
}
pub mod bitmap;
pub mod compositor;
pub mod decoder;
pub mod egl;
pub mod gles;
pub mod surface;
pub mod vulkan;
