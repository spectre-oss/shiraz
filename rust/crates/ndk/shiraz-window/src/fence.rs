// SPDX-License-Identifier: GPL-3.0-only
//! A clonable software fence. A merged fence waits for every contributing
//! point with one timeout budget and cannot signal its parents.
use crate::{Error, Result};
use std::{
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};
#[derive(Debug, Default)]
struct Point {
    ready: Mutex<Option<Instant>>,
    changed: Condvar,
}

#[derive(Clone, Debug)]
pub struct Signal(Arc<Point>);
impl Signal {
    pub fn signal(&self) {
        self.0
            .ready
            .lock()
            .unwrap()
            .get_or_insert_with(Instant::now);
        self.0.changed.notify_all();
    }
}

#[derive(Clone, Debug, Default)]
pub struct Fence(Vec<Arc<Point>>);

/// Signal times for each distinct contributing point, in merge order.
/// A pending point has no timestamp.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FenceInfo {
    pub signal_times: Vec<Option<Instant>>,
}
impl FenceInfo {
    pub fn signaled(&self) -> bool {
        self.signal_times.iter().all(Option::is_some)
    }
}
impl Fence {
    pub fn pending() -> (Self, Signal) {
        let p = Arc::new(Point::default());
        (Self(vec![p.clone()]), Signal(p))
    }
    pub fn merge(&self, other: &Self) -> Self {
        let mut points = self.0.clone();
        for p in &other.0 {
            if !points.iter().any(|q| Arc::ptr_eq(p, q)) {
                points.push(p.clone());
            }
        }
        Self(points)
    }
    pub fn signaled(&self) -> bool {
        self.0.iter().all(|p| p.ready.lock().unwrap().is_some())
    }
    pub fn info(&self) -> FenceInfo {
        FenceInfo {
            signal_times: self.0.iter().map(|p| *p.ready.lock().unwrap()).collect(),
        }
    }
    pub fn points(&self) -> usize {
        self.0.len()
    }
    pub fn wait(&self, timeout: Option<Duration>) -> Result<()> {
        let now = Instant::now();
        for p in &self.0 {
            let mut ready = p.ready.lock().unwrap();
            while ready.is_none() {
                if let Some(budget) = timeout {
                    let left = budget.checked_sub(now.elapsed()).ok_or(Error::Timeout)?;
                    let (guard, status) = p.changed.wait_timeout(ready, left).unwrap();
                    if status.timed_out() && guard.is_none() {
                        return Err(Error::Timeout);
                    }
                    ready = guard;
                } else {
                    ready = p.changed.wait(ready).unwrap();
                }
            }
        }
        Ok(())
    }
}
