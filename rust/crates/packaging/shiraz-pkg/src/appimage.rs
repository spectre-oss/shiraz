// SPDX-License-Identifier: GPL-3.0-only
//! AppImage (`SHIRAZ01`) footer codec, overlay assembler, Digitalis metadata, and `liblog.so` guard.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read, Write};
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;

use flate2::Compression;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use shiraz_apk::{application_metadata_from_reader, inspect_apk_bytes};
use shiraz_types::is_valid_java_name;
use zip::ZipArchive;

use crate::{
    PkgError, Result, clean_relative_path, constant_time_eq_32, hex_lower, is_valid_elf_so,
    is_valid_native_so_name, is_valid_semver, property_escape, sha256_bytes,
};

/// Byte length of the trailing `SHIRAZ01` footer appended to an AppImage.
pub const FOOTER_LEN: usize = 48;
/// Magic trailer bytes identifying an appended `SHIRAZ01` overlay payload.
pub const FOOTER_MAGIC: &[u8; 8] = b"SHIRAZ01";
/// Maximum permitted `SHIRAZ01` overlay payload size (1 GiB).
pub const MAX_PAYLOAD_SIZE: u64 = 1 << 30;
/// Maximum permitted single native `.so` entry size (256 MiB).
pub const MAX_NATIVE_ENTRY_SIZE: u64 = 256 << 20;
/// Maximum permitted total native payload size (512 MiB).
pub const MAX_NATIVE_TOTAL_SIZE: u64 = 512 << 20;
/// Maximum number of native `.so` libraries extracted from an APK.
pub const MAX_NATIVE_COUNT: usize = 64;

/// Core Shiraz runtime libraries bundled into an AppImage.
pub const RUNTIME_LIBS: &[&str] = &[
    "jnigraphics",
    "shiraz-android-fonts",
    "shiraz-android-process",
    "android",
    "shiraz-jni",
    "shiraz-host",
    "shiraz-text",
    "shiraz-path",
    "shiraz-image",
    "shiraz-gpu",
    "shiraz-gles1",
    "shiraz-gles2",
    "shiraz-bitmap",
    "shiraz-resources",
    "shiraz-sqlite",
    "shiraz-audio",
    "shiraz-capture",
    "shiraz-playback",
    "shiraz-speech",
    "shiraz-notifications",
    "shiraz-location",
    "shiraz-trust",
];

/// Required Digitalis (Berberis ARM64-on-x86_64) bridge shared libraries.
pub const DIGITALIS_REQUIRED_LIBS: &[&str] = &[
    "libberberis_arm64.so",
    "libberberis_proxy_libc.so",
    "libberberis_proxy_libm.so",
];

/// Host display/GL SONAMEs bundled into portable Linux AppImages.
pub const DISPLAY_LIBS: &[&str] = &[
    "libwayland-client.so.0",
    "libwayland-egl.so.1",
    "libwayland-cursor.so.0",
    "libxkbcommon.so.0",
    "libX11.so.6",
    "libXext.so.6",
    "libXcursor.so.1",
    "libXi.so.6",
    "libXfixes.so.3",
    "libXrandr.so.2",
    "libudev.so.1",
    "libGL.so.1",
    "libEGL.so.1",
    "libGLESv2.so.2",
];

/// Parsed metadata from a 48-byte `SHIRAZ01` footer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Shiraz01Footer {
    pub sha256: [u8; 32],
    pub sha256_hex: String,
    pub payload_size: u64,
    pub payload_offset: u64,
    pub file_size: u64,
}

/// Digitalis library provenance record embedded in `bundle.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DigitalisLibEntry {
    pub name: String,
    pub path: String,
    pub sha256: String,
}

/// Digitalis bridge metadata embedded in `bundle.json` when `--digitalis` is enabled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DigitalisMetadata {
    pub enabled: bool,
    pub guest_abi: String,
    pub bridge: String,
    pub libraries: Vec<DigitalisLibEntry>,
}

