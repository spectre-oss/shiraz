// SPDX-License-Identifier: GPL-3.0-only
//! Atomic surface updates. All values and parent chains are validated before
//! publication. Completion hooks run without the commit lock held.
use crate::{
    Error, Frame, NativeWindow, Rect, Result, buffer::HardwareBuffer, fence::Fence, timestamp_ns,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

static COMMIT: Mutex<()> = Mutex::new(());
static NEXT: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameRate {
    pub hz: f32,
    pub compatibility: i8,
    pub strategy: i8,
}

#[derive(Clone)]
pub struct SurfaceState {
    pub parent: Option<SurfaceControl>,
    pub parent_window: Option<NativeWindow>,
    pub visible: bool,
    pub z_order: i32,
    pub buffer: Option<HardwareBuffer>,
    pub source: Rect,
    pub destination: Rect,
    pub crop: Rect,
    pub position: [i32; 2],
    pub scale: [f32; 2],
    pub transform: i32,
    pub transparency: i8,
    pub damage: Vec<Rect>,
    pub alpha: f64,
    pub data_space: i32,
    pub color: [f32; 4],
    pub frame_rate: FrameRate,
    pub back_pressure: bool,
    pub acquired_at: Option<u64>,
}
impl Default for SurfaceState {
    fn default() -> Self {
        Self {
            parent: None,
            parent_window: None,
            visible: true,
            z_order: 0,
            buffer: None,
            source: Rect::default(),
            destination: Rect::default(),
            crop: Rect::default(),
            position: [0; 2],
            scale: [1.; 2],
            transform: 0,
            transparency: 0,
            damage: Vec::new(),
            alpha: 1.,
            data_space: 0,
            color: [0.; 4],
            frame_rate: FrameRate::default(),
            back_pressure: false,
            acquired_at: None,
        }
    }
}
struct Node {
    id: u64,
    name: String,
    state: Mutex<SurfaceState>,
}
#[derive(Clone)]
pub struct SurfaceControl(Arc<Node>);

impl SurfaceControl {
    fn create(name: String, state: SurfaceState) -> Self {
        Self(Arc::new(Node {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            name,
            state: Mutex::new(state),
        }))
    }
    pub fn new(parent: Option<&Self>, name: impl Into<String>) -> Self {
        Self::create(
            name.into(),
            SurfaceState {
                parent: parent.cloned(),
                ..Default::default()
            },
        )
    }
    pub fn from_window(window: &NativeWindow, name: impl Into<String>) -> Self {
        Self::create(
            name.into(),
            SurfaceState {
                parent_window: Some(window.clone()),
                ..Default::default()
            },
        )
    }
    pub fn id(&self) -> u64 {
        self.0.id
    }
    pub fn name(&self) -> &str {
        &self.0.name
    }
    pub fn state(&self) -> SurfaceState {
        let _commit = COMMIT.lock().unwrap();
        self.0.state.lock().unwrap().clone()
    }

    /// Read a group of controls at one transaction boundary. The compositor
    /// can then render the snapshot without holding the commit lock.
    pub fn snapshot(controls: &[Self]) -> Vec<SurfaceState> {
        let _commit = COMMIT.lock().unwrap();
        controls
            .iter()
            .map(|c| c.0.state.lock().unwrap().clone())
            .collect()
    }
}

/// Each Some value replaces just that property. None keeps the original value.
#[derive(Clone, Default)]
pub struct Update {
    pub visible: Option<bool>,
    pub z_order: Option<i32>,
    pub geometry: Option<(Rect, Rect)>,
    pub crop: Option<Rect>,
    pub position: Option<[i32; 2]>,
    pub scale: Option<[f32; 2]>,
    pub transform: Option<i32>,
    pub transparency: Option<i8>,
    pub damage: Option<Vec<Rect>>,
    pub alpha: Option<f64>,
    pub data_space: Option<i32>,
    pub color: Option<[f32; 4]>,
    pub frame_rate: Option<FrameRate>,
    pub back_pressure: Option<bool>,
    buffer: Option<(Option<HardwareBuffer>, Fence)>,
    parent: Option<Option<SurfaceControl>>,
}
impl Update {
    pub fn set_buffer(&mut self, buffer: Option<HardwareBuffer>, fence: Fence) {
        self.buffer = Some((buffer, fence));
    }
    pub fn reparent(&mut self, parent: Option<&SurfaceControl>) {
        self.parent = Some(parent.cloned());
    }
    pub fn set_frame_rate(&mut self, hz: f32, compatibility: i8, strategy: i8) {
        self.frame_rate = Some(FrameRate {
            hz,
            compatibility,
            strategy,
        });
    }
    pub fn clear_frame_rate(&mut self) {
        self.frame_rate = Some(FrameRate::default());
    }
    fn stage(&self, mut next: SurfaceState, time: u64) -> Result<SurfaceState> {
        macro_rules! copy_fields {
            ($($f:ident),*)=>{$(if let Some(value)=&self.$f{next.$f=value.clone();})*}
        }
        copy_fields!(
            visible,
            z_order,
            crop,
            position,
            scale,
            transform,
            transparency,
            damage,
            alpha,
            data_space,
            color,
            frame_rate,
            back_pressure,
            parent
        );
        if self.parent.is_some() {
            next.parent_window = None;
        }
        if let Some((src, dst)) = self.geometry {
            next.source = src;
            next.destination = dst;
        }
        if let Some((buffer, fence)) = &self.buffer {
            if !fence.signaled() {
                return Err(Error::Busy);
            }
            next.acquired_at = Some(time);
            next.buffer = buffer.clone();
        }
        if !(0.0..=1.0).contains(&next.alpha)
            || next.scale.iter().any(|v| !v.is_finite() || *v < 0.)
            || next.color.iter().any(|v| !v.is_finite())
            || !next.frame_rate.hz.is_finite()
            || next.frame_rate.hz < 0.
        {
            return Err(Error::Invalid);
        }
        Ok(next)
    }
}
pub struct Stats {
    pub latch_time: u64,
    pub desired_present_time: Option<u64>,
    controls: Vec<SurfaceControl>,
    acquire_times: BTreeMap<u64, u64>,
}
impl Stats {
    pub fn controls(&self) -> &[SurfaceControl] {
        &self.controls
    }
    pub fn acquire_time(&self, surface: &SurfaceControl) -> Option<u64> {
        self.acquire_times.get(&surface.id()).copied()
    }
    /// Synchronous CPU commits have no deferred release work.
    pub fn previous_release_fence(&self, surface: &SurfaceControl) -> Option<Fence> {
        self.controls
            .iter()
            .any(|c| c.id() == surface.id())
            .then(Fence::default)
    }
}

type Hook = Box<dyn FnOnce(&Stats) + Send>;
#[derive(Default)]
pub struct Transaction {
    updates: BTreeMap<u64, (SurfaceControl, Update)>,
    pub desired_present_time: Option<u64>,
    commit: Option<Hook>,
    complete: Option<Hook>,
}
impl Transaction {
    pub fn edit(&mut self, surface: &SurfaceControl) -> &mut Update {
        &mut self
            .updates
            .entry(surface.id())
            .or_insert_with(|| (surface.clone(), Update::default()))
            .1
    }
    pub fn on_commit(&mut self, hook: impl FnOnce(&Stats) + Send + 'static) {
        self.commit = Some(Box::new(hook));
    }
    pub fn on_complete(&mut self, hook: impl FnOnce(&Stats) + Send + 'static) {
        self.complete = Some(Box::new(hook));
    }
    pub fn apply(&mut self) -> Result<Stats> {
        let guard = COMMIT.lock().unwrap();
        let latch_time = timestamp_ns();
        let mut staged = BTreeMap::new();
        for (id, (control, update)) in &self.updates {
            let state = control.0.state.lock().unwrap().clone();
            staged.insert(*id, update.stage(state, latch_time)?);
        }
        // Validate the final parent graph, including simultaneous reparenting.
        let mut checked = BTreeSet::new();
        for (id, state) in &staged {
            if checked.contains(id) {
                continue;
            }
            let mut path = BTreeSet::from([*id]);
            let mut current = state.parent.clone();
            while let Some(c) = current {
                if checked.contains(&c.id()) {
                    break;
                }
                if !path.insert(c.id()) {
                    return Err(Error::Invalid);
                }
                current = match staged.get(&c.id()) {
                    Some(p) => p.parent.clone(),
                    None => c.0.state.lock().unwrap().parent.clone(),
                };
            }
            checked.extend(path);
        }
        let mut stats = Stats {
            latch_time,
            desired_present_time: self.desired_present_time.take(),
            controls: Vec::new(),
            acquire_times: BTreeMap::new(),
        };
        for (id, state) in staged {
            let control = &self.updates[&id].0;
            if let Some(at) = state.acquired_at {
                stats.acquire_times.insert(id, at);
            }
            *control.0.state.lock().unwrap() = state;
            stats.controls.push(control.clone());
        }
        self.updates.clear();
        drop(guard);
        let complete = self.complete.take();
        if let Some(commit) = self.commit.take() {
            commit(&stats);
        }
        if let Some(complete) = complete {
            complete(&stats);
        }
        Ok(stats)
    }
}

/// A software texture consumer. Attach a local name and fetch the latest
/// RGBA snapshot or upload it with [crate::gles::Gl::bind_surface_texture].
pub struct SurfaceTexture {
    window: NativeWindow,
    texture: Option<u32>,
    timestamp: u64,
}
impl SurfaceTexture {
    pub fn new(window: NativeWindow) -> Self {
        Self {
            window,
            texture: None,
            timestamp: 0,
        }
    }
    pub fn window(&self) -> NativeWindow {
        self.window.clone()
    }
    pub fn attach(&mut self, id: u32) -> Result<()> {
        if self.texture.is_some() {
            return Err(Error::Busy);
        }
        if id == 0 {
            return Err(Error::Invalid);
        }
        self.texture = Some(id);
        Ok(())
    }
    pub fn attached_name(&self) -> Option<u32> {
        self.texture
    }
    pub fn detach(&mut self) {
        self.texture = None;
    }
    pub fn update_tex_image(&mut self) -> Result<Frame> {
        self.update_with(Ok)
    }
    pub(crate) fn update_with<T>(
        &mut self,
        use_frame: impl FnOnce(Frame) -> Result<T>,
    ) -> Result<T> {
        if self.texture.is_none() {
            return Err(Error::Unsupported);
        }
        let frame = self.window.snapshot();
        let timestamp = frame.timestamp();
        let result = use_frame(frame)?;
        self.timestamp = if timestamp == 0 {
            timestamp_ns()
        } else {
            timestamp
        };
        Ok(result)
    }
    pub fn timestamp(&self) -> u64 {
        self.timestamp
    }
    pub fn transform_matrix(&self) -> [f32; 16] {
        [
            1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
        ]
    }
}
