// SPDX-License-Identifier: GPL-3.0-only
//! APK Signing Block (v2/v3/v3.1) parser and verifier over generic `Read + Seek` streams.
//!
//! Enforces:
//! - 1 GiB maximum APK stream size (`MAX_APK_BYTES`)
//! - Rejection of duplicate APK Signing Block IDs
//! - Rejection of trailing bytes in `additional_attrs`
//! - `0xBEEF_F00D` stripping-protection enforcement (v2 asserting ID `3` requires v3)
//! - Real cryptographic v3/v3.1 Proof-of-Rotation (`0x3BA0_6F8C`) lineage verification
//! - Disjoint (non-overlapping, non-duplicate) multi-signer SDK version ranges

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};

use sha2::{Digest, Sha256 as Sha256Hasher, Sha512 as Sha512Hasher};

use crate::cert::{CertInfo, extract_cert_info, parse_signing_spki};
use crate::crypto::{
    ChunkDigestKind, Der, DigestKind, SigningPublicKey, format_lower_hex, verify_ecdsa,
    verify_rsa_pkcs1_v15, verify_rsa_pss,
};
use crate::{MAX_APK_BYTES, MAX_CERTIFICATES, MAX_SIGNERS, Result, VerifyError};

pub const BLOCK_MAGIC: &[u8; 16] = b"APK Sig Block 42";
pub const SCHEME_V2: u32 = 0x7109_871A;
pub const SCHEME_V3: u32 = 0xF053_68C0;
pub const SCHEME_V31: u32 = 0x1B93_AD61;
pub const ATTR_PROOF_OF_ROTATION: u32 = 0x3BA0_6F8C;
pub const ATTR_STRIPPING_PROTECTION: u32 = 0xBEEF_F00D;

pub const MAX_EOCD_SEARCH: u64 = 0xFFFF + 22;
pub const MAX_SIGNING_BLOCK: u64 = 64 * 1024 * 1024;
pub const MAX_DIGESTS: usize = 16;
pub const MAX_SIGNATURES: usize = 16;
pub const MAX_ADDITIONAL_ATTRIBUTES: usize = 64;
pub const MAX_ROTATION_LEVELS: usize = 32;
pub const CHUNK_SIZE: usize = 1024 * 1024;

pub const ALG_RSA_PSS_SHA256: u32 = 0x0101;
pub const ALG_RSA_PSS_SHA512: u32 = 0x0102;
pub const ALG_RSA_PKCS1_SHA256: u32 = 0x0103;
pub const ALG_RSA_PKCS1_SHA512: u32 = 0x0104;
pub const ALG_ECDSA_SHA256: u32 = 0x0201;
pub const ALG_ECDSA_SHA512: u32 = 0x0202;

/// Output of verifying an APK Signature Scheme v2/v3/v3.1 block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemeVerification {
    pub scheme: u32,
    pub signers_sha256: Vec<String>,
    pub rotation_lineage_sha256: Vec<String>,
}

/// Maps an APK Signature Scheme v2/v3/v3.1 signature algorithm ID to its chunked digest kind.
pub fn content_digest_kind(alg_id: u32) -> Option<ChunkDigestKind> {
    match alg_id {
        ALG_RSA_PSS_SHA256 | ALG_RSA_PKCS1_SHA256 | ALG_ECDSA_SHA256 | 0x0301 => {
            Some(ChunkDigestKind::Sha256)
        }
        ALG_RSA_PSS_SHA512 | ALG_RSA_PKCS1_SHA512 | ALG_ECDSA_SHA512 => {
            Some(ChunkDigestKind::Sha512)
        }
        _ => None,
    }
}

pub(crate) fn read_u32_le(data: &[u8], at: usize) -> Result<u32> {
    let end = at
        .checked_add(4)
        .ok_or_else(|| VerifyError::Format("Truncated APK signing block item".to_owned()))?;
    let slice: [u8; 4] = data
        .get(at..end)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| VerifyError::Format("Truncated APK signing block item".to_owned()))?;
    Ok(u32::from_le_bytes(slice))
}