impl DigitalisMetadata {
    /// Construct the default Digitalis ARM64-on-x86_64 metadata record.
    pub fn default_arm64(libraries: Vec<DigitalisLibEntry>) -> Self {
        Self {
            enabled: true,
            guest_abi: "arm64-v8a".to_owned(),
            bridge: "usr/lib/digitalis/libberberis_arm64.so".to_owned(),
            libraries,
        }
    }
}

/// AppImage launch/bundle metadata synthesized for an APK overlay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppImageMetadata {
    pub package: String,
    pub application: String,
    pub activity: String,
    pub version: String,
    pub apk_version: Option<String>,
    pub apk_sha256: String,
    pub architecture: String,
    pub native: bool,
    pub native_abi: String,
    pub digitalis: bool,
    pub aot: bool,
    pub title: String,
    pub application_properties: String,
}

/// Options controlling AppImage assembly from a base image and APK.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppImageBuildOptions {
    pub architecture: String,
    pub version: String,
    pub name: Option<String>,
    pub digitalis: bool,
}

impl Default for AppImageBuildOptions {
    fn default() -> Self {
        Self {
            architecture: "x86_64".to_owned(),
            version: "0.1.0".to_owned(),
            name: None,
            digitalis: false,
        }
    }
}

/// Return the bundled CPU and Shiraz version without executing the base.
/// The suffix is a compatibility check. It conveys no trust in the image.
pub fn rust_base_identity(bytes: &[u8]) -> Result<Option<(&str, &str)>> {
    const MARKER: &[u8] = b"\0SHIRAZ-RUST-BASE-1 ";
    let tail = &bytes[bytes.len().saturating_sub(128)..];
    if tail.ends_with(FOOTER_MAGIC) {
        return Err(PkgError::InvalidInput(
            "expected an empty base, found an assembled AppImage".into(),
        ));
    }
    let Some(offset) = tail.windows(MARKER.len()).rposition(|w| w == MARKER) else {
        return Ok(None);
    };
    let invalid = || PkgError::InvalidInput("invalid Rust AppImage base identity".into());
    let (arch, version) = std::str::from_utf8(&tail[offset + MARKER.len()..])
        .ok()
        .and_then(|line| line.strip_suffix('\n'))
        .and_then(|line| line.split_once(' '))
        .ok_or_else(invalid)?;
    target_abi_and_machine(arch)?;
    if version.len() > 63 || !is_valid_semver(version) {
        return Err(invalid());
    }
    Ok(Some((arch, version)))
}

/// Encode the canonical 48-byte `SHIRAZ01` footer for `payload`.
///
/// Layout:
/// - `[0..32]`: SHA-256 digest of `payload`
/// - `[32..40]`: little-endian `u64` payload size (`1..=1 GiB`)
/// - `[40..48]`: ASCII magic `b"SHIRAZ01"`
pub fn encode_shiraz01_footer(payload: &[u8]) -> Result<[u8; FOOTER_LEN]> {
    let payload_size = u64::try_from(payload.len())
        .map_err(|_| PkgError::SizeLimit("payload length overflows u64".to_owned()))?;
    if payload_size == 0 || payload_size > MAX_PAYLOAD_SIZE {
        return Err(PkgError::SizeLimit(format!(
            "SHIRAZ01 payload size {payload_size} outside 1..={MAX_PAYLOAD_SIZE}"
        )));
    }
    let digest = sha256_bytes(payload);
    let mut footer = [0u8; FOOTER_LEN];
    footer[0..32].copy_from_slice(&digest);
    footer[32..40].copy_from_slice(&payload_size.to_le_bytes());
    footer[40..48].copy_from_slice(FOOTER_MAGIC);
    Ok(footer)
}

