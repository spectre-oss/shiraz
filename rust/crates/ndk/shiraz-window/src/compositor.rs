// SPDX-License-Identifier: GPL-3.0-only
//! Software composition and pointer mapping from include/shiraz/compositor.hpp.
//! Colors are straight-alpha ARGB values. Window bytes remain RGBA.
//! A failed input read cancels the entire frame.
use crate::{
    Error, Frame, NativeWindow, Rect, Result,
    bitmap::PixelFormat,
    buffer::{Format, HardwareBuffer},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Viewport {
    pub fn fit(app: (u32, u32), window: (u32, u32)) -> Result<Self> {
        if app.0 == 0 || app.1 == 0 || window.0 == 0 || window.1 == 0 {
            return Err(Error::Invalid);
        }
        let (w, h) = (f64::from(window.0), f64::from(window.1));
        let scale = (w / f64::from(app.0)).min(h / f64::from(app.1));
        let width = f64::from(app.0) * scale;
        let height = f64::from(app.1) * scale;
        Ok(Self {
            x: (w - width) / 2.,
            y: (h - height) / 2.,
            width,
            height,
        })
    }

    /// The right and bottom edges and all letterbox pixels are outside the app.
    pub fn map_pointer(self, point: [f64; 2], app: (u32, u32)) -> Option<[f64; 2]> {
        let [x, y] = point;
        if app.0 == 0
            || app.1 == 0
            || !self.width.is_finite()
            || !self.height.is_finite()
            || !(self.x..self.x + self.width).contains(&x)
            || !(self.y..self.y + self.height).contains(&y)
        {
            return None;
        }
        Some([
            (x - self.x) * f64::from(app.0) / self.width,
            (y - self.y) * f64::from(app.1) / self.height,
        ])
    }
}

/// Source-over in straight alpha. Round the two alpha weights before
/// combining channels, exactly as for C++ Surface pixels.
pub fn over(source: u32, destination: u32, opacity: u8) -> u32 {
    let a = ((source >> 24) * u32::from(opacity) + 127) / 255;
    let da = destination >> 24;
    if a == 0 {
        return if da == 0 { 0 } else { destination };
    }
    if a == 255 {
        return source;
    }
    let rest = (da * (255 - a) + 127) / 255;
    let alpha = a + rest;
    let mut out = alpha << 24;
    for shift in [0, 8, 16] {
        let s = (source >> shift) & 255;
        let d = (destination >> shift) & 255;
        out |= ((s * a + d * rest + alpha / 2) / alpha) << shift;
    }
    out
}

#[derive(Clone, Debug)]
enum Source {
    Frame(Frame),
    Buffer(HardwareBuffer),
    Solid(u32),
}

#[derive(Clone, Debug)]
pub struct Layer {
    source: Source,
    pub z: i32,
    pub visible: bool,
    pub opacity: u8,
    pub position: [i32; 2],
    pub size: [u32; 2],
    pub crop: Rect,
    /// Flip X (1), flip Y (2), then rotate 90 degrees clockwise (4).
    pub transform: u8,
    pub opaque: bool,
}

impl Layer {
    /// Translate a single control in its parent's coordinate system. For a
    /// solid color with no explicit geometry, supply the parent dimensions.
    /// Color components are straight RGBA in the range 0..=1.
    pub fn from_state(state: &crate::surface::SurfaceState, parent: (u32, u32)) -> Result<Self> {
        let mut layer = if let Some(b) = &state.buffer {
            Self::buffer(b.clone())
        } else {
            let [r, g, b, a] = state.color.map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
            Self::solid(u32::from_be_bytes([a, r, g, b]), parent.0, parent.1)?
        };
        layer.z = state.z_order;
        layer.visible = state.visible;
        layer.opacity = (state.alpha * 255.).round() as u8;
        layer.opaque = state.transparency == 2;
        layer.transform = u8::try_from(state.transform).map_err(|_| Error::Invalid)?;
        if layer.transform > 7 || !state.alpha.is_finite() {
            return Err(Error::Invalid);
        }
        let mut bounds = layer.crop;
        if state.source != Rect::default() {
            if !state.source.within(layer.size[0], layer.size[1]) || state.source.is_empty() {
                return Err(Error::Invalid);
            }
            bounds = state.source;
        }
        if state.crop != Rect::default() {
            bounds.left = bounds.left.max(state.crop.left);
            bounds.top = bounds.top.max(state.crop.top);
            bounds.right = bounds.right.min(state.crop.right);
            bounds.bottom = bounds.bottom.min(state.crop.bottom);
            if bounds.is_empty() {
                layer.visible = false;
                return Ok(layer);
            }
        }
        layer.crop = bounds;
        let mut extent = [bounds.right - bounds.left, bounds.bottom - bounds.top];
        if layer.transform & 4 != 0 {
            extent.swap(0, 1);
        }
        layer.position = state.position;
        if state.destination != Rect::default() {
            let d = state.destination;
            if d.is_empty() {
                return Err(Error::Invalid);
            }
            extent = [
                d.right.checked_sub(d.left).ok_or(Error::Invalid)?,
                d.bottom.checked_sub(d.top).ok_or(Error::Invalid)?,
            ];
            layer.position[0] = layer.position[0]
                .checked_add(d.left)
                .ok_or(Error::Invalid)?;
            layer.position[1] = layer.position[1].checked_add(d.top).ok_or(Error::Invalid)?;
        }
        for (i, n) in extent.into_iter().enumerate() {
            let size = (f64::from(n) * f64::from(state.scale[i])).round();
            if !(0.0..=f64::from(u32::MAX)).contains(&size) {
                return Err(Error::Invalid);
            }
            layer.size[i] = size as u32;
            layer.visible &= size != 0.;
        }
        Ok(layer)
    }

    fn new(source: Source, width: u32, height: u32) -> Self {
        Self {
            source,
            z: 0,
            visible: true,
            opacity: 255,
            position: [0; 2],
            size: [width, height],
            crop: Rect::full(width, height),
            transform: 0,
            opaque: false,
        }
    }
    pub fn frame(frame: Frame) -> Self {
        let (w, h) = (frame.width(), frame.height());
        Self::new(Source::Frame(frame), w, h)
    }
    pub fn buffer(buffer: HardwareBuffer) -> Self {
        let desc = buffer.describe();
        Self::new(Source::Buffer(buffer), desc.width, desc.height)
    }
    pub fn solid(color: u32, width: u32, height: u32) -> Result<Self> {
        crate::pixels(width, height)?;
        Ok(Self::new(Source::Solid(color), width, height))
    }

    fn draw(&self, dst: &mut [u8], width: u32, height: u32) -> Result<()> {
        if !self.visible || self.opacity == 0 {
            return Ok(());
        }
        let [w, h] = self.size;
        if self.transform > 7 || w == 0 || h == 0 || self.crop.is_empty() {
            return Err(Error::Invalid);
        }
        let [left, top] = self.position.map(i64::from);
        let right = (left + i64::from(w)).min(i64::from(width));
        let bottom = (top + i64::from(h)).min(i64::from(height));
        if left.max(0) >= right || top.max(0) >= bottom {
            return Ok(());
        }
        let lease;
        let (src, sw, sh, format) = match &self.source {
            Source::Frame(f) => (f.rgba(), f.width(), f.height(), Format::Rgba8888),
            Source::Buffer(b) => {
                let d = b.describe();
                lease = b.read(None)?;
                (&lease[..], d.width, d.height, d.format)
            }
            Source::Solid(_) => (&[][..], w, h, Format::Rgba8888),
        };
        if !self.crop.within(sw, sh) && !matches!(self.source, Source::Solid(_)) {
            return Err(Error::Invalid);
        }
        let cw = i64::from(self.crop.right) - i64::from(self.crop.left);
        let ch = i64::from(self.crop.bottom) - i64::from(self.crop.top);
        let rotation = self.transform & 4 != 0;
        for y in top.max(0)..bottom {
            for x in left.max(0)..right {
                let color = if let Source::Solid(color) = self.source {
                    color
                } else {
                    let (mut u, mut v) = if rotation {
                        (
                            (y - top) * cw / i64::from(h),
                            ch - 1 - (x - left) * ch / i64::from(w),
                        )
                    } else {
                        (
                            (x - left) * cw / i64::from(w),
                            (y - top) * ch / i64::from(h),
                        )
                    };
                    if self.transform & 1 != 0 {
                        u = cw - 1 - u;
                    }
                    if self.transform & 2 != 0 {
                        v = ch - 1 - v;
                    }
                    u += i64::from(self.crop.left);
                    v += i64::from(self.crop.top);
                    let i = (v as usize * sw as usize + u as usize) * format.bytes_per_pixel();
                    let [r, g, b, a] = match format {
                        Format::Rgb565 => PixelFormat::Rgb565.read(&src[i..], false),
                        Format::Rgba8888 | Format::Rgbx8888 => {
                            [src[i], src[i + 1], src[i + 2], src[i + 3]]
                        }
                    };
                    u32::from_be_bytes([
                        if self.opaque || format == Format::Rgbx8888 {
                            255
                        } else {
                            a
                        },
                        r,
                        g,
                        b,
                    ])
                };
                let i = (y as usize * width as usize + x as usize) * 4;
                let [r, g, b, a] = dst[i..i + 4].try_into().unwrap();
                let [a, r, g, b] =
                    over(color, u32::from_be_bytes([a, r, g, b]), self.opacity).to_be_bytes();
                dst[i..i + 4].copy_from_slice(&[r, g, b, a]);
            }
        }
        Ok(())
    }
}

/// Stable sorting lets later layers cover earlier layers at the same Z.
pub fn compose(window: &NativeWindow, mut layers: Vec<Layer>, background: u32) -> Result<()> {
    layers.sort_by_key(|layer| layer.z);
    let mut frame = window.lock()?;
    let (width, height) = frame.dimensions();
    let [a, r, g, b] = background.to_be_bytes();
    for px in frame.rgba_mut().as_chunks_mut::<4>().0 {
        *px = [r, g, b, a];
    }
    for layer in layers {
        layer.draw(frame.rgba_mut(), width, height)?;
    }
    frame.unlock_and_post()
}
