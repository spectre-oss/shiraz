// SPDX-License-Identifier: GPL-3.0-only
//! Wire codec error types.

use thiserror::Error;

pub type Result<T> = std::result::Result<T, WireError>;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum WireError {
    #[error("Domain type error: {0}")]
    Types(#[from] shiraz_types::Error),

    #[error("Invalid JSON payload: {0}")]
    InvalidJson(String),

    #[error("Invalid UTF-8 in wire payload")]
    InvalidUtf8,

    #[error("Invalid canonical base64: {0}")]
    InvalidBase64(String),

    #[error("Invalid 1ZHS broker frame: {0}")]
    BrokerFrame(String),

    #[error("Invalid warm pool payload: {0}")]
    WarmPool(String),

    #[error("Invalid daemon IPC frame: {0}")]
    DaemonIpc(String),

    #[error("Invalid control frame")]
    InvalidControlFrame,

    #[error("Invalid control request: {0}")]
    InvalidControlRequest(String),

    #[error("Invalid process control report: {0}")]
    ProcessControl(String),

    #[error("Invalid PendingIntent wire message: {0}")]
    PendingIntent(String),

    #[error("Invalid sync dispatch payload: {0}")]
    SyncDispatch(String),

    #[error("Invalid job work message: {0}")]
    JobWork(String),

    #[error("Invalid job definition: {0}")]
    JobDefinition(String),

    #[error("Invalid .spr preferences payload: {0}")]
    Spr(String),

    #[error("Invalid SHZMAP2 catalog: {0}")]
    ShzMap(String),

    #[error("Invalid SHZF frame header: {0}")]
    Shzf(String),
}
