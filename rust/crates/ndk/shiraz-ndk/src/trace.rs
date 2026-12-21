// SPDX-License-Identifier: GPL-3.0-only
//! Disabled by default, as in the native fallback. A Rust host can opt into a
//! bounded local trace. Synchronous sections are scoped to their thread.
use std::{
    collections::VecDeque,
    marker::PhantomData,
    rc::Rc,
    sync::{Arc, Mutex},
    thread::{self, ThreadId},
    time::Instant,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Begin,
    End,
    AsyncBegin(i32),
    AsyncEnd(i32),
    Counter(i64),
}
#[derive(Clone, Debug)]
pub struct Event {
    pub at: Instant,
    pub thread: ThreadId,
    pub label: Arc<str>,
    pub kind: Kind,
}
struct Log {
    limit: usize,
    events: Mutex<VecDeque<Event>>,
}
#[derive(Default, Clone)]
pub struct Trace(Option<Arc<Log>>);
impl Trace {
    pub fn recording(capacity: usize) -> Self {
        if capacity == 0 {
            return Self::default();
        }
        Self(Some(Arc::new(Log {
            limit: capacity,
            events: Mutex::default(),
        })))
    }
    pub fn enabled(&self) -> bool {
        self.0.is_some()
    }
    fn record(&self, label: Arc<str>, kind: Kind) {
        if let Some(log) = &self.0 {
            let mut queue = log.events.lock().unwrap();
            if queue.len() == log.limit {
                queue.pop_front();
            }
            queue.push_back(Event {
                at: Instant::now(),
                thread: thread::current().id(),
                label,
                kind,
            });
        }
    }
    pub fn drain(&self) -> Vec<Event> {
        self.0
            .as_ref()
            .map(|log| log.events.lock().unwrap().drain(..).collect())
            .unwrap_or_default()
    }
    pub fn section(&self, label: &str) -> Section {
        let name = self.0.as_ref().map(|_| Arc::<str>::from(label));
        if let Some(n) = &name {
            self.record(n.clone(), Kind::Begin);
        }
        Section {
            trace: self.clone(),
            name,
            thread_bound: PhantomData,
        }
    }
    pub fn begin_async(&self, label: &str, cookie: i32) {
        if self.enabled() {
            self.record(label.into(), Kind::AsyncBegin(cookie))
        }
    }
    pub fn end_async(&self, label: &str, cookie: i32) {
        if self.enabled() {
            self.record(label.into(), Kind::AsyncEnd(cookie))
        }
    }
    pub fn counter(&self, label: &str, value: i64) {
        if self.enabled() {
            self.record(label.into(), Kind::Counter(value))
        }
    }
}
#[must_use = "a trace section ends when its guard is dropped"]
pub struct Section {
    trace: Trace,
    name: Option<Arc<str>>,
    thread_bound: PhantomData<Rc<()>>,
}
impl Drop for Section {
    fn drop(&mut self) {
        if let Some(name) = self.name.take() {
            self.trace.record(name, Kind::End)
        }
    }
}