/// Decode a raw 48-byte `SHIRAZ01` footer buffer relative to `file_size`.
///
/// Returns `Ok(None)` when the trailing magic is absent.
pub fn decode_shiraz01_footer_exact(
    footer: &[u8; FOOTER_LEN],
    file_size: u64,
) -> Result<Option<Shiraz01Footer>> {
    if &footer[40..48] != FOOTER_MAGIC {
        return Ok(None);
    }
    let footer_len = FOOTER_LEN as u64;
    if file_size < footer_len {
        return Err(PkgError::InvalidFooter(
            "file smaller than 48-byte footer".to_owned(),
        ));
    }
    let mut size_bytes = [0u8; 8];
    size_bytes.copy_from_slice(&footer[32..40]);
    let payload_size = u64::from_le_bytes(size_bytes);
    let max_in_file = file_size - footer_len;
    if payload_size == 0 || payload_size > MAX_PAYLOAD_SIZE || payload_size > max_in_file {
        return Err(PkgError::InvalidFooter(format!(
            "invalid payload size {payload_size} for file of {file_size} bytes"
        )));
    }
    let mut sha256 = [0u8; 32];
    sha256.copy_from_slice(&footer[0..32]);
    let payload_offset = max_in_file - payload_size;
    Ok(Some(Shiraz01Footer {
        sha256_hex: hex_lower(&sha256),
        sha256,
        payload_size,
        payload_offset,
        file_size,
    }))
}

/// Inspect the trailing bytes of an AppImage buffer for a `SHIRAZ01` footer.
pub fn decode_shiraz01_footer(bytes: &[u8]) -> Result<Option<Shiraz01Footer>> {
    if bytes.len() < FOOTER_LEN {
        return Ok(None);
    }
    let start = bytes.len() - FOOTER_LEN;
    let mut footer = [0u8; FOOTER_LEN];
    footer.copy_from_slice(&bytes[start..]);
    decode_shiraz01_footer_exact(&footer, bytes.len() as u64)
}

/// Locate and SHA-256-verify an appended `SHIRAZ01` payload inside `image`.
pub fn extract_shiraz01_payload(image: &[u8]) -> Result<Option<(Shiraz01Footer, &[u8])>> {
    let Some(footer) = decode_shiraz01_footer(image)? else {
        return Ok(None);
    };
    let start = usize::try_from(footer.payload_offset)
        .map_err(|_| PkgError::SizeLimit("payload offset exceeds addressable memory".to_owned()))?;
    let len = usize::try_from(footer.payload_size)
        .map_err(|_| PkgError::SizeLimit("payload size exceeds addressable memory".to_owned()))?;
    let end = start
        .checked_add(len)
        .ok_or_else(|| PkgError::InvalidFooter("payload range overflow".to_owned()))?;
    if end > image.len() - FOOTER_LEN {
        return Err(PkgError::InvalidFooter(
            "payload range exceeds image bounds".to_owned(),
        ));
    }
    let payload = &image[start..end];
    let actual = sha256_bytes(payload);
    if !constant_time_eq_32(&actual, &footer.sha256) {
        return Err(PkgError::ChecksumMismatch {
            field: "SHIRAZ01 payload sha256",
            expected: footer.sha256_hex,
            actual: hex_lower(&actual),
        });
    }
    Ok(Some((footer, payload)))
}

/// Assemble a `SHIRAZ01`-tagged AppImage in memory (`base_image || payload || footer`).
pub fn assemble_appimage_bytes(base_image: &[u8], payload: &[u8]) -> Result<Vec<u8>> {
    let footer = encode_shiraz01_footer(payload)?;
    let total = base_image
        .len()
        .checked_add(payload.len())
        .and_then(|n| n.checked_add(FOOTER_LEN))
        .ok_or_else(|| PkgError::SizeLimit("AppImage size overflows usize".to_owned()))?;
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(base_image);
    out.extend_from_slice(payload);
    out.extend_from_slice(&footer);
    Ok(out)
}

