// SPDX-License-Identifier: GPL-3.0-only
//! A local service lives exactly as long as its last strong reference. Link
//! callbacks run after releasing the link lock, so they may safely re-enter.
use crate::{BAD_TYPE, NAME_NOT_FOUND, Parcel, Result};
use std::io::Write;
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, AtomicU32, Ordering},
};

pub struct Process {
    started: AtomicBool,
    max_threads: AtomicU32,
}

impl Default for Process {
    fn default() -> Self {
        Self::new()
    }
}

impl Process {
    pub fn new() -> Self {
        Self {
            started: AtomicBool::new(false),
            max_threads: AtomicU32::new(15),
        }
    }
    pub fn set_max_threads(&self, count: u32) {
        self.max_threads.store(count, Ordering::Relaxed);
    }
    pub fn max_threads(&self) -> u32 {
        self.max_threads.load(Ordering::Relaxed)
    }
    pub fn start(&self) {
        self.started.store(true, Ordering::Release);
    }
    /// In-process calls run on the calling thread, as in Shiraz's local Binder.
    pub fn join(&self) {
        self.start();
    }
    pub fn is_started(&self) -> bool {
        self.started.load(Ordering::Acquire)
    }

    pub fn calling_pid() -> u32 {
        std::process::id()
    }
    pub fn calling_uid() -> std::io::Result<u32> {
        // The real UID in /proc is independent of the owner of the executable.
        #[cfg(target_os = "linux")]
        {
            if let Ok(status) = std::fs::read_to_string("/proc/self/status")
                && let Some(uid) = status
                    .lines()
                    .find_map(|s| s.strip_prefix("Uid:"))
                    .and_then(|s| s.split_whitespace().next())
                    .and_then(|s| s.parse().ok())
            {
                return Ok(uid);
            }
        }
        Err(std::io::ErrorKind::Unsupported.into())
    }
}

#[derive(Clone, Debug)]
pub struct BinderClass {
    pub descriptor: String,
    pub token_header: bool,
}

impl BinderClass {
    pub fn new(descriptor: impl Into<String>) -> Self {
        Self {
            descriptor: descriptor.into(),
            token_header: true,
        }
    }
    pub fn disable_interface_token_header(&mut self) {
        self.token_header = false;
    }
}

pub trait Service: Send + Sync + 'static {
    fn transact(&self, code: u32, input: &mut Parcel, output: &mut Parcel) -> Result<()>;
    fn dump(&self, _dest: &mut dyn Write, _args: &[&str]) -> Result<()> {
        Ok(())
    }
}

type Callback = Arc<dyn Fn(usize) + Send + Sync>;

/// A local object cannot report a remote process death. The unlink notification
/// still runs for explicit unlink and final release.
#[derive(Clone)]
pub struct DeathRecipient {
    died: Callback,
    unlinked: Option<Callback>,
}

impl DeathRecipient {
    pub fn new(callback: impl Fn(usize) + Send + Sync + 'static) -> Self {
        Self {
            died: Arc::new(callback),
            unlinked: None,
        }
    }

    pub fn set_on_unlinked(&mut self, callback: impl Fn(usize) + Send + Sync + 'static) {
        self.unlinked = Some(Arc::new(callback));
    }

    fn notify_unlinked(&self, cookie: usize) {
        if let Some(callback) = &self.unlinked {
            callback(cookie);
        }
    }
}

struct Object {
    class: BinderClass,
    service: Box<dyn Service>,
    links: Mutex<Vec<(DeathRecipient, usize)>>,
}

impl Drop for Object {
    fn drop(&mut self) {
        for (recipient, cookie) in self
            .links
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
        {
            recipient.notify_unlinked(cookie);
        }
    }
}

#[derive(Clone)]
pub struct Binder(Arc<Object>);

#[derive(Clone)]
pub struct WeakBinder(Weak<Object>);

impl WeakBinder {
    pub fn promote(&self) -> Option<Binder> {
        self.0.upgrade().map(Binder)
    }
    pub fn is_alive(&self) -> bool {
        self.0.strong_count() > 0
    }
}

impl Binder {
    pub fn new(class: BinderClass, service: impl Service) -> Self {
        Self(Arc::new(Object {
            class,
            service: Box::new(service),
            links: Mutex::default(),
        }))
    }
    pub fn downgrade(&self) -> WeakBinder {
        WeakBinder(Arc::downgrade(&self.0))
    }
    pub fn strong_count(&self) -> usize {
        Arc::strong_count(&self.0)
    }
    pub fn same_object(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub fn is_remote(&self) -> bool {
        false
    }
    pub fn ping(&self) -> Result<()> {
        // A live strong reference owns the in-process service.
        Ok(())
    }
    pub fn service(&self) -> &dyn Service {
        self.0.service.as_ref()
    }
    pub fn class(&self) -> &BinderClass {
        &self.0.class
    }
    pub fn associate_class(&self, class: &BinderClass) -> bool {
        self.class().descriptor == class.descriptor
    }
    pub fn link_to_death(&self, recipient: &DeathRecipient, cookie: usize) {
        self.0
            .links
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((recipient.clone(), cookie));
    }
    pub fn unlink_to_death(&self, recipient: &DeathRecipient, cookie: usize) -> Result<()> {
        let (link, key) = {
            let mut links = self.0.links.lock().unwrap_or_else(|e| e.into_inner());
            let i = links
                .iter()
                .position(|(r, k)| Arc::ptr_eq(&r.died, &recipient.died) && *k == cookie)
                .ok_or(NAME_NOT_FOUND)?;
            links.remove(i)
        };
        link.notify_unlinked(key);
        Ok(())
    }
    pub fn prepare_transaction(&self) -> Result<Parcel> {
        let mut input = Parcel::new();
        if self.class().token_header {
            input.write_string(Some(&self.class().descriptor))?;
        }
        Ok(input)
    }
    pub fn transact(&self, code: u32, mut input: Parcel) -> Result<Parcel> {
        input.set_position(0)?;
        if self.class().token_header
            && input.read_string() != Ok(Some(self.class().descriptor.as_str()))
        {
            return Err(BAD_TYPE);
        }
        let mut output = Parcel::new();
        self.service().transact(code, &mut input, &mut output)?;
        output.set_position(0)?;
        Ok(output)
    }
}
