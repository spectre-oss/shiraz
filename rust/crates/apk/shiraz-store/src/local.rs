// SPDX-License-Identifier: GPL-3.0-only
//! Bounded host-owned store state. No paths are derived from release tags or asset names.
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;

use serde::{Serialize, de::DeserializeOwned};
use tempfile::NamedTempFile;

use crate::{Invalid, Result};

pub(super) fn read<T: DeserializeOwned>(path: &Path, limit: u64) -> Result<Option<T>> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if !meta.is_file() || meta.len() > limit {
        return Err(Invalid(
            "Expected a bounded, regular store data file".into(),
        ));
    }
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(Invalid("Store data file exceeded its size limit".into()));
    }
    Ok(Some(serde_json::from_slice(&bytes)?))
}

pub(super) fn save(path: &Path, data: &impl Serialize, limit: u64) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let bytes = serde_json::to_vec(data)?;
    if bytes.len() as u64 > limit {
        return Err(Invalid("Store data file exceeded its size limit".into()));
    }
    let mut temp = NamedTempFile::new_in(parent)?;
    temp.write_all(&bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|e| e.error)?;
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    Ok(())
}
