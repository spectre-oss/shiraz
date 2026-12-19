// SPDX-License-Identifier: GPL-3.0-only
//! macOS `.app` plist/entitlements generators and `shiraz-macos-sidecar-v1` ZIP helper (`wasm32`-safe).

use std::io::{Cursor, Read, Write};

use serde::{Deserialize, Serialize};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::{PkgError, Result, clean_relative_path, property_escape, xml_escape};

/// Default minimum macOS version written to `LSMinimumSystemVersion`.
pub const DEFAULT_MIN_MACOS: &str = "15.0";
/// Canonical format identifier for Apple Silicon sidecar archives.
pub const SIDECAR_FORMAT: &str = "shiraz-macos-sidecar-v1";
const MAX_BASE_ENTRIES: usize = 4096;
const MAX_BASE_ENTRY_SIZE: u64 = 512 << 20;
const MAX_BASE_TOTAL_SIZE: u64 = 1024 << 20;

/// Configuration for generating a macOS `Contents/Info.plist`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacOsBundleConfig {
    pub name: String,
    pub bundle_id: String,
    pub executable_name: String,
    pub version: String,
    pub min_macos: String,
    pub icon_file: Option<String>,
    pub camera_usage: String,
    pub microphone_usage: String,
    pub location_usage: String,
}

impl MacOsBundleConfig {
    /// Construct a macOS bundle config with Shiraz's default privacy usage strings.
    pub fn new(
        name: impl Into<String>,
        bundle_id: impl Into<String>,
        executable_name: impl Into<String>,
        version: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            bundle_id: bundle_id.into(),
            executable_name: executable_name.into(),
            version: version.into(),
            min_macos: DEFAULT_MIN_MACOS.to_owned(),
            icon_file: None,
            camera_usage:
                "Shiraz provides camera access when an Android app requests the camera.".to_owned(),
            microphone_usage:
                "Shiraz provides microphone access when an Android app requests audio capture."
                    .to_owned(),
            location_usage:
                "Shiraz provides location updates when an Android app requests GPS or network location."
                    .to_owned(),
        }
    }
}

/// Entitlement flags rendered into a macOS codesign entitlements plist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacOsEntitlements {
    pub allow_jit: bool,
    pub disable_library_validation: bool,
    pub app_sandbox: bool,
    pub allow_network_client: bool,
    pub allow_user_selected_files: bool,
}

impl Default for MacOsEntitlements {
    fn default() -> Self {
        Self {
            allow_jit: true,
            disable_library_validation: false,
            app_sandbox: false,
            allow_network_client: true,
            allow_user_selected_files: true,
        }
    }
}

/// Manifest JSON written to `AppData/manifest.json` inside a `shiraz-macos-sidecar-v1` ZIP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacOsSidecarManifest {
    pub format: String,
    pub architecture: String,
    pub app_bundle_untouched: bool,
    pub package: String,
    pub label: String,
    pub activity: String,
    pub application: String,
    pub version: String,
    pub apk_sha256: String,
    pub native: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_abi: Option<String>,
    pub allow_network: bool,
    pub sandbox: bool,
}

