// SPDX-License-Identifier: GPL-3.0-only
//! Freedesktop Desktop Entry v1.5, MIME Apps v1.0.1 (`mimeapps.list`), and Autostart v0.5.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use shiraz_platform::lock::atomic_write_file;
use shiraz_platform::paths::{xdg_config_home, xdg_data_home};

use crate::error::{DesktopError, Result, reject_if_symlink};

const INSTALLER_DESKTOP_ID: &str = "org.spectreos.ShirazInstaller.desktop";
const APK_MIME_TYPE: &str = "application/vnd.android.package-archive";

/// Optional executable overrides for deterministic testing or staged binary resolution.
#[derive(Debug, Clone, Default)]
pub struct ExecResolver {
    pub shiraz_launch: Option<String>,
    pub shiraz_ctl: Option<String>,
    pub shiraz_install_apk: Option<String>,
    pub shiraz_daemon: Option<String>,
    pub spectre_settings: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MimeHandlerPaths {
    pub installer_desktop: PathBuf,
    pub mimeapps: PathBuf,
}

pub(crate) fn standalone_exe(env: &BTreeMap<String, String>) -> Option<&str> {
    let exe = env.get("SHIRAZ_STANDALONE_EXE")?;
    let path = Path::new(exe);
    (path.is_absolute() && is_executable_file(path)).then_some(exe)
}

impl ExecResolver {
    fn resolve(
        &self,
        tool: &str,
        env: &BTreeMap<String, String>,
        check_sibling: bool,
    ) -> Result<String> {
        let override_val = match tool {
            "shiraz-launch" => self.shiraz_launch.as_deref(),
            "shiraz-ctl" => self.shiraz_ctl.as_deref(),
            "shiraz-install-apk" => self.shiraz_install_apk.as_deref(),
            "shiraz-daemon" => self.shiraz_daemon.as_deref(),
            "spectre-settings" => self.spectre_settings.as_deref(),
            _ => None,
        };
        if let Some(val) = override_val {
            return Ok(val.to_owned());
        }
        // Desktop entries must survive cache eviction. Invoke the original
        // executable with its subcommand even when no aliases are on PATH.
        if let Some(exe) = standalone_exe(env) {
            let subcommand = match tool {
                "shiraz-launch" => Some("launch-app"),
                "shiraz-ctl" => Some("ctl"),
                "shiraz-install-apk" => Some("install-app"),
                "shiraz-daemon" => Some("daemon"),
                _ => None,
            };
            if let Some(subcommand) = subcommand {
                return Ok(format!("{} {subcommand}", crate::desktop_exec_quote(exe)?));
            }
        }
        if let Some(found) = find_in_path(tool, env) {
            return Ok(found.to_string_lossy().into_owned());
        }
        if check_sibling
            && let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            let cand = dir.join(tool);
            if is_executable_file(&cand) {
                return Ok(cand.to_string_lossy().into_owned());
            }
        }
        Ok(tool.to_owned())
    }
}

fn find_in_path(tool: &str, env: &BTreeMap<String, String>) -> Option<PathBuf> {
    let path_os;
    let path_val = match env.get("PATH") {
        Some(v) => std::ffi::OsStr::new(v.as_str()),
        None => {
            path_os = std::env::var_os("PATH")?;
            path_os.as_os_str()
        }
    };
    for dir in std::env::split_paths(path_val) {
        let cand = dir.join(tool);
        if is_executable_file(&cand) {
            return Some(cand);
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        (meta.permissions().mode() & 0o111) != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Validates a package name used in XDG `.desktop` filenames against traversal or control chars.
pub(crate) fn validate_xdg_package(package: &str) -> Result<&str> {
    if package.is_empty()
        || package.len() > 200
        || package.starts_with('.')
        || package.contains("..")
        || package.contains('/')
        || package.contains('\\')
        || package.chars().any(|c| c == '\0' || c.is_control())
    {
        return Err(DesktopError::InvalidPackage(package.to_owned()));
    }
    Ok(package)
}

/// Escapes control characters and backslashes for Freedesktop `.desktop` string values.
pub fn escape_desktop_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\n' | '\r' | '\t' => out.push(' '),
            '\0' => {}
            '\\' => out.push_str("\\\\"),
            other => out.push(other),
        }
    }
    out.trim().to_owned()
}