/// Stream a `SHIRAZ01`-tagged AppImage into `writer` (`base_image || payload || footer`).
pub fn assemble_appimage_to_writer<W: Write>(
    base_image: &[u8],
    payload: &[u8],
    mut writer: W,
) -> Result<Shiraz01Footer> {
    let footer_bytes = encode_shiraz01_footer(payload)?;
    writer.write_all(base_image)?;
    writer.write_all(payload)?;
    writer.write_all(&footer_bytes)?;
    let file_size = (base_image.len() as u64)
        .checked_add(payload.len() as u64)
        .and_then(|n| n.checked_add(FOOTER_LEN as u64))
        .ok_or_else(|| PkgError::SizeLimit("AppImage file size overflows u64".to_owned()))?;
    decode_shiraz01_footer_exact(&footer_bytes, file_size)?
        .ok_or_else(|| PkgError::InvalidFooter("failed to re-decode written footer".to_owned()))
}

/// Return `true` when an x86_64 host must use Digitalis to run an `arm64-v8a`-only APK.
pub fn needs_digitalis(native_abis: &[String], architecture: &str) -> bool {
    architecture == "x86_64"
        && !native_abis.is_empty()
        && !native_abis.iter().any(|abi| abi == "x86_64")
        && native_abis.iter().any(|abi| abi == "arm64-v8a")
}

/// Canonical library scan order matching commit `1f4f4fc3`: ART's `host/lib64` must precede
/// Shiraz's NDK `build/` directory so transitive dependencies on runtime libs like `liblog.so`
/// keep the ART host copy rather than colliding with the NDK stub.
pub fn library_scan_order(host_lib64: &str, build_dir: &str, local_lib: &str) -> Vec<String> {
    vec![
        host_lib64.to_owned(),
        build_dir.to_owned(),
        local_lib.to_owned(),
    ]
}

/// Detect the `liblog.so` collision fixed in commit `1f4f4fc3`: returns `true` when a `liblog.so`
/// resolution came from outside ART's `host/lib64` directory (such as Shiraz's NDK `build/` tree).
pub fn is_guest_liblog_collision(soname: &str, resolved_path: &str, host_lib64_dir: &str) -> bool {
    let base = soname.rsplit('/').next().unwrap_or(soname);
    if base != "liblog.so" && !base.starts_with("liblog.so.") {
        return false;
    }
    let norm_path = resolved_path.replace('\\', "/");
    let norm_host = host_lib64_dir.replace('\\', "/");
    let host_prefix = norm_host.trim_end_matches('/');
    if host_prefix.is_empty() {
        return false;
    }
    !(norm_path == host_prefix
        || norm_path
            .strip_prefix(host_prefix)
            .is_some_and(|rest| rest.starts_with('/')))
}

/// Format canonical `usr/share/shiraz/launch.properties` text.
pub fn build_launch_properties(meta: &AppImageMetadata) -> String {
    format!(
        "activity={}\naot={}\napplication={}\ndigitalis={}\nnative={}\nnative_abi={}\npackage={}\nsha256={}\nversion={}\n",
        property_escape(&meta.activity),
        meta.aot,
        property_escape(&meta.application),
        meta.digitalis,
        meta.native,
        property_escape(&meta.native_abi),
        property_escape(&meta.package),
        property_escape(&meta.apk_sha256),
        property_escape(&meta.version),
    )
}

/// Format canonical `usr/share/shiraz/bundle.json` provenance metadata.
pub fn build_bundle_json(
    meta: &AppImageMetadata,
    digitalis: Option<&DigitalisMetadata>,
) -> Result<String> {
    let execution = if meta.aot {
        "standalone ART with packaged boot image and speed-filter AOT plus JIT; unchanged APK; no tree-shaking"
    } else {
        "standalone ART with JIT, unchanged APK; no AOT/tree-shaking"
    };
    let mut doc = serde_json::json!({
        "format": "Shiraz AppImage v1",
        "version": meta.version,
        "apk_sha256": meta.apk_sha256,
        "package": meta.package,
        "apk_version": meta.apk_version,
        "architecture": meta.architecture,
        "native_payload": meta.native,
        "native_abi": meta.native_abi,
        "digitalis": digitalis,
        "aot": meta.aot,
        "execution": execution,
        "host_requirements": [
            format!("Linux {} kernel", meta.architecture),
            "X11 or Wayland desktop for visible UI",
            "host audio service/device for sound",
        ],
        "compatibility": "Packaging does not resolve outstanding Android API compatibility failures.",
    });
    if let Some(obj) = doc.as_object_mut()
        && digitalis.is_none()
        && meta.digitalis
    {
        obj.insert(
            "digitalis".to_owned(),
            serde_json::to_value(DigitalisMetadata::default_arm64(Vec::new()))?,
        );
    }
    let mut text = serde_json::to_string_pretty(&doc)?;
    text.push('\n');
    Ok(text)
}

