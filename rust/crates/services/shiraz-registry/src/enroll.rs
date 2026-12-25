// SPDX-License-Identifier: GPL-3.0-only
//! TOCTOU-safe APK enrollment, `SignerVerifier` trait, upgrade/downgrade/signer policy,
//! permission ownership enforcement, and atomic content-addressed APK placement.

#![forbid(unsafe_code)]

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::fs::FileExt;
use std::path::Path;

use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_apk::{inspect_apk_path, normalize_manifest_flags_for_sdk};
use shiraz_types::android::SdkLevel;
use shiraz_types::{Sha256, is_valid_java_name};
use shiraz_wire::job_definition::JobDefinition;
use tempfile::TempDir;

use crate::components::authorize_job_tx;
use crate::descriptors::{
    inspect_authenticators, inspect_sync_adapters, reconcile_authenticator_owners_tx,
    reconcile_sync_adapter_owners_tx,
};
use crate::error::{RegistryError, Result};
use crate::lease::{format_lower_hex, sha256_file_hex};
use crate::schema::{
    EnrolledManifest, PackageRegistry, PackageRow, fetch_package_by_name, fetch_package_by_uid,
    is_lower_sha256_hex, manifest_items, manifest_version_code,
};
use crate::uid::allocate_uid_tx;

const MAX_APK_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_DEFINED_PERMISSIONS: usize = 256;
const MAX_SIGNERS: usize = 16;
const BOOT_PERMISSION: &str = "android.permission.RECEIVE_BOOT_COMPLETED";

/// Verified APK digest and sorted/deduplicated verified signer certificate SHA-256 digests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerifiedApk {
    pub apk_sha256: Sha256,
    pub verified_signers_sha256: Vec<Sha256>,
}

/// Pluggable APK signature verification hook (`shiraz-verify` remains a scaffold in Waves 1–3).
pub trait SignerVerifier {
    fn verify_apk(&self, frozen_apk: &Path) -> Result<VerifiedApk>;
}

impl<F> SignerVerifier for F
where
    F: Fn(&Path) -> Result<VerifiedApk>,
{
    fn verify_apk(&self, frozen_apk: &Path) -> Result<VerifiedApk> {
        self(frozen_apk)
    }
}

/// Fail-closed default verifier used by `PackageRegistry::enroll` when no verifier is supplied.
#[derive(Debug, Clone, Copy, Default)]
pub struct UnconfiguredSignerVerifier;

impl SignerVerifier for UnconfiguredSignerVerifier {
    fn verify_apk(&self, _frozen_apk: &Path) -> Result<VerifiedApk> {
        Err(RegistryError::Format(
            "APK signature verifier unavailable".to_owned(),
        ))
    }
}

/// Deterministic verifier for tests and parity drivers: hashes `frozen_apk` bytes and pairs
/// with caller-supplied `1..=16` signer digests.
#[derive(Debug, Clone)]
pub struct StaticSignerVerifier {
    signers: Vec<Sha256>,
}

impl StaticSignerVerifier {
    pub fn new(signers: Vec<Sha256>) -> Result<Self> {
        if signers.is_empty() || signers.len() > MAX_SIGNERS {
            return Err(RegistryError::Format(
                "APK must have 1..=16 verified signers".to_owned(),
            ));
        }
        let mut normalized = signers;
        normalized.sort();
        normalized.dedup();
        Ok(Self {
            signers: normalized,
        })
    }
}

impl SignerVerifier for StaticSignerVerifier {
    fn verify_apk(&self, frozen_apk: &Path) -> Result<VerifiedApk> {
        let hex = sha256_file_hex(frozen_apk)?;
        let apk_sha256 = Sha256::parse(&hex)?;
        Ok(VerifiedApk {
            apk_sha256,
            verified_signers_sha256: self.signers.clone(),
        })
    }
}

/// Optional preconditions checked during `enroll` / `enroll_with`.
#[derive(Debug, Clone, Copy, Default)]
pub struct EnrollOptions<'a> {
    pub expected_package: Option<&'a str>,
    pub expected_sha256: Option<&'a str>,
    pub expected_current: Option<&'a str>,
}

/// Summary returned upon successful package enrollment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrolledPackage {
    pub package: String,
    pub uid: u32,
    pub version: i64,
    pub apk_sha256: String,
}

type InstallApproval<'a> = dyn FnMut(&str, i64, Option<i64>) -> Result<()> + 'a;

