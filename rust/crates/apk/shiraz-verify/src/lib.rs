// SPDX-License-Identifier: GPL-3.0-only
//! In-process APK Signature Scheme v1/v2/v3/v3.1 verifier replacing external JVM `apksig`.
//!
//! Pure-Rust and `wasm32-unknown-unknown` compatible (`verify_apk_reader` / `verify_apk_bytes`).
//! On non-wasm targets, `verify_apk_path` is also provided.

#![forbid(unsafe_code)]

use std::io::{Cursor, Read, Seek, SeekFrom};

use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_types::Sha256;
use thiserror::Error;

pub mod cert;
pub mod crypto;
pub mod v1_jar;
pub mod v2_v3_block;

#[cfg(test)]
mod tests;

pub use cert::{CertInfo, extract_cert_info, parse_signing_spki};
pub use crypto::{
    BigUint, ChunkDigestKind, Der, DigestKind, EcCurve, EcPublicKey, OID_CONTENT_TYPE,
    OID_CURVE_P256, OID_CURVE_P384, OID_DATA, OID_EC_PUBLIC_KEY, OID_ECDSA_WITH_SHA1,
    OID_ECDSA_WITH_SHA256, OID_ECDSA_WITH_SHA384, OID_ECDSA_WITH_SHA512, OID_ED25519, OID_EXT_SKI,
    OID_MESSAGE_DIGEST, OID_RSA_ENCRYPTION, OID_RSASSA_PSS, OID_SHA1, OID_SHA1_WITH_RSA,
    OID_SHA256, OID_SHA256_WITH_RSA, OID_SHA384, OID_SHA384_WITH_RSA, OID_SHA512,
    OID_SHA512_WITH_RSA, OID_SIGNED_DATA, RsaPublicKey, SigningPublicKey, base64_encode,
    encode_der_set, format_lower_hex, hash_for_digest_kind, mgf1, sha1_digest, verify_ecdsa,
    verify_ecdsa_digest, verify_ed25519, verify_rsa_pkcs1_v15, verify_rsa_pkcs1_v15_digest,
    verify_rsa_pss,
};
pub use v2_v3_block::{
    ATTR_PROOF_OF_ROTATION, ATTR_STRIPPING_PROTECTION, SCHEME_V2, SCHEME_V3, SCHEME_V31,
};

/// Maximum APK size accepted by the verifier (1 GiB).
pub const MAX_APK_BYTES: u64 = 1024 * 1024 * 1024;
/// Maximum number of signers accepted in an APK signature block or v1 archive.
pub const MAX_SIGNERS: usize = 16;
/// Maximum number of certificates accepted in a single signer chain / PKCS#7 bundle.
pub const MAX_CERTIFICATES: usize = 16;

/// Errors returned by `shiraz-verify`.
#[derive(Debug, Error)]
pub enum VerifyError {
    #[error("{0}")]
    Format(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Types(#[from] shiraz_types::Error),
}

pub type Result<T> = std::result::Result<T, VerifyError>;

/// Options controlling APK signature verification.
#[derive(Debug, Clone, Copy, Default)]
pub struct VerifyOptions {
    /// Optional upper bound on APK size in bytes. Values above `MAX_APK_BYTES` (1 GiB) are clamped.
    pub max_apk_bytes: Option<u64>,
}

/// Verified APK digest, sorted/deduplicated signer certificate SHA-256 digests,
/// winning signature scheme block ID (`None` for v1 JAR), and any verified v3/v3.1
/// Proof-of-Rotation lineage certificate digests (oldest -> leaf).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedSignature {
    pub apk_sha256: Sha256,
    pub verified_signers_sha256: Vec<Sha256>,
    pub scheme: Option<u32>,
    pub rotation_lineage_sha256: Vec<Sha256>,
}

fn compute_sha256_and_check_size<R: Read + Seek>(
    reader: &mut R,
    max_apk_bytes: u64,
) -> Result<(Sha256, u64)> {
    let size = reader.seek(SeekFrom::End(0))?;
    if size > max_apk_bytes {
        return Err(VerifyError::Format(format!(
            "APK exceeds maximum allowed size of {max_apk_bytes} bytes"
        )));
    }
    reader.seek(SeekFrom::Start(0))?;
    let mut hasher = Sha256Hasher::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total
            .checked_add(n as u64)
            .ok_or_else(|| VerifyError::Format("APK byte count overflow".to_owned()))?;
        if total > max_apk_bytes {
            return Err(VerifyError::Format(format!(
                "APK exceeds maximum allowed size of {max_apk_bytes} bytes"
            )));
        }
        hasher.update(&buf[..n]);
    }
    reader.seek(SeekFrom::Start(0))?;
    let hex = format_lower_hex(&hasher.finalize());
    let sha = Sha256::parse(&hex)?;
    Ok((sha, total))
}

