// SPDX-License-Identifier: GPL-3.0-only
//! Cross-platform OS paths, advisory file locks, NixOS stub-ld loader recovery, and big.LITTLE/GPU boosts.

#![forbid(unsafe_code)]

pub mod abi;
pub mod error;
pub mod lock;
pub mod nix_env;
pub mod paths;
mod paths_host;
pub mod perf_boost;

pub use error::{PlatformError, Result};
