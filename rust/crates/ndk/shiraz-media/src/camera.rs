// SPDX-License-Identifier: GPL-3.0-only
//! Camera2-style metadata, targets and capture sessions. The default manager
//! has no cameras. A Rust host can register a frame source explicitly.
use crate::{Error, Result};
use shiraz_window::NativeWindow;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rational {
    pub numerator: i32,
    pub denominator: i32,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Byte(Vec<u8>),
    I32(Vec<i32>),
    Float(Vec<f32>),
    I64(Vec<i64>),
    Double(Vec<f64>),
    Rational(Vec<Rational>),
}
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Metadata {
    entries: BTreeMap<u32, Entry>,
    pub physical_ids: Vec<String>,
}
/// Android 12L camera metadata tags (section and index).
pub const INFO_DEVICE_STATE_ORIENTATIONS: u32 = (21 << 16) | 3;
pub const SENSOR_ORIENTATION: u32 = (14 << 16) | 14;
pub const DEVICE_STATE_NORMAL: i64 = 0;
pub const DEVICE_STATE_FOLDED: i64 = 1 << 2;

impl Metadata {
    /// Resolve the sensor angle for a physical device state. Fixed cameras use
    /// SENSOR_ORIENTATION only when there is no state-dependent map.
    pub fn sensor_orientation(&self, state: i64) -> Result<i32> {
        if let Some(pairs) = self.orientation_pairs()? {
            return pairs
                .iter()
                .rev()
                .find(|pair| pair[0] == state)
                .map(|pair| pair[1] as i32)
                .ok_or(Error::NotFound);
        }
        match self.get(SENSOR_ORIENTATION)? {
            Entry::I32(v) if matches!(v.as_slice(), [0 | 90 | 180 | 270]) => Ok(v[0]),
            _ => Err(Error::Malformed),
        }
    }

    fn orientation_pairs(&self) -> Result<Option<&[[i64; 2]]>> {
        match self.entries.get(&INFO_DEVICE_STATE_ORIENTATIONS) {
            None => Ok(None),
            Some(Entry::I64(values)) => {
                let (pairs, remainder) = values.as_chunks::<2>();
                if !remainder.is_empty()
                    || pairs.is_empty()
                    || pairs
                        .iter()
                        .any(|pair| !matches!(pair[1], 0 | 90 | 180 | 270))
                {
                    return Err(Error::Malformed);
                }
                Ok(Some(pairs))
            }
            _ => Err(Error::Malformed),
        }
    }

    pub fn set(&mut self, tag: u32, value: Entry) {
        self.entries.insert(tag, value);
    }
    pub fn get(&self, tag: u32) -> Result<&Entry> {
        self.entries.get(&tag).ok_or(Error::NotFound)
    }
    pub fn tags(&self) -> impl ExactSizeIterator<Item = u32> + '_ {
        self.entries.keys().copied()
    }
    pub fn is_logical_multi_camera(&self) -> bool {
        self.physical_ids.len() > 1
    }
}

#[derive(Clone, Default)]
pub struct Targets(Vec<NativeWindow>);
impl Targets {
    pub fn contains(&self, window: &NativeWindow) -> bool {
        self.0.iter().any(|w| w.same_window(window))
    }
    pub fn add(&mut self, window: &NativeWindow) {
        if !self.contains(window) {
            self.0.push(window.clone());
        }
    }
    pub fn remove(&mut self, window: &NativeWindow) {
        self.0.retain(|w| !w.same_window(window));
    }
    pub fn windows(&self) -> &[NativeWindow] {
        &self.0
    }
}

#[derive(Clone, Default)]
pub struct CaptureRequest {
    pub metadata: Metadata,
    pub targets: Targets,
    pub template: i32,
}
pub struct CaptureFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}
pub type Source = Arc<dyn Fn(&CaptureRequest) -> Result<CaptureFrame> + Send + Sync>;
pub type Availability = Arc<dyn Fn(&str, bool) + Send + Sync>;
struct Camera {
    id: String,
    metadata: Metadata,
    source: Source,
    connected: AtomicBool,
}

#[derive(Default)]
pub struct Manager {
    cameras: BTreeMap<String, Arc<Camera>>,
    listeners: Vec<Availability>,
}
impl Manager {
    pub fn ids(&self) -> impl ExactSizeIterator<Item = &str> {
        self.cameras.keys().map(String::as_str)
    }
    pub fn register(&mut self, callback: Availability) -> Result<()> {
        if self.listeners.iter().any(|l| Arc::ptr_eq(l, &callback)) {
            return Err(Error::Invalid);
        }
        for id in self.ids() {
            callback(id, true);
        }
        self.listeners.push(callback);
        Ok(())
    }
    pub fn unregister(&mut self, callback: &Availability) -> Result<()> {
        let i = self
            .listeners
            .iter()
            .position(|l| Arc::ptr_eq(l, callback))
            .ok_or(Error::NotFound)?;
        self.listeners.remove(i);
        Ok(())
    }
    pub fn connect(&mut self, id: &str, metadata: Metadata, source: Source) -> Result<()> {
        if id.is_empty() || self.cameras.contains_key(id) {
            return Err(Error::Invalid);
        }
        // Reject malformed characteristics before publishing availability.
        metadata.orientation_pairs()?;
        self.cameras.insert(
            id.into(),
            Arc::new(Camera {
                id: id.into(),
                metadata,
                source,
                connected: AtomicBool::new(true),
            }),
        );
        for listener in &self.listeners {
            listener(id, true);
        }
        Ok(())
    }
    pub fn disconnect(&mut self, id: &str) -> Result<()> {
        let camera = self.cameras.remove(id).ok_or(Error::Disconnected)?;
        camera.connected.store(false, Ordering::Release);
        for listener in &self.listeners {
            listener(id, false);
        }
        Ok(())
    }
    pub fn characteristics(&self, id: &str) -> Result<&Metadata> {
        Ok(&self.cameras.get(id).ok_or(Error::Disconnected)?.metadata)
    }
    pub fn open(&self, id: &str) -> Result<Device> {
        let camera = self.cameras.get(id).ok_or(Error::Disconnected)?.clone();
        Ok(Device {
            camera,
            closed: Arc::default(),
        })
    }
}

