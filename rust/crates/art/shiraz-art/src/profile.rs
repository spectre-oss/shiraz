// SPDX-License-Identifier: GPL-3.0-only
//! Device profile validation, persistent per-app identity selection, and `android.os.Build` env.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_platform::abi::{Abi, current_machine, native_abi};
use shiraz_platform::paths::xdg_config_home;
use shiraz_types::DeviceProfile;

use crate::error::{ArtError, Result};

fn format_lower_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn format_upper_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn random_bytes<const N: usize>() -> Result<[u8; N]> {
    let mut buf = [0u8; N];
    #[cfg(unix)]
    {
        let mut f = File::open("/dev/urandom")?;
        f.read_exact(&mut buf)?;
        Ok(buf)
    }
    #[cfg(not(unix))]
    {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let mut hasher = Sha256Hasher::new();
        hasher.update(nanos.to_le_bytes());
        hasher.update(std::process::id().to_le_bytes());
        let digest = hasher.finalize();
        buf.copy_from_slice(&digest[..N]);
        Ok(buf)
    }
}

/// Validates a `.properties` device profile against the host's native ABI.
pub fn validate_device_profile(path: &Path) -> Result<DeviceProfile> {
    let machine = current_machine();
    validate_device_profile_for_abi(path, native_abi(Some(&machine)))
}

/// Validates a `.properties` device profile against an explicit `expected_abi`.
pub fn validate_device_profile_for_abi(
    path: &Path,
    expected_abi: Option<Abi>,
) -> Result<DeviceProfile> {
    let text = std::fs::read_to_string(path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::InvalidData {
            ArtError::Format(format!("Device profile is not valid UTF-8: {err}"))
        } else {
            ArtError::Io(err)
        }
    })?;
    DeviceProfile::parse_and_validate(&text, expected_abi)
        .map_err(|err| ArtError::Format(err.to_string()))
}

/// Persists a selected app's fabricated device identity once under `$XDG_CONFIG_HOME/shiraz/devices/`.
pub fn selected_device_profile(
    package: &str,
    template: Option<&Path>,
    root: &Path,
    env: &BTreeMap<String, String>,
) -> Result<Option<PathBuf>> {
    let machine = current_machine();
    selected_device_profile_for_abi(package, template, root, env, native_abi(Some(&machine)))
}

/// `selected_device_profile` with explicit `expected_abi` (for cross-ABI testing).
pub fn selected_device_profile_for_abi(
    package: &str,
    template: Option<&Path>,
    root: &Path,
    env: &BTreeMap<String, String>,
    expected_abi: Option<Abi>,
) -> Result<Option<PathBuf>> {
    let config_home = xdg_config_home(env)?;
    let mut hasher = Sha256Hasher::new();
    hasher.update(package.as_bytes());
    let digest = format_lower_hex(&hasher.finalize());
    let profile = config_home
        .join("shiraz")
        .join("devices")
        .join(format!("{digest}.properties"));

    match std::fs::symlink_metadata(&profile) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.is_file() {
                return Err(ArtError::Format(
                    "Stored device profile must be a regular file".to_owned(),
                ));
            }
            validate_device_profile_for_abi(&profile, expected_abi)?;
            return Ok(Some(profile));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(ArtError::Io(err)),
    }

    let Some(tmpl_path) = template else {
        return Ok(None);
    };

    let canon_config = std::fs::canonicalize(root.join("config")).map_err(|_| {
        ArtError::Format("Device profile template must be a file under config/".to_owned())
    })?;
    let canon_template = std::fs::canonicalize(tmpl_path).map_err(|_| {
        ArtError::Format("Device profile template must be a file under config/".to_owned())
    })?;
    if !canon_template.is_file() || !canon_template.starts_with(&canon_config) {
        return Err(ArtError::Format(
            "Device profile template must be a file under config/".to_owned(),
        ));
    }

    let validated = validate_device_profile_for_abi(&canon_template, expected_abi)?;
    let mut values = validated.values().clone();
    let id_bytes: [u8; 8] = random_bytes()?;
    let serial_bytes: [u8; 6] = random_bytes()?;
    values.insert("settings.androidId".to_owned(), format_lower_hex(&id_bytes));
    values.insert(
        "build.serial".to_owned(),
        format!("EMULATOR{}", format_upper_hex(&serial_bytes)),
    );

    let parent = profile
        .parent()
        .ok_or_else(|| ArtError::Format("Invalid device profile path".to_owned()))?;
    let mut dir_builder = std::fs::DirBuilder::new();
    dir_builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dir_builder.mode(0o700);
    }
    dir_builder.create(parent)?;

    let mut content = String::new();
    for (k, v) in &values {
        content.push_str(k);
        content.push('=');
        content.push_str(v);
        content.push('\n');
    }

    let mut tmp = tempfile::Builder::new()
        .prefix(".device-")
        .tempfile_in(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file()
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    tmp.write_all(content.as_bytes())?;
    tmp.flush()?;
    tmp.as_file().sync_all()?;

    match std::fs::hard_link(tmp.path(), &profile) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(err) => return Err(ArtError::Io(err)),
    }
    drop(tmp);

    let meta = std::fs::symlink_metadata(&profile)?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(ArtError::Format(
            "Stored device profile must be a regular file".to_owned(),
        ));
    }
    validate_device_profile_for_abi(&profile, expected_abi)?;
    Ok(Some(profile))
}