/// Format canonical sorted `usr/share/shiraz/files.sha256.json`.
pub fn build_files_sha256_json(entries: &BTreeMap<String, String>) -> Result<String> {
    let mut text = serde_json::to_string_pretty(entries)?;
    text.push('\n');
    Ok(text)
}

/// Validate target architecture and return `(android_abi, elf_e_machine)`.
pub fn target_abi_and_machine(architecture: &str) -> Result<(&'static str, u16)> {
    match architecture {
        "x86_64" => Ok(("x86_64", 62)),
        "aarch64" => Ok(("arm64-v8a", 183)),
        other => Err(PkgError::UnsupportedArchitecture(other.to_owned())),
    }
}

/// Build a deterministic gzip-compressed tar overlay payload for `SHIRAZ01`.
pub fn build_overlay_tar_gz(
    apk_bytes: &[u8],
    meta: &AppImageMetadata,
    digitalis: Option<&DigitalisMetadata>,
    extra_files: &[(&str, &[u8])],
) -> Result<Vec<u8>> {
    let launch_props = build_launch_properties(meta);
    let bundle_json = build_bundle_json(meta, digitalis)?;
    let desktop = format!(
        "[Desktop Entry]\nType=Application\nVersion=1.5\nName={} (Shiraz)\nExec=AppRun\nIcon=shiraz-icon\nCategories=Utility;\nTerminal=false\n",
        meta.title.replace(['\n', '\r'], "")
    );

    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut hashes: BTreeMap<String, String> = BTreeMap::new();

    let mut insert_file = |path: &str, data: &[u8]| -> Result<()> {
        let clean = clean_relative_path(path)?;
        hashes.insert(clean.clone(), hex_lower(&sha256_bytes(data)));
        files.insert(clean, data.to_vec());
        Ok(())
    };

    insert_file("usr/share/shiraz/original.apk", apk_bytes)?;
    insert_file(
        "usr/share/shiraz/launch.properties",
        launch_props.as_bytes(),
    )?;
    insert_file(
        "usr/share/shiraz/application.properties",
        meta.application_properties.as_bytes(),
    )?;
    insert_file("usr/share/shiraz/bundle.json", bundle_json.as_bytes())?;
    insert_file("shiraz.desktop", desktop.as_bytes())?;
    for (path, data) in extra_files {
        insert_file(path, data)?;
    }

    let files_sha_json = build_files_sha256_json(&hashes)?;
    files.insert(
        "usr/share/shiraz/files.sha256.json".to_owned(),
        files_sha_json.into_bytes(),
    );

    let gz_buf = Vec::new();
    let encoder = GzEncoder::new(gz_buf, Compression::default());
    let mut builder = tar::Builder::new(encoder);
    builder.mode(tar::HeaderMode::Deterministic);

    for (name, data) in &files {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Regular);
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(0);
        header.set_cksum();
        builder.append_data(&mut header, name, data.as_slice())?;
    }

    let mut dir_icon = tar::Header::new_gnu();
    dir_icon.set_entry_type(tar::EntryType::Symlink);
    dir_icon.set_size(0);
    dir_icon.set_mode(0o777);
    dir_icon.set_uid(0);
    dir_icon.set_gid(0);
    dir_icon.set_mtime(0);
    dir_icon.set_link_name("shiraz-icon.svg")?;
    dir_icon.set_cksum();
    builder.append_data(&mut dir_icon, ".DirIcon", std::io::empty())?;

    let encoder = builder.into_inner()?;
    let gz_bytes = encoder.finish()?;
    Ok(gz_bytes)
}

