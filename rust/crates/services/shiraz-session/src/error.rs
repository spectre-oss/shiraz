// SPDX-License-Identifier: GPL-3.0-only
//! Error types for `shiraz-session`, preserving Python exception classifications.

use shiraz_apk::ApkError;
use shiraz_art::ArtError;
use shiraz_broker::BrokerError;
use shiraz_platform::PlatformError;
use shiraz_registry::RegistryError;
use shiraz_sandbox::SandboxError;
use shiraz_wire::WireError;
use thiserror::Error;

pub type Result<T> = std::result::Result<T, SessionError>;

#[derive(Debug, Error)]
pub enum SessionError {
    #[error("{0}")]
    Format(String),

    #[error("{0}")]
    Permission(String),

    #[error("{0}")]
    Value(String),

    #[error("{0}")]
    Runtime(String),

    #[error("{0}")]
    Timeout(String),

    #[error("{0}")]
    QuiescenceCleanup(String),

    #[error("{0}")]
    RetirementCleanup(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

impl SessionError {
    pub fn error_kind(&self) -> &'static str {
        match self {
            Self::Format(_) => "format",
            Self::Permission(_) => "permission",
            Self::Value(_) => "value",
            Self::Runtime(_) => "runtime",
            Self::Timeout(_) => "timeout",
            Self::QuiescenceCleanup(_) => "quiescence_cleanup",
            Self::RetirementCleanup(_) => "retirement_cleanup",
            Self::Io(_) => "os",
            Self::Json(_) => "value",
        }
    }
}

impl From<shiraz_types::Error> for SessionError {
    fn from(err: shiraz_types::Error) -> Self {
        Self::Value(err.to_string())
    }
}

impl From<WireError> for SessionError {
    fn from(err: WireError) -> Self {
        Self::Value(err.to_string())
    }
}

impl From<PlatformError> for SessionError {
    fn from(err: PlatformError) -> Self {
        match err {
            PlatformError::InvalidEmbedHostPath(msg) => Self::Format(msg),
            PlatformError::Io { source, .. } => Self::Io(source),
            other => Self::Runtime(other.to_string()),
        }
    }
}

impl From<ApkError> for SessionError {
    fn from(err: ApkError) -> Self {
        match err {
            ApkError::Io(io_err) => Self::Io(io_err),
            other => Self::Format(other.to_string()),
        }
    }
}

impl From<SandboxError> for SessionError {
    fn from(err: SandboxError) -> Self {
        match err {
            SandboxError::Io(io_err) => Self::Io(io_err),
            other => Self::Format(other.to_string()),
        }
    }
}

impl From<ArtError> for SessionError {
    fn from(err: ArtError) -> Self {
        match err {
            ArtError::Format(s) => Self::Format(s),
            ArtError::Permission(s) => Self::Permission(s),
            ArtError::Timeout(s) => Self::Timeout(s),
            ArtError::Io(io_err) => Self::Io(io_err),
            other => Self::Format(other.to_string()),
        }
    }
}

impl From<RegistryError> for SessionError {
    fn from(err: RegistryError) -> Self {
        match err {
            RegistryError::Permission(s) => Self::Permission(s),
            RegistryError::Format(s) => Self::Format(s),
            RegistryError::InvalidArgument(s) => Self::Value(s),
            RegistryError::Io(io_err) => Self::Io(io_err),
            other => Self::Runtime(other.to_string()),
        }
    }
}

impl From<BrokerError> for SessionError {
    fn from(err: BrokerError) -> Self {
        match err {
            BrokerError::Permission(s) => Self::Permission(s),
            BrokerError::Format(s) => Self::Format(s),
            BrokerError::InvalidArgument(s) | BrokerError::Capacity(s) => Self::Value(s),
            BrokerError::Deadline(s) => Self::Timeout(s),
            BrokerError::QuiescenceCleanup(s) => Self::QuiescenceCleanup(s),
            BrokerError::RetirementCleanup(s) => Self::RetirementCleanup(s),
            BrokerError::Closed(s) | BrokerError::Runtime(s) => Self::Runtime(s),
            BrokerError::Registry(r) => r.into(),
            BrokerError::Wire(w) => w.into(),
            BrokerError::Platform(p) => p.into(),
            BrokerError::Types(t) => t.into(),
            BrokerError::Io(io_err) => Self::Io(io_err),
            BrokerError::Json(j) => Self::Value(j.to_string()),
            other => Self::Runtime(other.to_string()),
        }
    }
}
