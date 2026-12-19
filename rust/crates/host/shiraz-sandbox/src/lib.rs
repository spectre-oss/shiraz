// SPDX-License-Identifier: GPL-3.0-only
//! Unified `SandboxPolicy` and Linux Landlock/seccomp, macOS Seatbelt, and Win32 Job+RestrictedToken adapters.

pub mod darwin_seatbelt;
pub mod error;
pub mod linux_landlock;
pub mod linux_namespaces;
pub mod linux_seccomp;
pub mod policy;
pub mod rlimits;
pub mod win32_job;

pub use error::{Result, SandboxError};
pub use policy::{
    DarwinSandboxPlan, LinuxExecPlan, LinuxSandboxPlan, PrepareOptions, SandboxLaunch, SandboxPlan,
    WindowsJobObjectConfig, WindowsRestrictedTokenConfig, WindowsSandboxPlan,
    build_linux_landlock_policy, prepare_sandbox_launch, resolve_sandbox_backend, sandbox_plan,
};
pub use shiraz_types::{HostOs, SandboxPolicy};
