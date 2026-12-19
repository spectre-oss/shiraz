// SPDX-License-Identifier: GPL-3.0-only
//! Thin wrapper delegating APK Signature Scheme v1/v2/v3/v3.1 verification to `shiraz-verify`.

#![forbid(unsafe_code)]

use std::path::Path;

use shiraz_verify::{VerifyError, verify_apk_path};

use crate::enroll::{SignerVerifier, VerifiedApk};
use crate::error::{RegistryError, Result};

/// Verifier that checks APK Signature Scheme v2/v3/v3.1 content digests and signer certificates
/// (or v1 JAR `META-INF` signatures + PKCS#7 certificates) in-process via `shiraz-verify`.
#[derive(Debug, Clone, Copy, Default)]
pub struct ApkSignerVerifier;

impl SignerVerifier for ApkSignerVerifier {
    fn verify_apk(&self, frozen_apk: &Path) -> Result<VerifiedApk> {
        let verified = verify_apk_path(frozen_apk).map_err(map_verify_error)?;
        Ok(VerifiedApk {
            apk_sha256: verified.apk_sha256,
            verified_signers_sha256: verified.verified_signers_sha256,
        })
    }
}

fn map_verify_error(err: VerifyError) -> RegistryError {
    match err {
        VerifyError::Format(msg) => RegistryError::Format(msg),
        VerifyError::Io(io_err) => RegistryError::Io(io_err),
        VerifyError::Types(types_err) => RegistryError::Types(types_err),
    }
}
