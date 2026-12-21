// SPDX-License-Identifier: GPL-3.0-only
use crate::{Error, Rect, Result, pixels, timestamp_ns, zeroes};
use std::sync::{Arc, Mutex};

/// A stable snapshot of a published frame, in straight-alpha RGBA byte order.
#[derive(Clone, Debug)]
pub struct Frame {
    width: u32,
    height: u32,
    revision: u64,
    timestamp: u64,
    rgba: Arc<Vec<u8>>,
}
impl Frame {
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn timestamp(&self) -> u64 {
        self.timestamp
    }
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
    pub fn copy_argb(&self, dest: &mut [u32]) -> Result<()> {
        if dest.len() < self.rgba.len() / 4 {
            return Err(Error::Invalid);
        }
        for (out, &[r, g, b, a]) in dest.iter_mut().zip(self.rgba.as_chunks::<4>().0) {
            *out = u32::from_be_bytes([a, r, g, b]);
        }
        Ok(())
    }
}

pub(crate) type Notice = Box<dyn FnOnce() + Send>;
// While a producer holds the window lease, no other producer can consume
// a reader queue slot. Check every target before publishing a capture.
pub(crate) type Enqueue = Box<dyn FnOnce(&Frame) -> Option<Notice> + Send>;
type Sink = Box<dyn Fn(u32, u32) -> Result<Enqueue> + Send + Sync>;
struct State {
    initial: (u32, u32),
    front: Frame,
    back: Option<Vec<u8>>,
    locked: bool,
    consumer: bool,
    sink: Option<Sink>,
}

#[derive(Clone)]
pub struct NativeWindow(Arc<Mutex<State>>);

/// Exclusive attachment for a pull-based consumer such as an image encoder.
/// Producers can keep rendering and retain the window across attachments.
pub struct Consumer(NativeWindow);

impl Consumer {
    pub fn window(&self) -> &NativeWindow {
        &self.0
    }
}
impl Drop for Consumer {
    fn drop(&mut self) {
        self.0.0.lock().unwrap().consumer = false;
    }
}

impl NativeWindow {
    pub fn new(width: u32, height: u32) -> Result<Self> {
        let len = pixels(width, height)? * 4;
        Ok(Self(Arc::new(Mutex::new(State {
            initial: (width, height),
            front: Frame {
                width,
                height,
                revision: 1,
                timestamp: 0,
                rgba: Arc::new(zeroes(len)?),
            },
            back: Some(zeroes(len)?),
            locked: false,
            consumer: false,
            sink: None,
        }))))
    }

