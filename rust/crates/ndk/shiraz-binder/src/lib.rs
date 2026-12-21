// SPDX-License-Identifier: GPL-3.0-only
//! In-process Binder and the Shiraz parcel wire format.
//!
//! The Rust interface uses ownership for strong references, parcel destruction,
//! descriptors and allocated replies. No process-global handle table is needed.
#![forbid(unsafe_code)]

pub mod binder;
pub mod parcel;
pub use binder::{Binder, BinderClass, DeathRecipient, Process, Service, WeakBinder};
pub use parcel::Parcel;

pub const BAD_TYPE: i32 = i32::MIN + 1;
pub const FAILED_TRANSACTION: i32 = i32::MIN + 2;
pub const NO_MEMORY: i32 = -12;
pub const BAD_VALUE: i32 = -22;
pub const NAME_NOT_FOUND: i32 = -2;
pub const NOT_ENOUGH_DATA: i32 = -61;
pub const UNKNOWN_TRANSACTION: i32 = -74;

pub type Result<T> = std::result::Result<T, i32>;

#[derive(Debug, Default, PartialEq, Eq, Clone)]
pub struct Status {
    pub exception: i32,
    pub service_specific: i32,
    pub status: i32,
    pub message: String,
}

impl Status {
    pub fn from_exception(exception: i32, message: impl Into<String>) -> Self {
        Self {
            exception,
            message: message.into(),
            status: if exception == 0 {
                0
            } else {
                FAILED_TRANSACTION
            },
            ..Self::default()
        }
    }

    pub fn service_error(code: i32, message: impl Into<String>) -> Self {
        Self {
            exception: -8,
            service_specific: code,
            message: message.into(),
            ..Self::default()
        }
    }

    pub fn from_status(status: i32) -> Self {
        Self {
            exception: if status == 0 { 0 } else { -129 },
            status,
            ..Self::default()
        }
    }

    pub fn is_ok(&self) -> bool {
        self.exception == 0 && self.status == 0
    }
}

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_ok() {
            return f.write_str("OK");
        }
        write!(
            f,
            "EX={} STATUS={} SERVICE={}",
            self.exception, self.status, self.service_specific
        )?;
        if !self.message.is_empty() {
            write!(f, ": {}", self.message)?;
        }
        Ok(())
    }
}
