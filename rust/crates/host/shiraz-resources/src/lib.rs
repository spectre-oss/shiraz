// SPDX-License-Identifier: GPL-3.0-only
//! Platform-neutral system resource backend traits, active lease registry, and OS adapters.

#![forbid(unsafe_code)]

pub mod backends;
pub mod error;
pub mod registry;
pub mod types;

pub use backends::{
    PlatformResourceBackend, PlatformTarget, StopDispatcher, create_backend, detect_platform,
};
pub use error::{ResourceError, Result};
pub use registry::ResourceRegistry;
pub use types::{
    BackendCapabilities, BackendCapability, NewResourceLease, ResourceConnection, ResourceFilter,
    ResourceKind, ResourceKindSummary, ResourceState,
};
