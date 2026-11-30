// SPDX-License-Identifier: GPL-3.0-only
//! Error types and JSON wire error mapping for `shiraz-broker`.

use serde_json::{Map, Value};
use shiraz_platform::PlatformError;
use shiraz_registry::RegistryError;
use shiraz_wire::WireError;
use thiserror::Error;

pub type Result<T> = std::result::Result<T, BrokerError>;

/// Errors produced by `ServiceBroker` and its subsystems, preserving Python exception
/// classifications (`PermissionError`, `FormatError`, `ValueError`, `ServiceUnavailableError`,
/// `ReceiverFilteredError`, `CanceledTokenError`, `QuiescenceCleanupError`,
/// `RetirementCleanupError`, `JobLaunchError`, `SyncDispatchError`).
#[derive(Debug, Error)]
pub enum BrokerError {
    #[error("{0}")]
    Permission(String),

    #[error("{0}")]
    Format(String),

    #[error("{0}")]
    InvalidArgument(String),

    #[error("{0}")]
    ServiceUnavailable(String),

    #[error("{0}")]
    ReceiverFiltered(String),

    #[error("{0}")]
    Capacity(String),

    #[error("{0}")]
    CanceledToken(String),

    #[error("{0}")]
    Deadline(String),

    #[error("{0}")]
    Closed(String),

    #[error("{0}")]
    Runtime(String),

    #[error("{0}")]
    Eof(String),

    #[error("{0}")]
    QuiescenceCleanup(String),

    #[error("{0}")]
    RetirementCleanup(String),

    #[error("Job launch failed; reservation retained until worker cleanup is established")]
    JobLaunch {
        claim: Value,
        #[source]
        source: Box<BrokerError>,
    },

    #[error("Sync execution failed; claim {}", if *retained { "retained pending worker cleanup" } else { "released after worker cleanup" })]
    SyncDispatch {
        claim: Value,
        retained: bool,
        #[source]
        source: Box<BrokerError>,
    },

    #[error(transparent)]
    Registry(#[from] RegistryError),

    #[error(transparent)]
    Wire(#[from] WireError),

    #[error(transparent)]
    Platform(#[from] PlatformError),

    #[error(transparent)]
    Types(#[from] shiraz_types::Error),

    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl BrokerError {
    /// Machine-readable error kind matching Python exception classes.
    pub fn error_kind(&self) -> &'static str {
        match self {
            Self::Permission(_) => "permission",
            Self::Format(_) => "format",
            Self::InvalidArgument(_) | Self::Capacity(_) => "value",
            Self::ServiceUnavailable(_) => "service_unavailable",
            Self::ReceiverFiltered(_) => "receiver_filtered",
            Self::CanceledToken(_) => "canceled_token",
            Self::Deadline(_) => "timeout",
            Self::Closed(_) | Self::Runtime(_) => "runtime",
            Self::Eof(_) => "eof",
            Self::QuiescenceCleanup(_) => "quiescence_cleanup",
            Self::RetirementCleanup(_) => "retirement_cleanup",
            Self::JobLaunch { .. } => "job_launch",
            Self::SyncDispatch { .. } => "sync_dispatch",
            Self::Registry(err) => err.error_kind(),
            Self::Wire(_) | Self::Types(_) | Self::Json(_) => "value",
            Self::Platform(_) | Self::Io(_) => "os",
            Self::Sqlite(_) => "sqlite",
        }
    }

    /// True if this error represents an unavailable service (`ServiceUnavailableError`).
    pub fn is_service_unavailable(&self) -> bool {
        matches!(
            self,
            Self::ServiceUnavailable(_) | Self::Registry(RegistryError::ServiceUnavailable(_))
        )
    }

    /// True if this error represents a filtered receiver (`ReceiverFilteredError`).
    pub fn is_receiver_filtered(&self) -> bool {
        matches!(
            self,
            Self::ReceiverFiltered(_) | Self::Registry(RegistryError::ReceiverFiltered(_))
        )
    }

    /// True if this error represents a canceled/unknown PendingIntent token (`CanceledTokenError`).
    pub fn is_canceled_token(&self) -> bool {
        matches!(self, Self::CanceledToken(_))
    }

    /// Converts an operation error into the exact broker JSON reply (`service_broker.py:1801-1815`).
    pub fn to_reply_json(&self, op: Option<&str>) -> Value {
        let mut map = Map::new();
        map.insert("ok".to_owned(), Value::Bool(false));
        map.insert("error".to_owned(), Value::String(self.to_string()));
        if self.is_canceled_token() {
            map.insert("canceled".to_owned(), Value::Bool(true));
        }
        if self.is_service_unavailable()
            && matches!(
                op,
                Some(
                    "resolve_service"
                        | "resolve_service_action"
                        | "open_service_for_start"
                        | "open_service_for_stop"
                )
            )
        {
            map.insert("unavailable".to_owned(), Value::Bool(true));
        }
        if self.is_receiver_filtered() && op == Some("open_receiver") {
            map.insert("filtered".to_owned(), Value::Bool(true));
        }
        Value::Object(map)
    }
}

/// Converts a `rustix::io::Errno` into `std::io::Error`.
pub fn errno_to_io(errno: rustix::io::Errno) -> std::io::Error {
    std::io::Error::from_raw_os_error(errno.raw_os_error())
}