/// Infers Freedesktop `Categories=` from package ID and app label (`spectre_daemon._categories_for_package`).
pub fn categories_for_package(package: &str, label: &str) -> &'static str {
    let low = format!("{package} {label}").to_ascii_lowercase();
    if [
        "delta",
        "chat",
        "signal",
        "telegram",
        "messenger",
        "matrix",
        "element",
    ]
    .iter()
    .any(|k| low.contains(k))
    {
        return "Network;InstantMessaging;";
    }
    if ["osmand", "maps", "navigation", "gps", "geo"]
        .iter()
        .any(|k| low.contains(k))
    {
        return "Utility;Geography;Maps;";
    }
    if ["music", "audio", "podcast", "player", "media", "vlc"]
        .iter()
        .any(|k| low.contains(k))
    {
        return "AudioVideo;Audio;";
    }
    if ["browser", "firefox", "chromium", "web"]
        .iter()
        .any(|k| low.contains(k))
    {
        return "Network;WebBrowser;";
    }
    if ["mail", "k9", "thunderbird"]
        .iter()
        .any(|k| low.contains(k))
    {
        return "Network;Email;";
    }
    "Utility;"
}

/// Writes a Freedesktop Desktop Entry v1.5 launcher (`$XDG_DATA_HOME/applications/<pkg>.Shiraz.desktop`).
pub fn write_desktop_entry(
    package: &str,
    label: &str,
    version_name: Option<&str>,
    aot_compiled: bool,
    env: &BTreeMap<String, String>,
) -> Result<PathBuf> {
    write_desktop_entry_with_resolver(
        package,
        label,
        version_name,
        aot_compiled,
        env,
        &ExecResolver::default(),
    )
}

pub fn write_desktop_entry_with_resolver(
    package: &str,
    label: &str,
    version_name: Option<&str>,
    aot_compiled: bool,
    env: &BTreeMap<String, String>,
    resolver: &ExecResolver,
) -> Result<PathBuf> {
    let pkg = validate_xdg_package(package)?;
    let apps_dir = xdg_data_home(env)?.join("applications");
    std::fs::create_dir_all(&apps_dir).map_err(|err| DesktopError::io(&apps_dir, err))?;

    let desktop_id = format!("{pkg}.Shiraz");
    let desktop_path = apps_dir.join(format!("{desktop_id}.desktop"));
    reject_if_symlink(&desktop_path)?;

    let launch_cmd = resolver.resolve("shiraz-launch", env, true)?;
    let ctl_cmd = resolver.resolve("shiraz-ctl", env, true)?;
    let settings_cmd = resolver.resolve("spectre-settings", env, false)?;

    let safe_label = escape_desktop_value(if label.is_empty() { pkg } else { label });
    let safe_ver =
        escape_desktop_value(version_name.filter(|v| !v.is_empty()).unwrap_or("Android"));
    let categories = categories_for_package(pkg, &safe_label);
    let aot_str = if aot_compiled { "true" } else { "false" };

    let lines = [
        "[Desktop Entry]".to_owned(),
        "Type=Application".to_owned(),
        "Version=1.5".to_owned(),
        format!("Name={safe_label}"),
        "GenericName=Android App".to_owned(),
        format!("Comment=Android application ({pkg}) powered by Shiraz"),
        format!("Exec={launch_cmd} {pkg}"),
        format!("Icon={desktop_id}"),
        "Terminal=false".to_owned(),
        "StartupNotify=true".to_owned(),
        format!("StartupWMClass={desktop_id}"),
        format!("Categories={categories}"),
        format!("Keywords=android;shiraz;{pkg};"),
        "X-Purism-FormFactor=Workstation;Mobile;".to_owned(),
        format!("X-Shiraz-Package={pkg}"),
        format!("X-Shiraz-Version={safe_ver}"),
        format!("X-Shiraz-AOT={aot_str}"),
        "Actions=force-stop;app-info;".to_owned(),
        String::new(),
        "[Desktop Action force-stop]".to_owned(),
        "Name=Force stop".to_owned(),
        format!("Exec={ctl_cmd} stop {pkg}"),
        String::new(),
        "[Desktop Action app-info]".to_owned(),
        "Name=Shiraz settings".to_owned(),
        format!("Exec={settings_cmd} --page shiraz"),
        String::new(),
    ];
    let body = lines.join("\n");
    atomic_write_file(&desktop_path, body.as_bytes(), 0o644, false)?;
    Ok(desktop_path)
}

