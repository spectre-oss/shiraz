// SPDX-License-Identifier: GPL-3.0-only
//! Declarative per-app isolation and sandboxing policy (`wasm32`-safe).

use serde::{Deserialize, Deserializer, Serialize, de};

use crate::error::{Error, Result};
use crate::ids::PackageName;
use crate::limits::{DEFAULT_SANDBOX_MAX_PROCESSES, DEFAULT_SANDBOX_MEMORY_MB};

fn default_true() -> bool {
    true
}

fn default_memory_limit_mb() -> u64 {
    DEFAULT_SANDBOX_MEMORY_MB
}

fn default_max_processes() -> u32 {
    DEFAULT_SANDBOX_MAX_PROCESSES
}

fn has_control_chars(s: &str) -> bool {
    s.bytes().any(|b| b <= 0x1F || b == 0x7F)
}

fn validate_path(label: &str, value: &str) -> Result<()> {
    if value.is_empty() || has_control_chars(value) {
        return Err(Error::InvalidSandboxPolicy(format!(
            "Invalid {label}: {value:?}"
        )));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SandboxPolicy {
    pub package_name: PackageName,
    pub data_dir: String,
    pub cache_dir: String,
    pub read_only_paths: Vec<String>,
    pub extra_read_write_paths: Vec<String>,
    pub allow_network: bool,
    pub allow_jit: bool,
    pub memory_limit_mb: u64,
    pub max_processes: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SandboxPolicyRaw {
    package_name: PackageName,
    data_dir: String,
    cache_dir: String,
    #[serde(default)]
    read_only_paths: Vec<String>,
    #[serde(default)]
    extra_read_write_paths: Vec<String>,
    #[serde(default = "default_true")]
    allow_network: bool,
    #[serde(default = "default_true")]
    allow_jit: bool,
    #[serde(default = "default_memory_limit_mb")]
    memory_limit_mb: u64,
    #[serde(default = "default_max_processes")]
    max_processes: u32,
}

impl<'de> Deserialize<'de> for SandboxPolicy {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let raw = SandboxPolicyRaw::deserialize(deserializer)?;
        let policy = Self {
            package_name: raw.package_name,
            data_dir: raw.data_dir,
            cache_dir: raw.cache_dir,
            read_only_paths: raw.read_only_paths,
            extra_read_write_paths: raw.extra_read_write_paths,
            allow_network: raw.allow_network,
            allow_jit: raw.allow_jit,
            memory_limit_mb: raw.memory_limit_mb,
            max_processes: raw.max_processes,
        };
        policy.validate().map_err(de::Error::custom)?;
        Ok(policy)
    }
}

impl SandboxPolicy {
    pub fn new(package_name: PackageName, data_dir: String, cache_dir: String) -> Result<Self> {
        let policy = Self {
            package_name,
            data_dir,
            cache_dir,
            read_only_paths: Vec::new(),
            extra_read_write_paths: Vec::new(),
            allow_network: true,
            allow_jit: true,
            memory_limit_mb: DEFAULT_SANDBOX_MEMORY_MB,
            max_processes: DEFAULT_SANDBOX_MAX_PROCESSES,
        };
        policy.validate()?;
        Ok(policy)
    }

    pub fn validate(&self) -> Result<()> {
        validate_path("data_dir", &self.data_dir)?;
        validate_path("cache_dir", &self.cache_dir)?;
        for path in &self.read_only_paths {
            validate_path("read_only_path", path)?;
        }
        for path in &self.extra_read_write_paths {
            validate_path("extra_read_write_path", path)?;
        }
        if self.memory_limit_mb == 0 || self.memory_limit_mb.checked_mul(1024 * 1024).is_none() {
            return Err(Error::InvalidSandboxPolicy(format!(
                "memory_limit_mb must be positive and bounded: {}",
                self.memory_limit_mb
            )));
        }
        if self.max_processes == 0 {
            return Err(Error::InvalidSandboxPolicy(format!(
                "max_processes must be positive: {}",
                self.max_processes
            )));
        }
        Ok(())
    }
}
