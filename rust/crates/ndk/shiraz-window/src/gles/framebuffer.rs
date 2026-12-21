// SPDX-License-Identifier: GPL-3.0-only
use super::{Error, HardwareBuffer, Result};
use crate::buffer::{CPU_READ, CPU_WRITE, Descriptor, Format};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub(crate) struct Target {
    pub color: HardwareBuffer,
    // Lazy packed 24-bit depth and 8-bit stencil. Clear depth starts at one.
    pub auxiliary: Arc<Mutex<Vec<u32>>>,
}

impl Target {
    pub fn new(color: HardwareBuffer) -> Self {
        Self {
            color,
            auxiliary: Arc::default(),
        }
    }
    pub fn dimensions(&self) -> (u32, u32) {
        let desc = self.color.describe();
        (desc.width, desc.height)
    }
    pub fn allocate_auxiliary(&self, storage: &mut Vec<u32>) -> Result<()> {
        if storage.is_empty() {
            let (w, h) = self.dimensions();
            let n = (w * h) as usize;
            storage
                .try_reserve_exact(n)
                .map_err(|_| Error::OutOfMemory)?;
            storage.resize(n, 0xffffff00);
        }
        Ok(())
    }
}

/// A color renderbuffer with optional depth and stencil storage.
#[derive(Clone)]
pub struct Renderbuffer(pub(crate) Target);
impl Renderbuffer {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        let color =
            HardwareBuffer::allocate(Descriptor::rgba(width, height, CPU_READ | CPU_WRITE))?;
        Ok(Self(Target::new(color)))
    }
    pub fn from_buffer(color: &HardwareBuffer) -> Result<Self> {
        let desc = color.describe();
        if desc.format != Format::Rgba8888 {
            return Err(Error::Unsupported);
        }
        if desc.usage & 0xf == 0 || desc.usage & 0xf0 == 0 {
            return Err(Error::PermissionDenied);
        }
        Ok(Self(Target::new(color.clone())))
    }
    pub fn color(&self) -> HardwareBuffer {
        self.0.color.clone()
    }
    pub fn dimensions(&self) -> (u32, u32) {
        self.0.dimensions()
    }
}

/// Bind a clone of this handle to render offscreen. Attachment changes are
/// shared by every clone, including the context's current binding.
#[derive(Clone, Default)]
pub struct Framebuffer(Arc<Mutex<Option<Renderbuffer>>>);
impl Framebuffer {
    pub fn attach(&self, buffer: Option<&Renderbuffer>) {
        *self.0.lock().unwrap() = buffer.cloned();
    }
    pub fn complete(&self) -> bool {
        self.0.lock().unwrap().is_some()
    }
    pub(crate) fn target(&self) -> Result<Target> {
        self.0
            .lock()
            .unwrap()
            .as_ref()
            .map(|b| b.0.clone())
            .ok_or(Error::Invalid)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binding {
    Both,
    Draw,
    Read,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clear {
    pub color: bool,
    pub depth: bool,
    pub stencil: bool,
}
impl Clear {
    pub const COLOR: Self = Self {
        color: true,
        depth: false,
        stencil: false,
    };
    pub const ALL: Self = Self {
        color: true,
        depth: true,
        stencil: true,
    };
}

/// Region with an OpenGL bottom-left origin.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Region {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}
impl Region {
    pub fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
    pub(crate) fn clipped(self, w: u32, h: u32) -> (std::ops::Range<u32>, std::ops::Range<u32>) {
        let range = |start: i32, len: u32, max: u32| {
            let end = (i64::from(start) + i64::from(len)).clamp(0, i64::from(max));
            (start.max(0) as u32).min(max)..end as u32
        };
        (range(self.x, self.width, w), range(self.y, self.height, h))
    }
}

pub(super) fn stride(width: u32, height: u32, alignment: usize, available: usize) -> Result<usize> {
    if !matches!(alignment, 1 | 2 | 4 | 8) {
        return Err(Error::Invalid);
    }
    let row = (width as usize).checked_mul(4).ok_or(Error::Invalid)?;
    let stride = row
        .checked_next_multiple_of(alignment)
        .ok_or(Error::Invalid)?;
    if height > 0
        && stride
            .checked_mul(height as usize - 1)
            .and_then(|n| n.checked_add(row))
            .is_none_or(|len| len > available)
    {
        return Err(Error::Invalid);
    }
    Ok(stride)
}

pub(super) fn rgba8(color: [f32; 4]) -> [u8; 4] {
    color.map(|v| (v.clamp(0., 1.) * 255.).round() as u8)
}

pub(super) fn color_mask(dest: &mut [u8], color: [u8; 4], mask: [bool; 4]) {
    for i in 0..4 {
        if mask[i] {
            dest[i] = color[i];
        }
    }
}

pub(super) fn pack_depth(depth: f32) -> u32 {
    ((depth.clamp(0., 1.) * 16_777_215.).round() as u32) << 8
}
