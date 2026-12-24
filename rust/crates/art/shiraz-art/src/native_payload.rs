// SPDX-License-Identifier: GPL-3.0-only
//! Bounded extraction of architecture-matched ELF64 `ET_DYN` native libraries from APKs
//! (`native_payload.py`). Uses `zip::ZipArchive` directly to reject ZIP symlinks (`S_IFLNK`).

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_apk::{MAX_NATIVE_ENTRY, inspect_elf};
use zip::ZipArchive;

use crate::error::{ArtError, Result};

const MAX_APK_ENTRIES: usize = 100_000;
// Split-heavy apps can contain hundreds of small libraries and data sidecars.
// Keep the per-entry and aggregate uncompressed byte limits independent.
const MAX_SELECTED_LIBS: usize = 512;
const MAX_TOTAL_NATIVE_BYTES: u64 = 512 * 1024 * 1024;
const ZIP_S_IFMT: u32 = 0o170000;
const ZIP_S_IFLNK: u32 = 0o120000;

pub const RESERVED: [&str; 10] = [
    "libc.so",
    "libdl.so",
    "libm.so",
    "liblog.so",
    "libandroid.so",
    "libjnigraphics.so",
    "libEGL.so",
    "libGLESv2.so",
    "libGLESv3.so",
    "libstdc++.so",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedNativeLib {
    pub name: String,
    pub apk_entry: String,
    pub bytes: u64,
    pub sha256: String,
}

fn format_lower_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn is_valid_lib_filename(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("lib") else {
        return false;
    };
    let Some(stem) = rest.strip_suffix(".so") else {
        return false;
    };
    !stem.is_empty()
        && stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'+' | b'.' | b'-'))
}

struct CleanupDir<'a> {
    path: &'a Path,
    armed: bool,
}

impl Drop for CleanupDir<'_> {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_dir_all(self.path);
        }
    }
}

/// Extracts bounded architecture-matched ELF64 `ET_DYN` shared libraries from `apk` into `destination`.
pub fn extract_native(
    apk: &Path,
    destination: &Path,
    architecture: &str,
    max_native_entry: Option<u64>,
) -> Result<Vec<ExtractedNativeLib>> {
    let (abi, machine): (&str, u16) = match architecture {
        "x86_64" => ("x86_64", 62),
        "aarch64" => ("arm64-v8a", 183),
        _ => {
            return Err(ArtError::Format(
                "Unsupported native payload architecture".to_owned(),
            ));
        }
    };
    let cap = max_native_entry.unwrap_or(MAX_NATIVE_ENTRY);
    let prefix = format!("lib/{abi}/");

    if destination.symlink_metadata().is_ok() {
        return Err(ArtError::Format(
            "Native library destination must be new".to_owned(),
        ));
    }

    let file = File::open(apk)?;
    let mut archive = ZipArchive::new(BufReader::new(file))?;
    if archive.len() > MAX_APK_ENTRIES {
        return Err(ArtError::Format("Too many APK entries".to_owned()));
    }

    let mut selected: Vec<(usize, String, String, u64)> = Vec::new();
    let mut total_bytes: u64 = 0;
    let mut seen_names: HashSet<String> = HashSet::new();

    for idx in 0..archive.len() {
        let entry = archive.by_index_raw(idx)?;
        let entry_name = entry.name().to_owned();
        if !entry_name.starts_with(&prefix) || entry.is_dir() {
            continue;
        }
        let declared_size = entry.size();
        total_bytes = total_bytes.checked_add(declared_size).ok_or_else(|| {
            ArtError::Format("APK native payload exceeds package budget".to_owned())
        })?;
        if selected.len() >= MAX_SELECTED_LIBS || total_bytes > MAX_TOTAL_NATIVE_BYTES {
            return Err(ArtError::Format(
                "APK native payload exceeds package budget".to_owned(),
            ));
        }

        let name = entry_name[prefix.len()..].to_owned();
        if !is_valid_lib_filename(&name)
            || seen_names.contains(&name)
            || RESERVED.contains(&name.as_str())
        {
            return Err(ArtError::Format(
                "Unsafe, duplicate or reserved Android native library name".to_owned(),
            ));
        }
        let is_symlink = entry
            .unix_mode()
            .is_some_and(|mode| (mode & ZIP_S_IFMT) == ZIP_S_IFLNK);
        if entry.encrypted() || declared_size > cap || is_symlink {
            return Err(ArtError::Format(
                "Unsupported Android native library entry".to_owned(),
            ));
        }
        seen_names.insert(name.clone());
        selected.push((idx, entry_name, name, declared_size));
    }

    std::fs::create_dir_all(destination)?;
    let mut cleanup = CleanupDir {
        path: destination,
        armed: true,
    };
    let mut result = Vec::with_capacity(selected.len());
    let mut cumulative_bytes: u64 = 0;

    for (idx, apk_entry, name, declared_size) in selected {
        let entry = archive.by_index(idx)?;
        let mut data = Vec::new();
        let read_limit = cap.min(declared_size).saturating_add(1);
        entry.take(read_limit).read_to_end(&mut data)?;
        let actual_len = data.len() as u64;
        if actual_len != declared_size || actual_len > cap {
            return Err(ArtError::Format(
                "Native payload entry size mismatch or exceeds limit".to_owned(),
            ));
        }
        cumulative_bytes = cumulative_bytes
            .checked_add(actual_len)
            .filter(|&sum| sum <= MAX_TOTAL_NATIVE_BYTES)
            .ok_or_else(|| {
                ArtError::Format("APK native payload exceeds package budget".to_owned())
            })?;
        if shiraz_apk::dex::is_native_sidecar(&data) {
            continue;
        }
        if data.len() < 64 || &data[..6] != b"\x7fELF\x02\x01" {
            return Err(ArtError::Format(format!(
                "Native payload must be little-endian {architecture} ET_DYN ELF"
            )));
        }
        let e_type = u16::from_le_bytes([data[16], data[17]]);
        let e_machine = u16::from_le_bytes([data[18], data[19]]);
        if e_type != 3 || e_machine != machine {
            return Err(ArtError::Format(format!(
                "Native payload must be little-endian {architecture} ET_DYN ELF"
            )));
        }
        inspect_elf(&data)?;

        std::fs::write(destination.join(&name), &data)?;
        let mut hasher = Sha256Hasher::new();
        hasher.update(&data);
        result.push(ExtractedNativeLib {
            name,
            apk_entry,
            bytes: actual_len,
            sha256: format_lower_hex(&hasher.finalize()),
        });
    }

    cleanup.armed = false;
    Ok(result)
}
