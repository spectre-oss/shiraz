// SPDX-License-Identifier: GPL-3.0-only
//! Core error types for validated Shiraz domain primitives.

use thiserror::Error;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Error {
    #[error("Invalid Android package name: {0}")]
    InvalidPackageName(String),

    #[error("Invalid Java/Android component name: {0}")]
    InvalidComponentName(String),

    #[error("Invalid component process name: {0}")]
    InvalidProcessName(String),

    #[error("Invalid SHA-256 hex digest: {0}")]
    InvalidSha256(String),

    #[error("Invalid launch identity: {0}")]
    InvalidLaunchId(String),

    #[error("Invalid package UID: {0}")]
    InvalidUid(String),

    #[error("Unsupported host operating system: {0}")]
    UnsupportedHostOs(String),

    #[error("Unsupported ABI: {0}")]
    UnsupportedAbi(String),

    #[error("Invalid host page size: {0}")]
    InvalidPageSize(String),

    #[error("Invalid launch settings: {0}")]
    InvalidLaunchSettings(String),

    #[error("Invalid sandbox policy: {0}")]
    InvalidSandboxPolicy(String),

    #[error("Invalid device profile: {0}")]
    InvalidDeviceProfile(String),
}