pub(crate) fn read_u64_le(data: &[u8], at: usize) -> Result<u64> {
    let end = at
        .checked_add(8)
        .ok_or_else(|| VerifyError::Format("Truncated APK signing block pair".to_owned()))?;
    let slice: [u8; 8] = data
        .get(at..end)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| VerifyError::Format("Truncated APK signing block pair".to_owned()))?;
    Ok(u64::from_le_bytes(slice))
}

pub(crate) fn prefixed(data: &[u8], at: usize) -> Result<(&[u8], usize)> {
    let length = usize::try_from(read_u32_le(data, at)?)
        .map_err(|_| VerifyError::Format("APK signing block length overflow".to_owned()))?;
    let end = at
        .checked_add(4)
        .and_then(|v| v.checked_add(length))
        .ok_or_else(|| VerifyError::Format("APK signing block item overflow".to_owned()))?;
    if end > data.len() {
        return Err(VerifyError::Format(
            "APK signing block item exceeds its container".to_owned(),
        ));
    }
    Ok((&data[at + 4..end], end))
}

pub(crate) fn sequence(data: &[u8], limit: usize) -> Result<Vec<&[u8]>> {
    let mut items = Vec::new();
    let mut at = 0usize;
    while at < data.len() {
        let (item, next) = prefixed(data, at)?;
        items.push(item);
        if items.len() > limit {
            return Err(VerifyError::Format(
                "Too many APK signing block items".to_owned(),
            ));
        }
        at = next;
    }
    Ok(items)
}

/// Parsed APK Signing Block metadata and ID-value pairs.
#[derive(Debug, Clone)]
pub struct SigningBlockInfo {
    pub block_start: u64,
    pub cd_offset: u64,
    pub eocd_offset: u64,
    pub file_size: u64,
    pub patched_eocd: Vec<u8>,
    pub pairs: BTreeMap<u32, Vec<u8>>,
}

/// Parses the APK Signing Block from a `Read + Seek` stream, enforcing `MAX_APK_BYTES`.
pub fn read_signing_block<R: Read + Seek>(reader: &mut R) -> Result<Option<SigningBlockInfo>> {
    read_signing_block_bounded(reader, MAX_APK_BYTES)
}

