// SPDX-License-Identifier: GPL-3.0-only
//! Windows Start Menu `.cmd` launcher and `.shiraz.json` sidecar metadata management.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use shiraz_platform::lock::atomic_write_file;

use crate::error::{DesktopError, Result, reject_if_symlink};

/// Escapes `%` as `%%` and rejects `\n`, `\r`, `\0`, `"` for Windows batch scripts.
pub fn cmd_escape(value: &str) -> Result<String> {
    if value.chars().any(|c| matches!(c, '\n' | '\r' | '\0' | '"')) {
        return Err(DesktopError::InvalidArgument(format!(
            "Unsupported character for Windows batch argument: {value:?}"
        )));
    }
    Ok(value.replace('%', "%%"))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn install_windows_menu(
    apps_dir: &Path,
    apk: &Path,
    pkg: &str,
    display_label: &str,
    safe_name: &str,
    icon_path: Option<&Path>,
    cmd_parts: &[String],
    pythonpath: Option<&str>,
    sandbox: bool,
    allow_network: bool,
) -> Result<(PathBuf, Option<PathBuf>, PathBuf)> {
    let launcher_cmd = apps_dir.join(format!("{safe_name}.cmd"));
    reject_if_symlink(&launcher_cmd)?;

    let mut installed_icon: Option<PathBuf> = None;
    if let Some(src_icon) = icon_path.filter(|p| p.is_file()) {
        let ext = src_icon
            .extension()
            .and_then(|e| e.to_str())
            .filter(|e| !e.is_empty())
            .map(|e| format!(".{e}"))
            .unwrap_or_else(|| ".png".to_owned());
        let target_icon = apps_dir.join(format!("{safe_name}{ext}"));
        reject_if_symlink(&target_icon)?;
        let bytes = std::fs::read(src_icon).map_err(|err| DesktopError::io(src_icon, err))?;
        atomic_write_file(&target_icon, &bytes, 0o644, false)?;
        installed_icon = Some(target_icon);
    }

    let mut quoted_parts = Vec::with_capacity(cmd_parts.len());
    for arg in cmd_parts {
        quoted_parts.push(format!("\"{}\"", cmd_escape(arg)?));
    }
    let mut cmd_lines = vec!["@echo off".to_owned(), "setlocal".to_owned()];
    if let Some(pp) = pythonpath.filter(|s| !s.is_empty()) {
        cmd_lines.push(format!(
            "set \"PYTHONPATH={};%PYTHONPATH%\"",
            cmd_escape(pp)?
        ));
    }
    cmd_lines.push(format!("{} %*", quoted_parts.join(" ")));
    let cmd_body = format!("{}\r\n", cmd_lines.join("\r\n"));
    atomic_write_file(&launcher_cmd, cmd_body.as_bytes(), 0o644, false)?;

    let meta_path = apps_dir.join(format!("{pkg}.shiraz.json"));
    reject_if_symlink(&meta_path)?;
    let meta = json!({
        "allow_network": allow_network,
        "apk": apk.to_string_lossy(),
        "icon": installed_icon.as_ref().map(|p| p.to_string_lossy().into_owned()),
        "label": display_label,
        "launcher": launcher_cmd.to_string_lossy(),
        "managed": true,
        "package": pkg,
        "sandbox": sandbox,
    });
    let mut meta_text =
        serde_json::to_string_pretty(&meta).map_err(|err| DesktopError::Format(err.to_string()))?;
    meta_text.push('\n');
    atomic_write_file(&meta_path, meta_text.as_bytes(), 0o644, false)?;

    Ok((launcher_cmd, installed_icon, meta_path))
}

pub(crate) fn uninstall_windows_menu(apps_dir: &Path, pkg: &str) -> Result<Vec<PathBuf>> {
    let mut removed = Vec::new();
    let meta_path = apps_dir.join(format!("{pkg}.shiraz.json"));
    let Ok(meta_stat) = std::fs::symlink_metadata(&meta_path) else {
        return Ok(removed);
    };
    if meta_stat.file_type().is_symlink() || !meta_stat.is_file() {
        return Ok(removed);
    }

    let raw = std::fs::read_to_string(&meta_path).unwrap_or_default();
    let meta: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    if meta.get("managed").and_then(Value::as_bool) == Some(true)
        && meta.get("package").and_then(Value::as_str) == Some(pkg)
    {
        let Ok(apps_canon) = std::fs::canonicalize(apps_dir) else {
            return Ok(removed);
        };
        for key in ["launcher", "icon"] {
            let Some(target_str) = meta.get(key).and_then(Value::as_str) else {
                continue;
            };
            if target_str.is_empty() {
                continue;
            }
            let target_path = PathBuf::from(target_str);
            let Some(parent) = target_path.parent() else {
                continue;
            };
            if std::fs::canonicalize(parent).ok().as_ref() == Some(&apps_canon)
                && let Ok(t_meta) = std::fs::symlink_metadata(&target_path)
                && !t_meta.file_type().is_symlink()
                && t_meta.is_file()
            {
                std::fs::remove_file(&target_path)
                    .map_err(|err| DesktopError::io(&target_path, err))?;
                removed.push(target_path);
            }
        }
        std::fs::remove_file(&meta_path).map_err(|err| DesktopError::io(&meta_path, err))?;
        removed.push(meta_path);
    }
    Ok(removed)
}
