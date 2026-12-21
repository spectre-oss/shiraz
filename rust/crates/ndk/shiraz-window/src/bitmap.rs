// SPDX-License-Identifier: GPL-3.0-only
//! Bitmap storage and pure-Rust PNG, JPEG, VP8 and VP8L compression.
use crate::{
    Error, Result,
    buffer::{Descriptor, Format, HardwareBuffer},
    zeroes,
};
use image::{
    ExtendedColorType, ImageEncoder,
    codecs::{jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder},
};
use std::io::Write;

pub const SRGB: i32 = 142_671_872;
pub(crate) const MAX_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Rgba8888 = 1,
    Rgb565 = 4,
    Alpha8 = 8,
}
impl PixelFormat {
    pub fn depth(self) -> usize {
        match self {
            Self::Rgba8888 => 4,
            Self::Rgb565 => 2,
            Self::Alpha8 => 1,
        }
    }
    pub(crate) fn write(self, rgba: [u8; 4], dest: &mut [u8], premultiply: bool) {
        let [r, g, b, a] = rgba;
        match self {
            Self::Alpha8 => dest[0] = a,
            Self::Rgb565 => {
                let word = ((r as u16 >> 3) << 11) | ((g as u16 >> 2) << 5) | (b as u16 >> 3);
                dest.copy_from_slice(&word.to_ne_bytes());
            }
            Self::Rgba8888 => {
                let scale = |v: u8| {
                    if premultiply {
                        ((v as u16 * a as u16 + 127) / 255) as u8
                    } else {
                        v
                    }
                };
                dest.copy_from_slice(&[scale(r), scale(g), scale(b), a]);
            }
        }
    }
    pub(crate) fn read(self, src: &[u8], premultiplied: bool) -> [u8; 4] {
        match self {
            Self::Alpha8 => [0, 0, 0, src[0]],
            Self::Rgb565 => {
                let w = u16::from_ne_bytes([src[0], src[1]]);
                let (r, g, b) = ((w >> 11) as u8, ((w >> 5) & 63) as u8, (w & 31) as u8);
                [
                    (r << 3) | (r >> 2),
                    (g << 2) | (g >> 4),
                    (b << 3) | (b >> 2),
                    255,
                ]
            }
            Self::Rgba8888 => {
                let a = src[3];
                let expand = |v: u8| {
                    if !premultiplied {
                        v
                    } else if a == 0 {
                        0
                    } else {
                        ((v as u16 * 255 + a as u16 / 2) / a as u16).min(255) as u8
                    }
                };
                [expand(src[0]), expand(src[1]), expand(src[2]), a]
            }
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
    Jpeg = 0,
    Png = 1,
    WebpLossy = 3,
    WebpLossless = 4,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BitmapInfo {
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub format: PixelFormat,
    pub premultiplied: bool,
    pub data_space: i32,
}
impl BitmapInfo {
    pub fn new(width: u32, height: u32, format: PixelFormat) -> Result<Self> {
        if !(1..=16384).contains(&width) || !(1..=16384).contains(&height) {
            return Err(Error::Invalid);
        }
        let info = Self {
            width,
            height,
            format,
            stride: width as usize * format.depth(),
            data_space: if format == PixelFormat::Alpha8 {
                0
            } else {
                SRGB
            },
            premultiplied: true,
        };
        info.byte_len()?;
        Ok(info)
    }
    fn byte_len(self) -> Result<usize> {
        if !(1..=16384).contains(&self.width)
            || !(1..=16384).contains(&self.height)
            || self.stride < self.width as usize * self.format.depth()
        {
            return Err(Error::Invalid);
        }
        self.stride
            .checked_mul(self.height as usize)
            .filter(|n| *n <= MAX_BYTES)
            .ok_or(Error::Invalid)
    }
}

/// A mutable borrow is the pixel lock. It is released at the end of the borrow.
#[derive(Clone, Debug)]
pub struct Bitmap {
    info: BitmapInfo,
    pixels: Vec<u8>,
}
impl Bitmap {
    pub fn new(info: BitmapInfo) -> Result<Self> {
        Ok(Self {
            info,
            pixels: zeroes(info.byte_len()?)?,
        })
    }
    pub fn from_pixels(info: BitmapInfo, pixels: Vec<u8>) -> Result<Self> {
        if pixels.len() != info.byte_len()? {
            return Err(Error::Invalid);
        }
        Ok(Self { info, pixels })
    }
    pub fn from_argb(width: u32, height: u32, format: PixelFormat, src: &[u32]) -> Result<Self> {
        let info = BitmapInfo::new(width, height, format)?;
        if src.len() != width as usize * height as usize {
            return Err(Error::Invalid);
        }
        let mut bitmap = Self::new(info)?;
        for (dst, &value) in bitmap.pixels.chunks_exact_mut(format.depth()).zip(src) {
            let [a, r, g, b] = value.to_be_bytes();
            format.write([r, g, b, a], dst, true);
        }
        Ok(bitmap)
    }
    pub fn info(&self) -> BitmapInfo {
        self.info
    }
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }
    pub fn pixels_mut(&mut self) -> &mut [u8] {
        &mut self.pixels
    }
    pub fn to_rgba(&self) -> Result<Vec<u8>> {
        let info = self.info;
        let size = info.width as u64 * info.height as u64 * 4;
        if size > MAX_BYTES as u64 {
            return Err(Error::OutOfMemory);
        }
        let mut rgba = zeroes(size as usize)?;
        for (row, dst) in self
            .pixels
            .chunks_exact(info.stride)
            .zip(rgba.chunks_exact_mut(info.width as usize * 4))
        {
            for (p, bytes) in row
                .chunks_exact(info.format.depth())
                .zip(dst.as_chunks_mut::<4>().0.iter_mut())
            {
                *bytes = info.format.read(p, info.premultiplied);
            }
        }
        Ok(rgba)
    }
    /// Make a detached CPU-backed snapshot with the requested access flags.
    pub fn hardware_buffer(&self, usage: u64) -> Result<HardwareBuffer> {
        let format = match self.info.format {
            PixelFormat::Rgba8888 => Format::Rgba8888,
            PixelFormat::Rgb565 => Format::Rgb565,
            PixelFormat::Alpha8 => return Err(Error::Unsupported),
        };
        let desc = Descriptor {
            format,
            ..Descriptor::rgba(self.info.width, self.info.height, usage)
        };
        let out = HardwareBuffer::allocate(desc)?;
        let pitch = self.info.width as usize * self.info.format.depth();
        if self.info.stride == pitch {
            out.upload(&self.pixels)?;
        } else {
            let packed: Vec<_> = self
                .pixels
                .chunks_exact(self.info.stride)
                .flat_map(|r| &r[..pitch])
                .copied()
                .collect();
            out.upload(&packed)?;
        }
        Ok(out)
    }
    pub fn compress(&self, format: Compression, quality: u8, writer: impl Write) -> Result<()> {
        if quality > 100 {
            return Err(Error::Invalid);
        }
        let (w, h) = (self.info.width, self.info.height);
        let rgba = self.to_rgba()?;
        let mut dst = writer;
        match format {
            Compression::Png => {
                PngEncoder::new(&mut dst).write_image(&rgba, w, h, ExtendedColorType::Rgba8)
            }
            Compression::Jpeg => {
                let rgb: Vec<u8> = rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .flat_map(|&[r, g, b, _]| [r, g, b])
                    .collect();
                JpegEncoder::new_with_quality(&mut dst, quality).write_image(
                    &rgb,
                    w,
                    h,
                    ExtendedColorType::Rgb8,
                )
            }
            Compression::WebpLossless => WebPEncoder::new_lossless(&mut dst).write_image(
                &rgba,
                w,
                h,
                ExtendedColorType::Rgba8,
            ),
            Compression::WebpLossy => {
                let bytes = webp_lossy::Encoder::new(webp_lossy::Config::new(quality as f32))
                    .encode_rgba(w, h, &rgba)
                    .map_err(|_| Error::Invalid)?;
                return dst.write_all(&bytes).map_err(|_| Error::Incomplete);
            }
        }
        .map_err(|_| Error::Incomplete)
    }
}
