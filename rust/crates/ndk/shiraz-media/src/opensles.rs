// SPDX-License-Identifier: GPL-3.0-only
//! OpenSL ES PCM players and recorders. A successful construction returns
//! a realized Rust object. Audio is clocked by the same worker as AAudio.
//! Completion callbacks can refill or clear the queue without a lock inversion.
use crate::{
    Error, Result,
    audio::{self, Direction, Format},
};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interface {
    Engine,
    Play,
    Volume,
    BufferQueue,
    AndroidSimpleBufferQueue,
    AndroidConfiguration,
    OutputMix,
    Record,
}
pub const ENGINE_INTERFACES: [Interface; 1] = [Interface::Engine];

#[derive(Default)]
pub struct Engine(Arc<()>);
pub struct OutputMix(Arc<()>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pcm {
    pub sample_rate: u32,
    pub channels: u32,
    pub format: Format,
    pub capacity: usize,
}
impl Default for Pcm {
    fn default() -> Self {
        Self {
            sample_rate: 48000,
            channels: 2,
            format: Format::I16,
            capacity: 4,
        }
    }
}
impl Engine {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn create_output_mix(&self) -> OutputMix {
        OutputMix(self.0.clone())
    }
    pub fn player(&self, mix: &OutputMix, format: Pcm, required: &[Interface]) -> Result<Builder> {
        if !Arc::ptr_eq(&self.0, &mix.0) {
            return Err(Error::Invalid);
        }
        Builder::new(Direction::Output, format, required)
    }
    pub fn recorder(&self, format: Pcm, required: &[Interface]) -> Result<Builder> {
        Builder::new(Direction::Input, format, required)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// Played bytes, or filled capture bytes. Ownership returns to the client.
    Complete {
        index: u64,
        buffer: Vec<u8>,
    },
    Marker,
    End,
    Disconnected(Error),
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EventMask {
    pub marker: bool,
    pub end: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Stopped,
    Paused,
    Running,
    Disconnected,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueState {
    pub count: usize,
    pub index: u64,
    pub frames: u64,
    pub state: State,
}

#[derive(Default)]
struct Inner {
    buffers: VecDeque<Vec<u8>>,
    offset: usize,
    pending: VecDeque<Vec<u8>>,
    state: State,
    index: u64,
    frames: u64,
    generation: u64,
    marker: Option<Duration>,
    fired: bool,
    mask: EventMask,
    volume_mb: i16,
    muted: bool,
}

#[derive(Clone)]
pub struct BufferQueue {
    inner: Arc<Mutex<Inner>>,
    pcm: Pcm,
    direction: Direction,
}
impl BufferQueue {
    pub fn format(&self) -> Pcm {
        self.pcm
    }
    pub fn direction(&self) -> Direction {
        self.direction
    }
    fn frame_bytes(&self) -> usize {
        self.pcm.channels as usize * self.pcm.format.bytes()
    }
    pub fn enqueue(&self, data: Vec<u8>) -> Result<()> {
        if data.is_empty()
            || data.len() > 4 * 1024 * 1024
            || !data.len().is_multiple_of(self.frame_bytes())
        {
            return Err(Error::Invalid);
        }
        let mut q = self.inner.lock().unwrap();
        if q.state == State::Disconnected {
            return Err(Error::Disconnected);
        }
        if q.buffers.len() + q.pending.len() >= self.pcm.capacity {
            return Err(Error::WouldBlock);
        }
        q.buffers.push_back(data);
        Ok(())
    }
    pub fn clear(&self) {
        let mut q = self.inner.lock().unwrap();
        q.buffers.clear();
        q.pending.clear();
        q.offset = 0;
        q.index = 0;
        q.generation = q.generation.wrapping_add(1);
    }
    pub fn state(&self) -> QueueState {
        let q = self.inner.lock().unwrap();
        QueueState {
            count: q.buffers.len() + q.pending.len(),
            index: q.index,
            frames: q.frames,
            state: q.state,
        }
    }
    pub fn position(&self) -> Duration {
        self.time(self.state().frames)
    }
    fn time(&self, frames: u64) -> Duration {
        let rate = u64::from(self.pcm.sample_rate);
        Duration::new(
            frames / rate,
            ((frames % rate) * 1_000_000_000 / rate) as u32,
        )
    }
    pub fn set_marker(&self, position: Option<Duration>) {
        let mut q = self.inner.lock().unwrap();
        q.marker = position;
        q.fired = false;
    }
    pub fn marker(&self) -> Option<Duration> {
        self.inner.lock().unwrap().marker
    }
    pub fn set_event_mask(&self, mask: EventMask) {
        self.inner.lock().unwrap().mask = mask;
    }
    pub fn event_mask(&self) -> EventMask {
        self.inner.lock().unwrap().mask
    }
    pub fn set_volume(&self, millibels: i16) -> Result<()> {
        if millibels > 0 {
            return Err(Error::OutOfRange);
        }
        self.inner.lock().unwrap().volume_mb = millibels;
        Ok(())
    }
    pub fn volume(&self) -> i16 {
        self.inner.lock().unwrap().volume_mb
    }
    pub fn set_muted(&self, muted: bool) {
        self.inner.lock().unwrap().muted = muted
    }
    pub fn muted(&self) -> bool {
        self.inner.lock().unwrap().muted
    }

    // Complete after the previous block has spent its time on the audio clock.
    fn complete(&self, callback: &Callback) {
        loop {
            let mut q = self.inner.lock().unwrap();
            let Some(buffer) = q.pending.pop_front() else {
                return;
            };
            q.index += 1;
            q.frames += (buffer.len() / self.frame_bytes()) as u64;
            let (index, generation) = (q.index, q.generation);
            drop(q);
            callback(self, Event::Complete { index, buffer });
            let mut q = self.inner.lock().unwrap();
            if q.generation != generation {
                return;
            }
            let marker = !q.fired && q.marker.is_some_and(|t| self.time(q.frames) >= t);
            q.fired |= marker;
            let at_marker = marker && q.mask.marker;
            let ended = q.mask.end && q.pending.is_empty() && q.buffers.is_empty();
            drop(q);
            if at_marker {
                callback(self, Event::Marker);
            }
            if ended {
                callback(self, Event::End);
            }
        }
    }

    fn process(&self, block: &mut [u8], callback: &Callback) {
        self.complete(callback);
        let mut q = self.inner.lock().unwrap();
        if q.state != State::Running {
            return;
        }
        let mut written = 0;
        while written < block.len() {
            let offset = q.offset;
            let Some(front) = q.buffers.front_mut() else {
                break;
            };
            let count = (front.len() - offset).min(block.len() - written);
            let dst = &mut block[written..written + count];
            let src = &mut front[offset..offset + count];
            if self.direction == Direction::Output {
                dst.copy_from_slice(src)
            } else {
                src.copy_from_slice(dst)
            }
            written += count;
            if offset + count == front.len() {
                let done = q.buffers.pop_front().unwrap();
                q.pending.push_back(done);
                q.offset = 0;
            } else {
                q.offset += count;
            }
        }
        let (volume, muted) = (q.volume_mb, q.muted);
        drop(q);
        if self.direction == Direction::Output && (muted || volume != 0) {
            let gain = if muted {
                0.
            } else {
                10_f32.powf(f32::from(volume) / 2000.)
            };
            apply_gain(&mut block[..written], self.pcm.format, gain);
        }
    }
}

fn apply_gain(block: &mut [u8], format: Format, gain: f32) {
    if gain == 0. {
        block.fill(0);
        return;
    }
    if format == Format::I16 {
        for sample in block.as_chunks_mut::<2>().0 {
            *sample = ((i16::from_le_bytes(*sample) as f32 * gain).round() as i16).to_le_bytes();
        }
    } else {
        for sample in block.as_chunks_mut::<4>().0 {
            *sample = (f32::from_le_bytes(*sample) * gain).to_le_bytes();
        }
    }
}

type Callback = Arc<dyn Fn(&BufferQueue, Event) + Send + Sync>;
pub struct Builder {
    queue: BufferQueue,
    callback: Callback,
    builder: audio::StreamBuilder,
}
impl Builder {
    fn new(direction: Direction, pcm: Pcm, required: &[Interface]) -> Result<Self> {
        if !(8000..=192000).contains(&pcm.sample_rate)
            || !(1..=2).contains(&pcm.channels)
            || !(1..=64).contains(&pcm.capacity)
            || !matches!(pcm.format, Format::I16 | Format::Float)
        {
            return Err(Error::Invalid);
        }
        if required.len() > 32 {
            return Err(Error::Invalid);
        }
        for id in required {
            let supported = match id {
                Interface::BufferQueue
                | Interface::AndroidSimpleBufferQueue
                | Interface::AndroidConfiguration => true,
                Interface::Play | Interface::Volume => direction == Direction::Output,
                Interface::Record => direction == Direction::Input,
                _ => false,
            };
            if !supported {
                return Err(Error::Unsupported);
            }
        }
        let mut builder = audio::StreamBuilder::default();
        builder.config.direction = direction;
        builder.config.format = pcm.format;
        builder.config.sample_rate = pcm.sample_rate;
        builder.config.channels = pcm.channels;
        builder.config.frames_per_callback = (pcm.sample_rate / 200) as usize;
        let queue = BufferQueue {
            inner: Arc::default(),
            pcm,
            direction,
        };
        Ok(Self {
            queue,
            callback: Arc::new(|_, _| {}),
            builder,
        })
    }
    pub fn on_event(&mut self, cb: impl Fn(&BufferQueue, Event) + Send + Sync + 'static) {
        self.callback = Arc::new(cb);
    }
    pub fn endpoint(
        &mut self,
        cb: impl FnMut(&audio::Config, &mut [u8]) -> Result<()> + Send + 'static,
    ) {
        self.builder.endpoint(cb);
    }
    pub fn realize(mut self) -> Result<PcmStream> {
        let q = self.queue.clone();
        let cb = self.callback.clone();
        self.builder.data_callback(move |_, block| {
            q.process(block, &cb);
            audio::CallbackResult::Continue
        });
        let q = self.queue.clone();
        self.builder.error_callback(move |error| {
            q.inner.lock().unwrap().state = State::Disconnected;
            (self.callback)(&q, Event::Disconnected(error));
        });
        Ok(PcmStream {
            queue: self.queue,
            stream: self.builder.open()?,
        })
    }
}
pub struct PcmStream {
    queue: BufferQueue,
    stream: audio::Stream,
}
impl PcmStream {
    pub fn queue(&self) -> &BufferQueue {
        &self.queue
    }
    pub fn set_state(&self, state: State) -> Result<()> {
        if state == State::Disconnected {
            return Err(Error::Invalid);
        }
        let mut q = self.queue.inner.lock().unwrap();
        if q.state == State::Disconnected {
            return Err(Error::Disconnected);
        }
        match state {
            State::Running => self.stream.start()?,
            State::Paused if self.queue.direction == Direction::Output => self.stream.pause()?,
            _ => self.stream.stop()?,
        }
        q.state = state;
        Ok(())
    }
}
impl Drop for PcmStream {
    fn drop(&mut self) {
        self.stream.close();
        self.queue.inner.lock().unwrap().state = State::Disconnected;
    }
}
