// SPDX-License-Identifier: GPL-3.0-only
//! Bounded app launch settings shared by the host and its private worker.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, de};

use crate::error::{Error, Result};
use crate::limits::{
    DEFAULT_LAUNCH_HEIGHT, DEFAULT_LAUNCH_WIDTH, MAX_LAUNCH_DIM, MAX_LAUNCH_FRAMES,
    MAX_LAUNCH_PIXELS, MAX_LAUNCH_TIMEOUT, MIN_LAUNCH_DIM,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum LogLevel {
    Verbose,
    Debug,
    #[default]
    Info,
    Warn,
    Error,
    Assert,
    Silent,
}

impl LogLevel {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "VERBOSE" => Ok(Self::Verbose),
            "DEBUG" => Ok(Self::Debug),
            "INFO" => Ok(Self::Info),
            "WARN" => Ok(Self::Warn),
            "ERROR" => Ok(Self::Error),
            "ASSERT" => Ok(Self::Assert),
            "SILENT" => Ok(Self::Silent),
            _ => Err(Error::InvalidLaunchSettings(format!(
                "Invalid launch log level: {raw}"
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Verbose => "VERBOSE",
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
            Self::Assert => "ASSERT",
            Self::Silent => "SILENT",
        }
    }
}

impl fmt::Display for LogLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for LogLevel {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

/// Checks POSIX normalized absolute path syntax without filesystem access (`wasm32`-safe).
///
/// Matches Python `os.path.isabs(p) and os.path.normpath(p) == p and '\0' not in p`:
/// rejects empty strings, NUL bytes, relative paths, trailing `/` (other than `"/"` and `"//"`),
/// 3+ leading slashes (`"///foo"`), interior empty segments (`//`), `.` segments, and `..` segments,
/// while preserving exactly two leading slashes (`"//"` and `"//foo"`).
pub fn is_normalized_abs_path(path: &str) -> bool {
    if !path.starts_with('/') || path.contains('\0') {
        return false;
    }
    if path == "/" || path == "//" {
        return true;
    }
    if path.ends_with('/') {
        return false;
    }
    let rest = if path.starts_with("//") && !path.starts_with("///") {
        &path[2..]
    } else {
        &path[1..]
    };
    for seg in rest.split('/') {
        if seg.is_empty() || seg == "." || seg == ".." {
            return false;
        }
    }
    true
}

fn posix_dirname(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) => "/",
        Some(1) if path.starts_with("//") && !path.starts_with("///") => "//",
        Some(idx) => &path[..idx],
        None => "",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EmbedPaths {
    pub input: String,
    pub frame: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmbedPathsRaw {
    input: String,
    frame: String,
}

impl<'de> Deserialize<'de> for EmbedPaths {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let raw = EmbedPathsRaw::deserialize(deserializer)?;
        let embed = Self {
            input: raw.input,
            frame: raw.frame,
        };
        embed.validate().map_err(de::Error::custom)?;
        Ok(embed)
    }
}

impl EmbedPaths {
    pub fn validate(&self) -> Result<()> {
        if !is_normalized_abs_path(&self.input) || !is_normalized_abs_path(&self.frame) {
            return Err(Error::InvalidLaunchSettings(
                "Embed paths must be normalized absolute paths".to_owned(),
            ));
        }
        if self.input == self.frame || posix_dirname(&self.input) != posix_dirname(&self.frame) {
            return Err(Error::InvalidLaunchSettings(
                "Embed paths must be distinct files in one directory".to_owned(),
            ));
        }
        Ok(())
    }
}

fn default_width() -> u32 {
    DEFAULT_LAUNCH_WIDTH
}

fn default_height() -> u32 {
    DEFAULT_LAUNCH_HEIGHT
}

fn default_allow_network() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LaunchSettings {
    pub width: u32,
    pub height: u32,
    pub log_level: LogLevel,
    pub timeout: Option<i32>,
    pub native_code: bool,
    pub sandbox: bool,
    pub allow_network: bool,
    pub embed: Option<EmbedPaths>,
    pub frames: Option<u32>,
    pub snapshot: Option<String>,
    pub device_profile: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LaunchSettingsRaw {
    #[serde(default = "default_width")]
    width: u32,
    #[serde(default = "default_height")]
    height: u32,
    #[serde(default)]
    log_level: LogLevel,
    #[serde(default)]
    timeout: Option<i32>,
    #[serde(default)]
    native_code: bool,
    #[serde(default)]
    sandbox: bool,
    #[serde(default = "default_allow_network")]
    allow_network: bool,
    #[serde(default)]
    embed: Option<EmbedPaths>,
    #[serde(default)]
    frames: Option<u32>,
    #[serde(default)]
    snapshot: Option<String>,
    #[serde(default)]
    device_profile: Option<String>,
}

impl<'de> Deserialize<'de> for LaunchSettings {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let raw = LaunchSettingsRaw::deserialize(deserializer)?;
        let settings = Self {
            width: raw.width,
            height: raw.height,
            log_level: raw.log_level,
            timeout: raw.timeout,
            native_code: raw.native_code,
            sandbox: raw.sandbox,
            allow_network: raw.allow_network,
            embed: raw.embed,
            frames: raw.frames,
            snapshot: raw.snapshot,
            device_profile: raw.device_profile,
        };
        settings.validate().map_err(de::Error::custom)?;
        Ok(settings)
    }
}

impl Default for LaunchSettings {
    fn default() -> Self {
        Self {
            width: DEFAULT_LAUNCH_WIDTH,
            height: DEFAULT_LAUNCH_HEIGHT,
            log_level: LogLevel::Info,
            timeout: None,
            native_code: false,
            sandbox: false,
            allow_network: true,
            embed: None,
            frames: None,
            snapshot: None,
            device_profile: None,
        }
    }
}

impl LaunchSettings {
    pub fn validate(&self) -> Result<()> {
        if !(MIN_LAUNCH_DIM..=MAX_LAUNCH_DIM).contains(&self.width)
            || !(MIN_LAUNCH_DIM..=MAX_LAUNCH_DIM).contains(&self.height)
            || (self.width as u64) * (self.height as u64) > MAX_LAUNCH_PIXELS
        {
            return Err(Error::InvalidLaunchSettings(
                "Invalid launch dimensions".to_owned(),
            ));
        }
        if let Some(timeout) = self.timeout
            && !(1..=MAX_LAUNCH_TIMEOUT).contains(&timeout)
        {
            return Err(Error::InvalidLaunchSettings(
                "Invalid launch timeout".to_owned(),
            ));
        }
        if !self.allow_network && !self.sandbox {
            return Err(Error::InvalidLaunchSettings(
                "Disabling network requires sandbox=True".to_owned(),
            ));
        }
        if let Some(frames) = self.frames
            && !(1..=MAX_LAUNCH_FRAMES).contains(&frames)
        {
            return Err(Error::InvalidLaunchSettings(
                "Invalid launch frame limit".to_owned(),
            ));
        }
        if let Some(path) = &self.snapshot
            && !is_normalized_abs_path(path)
        {
            return Err(Error::InvalidLaunchSettings(
                "Invalid launch snapshot path".to_owned(),
            ));
        }
        if let Some(path) = &self.device_profile
            && !is_normalized_abs_path(path)
        {
            return Err(Error::InvalidLaunchSettings(
                "Invalid launch device_profile path".to_owned(),
            ));
        }
        if let Some(embed) = &self.embed {
            embed.validate()?;
        }
        Ok(())
    }

    pub fn from_json_str(raw: &str) -> Result<Self> {
        let value: serde_json::Value = serde_json::from_str(raw)
            .map_err(|err| Error::InvalidLaunchSettings(err.to_string()))?;
        normalize_settings(Some(&value))
    }
}

/// Validates and normalizes launch settings from an optional JSON value, matching
/// `launch_settings.py:normalize_settings`.
pub fn normalize_settings(value: Option<&serde_json::Value>) -> Result<LaunchSettings> {
    let settings = match value {
        None | Some(serde_json::Value::Null) => LaunchSettings::default(),
        Some(obj @ serde_json::Value::Object(_)) => {
            serde_json::from_value::<LaunchSettings>(obj.clone())
                .map_err(|err| Error::InvalidLaunchSettings(err.to_string()))?
        }
        Some(_) => {
            return Err(Error::InvalidLaunchSettings(
                "Invalid launch settings".to_owned(),
            ));
        }
    };
    settings.validate()?;
    Ok(settings)
}
