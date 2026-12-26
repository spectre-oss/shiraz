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

/// Match the installed .desktop filename before SDL initializes Wayland.
/// Otherwise mobile compositors cannot associate the first surface with a
/// task and SDL can wait three refresh periods for each frame callback.
pub fn window_environment(package: &str) -> [(&'static str, String); 3] {
    let identity = format!("{package}.Shiraz");
    [
        ("SHIRAZ_PACKAGE", package.to_owned()),
        ("SHIRAZ_DESKTOP_ENTRY", identity.clone()),
        ("SDL_VIDEO_WAYLAND_WMCLASS", identity),
    ]
}