/// Derive a safe bundle stem (max 64 chars) matching `go-wasm/macos_app.go`.
pub fn safe_bundle_stem(package: &str) -> String {
    let mut cleaned = String::with_capacity(package.len());
    let mut in_bad_run = false;
    for ch in package.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            if in_bad_run && !cleaned.is_empty() {
                cleaned.push('-');
            }
            cleaned.push(ch);
            in_bad_run = false;
        } else {
            in_bad_run = true;
        }
    }
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        return "shiraz-app".to_owned();
    }
    if trimmed.len() > 64 {
        trimmed[..64].to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Render a canonical macOS `Contents/Info.plist` XML document.
pub fn render_info_plist(cfg: &MacOsBundleConfig) -> Result<String> {
    if cfg.bundle_id.is_empty() || cfg.bundle_id.chars().any(char::is_whitespace) {
        return Err(PkgError::InvalidInput(format!(
            "invalid CFBundleIdentifier: {}",
            cfg.bundle_id
        )));
    }
    if cfg.executable_name.is_empty()
        || cfg.executable_name.contains('/')
        || cfg.executable_name.contains('\\')
    {
        return Err(PkgError::InvalidInput(format!(
            "invalid CFBundleExecutable: {}",
            cfg.executable_name
        )));
    }

    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n\
         \t<key>CFBundleDevelopmentRegion</key>\n\
         \t<string>en</string>\n\
         \t<key>CFBundleDisplayName</key>\n\
         \t<string>{name}</string>\n\
         \t<key>CFBundleExecutable</key>\n\
         \t<string>{exe}</string>\n\
         \t<key>CFBundleIdentifier</key>\n\
         \t<string>{bundle_id}</string>\n\
         \t<key>CFBundleInfoDictionaryVersion</key>\n\
         \t<string>6.0</string>\n\
         \t<key>CFBundleName</key>\n\
         \t<string>{name}</string>\n\
         \t<key>CFBundlePackageType</key>\n\
         \t<string>APPL</string>\n\
         \t<key>CFBundleShortVersionString</key>\n\
         \t<string>{version}</string>\n\
         \t<key>CFBundleVersion</key>\n\
         \t<string>{version}</string>\n\
         \t<key>LSMinimumSystemVersion</key>\n\
         \t<string>{min_macos}</string>\n\
         \t<key>NSHighResolutionCapable</key>\n\
         \t<true/>\n\
         \t<key>NSSupportsAutomaticGraphicsSwitching</key>\n\
         \t<true/>\n\
         \t<key>NSCameraUsageDescription</key>\n\
         \t<string>{camera}</string>\n\
         \t<key>NSMicrophoneUsageDescription</key>\n\
         \t<string>{mic}</string>\n\
         \t<key>NSLocationUsageDescription</key>\n\
         \t<string>{loc}</string>\n\
         \t<key>NSLocationWhenInUseUsageDescription</key>\n\
         \t<string>{loc}</string>\n",
        name = xml_escape(&cfg.name),
        exe = xml_escape(&cfg.executable_name),
        bundle_id = xml_escape(&cfg.bundle_id),
        version = xml_escape(&cfg.version),
        min_macos = xml_escape(&cfg.min_macos),
        camera = xml_escape(&cfg.camera_usage),
        mic = xml_escape(&cfg.microphone_usage),
        loc = xml_escape(&cfg.location_usage),
    );
    if let Some(icon) = &cfg.icon_file
        && !icon.is_empty()
    {
        out.push_str(&format!(
            "\t<key>CFBundleIconFile</key>\n\t<string>{}</string>\n",
            xml_escape(icon)
        ));
    }
    out.push_str("</dict>\n</plist>\n");
    Ok(out)
}

/// Render a canonical macOS codesign entitlements XML plist.
pub fn render_entitlements_plist(ent: &MacOsEntitlements) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n",
    );
    if ent.app_sandbox {
        out.push_str("\t<key>com.apple.security.app-sandbox</key>\n\t<true/>\n");
        if ent.allow_network_client {
            out.push_str("\t<key>com.apple.security.network.client</key>\n\t<true/>\n");
        }
        if ent.allow_user_selected_files {
            out.push_str(
                "\t<key>com.apple.security.files.user-selected.read-write</key>\n\t<true/>\n",
            );
        }
    }
    if ent.allow_jit {
        out.push_str("\t<key>com.apple.security.cs.allow-jit</key>\n\t<true/>\n");
    }
    if ent.disable_library_validation {
        out.push_str("\t<key>com.apple.security.cs.disable-library-validation</key>\n\t<true/>\n");
    }
    out.push_str("</dict>\n</plist>\n");
    out
}

/// Serialize a `MacOsSidecarManifest` as pretty-printed JSON with trailing newline.
pub fn build_sidecar_manifest_json(manifest: &MacOsSidecarManifest) -> Result<String> {
    let mut text = serde_json::to_string_pretty(manifest)?;
    text.push('\n');
    Ok(text)
}

/// Format `AppData/launch.properties` matching `go-wasm/macos_app.go`.
pub fn build_sidecar_launch_properties(manifest: &MacOsSidecarManifest) -> String {
    format!(
        "activity={}\nallow_network={}\naot=false\napplication={}\nnative={}\nnative_abi={}\npackage={}\nsandbox={}\nsha256={}\nversion={}\n",
        property_escape(&manifest.activity),
        manifest.allow_network,
        property_escape(&manifest.application),
        manifest.native,
        property_escape(manifest.native_abi.as_deref().unwrap_or("")),
        property_escape(&manifest.package),
        manifest.sandbox,
        property_escape(&manifest.apk_sha256),
        property_escape(&manifest.version),
    )
}

