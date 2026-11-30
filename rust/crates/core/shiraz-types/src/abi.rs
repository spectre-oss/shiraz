// SPDX-License-Identifier: GPL-3.0-only
//! Host OS, Android ABI mapping, and page-alignment policy (`wasm32`-safe).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostOs {
    Linux,
    Darwin,
    Windows,
}

impl HostOs {
    pub fn parse(system: &str) -> Result<Self> {
        let raw = system.trim().to_ascii_lowercase();
        if raw == "linux" {
            Ok(Self::Linux)
        } else if matches!(raw.as_str(), "darwin" | "macos" | "mac os x") {
            Ok(Self::Darwin)
        } else if raw.starts_with("win")
            || raw.starts_with("msys")
            || raw.starts_with("mingw")
            || raw.starts_with("cygwin")
        {
            Ok(Self::Windows)
        } else {
            Err(Error::UnsupportedHostOs(system.to_owned()))
        }
    }

    pub fn current() -> Option<Self> {
        Self::parse(std::env::consts::OS).ok()
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Darwin => "darwin",
            Self::Windows => "windows",
        }
    }

    pub fn host_tag(self) -> &'static str {
        match self {
            Self::Linux => "linux-x86",
            Self::Darwin => "darwin-x86",
            Self::Windows => "windows-x86",
        }
    }
}

impl fmt::Display for HostOs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for HostOs {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Abi {
    #[serde(rename = "x86_64")]
    X86_64,
    #[serde(rename = "arm64-v8a")]
    Arm64V8a,
}

impl Abi {
    pub fn from_host_machine(machine: &str) -> Option<Self> {
        match machine.trim().to_ascii_lowercase().as_str() {
            "x86_64" | "amd64" | "x64" => Some(Self::X86_64),
            "aarch64" | "arm64" => Some(Self::Arm64V8a),
            _ => None,
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim() {
            "x86_64" => Ok(Self::X86_64),
            "arm64-v8a" => Ok(Self::Arm64V8a),
            _ => Err(Error::UnsupportedAbi(raw.to_owned())),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Arm64V8a => "arm64-v8a",
        }
    }

    pub fn art_isa(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Arm64V8a => "arm64",
        }
    }

    pub fn elf_machine(self) -> u16 {
        match self {
            Self::X86_64 => 62,
            Self::Arm64V8a => 183,
        }
    }
}

impl fmt::Display for Abi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Abi {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

pub fn native_abi(machine: Option<&str>) -> Option<Abi> {
    let raw = machine.unwrap_or(std::env::consts::ARCH);
    Abi::from_host_machine(raw)
}

pub fn supports_native_abis(abis: &[&str], machine: Option<&str>) -> bool {
    if abis.is_empty() {
        return true;
    }
    let Some(native) = native_abi(machine) else {
        return false;
    };
    abis.contains(&native.as_str())
}

pub fn default_host_page_size(os: HostOs, abi: Option<Abi>) -> usize {
    if os == HostOs::Darwin && abi == Some(Abi::Arm64V8a) {
        16_384
    } else {
        4_096
    }
}

pub fn elf_needs_copy_load(p_align: Option<u64>, page_size: usize) -> Result<bool> {
    if page_size == 0 {
        return Err(Error::InvalidPageSize("0".to_owned()));
    }
    Ok(match p_align {
        None | Some(0) => true,
        Some(align) => align < page_size as u64,
    })
}