fn parse_digest_list(raw: Vec<String>) -> Result<Vec<Sha256>> {
    let mut out = Vec::with_capacity(raw.len());
    for d in raw {
        out.push(Sha256::parse(&d)?);
    }
    Ok(out)
}

/// Verifies an APK from any `Read + Seek` stream using default options (1 GiB cap).
pub fn verify_apk_reader<R: Read + Seek>(reader: &mut R) -> Result<VerifiedSignature> {
    verify_apk_reader_with_options(reader, &VerifyOptions::default())
}

/// Verifies an APK from any `Read + Seek` stream using explicit `VerifyOptions`.
pub fn verify_apk_reader_with_options<R: Read + Seek>(
    reader: &mut R,
    opts: &VerifyOptions,
) -> Result<VerifiedSignature> {
    let cap = opts
        .max_apk_bytes
        .unwrap_or(MAX_APK_BYTES)
        .min(MAX_APK_BYTES);
    let (apk_sha256, _size) = compute_sha256_and_check_size(reader, cap)?;

    let (mut raw_digests, scheme, raw_lineage) =
        if let Some(info) = v2_v3_block::read_signing_block_bounded(reader, cap)? {
            let mut found = None;
            for candidate in [SCHEME_V31, SCHEME_V3, SCHEME_V2] {
                if let Some(val) = info.pairs.get(&candidate) {
                    let res = v2_v3_block::verify_scheme_signers(reader, &info, candidate, val)?;
                    found = Some((
                        res.signers_sha256,
                        Some(res.scheme),
                        res.rotation_lineage_sha256,
                    ));
                    break;
                }
            }
            match found {
                Some(v) => v,
                None => {
                    reader.seek(SeekFrom::Start(0))?;
                    (v1_jar::verify_v1_signers(reader)?, None, Vec::new())
                }
            }
        } else {
            reader.seek(SeekFrom::Start(0))?;
            (v1_jar::verify_v1_signers(reader)?, None, Vec::new())
        };

    raw_digests.sort();
    raw_digests.dedup();
    if raw_digests.is_empty() || raw_digests.len() > MAX_SIGNERS {
        return Err(VerifyError::Format(
            "APK must have 1..=16 verified signers".to_owned(),
        ));
    }

    let verified_signers_sha256 = parse_digest_list(raw_digests)?;
    let rotation_lineage_sha256 = parse_digest_list(raw_lineage)?;
    Ok(VerifiedSignature {
        apk_sha256,
        verified_signers_sha256,
        scheme,
        rotation_lineage_sha256,
    })
}

/// Verifies an in-memory APK byte slice using default options (1 GiB cap).
pub fn verify_apk_bytes(bytes: &[u8]) -> Result<VerifiedSignature> {
    verify_apk_bytes_with_options(bytes, &VerifyOptions::default())
}

/// Verifies an in-memory APK byte slice using explicit `VerifyOptions`.
pub fn verify_apk_bytes_with_options(
    bytes: &[u8],
    opts: &VerifyOptions,
) -> Result<VerifiedSignature> {
    let mut cursor = Cursor::new(bytes);
    verify_apk_reader_with_options(&mut cursor, opts)
}

/// Verifies an APK file on disk using default options (1 GiB cap).
#[cfg(not(target_arch = "wasm32"))]
pub fn verify_apk_path(path: &std::path::Path) -> Result<VerifiedSignature> {
    verify_apk_path_with_options(path, &VerifyOptions::default())
}

/// Verifies an APK file on disk using explicit `VerifyOptions`.
#[cfg(not(target_arch = "wasm32"))]
pub fn verify_apk_path_with_options(
    path: &std::path::Path,
    opts: &VerifyOptions,
) -> Result<VerifiedSignature> {
    let mut file = std::fs::File::open(path)?;
    verify_apk_reader_with_options(&mut file, opts)
}