/// Removes `<pkg>.Shiraz.desktop` and hicolor `<pkg>.Shiraz.png` if regular non-symlink files.
pub fn remove_desktop_entry(package: &str, env: &BTreeMap<String, String>) -> Result<Vec<PathBuf>> {
    let pkg = validate_xdg_package(package)?;
    let data = xdg_data_home(env)?;
    let desktop_id = format!("{pkg}.Shiraz");
    let candidates = [
        data.join("applications")
            .join(format!("{desktop_id}.desktop")),
        data.join("icons/hicolor/256x256/apps")
            .join(format!("{desktop_id}.png")),
    ];
    let mut removed = Vec::new();
    for path in candidates {
        if let Ok(meta) = std::fs::symlink_metadata(&path)
            && !meta.file_type().is_symlink()
            && meta.is_file()
        {
            std::fs::remove_file(&path).map_err(|err| DesktopError::io(&path, err))?;
            removed.push(path);
        }
    }
    Ok(removed)
}

/// Registers `application/vnd.android.package-archive` via MIME Apps v1.0.1.
pub fn ensure_mime_apk_handler(env: &BTreeMap<String, String>) -> Result<MimeHandlerPaths> {
    ensure_mime_apk_handler_with_resolver(env, &ExecResolver::default())
}

pub fn ensure_mime_apk_handler_with_resolver(
    env: &BTreeMap<String, String>,
    resolver: &ExecResolver,
) -> Result<MimeHandlerPaths> {
    let apps_dir = xdg_data_home(env)?.join("applications");
    std::fs::create_dir_all(&apps_dir).map_err(|err| DesktopError::io(&apps_dir, err))?;
    let installer_desktop = apps_dir.join(INSTALLER_DESKTOP_ID);
    reject_if_symlink(&installer_desktop)?;

    let install_cmd = resolver.resolve("shiraz-install-apk", env, true)?;
    let body = [
        "[Desktop Entry]",
        "Type=Application",
        "Version=1.5",
        "Name=Shiraz APK Installer",
        "Comment=Install Android APK packages into SpectreOS & Wisp Launcher",
        &format!("Exec={install_cmd} %f"),
        "Icon=application-vnd.android.package-archive",
        &format!("MimeType={APK_MIME_TYPE};"),
        "Terminal=false",
        "NoDisplay=true",
        "Categories=System;PackageManager;",
        "X-Purism-FormFactor=Workstation;Mobile;",
        "",
    ]
    .join("\n");
    atomic_write_file(&installer_desktop, body.as_bytes(), 0o644, false)?;

    let cfg_dir = xdg_config_home(env)?;
    std::fs::create_dir_all(&cfg_dir).map_err(|err| DesktopError::io(&cfg_dir, err))?;
    let mimeapps = cfg_dir.join("mimeapps.list");
    reject_if_symlink(&mimeapps)?;

    let mut sections: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut section_order: Vec<String> = Vec::new();
    if mimeapps.is_file() {
        let raw_text = std::fs::read(&mimeapps).map_err(|err| DesktopError::io(&mimeapps, err))?;
        let text = String::from_utf8_lossy(&raw_text);
        let mut current: Option<String> = None;
        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.starts_with('[') && line.ends_with(']') && line.len() >= 2 {
                let sec = line[1..line.len() - 1].to_owned();
                if !sections.contains_key(&sec) {
                    sections.insert(sec.clone(), Vec::new());
                    section_order.push(sec.clone());
                }
                current = Some(sec);
            } else if let Some(sec) = current.as_ref()
                && !line.is_empty()
                && let Some(entries) = sections.get_mut(sec)
            {
                entries.push(line.to_owned());
            }
        }
    }

    let prefix = format!("{APK_MIME_TYPE}=");
    for sec in ["Default Applications", "Added Associations"] {
        if !sections.contains_key(sec) {
            sections.insert(sec.to_owned(), Vec::new());
            section_order.push(sec.to_owned());
        }
        let Some(entries) = sections.get_mut(sec) else {
            continue;
        };
        let mut updated = false;
        for entry in entries.iter_mut() {
            if let Some(existing_val) = entry.strip_prefix(&prefix) {
                let mut items: Vec<&str> =
                    existing_val.split(';').filter(|s| !s.is_empty()).collect();
                if !items.contains(&INSTALLER_DESKTOP_ID) {
                    items.insert(0, INSTALLER_DESKTOP_ID);
                }
                *entry = format!("{APK_MIME_TYPE}={};", items.join(";"));
                updated = true;
                break;
            }
        }
        if !updated {
            entries.push(format!("{APK_MIME_TYPE}={INSTALLER_DESKTOP_ID};"));
        }
    }

    let mut out_lines = Vec::new();
    for sec in &section_order {
        out_lines.push(format!("[{sec}]"));
        if let Some(entries) = sections.get(sec) {
            out_lines.extend(entries.iter().cloned());
        }
        out_lines.push(String::new());
    }
    let mime_body = out_lines.join("\n");
    atomic_write_file(&mimeapps, mime_body.as_bytes(), 0o644, false)?;

    Ok(MimeHandlerPaths {
        installer_desktop,
        mimeapps,
    })
}