#[derive(Clone)]
pub struct Device {
    camera: Arc<Camera>,
    closed: Arc<AtomicBool>,
}
impl Device {
    pub fn id(&self) -> &str {
        &self.camera.id
    }
    fn check(&self) -> Result<()> {
        if self.closed.load(Ordering::Acquire) {
            return Err(Error::Closed);
        }
        if !self.camera.connected.load(Ordering::Acquire) {
            return Err(Error::Disconnected);
        }
        Ok(())
    }
    pub fn close(&self) {
        self.closed.store(true, Ordering::Release);
    }
    pub fn request(&self, template: i32) -> Result<CaptureRequest> {
        self.check()?;
        Ok(CaptureRequest {
            template,
            ..Default::default()
        })
    }
    pub fn supports(&self, outputs: &Targets) -> bool {
        self.check().is_ok()
            && outputs.0.first().is_some_and(|first| {
                outputs
                    .0
                    .iter()
                    .all(|w| w.dimensions() == first.dimensions())
            })
    }
    pub fn session(&self, outputs: Targets, parameters: Option<Metadata>) -> Result<Session> {
        self.check()?;
        if !self.supports(&outputs) {
            return Err(Error::Unsupported);
        }
        Ok(Session {
            device: self.clone(),
            outputs,
            parameters: parameters.unwrap_or_default(),
            repeating: None,
            closed: false,
            next_id: 1,
        })
    }
}

pub struct Session {
    device: Device,
    outputs: Targets,
    parameters: Metadata,
    repeating: Option<(u64, CaptureRequest)>,
    closed: bool,
    next_id: u64,
}
impl Session {
    pub fn close(&mut self) {
        self.repeating = None;
        self.closed = true;
    }
    pub fn device(&self) -> Result<&Device> {
        if self.closed {
            return Err(Error::Closed);
        }
        self.device.check()?;
        Ok(&self.device)
    }
    fn validate(&self, request: &CaptureRequest) -> Result<()> {
        self.device()?;
        if request.targets.0.is_empty()
            || !request.targets.0.iter().all(|w| self.outputs.contains(w))
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
    fn dispatch(&self, request: &CaptureRequest) -> Result<()> {
        self.validate(request)?;
        let mut effective = request.clone();
        let mut params = self.parameters.entries.clone();
        params.append(&mut effective.metadata.entries);
        effective.metadata.entries = params;
        let frame = (self.device.camera.source)(&effective)?;
        self.device()?;
        NativeWindow::post_rgba_to_all(
            request.targets.windows(),
            frame.width,
            frame.height,
            &frame.rgba,
        )
        .map_err(|e| match e {
            shiraz_window::Error::Closed => Error::Closed,
            shiraz_window::Error::Busy => Error::WouldBlock,
            _ => Error::Invalid,
        })
    }
    fn sequence(&mut self) -> Result<u64> {
        let id = self.next_id;
        self.next_id = id.checked_add(1).ok_or(Error::OutOfRange)?;
        Ok(id)
    }
    pub fn capture(&mut self, requests: &[CaptureRequest]) -> Result<u64> {
        if requests.is_empty() {
            return Err(Error::Invalid);
        }
        for request in requests {
            self.validate(request)?;
        }
        let id = self.sequence()?;
        for request in requests {
            self.dispatch(request)?;
        }
        Ok(id)
    }
    pub fn set_repeating(&mut self, request: CaptureRequest) -> Result<u64> {
        self.validate(&request)?;
        let id = self.sequence()?;
        self.repeating = Some((id, request));
        Ok(id)
    }
    /// Run one repeating capture on a host-provided frame tick.
    pub fn tick(&self) -> Result<u64> {
        self.device()?;
        let (id, request) = self.repeating.as_ref().ok_or(Error::InvalidState)?;
        self.dispatch(request)?;
        Ok(*id)
    }
    pub fn stop_repeating(&mut self) -> Result<()> {
        self.device()?;
        self.repeating = None;
        Ok(())
    }
    pub fn abort_captures(&mut self) -> Result<()> {
        self.stop_repeating()
    }
}
