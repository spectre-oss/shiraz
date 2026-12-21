// SPDX-License-Identifier: GPL-3.0-only
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use shiraz_types::Sha256;
use shiraz_verify::{VerifiedSignature, verify_apk_path};
use tempfile::{NamedTempFile, TempPath};

use crate::{Client, Invalid, Result, Selection};

pub(super) const MAX_APK: u64 = 512 * 1024 * 1024;

#[derive(Debug)]
pub struct Download {
    pub path: PathBuf,
    pub verified: VerifiedSignature,
    pub cached: bool,
    // Legacy GitHub assets may lack a digest. Stay temporary until the
    // library has checked the actual signer, package and version code.
    _temporary: Option<TempPath>,
}

impl Download {
    pub(super) fn cached(path: PathBuf, digest: &Sha256, size: u64) -> Result<Self> {
        let verified = verify(&path, Some(digest), size)?;
        Ok(Self {
            path,
            verified,
            cached: true,
            _temporary: None,
        })
    }

    pub(super) fn retain(&mut self, path: PathBuf) -> Result<()> {
        if self.path != path {
            std::fs::File::open(&self.path)?.sync_all()?;
            if let Some(temp) = self._temporary.take() {
                temp.persist(&path).map_err(|e| e.error)?;
            } else {
                fs::rename(&self.path, &path)?;
            }
            self.path = path;
        }
        Ok(())
    }
}

fn verify(path: &Path, expected: Option<&Sha256>, size: u64) -> Result<VerifiedSignature> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() != size {
        return Err(Invalid(
            "Downloaded APK size differs from GitHub metadata".into(),
        ));
    }
    let verified = verify_apk_path(path)?;
    if expected.is_some_and(|digest| digest != &verified.apk_sha256) {
        return Err(Invalid("APK SHA-256 mismatch".into()));
    }
    Ok(verified)
}

fn copy_exact(reader: impl Read, mut file: impl Write, size: u64) -> Result<()> {
    if size == 0 || size > MAX_APK || io::copy(&mut reader.take(size + 1), &mut file)? != size {
        return Err(Invalid("Truncated or oversized GitHub APK".into()));
    }
    file.flush()?;
    Ok(())
}

impl Client {
    /// Explicit output paths never replace another file. For a launch, use
    /// the digest as the cache key and recheck both digest and signature on hits.
    pub fn download(
        &self,
        selection: &Selection,
        cache: &Path,
        output: Option<&Path>,
        pin: Option<&Sha256>,
    ) -> Result<Download> {
        let asset = &selection.asset;
        if asset.size == 0 || asset.size > MAX_APK {
            return Err(Invalid("APK must be between 1 byte and 512 MiB".into()));
        }
        let published = asset.published_digest()?;
        if let (Some(a), Some(b)) = (&published, pin)
            && a != b
        {
            return Err(Invalid(
                "The requested SHA-256 differs from GitHub metadata".into(),
            ));
        }
        let expected = published.as_ref().or(pin);
        let dir = if let Some(path) = output {
            if path.symlink_metadata().is_ok() {
                return Err(Invalid("Output file already exists".into()));
            }
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."))
        } else {
            fs::create_dir_all(cache)?;
            cache
        };
        let key = expected.map(|digest| cache.join(format!("{digest}.apk")));
        if output.is_none()
            && let Some(path) = &key
            && let Ok(verified) = verify(path, expected, asset.size)
        {
            return Ok(Download {
                path: path.clone(),
                verified,
                cached: true,
                _temporary: None,
            });
        }
        let mut file = NamedTempFile::with_suffix_in(".apk", dir)?;
        let reader = self.asset_reader(&selection.repo, asset.id)?;
        copy_exact(reader, &mut file, asset.size)?;
        let verified = verify(file.path(), expected, asset.size)?;
        let (path, temporary) = if let Some(path) = output {
            file.persist_noclobber(path).map_err(|e| e.error)?;
            (path.to_path_buf(), None)
        } else if let Some(path) = key {
            file.persist(&path).map_err(|e| e.error)?;
            (path, None)
        } else {
            (file.path().to_path_buf(), Some(file.into_temp_path()))
        };
        Ok(Download {
            path,
            verified,
            cached: false,
            _temporary: temporary,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn short_long_and_unbounded_bodies_fail() {
        let mut out = Vec::new();
        assert!(copy_exact(&b"xy"[..], &mut out, 3).is_err());
        out.clear();
        assert!(copy_exact(&b"abcdef"[..], &mut out, 3).is_err());
        assert_eq!(out.len(), 4);
        out.clear();
        copy_exact(&b"abc"[..], &mut out, 3).unwrap();
        assert_eq!(out, b"abc");
        assert!(copy_exact(io::repeat(0), io::sink(), MAX_APK + 1).is_err());
    }
    #[test]
    fn never_reuse_unsigned_files() {
        let mut file = NamedTempFile::new().unwrap();
        file.write_all(b"not an apk").unwrap();
        assert!(matches!(
            verify(file.path(), None, 10),
            Err(crate::StoreError::Verification(_))
        ));
    }
}