    pub(crate) fn set_sink(&self, sink: Sink) {
        self.0.lock().unwrap().sink = Some(sink);
    }
    /// An image reader already owns its consumer endpoint.
    pub fn connect_consumer(&self) -> Result<Consumer> {
        let mut state = self.0.lock().unwrap();
        if state.consumer || state.sink.is_some() {
            return Err(Error::Busy);
        }
        state.consumer = true;
        Ok(Consumer(self.clone()))
    }
    pub fn same_window(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub fn snapshot(&self) -> Frame {
        self.0.lock().unwrap().front.clone()
    }
    pub fn dimensions(&self) -> (u32, u32) {
        let s = self.0.lock().unwrap();
        (s.front.width, s.front.height)
    }
    pub fn format(&self) -> u32 {
        1
    }
    pub fn revision(&self) -> u64 {
        self.0.lock().unwrap().front.revision
    }

    /// A host resize changes the size restored by a later (0,0) geometry request.
    pub fn resize(&self, width: u32, height: u32) -> Result<()> {
        self.geometry(width, height, true)
    }
    pub fn set_buffers_geometry(&self, width: u32, height: u32, format: u32) -> Result<()> {
        if !matches!(format, 0 | 1) {
            return Err(Error::Invalid);
        }
        self.geometry(width, height, false)
    }
    fn geometry(&self, width: u32, height: u32, host: bool) -> Result<()> {
        let mut s = self.0.lock().unwrap();
        if s.locked {
            return Err(Error::Busy);
        }
        let (width, height) = if !host && (width, height) == (0, 0) {
            s.initial
        } else {
            (width, height)
        };
        let len = pixels(width, height)? * 4;
        if (width, height) != (s.front.width, s.front.height) {
            let mut next = zeroes(len)?;
            let w = width as usize * 4;
            let old = s.front.width as usize * 4;
            let n = w.min(old);
            for (dst, src) in next.chunks_exact_mut(w).zip(s.front.rgba.chunks_exact(old)) {
                dst[..n].copy_from_slice(&src[..n]);
            }
            s.back = Some(zeroes(len)?);
            s.front = Frame {
                width,
                height,
                rgba: Arc::new(next),
                revision: s.front.revision.wrapping_add(1),
                timestamp: s.front.timestamp,
            };
        }
        if host {
            s.initial = (width, height);
        }
        Ok(())
    }
    pub fn lock(&self) -> Result<WindowLock> {
        let mut s = self.0.lock().unwrap();
        if s.locked {
            return Err(Error::Busy);
        }
        let data = match s.back.take() {
            Some(b) => b,
            None => zeroes(s.front.rgba.len())?,
        };
        s.locked = true;
        Ok(WindowLock {
            window: self.clone(),
            width: s.front.width,
            height: s.front.height,
            data: Some(data),
        })
    }
    pub fn post_argb(&self, width: u32, height: u32, src: &[u32]) -> Result<()> {
        if src.len() != pixels(width, height)? {
            return Err(Error::Invalid);
        }
        let mut buffer = self.lock()?;
        if (width, height) != (buffer.width, buffer.height) {
            return Err(Error::StaleFrame);
        }
        for (rgba, &argb) in buffer.rgba_mut().as_chunks_mut::<4>().0.iter_mut().zip(src) {
            let [a, r, g, b] = argb.to_be_bytes();
            rgba.copy_from_slice(&[r, g, b, a]);
        }
        buffer.unlock_and_post()
    }
    pub fn post_rgba(&self, width: u32, height: u32, src: &[u8]) -> Result<()> {
        if src.len() != pixels(width, height)? * 4 {
            return Err(Error::Invalid);
        }
        let mut buffer = self.lock()?;
        if (width, height) != (buffer.width, buffer.height) {
            return Err(Error::StaleFrame);
        }
        buffer.rgba_mut().copy_from_slice(src);
        buffer.unlock_and_post()
    }

    /// Send the same capture to multiple windows. If any target is busy,
    /// resized or closed, none is updated. Listeners run after all posts.
    pub fn post_rgba_to_all(targets: &[Self], width: u32, height: u32, src: &[u8]) -> Result<()> {
        if targets.is_empty() || src.len() != pixels(width, height)? * 4 {
            return Err(Error::Invalid);
        }
        let mut prepared = Vec::with_capacity(targets.len());
        let mut time = timestamp_ns();
        for target in targets {
            let lock = target.lock()?;
            if lock.dimensions() != (width, height) {
                return Err(Error::StaleFrame);
            }
            let enqueue = lock.prepare()?;
            time = time.max(target.snapshot().timestamp().saturating_add(1));
            prepared.push((lock, enqueue));
        }
        let mut notices = Vec::new();
        for (mut lock, enqueue) in prepared {
            lock.rgba_mut().copy_from_slice(src);
            if let Some(notice) = lock.publish(time, enqueue) {
                notices.push(notice);
            }
        }
        for notify in notices {
            notify();
        }
        Ok(())
    }
}

/// A producer owns the entire back buffer until submission. Dropping this guard
/// without posting cancels the frame and leaves the published snapshot intact.
pub struct WindowLock {
    window: NativeWindow,
    width: u32,
    height: u32,
    data: Option<Vec<u8>>,
}
impl WindowLock {
    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    pub fn stride(&self) -> u32 {
        self.width
    }
    pub fn dirty(&self) -> Rect {
        Rect::full(self.width, self.height)
    }
    pub fn rgba_mut(&mut self) -> &mut [u8] {
        self.data.as_deref_mut().unwrap()
    }
    pub fn unlock_and_post(self) -> Result<()> {
        self.unlock_and_post_at(timestamp_ns())
    }
    /// Tag the frame with its requested presentation timestamp. Software
    /// consumers can use this to schedule presentation on their own clock.
    pub fn unlock_and_post_at(self, presentation_ns: u64) -> Result<()> {
        let enqueue = self.prepare()?;
        if let Some(notify) = self.publish(presentation_ns, enqueue) {
            notify();
        }
        Ok(())
    }
    fn prepare(&self) -> Result<Option<Enqueue>> {
        let state = self.window.0.lock().unwrap();
        state
            .sink
            .as_ref()
            .map(|sink| sink(self.width, self.height))
            .transpose()
    }
    fn publish(mut self, presentation_ns: u64, enqueue: Option<Enqueue>) -> Option<Notice> {
        let mut s = self.window.0.lock().unwrap();
        let frame = Frame {
            width: self.width,
            height: self.height,
            revision: s.front.revision.wrapping_add(1),
            timestamp: presentation_ns.max(s.front.timestamp.saturating_add(1)),
            rgba: Arc::new(self.data.take().unwrap()),
        };
        s.locked = false;
        // The private sink only enqueues a frame. Run user code after unlocking.
        let notify = enqueue.and_then(|put| put(&frame));
        let old = std::mem::replace(&mut s.front, frame);
        s.back = Arc::try_unwrap(old.rgba).ok();
        notify
    }
}
impl Drop for WindowLock {
    fn drop(&mut self) {
        if let Some(data) = self.data.take() {
            let mut s = self.window.0.lock().unwrap();
            s.locked = false;
            s.back = Some(data);
        }
    }
}
