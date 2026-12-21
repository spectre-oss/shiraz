// SPDX-License-Identifier: GPL-3.0-only
//! Cross-platform per-app sandbox policy & launch plan builders matching `sandbox.py`.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use shiraz_types::{HostOs, SandboxPolicy};

use crate::darwin_seatbelt::{build_macos_entitlements, build_macos_seatbelt_profile};
use crate::error::{Result, SandboxError};
use crate::linux_namespaces::LinuxNamespaceConfig;
use crate::win32_job::build_windows_sandbox_config;

// Loader, locale, font and display resources. Never grant whole host trees
// such as /etc, /dev or /proc, including to a network-enabled guest.
const LINUX_BASE_READ_ONLY: &[&str] = &[
    "/lib",
    "/lib64",
    "/usr/lib",
    "/usr/lib64",
    "/usr/share/zoneinfo",
    "/usr/share/locale",
    "/usr/share/drirc.d",
    "/usr/share/libdrm",
    "/usr/share/glvnd",
    "/usr/share/vulkan/icd.d",
    "/usr/share/vulkan/implicit_layer.d",
    "/usr/share/fonts",
    "/usr/share/fontconfig",
    "/usr/share/X11/xkb",
    "/usr/share/alsa",
    "/usr/share/pipewire",
    "/etc/ld.so.cache",
    "/etc/nsswitch.conf",
    "/etc/hosts",
    "/etc/resolv.conf",
    "/etc/services",
    "/etc/localtime",
    "/etc/ssl/certs",
    "/etc/pki/tls/certs",
    "/etc/ca-certificates",
    "/etc/fonts",
    "/etc/drirc",
    "/etc/vulkan/icd.d",
    "/etc/alsa",
    "/etc/pipewire",
    "/proc/self",
    "/proc/cpuinfo",
    "/proc/meminfo",
    "/proc/stat",
    "/proc/uptime",
    "/proc/version",
    "/proc/sys/kernel/osrelease",
    "/proc/sys/kernel/random/boot_id",
    "/proc/sys/vm/overcommit_memory",
    "/sys/dev/char",
    "/sys/class/drm",
    "/sys/bus/pci",
    "/sys/devices/system/cpu",
    "/dev/random",
    "/dev/urandom",
];
const NIX_RO_CANDIDATES: [&str; 3] = ["/nix/store", "/run/opengl-driver", "/run/current-system"];

/// Deduplicates strings while preserving first-seen insertion order.
pub fn dedup_preserve_order(iter: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in iter {
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}

// Note: Struct fields are declared in alphabetical order so `serde_json::to_string_pretty`
// combined with `json_ensure_ascii` matches Python `json.dumps(..., indent=2, sort_keys=True) + '\n'`
// byte-for-byte (including `\uXXXX` and UTF-16 surrogate-pair escaping for non-ASCII chars).

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinuxSandboxPlan {
    pub backend: String,
    pub no_new_privs: bool,
    pub read_only_paths: Vec<String>,
    pub read_write_paths: Vec<String>,
    pub rlimit_as_bytes: u64,
    pub rlimit_nproc: u32,
    pub seccomp_deny_network: bool,
}

fn default_true() -> bool {
    true
}

/// Permissive deserialization view for `shiraz-sandbox-exec <plan.json>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinuxExecPlan {
    #[serde(default)]
    pub backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespaces: Option<LinuxNamespaceConfig>,
    #[serde(default = "default_true")]
    pub no_new_privs: bool,
    #[serde(default)]
    pub read_only_paths: Vec<String>,
    #[serde(default)]
    pub read_write_paths: Vec<String>,
    #[serde(default)]
    pub rlimit_as_bytes: Option<u64>,
    #[serde(default)]
    pub rlimit_nproc: Option<u32>,
    #[serde(default)]
    pub seccomp_deny_network: bool,
}

