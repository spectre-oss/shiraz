// SPDX-License-Identifier: GPL-3.0-only
//! A Rust event source replaces the raw fd registration API. A producer signals
//! its source, or posts work at a deadline, and the polling thread dispatches it.
//! Readiness is coalesced per source. Callbacks always run outside the mutex.
use std::{
    cell::OnceCell,
    collections::{BTreeMap, HashMap, VecDeque},
    sync::{Arc, Condvar, Mutex, Weak},
    thread::{self, ThreadId},
    time::{Duration, Instant},
};

pub const INPUT: u32 = 1;
pub const OUTPUT: u32 = 2;
pub const ERROR: u32 = 4;
pub const HANGUP: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Poll {
    Wake,
    Callback,
    Timeout,
    /// A prepared looper can only be polled by its owning thread.
    Unavailable,
    Ready {
        ident: i32,
        events: u32,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    CallbacksOnly,
    #[default]
    AllowNonCallbacks,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegistrationError {
    InvalidMask,
    CallbackRequired,
    Closed,
}
pub type Callback = Arc<dyn Fn(u32) -> bool + Send + Sync>;
struct Task {
    frame_clock: Option<Arc<Mutex<VsyncPhase>>>,
    run: Box<dyn FnOnce(Instant) + Send>,
}

struct Watch {
    ident: i32,
    mask: u32,
    pending: u32,
    callback: Option<Callback>,
}

#[derive(Default)]
struct Queue {
    closed: bool,
    next: u64,
    wake: bool,
    watches: HashMap<u64, Watch>,
    ready: VecDeque<u64>,
    tasks: BTreeMap<(Instant, u64), Task>,
}
#[derive(Default)]
struct Inner {
    owner: Option<ThreadId>,
    mode: Mode,
    state: Mutex<Queue>,
    changed: Condvar,
}

#[derive(Clone, Default)]
pub struct Looper(Arc<Inner>);

struct Prepared {
    looper: Looper,
    frames: OnceCell<Choreographer>,
}

thread_local! {
    static CURRENT: OnceCell<Prepared> = const { OnceCell::new() };
}
impl Drop for Prepared {
    fn drop(&mut self) {
        // A pending closure can own a clone of its looper or a registration.
        // Break those cycles and let their destructors run outside the lock.
        let abandoned = {
            let mut queue = self.looper.0.state.lock().unwrap();
            std::mem::replace(
                &mut *queue,
                Queue {
                    closed: true,
                    ..Queue::default()
                },
            )
        };
        drop(abandoned);
    }
}

/// Dropping the registration removes even a pending notification.
#[must_use = "dropping the source removes its registration"]
pub struct Source {
    owner: Weak<Inner>,
    id: u64,
}
impl Source {
    pub fn signal(&self, events: u32) -> bool {
        let Some(inner) = self.owner.upgrade() else {
            return false;
        };
        let mut q = inner.state.lock().unwrap();
        let Some(w) = q.watches.get_mut(&self.id) else {
            return false;
        };
        let wanted = events & (w.mask | ERROR | HANGUP);
        if wanted != 0 {
            let first = w.pending == 0;
            w.pending |= wanted;
            if first {
                q.ready.push_back(self.id);
                inner.changed.notify_one();
            }
        }
        true
    }
    pub fn clear(&self) {
        if let Some(inner) = self.owner.upgrade() {
            let mut q = inner.state.lock().unwrap();
            if let Some(w) = q.watches.get_mut(&self.id) {
                w.pending = 0;
            }
            q.ready.retain(|id| *id != self.id);
        }
    }
}
impl Drop for Source {
    fn drop(&mut self) {
        if let Some(inner) = self.owner.upgrade() {
            Looper(inner).remove(self.id);
        }
    }
}

impl Looper {
    /// A prepared looper is bound to the calling thread. Other threads may
    /// enqueue or signal events. Thread exit cancels outstanding callbacks.
    /// Use Looper::default for an explicitly unbound event loop.
    pub fn prepare() -> Self {
        Self::prepare_with_mode(Mode::AllowNonCallbacks)
    }
    /// The first preparation on a thread chooses the mode for its lifetime.
    pub fn prepare_with_mode(mode: Mode) -> Self {
        CURRENT.with(|slot| {
            slot.get_or_init(|| Prepared {
                looper: Self(Arc::new(Inner {
                    owner: Some(thread::current().id()),
                    mode,
                    ..Inner::default()
                })),
                frames: OnceCell::new(),
            })
            .looper
            .clone()
        })
    }
    pub fn for_thread() -> Option<Self> {
        CURRENT
            .try_with(|c| c.get().map(|p| p.looper.clone()))
            .ok()
            .flatten()
    }
    pub fn wake(&self) {
        self.0.state.lock().unwrap().wake = true;
        self.0.changed.notify_one();
    }
    /// Register interest in INPUT, OUTPUT, or both. ERROR and HANGUP are
    /// delivered independently and cannot be requested in the interest mask.
    pub fn register(
        &self,
        ident: i32,
        mask: u32,
        callback: Option<Callback>,
    ) -> Result<Source, RegistrationError> {
        if mask == 0 || mask & !(INPUT | OUTPUT) != 0 {
            return Err(RegistrationError::InvalidMask);
        }
        if self.0.mode == Mode::CallbacksOnly && callback.is_none() {
            return Err(RegistrationError::CallbackRequired);
        }
        let mut q = self.0.state.lock().unwrap();
        if q.closed {
            return Err(RegistrationError::Closed);
        }
        let id = q.next;
        q.next += 1;
        q.watches.insert(
            id,
            Watch {
                ident,
                mask,
                pending: 0,
                callback,
            },
        );
        Ok(Source {
            owner: Arc::downgrade(&self.0),
            id,
        })
    }
    fn remove(&self, id: u64) {
        let mut q = self.0.state.lock().unwrap();
        let watch = q.watches.remove(&id);
        q.ready.retain(|key| *key != id);
        drop(q);
        // A callback can own another Source on this looper.
        drop(watch);
    }
    pub fn post_at(&self, when: Instant, task: impl FnOnce() + Send + 'static) -> bool {
        self.schedule(
            when,
            Task {
                frame_clock: None,
                run: Box::new(move |_| task()),
            },
        )
    }
    fn schedule(&self, when: Instant, task: Task) -> bool {
        let mut q = self.0.state.lock().unwrap();
        if q.closed {
            return false;
        }
        let key = (when, q.next);
        q.next += 1;
        q.tasks.insert(key, task);
        self.0.changed.notify_one();
        true
    }
    pub fn poll_once(&self, timeout: Option<Duration>) -> Poll {
        if self.0.owner.is_some_and(|id| id != thread::current().id()) {
            return Poll::Unavailable;
        }
        let end = timeout.and_then(|t| Instant::now().checked_add(t));
        let mut q = self.0.state.lock().unwrap();
        loop {
            if std::mem::take(&mut q.wake) {
                return Poll::Wake;
            }
            let now = Instant::now();
            let next = q.tasks.first_key_value().map(|(&(t, _), _)| t);
            if next.is_some_and(|t| t <= now) {
                let ((_, id), task) = q.tasks.pop_first().unwrap();
                let Some(clock) = task.frame_clock else {
                    drop(q);
                    (task.run)(now);
                    return Poll::Callback;
                };
                // One timer firing dispatches all callbacks already due on
                // this clock, in posting order and with one actual timestamp.
                let mut batch = vec![(id, task.run)];
                for ((_, id), task) in q.tasks.extract_if(..=(now, u64::MAX), |_, task| {
                    task.frame_clock
                        .as_ref()
                        .is_some_and(|c| Arc::ptr_eq(c, &clock))
                }) {
                    batch.push((id, task.run));
                }
                drop(q);
                batch.sort_unstable_by_key(|(id, _)| *id);
                for (_, run) in batch {
                    run(now);
                }
                return Poll::Callback;
            }
            if let Some(id) = q.ready.pop_front() {
                let Some(w) = q.watches.get_mut(&id) else {
                    continue;
                };
                let events = std::mem::take(&mut w.pending);
                let Some(call) = w.callback.clone() else {
                    return Poll::Ready {
                        ident: w.ident,
                        events,
                    };
                };
                drop(q);
                if !call(events) {
                    self.remove(id);
                }
                return Poll::Callback;
            }
            if end.is_some_and(|t| now >= t) {
                return Poll::Timeout;
            }
            q = if let Some(deadline) = end.into_iter().chain(next).min() {
                self.0
                    .changed
                    .wait_timeout(q, deadline.saturating_duration_since(now))
                    .unwrap()
                    .0
            } else {
                self.0.changed.wait(q).unwrap()
            };
        }
    }
    pub fn poll_all(&self, timeout: Option<Duration>) -> Poll {
        // ALooper_pollAll applies the same timeout to each poll, including
        // a zero-timeout poll for work enqueued by a callback.
        loop {
            let result = self.poll_once(timeout);
            if result != Poll::Callback {
                return result;
            }
        }
    }
}

mod choreographer;
pub use choreographer::{Choreographer, VsyncPhase};
