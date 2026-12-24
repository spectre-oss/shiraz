// SPDX-License-Identifier: GPL-3.0-only
//! Host-only profile ownership. A manifest package name is not proof that
//! another APK is entitled to the same data. The marker is outside all guest
//! mounts, including the directory containing Android preferences.
#![forbid(unsafe_code)]

use std::fs::OpenOptions;
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shiraz_platform::lock::{AdvisoryLock, LockMode, atomic_write_file, ensure_private_dir};
use shiraz_verify::verify_apk_path;

use crate::{ArtError, Result};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Owner {
    digest: String,
    signers: Vec<String>,
}

impl Owner {
    fn permits(&self, next: &Self) -> bool {
        self.digest == next.digest || (!self.signers.is_empty() && self.signers == next.signers)
    }
}

fn read_record(path: &Path) -> Result<Option<Vec<u8>>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let mut bytes = Vec::new();
    if !file.metadata()?.is_file() || file.take(4097).read_to_end(&mut bytes)? > 4096 {
        return Err(ArtError::Format("Invalid app identity record".into()));
    }
    Ok(Some(bytes))
}

fn legacy_matches(data: &Path, digest: &str) -> Result<bool> {
    if !data.try_exists()? || data.read_dir()?.next().is_none() {
        return Ok(true);
    }
    let Some(bytes) = read_record(&data.join(".package-install.json"))? else {
        return Ok(false);
    };
    let old: serde_json::Value = serde_json::from_slice(&bytes)?;
    Ok(old["version"] == 1 && old["sha256"].as_str() == Some(digest))
}

fn signers(path: &Path, digest: &str) -> Result<Vec<String>> {
    // Unsigned developer APKs are usable, but only identical bytes can
    // reopen their data. They cannot establish a trusted update relationship.
    let Ok(result) = verify_apk_path(path) else {
        return Ok(Vec::new());
    };
    if result.apk_sha256.as_ref() != digest {
        return Err(ArtError::Permission(
            "APK changed during verification".into(),
        ));
    }
    Ok(result
        .verified_signers_sha256
        .iter()
        .map(|s| s.as_ref().to_owned())
        .collect())
}

/// Return the package data directory, isolating a new publisher instead of
/// exposing another build's files. Registered services must match their
/// enrolled path, so a publisher mismatch rejects those launches.
pub(crate) fn profile(
    data: &Path,
    apk: &Path,
    digest: &str,
    splits: &[crate::split_apks::Split],
    registered: bool,
) -> Result<PathBuf> {
    let package = data
        .file_name()
        .ok_or_else(|| ArtError::Format("Missing package name".into()))?;
    let base = data
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| ArtError::Format("Missing profile root".into()))?;
    let owners = base.join(".owners");
    ensure_private_dir(&owners)?;
    let id = format!("{:x}", Sha256::digest(package.as_encoded_bytes()));
    let _guard = AdvisoryLock::acquire(
        &owners.join(format!("{id}.lock")),
        LockMode::Exclusive,
        true,
    )?;
    let record = owners.join(format!("{id}.json"));
    let previous: Option<Owner> = read_record(&record)?
        .as_deref()
        .map(serde_json::from_slice)
        .transpose()?;
    let key = if splits.is_empty() {
        digest.to_owned()
    } else {
        // Preserve the existing single native split key. All digests are
        // fixed-length and come from inspecting the staged bytes.
        let mut hash = Sha256::new();
        hash.update(digest);
        for split in splits {
            hash.update(b":");
            hash.update(&split.digest);
        }
        format!("{:x}", hash.finalize())
    };
    if previous.as_ref().is_some_and(|p| p.digest == key) {
        return Ok(data.to_owned());
    }

    let verified = signers(apk, digest)?;
    for split in splits {
        if signers(&split.path, &split.digest)? != verified
            || (verified.is_empty() && split.native_abis.is_empty())
        {
            return Err(ArtError::Permission(
                "Configuration split requires the same verified signer as the base APK".into(),
            ));
        }
    }
    let next = Owner {
        digest: key,
        signers: verified,
    };
    let allowed = match previous {
        Some(prev) => prev.permits(&next),
        None => legacy_matches(data, &next.digest)?,
    };
    if allowed {
        atomic_write_file(&record, &serde_json::to_vec(&next)?, 0o600, false)?;
        return Ok(data.to_owned());
    }
    if registered {
        return Err(ArtError::Permission(
            "This APK does not own the registered data directory".into(),
        ));
    }

    // Keep an unsigned build or a different publisher usable, without
    // replacing the original app's ownership or reading any of its files.
    let identity = if next.signers.is_empty() {
        next.digest
    } else {
        next.signers.join(",")
    };
    let profiles = base.join(".profiles");
    ensure_private_dir(&profiles)?;
    let scope = profiles.join(format!("{:x}", Sha256::digest(identity.as_bytes())));
    ensure_private_dir(&scope)?;
    let isolated = scope.join(package);
    if isolated.is_symlink() {
        return Err(ArtError::Permission("Invalid alternate app profile".into()));
    }
    eprintln!("shiraz: APK ownership differs or is unverified. Using a separate app profile.");
    Ok(isolated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn only_a_matching_signer_may_update_a_different_build() {
        let owner = |digest: &str, signers: &[&str]| Owner {
            digest: digest.into(),
            signers: signers.iter().map(|s| s.to_string()).collect(),
        };
        let saved = owner("one", &["first", "second"]);
        assert!(saved.permits(&owner("two", &["first", "second"])));
        assert!(!saved.permits(&owner("two", &["first"])));
        assert!(!saved.permits(&owner("two", &[])));
        assert!(!owner("one", &[]).permits(&owner("two", &[])));
    }
    #[test]
    fn unverified_namesakes_never_share_storage_or_replace_the_owner() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data/apps/example.app");
        let file = temp.path().join("unsigned");
        fs::write(&file, "unsigned").unwrap();
        let first = "a".repeat(64);
        let second = "b".repeat(64);
        let open = |digest: &str| profile(&data, &file, digest, &[], false).unwrap();
        assert_eq!(open(&first), data);
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("notes"), "private").unwrap();
        let other = open(&second);
        assert_ne!(other, data);
        assert!(!other.join("notes").exists());
        assert_eq!(open(&second), other);
        assert_eq!(open(&first), data);
        assert!(profile(&data, &file, &second, &[], true).is_err());
    }
    #[test]
    fn previous_install_must_match_before_first_claim() {
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path().join("data/apps/example.app");
        fs::create_dir_all(&data).unwrap();
        let file = temp.path().join("unsigned");
        fs::write(&file, "unsigned").unwrap();
        let digest = "d".repeat(64);
        crate::package_timestamps(&data, &digest).unwrap();
        assert_ne!(
            profile(&data, &file, &"a".repeat(64), &[], false).unwrap(),
            data
        );
        assert_eq!(profile(&data, &file, &digest, &[], false).unwrap(), data);
    }
}