/// Parses the APK Signing Block from a `Read + Seek` stream with a custom upper bound
/// (clamped to `MAX_APK_BYTES`).
pub fn read_signing_block_bounded<R: Read + Seek>(
    reader: &mut R,
    max_apk_bytes: u64,
) -> Result<Option<SigningBlockInfo>> {
    let cap = max_apk_bytes.min(MAX_APK_BYTES);
    let size = reader.seek(SeekFrom::End(0))?;
    if size > cap {
        return Err(VerifyError::Format(format!(
            "APK exceeds maximum allowed size of {cap} bytes"
        )));
    }
    if size < 22 {
        return Err(VerifyError::Format(
            "APK has no ZIP end of central directory".to_owned(),
        ));
    }

    let tail_size = usize::try_from(size.min(MAX_EOCD_SEARCH))
        .map_err(|_| VerifyError::Format("APK EOCD tail size overflow".to_owned()))?;
    reader.seek(SeekFrom::Start(size - tail_size as u64))?;
    let mut tail = vec![0u8; tail_size];
    reader.read_exact(&mut tail)?;

    let eocd_rel = tail
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .ok_or_else(|| VerifyError::Format("APK has no ZIP end of central directory".to_owned()))?;
    if eocd_rel + 22 > tail.len() {
        return Err(VerifyError::Format(
            "APK has no ZIP end of central directory".to_owned(),
        ));
    }
    let eocd_offset = (size - tail_size as u64) + eocd_rel as u64;
    let cd_offset = u64::from(read_u32_le(&tail, eocd_rel + 16)?);
    if cd_offset < 32 || cd_offset > eocd_offset {
        return Ok(None);
    }

    reader.seek(SeekFrom::Start(cd_offset - 24))?;
    let mut footer = [0u8; 24];
    reader.read_exact(&mut footer)?;
    if &footer[8..] != BLOCK_MAGIC {
        return Ok(None);
    }

    let block_size = read_u64_le(&footer, 0)?;
    if !(24..=MAX_SIGNING_BLOCK).contains(&block_size) || block_size + 8 > cd_offset {
        return Err(VerifyError::Format(
            "APK signing block size is invalid".to_owned(),
        ));
    }
    let block_start = cd_offset - block_size - 8;
    let block_len = usize::try_from(block_size + 8)
        .map_err(|_| VerifyError::Format("APK signing block size overflow".to_owned()))?;
    reader.seek(SeekFrom::Start(block_start))?;
    let mut block = vec![0u8; block_len];
    reader.read_exact(&mut block)?;
    if read_u64_le(&block, 0)? != block_size {
        return Err(VerifyError::Format(
            "APK signing block sizes disagree".to_owned(),
        ));
    }

    let mut pairs = BTreeMap::new();
    let mut at = 8usize;
    let end = block.len().saturating_sub(24);
    while at < end {
        if end - at < 12 {
            return Err(VerifyError::Format(
                "Truncated APK signing block pair".to_owned(),
            ));
        }
        let raw_len = read_u64_le(&block, at)?;
        let length = usize::try_from(raw_len).map_err(|_| {
            VerifyError::Format("APK signing block pair length overflow".to_owned())
        })?;
        let next = at
            .checked_add(8)
            .and_then(|v| v.checked_add(length))
            .ok_or_else(|| {
                VerifyError::Format("APK signing block pair length overflow".to_owned())
            })?;
        if length < 4 || next > end {
            return Err(VerifyError::Format(
                "APK signing block pair exceeds the block".to_owned(),
            ));
        }
        let ident = read_u32_le(&block, at + 8)?;
        if pairs.contains_key(&ident) {
            return Err(VerifyError::Format(format!(
                "Duplicate APK signing block ID 0x{ident:08x}"
            )));
        }
        pairs.insert(ident, block[at + 12..next].to_vec());
        at = next;
    }

    let block_start_u32 = u32::try_from(block_start).map_err(|_| {
        VerifyError::Format("APK signing block offset exceeds ZIP32 limit".to_owned())
    })?;
    let mut patched_eocd = tail[eocd_rel..].to_vec();
    patched_eocd[16..20].copy_from_slice(&block_start_u32.to_le_bytes());

    Ok(Some(SigningBlockInfo {
        block_start,
        cd_offset,
        eocd_offset,
        file_size: size,
        patched_eocd,
        pairs,
    }))
}

