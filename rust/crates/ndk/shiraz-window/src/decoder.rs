// SPDX-License-Identifier: GPL-3.0-only
//! Bounded PNG/APNG, JPEG and WebP decoding. Orientation is resolved before
//! scaling and cropping. Encoded sources, frame count and decoded bytes are bounded.
use crate::{
    Error, Rect, Result,
    bitmap::{Bitmap, BitmapInfo, MAX_BYTES, PixelFormat, SRGB},
};
use image::{
    AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, Limits,
    codecs::{jpeg::JpegDecoder, png::PngDecoder, webp::WebPDecoder},
    metadata::{LoopCount, Orientation},
};
use std::io::{Cursor, Read};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub width: u32,
    pub height: u32,
    pub mime_type: &'static str,
    pub format: PixelFormat,
    pub has_alpha: bool,
    pub data_space: i32,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameInfo {
    pub duration_ns: u64,
    pub rect: Rect,
    pub has_alpha: bool,
    pub dispose_op: i32,
    pub blend_op: i32,
}
struct Decoded {
    pixels: Vec<u8>,
    duration_ns: u64,
}
pub struct Decoder {
    header: Header,
    frames: Vec<Decoded>,
    repeat_count: i32,
    index: usize,
    target: (u32, u32),
    crop: Rect,
    output: PixelFormat,
    unpremultiplied: bool,
}

fn limits() -> Limits {
    let mut l = Limits::default();
    l.max_image_width = Some(16384);
    l.max_image_height = Some(16384);
    l.max_alloc = Some(MAX_BYTES as u64);
    l
}
fn checked(dec: &mut impl ImageDecoder) -> Result<Orientation> {
    let (w, h) = dec.dimensions();
    if !(1..=16384).contains(&w)
        || !(1..=16384).contains(&h)
        || w as u64 * h as u64 * 4 > MAX_BYTES as u64
        || dec.total_bytes() > MAX_BYTES as u64
    {
        return Err(Error::Invalid);
    }
    dec.set_limits(limits()).map_err(|_| Error::Invalid)?;
    dec.orientation().map_err(|_| Error::Corrupt)
}

