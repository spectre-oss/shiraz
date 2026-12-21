// SPDX-License-Identifier: GPL-3.0-only
//! Store installations are host metadata. Neither a tag nor a package name alone
//! authorizes another APK to take over an installed app's private profile.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use shiraz_apk::inspect_apk_path_with_cache;
use shiraz_types::{PackageName, Sha256};
use tempfile::TempDir;

use crate::download::MAX_APK;
use crate::releases::{valid_filename, valid_tag};
use crate::{Client, Download, Invalid, Repository, Result, Selection, clean, control, local};

const MAX_RECEIPTS: usize = 4096;
const MAX_STATE: u64 = 8 * 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub repo: Repository,
    pub package: PackageName,
    pub tag: String,
    pub asset: String,
    pub asset_id: u64,
    pub size: u64,
    pub version_code: u64,
    pub version_name: Option<String>,
    pub sha256: Sha256,
    pub signers: Vec<Sha256>,
}

fn key(repo: &Repository) -> String {
    repo.to_string().to_ascii_lowercase()
}

fn version_code(major: Option<&str>, minor: Option<&str>) -> Result<u64> {
    fn part(text: Option<&str>) -> Result<u64> {
        let s = text.unwrap_or("0");
        let value = match s.strip_prefix("0x") {
            Some(hex) => u32::from_str_radix(hex, 16),
            None => s.parse::<u32>(),
        };
        value
            .map(u64::from)
            .map_err(|_| Invalid("Invalid Android version code".into()))
    }
    Ok((part(major)? << 32) | part(minor)?)
}

impl Receipt {
    fn validate(&self) -> Result<()> {
        if self.signers.is_empty()
            || self.signers.windows(2).any(|s| s[0] >= s[1])
            || !valid_tag(&self.tag)
            || !valid_filename(&self.asset)
            || self.asset_id == 0
            || !(1..=MAX_APK).contains(&self.size)
            || self
                .version_name
                .as_ref()
                .is_some_and(|s| s.chars().count() > 128 || s.chars().any(control))
        {
            return Err(Invalid("Invalid local store installation record".into()));
        }
        Ok(())
    }

    /// Check release metadata without downloading an APK. A different asset
    /// is only a candidate until we can inspect its signed Android manifest.
    pub fn matches(&self, selected: &Selection) -> Result<bool> {
        Ok(key(&self.repo) == key(&selected.repo)
            && self.asset_id == selected.asset.id
            && self.asset == selected.asset.name
            && self.size == selected.asset.size
            && selected
                .asset
                .published_digest()?
                .is_none_or(|sha| sha == self.sha256))
    }

