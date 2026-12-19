// SPDX-License-Identifier: GPL-3.0-only
//! Windows portable / MSIX `AppxManifest.xml`, version normalizer, and `shiraz-manifest.json` (`wasm32`-safe).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{PkgError, Result, xml_escape};

const SYSTEM_DLLS: &[&str] = &[
    "advapi32.dll",
    "avrt.dll",
    "bcrypt.dll",
    "comctl32.dll",
    "comdlg32.dll",
    "crypt32.dll",
    "d3d11.dll",
    "d3d12.dll",
    "dbghelp.dll",
    "dwmapi.dll",
    "dwrite.dll",
    "dxgi.dll",
    "gdi32.dll",
    "imm32.dll",
    "iphlpapi.dll",
    "kernel32.dll",
    "kernelbase.dll",
    "mf.dll",
    "mfplat.dll",
    "mfreadwrite.dll",
    "mfuuid.dll",
    "mmdevapi.dll",
    "msvcrt.dll",
    "ntdll.dll",
    "ole32.dll",
    "oleaut32.dll",
    "opengl32.dll",
    "propsys.dll",
    "psapi.dll",
    "rpcrt4.dll",
    "secur32.dll",
    "setupapi.dll",
    "shell32.dll",
    "shlwapi.dll",
    "ucrtbase.dll",
    "user32.dll",
    "userenv.dll",
    "uxtheme.dll",
    "version.dll",
    "vulkan-1.dll",
    "winhttp.dll",
    "winmm.dll",
    "ws2_32.dll",
    "wsock32.dll",
];

/// Configuration for generating a Windows MSIX `AppxManifest.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsMsixConfig {
    pub name: String,
    pub identity_name: String,
    pub publisher: String,
    pub version: String,
    pub executable: String,
    pub architecture: String,
    pub has_icon: bool,
}

impl WindowsMsixConfig {
    /// Construct a default MSIX config matching `scripts/build_windows_app.py`.
    pub fn new(
        name: impl Into<String>,
        identity_name: impl Into<String>,
        publisher: impl Into<String>,
        version: impl Into<String>,
        executable: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            identity_name: identity_name.into(),
            publisher: publisher.into(),
            version: version.into(),
            executable: executable.into(),
            architecture: "x64".to_owned(),
            has_icon: false,
        }
    }
}

/// Portable Windows bundle inventory written to `shiraz-manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowsManifestJson {
    pub name: String,
    pub identity: String,
    pub version: String,
    pub msix_version: String,
    pub architecture: String,
    pub executable: String,
    pub bundled_dlls: Vec<String>,
    pub unresolved_dlls: Vec<String>,
    pub files: BTreeMap<String, String>,
}

/// True when `name` is a Windows-supplied system DLL or API set forwarder.
pub fn is_system_dll(name: &str) -> bool {
    let base = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    SYSTEM_DLLS.contains(&base.as_str())
        || base.starts_with("api-ms-win-")
        || base.starts_with("ext-ms-win-")
}

/// Convert semantic version `X.Y.Z` (or `X.Y.Z.W`) into canonical 4-part MSIX version `X.Y.Z.W`.
pub fn normalize_msix_version(version: &str) -> Result<String> {
    let trimmed = version.trim();
    let mut parts = trimmed.split('.');
    let Some(major_raw) = parts.next() else {
        return Err(PkgError::InvalidInput(format!(
            "invalid version string for Windows manifest: {version}"
        )));
    };
    let Some(minor_raw) = parts.next() else {
        return Err(PkgError::InvalidInput(format!(
            "invalid version string for Windows manifest: {version}"
        )));
    };
    let Some(patch_raw) = parts.next() else {
        return Err(PkgError::InvalidInput(format!(
            "invalid version string for Windows manifest: {version}"
        )));
    };
    let build_raw = parts.next();

    let parse_leading_digits = |s: &str| -> Result<u32> {
        let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            return Err(PkgError::InvalidInput(format!(
                "invalid version string for Windows manifest: {version}"
            )));
        }
        digits.parse::<u32>().map_err(|_| {
            PkgError::InvalidInput(format!(
                "version component overflows u32 in Windows manifest: {version}"
            ))
        })
    };

    let major = if major_raw.bytes().all(|b| b.is_ascii_digit()) {
        parse_leading_digits(major_raw)?
    } else {
        return Err(PkgError::InvalidInput(format!(
            "invalid version string for Windows manifest: {version}"
        )));
    };
    let minor = if minor_raw.bytes().all(|b| b.is_ascii_digit()) {
        parse_leading_digits(minor_raw)?
    } else {
        return Err(PkgError::InvalidInput(format!(
            "invalid version string for Windows manifest: {version}"
        )));
    };
    let (patch, build) = match build_raw {
        Some(b) => {
            if !patch_raw.bytes().all(|x| x.is_ascii_digit()) {
                return Err(PkgError::InvalidInput(format!(
                    "invalid version string for Windows manifest: {version}"
                )));
            }
            (parse_leading_digits(patch_raw)?, parse_leading_digits(b)?)
        }
        None => (parse_leading_digits(patch_raw)?, 0),
    };
    Ok(format!("{major}.{minor}.{patch}.{build}"))
}