/// Extract architecture-matching native `.so` libraries from an APK in memory.
pub fn extract_apk_native_libs(
    apk_bytes: &[u8],
    candidate_abi: &str,
    expected_machine: u16,
) -> Result<Vec<(String, Vec<u8>)>> {
    let prefix = format!("lib/{candidate_abi}/");
    let mut archive = ZipArchive::new(Cursor::new(apk_bytes))?;
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let mut total_bytes = 0u64;

    for idx in 0..archive.len() {
        let mut entry = archive.by_index(idx)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_owned();
        let Some(basename) = name.strip_prefix(&prefix) else {
            continue;
        };
        if basename.contains('/') || !is_valid_native_so_name(basename) {
            return Err(PkgError::InvalidInput(format!(
                "unsupported native library name: {basename}"
            )));
        }
        if !seen.insert(basename.to_owned()) {
            return Err(PkgError::InvalidInput(format!(
                "duplicate native library: {basename}"
            )));
        }
        if seen.len() > MAX_NATIVE_COUNT {
            return Err(PkgError::SizeLimit(format!(
                "native library count exceeds {MAX_NATIVE_COUNT}"
            )));
        }
        if entry.size() > MAX_NATIVE_ENTRY_SIZE {
            return Err(PkgError::SizeLimit(format!(
                "native library {basename} exceeds {MAX_NATIVE_ENTRY_SIZE} bytes"
            )));
        }
        let mut data = Vec::with_capacity(entry.size().min(1024 * 1024) as usize);
        entry
            .by_ref()
            .take(MAX_NATIVE_ENTRY_SIZE + 1)
            .read_to_end(&mut data)?;
        if data.len() as u64 > MAX_NATIVE_ENTRY_SIZE {
            return Err(PkgError::SizeLimit(format!(
                "native library {basename} exceeds {MAX_NATIVE_ENTRY_SIZE} bytes"
            )));
        }
        total_bytes = total_bytes.saturating_add(data.len() as u64);
        if total_bytes > MAX_NATIVE_TOTAL_SIZE {
            return Err(PkgError::SizeLimit(format!(
                "native payload exceeds {MAX_NATIVE_TOTAL_SIZE} bytes"
            )));
        }
        if !is_valid_elf_so(&data, expected_machine) {
            return Err(PkgError::UnsupportedArchitecture(format!(
                "native library {basename} does not match ELF machine {expected_machine}"
            )));
        }
        out.push((basename.to_owned(), data));
    }
    Ok(out)
}