/// Computes the 1 MiB chunked SHA-256 or SHA-512 content digest for an APK Signing Block.
pub fn compute_chunked_digest<R: Read + Seek>(
    reader: &mut R,
    info: &SigningBlockInfo,
    kind: ChunkDigestKind,
) -> Result<Vec<u8>> {
    let sections = [
        (0u64, info.block_start),
        (info.cd_offset, info.eocd_offset),
        (info.eocd_offset, info.file_size),
    ];
    let mut chunk_digests: Vec<Vec<u8>> = Vec::new();
    let mut buf = vec![0u8; CHUNK_SIZE];

    for (idx, (start, end)) in sections.into_iter().enumerate() {
        let mut pos = start;
        if idx != 2 {
            reader.seek(SeekFrom::Start(start))?;
        }
        while pos < end {
            let take = usize::try_from((end - pos).min(CHUNK_SIZE as u64))
                .map_err(|_| VerifyError::Format("APK section size overflow".to_owned()))?;
            let chunk: &[u8] = if idx == 2 {
                let rel_start = usize::try_from(pos - start)
                    .map_err(|_| VerifyError::Format("EOCD offset overflow".to_owned()))?;
                &info.patched_eocd[rel_start..rel_start + take]
            } else {
                reader.read_exact(&mut buf[..take])?;
                &buf[..take]
            };

            let len_le = u32::try_from(take)
                .map_err(|_| VerifyError::Format("Chunk length overflow".to_owned()))?
                .to_le_bytes();
            let digest_bytes = match kind {
                ChunkDigestKind::Sha256 => {
                    let mut h = Sha256Hasher::new();
                    h.update([0xA5]);
                    h.update(len_le);
                    h.update(chunk);
                    h.finalize().to_vec()
                }
                ChunkDigestKind::Sha512 => {
                    let mut h = Sha512Hasher::new();
                    h.update([0xA5]);
                    h.update(len_le);
                    h.update(chunk);
                    h.finalize().to_vec()
                }
            };
            chunk_digests.push(digest_bytes);
            pos += take as u64;
        }
    }

    let count_le = u32::try_from(chunk_digests.len())
        .map_err(|_| VerifyError::Format("Too many APK chunks".to_owned()))?
        .to_le_bytes();
    Ok(match kind {
        ChunkDigestKind::Sha256 => {
            let mut top = Sha256Hasher::new();
            top.update([0x5A]);
            top.update(count_le);
            for cd in &chunk_digests {
                top.update(cd);
            }
            top.finalize().to_vec()
        }
        ChunkDigestKind::Sha512 => {
            let mut top = Sha512Hasher::new();
            top.update([0x5A]);
            top.update(count_le);
            for cd in &chunk_digests {
                top.update(cd);
            }
            top.finalize().to_vec()
        }
    })
}

fn verify_scheme_signature(
    pub_key: &SigningPublicKey,
    alg_id: u32,
    msg: &[u8],
    sig_bytes: &[u8],
) -> Result<()> {
    match (alg_id, pub_key) {
        (ALG_RSA_PSS_SHA256, SigningPublicKey::Rsa(rsa_key)) => {
            verify_rsa_pss(rsa_key, ChunkDigestKind::Sha256, msg, sig_bytes)
        }
        (ALG_RSA_PSS_SHA512, SigningPublicKey::Rsa(rsa_key)) => {
            verify_rsa_pss(rsa_key, ChunkDigestKind::Sha512, msg, sig_bytes)
        }
        (ALG_RSA_PKCS1_SHA256, SigningPublicKey::Rsa(rsa_key)) => {
            verify_rsa_pkcs1_v15(rsa_key, DigestKind::Sha256, msg, sig_bytes)
        }
        (ALG_RSA_PKCS1_SHA512, SigningPublicKey::Rsa(rsa_key)) => {
            verify_rsa_pkcs1_v15(rsa_key, DigestKind::Sha512, msg, sig_bytes)
        }
        (ALG_ECDSA_SHA256, SigningPublicKey::Ecdsa(ec_key)) => {
            verify_ecdsa(ec_key, DigestKind::Sha256, msg, sig_bytes)
        }
        (ALG_ECDSA_SHA512, SigningPublicKey::Ecdsa(ec_key)) => {
            verify_ecdsa(ec_key, DigestKind::Sha512, msg, sig_bytes)
        }
        _ => Err(VerifyError::Format(
            "Unsupported APK signature algorithm".to_owned(),
        )),
    }
}

