// SPDX-License-Identifier: GPL-3.0-only
//! Error types for `shiraz-aot`.

use std::path::PathBuf;

use thiserror::Error;

pub type Result<T> = std::result::Result<T, AotError>;

#[derive(Debug, Error)]
pub enum AotError {
    #[error(transparent)]
    Types(#[from] shiraz_types::Error),

    #[error(transparent)]
    Platform(#[from] shiraz_platform::PlatformError),

    #[error("Unsupported architecture for ART AOT: {0}")]
    UnsupportedArch(String),

    #[error("{kind} not found at {path}")]
    MissingArtifact { kind: &'static str, path: PathBuf },

    #[error("Invalid ELF output at {0}")]
    InvalidElf(PathBuf),

    #[error("{stage} AOT compilation failed (exit={exit_code:?}); inspect {log_path}")]
    Dex2OatFailed {
        stage: &'static str,
        exit_code: Option<i32>,
        log_path: PathBuf,
    },

    #[error("{stage} AOT compilation timed out after {timeout_secs}s; inspect {log_path}")]
    Dex2OatTimedOut {
        stage: &'static str,
        timeout_secs: u64,
        log_path: PathBuf,
    },

    #[error("Invalid JSON in {path}: {source}")]
    Json {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    #[error("I/O error on {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

impl AotError {
    pub fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    pub fn json(path: impl Into<PathBuf>, source: serde_json::Error) -> Self {
        Self::Json {
            path: path.into(),
            source,
        }
    }
}
