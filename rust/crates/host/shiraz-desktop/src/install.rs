// SPDX-License-Identifier: GPL-3.0-only
//! Cross-platform standalone desktop installer (`Linux` `.desktop`, `Darwin` `.app`, `Windows` `.cmd`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Serialize;
use shiraz_platform::lock::atomic_write_file;
use shiraz_platform::paths::{current_env, data_home, resolve_non_strict};
use shiraz_types::HostOs;

use crate::error::{DesktopError, Result, reject_if_symlink};
use crate::macos_app::{install_darwin_app, uninstall_darwin_apps};
use crate::windows_menu::{install_windows_menu, uninstall_windows_menu};

#[derive(Debug, Clone)]
pub struct DesktopInstallOptions {
    pub apk_path: PathBuf,
    pub package_name: String,
    pub label: String,
    pub icon_path: Option<PathBuf>,
    pub sandbox: bool,
    pub allow_network: bool,
    pub applications_dir: Option<PathBuf>,
    pub executable: Option<String>,
    pub extra_prefix_args: Option<Vec<String>>,
    pub pythonpath: Option<String>,
    pub system: Option<HostOs>,
    pub shiraz_version: Option<String>,
}

impl DesktopInstallOptions {
    pub fn new(
        apk_path: impl Into<PathBuf>,
        package_name: impl Into<String>,
        label: impl Into<String>,
    ) -> Self {
        Self {
            apk_path: apk_path.into(),
            package_name: package_name.into(),
            label: label.into(),
            icon_path: None,
            sandbox: true,
            allow_network: true,
            applications_dir: None,
            executable: None,
            extra_prefix_args: None,
            pythonpath: None,
            system: None,
            shiraz_version: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DesktopInstallResult {
    pub os: String,
    pub package: String,
    pub label: String,
    pub launcher: PathBuf,
    pub icon: Option<PathBuf>,
    pub metadata: Option<PathBuf>,
}

/// Validates package name against `^[A-Za-z][A-Za-z0-9._-]{0,199}$` and rejects `".."`.
pub fn validate_desktop_package(package_name: &str) -> Result<&str> {
    let bytes = package_name.as_bytes();
    if bytes.is_empty()
        || bytes.len() > 200
        || !bytes[0].is_ascii_alphabetic()
        || !bytes[1..]
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        || package_name.contains("..")
    {
        return Err(DesktopError::InvalidPackage(package_name.to_owned()));
    }
    Ok(package_name)
}

/// Replaces ASCII control chars with `' '`, collapses whitespace, truncates to 80 chars.
pub fn sanitize_label(label: &str, fallback: &str) -> String {
    let mut mapped = String::with_capacity(label.len());
    for ch in label.trim().chars() {
        let code = ch as u32;
        if code <= 0x1f || code == 0x7f {
            mapped.push(' ');
        } else {
            mapped.push(ch);
        }
    }
    let collapsed = mapped.split_whitespace().collect::<Vec<_>>().join(" ");
    let truncated: String = collapsed.chars().take(80).collect();
    if truncated.is_empty() {
        fallback.to_owned()
    } else {
        truncated
    }
}

/// Replaces maximal runs of `[<>:"/\\|?*\x00-\x1f\x7f]+` with `'_'`, trims `' .'`, truncates to 80 chars.
pub fn safe_filename(label: &str, fallback: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut in_bad_run = false;
    for ch in label.chars() {
        let code = ch as u32;
        let is_bad = matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            || code <= 0x1f
            || code == 0x7f;
        if is_bad {
            if !in_bad_run {
                out.push('_');
                in_bad_run = true;
            }
        } else {
            out.push(ch);
            in_bad_run = false;
        }
    }
    let trimmed = out.trim_matches(|c| c == ' ' || c == '.');
    let truncated: String = trimmed.chars().take(80).collect();
    if truncated.is_empty() {
        fallback.to_owned()
    } else {
        truncated
    }
}

/// Quotes and escapes a command argument for `.desktop` `Exec=` with double-backslash rule.
pub fn desktop_exec_quote(arg: &str) -> Result<String> {
    if arg.chars().any(|c| matches!(c, '\n' | '\r' | '\0')) {
        return Err(DesktopError::InvalidArgument(format!(
            "Unsupported control character in desktop command argument: {arg:?}"
        )));
    }
    let mut escaped = String::with_capacity(arg.len() + 4);
    for ch in arg.chars() {
        match ch {
            '%' => escaped.push_str("%%"),
            '\\' | '"' | '`' | '$' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            other => escaped.push(other),
        }
    }
    let quoted = format!("\"{escaped}\"");
    Ok(quoted.replace('\\', "\\\\"))
}

/// Escapes `\`, `\n`, `\r`, `\t` for `.desktop` string fields.
pub fn desktop_escape_string(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

pub fn default_applications_dir(os: HostOs, env: &BTreeMap<String, String>) -> Result<PathBuf> {
    match os {
        HostOs::Darwin => {
            let home = env
                .get("HOME")
                .map(PathBuf::from)
                .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
                .ok_or_else(|| {
                    DesktopError::InvalidArgument("HOME is required on Darwin".to_owned())
                })?;
            Ok(home.join("Applications"))
        }
        HostOs::Windows => {
            let base = env
                .get("APPDATA")
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    env.get("HOME")
                        .or_else(|| env.get("USERPROFILE"))
                        .map(|h| PathBuf::from(h).join("AppData").join("Roaming"))
                })
                .ok_or_else(|| {
                    DesktopError::InvalidArgument(
                        "APPDATA or HOME is required on Windows".to_owned(),
                    )
                })?;
            Ok(base.join("Microsoft/Windows/Start Menu/Programs/Shiraz"))
        }
        HostOs::Linux => {
            let data = data_home(env, HostOs::Linux)?;
            Ok(PathBuf::from(data).join("applications"))
        }
    }
}

fn build_run_args(
    apk: &Path,
    sandbox: bool,
    allow_network: bool,
    prefix: &[String],
) -> Result<Vec<String>> {
    if !allow_network && !sandbox {
        return Err(DesktopError::InvalidArgument(
            "allow_network=False requires sandbox=True".to_owned(),
        ));
    }
    let mut args = prefix.to_vec();
    args.push(apk.to_string_lossy().into_owned());
    args.push(if sandbox { "--sandbox" } else { "--no-sandbox" }.to_owned());
    if !allow_network {
        args.push("--no-network".to_owned());
    }
    Ok(args)
}

/// Installs a native OS desktop launcher (`Linux`, `Darwin`, or `Windows`) for an APK.
pub fn install_desktop_app(opts: &DesktopInstallOptions) -> Result<DesktopInstallResult> {
    install_app(opts, false)
}

/// Register a self-contained AppRun. Its APK is implicit, and its offline
/// switch differs from the CLI's `run <APK> --no-network` interface.
pub fn install_packaged_app(opts: &DesktopInstallOptions) -> Result<DesktopInstallResult> {
    install_app(opts, true)
}

fn install_app(opts: &DesktopInstallOptions, packaged: bool) -> Result<DesktopInstallResult> {
    let pkg = validate_desktop_package(&opts.package_name)?;
    let display_label = sanitize_label(&opts.label, pkg);
    let safe_name = safe_filename(&display_label, pkg);

    let apk = std::fs::canonicalize(&opts.apk_path).unwrap_or_else(|_| {
        resolve_non_strict(&opts.apk_path).unwrap_or_else(|_| opts.apk_path.clone())
    });
    if !apk.is_file() {
        return Err(DesktopError::NotFound(apk));
    }

    let os = opts
        .system
        .unwrap_or_else(|| HostOs::current().unwrap_or(HostOs::Linux));
    let env = current_env();
    let apps_dir = match &opts.applications_dir {
        Some(dir) => dir.clone(),
        None => default_applications_dir(os, &env)?,
    };
    std::fs::create_dir_all(&apps_dir).map_err(|err| DesktopError::io(&apps_dir, err))?;

    let exe = opts
        .executable
        .clone()
        .or_else(|| crate::xdg::standalone_exe(&env).map(str::to_owned))
        .unwrap_or_else(|| "shiraz-cli".to_owned());
    let prefix = opts
        .extra_prefix_args
        .clone()
        .unwrap_or_else(|| vec!["run".to_owned()]);
    let run_args = if packaged {
        if !opts.allow_network && !opts.sandbox {
            return Err(DesktopError::InvalidArgument(
                "Offline AppRun requires sandboxing".to_owned(),
            ));
        }
        let mut args = vec![
            if opts.sandbox {
                "--sandbox"
            } else {
                "--no-sandbox"
            }
            .to_owned(),
        ];
        if !opts.allow_network {
            args.push("--no-internet".to_owned());
        }
        args
    } else {
        build_run_args(&apk, opts.sandbox, opts.allow_network, &prefix)?
    };
    let mut cmd_parts = Vec::with_capacity(1 + run_args.len());
    cmd_parts.push(exe);
    cmd_parts.extend(run_args);

    match os {
        HostOs::Linux => {
            let desktop_id = format!("{pkg}.Shiraz");
            let desktop_file = apps_dir.join(format!("{desktop_id}.desktop"));
            reject_if_symlink(&desktop_file)?;

            let mut installed_icon: Option<PathBuf> = None;
            if let Some(src_icon) = opts.icon_path.as_deref().filter(|p| p.is_file()) {
                let parent = apps_dir.parent().unwrap_or(&apps_dir);
                let icons_dir = parent.join("icons/hicolor/256x256/apps");
                std::fs::create_dir_all(&icons_dir)
                    .map_err(|err| DesktopError::io(&icons_dir, err))?;
                let target_icon = icons_dir.join(format!("{desktop_id}.png"));
                reject_if_symlink(&target_icon)?;
                let icon_bytes =
                    std::fs::read(src_icon).map_err(|err| DesktopError::io(src_icon, err))?;
                atomic_write_file(&target_icon, &icon_bytes, 0o644, false)?;
                installed_icon = Some(target_icon);
            }

            let mut exec_parts: Vec<String> = Vec::new();
            if let Some(pp) = opts.pythonpath.as_deref().filter(|s| !s.is_empty()) {
                exec_parts.push("env".to_owned());
                exec_parts.push(format!("PYTHONPATH={pp}"));
            }
            exec_parts.extend(cmd_parts);
            let mut quoted_exec = Vec::with_capacity(exec_parts.len());
            for part in &exec_parts {
                quoted_exec.push(desktop_exec_quote(part)?);
            }
            let exec_line = quoted_exec.join(" ");
            let icon_val = match installed_icon.as_ref() {
                Some(p) => desktop_escape_string(&p.to_string_lossy()),
                None => "application-x-executable".to_owned(),
            };

            let lines = [
                "[Desktop Entry]".to_owned(),
                "Type=Application".to_owned(),
                "Version=1.0".to_owned(),
                format!("Name={}", desktop_escape_string(&display_label)),
                format!("Comment=Android application ({pkg}) via Shiraz"),
                format!("Exec={exec_line}"),
                format!("Icon={icon_val}"),
                "Terminal=false".to_owned(),
                "Categories=Utility;".to_owned(),
                format!("StartupWMClass={}", desktop_escape_string(&desktop_id)),
                "X-Purism-FormFactor=Workstation;Mobile;".to_owned(),
                format!("X-Shiraz-Package={}", desktop_escape_string(pkg)),
                format!(
                    "X-Shiraz-APK={}",
                    desktop_escape_string(&apk.to_string_lossy())
                ),
            ];
            let body = format!("{}\n", lines.join("\n"));
            atomic_write_file(&desktop_file, body.as_bytes(), 0o644, false)?;
            Ok(DesktopInstallResult {
                os: "linux".to_owned(),
                package: pkg.to_owned(),
                label: display_label,
                launcher: desktop_file,
                icon: installed_icon,
                metadata: None,
            })
        }
        HostOs::Darwin => {
            let version = opts.shiraz_version.as_deref().unwrap_or("0.0.0");
            let try_icns = opts.system.is_none();
            let (bundle, icon, meta) = install_darwin_app(
                &apps_dir,
                &apk,
                pkg,
                &display_label,
                &safe_name,
                opts.icon_path.as_deref(),
                &cmd_parts,
                opts.pythonpath.as_deref(),
                version,
                try_icns,
            )?;
            Ok(DesktopInstallResult {
                os: "darwin".to_owned(),
                package: pkg.to_owned(),
                label: display_label,
                launcher: bundle,
                icon,
                metadata: Some(meta),
            })
        }
        HostOs::Windows => {
            let (launcher_cmd, icon, meta_path) = install_windows_menu(
                &apps_dir,
                &apk,
                pkg,
                &display_label,
                &safe_name,
                opts.icon_path.as_deref(),
                &cmd_parts,
                opts.pythonpath.as_deref(),
                opts.sandbox,
                opts.allow_network,
            )?;
            Ok(DesktopInstallResult {
                os: "windows".to_owned(),
                package: pkg.to_owned(),
                label: display_label,
                launcher: launcher_cmd,
                icon,
                metadata: Some(meta_path),
            })
        }
    }
}

/// Removes a Shiraz-managed desktop launcher for `package_name` on `system`.
pub fn uninstall_desktop_app(
    package_name: &str,
    applications_dir: Option<&Path>,
    system: Option<HostOs>,
) -> Result<Vec<PathBuf>> {
    let pkg = validate_desktop_package(package_name)?;
    let os = system.unwrap_or_else(|| HostOs::current().unwrap_or(HostOs::Linux));
    let env = current_env();
    let apps_dir = match applications_dir {
        Some(dir) => dir.to_path_buf(),
        None => default_applications_dir(os, &env)?,
    };
    if !apps_dir.is_dir() {
        return Ok(Vec::new());
    }

    match os {
        HostOs::Linux => {
            let mut removed = Vec::new();
            let desktop_id = format!("{pkg}.Shiraz");
            let desktop_file = apps_dir.join(format!("{desktop_id}.desktop"));
            if let Ok(meta) = std::fs::symlink_metadata(&desktop_file)
                && !meta.file_type().is_symlink()
                && meta.is_file()
            {
                let text = std::fs::read_to_string(&desktop_file).unwrap_or_default();
                if text.contains(&format!("X-Shiraz-Package={pkg}")) {
                    std::fs::remove_file(&desktop_file)
                        .map_err(|err| DesktopError::io(&desktop_file, err))?;
                    removed.push(desktop_file);
                }
            }
            let icon_file = apps_dir
                .parent()
                .unwrap_or(&apps_dir)
                .join("icons/hicolor/256x256/apps")
                .join(format!("{desktop_id}.png"));
            if let Ok(meta) = std::fs::symlink_metadata(&icon_file)
                && !meta.file_type().is_symlink()
                && meta.is_file()
            {
                std::fs::remove_file(&icon_file)
                    .map_err(|err| DesktopError::io(&icon_file, err))?;
                removed.push(icon_file);
            }
            Ok(removed)
        }
        HostOs::Darwin => uninstall_darwin_apps(&apps_dir, pkg),
        HostOs::Windows => uninstall_windows_menu(&apps_dir, pkg),
    }
}
