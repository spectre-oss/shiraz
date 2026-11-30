// SPDX-License-Identifier: GPL-3.0-only
//! Errors returned by `shiraz-resources` registry and platform backend operations.

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ResourceError {
    #[error("Invalid resource argument: {0}")]
    InvalidArgument(String),
    #[error("Resource connection not found: {0}")]
    NotFound(String),
    #[error("Unsupported resource backend: {0}")]
    UnsupportedBackend(String),
    #[error("Resource backend failure: {0}")]
    BackendFailed(String),
    #[error("Resource stop timed out: {0}")]
    StopTimedOut(String),
}

pub type Result<T> = std::result::Result<T, ResourceError>;
