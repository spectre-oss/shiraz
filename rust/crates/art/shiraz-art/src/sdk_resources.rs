// SPDX-License-Identifier: GPL-3.0-only
//! Optional resource-only packages prepared locally from Android platform
//! jars. Never add SDK classes to ART or mount the Android SDK in a guest.
#![forbid(unsafe_code)]
use crate::{ArtError, Result, RuntimeInputs};
use shiraz_apk::{ResourceTable, manifest::inspect_manifest, zip_bounds::BoundedZip};
use shiraz_types::android::SdkLevel;
use std::fs::{self, File};
use std::io::{BufReader, Read, Seek, Write};
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

const MANIFEST: &str = "AndroidManifest.xml";
const TABLE: &str = "resources.arsc";
const MAX_RESOURCE: u64 = 64 * 1024 * 1024;
const MAX_ARCHIVE: u64 = 256 * 1024 * 1024;
const OK: u32 = 0x0104_000a;

fn package(root: &Path, sdk: SdkLevel) -> PathBuf {
    root.join("build/framework-res")
        .join(format!("sdk-{sdk}.apk"))
}

// Enforce the total expanded-size budget checked by BoundedZip even if
// an input stream does not agree with the central directory.
fn read<R: Read + Seek>(source: &mut BoundedZip<R>, name: &str, limit: u64) -> Result<Vec<u8>> {
    let size = source
        .entry(name)
        .ok_or_else(|| ArtError::Format(format!("Missing platform resource {name}")))?
        .size;
    let bytes = source.read_entry(name, Some(size.min(limit)))?;
    if bytes.len() as u64 != size {
        return Err(ArtError::Format(format!(
            "Truncated platform resource {name}"
        )));
    }
    Ok(bytes)
}

fn resource_directory(path: &Path) -> &Path {
    path.parent().expect("fixed framework resource directory")
}

fn check_directory(path: &Path) -> Result<()> {
    if !resource_directory(path).symlink_metadata()?.is_dir() {
        return Err(ArtError::Format(
            "Expected a framework resource directory".into(),
        ));
    }
    Ok(())
}

fn package_size(path: &Path) -> Result<Option<u64>> {
    match path.symlink_metadata() {
        Ok(m) if m.is_file() => Ok(Some(m.len())),
        Ok(_) => Err(ArtError::Format(
            "Expected a regular framework resource file".into(),
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

impl RuntimeInputs {
    /// Select only the requested level. If it was never prepared, preserve
    /// the packaged runtime's original resource path and requirements.
    pub(crate) fn for_sdk(mut self, root: &Path, sdk: SdkLevel) -> Result<Self> {
        let path = package(root, sdk);
        let Some(size) = package_size(&path)? else {
            return Ok(self);
        };
        check_directory(&path)?;
        if size == 0 || size > MAX_ARCHIVE {
            return Err(ArtError::Format(format!(
                "Invalid resource package for SDK {sdk}"
            )));
        }
        for item in &mut self.required {
            if item == &self.framework_resources {
                *item = path.clone();
            }
        }
        self.framework_resources = path;
        Ok(self)
    }
}

/// Install from a trusted local platform jar. The input archive is bounded
/// and never extracted by pathname. A failed import keeps the prior package.
pub fn install(root: &Path, jar: &Path, sdk: SdkLevel) -> Result<PathBuf> {
    let file = File::open(jar)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > MAX_ARCHIVE {
        return Err(ArtError::Format(
            "Expected an Android platform jar under 256 MiB".into(),
        ));
    }
    let mut source = BoundedZip::open_with_limits(
        BufReader::new(file),
        true,
        MAX_ARCHIVE,
        MAX_RESOURCE,
        MAX_RESOURCE,
        MAX_RESOURCE,
    )?;
    let bytes = read(&mut source, MANIFEST, 2 * 1024 * 1024)?;
    let manifest = inspect_manifest(&bytes)?;
    let version = sdk.to_string();
    if manifest.package != "android"
        || manifest.version_code.as_deref() != Some(&version)
        || manifest.min_sdk.as_deref() != Some(&version)
    {
        return Err(ArtError::Format(format!(
            "Expected the Android SDK {sdk} platform manifest"
        )));
    }
    let table = read(&mut source, TABLE, MAX_RESOURCE)?;
    let dest = package(root, sdk);
    let dir = resource_directory(&dest);
    fs::create_dir_all(dir)?;
    check_directory(&dest)?;
    package_size(&dest)?;
    let mut temp = NamedTempFile::new_in(dir)?;
    let mut out = ZipWriter::new(temp.as_file_mut());
    let stored = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Stored)
        .with_alignment(4);
    out.start_file(MANIFEST, stored)?;
    out.write_all(&bytes)?;
    out.start_file(TABLE, stored)?;
    out.write_all(&table)?;
    let parsed = ResourceTable::parse(table)?;
    if parsed.values(OK)?.is_empty() {
        return Err(ArtError::Format(
            "Missing platform string android.R.string.ok".into(),
        ));
    }
    drop(parsed);
    let entries = source
        .entries()
        .iter()
        .filter(|entry| entry.name.starts_with("res/") && !entry.name.ends_with('/'))
        .map(|entry| entry.name.clone())
        .collect::<Vec<_>>();
    if entries.is_empty() {
        return Err(ArtError::Format(
            "Platform jar contains no compiled resources".into(),
        ));
    }
    for name in entries {
        if name
            .split('/')
            .any(|part| part.is_empty() || part == "." || part.chars().any(char::is_control))
        {
            return Err(ArtError::Format("Invalid platform resource path".into()));
        }
        let bytes = read(&mut source, &name, MAX_RESOURCE)?;
        out.start_file(&name, stored)?;
        out.write_all(&bytes)?;
    }
    let file = out.finish()?;
    if file.metadata()?.len() > MAX_ARCHIVE {
        return Err(ArtError::Format(
            "Compiled framework resources exceed 256 MiB".into(),
        ));
    }
    file.sync_all()?;
    temp.persist(&dest).map_err(|e| e.error)?;
    Ok(dest)
}

#[cfg(test)]
mod tests;