impl Decoder {
    pub fn from_reader(reader: impl Read) -> Result<Self> {
        let mut bytes = Vec::new();
        reader
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::Incomplete)?;
        Self::from_buffer(&bytes)
    }
    pub fn from_buffer(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < 4 || bytes.len() > MAX_BYTES {
            return Err(Error::Invalid);
        }
        let reader = Cursor::new(bytes);
        match image::guess_format(bytes).map_err(|_| Error::Unsupported)? {
            ImageFormat::Png => {
                let mut d =
                    PngDecoder::with_limits(reader, limits()).map_err(|_| Error::Corrupt)?;
                let orientation = checked(&mut d)?;
                if d.is_apng().map_err(|_| Error::Corrupt)? {
                    Self::animation(
                        d.apng().map_err(|_| Error::Corrupt)?,
                        orientation,
                        "image/png",
                    )
                } else {
                    Self::single(d, orientation, "image/png")
                }
            }
            ImageFormat::Jpeg => {
                let mut d = JpegDecoder::new(reader).map_err(|_| Error::Corrupt)?;
                let orientation = checked(&mut d)?;
                Self::single(d, orientation, "image/jpeg")
            }
            ImageFormat::WebP => {
                let mut d = WebPDecoder::new(reader).map_err(|_| Error::Corrupt)?;
                let orientation = checked(&mut d)?;
                if d.has_animation() {
                    Self::animation(d, orientation, "image/webp")
                } else {
                    Self::single(d, orientation, "image/webp")
                }
            }
            _ => Err(Error::Unsupported),
        }
    }
    fn single(d: impl ImageDecoder, orientation: Orientation, mime: &'static str) -> Result<Self> {
        let alpha = d.color_type().has_alpha();
        let mut image = DynamicImage::from_decoder(d).map_err(|_| Error::Corrupt)?;
        image.apply_orientation(orientation);
        let mut decoder = Self::empty(image.width(), image.height(), mime, alpha);
        decoder.frames.push(Decoded {
            pixels: image.into_rgba8().into_raw(),
            duration_ns: 0,
        });
        Ok(decoder)
    }
    fn animation<'a>(
        d: impl AnimationDecoder<'a>,
        orientation: Orientation,
        mime: &'static str,
    ) -> Result<Self> {
        let mut decoder = Self::empty(0, 0, mime, true);
        decoder.repeat_count = match d.loop_count() {
            LoopCount::Infinite => -1,
            LoopCount::Finite(n) => (n.get() - 1).min(i32::MAX as u32) as i32,
        };
        let mut total = 0usize;
        for result in d.into_frames() {
            let frame = result.map_err(|_| Error::Corrupt)?;
            total = total
                .checked_add(frame.buffer().as_raw().len())
                .ok_or(Error::OutOfMemory)?;
            if decoder.frames.len() >= 1024 || total > MAX_BYTES {
                return Err(Error::OutOfMemory);
            }
            let (n, den) = frame.delay().numer_denom_ms();
            let duration_ns = u64::from(n) * 1_000_000 / u64::from(den.max(1));
            let mut image = DynamicImage::ImageRgba8(frame.into_buffer());
            image.apply_orientation(orientation);
            if decoder.frames.is_empty() {
                decoder.header.width = image.width();
                decoder.header.height = image.height();
                decoder.set_target_size(image.width(), image.height())?;
            } else if decoder.target != (image.width(), image.height()) {
                return Err(Error::Corrupt);
            }
            decoder.frames.push(Decoded {
                pixels: image.into_rgba8().into_raw(),
                duration_ns,
            });
        }
        if decoder.frames.is_empty() {
            return Err(Error::Corrupt);
        }
        Ok(decoder)
    }
    fn empty(width: u32, height: u32, mime_type: &'static str, has_alpha: bool) -> Self {
        Self {
            header: Header {
                width,
                height,
                mime_type,
                format: PixelFormat::Rgba8888,
                has_alpha,
                data_space: SRGB,
            },
            frames: Vec::new(),
            index: 0,
            repeat_count: 0,
            target: (width, height),
            crop: Rect::full(width, height),
            output: PixelFormat::Rgba8888,
            unpremultiplied: false,
        }
    }
    pub fn header(&self) -> Header {
        self.header
    }
    pub fn set_format(&mut self, format: PixelFormat) -> Result<()> {
        if format == PixelFormat::Rgb565 && self.header.has_alpha {
            return Err(Error::Unsupported);
        }
        self.output = format;
        Ok(())
    }
    pub fn set_unpremultiplied(&mut self, yes: bool) {
        self.unpremultiplied = yes;
    }
    pub fn set_data_space(&mut self, space: i32) {
        self.header.data_space = space;
    }
    pub fn set_target_size(&mut self, w: u32, h: u32) -> Result<()> {
        if !(1..=16384).contains(&w) || !(1..=16384).contains(&h) {
            return Err(Error::Invalid);
        }
        self.target = (w, h);
        self.crop = Rect::full(w, h);
        Ok(())
    }
    pub fn sampled_size(&self, sample: u32) -> Result<(u32, u32)> {
        if sample == 0 {
            return Err(Error::Invalid);
        }
        Ok((
            (self.header.width / sample).max(1),
            (self.header.height / sample).max(1),
        ))
    }
    pub fn set_crop(&mut self, crop: Rect) -> Result<()> {
        let (w, h) = self.target;
        if crop == Rect::default() {
            self.crop = Rect::full(w, h);
        } else if crop.is_empty() || !crop.within(w, h) {
            return Err(Error::Invalid);
        } else {
            self.crop = crop;
        }
        Ok(())
    }
    pub fn output_size(&self) -> (u32, u32) {
        (
            (self.crop.right - self.crop.left) as u32,
            (self.crop.bottom - self.crop.top) as u32,
        )
    }
    pub fn minimum_stride(&self) -> usize {
        self.output_size().0 as usize * self.output.depth()
    }
    pub fn decode(&self) -> Result<Bitmap> {
        let (w, h) = self.output_size();
        let mut info = BitmapInfo::new(w, h, self.output)?;
        info.premultiplied = !self.unpremultiplied;
        info.data_space = self.header.data_space;
        let mut bitmap = Bitmap::new(info)?;
        self.decode_into(bitmap.pixels_mut(), info.stride)?;
        Ok(bitmap)
    }
    pub fn decode_into(&self, dst: &mut [u8], stride: usize) -> Result<()> {
        let (_, height) = self.output_size();
        let min = self.minimum_stride();
        let total = stride.checked_mul(height as usize).ok_or(Error::Invalid)?;
        if stride < min || dst.len() < total {
            return Err(Error::Invalid);
        }
        let rgba = self.frames[self.index].pixels.as_chunks::<4>().0;
        for (row, data) in dst[..total].chunks_exact_mut(stride).enumerate() {
            let y = (row + self.crop.top as usize) * self.header.height as usize
                / self.target.1 as usize;
            for (col, pixel) in data[..min]
                .chunks_exact_mut(self.output.depth())
                .enumerate()
            {
                let x = (col + self.crop.left as usize) * self.header.width as usize
                    / self.target.0 as usize;
                self.output.write(
                    rgba[y * self.header.width as usize + x],
                    pixel,
                    !self.unpremultiplied,
                );
            }
        }
        Ok(())
    }
    pub fn is_animated(&self) -> bool {
        self.frames.len() > 1
    }
    pub fn repeat_count(&self) -> i32 {
        self.repeat_count
    }
    pub fn advance_frame(&mut self) -> Result<()> {
        if self.index + 1 >= self.frames.len() {
            return Err(Error::EndOfStream);
        }
        self.index += 1;
        Ok(())
    }
    pub fn rewind(&mut self) {
        self.index = 0;
    }
    /// The codecs yield fully composited RGBA frames. Per-frame disposal is
    /// already resolved, so callers need no previous-frame scratch buffer.
    pub fn frame_info(&self) -> FrameInfo {
        FrameInfo {
            duration_ns: self.frames[self.index].duration_ns,
            rect: Rect::full(self.header.width, self.header.height),
            has_alpha: self.header.has_alpha,
            dispose_op: 1,
            blend_op: 1,
        }
    }
    pub fn set_internally_handle_dispose_previous(&mut self, enabled: bool) -> Result<()> {
        if self.is_animated() && !enabled {
            return Err(Error::Unsupported);
        }
        Ok(())
    }
}

pub fn result_to_string(code: i32) -> &'static str {
    match code {
        0 => "ANDROID_IMAGE_DECODER_SUCCESS",
        -1 => "ANDROID_IMAGE_DECODER_INCOMPLETE",
        -2 => "ANDROID_IMAGE_DECODER_ERROR",
        -3 => "ANDROID_IMAGE_DECODER_INVALID_CONVERSION",
        -4 => "ANDROID_IMAGE_DECODER_INVALID_SCALE",
        -5 => "ANDROID_IMAGE_DECODER_BAD_PARAMETER",
        -6 => "ANDROID_IMAGE_DECODER_INVALID_INPUT",
        -7 => "ANDROID_IMAGE_DECODER_SEEK_ERROR",
        -8 => "ANDROID_IMAGE_DECODER_INTERNAL_ERROR",
        -9 => "ANDROID_IMAGE_DECODER_UNSUPPORTED_FORMAT",
        -10 => "ANDROID_IMAGE_DECODER_FINISHED",
        -11 => "ANDROID_IMAGE_DECODER_INVALID_STATE",
        _ => "ANDROID_IMAGE_DECODER_UNKNOWN",
    }
}
