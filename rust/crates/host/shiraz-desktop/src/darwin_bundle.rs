// SPDX-License-Identifier: GPL-3.0-only
//! Per-run macOS `Shiraz.app` bundle staging and badged Dock `.icns` (`darwin_app.py`).

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_apk::extract_icon;
use shiraz_platform::lock::atomic_write_file;

use crate::error::{DesktopError, Result, reject_if_symlink};
use crate::plist_xml::{PlistValue, insert_privacy_descriptions, serialize_xml_plist};

const MAX_DARWIN_VM_BYTES: u64 = 64 * 1024 * 1024;
const MAX_ICNS_BYTES: u64 = 4 * 1024 * 1024;
const MACHO_64_LE_MAGIC: &[u8; 4] = b"\xcf\xfa\xed\xfe";

/// Generates a badged `.icns` for an APK using `icons/shiraz-badge`, or returns `None`.
pub fn badged_icon(apk: &Path, work: &Path, icons: &Path) -> Option<PathBuf> {
    let helper = icons.join("shiraz-badge");
    let mark = icons.join("shiraz-mark.png");
    if !helper.is_file() || !mark.is_file() {
        return None;
    }
    let target = work.join("dock.icns");
    let source = work.join("icon");
    if target.is_file()
        && let (Ok(tm), Ok(hm), Ok(am)) = (
            target.metadata().and_then(|m| m.modified()),
            helper.metadata().and_then(|m| m.modified()),
            apk.metadata().and_then(|m| m.modified()),
        )
        && tm >= hm.max(am)
    {
        return Some(target);
    }
    if reject_if_symlink(&source).is_err() || reject_if_symlink(&target).is_err() {
        return None;
    }
    if extract_icon(apk, &source).is_err() {
        return None;
    }
    let status = Command::new(&helper)
        .args([&source, &mark, &target])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?;
    if status.success() && target.is_file() {
        Some(target)
    } else {
        None
    }
}