/// Cryptographically verifies an APK v3/v3.1 Proof-of-Rotation (`0x3BA0_6F8C`) lineage.
///
/// Format:
/// - `version: u32` (must equal `1`)
/// - one or more individually length-prefixed levels, each containing:
///   - `signed_data`: length-prefixed (`cert: length-prefixed DER`, `sig_alg: u32`)
///   - `flags: u32`
///   - `sig_alg: u32` (algorithm used to sign the following level)
///   - `signature`: length-prefixed signature bytes
///
/// Verifies that level `i`'s certificate public key signed level `i+1`'s `signed_data` for all
/// `i < levels.len() - 1`, and that the final level's certificate DER equals `leaf_cert_der`.
pub fn verify_proof_of_rotation(payload: &[u8], leaf_cert_der: &[u8]) -> Result<Vec<String>> {
    if payload.len() < 8 {
        return Err(VerifyError::Format(
            "Truncated APK v3/v3.1 proof-of-rotation attribute".to_owned(),
        ));
    }
    let version = read_u32_le(payload, 0)?;
    if version != 1 {
        return Err(VerifyError::Format(format!(
            "Unsupported APK v3/v3.1 proof-of-rotation version {version}"
        )));
    }
    // The attribute already bounds the sequence. Android's apksig writes
    // the first level length directly after the version.
    let levels = sequence(&payload[4..], MAX_ROTATION_LEVELS)?;
    if levels.is_empty() {
        return Err(VerifyError::Format(
            "Empty APK v3/v3.1 proof-of-rotation lineage".to_owned(),
        ));
    }

    let mut prev_cert: Option<CertInfo<'_>> = None;
    let mut parent_algorithm = 0;
    let mut seen = std::collections::BTreeSet::new();
    let mut last_cert_der: Option<&[u8]> = None;
    let mut lineage_digests = Vec::with_capacity(levels.len());

    for (idx, level) in levels.iter().enumerate() {
        let (level_signed_data, lvl_at) = prefixed(level, 0)?;
        let _flags = read_u32_le(level, lvl_at)?;
        let sig_alg_at = lvl_at
            .checked_add(4)
            .ok_or_else(|| VerifyError::Format("Proof-of-rotation level overflow".to_owned()))?;
        let sig_alg = read_u32_le(level, sig_alg_at)?;
        let sig_len_at = sig_alg_at
            .checked_add(4)
            .ok_or_else(|| VerifyError::Format("Proof-of-rotation level overflow".to_owned()))?;
        let (signature, after_sig) = prefixed(level, sig_len_at)?;
        if after_sig != level.len() {
            return Err(VerifyError::Format(
                "Trailing bytes in APK v3/v3.1 proof-of-rotation level".to_owned(),
            ));
        }

        let (cert_der, sd_alg_at) = prefixed(level_signed_data, 0)?;
        if cert_der.is_empty() {
            return Err(VerifyError::Format(
                "Empty certificate in APK v3/v3.1 proof-of-rotation level".to_owned(),
            ));
        }
        let sd_sig_alg = read_u32_le(level_signed_data, sd_alg_at)?;
        if sd_alg_at + 4 != level_signed_data.len() {
            return Err(VerifyError::Format(
                "Trailing bytes in APK v3/v3.1 proof-of-rotation signed_data".to_owned(),
            ));
        }
        if !seen.insert(cert_der) {
            return Err(VerifyError::Format(
                "Duplicate APK proof-of-rotation certificate".to_owned(),
            ));
        }
        if sd_sig_alg != parent_algorithm {
            return Err(VerifyError::Format(format!(
                "APK v3/v3.1 proof-of-rotation level {idx} signature algorithm mismatch"
            )));
        }

        let cert_info = extract_cert_info(cert_der)?;
        if let Some(prev) = prev_cert.as_ref() {
            if signature.is_empty() {
                return Err(VerifyError::Format(format!(
                    "APK v3/v3.1 proof-of-rotation level {idx} missing parent signature"
                )));
            }
            verify_scheme_signature(
                &prev.pub_key,
                parent_algorithm,
                level_signed_data,
                signature,
            )
            .map_err(|err| {
                VerifyError::Format(format!(
                    "APK v3/v3.1 proof-of-rotation level {idx} signature verification failed: {err}"
                ))
            })?;
        }

        lineage_digests.push(format_lower_hex(&Sha256Hasher::digest(cert_der)));
        parent_algorithm = sig_alg;
        prev_cert = Some(cert_info);
        last_cert_der = Some(cert_der);
    }

    if last_cert_der != Some(leaf_cert_der) {
        return Err(VerifyError::Format(
            "APK v3/v3.1 proof-of-rotation leaf certificate does not match signer certificate"
                .to_owned(),
        ));
    }
    Ok(lineage_digests)
}