/// Inspect an APK and assemble a complete `SHIRAZ01` AppImage byte buffer (`wasm32`-safe).
pub fn assemble_appimage_from_apk(
    base_image: &[u8],
    apk_bytes: &[u8],
    options: &AppImageBuildOptions,
) -> Result<(Vec<u8>, Shiraz01Footer, AppImageMetadata)> {
    if let Some((arch, version)) = rust_base_identity(base_image)? {
        let (_, machine) = target_abi_and_machine(arch)?;
        if arch != options.architecture
            || version != options.version
            || base_image.get(..6) != Some(b"\x7fELF\x02\x01")
            || base_image.get(18..20) != Some(&machine.to_le_bytes())
        {
            return Err(PkgError::InvalidInput(format!(
                "AppImage base contains Shiraz {version} for {arch}. Use the matching version and architecture."
            )));
        }
    }
    if !is_valid_semver(&options.version) {
        return Err(PkgError::InvalidInput(format!(
            "invalid semver version: {}",
            options.version
        )));
    }
    let (abi, machine) = target_abi_and_machine(&options.architecture)?;
    let report = inspect_apk_bytes(apk_bytes, false, None)?;
    let manifest = &report.manifest;
    let package = manifest.package.clone();
    let application = manifest
        .application_class
        .clone()
        .unwrap_or_else(|| "android.app.Application".to_owned());
    let activity = manifest
        .launcher_activities
        .first()
        .and_then(|l| l.target.clone())
        .ok_or_else(|| PkgError::InvalidInput("APK has no enabled launcher".to_owned()))?;
    if !is_valid_java_name(&package)
        || !is_valid_java_name(&application)
        || !is_valid_java_name(&activity)
    {
        return Err(PkgError::InvalidInput(
            "invalid APK component names".to_owned(),
        ));
    }

    let use_digitalis =
        options.digitalis || needs_digitalis(&report.native_abis, &options.architecture);
    let (selected_abi, selected_machine) =
        if needs_digitalis(&report.native_abis, &options.architecture) {
            if !options.digitalis {
                return Err(PkgError::UnsupportedArchitecture(
                    "APK has only arm64-v8a native libraries on x86_64; pass --digitalis"
                        .to_owned(),
                ));
            }
            ("arm64-v8a", 183u16)
        } else {
            (abi, machine)
        };

    let native_libs = if !report.native_abis.is_empty() {
        let libs = extract_apk_native_libs(apk_bytes, selected_abi, selected_machine)?;
        if libs.is_empty() {
            return Err(PkgError::UnsupportedArchitecture(format!(
                "APK has no {selected_abi} native library candidate"
            )));
        }
        libs
    } else {
        Vec::new()
    };

    let mut cursor = Cursor::new(apk_bytes);
    let mut props = application_metadata_from_reader(&mut cursor, manifest, "", "")?;
    props.remove("sourceDir");
    props.remove("dataDir");
    let application_properties = shiraz_apk::application_metadata_properties(&props);

    let title = options
        .name
        .clone()
        .or_else(|| manifest.application_label.clone())
        .unwrap_or_else(|| crate::default_app_title(&package));

    let meta = AppImageMetadata {
        package,
        application,
        activity,
        version: options.version.clone(),
        apk_version: manifest.version_name.clone(),
        apk_sha256: report.apk_sha256,
        architecture: options.architecture.clone(),
        native: !native_libs.is_empty(),
        native_abi: if native_libs.is_empty() {
            String::new()
        } else {
            selected_abi.to_owned()
        },
        digitalis: use_digitalis,
        aot: false,
        title,
        application_properties,
    };

    let lib_dir = if use_digitalis && selected_abi == "arm64-v8a" {
        "usr/android-lib-arm64"
    } else {
        "usr/android-lib"
    };
    let mut owned_extras: Vec<(String, Vec<u8>)> = Vec::with_capacity(native_libs.len());
    for (name, bytes) in native_libs {
        owned_extras.push((format!("{lib_dir}/{name}"), bytes));
    }
    let extra_refs: Vec<(&str, &[u8])> = owned_extras
        .iter()
        .map(|(p, b)| (p.as_str(), b.as_slice()))
        .collect();

    let digitalis_meta = if use_digitalis {
        Some(DigitalisMetadata::default_arm64(Vec::new()))
    } else {
        None
    };

    let overlay = build_overlay_tar_gz(apk_bytes, &meta, digitalis_meta.as_ref(), &extra_refs)?;
    let image = assemble_appimage_bytes(base_image, &overlay)?;
    let footer = decode_shiraz01_footer(&image)?
        .ok_or_else(|| PkgError::InvalidFooter("encoded footer missing".to_owned()))?;
    Ok((image, footer, meta))
}

/// Read `base_path` and `apk_path`, build a `SHIRAZ01` AppImage overlay, and write `output_path`.
#[cfg(not(target_arch = "wasm32"))]
pub fn build_appimage_from_base(
    base_path: &Path,
    apk_path: &Path,
    output_path: &Path,
    options: &AppImageBuildOptions,
) -> Result<Shiraz01Footer> {
    let base_bytes = std::fs::read(base_path)?;
    let apk_bytes = std::fs::read(apk_path)?;
    let (image, footer, _meta) = assemble_appimage_from_apk(&base_bytes, &apk_bytes, options)?;
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = output_path.with_extension("AppImage.tmp");
    std::fs::write(&tmp, &image)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(&tmp, output_path)?;
    Ok(footer)
}
