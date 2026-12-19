// SPDX-License-Identifier: GPL-3.0-only
//! Error types for `shiraz-sandbox`.

use thiserror::Error;

pub type Result<T> = std::result::Result<T, SandboxError>;

#[derive(Debug, Error)]
pub enum SandboxError {
    #[error(transparent)]
    InvalidPolicy(#[from] shiraz_types::Error),

    #[error("Invalid sandbox argument: {0}")]
    InvalidArgument(String),

    #[error("Unsupported sandbox platform: {0}")]
    UnsupportedPlatform(String),

    #[error("Missing sandbox executor: {0}")]
    MissingExecutor(String),

    #[error("Landlock error (errno {errno}): {message}")]
    Landlock { errno: i32, message: String },

    #[error("Namespace error (errno {errno}): {message}")]
    Namespace { errno: i32, message: String },

    #[error("Seccomp error (errno {errno}): {message}")]
    Seccomp { errno: i32, message: String },

    #[error("rlimit {resource} error (errno {errno}): {message}")]
    Rlimit {
        resource: &'static str,
        errno: i32,
        message: String,
    },

    #[error("Win32 sandbox error (code {errno}): {message}")]
    Win32 { errno: u32, message: String },

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Json(#[from] serde_json::Error),
}

impl SandboxError {
    /// Returns `true` when Landlock or seccomp failed with `ENOSYS`.
    pub fn is_enosys(&self) -> bool {
        #[cfg(unix)]
        let enosys = libc::ENOSYS;
        #[cfg(not(unix))]
        let enosys = 38;
        matches!(
            self,
            Self::Landlock { errno, .. } | Self::Seccomp { errno, .. } if *errno == enosys
        )
    }
}
