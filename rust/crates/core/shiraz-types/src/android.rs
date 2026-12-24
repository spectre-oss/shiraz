// SPDX-License-Identifier: GPL-3.0-only
//! Android compatibility boundaries for package management and execution.

/// Android 12L (S_V2). Used by Rust package resources and native services.
pub const API_LEVEL: u16 = 32;

/// The separate managed framework currently returns 28 from Build.VERSION.SDK_INT.
/// Installing a package does not imply the managed runtime can launch it.
pub const ART_FRAMEWORK_API: u16 = 28;

/// Android 12 made component exports and PendingIntent mutability explicit.
/// Android defaults targetSdkVersion to minSdkVersion, then to API 1.
/// Unknown preview targets must not silently get legacy permissions.
pub fn requires_explicit_flags(target: Option<&str>, minimum: Option<&str>) -> bool {
    let effective = target.filter(|s| !s.is_empty()).or(minimum);
    !supports_min_sdk(effective, 30)
}

/// Android release profiles accept decimal SDK levels, never preview codenames.
pub fn supports_min_sdk(minimum: Option<&str>, level: u16) -> bool {
    match minimum {
        None | Some("") => true,
        Some(value) => {
            value.bytes().all(|b| b.is_ascii_digit())
                && value.parse::<u16>().is_ok_and(|min| min <= level)
        }
    }
}

/// Runtime package/resource API. This is separate from the app's target SDK.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(try_from = "u16", into = "u16")]
pub struct SdkLevel(u16);

impl SdkLevel {
    pub const ENV: &'static str = "SHIRAZ_USE_SDK";

    pub const fn level(self) -> u16 {
        self.0
    }

    /// Select a native host profile without changing Android's targetSdkVersion.
    pub fn from_environment() -> Self {
        std::env::var(Self::ENV)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or_default()
    }

    pub fn supports(self, minimum: Option<&str>) -> bool {
        supports_min_sdk(minimum, self.0)
    }
}

impl Default for SdkLevel {
    fn default() -> Self {
        Self(API_LEVEL)
    }
}

impl TryFrom<u16> for SdkLevel {
    type Error = &'static str;

    fn try_from(level: u16) -> Result<Self, Self::Error> {
        match level {
            27..=33 => Ok(Self(level)),
            _ => Err("expected Android SDK level 27 through 33"),
        }
    }
}

impl From<SdkLevel> for u16 {
    fn from(sdk: SdkLevel) -> Self {
        sdk.level()
    }
}

impl std::str::FromStr for SdkLevel {
    type Err = &'static str;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        if raw.len() != 2 || !raw.bytes().all(|b| b.is_ascii_digit()) {
            return Err("expected Android SDK level 27 through 33");
        }
        Self::try_from(
            raw.parse::<u16>()
                .map_err(|_| "invalid Android SDK level")?,
        )
    }
}

impl std::fmt::Display for SdkLevel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_defaults_to_minimum() {
        assert!(!requires_explicit_flags(None, None));
        assert!(!requires_explicit_flags(Some("30"), Some("28")));
        assert!(requires_explicit_flags(Some("31"), Some("21")));
        assert!(requires_explicit_flags(None, Some("32")));
        assert!(requires_explicit_flags(Some("S"), Some("21")));
    }

    #[test]
    fn release_sdk_boundaries() {
        for minimum in [None, Some(""), Some("28"), Some("31"), Some("32")] {
            assert!(supports_min_sdk(minimum, API_LEVEL));
        }
        for minimum in ["33", "S", "+32", " 32", "32.0", "65536", "4294967296"] {
            assert!(!supports_min_sdk(Some(minimum), API_LEVEL));
        }
        assert!(supports_min_sdk(Some("28"), ART_FRAMEWORK_API));
        assert!(!supports_min_sdk(Some("32"), ART_FRAMEWORK_API));
    }
}
