// SPDX-License-Identifier: GPL-3.0-only
//! Validated domain identifiers (`PackageName`, `ComponentName`, `ProcessName`, `Sha256`, `LaunchId`, `Uid`).

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::error::{Error, Result};
use crate::limits::{LAUNCH_ID_HEX_LEN, MAX_NAME_LEN, SHA256_HEX_LEN, UID_MAX, UID_MIN};

#[inline]
fn is_java_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

#[inline]
fn is_java_ident_part(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

/// Validates Java/Android `NAME` (`[A-Za-z_$][A-Za-z0-9_$]*(?:\.[A-Za-z_$][A-Za-z0-9_$]*)*`)
/// with length `1..=1024`.
pub fn is_valid_java_name(s: &str) -> bool {
    if s.is_empty() || s.len() > MAX_NAME_LEN || !s.is_ascii() {
        return false;
    }
    for segment in s.as_bytes().split(|&b| b == b'.') {
        let Some((&first, rest)) = segment.split_first() else {
            return false;
        };
        if !is_java_ident_start(first) || !rest.iter().copied().all(is_java_ident_part) {
            return false;
        }
    }
    true
}

/// Validates strict Android package name (`^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z][A-Za-z0-9_]*)+$`)
/// with length `<= 1024`.
pub fn is_valid_package_name(s: &str) -> bool {
    if s.is_empty() || s.len() > MAX_NAME_LEN || !s.is_ascii() {
        return false;
    }
    let mut segments = 0usize;
    for segment in s.as_bytes().split(|&b| b == b'.') {
        let Some((&first, rest)) = segment.split_first() else {
            return false;
        };
        if !first.is_ascii_alphabetic()
            || !rest
                .iter()
                .copied()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return false;
        }
        segments += 1;
    }
    segments >= 2
}

#[inline]
fn is_lower_hex(s: &str, expected_len: usize) -> bool {
    s.len() == expected_len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PackageName(String);

impl PackageName {
    pub fn parse(raw: &str) -> Result<Self> {
        if !is_valid_package_name(raw) {
            return Err(Error::InvalidPackageName(raw.to_owned()));
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl fmt::Display for PackageName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for PackageName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl FromStr for PackageName {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

impl Serialize for PackageName {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for PackageName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ComponentName(String);

impl ComponentName {
    pub fn parse(raw: &str) -> Result<Self> {
        if !is_valid_java_name(raw) {
            return Err(Error::InvalidComponentName(raw.to_owned()));
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn qualify(package: &PackageName, raw: &str) -> Result<Self> {
        Self::qualify_with_str(package.as_str(), raw)
    }

    pub fn qualify_with_str(package: &str, raw: &str) -> Result<Self> {
        if !is_valid_java_name(package) || raw.is_empty() {
            return Err(Error::InvalidComponentName(raw.to_owned()));
        }
        let qualified = if raw.starts_with('.') {
            format!("{package}{raw}")
        } else if !raw.contains('.') {
            format!("{package}.{raw}")
        } else {
            raw.to_owned()
        };
        Self::parse(&qualified)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl fmt::Display for ComponentName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for ComponentName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl FromStr for ComponentName {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

impl Serialize for ComponentName {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ComponentName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProcessName(String);

impl ProcessName {
    /// Normalize a declared Android process name matching `runtime.py:normalize_process_name`.
    pub fn normalize(package: &str, raw: &str) -> Result<Self> {
        if !is_valid_java_name(package) || raw.is_empty() || raw.len() > MAX_NAME_LEN {
            return Err(Error::InvalidProcessName(raw.to_owned()));
        }
        let normalized = if raw.starts_with(':') {
            format!("{package}{raw}")
        } else {
            raw.to_owned()
        };
        if normalized.len() > MAX_NAME_LEN {
            return Err(Error::InvalidProcessName(raw.to_owned()));
        }
        let colon_prefix = format!("{package}:");
        let suffix = normalized
            .strip_prefix(&colon_prefix)
            .unwrap_or(&normalized);
        if !is_valid_java_name(suffix) {
            return Err(Error::InvalidProcessName(raw.to_owned()));
        }
        Ok(Self(normalized))
    }

    pub fn parse(raw: &str) -> Result<Self> {
        if raw.is_empty() || raw.len() > MAX_NAME_LEN {
            return Err(Error::InvalidProcessName(raw.to_owned()));
        }
        if let Some((pkg, suffix)) = raw.split_once(':') {
            if !is_valid_java_name(pkg) || !is_valid_java_name(suffix) {
                return Err(Error::InvalidProcessName(raw.to_owned()));
            }
        } else if !is_valid_java_name(raw) {
            return Err(Error::InvalidProcessName(raw.to_owned()));
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl fmt::Display for ProcessName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for ProcessName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Serialize for ProcessName {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for ProcessName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Sha256(String);

impl Sha256 {
    pub fn parse(raw: &str) -> Result<Self> {
        if !is_lower_hex(raw, SHA256_HEX_LEN) {
            return Err(Error::InvalidSha256(raw.to_owned()));
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(SHA256_HEX_LEN);
        for b in bytes {
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
        Self(out)
    }

    pub fn to_bytes(&self) -> [u8; 32] {
        let mut out = [0u8; 32];
        let raw = self.0.as_bytes();
        for (i, slot) in out.iter_mut().enumerate() {
            let hi = hex_nibble(raw[i * 2]);
            let lo = hex_nibble(raw[i * 2 + 1]);
            *slot = (hi << 4) | lo;
        }
        out
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

#[inline]
fn hex_nibble(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        _ => 0,
    }
}

impl fmt::Display for Sha256 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for Sha256 {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl FromStr for Sha256 {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

impl Serialize for Sha256 {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Sha256 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LaunchId(String);

impl LaunchId {
    pub fn parse(raw: &str) -> Result<Self> {
        if !is_lower_hex(raw, LAUNCH_ID_HEX_LEN) {
            return Err(Error::InvalidLaunchId(raw.to_owned()));
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn into_inner(self) -> String {
        self.0
    }
}

impl fmt::Display for LaunchId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for LaunchId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl FromStr for LaunchId {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

impl Serialize for LaunchId {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for LaunchId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Uid(u32);

impl Uid {
    pub const MIN: u32 = UID_MIN;
    pub const MAX: u32 = UID_MAX;

    pub fn new(raw: u32) -> Result<Self> {
        if !(UID_MIN..=UID_MAX).contains(&raw) {
            return Err(Error::InvalidUid(format!("{raw}")));
        }
        Ok(Self(raw))
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

impl fmt::Display for Uid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl Serialize for Uid {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_u32(self.0)
    }
}

impl<'de> Deserialize<'de> for Uid {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let raw = u32::deserialize(deserializer)?;
        Self::new(raw).map_err(de::Error::custom)
    }
}