fn validate_update(prev: &PackageRow, signers_json: &str, code: i64, digest: &str) -> Result<()> {
    if prev.signers != signers_json {
        return Err(RegistryError::Format(
            "Package signer changed; signing lineage updates are unsupported".to_owned(),
        ));
    }
    if code < prev.version {
        return Err(RegistryError::Format(
            "Package downgrade rejected".to_owned(),
        ));
    }
    if code == prev.version && digest != prev.sha256 {
        return Err(RegistryError::Format(
            "Changed APK requires a higher version code".to_owned(),
        ));
    }
    Ok(())
}

fn validate_enroll_options(opts: EnrollOptions<'_>) -> Result<()> {
    if let Some(pkg) = opts.expected_package
        && !is_valid_java_name(pkg)
    {
        return Err(RegistryError::Format(
            "Invalid expected package identity".to_owned(),
        ));
    }
    if let Some(sha) = opts.expected_sha256
        && !is_lower_sha256_hex(sha)
    {
        return Err(RegistryError::Format(
            "Invalid expected APK digest".to_owned(),
        ));
    }
    if let Some(cur) = opts.expected_current
        && cur != "absent"
        && !is_lower_sha256_hex(cur)
    {
        return Err(RegistryError::Format(
            "Invalid expected current package state".to_owned(),
        ));
    }
    Ok(())
}

#[cfg(unix)]
fn open_regular_nonblocking(path: &Path) -> Result<File> {
    use rustix::fs::{Mode, OFlags, open};
    let flags = OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let fd = open(path, flags, Mode::empty()).map_err(|errno| {
        RegistryError::Io(std::io::Error::from_raw_os_error(errno.raw_os_error()))
    })?;
    Ok(File::from(fd))
}

#[cfg(not(unix))]
fn open_regular_nonblocking(path: &Path) -> Result<File> {
    Ok(File::open(path)?)
}

fn freeze_apk_to_temp(source: File, root: &Path) -> Result<(TempDir, std::path::PathBuf, String)> {
    let temp_dir = TempDir::new_in(root)?;
    let frozen = temp_dir.path().join("input.apk");
    let meta = source.metadata()?;
    if !meta.file_type().is_file() {
        return Err(RegistryError::Format(
            "APK must be a regular file".to_owned(),
        ));
    }
    if meta.len() > MAX_APK_BYTES {
        return Err(RegistryError::Format("APK size limit".to_owned()));
    }
    let mut out = OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&frozen)?;
    let mut hasher = Sha256Hasher::new();
    let mut remaining = MAX_APK_BYTES;
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let max_read = usize::try_from((remaining + 1).min(buf.len() as u64)).unwrap_or(buf.len());
        // A descriptor passed by an installer can share its seek position with
        // the sender. Always snapshot from offset zero without changing it.
        #[cfg(unix)]
        let n = source.read_at(&mut buf[..max_read], MAX_APK_BYTES - remaining)?;
        #[cfg(not(unix))]
        let n = (&source).read(&mut buf[..max_read])?;
        if n == 0 {
            break;
        }
        if (n as u64) > remaining {
            return Err(RegistryError::Format("APK size limit".to_owned()));
        }
        remaining -= n as u64;
        hasher.update(&buf[..n]);
        out.write_all(&buf[..n])?;
    }
    out.flush()?;
    out.sync_all()?;
    let copied_sha = format_lower_hex(&hasher.finalize());
    Ok((temp_dir, frozen, copied_sha))
}

fn random_hex_token_32() -> Result<String> {
    let mut bytes = [0u8; 16];
    let mut urandom = File::open("/dev/urandom")?;
    urandom.read_exact(&mut bytes)?;
    Ok(format_lower_hex(&bytes))
}

