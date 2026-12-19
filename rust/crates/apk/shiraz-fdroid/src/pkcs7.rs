// SPDX-License-Identifier: GPL-3.0-only
//! Detached JAR PKCS#7 SignedData RSA PKCS#1 v1.5 verification with pinned certificate SHA-256.

#![forbid(unsafe_code)]

use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_verify::{
    Der, DigestKind, OID_MESSAGE_DIGEST, OID_RSA_ENCRYPTION, OID_SHA1, OID_SHA1_WITH_RSA,
    OID_SHA256, OID_SHA256_WITH_RSA, OID_SIGNED_DATA, SigningPublicKey, encode_der_set,
    extract_cert_info, format_lower_hex, hash_for_digest_kind, verify_rsa_pkcs1_v15,
};

use crate::{FDroidError, Result};

/// Minimum accepted RSA modulus size in bits for F-Droid repository signing keys.
pub const MIN_REPO_RSA_BITS: usize = 2048;

/// Verify a detached JAR PKCS#7 SignedData block over `signed` (the `.SF` file),
/// enforcing that the signing certificate's DER SHA-256 equals `fingerprint`.
///
/// Returns the matched lowercase hex certificate fingerprint on success.
pub fn verify_pkcs7(block: &[u8], signed: &[u8], fingerprint: &str) -> Result<String> {
    let content = Der::full(block)?.expect(0x30)?.children_strict()?;
    if content.len() != 2 {
        return Err(FDroidError::Format(
            "Signature block is not PKCS#7 SignedData".to_owned(),
        ));
    }
    let mut content_iter = content.into_iter();
    let content_oid = content_iter
        .next()
        .ok_or_else(|| FDroidError::Format("Signature block is not PKCS#7 SignedData".to_owned()))?
        .parse_oid()?;
    if content_oid != OID_SIGNED_DATA {
        return Err(FDroidError::Format(
            "Signature block is not PKCS#7 SignedData".to_owned(),
        ));
    }
    let wrapped = content_iter
        .next()
        .ok_or_else(|| FDroidError::Format("Signature block is not PKCS#7 SignedData".to_owned()))?
        .expect(0xA0)?
        .children_strict()?;
    let signed_data = wrapped
        .into_iter()
        .next()
        .ok_or_else(|| FDroidError::Format("Signature block is not PKCS#7 SignedData".to_owned()))?
        .expect(0x30)?;
    let fields = signed_data.children_strict()?;
    let certificates = fields.iter().find(|f| f.tag == 0xA0).ok_or_else(|| {
        FDroidError::Format("Signature block needs one certificate set and one signer".to_owned())
    })?;
    let signers = fields
        .last()
        .ok_or_else(|| {
            FDroidError::Format(
                "Signature block needs one certificate set and one signer".to_owned(),
            )
        })?
        .clone()
        .expect(0x31)?
        .children_strict()?;
    if signers.len() != 1 {
        return Err(FDroidError::Format(
            "Signature block needs one certificate set and one signer".to_owned(),
        ));
    }

    let cert_children = certificates.children_strict()?;
    let certificate = cert_children.first().ok_or_else(|| {
        FDroidError::Format("Signature block needs one certificate set and one signer".to_owned())
    })?;
    let actual = format_lower_hex(&Sha256Hasher::digest(certificate.raw()));
    if actual != fingerprint {
        return Err(FDroidError::Format(format!(
            "Repository certificate {actual} does not match the pinned fingerprint"
        )));
    }

    let cert_info = extract_cert_info(certificate.raw()).map_err(|err| {
        let msg = err.to_string();
        if msg.contains("Unsupported APK signing public key algorithm") {
            FDroidError::Format("Repository certificate key is not RSA".to_owned())
        } else {
            FDroidError::Verify(err)
        }
    })?;
    let rsa_key = match &cert_info.pub_key {
        SigningPublicKey::Rsa(key) => {
            if key.n_bits < MIN_REPO_RSA_BITS {
                return Err(FDroidError::Format(
                    "Repository RSA key is too small or invalid".to_owned(),
                ));
            }
            key
        }
        _ => {
            return Err(FDroidError::Format(
                "Repository certificate key is not RSA".to_owned(),
            ));
        }
    };

    let signer = signers[0].clone().expect(0x30)?.children_strict()?;
    if signer.len() < 5 {
        return Err(FDroidError::Format("Malformed PKCS#7 signer".to_owned()));
    }
    let digest_alg_children = signer[2].clone().expect(0x30)?.children_strict()?;
    let digest_oid = digest_alg_children
        .first()
        .ok_or_else(|| FDroidError::Format("Malformed PKCS#7 signer digest".to_owned()))?
        .clone()
        .parse_oid()?;
    let digest_kind = match digest_oid.as_str() {
        OID_SHA1 => DigestKind::Sha1,
        OID_SHA256 => DigestKind::Sha256,
        _ => {
            return Err(FDroidError::Format(
                "Repository index signer digest is neither SHA-1 nor SHA-256".to_owned(),
            ));
        }
    };

    let mut at = 3usize;
    let attributes = if signer[at].tag == 0xA0 {
        let attrs = &signer[at];
        at += 1;
        Some(attrs)
    } else {
        None
    };
    if signer.len() < at + 2 {
        return Err(FDroidError::Format("Malformed PKCS#7 signer".to_owned()));
    }
    let sig_alg_children = signer[at].clone().expect(0x30)?.children_strict()?;
    let sig_alg_oid = sig_alg_children
        .first()
        .ok_or_else(|| FDroidError::Format("Malformed PKCS#7 signature algorithm".to_owned()))?
        .clone()
        .parse_oid()?;
    if !matches!(
        sig_alg_oid.as_str(),
        OID_RSA_ENCRYPTION | OID_SHA1_WITH_RSA | OID_SHA256_WITH_RSA
    ) {
        return Err(FDroidError::Format(
            "Repository index signature algorithm is not RSA".to_owned(),
        ));
    }
    let signature = signer[at + 1].clone().expect(0x04)?.value();

    let content_digest = hash_for_digest_kind(digest_kind, signed);
    let Some(attrs) = attributes else {
        verify_rsa_pkcs1_v15(rsa_key, digest_kind, signed, signature).map_err(|_| {
            FDroidError::Format("Repository index signature does not verify".to_owned())
        })?;
        return Ok(actual);
    };

    let mut digests: Vec<Vec<u8>> = Vec::new();
    for attr in attrs.children_strict()? {
        let parts = attr.expect(0x30)?.children_strict()?;
        if parts.len() < 2 {
            return Err(FDroidError::Format(
                "Malformed PKCS#7 signed attribute".to_owned(),
            ));
        }
        if parts[0].clone().parse_oid()? == OID_MESSAGE_DIGEST {
            for value in parts[1].clone().expect(0x31)?.children_strict()? {
                digests.push(value.expect(0x04)?.value().to_vec());
            }
        }
    }
    if digests.len() != 1 || digests[0] != content_digest {
        return Err(FDroidError::Format(
            "Signed attributes do not match the signature file".to_owned(),
        ));
    }

    // The signature covers the signed attributes re-encoded as a DER SET (tag 0x31).
    let reencoded = encode_der_set(attrs.value());
    verify_rsa_pkcs1_v15(rsa_key, digest_kind, &reencoded, signature).map_err(|_| {
        FDroidError::Format("Repository index signature does not verify".to_owned())
    })?;
    Ok(actual)
}
