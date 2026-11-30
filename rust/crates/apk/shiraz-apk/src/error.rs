// SPDX-License-Identifier: GPL-3.0-only
//! Error types for APK, manifest, ARSC, icon, flag, ELF, and metadata inspection.

use thiserror::Error;

/// Unified error type for `shiraz-apk`.
#[derive(Debug, Error)]
pub enum ApkError {
    #[error("{0}")]
    Format(String),

    #[error("{0}")]
    Manifest(String),

    #[error("{0}")]
    Elf(String),

    #[error("{0}")]
    Zip(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("{0}")]
    Types(#[from] shiraz_types::Error),

    #[error("{0}")]
    Wire(#[from] shiraz_wire::WireError),
}

pub type Result<T> = std::result::Result<T, ApkError>;