    fn inspect(selection: &Selection, apk: &Download) -> Result<Self> {
        let report = inspect_apk_path_with_cache(&apk.path, true, None)?;
        if report.apk_sha256 != apk.verified.apk_sha256.as_ref() {
            return Err(Invalid("Store APK changed during inspection".into()));
        }
        if !report.host_native_candidate {
            return Err(Invalid("The selected APK has no matching native libraries for this CPU. Use store versions and select another --asset.".into()));
        }
        let manifest = report.manifest;
        let record = Self {
            repo: selection.repo.clone(),
            package: PackageName::parse(&manifest.package)
                .map_err(|_| Invalid("Invalid Android package name in store APK".into()))?,
            tag: selection.tag.clone(),
            asset: selection.asset.name.clone(),
            asset_id: selection.asset.id,
            size: selection.asset.size,
            version_code: version_code(
                manifest.version_code_major.as_deref(),
                manifest.version_code.as_deref(),
            )?,
            version_name: manifest.version_name.map(|s| clean(&s, 128)),
            sha256: apk.verified.apk_sha256.clone(),
            signers: apk.verified.verified_signers_sha256.clone(),
        };
        record.validate()?;
        Ok(record)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstallMode {
    Install,
    Update,
    /// Explicit store run --version / --asset can open an older build in
    /// separate storage without changing the registered version.
    RunVersion,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Admission {
    Installed,
    Updated,
    Current,
    Historical,
}

fn admit(old: Option<&Receipt>, new: &Receipt, mode: InstallMode) -> Result<Admission> {
    let Some(old) = old else {
        return if mode == InstallMode::Update {
            Err(Invalid(
                "This repository has no installed app. Use store install first.".into(),
            ))
        } else {
            Ok(Admission::Installed)
        };
    };
    if key(&old.repo) != key(&new.repo) || old.package != new.package {
        return Err(Invalid(format!(
            "Refused package change for {} (expected {}, received {}).",
            old.repo, old.package, new.package
        )));
    }
    if old.signers != new.signers {
        return Err(Invalid(format!(
            "Refused a change of signing certificate for {}.",
            old.package
        )));
    }
    if old.sha256 == new.sha256 {
        return Ok(Admission::Current);
    }
    if new.version_code <= old.version_code {
        if mode == InstallMode::RunVersion {
            return Ok(Admission::Historical);
        }
        return Err(Invalid(format!(
            "Refused version code {} for {}. An update must exceed {}.",
            new.version_code, old.package, old.version_code
        )));
    }
    Ok(Admission::Updated)
}

#[derive(Debug)]
pub struct Installation {
    pub receipt: Receipt,
    pub status: Admission,
    pub apk: Download,
    // Keep an explicitly selected historical download alive for the launch.
    _stage: Option<TempDir>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Records {
    format: u32,
    apps: BTreeMap<String, Receipt>,
}

/// The data directory is a sibling of the app profiles. APKs only see the
/// selected, verified copy prepared by the launcher.
pub struct Library {
    root: PathBuf,
}

impl Library {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn records(&self) -> PathBuf {
        self.root.join("installed-v1.json")
    }

    fn packages(&self) -> PathBuf {
        self.root.join("packages")
    }

    fn path(&self, sha: &Sha256) -> PathBuf {
        self.packages().join(format!("{sha}.apk"))
    }

    fn read(&self) -> Result<Records> {
        let state = local::read(&self.records(), MAX_STATE)?.unwrap_or_else(|| Records {
            format: 1,
            apps: BTreeMap::new(),
        });
        if state.format != 1 || state.apps.len() > MAX_RECEIPTS {
            return Err(Invalid("Unsupported store installation records".into()));
        }
        for (k, app) in &state.apps {
            if k != &key(&app.repo) {
                return Err(Invalid("Mismatched store installation identity".into()));
            }
            app.validate()?;
        }
        Ok(state)
    }

    pub fn installed(&self) -> Result<Vec<Receipt>> {
        Ok(self.read()?.apps.into_values().collect())
    }

    pub fn find(&self, repo: &Repository) -> Result<Option<Receipt>> {
        Ok(self.read()?.apps.remove(&key(repo)))
    }

    /// Local runs recheck the APK bytes and signers even without a network.
    pub fn open(&self, repo: &Repository) -> Result<Installation> {
        let receipt = self.find(repo)?.ok_or_else(|| {
            Invalid(format!(
                "{repo} is not installed. Run shiraz store install {repo}."
            ))
        })?;
        let path = self.path(&receipt.sha256);
        if !path.try_exists()? {
            return Err(Invalid(format!(
                "Missing installed APK for {repo}. Use store install with the original --version and --sha256 {}.",
                receipt.sha256
            )));
        }
        let apk = Download::cached(path, &receipt.sha256, receipt.size)?;
        if apk.verified.verified_signers_sha256 != receipt.signers {
            return Err(Invalid("Installed APK signing certificate mismatch".into()));
        }
        Ok(Installation {
            receipt,
            apk,
            status: Admission::Current,
            _stage: None,
        })
    }

    pub fn install(
        &self,
        client: &Client,
        selection: &Selection,
        mode: InstallMode,
        pin: Option<&Sha256>,
    ) -> Result<Installation> {
        if mode == InstallMode::Update && self.find(&selection.repo)?.is_none() {
            return Err(Invalid(format!("{} is not installed.", selection.repo)));
        }
        let published = selection.asset.published_digest()?;
        if let (Some(a), Some(b)) = (&published, pin)
            && a != b
        {
            return Err(Invalid(
                "The requested SHA-256 differs from GitHub metadata".into(),
            ));
        }
        fs::create_dir_all(self.packages())?;
        // Never overwrite an installed version with an incomplete, rejected
        // or unverified download, including when a legacy release lacks a digest.
        let stage = TempDir::new_in(self.packages())?;
        let mut apk = match published
            .as_ref()
            .or(pin)
            .and_then(|sha| Download::cached(self.path(sha), sha, selection.asset.size).ok())
        {
            Some(apk) => apk,
            None => client.download(selection, stage.path(), None, pin)?,
        };
        let receipt = Receipt::inspect(selection, &apk)?;
        // Do not hold the installation lock during HTTP or APK parsing. Re-read
        // the authoritative record here to prevent racing a newer update.
        let guard = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.root.join("install.lock"))?;
        guard.lock()?;
        let mut state = self.read()?;
        let name = key(&selection.repo);
        let status = admit(state.apps.get(&name), &receipt, mode)?;
        if status == Admission::Historical {
            return Ok(Installation {
                receipt,
                status,
                apk,
                _stage: Some(stage),
            });
        }
        if status == Admission::Installed && state.apps.len() >= MAX_RECEIPTS {
            return Err(Invalid("Store installation limit reached".into()));
        }
        if apk.cached && !apk.path.is_file() {
            return Err(Invalid(
                "A concurrent update retired this APK. Retry the installation.".into(),
            ));
        }
        apk.retain(self.path(&receipt.sha256))?;
        #[cfg(unix)]
        File::open(self.packages())?.sync_all()?;
        let replaced = state.apps.insert(name, receipt.clone());
        local::save(&self.records(), &state, MAX_STATE)?;
        // Only clean an old managed APK after the replacement is durable.
        // Another repository may share those exact verified bytes.
        if let Some(old) = replaced
            && old.sha256 != receipt.sha256
            && !state.apps.values().any(|app| app.sha256 == old.sha256)
        {
            let _ = fs::remove_file(self.path(&old.sha256));
        }
        Ok(Installation {
            receipt,
            status,
            apk,
            _stage: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;
    fn record(code: u64) -> Receipt {
        Receipt {
            repo: "Owner/App".parse().unwrap(),
            package: PackageName::from_str("test.app").unwrap(),
            tag: format!("v{code}"),
            asset: "app.apk".into(),
            asset_id: code,
            size: 1024,
            version_code: code,
            version_name: None,
            sha256: Sha256::from_bytes([code as u8; 32]),
            signers: vec![Sha256::from_bytes([8; 32])],
        }
    }

    #[test]
    fn only_a_higher_android_code_and_the_same_identities_can_update() {
        let old = record(8);
        let mut next = record(9);
        let update = |new: &Receipt| admit(Some(&old), new, InstallMode::Update);
        next.tag = "v1".into();
        next.repo = "owner/APP".parse().unwrap();
        assert_eq!(update(&next).unwrap(), Admission::Updated);
        assert!(admit(None, &next, InstallMode::Update).is_err());
        assert_eq!(
            admit(None, &old, InstallMode::Install).unwrap(),
            Admission::Installed
        );
        assert_eq!(update(&old).unwrap(), Admission::Current);
        for code in [6, 8] {
            next.version_code = code;
            assert!(update(&next).is_err());
            assert!(admit(Some(&old), &next, InstallMode::Install).is_err());
            assert_eq!(
                admit(Some(&old), &next, InstallMode::RunVersion).unwrap(),
                Admission::Historical
            );
        }
        next = record(10);
        next.package = "test.other".parse().unwrap();
        assert!(update(&next).is_err());
        next = record(10);
        next.repo = "Other/App".parse().unwrap();
        assert!(update(&next).is_err());
        for mode in [
            InstallMode::Install,
            InstallMode::RunVersion,
            InstallMode::Update,
        ] {
            next = record(9);
            next.signers.push(Sha256::from_bytes([9; 32]));
            assert!(admit(Some(&old), &next, mode).is_err());
            next.signers.remove(0);
            assert!(admit(Some(&old), &next, mode).is_err());
        }
    }

    #[test]
    fn version_code_combines_manifest_words_and_rejects_malformed_values() {
        assert_eq!(
            version_code(Some("2"), Some("0x7f")).unwrap(),
            (2u64 << 32) + 127
        );
        assert_eq!(version_code(None, Some("10")).unwrap(), 10);
        assert_eq!(version_code(None, None).unwrap(), 0);
        for value in ["-3", "4294967296", "1.2.0", "", "0x"] {
            assert!(version_code(Some(value), None).is_err());
            assert!(version_code(None, Some(value)).is_err());
        }
    }

    #[test]
    fn missing_corrupt_and_mismatched_local_state_cannot_authorize_launch() {
        let dir = tempfile::tempdir().unwrap();
        let library = Library::new(dir.path().to_path_buf());
        let app = record(1);
        assert!(library.installed().unwrap().is_empty());
        assert!(library.open(&app.repo).is_err());
        let mut state = Records {
            format: 1,
            apps: BTreeMap::new(),
        };
        state.apps.insert(key(&app.repo), app.clone());
        let save = |s: &Records| local::save(&library.records(), s, MAX_STATE).unwrap();
        save(&state);
        assert_eq!(
            library.find(&"OWNER/app".parse().unwrap()).unwrap(),
            Some(app.clone())
        );
        assert!(library.open(&app.repo).is_err());
        fs::create_dir_all(library.packages()).unwrap();
        fs::write(library.path(&app.sha256), vec![0u8; app.size as usize]).unwrap();
        assert!(library.open(&app.repo).is_err());
        let mut bad = app.clone();
        bad.signers.clear();
        state.apps.insert(key(&app.repo), bad);
        save(&state);
        assert!(library.installed().is_err());
        let mut bad = app.clone();
        bad.tag = "v\u{1b}0".into();
        state.apps.insert(key(&app.repo), bad);
        save(&state);
        assert!(library.installed().is_err());
        state.apps.clear();
        state.apps.insert("other/repo".into(), app);
        save(&state);
        assert!(library.installed().is_err());
        fs::write(library.records(), b"{").unwrap();
        assert!(library.installed().is_err());
    }
}
