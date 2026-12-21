// SPDX-License-Identifier: GPL-3.0-only
//! Vertex uploads and bindings. A buffer replacement is visible on the next
//! draw. In-progress draws retain the previous allocation.
use super::{Error, Result};
use std::sync::{Arc, Mutex};

pub(super) const ATTRIBUTES: usize = 16;
const MAX_BUFFER: usize = 64 * 1024 * 1024;
#[derive(Clone, Default)]
pub struct Buffer(Arc<Mutex<Arc<Vec<u8>>>>);
impl Buffer {
    pub fn from_floats(values: &[f32]) -> Result<Self> {
        if values.len() > MAX_BUFFER / 4 {
            return Err(Error::Invalid);
        }
        let bytes = values.iter().flat_map(|x| x.to_ne_bytes()).collect();
        Ok(Self(Arc::new(Mutex::new(Arc::new(bytes)))))
    }
    pub fn upload(&self, bytes: &[u8]) -> Result<()> {
        if bytes.len() > MAX_BUFFER {
            return Err(Error::Invalid);
        }
        *self.0.lock().unwrap() = Arc::new(bytes.to_vec());
        Ok(())
    }
    pub fn update(&self, offset: usize, bytes: &[u8]) -> Result<()> {
        let mut current = self.0.lock().unwrap();
        let end = offset
            .checked_add(bytes.len())
            .filter(|&n| n <= current.len())
            .ok_or(Error::Invalid)?;
        Arc::make_mut(&mut current)[offset..end].copy_from_slice(bytes);
        Ok(())
    }
    pub fn size(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Component {
    F32,
    I16,
    U16,
    I8,
    U8,
}
impl Component {
    fn bytes(self) -> usize {
        match self {
            Self::F32 => 4,
            Self::I16 | Self::U16 => 2,
            Self::I8 | Self::U8 => 1,
        }
    }
    fn decode(self, bytes: &[u8], normalized: bool) -> f32 {
        let (raw, max) = match self {
            Self::F32 => return f32::from_ne_bytes(bytes.try_into().unwrap()),
            Self::I16 => (i16::from_ne_bytes(bytes.try_into().unwrap()) as f32, 32767.),
            Self::U16 => (u16::from_ne_bytes(bytes.try_into().unwrap()) as f32, 65535.),
            Self::I8 => (bytes[0] as i8 as f32, 127.),
            Self::U8 => (bytes[0] as f32, 255.),
        };
        if normalized {
            (raw / max).max(-1.)
        } else {
            raw
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    pub components: usize,
    pub component: Component,
    pub normalized: bool,
    pub stride: usize,
    pub offset: usize,
}
impl Layout {
    pub fn floats(components: usize) -> Self {
        Self {
            component: Component::F32,
            components,
            stride: 0,
            offset: 0,
            normalized: false,
        }
    }
}

#[derive(Clone, Default)]
struct Attribute {
    source: Option<(Buffer, Layout)>,
    enabled: bool,
}
/// Locations 0 and 1 supply the position and texture coordinates in fixed-function mode.
#[derive(Clone)]
pub struct VertexArray(Arc<Mutex<[Attribute; ATTRIBUTES]>>);
impl Default for VertexArray {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(std::array::from_fn(|_| {
            Attribute::default()
        }))))
    }
}
impl VertexArray {
    pub fn same_array(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub fn set_attribute(&self, index: usize, buffer: &Buffer, mut layout: Layout) -> Result<()> {
        if !(1..=4).contains(&layout.components) {
            return Err(Error::Invalid);
        }
        if layout.stride == 0 {
            layout.stride = layout.components * layout.component.bytes();
        }
        let mut array = self.0.lock().unwrap();
        array.get_mut(index).ok_or(Error::Invalid)?.source = Some((buffer.clone(), layout));
        Ok(())
    }
    pub fn enable(&self, index: usize, enabled: bool) -> Result<()> {
        self.0
            .lock()
            .unwrap()
            .get_mut(index)
            .ok_or(Error::Invalid)?
            .enabled = enabled;
        Ok(())
    }
    pub fn enabled(&self, index: usize) -> bool {
        self.0.lock().unwrap().get(index).is_some_and(|a| a.enabled)
    }
    pub(super) fn snapshot(&self, highest: usize) -> Result<Input> {
        let mut data = Input(std::array::from_fn(|_| None));
        let attributes = self.0.lock().unwrap();
        for (i, attribute) in attributes.iter().enumerate() {
            if !attribute.enabled {
                continue;
            }
            let (buffer, layout) = attribute.source.as_ref().ok_or(Error::Invalid)?;
            let bytes = buffer.0.lock().unwrap().clone();
            let width = layout.components * layout.component.bytes();
            highest
                .checked_mul(layout.stride)
                .and_then(|n| n.checked_add(layout.offset))
                .and_then(|n| n.checked_add(width))
                .filter(|&n| n <= bytes.len())
                .ok_or(Error::Invalid)?;
            data.0[i] = Some((bytes, *layout));
        }
        Ok(data)
    }
}

type Source = Option<(Arc<Vec<u8>>, Layout)>;
pub(super) struct Input([Source; ATTRIBUTES]);
impl Input {
    pub fn attribute(&self, location: usize, index: usize) -> [f32; 4] {
        let mut value = [0., 0., 0., 1.];
        if let Some((bytes, layout)) = &self.0[location] {
            let from = layout.offset + index * layout.stride;
            let size = layout.component.bytes();
            for (dest, src) in value
                .iter_mut()
                .take(layout.components)
                .zip(bytes[from..].chunks_exact(size))
            {
                *dest = layout.component.decode(src, layout.normalized);
            }
        }
        value
    }
}
