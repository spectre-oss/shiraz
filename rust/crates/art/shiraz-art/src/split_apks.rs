// SPDX-License-Identifier: GPL-3.0-only
//! Configuration APKs are mounted individually, never added to the class path.
#![forbid(unsafe_code)]

use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;

use shiraz_apk::{ApkReport, BoundedZip, inspect_apk_reader, is_native_so_path};

use crate::{ArtError, Result};

pub(crate) struct Split {
    pub name: String,
    pub path: PathBuf,
    pub digest: String,
    pub native_abis: Vec<String>,
}

pub(crate) fn inspect(
    path: PathBuf,
    base: &ApkReport,
    native: bool,
    budget: &mut u64,
) -> Result<Split> {
    let mut file = BufReader::new(File::open(&path)?);
    let zip = BoundedZip::open(&mut file, true)?;
    for entry in zip.entries() {
        *budget = budget
            .checked_sub(entry.size)
            .ok_or_else(|| ArtError::Format("Total split size limit exceeded".into()))?;
        let name = entry.name.as_str();
        let common = matches!(name, "AndroidManifest.xml" | "stamp-cert-sha256")
            || name.starts_with("META-INF/");
        let allowed = if native {
            is_native_so_path(name)
        } else {
            name == "resources.arsc" || name.starts_with("res/") || name.starts_with("assets/")
        };
        if !common && !allowed {
            return Err(ArtError::Format(
                "Unexpected code or content in configuration split".into(),
            ));
        }
    }
    if !native && !zip.contains("resources.arsc") {
        return Err(ArtError::Format(
            "Missing resource table in configuration split".into(),
        ));
    }
    drop(zip);
    let info = inspect_apk_reader(&mut file, false, None)?;
    let part = &info.manifest;
    if part.package != base.manifest.package
        || part.version_code != base.manifest.version_code
        || part.version_code_major != base.manifest.version_code_major
    {
        return Err(ArtError::Format(
            "Split package/version does not match the base APK".into(),
        ));
    }
    let name = part.split_name.as_deref().unwrap_or_default();
    if name.is_empty()
        || name.len() > 245
        || name
            .split('.')
            .any(|s| s.is_empty() || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
    {
        return Err(ArtError::Format("Invalid configuration split name".into()));
    }
    if part.application_has_code.as_deref() != Some("false")
        || !info.dex.is_empty()
        || !part.activities.is_empty()
        || !part.services.is_empty()
        || !part.providers.is_empty()
        || !part.receivers.is_empty()
        || !part.activity_aliases.is_empty()
    {
        return Err(ArtError::Format(
            "Code and component splits are unsupported".into(),
        ));
    }
    if native && (!base.native_abis.is_empty() || info.native_abis.is_empty()) {
        return Err(ArtError::Format(
            "Expected a native-only split and a base without native libraries".into(),
        ));
    }
    Ok(Split {
        name: name.to_owned(),
        path,
        digest: info.apk_sha256,
        native_abis: info.native_abis,
    })
}
