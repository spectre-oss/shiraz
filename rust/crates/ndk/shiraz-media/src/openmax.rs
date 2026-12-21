// SPDX-License-Identifier: GPL-3.0-only
//! OpenMAX AL object and output mix lifecycle. The desktop engine exposes no
//! hardware player or recorder interfaces.
use crate::{Error, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interface {
    Object,
    Engine,
    OutputMix,
    Play,
    Volume,
    StreamInformation,
    AndroidBufferQueueSource,
    MetadataExtraction,
    Seek,
    PrefetchStatus,
}
pub const ENGINE_INTERFACES: [Interface; 2] = [Interface::Object, Interface::Engine];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Unrealized = 1,
    Realized = 2,
    Suspended = 3,
}

pub struct Object {
    kind: Interface,
    state: State,
    pub priority: i32,
    pub preemptable: bool,
    callback: Option<Box<dyn FnMut(State) + Send>>,
}
impl Object {
    pub fn create_engine(required: &[Interface]) -> Result<Self> {
        Self::new(Interface::Engine, required)
    }
    fn new(kind: Interface, required: &[Interface]) -> Result<Self> {
        if !required
            .iter()
            .all(|i| *i == Interface::Object || *i == kind)
        {
            return Err(Error::Unsupported);
        }
        Ok(Self {
            kind,
            state: State::Unrealized,
            priority: 0,
            preemptable: false,
            callback: None,
        })
    }
    pub fn state(&self) -> State {
        self.state
    }
    pub fn on_state(&mut self, callback: impl FnMut(State) + Send + 'static) {
        self.callback = Some(Box::new(callback));
    }
    fn transition(&mut self, state: State) {
        self.state = state;
        if let Some(callback) = &mut self.callback {
            callback(state);
        }
    }
    pub fn realize(&mut self) {
        self.transition(State::Realized);
    }
    pub fn suspend(&mut self) -> Result<()> {
        if self.state != State::Realized {
            return Err(Error::InvalidState);
        }
        self.transition(State::Suspended);
        Ok(())
    }
    pub fn resume(&mut self) -> Result<()> {
        if self.state != State::Suspended {
            return Err(Error::InvalidState);
        }
        self.realize();
        Ok(())
    }
    pub fn interface(&self, id: Interface) -> Result<&Self> {
        if id != Interface::Object && self.state != State::Realized {
            return Err(Error::InvalidState);
        }
        if id == Interface::Object || id == self.kind {
            Ok(self)
        } else {
            Err(Error::Unsupported)
        }
    }
    pub fn create_output_mix(&self, required: &[Interface]) -> Result<Self> {
        self.interface(Interface::Engine)?;
        Self::new(Interface::OutputMix, required)
    }
    pub fn create_media_player(&self) -> Result<Self> {
        self.interface(Interface::Engine)?;
        Err(Error::Unsupported)
    }
}
