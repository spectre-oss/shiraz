// SPDX-License-Identifier: GPL-3.0-only
//! Owned input events, including all 48 motion axes and historical samples.
use crate::looper::{Callback, INPUT, Looper, RegistrationError, Source};
use std::{collections::VecDeque, sync::Mutex};

pub const KEYBOARD: i32 = 0x101;
pub const DPAD: i32 = 0x201;
pub const GAMEPAD: i32 = 0x401;
pub const TOUCHSCREEN: i32 = 0x1002;
pub const MOUSE: i32 = 0x2002;
pub const MOUSE_RELATIVE: i32 = 0x20004;
pub const JOYSTICK: i32 = 0x1000010;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct EventInfo {
    pub device_id: i32,
    pub source: i32,
    pub action: i32,
    pub flags: i32,
    pub meta_state: i32,
    pub down_time: i64,
    pub event_time: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeyEvent {
    pub info: EventInfo,
    pub key_code: i32,
    pub scan_code: i32,
    pub repeat_count: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pointer {
    pub id: i32,
    pub tool_type: i32,
    axes: [f32; 48],
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputError {
    InvalidAxis,
    InvalidValue,
    TooManyPointers,
    InvalidHistory,
    DuplicateId,
    QueueFull,
}

impl Pointer {
    pub fn new(id: i32, x: f32, y: f32) -> Result<Self, InputError> {
        let mut p = Self {
            id,
            tool_type: 1,
            axes: [0.; 48],
        };
        p.set_axis(0, x)?;
        p.set_axis(1, y)?;
        p.set_axis(2, 1.0)?;
        Ok(p)
    }
    pub fn set_axis(&mut self, axis: usize, value: f32) -> Result<(), InputError> {
        if !value.is_finite() {
            return Err(InputError::InvalidValue);
        }
        *self.axes.get_mut(axis).ok_or(InputError::InvalidAxis)? = value;
        Ok(())
    }
    pub fn raw_axis(&self, axis: usize) -> f32 {
        self.axes.get(axis).copied().unwrap_or_default()
    }
    pub fn raw_x(&self) -> f32 {
        self.axes[0]
    }
    pub fn raw_y(&self) -> f32 {
        self.axes[1]
    }
    pub fn pressure(&self) -> f32 {
        self.axes[2]
    }
    pub fn size(&self) -> f32 {
        self.axes[3]
    }
    pub fn touch_major(&self) -> f32 {
        self.axes[4]
    }
    pub fn touch_minor(&self) -> f32 {
        self.axes[5]
    }
    pub fn tool_major(&self) -> f32 {
        self.axes[6]
    }
    pub fn tool_minor(&self) -> f32 {
        self.axes[7]
    }
    pub fn orientation(&self) -> f32 {
        self.axes[8]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    pub event_time: i64,
    pointers: Vec<Pointer>,
}
impl Sample {
    pub fn pointers(&self) -> &[Pointer] {
        &self.pointers
    }
}
#[derive(Clone, Debug, PartialEq)]
pub struct MotionEvent {
    pub info: EventInfo,
    pub button_state: i32,
    pub action_button: i32,
    pub edge_flags: i32,
    pub classification: i32,
    pub offset: [f32; 2],
    pub precision: [f32; 2],
    pointers: Vec<Pointer>,
    history: Vec<Sample>,
}

impl MotionEvent {
    pub fn new(info: EventInfo, pointers: Vec<Pointer>) -> Result<Self, InputError> {
        if pointers.len() > 32 {
            return Err(InputError::TooManyPointers);
        }
        if pointers
            .iter()
            .enumerate()
            .any(|(i, p)| pointers[..i].iter().any(|q| q.id == p.id))
        {
            return Err(InputError::DuplicateId);
        }
        Ok(Self {
            info,
            button_state: 0,
            action_button: 0,
            edge_flags: 0,
            classification: 0,
            offset: [0.; 2],
            precision: [1.; 2],
            pointers,
            history: Vec::new(),
        })
    }
    pub fn pointers(&self) -> &[Pointer] {
        &self.pointers
    }
    pub fn history(&self) -> &[Sample] {
        &self.history
    }
    pub fn add_history(
        &mut self,
        event_time: i64,
        pointers: Vec<Pointer>,
    ) -> Result<(), InputError> {
        if event_time > self.info.event_time
            || self
                .history
                .last()
                .is_some_and(|s| s.event_time > event_time)
            || pointers
                .iter()
                .map(|p| p.id)
                .ne(self.pointers.iter().map(|p| p.id))
        {
            return Err(InputError::InvalidHistory);
        }
        self.history.push(Sample {
            event_time,
            pointers,
        });
        Ok(())
    }
    pub fn axis(&self, pointer: usize, axis: usize) -> Option<f32> {
        self.value(self.pointers.get(pointer)?, axis)
    }
    pub fn historical_axis(&self, sample: usize, pointer: usize, axis: usize) -> Option<f32> {
        self.value(self.history.get(sample)?.pointers.get(pointer)?, axis)
    }
    fn value(&self, p: &Pointer, axis: usize) -> Option<f32> {
        Some(*p.axes.get(axis)? + self.offset.get(axis).copied().unwrap_or_default())
    }
}
#[derive(Clone, Debug, PartialEq)]
pub enum InputEvent {
    Key(KeyEvent),
    Motion(MotionEvent),
}
impl InputEvent {
    pub fn info(&self) -> &EventInfo {
        match self {
            Self::Key(k) => &k.info,
            Self::Motion(m) => &m.info,
        }
    }
    pub fn event_type(&self) -> i32 {
        match self {
            Self::Key(_) => 1,
            Self::Motion(_) => 2,
        }
    }
}

#[derive(Default)]
struct State {
    pending: VecDeque<InputEvent>,
    source: Option<Source>,
    last_handled: Option<bool>,
}
#[derive(Default)]
pub struct InputQueue(Mutex<State>);
impl InputQueue {
    pub fn attach(
        &self,
        looper: &Looper,
        ident: i32,
        callback: Option<Callback>,
    ) -> Result<(), RegistrationError> {
        let source = looper.register(ident, INPUT, callback)?;
        let mut q = self.0.lock().unwrap();
        if !q.pending.is_empty() {
            source.signal(INPUT);
        }
        let old = q.source.replace(source);
        drop(q);
        drop(old);
        Ok(())
    }
    pub fn detach(&self) {
        let source = self.0.lock().unwrap().source.take();
        drop(source);
    }
    pub fn push(&self, event: InputEvent) -> Result<(), InputError> {
        let mut q = self.0.lock().unwrap();
        if q.pending.len() >= 4096 {
            return Err(InputError::QueueFull);
        }
        q.pending.push_back(event);
        if let Some(s) = &q.source {
            s.signal(INPUT);
        }
        Ok(())
    }
    pub fn has_events(&self) -> bool {
        !self.0.lock().unwrap().pending.is_empty()
    }
    pub fn get_event(&self) -> Option<InputEvent> {
        let mut q = self.0.lock().unwrap();
        let e = q.pending.pop_front()?;
        if let Some(s) = &q.source {
            if q.pending.is_empty() {
                s.clear();
            } else {
                s.signal(INPUT);
            }
        }
        Some(e)
    }
    /// There is no intervening IME process for local events.
    pub fn pre_dispatch(&self, _event: &InputEvent) -> bool {
        false
    }
    pub fn finish(&self, _event: InputEvent, handled: bool) {
        self.0.lock().unwrap().last_handled = Some(handled);
    }
    pub fn last_handled(&self) -> Option<bool> {
        self.0.lock().unwrap().last_handled
    }
}
