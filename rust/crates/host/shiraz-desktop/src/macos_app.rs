// SPDX-License-Identifier: GPL-3.0-only
//! macOS per-APK `.app` bundle installation and uninstallation (`desktop_install.py`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use shiraz_platform::lock::atomic_write_file;

use crate::error::{DesktopError, Result, reject_if_symlink};
use crate::plist_xml::insert_privacy_descriptions;

pub use crate::darwin_bundle::{badged_icon, prepare_app_bundle};
pub use crate::plist_xml::{PlistValue, parse_xml_plist, serialize_xml_plist};

pub(crate) fn sh_quote(arg: &str) -> String {
    if !arg.is_empty()
        && arg.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'@' | b'%' | b'+' | b'=' | b':' | b',' | b'.' | b'/' | b'-' | b'_'
                )
        })
    {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('\'');
    for ch in arg.chars() {
        if ch == '\'' {
            out.push_str("'\"'\"'");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn find_in_path(tool: &str) -> bool {
    let Some(path_val) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_val).any(|dir| dir.join(tool).is_file())
}

fn convert_png_to_icns(png_path: &Path, icns_path: &Path) -> bool {
    if !cfg!(target_os = "macos") || !find_in_path("sips") || !find_in_path("iconutil") {
        return false;
    }
    let iconset = icns_path.with_extension("iconset");
    if iconset.exists() {
        let _ = std::fs::remove_dir_all(&iconset);
    }
    if std::fs::create_dir_all(&iconset).is_err() {
        return false;
    }
    let sizes = [
        (16, "icon_16x16.png"),
        (32, "icon_16x16@2x.png"),
        (32, "icon_32x32.png"),
        (64, "icon_32x32@2x.png"),
        (128, "icon_128x128.png"),
        (256, "icon_128x128@2x.png"),
        (256, "icon_256x256.png"),
        (512, "icon_256x256@2x.png"),
    ];
    let ok = (|| {
        for (px, filename) in sizes {
            let status = Command::new("sips")
                .args([
                    "-z",
                    &px.to_string(),
                    &px.to_string(),
                    &png_path.to_string_lossy(),
                    "--out",
                    &iconset.join(filename).to_string_lossy(),
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .ok()?;
            if !status.success() {
                return None;
            }
        }
        let status = Command::new("iconutil")
            .args([
                "-c",
                "icns",
                &iconset.to_string_lossy(),
                "-o",
                &icns_path.to_string_lossy(),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .ok()?;
        if status.success() && icns_path.is_file() {
            Some(())
        } else {
            None
        }
    })()
    .is_some();
    let _ = std::fs::remove_dir_all(&iconset);
    ok
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn install_darwin_app(
    apps_dir: &Path,
    apk: &Path,
    pkg: &str,
    display_label: &str,
    safe_name: &str,
    icon_path: Option<&Path>,
    cmd_parts: &[String],
    pythonpath: Option<&str>,
    version: &str,
    try_icns_convert: bool,
) -> Result<(PathBuf, Option<PathBuf>, PathBuf)> {
    let bundle = apps_dir.join(format!("{safe_name}.app"));
    reject_if_symlink(&bundle)?;

    let contents = bundle.join("Contents");
    let macos_dir = contents.join("MacOS");
    let resources_dir = contents.join("Resources");
    for dir in [&bundle, &contents, &macos_dir, &resources_dir] {
        reject_if_symlink(dir)?;
        std::fs::create_dir_all(dir).map_err(|err| DesktopError::io(dir, err))?;
    }

    let mut installed_icon: Option<PathBuf> = None;
    let mut icon_file_key: Option<&str> = None;
    if let Some(src_icon) = icon_path.filter(|p| p.is_file()) {
        let is_icns = src_icon
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("icns"));
        if is_icns {
            let target = resources_dir.join("AppIcon.icns");
            reject_if_symlink(&target)?;
            let bytes = std::fs::read(src_icon).map_err(|err| DesktopError::io(src_icon, err))?;
            atomic_write_file(&target, &bytes, 0o644, false)?;
            installed_icon = Some(target);
            icon_file_key = Some("AppIcon");
        } else {
            let target_icns = resources_dir.join("AppIcon.icns");
            if try_icns_convert && convert_png_to_icns(src_icon, &target_icns) {
                installed_icon = Some(target_icns);
                icon_file_key = Some("AppIcon");
            } else {
                let target_png = resources_dir.join("AppIcon.png");
                reject_if_symlink(&target_png)?;
                let bytes =
                    std::fs::read(src_icon).map_err(|err| DesktopError::io(src_icon, err))?;
                atomic_write_file(&target_png, &bytes, 0o644, false)?;
                installed_icon = Some(target_png);
                icon_file_key = Some("AppIcon.png");
            }
        }
    }

    let short_name: String = display_label.chars().take(64).collect();
    let mut info = BTreeMap::new();
    info.insert(
        "CFBundleIdentifier".to_owned(),
        PlistValue::String(format!("org.shiraz.app.{pkg}")),
    );
    info.insert(
        "CFBundleName".to_owned(),
        PlistValue::String(short_name.clone()),
    );
    info.insert(
        "CFBundleDisplayName".to_owned(),
        PlistValue::String(short_name),
    );
    info.insert(
        "CFBundleExecutable".to_owned(),
        PlistValue::String("launch".to_owned()),
    );
    info.insert(
        "CFBundlePackageType".to_owned(),
        PlistValue::String("APPL".to_owned()),
    );
    info.insert(
        "CFBundleShortVersionString".to_owned(),
        PlistValue::String(version.to_owned()),
    );
    info.insert(
        "CFBundleVersion".to_owned(),
        PlistValue::String(version.to_owned()),
    );
    info.insert("NSHighResolutionCapable".to_owned(), PlistValue::Bool(true));
    info.insert("ShirazManaged".to_owned(), PlistValue::Bool(true));
    info.insert(
        "ShirazPackageName".to_owned(),
        PlistValue::String(pkg.to_owned()),
    );
    info.insert(
        "ShirazApkPath".to_owned(),
        PlistValue::String(apk.to_string_lossy().into_owned()),
    );
    insert_privacy_descriptions(&mut info);
    if let Some(key) = icon_file_key {
        info.insert(
            "CFBundleIconFile".to_owned(),
            PlistValue::String(key.to_owned()),
        );
    }

    let plist_path = contents.join("Info.plist");
    reject_if_symlink(&plist_path)?;
    let plist_xml = serialize_xml_plist(&info);
    atomic_write_file(&plist_path, plist_xml.as_bytes(), 0o644, false)?;

    let mut script_lines = vec!["#!/bin/sh".to_owned(), "set -eu".to_owned()];
    if let Some(pp) = pythonpath.filter(|s| !s.is_empty()) {
        script_lines.push(format!(
            "export PYTHONPATH={}:\"${{PYTHONPATH:-}}\"",
            sh_quote(pp)
        ));
    }
    let quoted_cmd = cmd_parts
        .iter()
        .map(|a| sh_quote(a))
        .collect::<Vec<_>>()
        .join(" ");
    script_lines.push(format!("exec {quoted_cmd} \"$@\""));
    script_lines.push(String::new());

    let launcher_script = macos_dir.join("launch");
    reject_if_symlink(&launcher_script)?;
    atomic_write_file(
        &launcher_script,
        script_lines.join("\n").as_bytes(),
        0o755,
        false,
    )?;

    Ok((bundle, installed_icon, plist_path))
}

pub(crate) fn uninstall_darwin_apps(apps_dir: &Path, pkg: &str) -> Result<Vec<PathBuf>> {
    let mut removed = Vec::new();
    let Ok(entries) = std::fs::read_dir(apps_dir) else {
        return Ok(removed);
    };
    let mut candidates: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("app"))
        .collect();
    candidates.sort();

    for entry in candidates {
        let Ok(meta) = std::fs::symlink_metadata(&entry) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_dir() {
            continue;
        }
        let plist_path = entry.join("Contents").join("Info.plist");
        if !plist_path.is_file() {
            continue;
        }
        let Ok(bytes) = std::fs::read(&plist_path) else {
            continue;
        };
        let info = parse_xml_plist(&String::from_utf8_lossy(&bytes));
        if info.get("ShirazManaged") == Some(&PlistValue::Bool(true))
            && info.get("ShirazPackageName") == Some(&PlistValue::String(pkg.to_owned()))
        {
            std::fs::remove_dir_all(&entry).map_err(|err| DesktopError::io(&entry, err))?;
            removed.push(entry);
        }
    }
    Ok(removed)
}
