// SPDX-License-Identifier: GPL-3.0-only
//! Persistent native SpectreOS/Wisp warm runtime daemon (`control.sock` + `status.json`).

pub mod apps;
mod install;
pub mod optimizer;
pub mod resources;
pub mod server;
pub mod status;

pub use resources::DaemonResourceHub;
pub use server::{
    ShirazDaemon, resolve_shiraz_paths, resolve_shiraz_paths_with, resolve_wayland_display,
    run_daemon,
};
pub use status::{DaemonConfig, DaemonRuntimeError};