fn reconcile_jobs_on_enroll_tx(conn: &Connection, caller: &PackageRow) -> Result<()> {
    let mut stmt = conn
        .prepare("SELECT job_id, apk_sha256, definition FROM persisted_jobs WHERE owner_uid=?")?;
    let mut rows = stmt.query([caller.uid])?;
    let mut jobs = Vec::new();
    while let Some(row) = rows.next()? {
        jobs.push((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ));
    }
    drop(rows);
    drop(stmt);

    for (job_id, apk_sha256, def_str) in jobs {
        let def = JobDefinition::decode_json(def_str.as_bytes())?;
        let has_boot = manifest_items(&caller.manifest, "permissions")
            .iter()
            .any(|p| p.as_str() == Some(BOOT_PERMISSION));
        let boot_ok = !def.persisted || has_boot;
        let auth_ok = if !boot_ok {
            false
        } else {
            match authorize_job_tx(conn, caller, def.component.as_str(), &caller.sha256) {
                Ok(_) => true,
                Err(e @ RegistryError::Format(_)) => return Err(e),
                Err(_) => false,
            }
        };
        if !auth_ok {
            conn.execute(
                "DELETE FROM persisted_jobs WHERE owner_uid=? AND job_id=?",
                rusqlite::params![caller.uid, job_id],
            )?;
            continue;
        }
        if apk_sha256 != caller.sha256 {
            let new_rev = random_hex_token_32()?;
            conn.execute(
                "UPDATE persisted_jobs SET apk_sha256=?, revision=? WHERE owner_uid=? AND job_id=?",
                rusqlite::params![caller.sha256, new_rev, caller.uid, job_id],
            )?;
        }
    }
    Ok(())
}

impl PackageRegistry {
    /// Enrolls an APK using the default fail-closed `UnconfiguredSignerVerifier`.
    pub fn enroll(&self, apk: &Path, opts: EnrollOptions<'_>) -> Result<EnrolledPackage> {
        self.enroll_with(apk, &UnconfiguredSignerVerifier, opts)
    }

    /// Enrolls (or updates) an APK using an explicit `SignerVerifier`, honoring `SHIRAZ_STRICT_ABI`.
    pub fn enroll_with(
        &self,
        apk: &Path,
        verifier: &dyn SignerVerifier,
        opts: EnrollOptions<'_>,
    ) -> Result<EnrolledPackage> {
        self.enroll_with_sdk(apk, verifier, opts, SdkLevel::default())
    }

    /// Validate and resolve the frozen APK against the selected package profile.
    pub fn enroll_with_sdk(
        &self,
        apk: &Path,
        verifier: &dyn SignerVerifier,
        opts: EnrollOptions<'_>,
        sdk: SdkLevel,
    ) -> Result<EnrolledPackage> {
        let strict_abi = std::env::var("SHIRAZ_STRICT_ABI")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        self.enroll_for_profile(apk, verifier, opts, strict_abi, sdk)
    }

    /// Enrolls (or updates) an APK using an explicit `SignerVerifier` and strict host-ABI policy.
    pub fn enroll_with_strict_abi(
        &self,
        apk: &Path,
        verifier: &dyn SignerVerifier,
        opts: EnrollOptions<'_>,
        strict_abi: bool,
    ) -> Result<EnrolledPackage> {
        self.enroll_for_profile(apk, verifier, opts, strict_abi, SdkLevel::default())
    }

    /// Enroll with explicit package API and native ABI requirements.
    pub fn enroll_for_profile(
        &self,
        apk: &Path,
        verifier: &dyn SignerVerifier,
        opts: EnrollOptions<'_>,
        strict_abi: bool,
        sdk: SdkLevel,
    ) -> Result<EnrolledPackage> {
        validate_enroll_options(opts)?;
        self.enroll_file(
            open_regular_nonblocking(apk)?,
            verifier,
            opts,
            strict_abi,
            sdk,
            None,
        )
    }

    /// Validate the private snapshot before prompting. Only publish the exact
    /// verified bytes and only if the installed generation has not changed.
    pub fn enroll_download(
        &self,
        source: File,
        expected_package: Option<&str>,
        strict_abi: bool,
        mut approve: impl FnMut(&str, i64, Option<i64>) -> Result<()>,
    ) -> Result<EnrolledPackage> {
        let opts = EnrollOptions {
            expected_package,
            ..EnrollOptions::default()
        };
        validate_enroll_options(opts)?;
        self.enroll_file(
            source,
            &crate::ApkSignerVerifier,
            opts,
            strict_abi,
            SdkLevel::default(),
            Some(&mut approve),
        )
    }