/// Render an MSIX `AppxManifest.xml` matching `scripts/build_windows_app.py`.
pub fn render_appx_manifest(cfg: &WindowsMsixConfig) -> Result<String> {
    let msix_version = normalize_msix_version(&cfg.version)?;
    if cfg.architecture != "x64" && cfg.architecture != "arm64" {
        return Err(PkgError::UnsupportedArchitecture(format!(
            "unsupported Windows MSIX architecture: {}",
            cfg.architecture
        )));
    }
    let logo = if cfg.has_icon {
        "Assets\\Shiraz.ico"
    } else {
        "Assets\\Logo.png"
    };
    Ok(format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <Package xmlns=\"http://schemas.microsoft.com/appx/manifest/foundation/windows10\" \
         xmlns:uap=\"http://schemas.microsoft.com/appx/manifest/uap/windows10\" \
         xmlns:rescap=\"http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities\">\n\
         \x20 <Identity Name=\"{identity}\" Publisher=\"{publisher}\" Version=\"{msix_version}\" ProcessorArchitecture=\"{arch}\" />\n\
         \x20 <Properties>\n\
         \x20   <DisplayName>{name}</DisplayName>\n\
         \x20   <PublisherDisplayName>Shiraz</PublisherDisplayName>\n\
         \x20   <Logo>{logo}</Logo>\n\
         \x20 </Properties>\n\
         \x20 <Dependencies>\n\
         \x20   <TargetDeviceFamily Name=\"Windows.Desktop\" MinVersion=\"10.0.19041.0\" MaxVersionTested=\"10.0.26100.0\" />\n\
         \x20 </Dependencies>\n\
         \x20 <Applications>\n\
         \x20   <Application Id=\"Shiraz\" Executable=\"{exe}\" EntryPoint=\"Windows.FullTrustApplication\">\n\
         \x20     <uap:VisualElements DisplayName=\"{name}\" Description=\"Shiraz native Android application host for Windows\" BackgroundColor=\"transparent\" Square150x150Logo=\"{logo}\" Square44x44Logo=\"{logo}\" />\n\
         \x20   </Application>\n\
         \x20 </Applications>\n\
         \x20 <Capabilities>\n\
         \x20   <Capability Name=\"internetClient\" />\n\
         \x20   <rescap:Capability Name=\"runFullTrust\" />\n\
         \x20   <DeviceCapability Name=\"location\" />\n\
         \x20   <DeviceCapability Name=\"microphone\" />\n\
         \x20   <DeviceCapability Name=\"webcam\" />\n\
         \x20 </Capabilities>\n\
         </Package>\n",
        identity = xml_escape(&cfg.identity_name),
        publisher = xml_escape(&cfg.publisher),
        arch = xml_escape(&cfg.architecture),
        name = xml_escape(&cfg.name),
        exe = xml_escape(&cfg.executable),
    ))
}

/// Serialize a `WindowsManifestJson` with sorted keys and trailing newline.
pub fn render_shiraz_manifest_json(manifest: &WindowsManifestJson) -> Result<String> {
    let value = serde_json::to_value(manifest)?;
    let mut text = serde_json::to_string_pretty(&value)?;
    text.push('\n');
    Ok(text)
}
