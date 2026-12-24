// SPDX-License-Identifier: GPL-3.0-only
//! Core validated domain types, ABIs, settings, limits, and errors (`wasm32`-safe).

#![forbid(unsafe_code)]

pub mod abi;
pub mod android;
pub mod error;
pub mod ids;
pub mod limits;
pub mod profile;
pub mod sandbox;
pub mod settings;

pub use abi::{
    Abi, HostOs, default_host_page_size, elf_needs_copy_load, native_abi, supports_native_abis,
};
pub use error::{Error, Result};
pub use ids::{
    ComponentName, LaunchId, PackageName, ProcessName, Sha256, Uid, is_valid_java_name,
    is_valid_package_name,
};
pub use profile::{DeviceProfile, PROFILE_KEYS};
pub use sandbox::SandboxPolicy;
pub use settings::{
    EmbedPaths, LaunchSettings, LogLevel, is_normalized_abs_path, normalize_settings,
};
