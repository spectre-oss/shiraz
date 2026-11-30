// SPDX-License-Identifier: GPL-3.0-only
//! Error types for `shiraz-art` preserving Python `FormatError` / `PermissionError` semantics.

use shiraz_aot::AotError;
use shiraz_apk::ApkError;
use shiraz_platform::PlatformError;
use shiraz_sandbox::SandboxError;
use shiraz_wire::WireError;
use thiserror::Error;

pub type Result<T> = std::result::Result<T, ArtError>;

#[derive(Debug, Error)]
pub enum ArtError {
    #[error("{0}")]
    Format(String),

    #[error("{0}")]
    Permission(String),

    #[error("{0}")]
    Timeout(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Platform(#[from] PlatformError),

    #[error(transparent)]
    Apk(#[from] ApkError),

    #[error(transparent)]
    Wire(#[from] WireError),

    #[error(transparent)]
    Sandbox(#[from] SandboxError),

    #[error(transparent)]
    Aot(#[from] AotError),

    #[error(transparent)]
    Types(#[from] shiraz_types::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("ZIP error: {0}")]
    Zip(#[from] zip::result::ZipError),
}

impl ArtError {
    /// Machine-readable error kind matching Python exception classes.
    pub fn error_kind(&self) -> &'static str {
        match self {
            Self::Format(_) | Self::Types(_) | Self::Json(_) | Self::Zip(_) => "format",
            Self::Permission(_) => "permission",
            Self::Timeout(_) => "timeout",
            Self::Io(_) => "os",
            Self::Platform(err) => match err {
                PlatformError::InvalidEmbedHostPath(_) => "format",
                _ => "os",
            },
            Self::Apk(err) => match err {
                ApkError::Io(_) => "os",
                _ => "format",
            },
            Self::Wire(_) => "format",
            Self::Sandbox(err) => match err {
                SandboxError::Io(_) => "os",
                _ => "format",
            },
            Self::Aot(err) => match err {
                AotError::Io { .. } => "os",
                _ => "format",
            },
        }
    }
}
