// SPDX-License-Identifier: GPL-3.0-only
//! Sensor discovery and rate-limited event queues. The system manager has
//! no connected hardware. A Rust host can supply a catalog and publish readings.
use crate::looper::{Callback, INPUT, Looper, Source};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

#[derive(Clone, Debug, PartialEq)]
pub struct Sensor {
    pub id: i32,
    pub name: String,
    pub vendor: String,
    pub kind: i32,
    pub wake_up: bool,
    pub resolution: f32,
    pub min_delay: Duration,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub sensor_id: i32,
    pub timestamp_ns: u64,
    pub values: Vec<f32>,
    pub accuracy: i8,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Unavailable,
    NotEnabled,
}

#[derive(Clone, Default)]
pub struct Manager {
    sensors: Arc<[Sensor]>,
    queues: Arc<Mutex<Vec<Weak<Consumer>>>>,
}
impl Manager {
    pub fn system(_package: Option<&str>) -> Self {
        Self::default()
    }
    pub fn with_sensors(sensors: Vec<Sensor>) -> Result<Self, Error> {
        let mut ids = HashSet::new();
        if sensors.iter().any(|s| {
            !ids.insert(s.id)
                || s.kind <= 0
                || s.name.is_empty()
                || !s.resolution.is_finite()
                || s.resolution < 0.
        }) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            sensors: sensors.into(),
            ..Self::default()
        })
    }
    pub fn sensors(&self) -> &[Sensor] {
        &self.sensors
    }
    pub fn default_sensor(&self, kind: i32, wake_up: Option<bool>) -> Option<&Sensor> {
        self.sensors
            .iter()
            .find(|s| s.kind == kind && wake_up.is_none_or(|v| s.wake_up == v))
    }
    pub fn create_queue(
        &self,
        looper: &Looper,
        ident: i32,
        callback: Option<Callback>,
    ) -> Result<EventQueue, Error> {
        if ident < 0 && callback.is_none() {
            return Err(Error::Invalid);
        }
        let state = Arc::new(Consumer {
            _looper: looper.clone(),
            source: looper
                .register(ident, INPUT, callback)
                .map_err(|_| Error::Unavailable)?,
            queue: Mutex::default(),
        });
        let mut queues = self.queues.lock().unwrap();
        queues.retain(|q| q.strong_count() != 0);
        queues.push(Arc::downgrade(&state));
        Ok(EventQueue {
            sensors: self.sensors.clone(),
            state,
        })
    }
    /// Returns how many subscribers accepted the sample, after rate limiting.
    pub fn publish(&self, event: Event) -> Result<usize, Error> {
        if !self.sensors.iter().any(|s| s.id == event.sensor_id) {
            return Err(Error::Unavailable);
        }
        if !(1..=16).contains(&event.values.len()) || event.values.iter().any(|v| !v.is_finite()) {
            return Err(Error::Invalid);
        }
        let subscribers: Vec<_> = self
            .queues
            .lock()
            .unwrap()
            .iter()
            .filter_map(Weak::upgrade)
            .collect();
        Ok(subscribers.iter().filter(|q| q.push(&event)).count())
    }
}

struct Rate {
    period: Duration,
    last: Option<u64>,
}
#[derive(Default)]
struct Queue {
    enabled: HashMap<i32, Rate>,
    events: VecDeque<Event>,
    dropped: u64,
}
struct Consumer {
    _looper: Looper,
    source: Source,
    queue: Mutex<Queue>,
}
impl Consumer {
    fn push(&self, event: &Event) -> bool {
        let mut q = self.queue.lock().unwrap();
        let Some(rate) = q.enabled.get_mut(&event.sensor_id) else {
            return false;
        };
        if let Some(last) = rate.last
            && (event.timestamp_ns < last
                || Duration::from_nanos(event.timestamp_ns - last) < rate.period)
        {
            return false;
        }
        rate.last = Some(event.timestamp_ns);
        if q.events.len() == 1024 {
            q.events.pop_front();
            q.dropped += 1;
        }
        q.events.push_back(event.clone());
        self.source.signal(INPUT);
        true
    }
}
pub struct EventQueue {
    sensors: Arc<[Sensor]>,
    state: Arc<Consumer>,
}
impl EventQueue {
    fn sensor(&self, id: i32) -> Result<&Sensor, Error> {
        self.sensors
            .iter()
            .find(|s| s.id == id)
            .ok_or(Error::Unavailable)
    }
    pub fn enable(&self, id: i32) -> Result<(), Error> {
        let sensor = self.sensor(id)?;
        self.state
            .queue
            .lock()
            .unwrap()
            .enabled
            .entry(id)
            .or_insert(Rate {
                period: sensor.min_delay,
                last: None,
            });
        Ok(())
    }
    pub fn set_rate(&self, id: i32, period: Duration) -> Result<(), Error> {
        let sensor = self.sensor(id)?;
        let mut q = self.state.queue.lock().unwrap();
        let rate = q.enabled.get_mut(&id).ok_or(Error::NotEnabled)?;
        rate.period = period.max(sensor.min_delay);
        Ok(())
    }
    pub fn disable(&self, id: i32) -> Result<(), Error> {
        self.sensor(id)?;
        let mut q = self.state.queue.lock().unwrap();
        q.enabled.remove(&id).ok_or(Error::NotEnabled)?;
        q.events.retain(|e| e.sensor_id != id);
        if q.events.is_empty() {
            self.state.source.clear();
        }
        Ok(())
    }
    pub fn has_events(&self) -> bool {
        !self.state.queue.lock().unwrap().events.is_empty()
    }
    pub fn events(&self, limit: usize) -> Vec<Event> {
        let mut q = self.state.queue.lock().unwrap();
        let count = q.events.len().min(limit);
        let batch = q.events.drain(..count).collect();
        if q.events.is_empty() {
            self.state.source.clear();
        } else {
            self.state.source.signal(INPUT);
        }
        batch
    }
    pub fn dropped(&self) -> u64 {
        self.state.queue.lock().unwrap().dropped
    }
}