/// Publishes the default or profile-overridden `android.os.Build` environment (`runtime.py:68-109`).
pub fn native_build_environment(
    profile_values: &BTreeMap<String, String>,
    version: &str,
    machine: &str,
) -> BTreeMap<String, String> {
    native_build_environment_for_sdk(profile_values, version, machine, Default::default())
}

pub(crate) fn native_build_environment_for_sdk(
    profile_values: &BTreeMap<String, String>,
    version: &str,
    machine: &str,
    sdk: shiraz_types::android::SdkLevel,
) -> BTreeMap<String, String> {
    let defaults: [(&str, String); 18] = [
        ("model", "Shiraz Linux".to_owned()),
        ("manufacturer", "Shiraz".to_owned()),
        ("brand", "Shiraz".to_owned()),
        ("device", "linux".to_owned()),
        ("product", "shiraz".to_owned()),
        ("board", "linux".to_owned()),
        ("hardware", machine.to_owned()),
        ("bootloader", "unknown".to_owned()),
        ("serial", "unknown".to_owned()),
        ("host", "shiraz".to_owned()),
        ("user", "shiraz".to_owned()),
        ("id", "shiraz".to_owned()),
        ("type", "host".to_owned()),
        ("tags", "unsigned".to_owned()),
        ("incremental", version.to_owned()),
        ("securityPatch", "unknown".to_owned()),
        ("release", sdk.release().to_owned()),
        ("display", format!("Shiraz {version}")),
    ];

    let mut values: BTreeMap<&str, String> = BTreeMap::new();
    for (key, default_val) in defaults {
        let lookup = format!("build.{key}");
        let val = profile_values.get(&lookup).cloned().unwrap_or(default_val);
        values.insert(key, val);
    }

    // A stored template may predate the selected release. Do not edit the
    // stored app identity or let it override this launch's SDK.
    values.insert("release", sdk.release().to_owned());
    let mut env = BTreeMap::new();
    env.insert(
        shiraz_types::android::SdkLevel::ENV.to_owned(),
        sdk.to_string(),
    );
    for (key, val) in &values {
        let suffix = match *key {
            "display" => "DISPLAY_ID".to_owned(),
            "securityPatch" => "SECURITY_PATCH".to_owned(),
            other => other.to_ascii_uppercase(),
        };
        env.insert(format!("SHIRAZ_ANDROID_{suffix}"), val.clone());
    }

    let fingerprint = format!(
        "{}/{}/{}:{}/{}/{}:{}/{}",
        values["brand"],
        values["product"],
        values["device"],
        values["release"],
        values["id"],
        values["incremental"],
        values["type"],
        values["tags"],
    );
    env.insert("SHIRAZ_ANDROID_FINGERPRINT".to_owned(), fingerprint);
    env
}

/// Updates `env` in-place to match `runtime.py:1041-1083` (`profile_environment`).
pub fn profile_environment(
    env: &mut BTreeMap<String, String>,
    profile_values: &BTreeMap<String, String>,
    version: &str,
) {
    env.insert(
        "SHIRAZ_ANDROID_DISPLAY_ID".to_owned(),
        profile_values
            .get("build.display")
            .cloned()
            .unwrap_or_else(|| format!("Shiraz {version}")),
    );
    env.insert(
        "SHIRAZ_ANDROID_RELEASE".to_owned(),
        profile_values
            .get("build.release")
            .cloned()
            .unwrap_or_else(|| "8.1".to_owned()),
    );

    const FIELDS: [&str; 16] = [
        "model",
        "manufacturer",
        "brand",
        "device",
        "product",
        "board",
        "hardware",
        "bootloader",
        "serial",
        "host",
        "user",
        "id",
        "type",
        "tags",
        "incremental",
        "securityPatch",
    ];
    for field in FIELDS {
        let variable = if field == "securityPatch" {
            "SHIRAZ_ANDROID_SECURITY_PATCH".to_owned()
        } else {
            format!("SHIRAZ_ANDROID_{}", field.to_ascii_uppercase())
        };
        env.remove(&variable);
        if let Some(val) = profile_values.get(&format!("build.{field}")) {
            env.insert(variable, val.clone());
        }
    }
    env.remove("SHIRAZ_ANDROID_FINGERPRINT");
    if !profile_values.is_empty()
        && let (
            Some(brand),
            Some(product),
            Some(device),
            Some(release),
            Some(id),
            Some(incremental),
            Some(btype),
            Some(tags),
        ) = (
            profile_values.get("build.brand"),
            profile_values.get("build.product"),
            profile_values.get("build.device"),
            profile_values.get("build.release"),
            profile_values.get("build.id"),
            profile_values.get("build.incremental"),
            profile_values.get("build.type"),
            profile_values.get("build.tags"),
        )
    {
        env.insert(
            "SHIRAZ_ANDROID_FINGERPRINT".to_owned(),
            format!("{brand}/{product}/{device}:{release}/{id}/{incremental}:{btype}/{tags}"),
        );
    }
}

/// Reads `<root>/VERSION` trimmed ASCII.
pub fn read_version(root: &Path) -> Result<String> {
    let raw = std::fs::read_to_string(root.join("VERSION"))?;
    Ok(raw.trim().to_owned())
}

#[allow(dead_code)]
fn _touch_open_options() -> OpenOptions {
    OpenOptions::new()
}
