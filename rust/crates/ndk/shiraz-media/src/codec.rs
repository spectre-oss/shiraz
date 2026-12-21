// SPDX-License-Identifier: GPL-3.0-only
//! Software codecs with bounded, single-buffer ownership. Rust channels carry
//! availability events, and submitting an input performs the conversion on the
//! caller's thread. Hardware codecs and protected playback are unavailable.
use crate::{
    Error, Result,
    crypto::{CryptoInfo, Mode},
    format::{BufferInfo, CODEC_CONFIG, END_OF_STREAM, MediaFormat},
};
use shiraz_window::{
    Consumer, NativeWindow,
    bitmap::{Bitmap, BitmapInfo, Compression, PixelFormat},
    decoder::Decoder,
};
use std::sync::mpsc::Sender;

const LIMIT: usize = 64 * 1024 * 1024;
const FORMATS: [(&str, &str, Compression); 3] = [
    ("image/png", "png", Compression::Png),
    ("image/jpeg", "jpeg", Compression::Jpeg),
    ("image/webp", "webp", Compression::WebpLossless),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    InputAvailable,
    OutputAvailable(BufferInfo),
    FormatChanged,
    Error(Error),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Initialized,
    Configured,
    Started,
    Ended,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Release {
    Discard,
    Render,
    /// Publish now and pass the presentation time to the receiving surface.
    RenderAt(u64),
}

struct Output {
    info: BufferInfo,
    data: Vec<u8>,
}
pub struct Codec {
    index: usize,
    encode: bool,
    name: String,
    state: State,
    input_format: MediaFormat,
    output_format: MediaFormat,
    input_surface: Option<Consumer>,
    output_surface: Option<NativeWindow>,
    events: Option<Sender<Event>>,
    quality: u8,
    capacity: usize,
    input: Vec<u8>,
    leased: bool,
    output: Option<Output>,
}

impl Codec {
    pub fn decoder(mime: &str) -> Result<Self> {
        Self::new(mime, false)
    }
    pub fn encoder(mime: &str) -> Result<Self> {
        Self::new(mime, true)
    }
    pub fn by_name(name: &str) -> Result<Self> {
        for (mime, short, _) in FORMATS {
            if name == format!("shiraz.{short}.encoder") {
                return Self::encoder(mime);
            }
            if name == format!("shiraz.{short}.decoder") {
                return Self::decoder(mime);
            }
        }
        Err(Error::Unsupported)
    }
    fn new(mime: &str, encode: bool) -> Result<Self> {
        let index = FORMATS
            .iter()
            .position(|(s, _, _)| *s == mime)
            .ok_or(Error::Unsupported)?;
        let name = format!(
            "shiraz.{}.{}",
            FORMATS[index].1,
            if encode { "encoder" } else { "decoder" }
        );
        Ok(Self {
            index,
            encode,
            name,
            state: State::Initialized,
            input_format: MediaFormat::default(),
            output_format: MediaFormat::default(),
            input_surface: None,
            output_surface: None,
            events: None,
            quality: 90,
            capacity: 0,
            input: Vec::new(),
            leased: false,
            output: None,
        })
    }
    pub fn name(&self) -> &str {
        &self.name
    }
    pub fn state(&self) -> State {
        self.state
    }
    pub fn input_format(&self) -> Result<&MediaFormat> {
        if self.state == State::Initialized {
            return Err(Error::InvalidState);
        }
        Ok(&self.input_format)
    }
    pub fn output_format(&self) -> Result<&MediaFormat> {
        if self.state == State::Initialized {
            return Err(Error::InvalidState);
        }
        Ok(&self.output_format)
    }
    pub fn set_notifications(&mut self, events: Option<Sender<Event>>) {
        self.events = events;
    }
    fn notify(&self, event: Event) {
        if let Some(tx) = &self.events {
            let _ = tx.send(event);
        }
    }
    pub fn configure(&mut self, format: &MediaFormat) -> Result<()> {
        if self.state != State::Initialized {
            return Err(Error::InvalidState);
        }
        if format.mime() != Some(FORMATS[self.index].0) {
            return Err(Error::Invalid);
        }
        let mut raw = MediaFormat::new("image/rgba");
        let (width, height) = dimensions(format);
        if self.encode || width != 0 || height != 0 {
            bitmap_info(width, height)?;
            raw.set_i32("width", width as i32);
            raw.set_i32("height", height as i32);
        }
        let capacity = if self.encode {
            width as usize * height as usize * 4
        } else if let Some(size) = format.i32("max-input-size") {
            size.try_into().map_err(|_| Error::Invalid)?
        } else {
            format.size("max-input-size").unwrap_or(1024 * 1024)
        };
        if capacity == 0 || capacity > LIMIT {
            return Err(Error::OutOfRange);
        }
        self.quality = quality(format.i32("quality").unwrap_or(90))?;
        self.capacity = capacity;
        (self.input_format, self.output_format) = if self.encode {
            (raw, format.clone())
        } else {
            (format.clone(), raw)
        };
        self.state = State::Configured;
        Ok(())
    }
    pub fn set_parameters(&mut self, params: &MediaFormat) -> Result<()> {
        if self.state == State::Initialized {
            return Err(Error::InvalidState);
        }
        if !self.encode {
            return Err(Error::Unsupported);
        }
        self.quality = quality(params.i32("quality").ok_or(Error::Unsupported)?)?;
        Ok(())
    }
    /// A reusable CPU producer endpoint. Pass a clone to `set_input_surface`.
    /// Only one encoder can be attached at a time. Stopping or dropping it
    /// frees the endpoint while the producer keeps its window and last frame.
    pub fn persistent_input_surface(width: u32, height: u32) -> Result<NativeWindow> {
        bitmap_info(width, height)?;
        NativeWindow::new(width, height).map_err(|_| Error::TooLarge)
    }
    pub fn create_input_surface(&mut self) -> Result<NativeWindow> {
        if !self.encode || self.state != State::Configured {
            return Err(Error::InvalidState);
        }
        let (w, h) = dimensions(&self.input_format);
        let window = Self::persistent_input_surface(w, h)?;
        self.set_input_surface(window.clone())?;
        Ok(window)
    }
    pub fn set_input_surface(&mut self, surface: NativeWindow) -> Result<()> {
        if !self.encode || self.state != State::Configured {
            return Err(Error::InvalidState);
        }
        if surface.dimensions() != dimensions(&self.input_format) {
            return Err(Error::Invalid);
        }
        if self
            .input_surface
            .as_ref()
            .is_some_and(|s| s.window().same_window(&surface))
        {
            return Ok(());
        }
        self.input_surface = Some(surface.connect_consumer().map_err(|_| Error::Busy)?);
        Ok(())
    }
    pub fn set_output_surface(&mut self, surface: NativeWindow) -> Result<()> {
        if self.encode || self.state == State::Initialized {
            return Err(Error::InvalidState);
        }
        self.output_surface = Some(surface);
        Ok(())
    }
    pub fn start(&mut self) -> Result<()> {
        if self.state != State::Configured {
            return Err(Error::InvalidState);
        }
        self.state = State::Started;
        self.notify(Event::FormatChanged);
        self.notify(Event::InputAvailable);
        Ok(())
    }
    pub fn stop(&mut self) -> Result<()> {
        if !matches!(self.state, State::Started | State::Ended) {
            return Err(Error::InvalidState);
        }
        self.output = None;
        self.input = Vec::new();
        self.leased = false;
        self.input_surface = None;
        self.output_surface = None;
        self.state = State::Initialized;
        Ok(())
    }
    pub fn flush(&mut self) -> Result<()> {
        if !matches!(self.state, State::Started | State::Ended) {
            return Err(Error::InvalidState);
        }
        self.output = None;
        self.leased = false;
        self.state = State::Started;
        self.notify(Event::InputAvailable);
        Ok(())
    }
    fn can_submit(&self) -> Result<()> {
        if self.state != State::Started {
            return Err(Error::InvalidState);
        }
        if self.output.is_some() {
            return Err(Error::WouldBlock);
        }
        Ok(())
    }
    /// Reserves the sole input slot and returns its writable bytes.
    pub fn dequeue_input(&mut self) -> Result<&mut [u8]> {
        self.can_submit()?;
        if self.input_surface.is_some() {
            return Err(Error::InvalidState);
        }
        if self.leased {
            return Err(Error::WouldBlock);
        }
        self.input.resize(self.capacity, 0);
        self.leased = true;
        Ok(&mut self.input)
    }
    pub fn input_buffer(&mut self) -> Result<&mut [u8]> {
        if !self.leased {
            return Err(Error::InvalidState);
        }
        Ok(&mut self.input)
    }
    pub fn queue_input(&mut self, info: BufferInfo) -> Result<()> {
        self.can_submit()?;
        if !self.leased {
            return Err(Error::InvalidState);
        }
        let data = info.slice(&self.input)?;
        let result = self.convert(data, info);
        self.submit(result, info)?;
        self.leased = false;
        Ok(())
    }
    pub fn queue_secure_input(&mut self, info: BufferInfo, crypto: &CryptoInfo) -> Result<()> {
        if crypto.mode() != Mode::Clear || crypto.encrypted_bytes().iter().any(|&v| v != 0) {
            return Err(Error::Unsupported);
        }
        if crypto.clear_bytes().iter().sum::<usize>() != info.size {
            return Err(Error::Invalid);
        }
        self.queue_input(info)
    }
    /// Submit one snapshot of the configured input surface.
    pub fn queue_surface(&mut self, time_us: i64) -> Result<()> {
        self.can_submit()?;
        let frame = self
            .input_surface
            .as_ref()
            .ok_or(Error::InvalidState)?
            .window()
            .snapshot();
        if (frame.width(), frame.height()) != dimensions(&self.input_format) {
            return Err(Error::Invalid);
        }
        let info = BufferInfo {
            offset: 0,
            size: frame.rgba().len(),
            time_us,
            flags: 0,
        };
        self.submit(self.convert(frame.rgba(), info), info)
    }
    pub fn signal_end_of_input(&mut self) -> Result<()> {
        self.can_submit()?;
        if self.leased {
            return Err(Error::InvalidState);
        }
        self.submit(
            Ok((Vec::new(), None)),
            BufferInfo {
                flags: END_OF_STREAM,
                ..BufferInfo::default()
            },
        )
    }
    pub fn dequeue_output(&self) -> Result<BufferInfo> {
        if !matches!(self.state, State::Started | State::Ended) {
            return Err(Error::InvalidState);
        }
        self.output
            .as_ref()
            .map(|o| o.info)
            .ok_or(if self.state == State::Ended {
                Error::EndOfStream
            } else {
                Error::WouldBlock
            })
    }
    pub fn output_buffer(&self) -> Result<&[u8]> {
        self.dequeue_output()?;
        Ok(&self.output.as_ref().unwrap().data)
    }
    pub fn release_output(&mut self, action: Release) -> Result<()> {
        let data = self.output_buffer()?;
        if action != Release::Discard && !data.is_empty() {
            let surface = self.output_surface.as_ref().ok_or(Error::InvalidState)?;
            let mut lock = surface.lock().map_err(|_| Error::Busy)?;
            if lock.dimensions() != dimensions(&self.output_format)
                || lock.rgba_mut().len() != data.len()
            {
                return Err(Error::Invalid);
            }
            lock.rgba_mut().copy_from_slice(data);
            match action {
                Release::RenderAt(ns) => lock.unlock_and_post_at(ns),
                _ => lock.unlock_and_post(),
            }
            .map_err(|_| Error::WouldBlock)?;
        }
        self.output = None;
        if self.state == State::Started {
            self.notify(Event::InputAvailable);
        }
        Ok(())
    }

    fn convert(&self, data: &[u8], info: BufferInfo) -> Result<Converted> {
        if data.is_empty() && info.flags & END_OF_STREAM != 0 {
            return Ok((Vec::new(), None));
        }
        if info.flags & CODEC_CONFIG != 0 {
            return Err(Error::Unsupported);
        }
        if self.encode {
            let (w, h) = dimensions(&self.input_format);
            let mut raw = bitmap_info(w, h)?;
            raw.premultiplied = false;
            if data.len() != self.capacity {
                return Err(Error::Invalid);
            }
            let bmp = Bitmap::from_pixels(raw, data.into()).map_err(|_| Error::Invalid)?;
            let mut out = Vec::new();
            bmp.compress(FORMATS[self.index].2, self.quality, &mut out)
                .map_err(|_| Error::Io)?;
            if out.len() > LIMIT {
                return Err(Error::TooLarge);
            }
            Ok((out, None))
        } else {
            let mut decoder = Decoder::from_buffer(data).map_err(|_| Error::Malformed)?;
            if decoder.header().mime_type != FORMATS[self.index].0 {
                return Err(Error::Invalid);
            }
            decoder.set_unpremultiplied(true);
            let (width, height) = decoder.output_size();
            let bmp = decoder.decode().map_err(|_| Error::Malformed)?;
            let pixels = bmp.to_rgba().map_err(|_| Error::TooLarge)?;
            Ok((pixels, Some((width, height))))
        }
    }
    fn submit(&mut self, converted: Result<Converted>, mut info: BufferInfo) -> Result<()> {
        let (data, size) = converted.inspect_err(|&e| self.notify(Event::Error(e)))?;
        if let Some((w, h)) = size
            && dimensions(&self.output_format) != (w, h)
        {
            self.output_format.set_i32("width", w as i32);
            self.output_format.set_i32("height", h as i32);
            self.notify(Event::FormatChanged);
        }
        if info.flags & END_OF_STREAM != 0 {
            self.state = State::Ended
        }
        info.offset = 0;
        info.size = data.len();
        self.output = Some(Output { info, data });
        self.notify(Event::OutputAvailable(info));
        Ok(())
    }
}
type Converted = (Vec<u8>, Option<(u32, u32)>);
fn dimensions(format: &MediaFormat) -> (u32, u32) {
    (
        format.i32("width").unwrap_or_default() as u32,
        format.i32("height").unwrap_or_default() as u32,
    )
}
fn bitmap_info(width: u32, height: u32) -> Result<BitmapInfo> {
    BitmapInfo::new(width, height, PixelFormat::Rgba8888).map_err(|_| Error::Invalid)
}
fn quality(value: i32) -> Result<u8> {
    if !(0..=100).contains(&value) {
        return Err(Error::OutOfRange);
    }
    Ok(value as u8)
}