/// Creates or removes the XDG Autostart v0.5 entry `$XDG_CONFIG_HOME/autostart/org.spectreos.Shiraz.desktop`.
pub fn sync_autostart_entry(enabled: bool, env: &BTreeMap<String, String>) -> Result<PathBuf> {
    sync_autostart_entry_with_resolver(enabled, env, &ExecResolver::default())
}

pub fn sync_autostart_entry_with_resolver(
    enabled: bool,
    env: &BTreeMap<String, String>,
    resolver: &ExecResolver,
) -> Result<PathBuf> {
    let autostart_dir = xdg_config_home(env)?.join("autostart");
    std::fs::create_dir_all(&autostart_dir).map_err(|err| DesktopError::io(&autostart_dir, err))?;
    let path = autostart_dir.join("org.spectreos.Shiraz.desktop");

    if !enabled {
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if !meta.is_dir() => {
                std::fs::remove_file(&path).map_err(|err| DesktopError::io(&path, err))?;
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(DesktopError::io(&path, err)),
        }
        return Ok(path);
    }

    reject_if_symlink(&path)?;
    let daemon_cmd = resolver.resolve("shiraz-daemon", env, true)?;
    let body = [
        "[Desktop Entry]",
        "Type=Application",
        "Version=1.5",
        "Name=Shiraz Android Runtime",
        "Comment=Pre-warm Shiraz Android compatibility runtime in memory",
        &format!("Exec={daemon_cmd}"),
        "Hidden=false",
        "X-GNOME-Autostart-enabled=true",
        "OnlyShowIn=Wisp;SpectreOS;Phosh;",
        "",
    ]
    .join("\n");
    atomic_write_file(&path, body.as_bytes(), 0o644, false)?;
    Ok(path)
}
