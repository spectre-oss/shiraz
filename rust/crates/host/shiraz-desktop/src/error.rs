// SPDX-License-Identifier: GPL-3.0-only
//! Error types and symlink safety helpers for `shiraz-desktop`.

use std::path::{Path, PathBuf};

use thiserror::Error;

pub type Result<T> = std::result::Result<T, DesktopError>;

#[derive(Debug, Error)]
pub enum DesktopError {
    #[error("{0}")]
    Format(String),

    #[error("Not found: {0}")]
    NotFound(PathBuf),

    #[error("Refusing to overwrite symlink: {0}")]
    SymlinkRefused(PathBuf),

    #[error("Invalid Android package name: {0:?}")]
    InvalidPackage(String),

    #[error("{0}")]
    InvalidArgument(String),

    #[error(transparent)]
    Apk(#[from] shiraz_apk::ApkError),

    #[error(transparent)]
    Platform(#[from] shiraz_platform::PlatformError),

    #[error(transparent)]
    Types(#[from] shiraz_types::Error),

    #[error("I/O error on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl DesktopError {
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }
}

/// Rejects existing symlinks (including dangling symlinks) using `symlink_metadata`.
pub(crate) fn reject_if_symlink(path: &Path) -> Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(DesktopError::SymlinkRefused(path.to_path_buf()))
        }
        Ok(_) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(DesktopError::io(path, err)),
    }
}
