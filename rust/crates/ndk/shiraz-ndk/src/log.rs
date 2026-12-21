// SPDX-License-Identifier: GPL-3.0-only
//! Android-style logging with per-runtime settings. Use format_args! in place
//! of C varargs. Hooks may log recursively or replace themselves.
use std::{
    fmt,
    sync::{Arc, RwLock},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Unknown,
    #[default]
    Default,
    Verbose,
    Debug,
    Info,
    Warn,
    Error,
    Fatal,
    Silent,
}
impl Priority {
    fn letter(self) -> char {
        match self {
            Self::Verbose => 'V',
            Self::Debug => 'D',
            Self::Info => 'I',
            Self::Warn => 'W',
            Self::Error => 'E',
            Self::Fatal => 'F',
            Self::Silent => 'S',
            _ => '?',
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Buffer {
    #[default]
    Main,
    Radio,
    Events,
    System,
    Crash,
    Stats,
    Security,
    Kernel,
    Default = i32::MAX as isize,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Message {
    pub buffer: Buffer,
    pub priority: Priority,
    pub tag: String,
    pub location: Option<(String, u32)>,
    pub text: String,
}

impl fmt::Display for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.priority.letter(), self.tag)?;
        if let Some((file, line)) = &self.location
            && !file.is_empty()
        {
            write!(f, " ({file}:{line})")?;
        }
        write!(f, ": {}", self.text)
    }
}
pub type Logger = Arc<dyn Fn(&Message) + Send + Sync>;
pub type Aborter = Arc<dyn Fn(&str) + Send + Sync>;

pub fn stderr_logger(message: &Message) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "{message}");
}
pub use stderr_logger as logd_logger;
pub fn default_aborter(text: &str) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "FATAL ABORT: {text}");
    std::process::abort()
}

struct Settings {
    minimum: Priority,
    tag: String,
    logger: Logger,
    aborter: Aborter,
}
pub struct Log(RwLock<Settings>);
impl Default for Log {
    fn default() -> Self {
        Self(RwLock::new(Settings {
            minimum: Priority::Default,
            tag: "shiraz".to_owned(),
            logger: Arc::new(stderr_logger),
            aborter: Arc::new(default_aborter),
        }))
    }
}
impl Log {
    pub fn set_minimum(&self, p: Priority) -> Priority {
        std::mem::replace(&mut self.0.write().unwrap().minimum, p)
    }
    pub fn minimum(&self) -> Priority {
        self.0.read().unwrap().minimum
    }
    pub fn is_loggable(&self, p: Priority, fallback: Priority) -> bool {
        let threshold = match self.minimum() {
            Priority::Default | Priority::Unknown => fallback,
            x => x,
        };
        p != Priority::Silent && p >= threshold
    }
    pub fn set_default_tag(&self, tag: &str) {
        self.0.write().unwrap().tag = if tag.is_empty() { "shiraz" } else { tag }.to_owned();
    }
    pub fn set_logger(&self, logger: Option<Logger>) {
        let old = std::mem::replace(
            &mut self.0.write().unwrap().logger,
            logger.unwrap_or_else(|| Arc::new(stderr_logger)),
        );
        drop(old);
    }
    pub fn set_aborter(&self, aborter: Option<Aborter>) {
        let old = std::mem::replace(
            &mut self.0.write().unwrap().aborter,
            aborter.unwrap_or_else(|| Arc::new(default_aborter)),
        );
        drop(old);
    }
    pub fn call_aborter(&self, text: &str) {
        let hook = self.0.read().unwrap().aborter.clone();
        hook(text)
    }
    pub fn write_message(&self, mut message: Message) -> usize {
        let n = message.text.len();
        if self.is_loggable(message.priority, Priority::Info) {
            let settings = self.0.read().unwrap();
            if message.tag.is_empty() {
                message.tag.clone_from(&settings.tag);
            }
            let logger = settings.logger.clone();
            drop(settings);
            logger(&message);
        }
        n
    }
    pub fn buf_write(
        &self,
        buffer: Buffer,
        priority: Priority,
        tag: &str,
        text: impl fmt::Display,
    ) -> usize {
        self.write_message(Message {
            buffer,
            priority,
            tag: tag.to_owned(),
            text: text.to_string(),
            location: None,
        })
    }
    pub fn write(&self, priority: Priority, tag: &str, text: impl fmt::Display) -> usize {
        self.buf_write(Buffer::Main, priority, tag, text)
    }
    pub fn assertion_failed(&self, cond: Option<&str>, tag: &str, text: Option<&str>) {
        let msg = match (cond, text) {
            (_, Some(text)) => text.to_owned(),
            (Some(cond), None) => format!("Assertion failed: {cond}"),
            _ => "Unspecified assertion failed".to_owned(),
        };
        self.write(Priority::Fatal, tag, &msg);
        self.call_aborter(&msg);
    }
}