/// Copies an unchanged 64-bit Mach-O ART executable into `work/host/Shiraz.app/Contents/`.
pub fn prepare_app_bundle(
    work: &Path,
    vm: &Path,
    host: &Path,
    package: &str,
    icon: Option<&Path>,
    name: Option<&str>,
    version: Option<&str>,
) -> Result<PathBuf> {
    let vm_canon = std::fs::canonicalize(vm)
        .map_err(|_| DesktopError::Format("Invalid Darwin ART executable".to_owned()))?;
    let vm_meta = std::fs::metadata(&vm_canon).map_err(|err| DesktopError::io(&vm_canon, err))?;
    if !vm_meta.is_file() || vm_meta.len() > MAX_DARWIN_VM_BYTES {
        return Err(DesktopError::Format(
            "Invalid Darwin ART executable".to_owned(),
        ));
    }
    let mut magic = [0u8; 4];
    {
        let mut f = File::open(&vm_canon).map_err(|err| DesktopError::io(&vm_canon, err))?;
        if f.read_exact(&mut magic).is_err() || &magic != MACHO_64_LE_MAGIC {
            return Err(DesktopError::Format(
                "Darwin ART must be a 64-bit Mach-O executable".to_owned(),
            ));
        }
    }

    let app_dir = work.join("host").join("Shiraz.app");
    let contents = app_dir.join("Contents");
    let macos_dir = contents.join("MacOS");
    let executable = macos_dir.join("ShirazHost");
    for dir in [&work.join("host"), &app_dir, &contents, &macos_dir] {
        reject_if_symlink(dir).map_err(|_| {
            DesktopError::Format("Darwin app bundle directory must not be a symlink".to_owned())
        })?;
        std::fs::create_dir_all(dir).map_err(|err| DesktopError::io(dir, err))?;
    }

    let display = match name {
        Some(n) if !n.trim().is_empty() && !n.contains('\0') => n.trim().to_owned(),
        _ => "Shiraz".to_owned(),
    };
    let digest = Sha256Hasher::digest(package.as_bytes());
    let mut hex = String::with_capacity(24);
    for &b in &digest[..12] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    let short_ver = version.filter(|s| !s.is_empty()).unwrap_or("0.0.0");
    let short_display: String = display.chars().take(64).collect();

    let mut info = BTreeMap::new();
    info.insert(
        "CFBundleIdentifier".to_owned(),
        PlistValue::String(format!("org.shiraz.apk.{hex}")),
    );
    info.insert(
        "CFBundleName".to_owned(),
        PlistValue::String(short_display.clone()),
    );
    info.insert(
        "CFBundleDisplayName".to_owned(),
        PlistValue::String(short_display),
    );
    info.insert(
        "CFBundleExecutable".to_owned(),
        PlistValue::String("ShirazHost".to_owned()),
    );
    info.insert(
        "CFBundlePackageType".to_owned(),
        PlistValue::String("APPL".to_owned()),
    );
    info.insert(
        "CFBundleShortVersionString".to_owned(),
        PlistValue::String(short_ver.to_owned()),
    );
    info.insert(
        "CFBundleVersion".to_owned(),
        PlistValue::String(short_ver.to_owned()),
    );
    info.insert("NSHighResolutionCapable".to_owned(), PlistValue::Bool(true));
    insert_privacy_descriptions(&mut info);

    if let Some(icns) = icon.filter(|p| p.is_file()) {
        let icon_meta = std::fs::metadata(icns).map_err(|err| DesktopError::io(icns, err))?;
        let data = std::fs::read(icns).map_err(|err| DesktopError::io(icns, err))?;
        if icon_meta.len() > MAX_ICNS_BYTES || !data.starts_with(b"icns") {
            return Err(DesktopError::Format(
                "Darwin app icon must be an .icns file".to_owned(),
            ));
        }
        let resources = contents.join("Resources");
        let target = resources.join("Shiraz.icns");
        reject_if_symlink(&resources).map_err(|_| {
            DesktopError::Format("Darwin app resources must not be symlinks".to_owned())
        })?;
        reject_if_symlink(&target).map_err(|_| {
            DesktopError::Format("Darwin app resources must not be symlinks".to_owned())
        })?;
        std::fs::create_dir_all(&resources).map_err(|err| DesktopError::io(&resources, err))?;
        let needs_write = !target.is_file() || std::fs::read(&target).ok().as_ref() != Some(&data);
        if needs_write {
            atomic_write_file(&target, &data, 0o644, false)?;
        }
        info.insert(
            "CFBundleIconFile".to_owned(),
            PlistValue::String("Shiraz".to_owned()),
        );
    }

    reject_if_symlink(&executable).map_err(|_| {
        DesktopError::Format("Darwin app executable must not be a symlink".to_owned())
    })?;
    let vm_bytes = std::fs::read(&vm_canon).map_err(|err| DesktopError::io(&vm_canon, err))?;
    atomic_write_file(&executable, &vm_bytes, 0o755, false)?;

    let metadata = contents.join("Info.plist");
    reject_if_symlink(&metadata).map_err(|_| {
        DesktopError::Format("Darwin bundle metadata must not be a symlink".to_owned())
    })?;
    let plist_xml = serialize_xml_plist(&info);
    atomic_write_file(&metadata, plist_xml.as_bytes(), 0o644, false)?;

    let libraries = contents.join("lib64");
    let lib_target = std::fs::canonicalize(host.join("lib64"))
        .map_err(|err| DesktopError::io(host.join("lib64"), err))?;
    match std::fs::symlink_metadata(&libraries) {
        Ok(meta) if meta.file_type().is_symlink() => {
            let existing = std::fs::canonicalize(&libraries).ok();
            if existing.as_ref() != Some(&lib_target) {
                return Err(DesktopError::Format(
                    "Darwin app library link points outside its ART host".to_owned(),
                ));
            }
        }
        Ok(_) => {
            return Err(DesktopError::Format(
                "Darwin app library link is occupied".to_owned(),
            ));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            #[cfg(unix)]
            std::os::unix::fs::symlink(&lib_target, &libraries)
                .map_err(|e| DesktopError::io(&libraries, e))?;
        }
        Err(err) => return Err(DesktopError::io(&libraries, err)),
    }

    Ok(executable)
}