    fn enroll_file(
        &self,
        source: File,
        verifier: &dyn SignerVerifier,
        opts: EnrollOptions<'_>,
        strict_abi: bool,
        sdk: SdkLevel,
        approve: Option<&mut InstallApproval<'_>>,
    ) -> Result<EnrolledPackage> {
        let (_temp_dir, frozen, copied_sha) = freeze_apk_to_temp(source, self.root())?;
        let verified = verifier.verify_apk(&frozen)?;
        if verified.verified_signers_sha256.is_empty()
            || verified.verified_signers_sha256.len() > MAX_SIGNERS
        {
            return Err(RegistryError::Format(
                "APK must have 1..=16 verified signers".to_owned(),
            ));
        }

        let report = inspect_apk_path(&frozen, true)?;
        if verified.apk_sha256.as_str() != report.apk_sha256 || copied_sha != report.apk_sha256 {
            return Err(RegistryError::Format(
                "Verified APK content changed".to_owned(),
            ));
        }
        if !sdk.supports(report.manifest.min_sdk.as_deref()) {
            return Err(RegistryError::Format(format!(
                "APK requires a newer Android API profile than the Rust package profile (API-{sdk})"
            )));
        }
        let normalized = normalize_manifest_flags_for_sdk(&frozen, &report.manifest, sdk)?;
        if !report.native_abis.is_empty() {
            let has_supported = report
                .native_abis
                .iter()
                .any(|abi| shiraz_types::Abi::parse(abi).is_ok());
            if !has_supported {
                return Err(RegistryError::Format(format!(
                    "APK has no supported native ABI (found: {}; supported: arm64-v8a, x86_64)",
                    report.native_abis.join(", ")
                )));
            }
            if strict_abi && !report.host_native_candidate {
                return Err(RegistryError::Format(format!(
                    "APK has no native ABI candidate for this host (found: {})",
                    report.native_abis.join(", ")
                )));
            }
        }
        let authenticators = inspect_authenticators(&frozen, &normalized)?;
        let sync_adapters = inspect_sync_adapters(&frozen, &normalized)?;

        let package = normalized.package.clone();
        if !is_valid_java_name(&package) {
            return Err(RegistryError::Format("Invalid package identity".to_owned()));
        }
        if let Some(exp_pkg) = opts.expected_package
            && package != exp_pkg
        {
            return Err(RegistryError::Format(
                "Verified APK package differs from enrollment request".to_owned(),
            ));
        }
        let digest = verified.apk_sha256.as_str().to_owned();
        if let Some(exp_sha) = opts.expected_sha256
            && digest != exp_sha
        {
            return Err(RegistryError::Format(
                "Verified APK digest differs from enrollment request".to_owned(),
            ));
        }

        let enrolled_manifest = EnrolledManifest {
            manifest: normalized,
            authenticators,
            sync_adapters,
        };
        let manifest_val = serde_json::to_value(&enrolled_manifest)?;
        let manifest_json = serde_json::to_string(&manifest_val)?;
        let code = manifest_version_code(&manifest_val)?;

        let mut sorted_signers: Vec<&str> = verified
            .verified_signers_sha256
            .iter()
            .map(Sha256::as_str)
            .collect();
        sorted_signers.sort_unstable();
        let signers_json = serde_json::to_string(&sorted_signers)?;

        let approved_current = if let Some(approve) = approve {
            // Prompting may take minutes. Never hold a SQLite transaction or
            // an exclusive generation lease while waiting for the user.
            let before = self.with_tx(|tx| fetch_package_by_name(tx, &package))?;
            if let Some(ref previous) = before {
                validate_update(previous, &signers_json, code, &digest)?;
            }
            approve(&package, code, before.as_ref().map(|p| p.version))?;
            Some(before.map_or_else(|| "absent".to_owned(), |p| p.sha256))
        } else {
            None
        };

        let mut conn = self.connect()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;

        let old = fetch_package_by_name(&tx, &package)?;
        let current = old.as_ref().map_or("absent", |row| row.sha256.as_str());
        if let Some(exp_cur) = opts.expected_current.or(approved_current.as_deref())
            && current != exp_cur
        {
            return Err(RegistryError::Format(
                "Registered package changed since enrollment was prepared".to_owned(),
            ));
        }

        let _gen_lock = if current != digest {
            Some(self.generation_lock(&package, true)?)
        } else {
            None
        };

        let uid = if let Some(ref prev) = old {
            validate_update(prev, &signers_json, code, &digest)?;
            prev.uid
        } else {
            allocate_uid_tx(&tx)?
        };

        let definitions = manifest_items(&manifest_val, "defined_permissions");
        if definitions.len() > MAX_DEFINED_PERMISSIONS {
            return Err(RegistryError::Format(
                "Permission definition limit".to_owned(),
            ));
        }
        let mut seen_perms = HashSet::with_capacity(definitions.len());
        let mut owned_perms: Vec<(String, i64)> = Vec::new();
        for def in definitions {
            let name = def.get("name").and_then(Value::as_str).unwrap_or("");
            if name.is_empty() || !is_valid_java_name(name) || !seen_perms.insert(name.to_owned()) {
                return Err(RegistryError::Format(
                    "Invalid or duplicate permission definition".to_owned(),
                ));
            }
            if name.starts_with("android.") {
                continue;
            }
            let owner: Option<String> = tx
                .query_row("SELECT owner FROM permissions WHERE name=?", [name], |r| {
                    r.get(0)
                })
                .optional()?;
            if let Some(existing_owner) = owner
                && existing_owner != package
            {
                return Err(RegistryError::Format(
                    "Permission already owned by another package".to_owned(),
                ));
            }
            let protection = def.get("protection").and_then(Value::as_i64).unwrap_or(0);
            owned_perms.push((name.to_owned(), protection));
        }

        let destination = self.objects_dir().join(format!("{digest}.apk"));
        let already_exists = match std::fs::symlink_metadata(&destination) {
            Ok(meta) => {
                if meta.file_type().is_symlink() || !meta.file_type().is_file() {
                    return Err(RegistryError::Format("Stored APK type mismatch".to_owned()));
                }
                let stored_hex = sha256_file_hex(&destination)?;
                if stored_hex != digest {
                    return Err(RegistryError::Format(
                        "Stored APK content mismatch".to_owned(),
                    ));
                }
                true
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
            Err(err) => return Err(RegistryError::Io(err)),
        };

        tx.execute(
            "INSERT OR REPLACE INTO packages VALUES(?,?,?,?,?,?)",
            rusqlite::params![package, uid, code, digest, signers_json, manifest_json],
        )?;
        tx.execute("DELETE FROM permissions WHERE owner=?", [&package])?;
        for (perm_name, protection) in &owned_perms {
            tx.execute(
                "INSERT INTO permissions VALUES(?,?,?)",
                rusqlite::params![perm_name, package, protection],
            )?;
        }
        reconcile_authenticator_owners_tx(&tx)?;
        reconcile_sync_adapter_owners_tx(&tx)?;
        let caller_row = fetch_package_by_uid(&tx, uid)?.ok_or_else(|| {
            RegistryError::Format("Enrolled package missing after insert".to_owned())
        })?;
        reconcile_jobs_on_enroll_tx(&tx, &caller_row)?;

        if !already_exists {
            std::fs::rename(&frozen, &destination)?;
            if let Ok(dir) = OpenOptions::new().read(true).open(self.objects_dir()) {
                let _ = dir.sync_all();
            }
        }

        tx.commit()?;

        Ok(EnrolledPackage {
            package,
            uid: uid as u32,
            version: code,
            apk_sha256: digest,
        })
    }
}

#[cfg(all(test, unix))]
mod download_tests {
    use super::*;
    use std::io::{Seek, SeekFrom};

