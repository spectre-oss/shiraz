// SPDX-License-Identifier: GPL-3.0-only
//! AAudio-style PCM streams. A timed Rust worker runs the callback or bounded
//! ring buffer. The default endpoint consumes output and supplies input silence.
//! Install a [StreamBuilder::endpoint] to read or write actual samples in Rust.
use crate::{Error, Result, now_ns};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicI32, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

// AAudio uses 1 and 2, distinct from the Java AudioAttributes values.
pub const SPATIALIZATION_BEHAVIOR_AUTO: i32 = 1;
pub const SPATIALIZATION_BEHAVIOR_NEVER: i32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Output,
    Input,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    I16 = 1,
    Float = 2,
    I24Packed = 3,
    I32 = 4,
}
impl Format {
    pub fn bytes(self) -> usize {
        match self {
            Self::I16 => 2,
            Self::Float | Self::I32 => 4,
            Self::I24Packed => 3,
        }
    }
}
impl TryFrom<i32> for Format {
    type Error = Error;
    fn try_from(value: i32) -> Result<Self> {
        match value {
            1 => Ok(Self::I16),
            0 | 2 => Ok(Self::Float),
            3 => Ok(Self::I24Packed),
            4 => Ok(Self::I32),
            _ => Err(Error::Unsupported),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Performance {
    None = 10,
    PowerSaving = 11,
    LowLatency = 12,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sharing {
    Exclusive,
    Shared,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CallbackResult {
    Continue,
    Stop,
}

macro_rules! states{
    ($($name:ident=$text:literal),+ $(,)?)=>{
        #[derive(Clone,Copy,Debug,PartialEq,Eq)]
        pub enum State{$($name),+}
        impl State{
            pub fn as_str(self)->&'static str{match self{$(Self::$name=>concat!("AAUDIO_STREAM_STATE_",$text)),+}}
        }
    }
}
states! {Uninitialized="UNINITIALIZED",Unknown="UNKNOWN",Open="OPEN",Starting="STARTING",
Started="STARTED",Pausing="PAUSING",Paused="PAUSED",Flushing="FLUSHING",Flushed="FLUSHED",
Stopping="STOPPING",Stopped="STOPPED",Closing="CLOSING",Closed="CLOSED",Disconnected="DISCONNECTED"}

pub fn result_to_text(code: i32) -> &'static str {
    match code {
        0 => "AAUDIO_OK",
        -899 => "AAUDIO_ERROR_DISCONNECTED",
        -898 => "AAUDIO_ERROR_ILLEGAL_ARGUMENT",
        -896 => "AAUDIO_ERROR_INTERNAL",
        -895 => "AAUDIO_ERROR_INVALID_STATE",
        -892 => "AAUDIO_ERROR_INVALID_HANDLE",
        -890 => "AAUDIO_ERROR_UNIMPLEMENTED",
        -889 => "AAUDIO_ERROR_UNAVAILABLE",
        -888 => "AAUDIO_ERROR_NO_FREE_HANDLES",
        -887 => "AAUDIO_ERROR_NO_MEMORY",
        -886 => "AAUDIO_ERROR_NULL",
        -885 => "AAUDIO_ERROR_TIMEOUT",
        -884 => "AAUDIO_ERROR_WOULD_BLOCK",
        -883 => "AAUDIO_ERROR_INVALID_FORMAT",
        -882 => "AAUDIO_ERROR_OUT_OF_RANGE",
        -881 => "AAUDIO_ERROR_NO_SERVICE",
        -880 => "AAUDIO_ERROR_INVALID_RATE",
        _ => "AAUDIO_ERROR_UNKNOWN",
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub device_id: i32,
    pub sample_rate: u32,
    pub channels: u32,
    pub channel_mask: u32,
    pub format: Format,
    pub sharing: Sharing,
    pub direction: Direction,
    pub capacity: usize,
    pub performance: Performance,
    pub usage: i32,
    pub content_type: i32,
    pub input_preset: i32,
    pub spatialization_behavior: i32,
    pub content_spatialized: bool,
    pub allowed_capture_policy: i32,
    pub session_id: i32,
    pub privacy_sensitive: bool,
    pub package_name: String,
    pub attribution_tag: String,
    pub frames_per_callback: usize,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            device_id: 0,
            sample_rate: 0,
            channels: 0,
            channel_mask: 0,
            format: Format::Float,
            sharing: Sharing::Shared,
            direction: Direction::Output,
            capacity: 0,
            performance: Performance::None,
            usage: 1,
            content_type: 2,
            input_preset: 1,
            spatialization_behavior: SPATIALIZATION_BEHAVIOR_AUTO,
            content_spatialized: false,
            allowed_capture_policy: 1,
            session_id: -1,
            privacy_sensitive: false,
            package_name: String::new(),
            attribution_tag: String::new(),
            frames_per_callback: 0,
        }
    }
}
impl Config {
    pub fn frame_bytes(&self) -> usize {
        self.format.bytes() * self.channels as usize
    }
    pub fn frames_per_burst(&self) -> usize {
        if self.performance == Performance::LowLatency {
            128
        } else {
            192
        }
    }
    pub fn set_channel_mask(&mut self, mask: u32) {
        self.channel_mask = mask;
        self.channels = mask.count_ones();
    }
    pub fn set_channels(&mut self, channels: u32) {
        self.channels = channels;
        self.channel_mask = 0;
    }
    fn resolve(&mut self) -> Result<()> {
        static NEXT_SESSION: AtomicI32 = AtomicI32::new(100);
        if !matches!(
            self.spatialization_behavior,
            SPATIALIZATION_BEHAVIOR_AUTO | SPATIALIZATION_BEHAVIOR_NEVER
        ) || !matches!(self.allowed_capture_policy, 1..=3)
        {
            return Err(Error::Invalid);
        }
        if self.device_id == 0 {
            self.device_id = 1;
        }
        if self.sample_rate == 0 {
            self.sample_rate = 48000;
        }
        if !(8000..=384000).contains(&self.sample_rate) {
            return Err(Error::OutOfRange);
        }
        if self.channel_mask != 0 {
            self.channels = self.channel_mask.count_ones();
        }
        if self.channels == 0 {
            self.channels = 2;
        }
        if self.channels > 8 {
            return Err(Error::OutOfRange);
        }
        if self.channel_mask == 0 {
            self.channel_mask = (1 << self.channels) - 1;
        }
        if self.session_id == 0 {
            self.session_id = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
        }
        let burst = self.frames_per_burst();
        self.capacity = if self.capacity == 0 {
            burst * 16
        } else {
            self.capacity.max(burst * 2)
        };
        if self.capacity > 1_048_576 || self.frames_per_callback > 1_048_576 {
            return Err(Error::TooLarge);
        }
        Ok(())
    }
}

type Callback = Box<dyn FnMut(&Config, &mut [u8]) -> CallbackResult + Send>;
type Endpoint = Box<dyn FnMut(&Config, &mut [u8]) -> Result<()> + Send>;
type OnError = Box<dyn FnOnce(Error) + Send>;

#[derive(Default)]
pub struct StreamBuilder {
    pub config: Config,
    callback: Option<Callback>,
    endpoint: Option<Endpoint>,
    error: Option<OnError>,
}
impl StreamBuilder {
    pub fn data_callback(
        &mut self,
        cb: impl FnMut(&Config, &mut [u8]) -> CallbackResult + Send + 'static,
    ) {
        self.callback = Some(Box::new(cb));
    }
    /// For input, fill the supplied block. For output, consume its bytes.
    /// Must return promptly since close waits for the current block.
    pub fn endpoint(
        &mut self,
        endpoint: impl FnMut(&Config, &mut [u8]) -> Result<()> + Send + 'static,
    ) {
        self.endpoint = Some(Box::new(endpoint));
    }
    pub fn error_callback(&mut self, cb: impl FnOnce(Error) + Send + 'static) {
        self.error = Some(Box::new(cb));
    }
    pub fn open(mut self) -> Result<Stream> {
        self.config.resolve()?;
        let size = self.config.capacity.min(self.config.frames_per_burst() * 4);
        let ring = VecDeque::with_capacity(self.config.capacity * self.config.frame_bytes());
        let core = Arc::new(Core {
            config: self.config,
            has_callback: self.callback.is_some(),
            changed: Condvar::new(),
            inner: Mutex::new(Inner {
                size,
                ring,
                state: State::Open,
                stats: Stats::default(),
                generation: 0,
            }),
        });
        let owner = core.clone();
        let worker = thread::Builder::new()
            .name("shiraz-audio".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    owner.run(self.callback, self.endpoint)
                }))
                .unwrap_or(Err(Error::Disconnected));
                if let Err(e) = result {
                    let mut s = owner.inner.lock().unwrap_or_else(|p| p.into_inner());
                    if s.state != State::Closed {
                        s.state = State::Disconnected;
                        owner.changed.notify_all();
                        drop(s);
                        if let Some(cb) = self.error {
                            cb(e);
                        }
                    }
                }
            })?;
        Ok(Stream {
            core,
            worker: Mutex::new(Some(worker)),
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub frames_written: u64,
    pub frames_read: u64,
    pub xruns: u64,
}
struct Inner {
    size: usize,
    ring: VecDeque<u8>,
    state: State,
    stats: Stats,
    generation: u64,
}
impl Inner {
    fn active(&self) -> Result<()> {
        match self.state {
            State::Closed => Err(Error::Closed),
            State::Disconnected => Err(Error::Disconnected),
            _ => Ok(()),
        }
    }
}
struct Core {
    config: Config,
    has_callback: bool,
    inner: Mutex<Inner>,
    changed: Condvar,
}
impl Core {
    fn run(&self, mut callback: Option<Callback>, mut endpoint: Option<Endpoint>) -> Result<()> {
        let cfg = &self.config;
        let output = cfg.direction == Direction::Output;
        let burst = if callback.is_some() && cfg.frames_per_callback > 0 {
            cfg.frames_per_callback
        } else {
            cfg.frames_per_burst()
        };
        let width = cfg.frame_bytes();
        let mut scratch = vec![0u8; burst * width];
        let period = Duration::from_secs_f64(burst as f64 / cfg.sample_rate as f64);
        loop {
            let mut s = self.inner.lock().unwrap();
            while s.state != State::Started {
                if s.state == State::Closed {
                    return Ok(());
                }
                s = self.changed.wait(s).unwrap();
            }
            let generation = s.generation;
            let tick = Instant::now();
            let n = if callback.is_some() {
                burst
            } else if output {
                burst.min(s.ring.len() / width)
            } else {
                burst.min(s.size.saturating_sub(s.ring.len() / width))
            };
            if n == 0 && s.stats.frames_written > 0 {
                s.stats.xruns += 1;
            }
            let block = &mut scratch[..n * width];
            if callback.is_none() && output {
                for (b, byte) in block.iter_mut().zip(s.ring.drain(..n * width)) {
                    *b = byte;
                }
                self.changed.notify_all();
            } else {
                block.fill(0);
            }
            drop(s);

            // Never call a user hook under the stream lock.
            if !output
                && n != 0
                && let Some(input) = endpoint.as_mut()
            {
                input(cfg, block)?;
                // A stop or close can occur during user code. The returned
                // samples belong to the old run, even after a rapid restart.
                if self.inner.lock().unwrap().generation != generation {
                    continue;
                }
            }
            let stop = callback
                .as_mut()
                .is_some_and(|cb| cb(cfg, block) == CallbackResult::Stop);
            if output
                && n != 0
                && let Some(sink) = endpoint.as_mut()
            {
                if callback.is_some() && self.inner.lock().unwrap().generation != generation {
                    continue;
                }
                sink(cfg, block)?;
            }

            let mut s = self.inner.lock().unwrap();
            if s.generation != generation {
                continue;
            }
            if callback.is_some() {
                s.stats.frames_read += n as u64;
                s.stats.frames_written += n as u64;
            } else if output {
                s.stats.frames_read += n as u64;
            } else {
                s.ring.extend(block.iter().copied());
                s.stats.frames_written += n as u64;
            }
            if stop {
                s.state = State::Stopped;
            }
            self.changed.notify_all();
            while s.generation == generation && s.state == State::Started {
                let Some(left) = period.checked_sub(tick.elapsed()) else {
                    break;
                };
                s = self.changed.wait_timeout(s, left).unwrap().0;
            }
        }
    }
}

pub struct Stream {
    core: Arc<Core>,
    worker: Mutex<Option<JoinHandle<()>>>,
}
impl Stream {
    pub fn config(&self) -> &Config {
        &self.core.config
    }
    pub fn stats(&self) -> Stats {
        self.core.inner.lock().unwrap().stats
    }
    pub fn state(&self) -> State {
        self.core.inner.lock().unwrap().state
    }
    pub fn buffer_size(&self) -> usize {
        self.core.inner.lock().unwrap().size
    }
    pub fn set_buffer_size(&self, frames: usize) -> Result<usize> {
        if frames == 0 {
            return Err(Error::Invalid);
        }
        let mut s = self.core.inner.lock().unwrap();
        s.active()?;
        s.size = frames.clamp(self.config().frames_per_burst(), self.config().capacity);
        self.core.changed.notify_all();
        Ok(s.size)
    }
    pub fn timestamp(&self) -> Result<(u64, u64)> {
        let s = self.core.inner.lock().unwrap();
        if !matches!(s.state, State::Started | State::Paused) {
            return Err(Error::InvalidState);
        }
        let pos = if self.config().direction == Direction::Output {
            s.stats.frames_read
        } else {
            s.stats.frames_written
        };
        Ok((pos, now_ns()))
    }
    fn transition(&self, state: State) -> Result<()> {
        let mut s = self.core.inner.lock().unwrap();
        if state != State::Closed {
            s.active()?;
        }
        if matches!(state, State::Paused | State::Flushed)
            && self.config().direction == Direction::Input
        {
            return Err(Error::Unsupported);
        }
        if state == State::Flushed {
            s.ring.clear();
        }
        if s.state != state {
            s.generation = s.generation.wrapping_add(1);
        }
        s.state = state;
        self.core.changed.notify_all();
        Ok(())
    }
    pub fn start(&self) -> Result<()> {
        self.transition(State::Started)
    }
    pub fn pause(&self) -> Result<()> {
        self.transition(State::Paused)
    }
    pub fn flush(&self) -> Result<()> {
        self.transition(State::Flushed)
    }
    pub fn stop(&self) -> Result<()> {
        self.transition(State::Stopped)
    }
    pub fn wait_for_state_change(&self, old: State, timeout: Duration) -> Result<State> {
        let s = self.core.inner.lock().unwrap();
        let (s, _) = self
            .core
            .changed
            .wait_timeout_while(s, timeout, |s| s.state == old)
            .unwrap();
        if s.state == old {
            return Err(Error::Timeout);
        }
        Ok(s.state)
    }
    pub fn close(&self) {
        let _ = self.transition(State::Closed);
        let worker = self.worker.lock().unwrap().take();
        if let Some(worker) = worker
            && worker.thread().id() != thread::current().id()
        {
            let _ = worker.join();
        }
    }
    pub fn write(&self, data: &[u8], timeout: Duration) -> Result<usize> {
        self.transfer(Direction::Output, data.len(), timeout, |q, start, count| {
            q.extend(&data[start..start + count])
        })
    }
    pub fn read(&self, data: &mut [u8], timeout: Duration) -> Result<usize> {
        self.transfer(Direction::Input, data.len(), timeout, |q, start, count| {
            for (dst, byte) in data[start..start + count].iter_mut().zip(q.drain(..count)) {
                *dst = byte;
            }
        })
    }
    fn transfer(
        &self,
        dir: Direction,
        bytes: usize,
        timeout: Duration,
        mut copy: impl FnMut(&mut VecDeque<u8>, usize, usize),
    ) -> Result<usize> {
        if self.core.has_callback || self.config().direction != dir {
            return Err(Error::InvalidState);
        }
        let width = self.config().frame_bytes();
        if !bytes.is_multiple_of(width) {
            return Err(Error::Invalid);
        }
        let started = Instant::now();
        let mut s = self.core.inner.lock().unwrap();
        let mut done = 0;
        while done < bytes {
            if let Err(e) = s.active() {
                return if done > 0 { Ok(done / width) } else { Err(e) };
            }
            let available = match dir {
                Direction::Output => (s.size * width).saturating_sub(s.ring.len()),
                Direction::Input => s.ring.len(),
            };
            let n = (bytes - done).min(available);
            if n != 0 {
                copy(&mut s.ring, done, n);
                if dir == Direction::Output {
                    s.stats.frames_written += (n / width) as u64;
                } else {
                    s.stats.frames_read += (n / width) as u64;
                }
                done += n;
                self.core.changed.notify_all();
            }
            if done == bytes || started.elapsed() >= timeout {
                break;
            }
            s = self
                .core
                .changed
                .wait_timeout(s, timeout.saturating_sub(started.elapsed()))
                .unwrap()
                .0;
        }
        Ok(done / width)
    }
}
impl Drop for Stream {
    fn drop(&mut self) {
        self.close();
    }
}
