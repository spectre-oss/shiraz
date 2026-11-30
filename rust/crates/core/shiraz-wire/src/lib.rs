// SPDX-License-Identifier: GPL-3.0-only
//! Canonical binary and JSON wire/file codecs (`wasm32`-safe, zero socket IO).

#![forbid(unsafe_code)]

pub mod base64;
pub mod broker_1zhs;
pub mod daemon_ipc;
pub mod error;
pub mod host_control;
pub mod job_definition;
pub mod job_work;
pub mod json_strict;
pub mod pending_intent;
pub mod process_ctl;
pub mod properties;
pub mod shzf;
pub mod shzmap;
pub mod spr;
pub mod sync_dispatch;
pub mod warm_pool;

pub use error::{Result, WireError};
