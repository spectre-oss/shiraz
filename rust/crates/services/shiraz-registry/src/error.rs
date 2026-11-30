// SPDX-License-Identifier: GPL-3.0-only
//! Error types for `shiraz-registry`.

#![forbid(unsafe_code)]

use thiserror::Error;

pub type Result<T> = std::result::Result<T, RegistryError>;

/// Errors returned by `PackageRegistry` operations, preserving Python exception semantics
/// (`FormatError`, `PermissionError`, `ValueError`, `ServiceUnavailableError`, `ReceiverFilteredError`).
#[derive(Debug, Error)]
pub enum RegistryError {
    #[error("{0}")]
    Format(String),

    #[error("{0}")]
    Permission(String),

    #[error("{0}")]
    InvalidArgument(String),

    #[error("{0}")]
    ServiceUnavailable(String),

    #[error("{0}")]
    ReceiverFiltered(String),

    #[error("{0}")]
    LockBusy(String),

    #[error("{0}")]
    CapacityExceeded(String),

    #[error("SQLite error: {0}")]
    Sqlite(#[from] rusqlite::Error),

    #[error(transparent)]
    Platform(#[from] shiraz_platform::PlatformError),

    #[error(transparent)]
    Apk(#[from] shiraz_apk::ApkError),

    #[error(transparent)]
    Types(#[from] shiraz_types::Error),

    #[error(transparent)]
    Wire(#[from] shiraz_wire::WireError),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl RegistryError {
    /// Machine-readable error category matching Python `PackageRegistry` exception classes.
    pub fn error_kind(&self) -> &'static str {
        match self {
            Self::Format(_) => "format",
            Self::Permission(_) => "permission",
            Self::InvalidArgument(_) => "value",
            Self::ServiceUnavailable(_) => "service_unavailable",
            Self::ReceiverFiltered(_) => "receiver_filtered",
            Self::LockBusy(_) => "lock_busy",
            Self::CapacityExceeded(_) => "capacity_exceeded",
            Self::Sqlite(_) => "sqlite",
            Self::Platform(_) => "platform",
            Self::Apk(_) => "apk",
            Self::Types(_) => "types",
            Self::Wire(_) => "wire",
            Self::Json(_) => "json",
            Self::Io(_) => "io",
        }
    }

    /// True for permission-class denials (`Permission`, `ServiceUnavailable`, `ReceiverFiltered`).
    pub fn is_permission_class(&self) -> bool {
        matches!(
            self,
            Self::Permission(_) | Self::ServiceUnavailable(_) | Self::ReceiverFiltered(_)
        )
    }

    /// True for format-class rejections (`Format`, `LockBusy`, `CapacityExceeded`, `Apk`).
    pub fn is_format_class(&self) -> bool {
        matches!(
            self,
            Self::Format(_) | Self::LockBusy(_) | Self::CapacityExceeded(_) | Self::Apk(_)
        )
    }
}
