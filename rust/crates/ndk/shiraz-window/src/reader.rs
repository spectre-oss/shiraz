// SPDX-License-Identifier: GPL-3.0-only
//! Reader with two waiting frames, a separate acquired-image budget and
//! producer backpressure. A full queue returns Busy so the caller can retry.
use crate::{
    Error, Frame, NativeWindow, Rect, Result,
    buffer::{CPU_READ, Descriptor, HardwareBuffer, ReadLock},
    fence::Fence,
};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, Weak},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageFormat {
    Rgba8888 = 1,
    Private = 34,
}

pub type Listener = Arc<dyn Fn(&ImageReader) + Send + Sync>;

#[derive(Default)]
struct Queue {
    frames: VecDeque<Frame>,
    acquired: usize,
    retiring: Vec<(Fence, HardwareBuffer)>,
    listener: Option<Listener>,
}
struct Inner {
    queue: Mutex<Queue>,
    window: NativeWindow,
    desc: Descriptor,
    format: ImageFormat,
    max_images: usize,
}
#[derive(Clone)]
pub struct ImageReader(Arc<Inner>);

impl ImageReader {
    pub fn new(width: u32, height: u32, max_images: usize) -> Result<Self> {
        Self::with_usage(width, height, ImageFormat::Rgba8888, CPU_READ, max_images)
    }
    pub fn with_usage(
        width: u32,
        height: u32,
        format: ImageFormat,
        usage: u64,
        max_images: usize,
    ) -> Result<Self> {
        let desc = Descriptor::rgba(width, height, usage);
        if !(1..=32).contains(&max_images)
            || desc.size()? as u64 * (max_images as u64 + 2) > 256 * 1024 * 1024
            || (format == ImageFormat::Private && usage & 0xff != 0)
        {
            return Err(Error::Invalid);
        }
        let window = NativeWindow::new(width, height)?;
        let inner = Arc::new(Inner {
            queue: Mutex::default(),
            window,
            desc,
            format,
            max_images,
        });
        let owner = Arc::downgrade(&inner);
        inner.window.set_sink(Box::new(move |w, h| {
            let inner = owner.upgrade().ok_or(Error::Closed)?;
            if w != width || h != height {
                return Err(Error::StaleFrame);
            }
            if inner.queue.lock().unwrap().frames.len() >= 2 {
                return Err(Error::Busy);
            }
            Ok(Box::new(move |frame| {
                let mut q = inner.queue.lock().unwrap();
                q.frames.push_back(frame.clone());
                let listener = q.listener.clone()?;
                drop(q);
                Some(Box::new(move || listener(&Self(inner))))
            }))
        }));
        Ok(Self(inner))
    }
    pub fn window(&self) -> NativeWindow {
        self.0.window.clone()
    }
    pub fn width(&self) -> u32 {
        self.0.desc.width
    }
    pub fn height(&self) -> u32 {
        self.0.desc.height
    }
    pub fn format(&self) -> ImageFormat {
        self.0.format
    }
    pub fn max_images(&self) -> usize {
        self.0.max_images
    }
    /// Invoked on the producer thread after publication, outside all locks.
    pub fn set_listener(&self, listener: Option<Listener>) {
        let old = std::mem::replace(&mut self.0.queue.lock().unwrap().listener, listener);
        drop(old);
    }
    pub fn acquire_next(&self) -> Result<Image> {
        self.acquire(false)
    }
    pub fn acquire_latest(&self) -> Result<Image> {
        self.acquire(true)
    }
    /// CPU uploads complete before the image is returned, hence the empty fence.
    pub fn acquire_async(&self, latest: bool) -> Result<(Image, Fence)> {
        Ok((self.acquire(latest)?, Fence::default()))
    }
    fn acquire(&self, latest: bool) -> Result<Image> {
        let mut q = self.0.queue.lock().unwrap();
        q.retiring.retain(|(f, _)| !f.signaled());
        let available = self.0.max_images - q.acquired - q.retiring.len();
        if available == 0 {
            return Err(Error::MaxImagesAcquired);
        }
        if q.frames.is_empty() {
            return Err(Error::NoBuffer);
        }
        let newest = latest && available >= 2;
        let index = if newest { q.frames.len() - 1 } else { 0 };
        let frame = &q.frames[index];
        let buffer = HardwareBuffer::allocate(self.0.desc)?;
        buffer.upload(frame.rgba())?;
        let timestamp = frame.timestamp();
        q.frames.drain(..=index);
        q.acquired += 1;
        Ok(Image {
            owner: Arc::downgrade(&self.0),
            format: self.format(),
            buffer,
            timestamp,
            release: None,
        })
    }
}

/// A non-clonable image lease. A cloned HardwareBuffer keeps only its pixels.
pub struct Image {
    owner: Weak<Inner>,
    format: ImageFormat,
    buffer: HardwareBuffer,
    timestamp: u64,
    release: Option<Fence>,
}
impl Image {
    pub fn width(&self) -> u32 {
        self.buffer.describe().width
    }
    pub fn height(&self) -> u32 {
        self.buffer.describe().height
    }
    pub fn format(&self) -> ImageFormat {
        self.format
    }
    pub fn timestamp(&self) -> u64 {
        self.timestamp
    }
    pub fn crop_rect(&self) -> Rect {
        Rect::full(self.width(), self.height())
    }
    pub fn hardware_buffer(&self) -> HardwareBuffer {
        self.buffer.clone()
    }
    pub fn plane_count(&self) -> usize {
        usize::from(self.format != ImageFormat::Private)
    }
    pub fn plane(&self, index: usize) -> Result<Plane<'_>> {
        if index >= self.plane_count() {
            return Err(Error::Invalid);
        }
        Ok(Plane {
            data: self.buffer.read(None)?,
            pixel_stride: 4,
            row_stride: self.width() as usize * 4,
        })
    }
    pub fn release_async(mut self, fence: Fence) {
        self.release = Some(fence);
    }
}
pub struct Plane<'a> {
    pub data: ReadLock<'a>,
    pub pixel_stride: usize,
    pub row_stride: usize,
}
impl Drop for Image {
    fn drop(&mut self) {
        if let Some(inner) = self.owner.upgrade() {
            let mut q = inner.queue.lock().unwrap();
            q.acquired -= 1;
            if let Some(fence) = self.release.take()
                && !fence.signaled()
            {
                q.retiring.push((fence, self.buffer.clone()));
            }
        }
    }
}