/// Verifies all signers within a single APK Signature Scheme v2, v3, or v3.1 block.
pub fn verify_scheme_signers<R: Read + Seek>(
    reader: &mut R,
    info: &SigningBlockInfo,
    scheme: u32,
    value: &[u8],
) -> Result<SchemeVerification> {
    let (signers_bytes, after_signers) = prefixed(value, 0)?;
    if after_signers != value.len() {
        return Err(VerifyError::Format(
            "Trailing bytes after APK signing block signers".to_owned(),
        ));
    }
    let mut cert_digests = Vec::new();
    let mut rotation_lineage = Vec::new();
    let mut seen_sdk_ranges: Vec<(u32, u32)> = Vec::new();
    let mut cached_sha256: Option<Vec<u8>> = None;
    let mut cached_sha512: Option<Vec<u8>> = None;

    for signer in sequence(signers_bytes, MAX_SIGNERS)? {
        let (signed_data, mut signer_at) = prefixed(signer, 0)?;
        let is_v3_family = matches!(scheme, SCHEME_V3 | SCHEME_V31);
        let signer_sdk_range = if is_v3_family {
            let min_sdk = read_u32_le(signer, signer_at)?;
            let max_sdk = read_u32_le(signer, signer_at + 4)?;
            signer_at += 8;
            if min_sdk > max_sdk {
                return Err(VerifyError::Format(
                    "APK v3/v3.1 signer has invalid SDK version range".to_owned(),
                ));
            }
            for &(prev_min, prev_max) in &seen_sdk_ranges {
                if min_sdk <= prev_max && prev_min <= max_sdk {
                    return Err(VerifyError::Format(format!(
                        "APK v3/v3.1 signers have overlapping SDK version ranges ({prev_min}..={prev_max} and {min_sdk}..={max_sdk})"
                    )));
                }
            }
            seen_sdk_ranges.push((min_sdk, max_sdk));
            Some((min_sdk, max_sdk))
        } else {
            None
        };
        let (signatures_bytes, after_sigs) = prefixed(signer, signer_at)?;
        let (public_key, after_pk) = prefixed(signer, after_sigs)?;
        if after_pk != signer.len() {
            return Err(VerifyError::Format(
                "Trailing bytes in APK signer record".to_owned(),
            ));
        }

        let sig_items = sequence(signatures_bytes, MAX_SIGNATURES)?;
        if public_key.is_empty() || sig_items.is_empty() {
            return Err(VerifyError::Format(
                "APK v2/v3 signer missing signatures or public key".to_owned(),
            ));
        }
        let mut parsed_sigs: Vec<(u32, &[u8])> = Vec::with_capacity(sig_items.len());
        for sig in sig_items {
            if sig.len() < 8 {
                return Err(VerifyError::Format(
                    "Truncated APK v2/v3 signature entry".to_owned(),
                ));
            }
            let alg_id = read_u32_le(sig, 0)?;
            let (sig_bytes, after_sig) = prefixed(sig, 4)?;
            if sig_bytes.is_empty() || after_sig != sig.len() {
                return Err(VerifyError::Format(
                    "Malformed APK v2/v3 signature entry".to_owned(),
                ));
            }
            parsed_sigs.push((alg_id, sig_bytes));
        }
        let pub_key = parse_signing_spki(public_key)?;

        let (digests_bytes, at) = prefixed(signed_data, 0)?;
        let digest_items = sequence(digests_bytes, MAX_DIGESTS)?;
        if digest_items.is_empty() {
            return Err(VerifyError::Format(
                "APK v2/v3 signer has no content digests".to_owned(),
            ));
        }

        let (certificates, mut sd_at) = prefixed(signed_data, at)?;
        let chain = sequence(certificates, MAX_CERTIFICATES)?;
        if chain.is_empty() {
            return Err(VerifyError::Format(
                "APK signer has no certificate".to_owned(),
            ));
        }
        let leaf_cert = extract_cert_info(chain[0])?;
        if leaf_cert.spki_raw != public_key {
            return Err(VerifyError::Format(
                "APK signer public key does not match leaf certificate SubjectPublicKeyInfo"
                    .to_owned(),
            ));
        }
        for cert_bytes in &chain[1..] {
            Der::full(cert_bytes)?.expect(0x30)?;
        }

        if let Some((signer_min_sdk, signer_max_sdk)) = signer_sdk_range {
            let signed_min_sdk = read_u32_le(signed_data, sd_at)?;
            let signed_max_sdk = read_u32_le(signed_data, sd_at + 4)?;
            sd_at += 8;
            if signed_min_sdk > signed_max_sdk {
                return Err(VerifyError::Format(
                    "APK v3/v3.1 signed_data has invalid SDK version range".to_owned(),
                ));
            }
            if signed_min_sdk != signer_min_sdk || signed_max_sdk != signer_max_sdk {
                return Err(VerifyError::Format(
                    "APK v3/v3.1 signer SDK version range disagrees with signed_data".to_owned(),
                ));
            }
        }

        let (additional_attrs, after_attrs) = prefixed(signed_data, sd_at)?;
        let trailing = &signed_data[after_attrs..];
        // AOSP `apksigner` emits 4 zero bytes after v2 `additional_attrs` (e.g. Firefox Beta);
        // accept only that exact 4-byte zero padding in v2 and reject all other trailing data.
        let allowed_aosp_v2_pad = scheme == SCHEME_V2 && trailing == [0, 0, 0, 0];
        if !trailing.is_empty() && !allowed_aosp_v2_pad {
            return Err(VerifyError::Format(
                "Trailing bytes after APK signed_data additional attributes".to_owned(),
            ));
        }

        let mut seen_stripping_attr = false;
        let mut seen_por_attr = false;
        for attr in sequence(additional_attrs, MAX_ADDITIONAL_ATTRIBUTES)? {
            if attr.len() < 4 {
                return Err(VerifyError::Format(
                    "Truncated APK signed_data additional attribute".to_owned(),
                ));
            }
            let attr_id = read_u32_le(attr, 0)?;
            let payload = &attr[4..];
            match attr_id {
                ATTR_STRIPPING_PROTECTION => {
                    if seen_stripping_attr {
                        return Err(VerifyError::Format(
                            "Duplicate APK stripping-protection attribute".to_owned(),
                        ));
                    }
                    seen_stripping_attr = true;
                    if payload.len() != 4 {
                        return Err(VerifyError::Format(
                            "Malformed APK stripping-protection attribute length".to_owned(),
                        ));
                    }
                    let protected_scheme = read_u32_le(payload, 0)?;
                    if !matches!(protected_scheme, 2 | 3) {
                        return Err(VerifyError::Format(format!(
                            "Unsupported APK stripping-protection scheme ID {protected_scheme}"
                        )));
                    }
                    if scheme == SCHEME_V2
                        && protected_scheme == 3
                        && !info.pairs.contains_key(&SCHEME_V3)
                    {
                        return Err(VerifyError::Format(
                            "APK v2 stripping-protection attribute requires v3 signature block"
                                .to_owned(),
                        ));
                    }
                }
                ATTR_PROOF_OF_ROTATION => {
                    if !is_v3_family {
                        return Err(VerifyError::Format(
                            "Unexpected proof-of-rotation attribute in APK v2 block".to_owned(),
                        ));
                    }
                    if seen_por_attr {
                        return Err(VerifyError::Format(
                            "Duplicate APK v3/v3.1 proof-of-rotation attribute".to_owned(),
                        ));
                    }
                    seen_por_attr = true;
                    if payload.is_empty() {
                        return Err(VerifyError::Format(
                            "Empty APK v3/v3.1 proof-of-rotation attribute".to_owned(),
                        ));
                    }
                    let lineage = verify_proof_of_rotation(payload, chain[0])?;
                    rotation_lineage = lineage;
                }
                _ => {}
            }
        }

        let mut verified_sha256_digest = false;
        let mut verified_sha512_digest = false;
        for item in digest_items {
            if item.len() < 8 {
                return Err(VerifyError::Format(
                    "Truncated APK v2/v3 digest entry".to_owned(),
                ));
            }
            let alg_id = read_u32_le(item, 0)?;
            let (expected_digest, after_digest) = prefixed(item, 4)?;
            if expected_digest.is_empty() || after_digest != item.len() {
                return Err(VerifyError::Format(
                    "Malformed APK v2/v3 digest entry".to_owned(),
                ));
            }
            if let Some(kind) = content_digest_kind(alg_id) {
                let actual = match kind {
                    ChunkDigestKind::Sha256 => {
                        if cached_sha256.is_none() {
                            cached_sha256 = Some(compute_chunked_digest(
                                reader,
                                info,
                                ChunkDigestKind::Sha256,
                            )?);
                        }
                        cached_sha256.as_deref().unwrap_or_default()
                    }
                    ChunkDigestKind::Sha512 => {
                        if cached_sha512.is_none() {
                            cached_sha512 = Some(compute_chunked_digest(
                                reader,
                                info,
                                ChunkDigestKind::Sha512,
                            )?);
                        }
                        cached_sha512.as_deref().unwrap_or_default()
                    }
                };
                if actual != expected_digest {
                    return Err(VerifyError::Format(
                        "APK content digest verification failed".to_owned(),
                    ));
                }
                match kind {
                    ChunkDigestKind::Sha256 => verified_sha256_digest = true,
                    ChunkDigestKind::Sha512 => verified_sha512_digest = true,
                }
            }
        }
        if !verified_sha256_digest && !verified_sha512_digest {
            return Err(VerifyError::Format(
                "APK v2/v3 signer has no supported content digest algorithm".to_owned(),
            ));
        }

        let mut verified_sigs = 0usize;
        for (alg_id, sig_bytes) in parsed_sigs {
            let needs_sha512 = matches!(
                alg_id,
                ALG_RSA_PSS_SHA512 | ALG_RSA_PKCS1_SHA512 | ALG_ECDSA_SHA512
            );
            let supported_pair = matches!(
                (alg_id, &pub_key),
                (
                    ALG_RSA_PSS_SHA256
                        | ALG_RSA_PSS_SHA512
                        | ALG_RSA_PKCS1_SHA256
                        | ALG_RSA_PKCS1_SHA512,
                    SigningPublicKey::Rsa(_),
                ) | (
                    ALG_ECDSA_SHA256 | ALG_ECDSA_SHA512,
                    SigningPublicKey::Ecdsa(_),
                )
            );
            if !supported_pair {
                continue;
            }
            if needs_sha512 && !verified_sha512_digest {
                return Err(VerifyError::Format(format!(
                    "APK v2/v3 signature algorithm 0x{alg_id:04x} missing SHA-512 content digest"
                )));
            }
            if !needs_sha512 && !verified_sha256_digest {
                return Err(VerifyError::Format(format!(
                    "APK v2/v3 signature algorithm 0x{alg_id:04x} missing SHA-256 content digest"
                )));
            }
            verify_scheme_signature(&pub_key, alg_id, signed_data, sig_bytes)?;
            verified_sigs += 1;
        }
        if verified_sigs == 0 {
            return Err(VerifyError::Format(
                "Unsupported APK signature algorithm".to_owned(),
            ));
        }

        let mut h = Sha256Hasher::new();
        h.update(chain[0]);
        cert_digests.push(format_lower_hex(&h.finalize()));
    }

    if cert_digests.is_empty() {
        return Err(VerifyError::Format(
            "APK signature scheme block has no signers".to_owned(),
        ));
    }
    Ok(SchemeVerification {
        scheme,
        signers_sha256: cert_digests,
        rotation_lineage_sha256: rotation_lineage,
    })
}