impl LinuxExecPlan {
    pub fn validate(&self) -> Result<()> {
        if let Some(ref backend) = self.backend
            && backend != "landlock-seccomp"
        {
            return Err(SandboxError::InvalidArgument(format!(
                "Unsupported Linux sandbox backend: {backend}"
            )));
        }
        if self.rlimit_as_bytes == Some(0) {
            return Err(SandboxError::InvalidArgument(
                "rlimit_as_bytes must be positive".to_owned(),
            ));
        }
        if self.rlimit_nproc == Some(0) {
            return Err(SandboxError::InvalidArgument(
                "rlimit_nproc must be positive".to_owned(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DarwinSandboxPlan {
    pub backend: String,
    pub entitlements: BTreeMap<String, bool>,
    pub seatbelt_profile: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsJobObjectConfig {
    pub active_process_limit: u32,
    pub kill_on_job_close: bool,
    pub process_memory_limit_bytes: u64,
    pub ui_restrictions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsRestrictedTokenConfig {
    pub disable_max_privilege: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsSandboxPlan {
    pub allow_network: bool,
    pub backend: String,
    pub job_object: WindowsJobObjectConfig,
    pub restricted_token: WindowsRestrictedTokenConfig,
    pub writable_directories: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SandboxPlan {
    Linux(LinuxSandboxPlan),
    Darwin(DarwinSandboxPlan),
    Windows(WindowsSandboxPlan),
}

impl SandboxPlan {
    pub fn backend(&self) -> &str {
        match self {
            Self::Linux(p) => &p.backend,
            Self::Darwin(p) => &p.backend,
            Self::Windows(p) => &p.backend,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxLaunch {
    pub backend: String,
    pub command: Vec<String>,
    pub env_updates: BTreeMap<String, String>,
    pub plan_path: PathBuf,
    pub profile_path: Option<PathBuf>,
}

#[derive(Debug, Clone, Default)]
pub struct PrepareOptions<'a> {
    pub system: Option<HostOs>,
    pub sandbox_exec_path: Option<&'a Path>,
}

/// Returns the native isolation backend identifier for `os` (or current host OS if `None`).
pub fn resolve_sandbox_backend(os: Option<HostOs>) -> Result<&'static str> {
    let target = match os {
        Some(v) => v,
        None => HostOs::current()
            .ok_or_else(|| SandboxError::UnsupportedPlatform(std::env::consts::OS.to_owned()))?,
    };
    Ok(match target {
        HostOs::Linux => "landlock-seccomp",
        HostOs::Darwin => "seatbelt-app-sandbox",
        HostOs::Windows => "job-object-restricted-token",
    })
}

/// Builds a Linux Landlock + seccomp sandbox plan using host filesystem checks for NixOS.
pub fn build_linux_landlock_policy(policy: &SandboxPolicy) -> LinuxSandboxPlan {
    build_linux_landlock_policy_with(policy, Path::new("/nix/store").is_dir(), |p| {
        Path::new(p).exists()
    })
}

/// Deterministic builder allowing tests to control NixOS `/nix/store` existence checks.
pub fn build_linux_landlock_policy_with(
    policy: &SandboxPolicy,
    nix_store_is_dir: bool,
    path_exists: impl Fn(&str) -> bool,
) -> LinuxSandboxPlan {
    let mut ro = Vec::with_capacity(
        LINUX_BASE_READ_ONLY.len() + policy.read_only_paths.len() + NIX_RO_CANDIDATES.len(),
    );
    ro.extend(LINUX_BASE_READ_ONLY.iter().map(|&s| s.to_owned()));
    ro.extend(policy.read_only_paths.iter().cloned());
    if nix_store_is_dir {
        for cand in NIX_RO_CANDIDATES {
            if path_exists(cand) {
                ro.push(cand.to_owned());
            }
        }
    }

    let mut rw = Vec::with_capacity(4 + policy.extra_read_write_paths.len());
    rw.push(policy.data_dir.clone());
    rw.push(policy.cache_dir.clone());
    rw.extend(policy.extra_read_write_paths.iter().cloned());
    // Guest temporary files belong in the per-app cache. The helper supplies
    // a private /dev/shm after detaching the host filesystem.

    LinuxSandboxPlan {
        backend: "landlock-seccomp".to_owned(),
        no_new_privs: true,
        read_only_paths: dedup_preserve_order(ro),
        read_write_paths: dedup_preserve_order(rw),
        rlimit_as_bytes: policy.memory_limit_mb.saturating_mul(1024 * 1024),
        rlimit_nproc: policy.max_processes,
        seccomp_deny_network: !policy.allow_network,
    }
}

/// Returns the complete host-specific sandbox plan for `os` (or active host OS if `None`).
pub fn sandbox_plan(policy: &SandboxPolicy, os: Option<HostOs>) -> Result<SandboxPlan> {
    policy.validate()?;
    let target = match os {
        Some(v) => v,
        None => HostOs::current()
            .ok_or_else(|| SandboxError::UnsupportedPlatform(std::env::consts::OS.to_owned()))?,
    };
    Ok(match target {
        HostOs::Linux => SandboxPlan::Linux(build_linux_landlock_policy(policy)),
        HostOs::Darwin => SandboxPlan::Darwin(DarwinSandboxPlan {
            backend: "seatbelt-app-sandbox".to_owned(),
            entitlements: build_macos_entitlements(policy, false),
            seatbelt_profile: build_macos_seatbelt_profile(policy)?,
        }),
        HostOs::Windows => SandboxPlan::Windows(build_windows_sandbox_config(policy)),
    })
}

/// Materializes `sandbox-plan.json` (and `sandbox.sb` on Darwin) under `work_dir` and wraps `command`.
pub fn prepare_sandbox_launch(
    policy: &SandboxPolicy,
    command: &[String],
    work_dir: &Path,
    options: PrepareOptions<'_>,
) -> Result<SandboxLaunch> {
    if command.is_empty() {
        return Err(SandboxError::InvalidArgument(
            "Command must not be empty".to_owned(),
        ));
    }
    policy.validate()?;
    std::fs::create_dir_all(work_dir)?;

    let target_os = match options.system {
        Some(v) => v,
        None => HostOs::current()
            .ok_or_else(|| SandboxError::UnsupportedPlatform(std::env::consts::OS.to_owned()))?,
    };
    let plan = sandbox_plan(policy, Some(target_os))?;
    let plan_path = work_dir.join("sandbox-plan.json");
    let mut plan_json = json_ensure_ascii(&serde_json::to_string_pretty(&plan)?);
    plan_json.push('\n');
    shiraz_platform::lock::atomic_write_file(&plan_path, plan_json.as_bytes(), 0o600, false)
        .map_err(|e| SandboxError::InvalidArgument(e.to_string()))?;

    let mut env_updates = BTreeMap::new();
    env_updates.insert(
        "SHIRAZ_SANDBOX_BACKEND".to_owned(),
        plan.backend().to_owned(),
    );
    env_updates.insert(
        "SHIRAZ_SANDBOX_NETWORK".to_owned(),
        if policy.allow_network { "1" } else { "0" }.to_owned(),
    );

    match &plan {
        SandboxPlan::Darwin(darwin_plan) => {
            let exec_path = options
                .sandbox_exec_path
                .unwrap_or_else(|| Path::new("/usr/bin/sandbox-exec"));
            if options.system.is_none() && !exec_path.is_file() {
                return Err(SandboxError::MissingExecutor(format!(
                    "macOS Seatbelt binary not found: {}",
                    exec_path.display()
                )));
            }
            let profile_path = work_dir.join("sandbox.sb");
            std::fs::write(&profile_path, darwin_plan.seatbelt_profile.as_bytes())?;
            let mut wrapped = Vec::with_capacity(3 + command.len());
            wrapped.push(exec_path.to_string_lossy().into_owned());
            wrapped.push("-f".to_owned());
            wrapped.push(profile_path.to_string_lossy().into_owned());
            wrapped.extend(command.iter().cloned());
            Ok(SandboxLaunch {
                backend: darwin_plan.backend.clone(),
                command: wrapped,
                env_updates,
                plan_path,
                profile_path: Some(profile_path),
            })
        }
        SandboxPlan::Linux(linux_plan) => {
            let helper = match options.sandbox_exec_path {
                Some(p) => p.to_string_lossy().into_owned(),
                None => default_linux_sandbox_exec(),
            };
            let mut wrapped = Vec::with_capacity(3 + command.len());
            wrapped.push(helper);
            wrapped.push(plan_path.to_string_lossy().into_owned());
            wrapped.push("--".to_owned());
            wrapped.extend(command.iter().cloned());
            Ok(SandboxLaunch {
                backend: linux_plan.backend.clone(),
                command: wrapped,
                env_updates,
                plan_path,
                profile_path: None,
            })
        }
        SandboxPlan::Windows(win_plan) => Ok(SandboxLaunch {
            backend: win_plan.backend.clone(),
            command: command.to_vec(),
            env_updates,
            plan_path,
            profile_path: None,
        }),
    }
}

fn json_ensure_ascii(raw: &str) -> String {
    if raw.is_ascii() {
        return raw.to_owned();
    }
    use std::fmt::Write as _;
    let mut out = String::with_capacity(raw.len());
    let mut utf16 = [0u16; 2];
    for ch in raw.chars() {
        if ch.is_ascii() {
            out.push(ch);
        } else {
            for unit in ch.encode_utf16(&mut utf16) {
                let _ = write!(&mut out, "\\u{unit:04x}");
            }
        }
    }
    out
}

fn default_linux_sandbox_exec() -> String {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let sibling = dir.join("shiraz-sandbox-exec");
        if sibling.is_file() {
            return sibling.to_string_lossy().into_owned();
        }
    }
    "shiraz-sandbox-exec".to_owned()
}