    #[test]
    fn snapshot_ignores_shared_descriptor_offset_and_detaches_from_writer() {
        let parent = TempDir::new().unwrap();
        let mut writer = tempfile::tempfile_in(parent.path()).unwrap();
        writer.write_all(b"complete contents").unwrap();
        writer.seek(SeekFrom::Start(4)).unwrap();
        let (_guard, frozen, _) =
            freeze_apk_to_temp(writer.try_clone().unwrap(), parent.path()).unwrap();
        assert_eq!(writer.stream_position().unwrap(), 4);
        writer.set_len(0).unwrap();
        assert_eq!(std::fs::read(frozen).unwrap(), b"complete contents");
    }

    #[test]
    fn invalid_downloads_never_reach_the_prompt() {
        let dir = TempDir::new().unwrap();
        let registry = PackageRegistry::open(dir.path().join("registry")).unwrap();
        let reject = |file| {
            assert!(
                registry
                    .enroll_download(file, None, true, |_, _, _| panic!("unverified APK"))
                    .is_err()
            );
        };
        reject(File::open(dir.path()).unwrap());
        let mut file = tempfile::tempfile_in(dir.path()).unwrap();
        file.write_all(b"not an APK").unwrap();
        reject(file.try_clone().unwrap());
        file.set_len(MAX_APK_BYTES + 1).unwrap();
        reject(file);
    }
}
