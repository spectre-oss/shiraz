// SPDX-License-Identifier: GPL-3.0-only
//! Error types for `shiraz-platform`.

use std::path::PathBuf;

use thiserror::Error;

pub type Result<T> = std::result::Result<T, PlatformError>;

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error(transparent)]
    Types(#[from] shiraz_types::Error),

    #[error("Invalid library or executable stem: {0}")]
    InvalidStem(String),

    #[error("Missing required home/XDG environment directory: {0}")]
    MissingHomeDir(String),

    #[error("Unsafe or non-private directory permissions at {0}")]
    InsecureDirectory(PathBuf),

    #[error("Invalid embed path configuration: {0}")]
    InvalidEmbedHostPath(String),

    #[error("Advisory lock is currently held: {0}")]
    LockBusy(PathBuf),

    #[error("Lock target is not a regular file: {0}")]
    NotRegularFile(PathBuf),

    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl PlatformError {
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}