/// Build a `shiraz-macos-sidecar-v1` ZIP preserving every `Shiraz.app/` entry untouched.
pub fn assemble_macos_sidecar_zip(
    base_zip_bytes: &[u8],
    apk_bytes: &[u8],
    manifest: &MacOsSidecarManifest,
    application_properties: &str,
) -> Result<Vec<u8>> {
    if base_zip_bytes.len() < 4 || &base_zip_bytes[..2] != b"PK" {
        return Err(PkgError::InvalidArchive(
            "macOS base must be a ZIP archive containing Shiraz.app".to_owned(),
        ));
    }
    let mut base_zip = ZipArchive::new(Cursor::new(base_zip_bytes))?;
    if base_zip.is_empty() || base_zip.len() > MAX_BASE_ENTRIES {
        return Err(PkgError::SizeLimit(
            "macOS base archive entry count out of bounds".to_owned(),
        ));
    }

    let root_dir = format!("{}-Shiraz", safe_bundle_stem(&manifest.package));
    let mut out_buf = Vec::new();
    let mut writer = ZipWriter::new(Cursor::new(&mut out_buf));
    let mut found_info_plist = false;
    let mut copied_bytes = 0u64;

    for idx in 0..base_zip.len() {
        let mut entry = base_zip.by_index(idx)?;
        let is_dir = entry.is_dir();
        let raw_name = entry.name().to_owned();
        let clean = clean_relative_path(&raw_name)?;
        if clean != "Shiraz.app" && !clean.starts_with("Shiraz.app/") {
            return Err(PkgError::UnsafePath(
                "macOS base archive must contain only Shiraz.app/".to_owned(),
            ));
        }
        if clean == "Shiraz.app/Contents/Info.plist" {
            found_info_plist = true;
        }
        if entry.size() > MAX_BASE_ENTRY_SIZE {
            return Err(PkgError::SizeLimit(
                "macOS base archive entry exceeds size limit".to_owned(),
            ));
        }
        copied_bytes = copied_bytes.saturating_add(entry.size());
        if copied_bytes > MAX_BASE_TOTAL_SIZE {
            return Err(PkgError::SizeLimit(
                "macOS base archive exceeds size limit".to_owned(),
            ));
        }

        let mut dest_name = format!("{root_dir}/{clean}");
        if is_dir && !dest_name.ends_with('/') {
            dest_name.push('/');
        }
        let mut file_opts = SimpleFileOptions::default().compression_method(entry.compression());
        if let Some(mode) = entry.unix_mode() {
            file_opts = file_opts.unix_permissions(mode);
        }
        if is_dir {
            writer.add_directory(dest_name, file_opts)?;
        } else {
            writer.start_file(dest_name, file_opts)?;
            let mut buf = Vec::with_capacity(entry.size().min(1024 * 1024) as usize);
            entry.read_to_end(&mut buf)?;
            writer.write_all(&buf)?;
        }
    }

    if !found_info_plist {
        return Err(PkgError::InvalidArchive(
            "macOS base archive is missing Shiraz.app/Contents/Info.plist".to_owned(),
        ));
    }

    let launch_props = build_sidecar_launch_properties(manifest);
    let manifest_json = build_sidecar_manifest_json(manifest)?;
    let readme = format!(
        "Shiraz macOS Apple Silicon Sidecar Package\n\
         =========================================\n\n\
         Package: {} ({})\n\
         APK SHA-256: {}\n\n\
         Shiraz.app is included byte-for-byte untouched so its macOS code signature\n\
         and notarization ticket remain valid. The unmodified APK and launch metadata\n\
         live next to it under AppData/.\n",
        manifest.label, manifest.package, manifest.apk_sha256
    );

    let sidecar_opts = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o644);
    for (rel, data) in [
        ("AppData/original.apk", apk_bytes),
        ("AppData/launch.properties", launch_props.as_bytes()),
        (
            "AppData/application.properties",
            application_properties.as_bytes(),
        ),
        ("AppData/manifest.json", manifest_json.as_bytes()),
        ("README-macOS.txt", readme.as_bytes()),
    ] {
        writer.start_file(format!("{root_dir}/{rel}"), sidecar_opts)?;
        writer.write_all(data)?;
    }
    writer.finish()?;
    Ok(out_buf)
}
