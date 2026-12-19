// SPDX-License-Identifier: GPL-3.0-only
//! APK Signature Scheme v1 (JAR `META-INF` manifest, `.SF`, PKCS#7/CMS SignedData)
//! verifier over generic `Read + Seek` streams with v2/v3/v3.1 rollback protection.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Seek, SeekFrom};

use sha2::{Digest, Sha256 as Sha256Hasher, Sha384 as Sha384Hasher, Sha512 as Sha512Hasher};
use zip::ZipArchive;

use crate::cert::extract_cert_info;
use crate::crypto::{
    Der, DigestKind, OID_CONTENT_TYPE, OID_DATA, OID_ECDSA_WITH_SHA1, OID_ECDSA_WITH_SHA256,
    OID_ECDSA_WITH_SHA384, OID_ECDSA_WITH_SHA512, OID_ED25519, OID_MESSAGE_DIGEST,
    OID_RSA_ENCRYPTION, OID_SHA1, OID_SHA1_WITH_RSA, OID_SHA256, OID_SHA256_WITH_RSA, OID_SHA384,
    OID_SHA384_WITH_RSA, OID_SHA512, OID_SHA512_WITH_RSA, OID_SIGNED_DATA, SigningPublicKey,
    base64_encode, encode_der_set, format_lower_hex, hash_for_digest_kind, sha1_digest,
    verify_ecdsa, verify_ed25519, verify_rsa_pkcs1_v15,
};
use crate::{MAX_APK_BYTES, MAX_CERTIFICATES, MAX_SIGNERS, Result, VerifyError};

pub const MAX_V1_BLOCK: u64 = 1024 * 1024;
pub const MAX_V1_MANIFEST: u64 = 16 * 1024 * 1024;
pub const MAX_V1_ENTRY: u64 = 256 * 1024 * 1024;

pub fn parse_jar_manifest_sections(bytes: &[u8]) -> Result<Vec<BTreeMap<String, String>>> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| VerifyError::Format("JAR manifest is not valid UTF-8".to_owned()))?;
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = Vec::new();
    for line in normalized.split('\n') {
        if let Some(cont) = line.strip_prefix(' ') {
            if let Some(prev) = lines.last_mut() {
                prev.push_str(cont);
            } else {
                return Err(VerifyError::Format(
                    "Malformed JAR manifest continuation line".to_owned(),
                ));
            }
        } else {
            lines.push(line.to_owned());
        }
    }

    let mut sections = Vec::new();
    let mut current: BTreeMap<String, String> = BTreeMap::new();
    for line in lines {
        if line.is_empty() {
            if !current.is_empty() {
                sections.push(current);
                current = BTreeMap::new();
            }
            continue;
        }
        let Some((key, value)) = line.split_once(": ") else {
            return Err(VerifyError::Format(
                "Malformed JAR manifest header line".to_owned(),
            ));
        };
        current.insert(key.to_owned(), value.to_owned());
    }
    if !current.is_empty() {
        sections.push(current);
    }
    Ok(sections)
}

pub(crate) fn read_zip_entry_bounded<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    limit: u64,
) -> Result<Vec<u8>> {
    let mut entry = archive
        .by_name(name)
        .map_err(|err| VerifyError::Format(format!("Invalid APK entry {name}: {err}")))?;
    let declared = entry.size();
    if declared > limit {
        return Err(VerifyError::Format(format!("{name} exceeds size limit")));
    }
    let mut raw = Vec::new();
    entry
        .by_ref()
        .take(declared.min(limit).saturating_add(1))
        .read_to_end(&mut raw)?;
    if raw.len() as u64 != declared || raw.len() as u64 > limit {
        return Err(VerifyError::Format(format!(
            "{name} size does not match ZIP directory"
        )));
    }
    Ok(raw)
}

pub fn is_v1_signature_related_entry(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("META-INF/") else {
        return false;
    };
    if rest.contains('/') {
        return false;
    }
    let upper = rest.to_ascii_uppercase();
    upper == "MANIFEST.MF"
        || upper.ends_with(".SF")
        || upper.ends_with(".RSA")
        || upper.ends_with(".DSA")
        || upper.ends_with(".EC")
        || upper.starts_with("SIG-")
}

pub fn verify_v1_manifest_digests(
    section: &BTreeMap<String, String>,
    suffix: &str,
    data: &[u8],
    context: &str,
) -> Result<()> {
    let mut checked = 0usize;
    let sha256_key = format!("SHA-256-{suffix}");
    if let Some(expected) = section.get(&sha256_key) {
        if base64_encode(&Sha256Hasher::digest(data)) != *expected {
            return Err(VerifyError::Format(format!(
                "{context} SHA-256 digest mismatch"
            )));
        }
        checked += 1;
    }
    let sha384_key = format!("SHA-384-{suffix}");
    if let Some(expected) = section.get(&sha384_key) {
        if base64_encode(&Sha384Hasher::digest(data)) != *expected {
            return Err(VerifyError::Format(format!(
                "{context} SHA-384 digest mismatch"
            )));
        }
        checked += 1;
    }
    let sha512_key = format!("SHA-512-{suffix}");
    if let Some(expected) = section.get(&sha512_key) {
        if base64_encode(&Sha512Hasher::digest(data)) != *expected {
            return Err(VerifyError::Format(format!(
                "{context} SHA-512 digest mismatch"
            )));
        }
        checked += 1;
    }
    for sha1_key in [format!("SHA1-{suffix}"), format!("SHA-1-{suffix}")] {
        if let Some(expected) = section.get(&sha1_key) {
            if base64_encode(&sha1_digest(data)) != *expected {
                return Err(VerifyError::Format(format!(
                    "{context} SHA-1 digest mismatch"
                )));
            }
            checked += 1;
        }
    }
    if checked == 0 {
        return Err(VerifyError::Format(format!(
            "{context} lacks a supported digest"
        )));
    }
    Ok(())
}

pub fn check_v1_apk_signed_rollback(
    sf_main: &BTreeMap<String, String>,
    sf_name: &str,
) -> Result<()> {
    for (hdr_key, hdr_val) in sf_main {
        if hdr_key.eq_ignore_ascii_case("X-Android-APK-Signed") {
            for token in hdr_val.split(',') {
                let trimmed = token.trim();
                if let Ok(scheme_id) = trimmed.parse::<u32>()
                    && matches!(scheme_id, 2 | 3 | 31)
                {
                    return Err(VerifyError::Format(format!(
                        "{sf_name} declares X-Android-APK-Signed scheme {scheme_id}, \
                         rejecting v1 fallback without verified v2/v3/v3.1 signature"
                    )));
                }
            }
        }
    }
    Ok(())
}

pub fn verify_v1_signers<R: Read + Seek>(reader: &mut R) -> Result<Vec<String>> {
    let size = reader.seek(SeekFrom::End(0))?;
    if size > MAX_APK_BYTES {
        return Err(VerifyError::Format(format!(
            "APK exceeds maximum allowed size of {MAX_APK_BYTES} bytes"
        )));
    }
    reader.seek(SeekFrom::Start(0))?;
    let mut archive = ZipArchive::new(reader)
        .map_err(|err| VerifyError::Format(format!("Invalid APK archive: {err}")))?;
    let mut manifest_name: Option<String> = None;
    let mut sf_map: BTreeMap<String, String> = BTreeMap::new();
    let mut sig_blocks: Vec<(String, String)> = Vec::new();
    let mut content_entries: Vec<String> = Vec::new();
    let mut seen_names = HashSet::new();

    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|err| VerifyError::Format(format!("Invalid APK entry: {err}")))?;
        let name = entry.name().to_owned();
        if !seen_names.insert(name.clone()) {
            return Err(VerifyError::Format(format!(
                "Duplicate APK ZIP entry: {name}"
            )));
        }
        if entry.is_dir() || name.ends_with('/') {
            continue;
        }
        if name == "META-INF/MANIFEST.MF" {
            manifest_name = Some(name);
        } else if let Some(rest) = name.strip_prefix("META-INF/")
            && !rest.contains('/')
        {
            let upper = rest.to_ascii_uppercase();
            if let Some(stem) = upper.strip_suffix(".SF") {
                sf_map.insert(stem.to_owned(), name);
            } else if let Some(stem) = upper
                .strip_suffix(".RSA")
                .or_else(|| upper.strip_suffix(".DSA"))
                .or_else(|| upper.strip_suffix(".EC"))
            {
                sig_blocks.push((stem.to_owned(), name));
            } else if !upper.starts_with("SIG-") {
                content_entries.push(name);
            }
        } else {
            content_entries.push(name);
        }
    }
    let Some(manifest_entry_name) = manifest_name else {
        return Err(VerifyError::Format("APK is not signed".to_owned()));
    };
    if sf_map.is_empty() || sig_blocks.is_empty() {
        return Err(VerifyError::Format("APK is not signed".to_owned()));
    }
    sig_blocks.sort_by(|a, b| a.1.cmp(&b.1));
    if sig_blocks.len() > MAX_SIGNERS {
        return Err(VerifyError::Format(
            "APK has too many v1 signature blocks".to_owned(),
        ));
    }

    let manifest_bytes =
        read_zip_entry_bounded(&mut archive, &manifest_entry_name, MAX_V1_MANIFEST)?;
    let manifest_sections = parse_jar_manifest_sections(&manifest_bytes)?;
    let mut manifest_entries: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for sec in manifest_sections.into_iter().skip(1) {
        if let Some(entry_name) = sec.get("Name").cloned() {
            manifest_entries.insert(entry_name, sec);
        }
    }

    let mut digests = Vec::new();
    for (stem, block_name) in sig_blocks {
        let sf_name = sf_map.get(&stem).ok_or_else(|| {
            VerifyError::Format(format!("APK signature {block_name} lacks matching .SF"))
        })?;
        let sf_bytes = read_zip_entry_bounded(&mut archive, sf_name, MAX_V1_MANIFEST)?;
        let raw = read_zip_entry_bounded(&mut archive, &block_name, MAX_V1_BLOCK)?;

        let content = Der::full_ber(&raw)?.expect(0x30)?.children_ber()?;
        if content.len() != 2 {
            return Err(VerifyError::Format(format!(
                "{block_name} is not PKCS#7 SignedData"
            )));
        }
        let mut iter = content.into_iter();
        let oid_el = iter
            .next()
            .ok_or_else(|| VerifyError::Format(format!("{block_name} is not PKCS#7 SignedData")))?;
        let data_el = iter
            .next()
            .ok_or_else(|| VerifyError::Format(format!("{block_name} is not PKCS#7 SignedData")))?;
        if oid_el.parse_oid()? != OID_SIGNED_DATA {
            return Err(VerifyError::Format(format!(
                "{block_name} is not PKCS#7 SignedData"
            )));
        }
        let a0_children = data_el.expect(0xA0)?.children_ber()?;
        let inner_seq = a0_children
            .into_iter()
            .next()
            .ok_or_else(|| VerifyError::Format(format!("{block_name} is not PKCS#7 SignedData")))?
            .expect(0x30)?;
        let fields = inner_seq.children_ber()?;
        let certs_el = fields
            .iter()
            .find(|f| f.tag == 0xA0)
            .ok_or_else(|| VerifyError::Format(format!("{block_name} has no certificate")))?;
        let certs = certs_el.children_ber()?;
        if certs.is_empty() || certs.len() > MAX_CERTIFICATES {
            return Err(VerifyError::Format(format!(
                "{block_name} has invalid certificate count"
            )));
        }
        let mut cert_infos = Vec::with_capacity(certs.len());
        for c in &certs {
            cert_infos.push(extract_cert_info(c.raw())?);
        }

        let signer_infos_el = fields
            .last()
            .ok_or_else(|| VerifyError::Format(format!("{block_name} has no signerInfos")))?
            .clone()
            .expect(0x31)?;
        let signer_infos = signer_infos_el.children_ber()?;
        if signer_infos.is_empty() || signer_infos.len() > MAX_SIGNERS {
            return Err(VerifyError::Format(format!(
                "{block_name} has no SignerInfo"
            )));
        }

        for si in signer_infos {
            let si_fields = si.expect(0x30)?.children_ber()?;
            if si_fields.len() < 5 {
                return Err(VerifyError::Format(format!(
                    "Malformed PKCS#7 SignerInfo in {block_name}"
                )));
            }
            let sid = &si_fields[1];
            let matched_cert = match sid.tag {
                0x30 => {
                    let parts = sid.children_ber()?;
                    if parts.len() != 2 {
                        return Err(VerifyError::Format(format!(
                            "Malformed SignerIdentifier in {block_name}"
                        )));
                    }
                    let issuer_raw = parts[0].raw();
                    let serial_raw = parts[1].clone().expect(0x02)?.raw();
                    cert_infos
                        .iter()
                        .find(|c| c.issuer_raw == issuer_raw && c.serial_raw == serial_raw)
                }
                0x80 => {
                    let ski_bytes = sid.value();
                    cert_infos
                        .iter()
                        .find(|c| c.ski.as_deref() == Some(ski_bytes))
                }
                _ => None,
            }
            .ok_or_else(|| {
                VerifyError::Format(format!(
                    "{block_name} SignerInfo does not match any bundled certificate"
                ))
            })?;

            let digest_alg_parts = si_fields[2].clone().expect(0x30)?.children_ber()?;
            let digest_oid = digest_alg_parts
                .first()
                .ok_or_else(|| VerifyError::Format(format!("Missing digest OID in {block_name}")))?
                .clone()
                .parse_oid()?;
            let digest_kind = match digest_oid.as_str() {
                OID_SHA1 => DigestKind::Sha1,
                OID_SHA256 => DigestKind::Sha256,
                OID_SHA384 => DigestKind::Sha384,
                OID_SHA512 => DigestKind::Sha512,
                _ => {
                    return Err(VerifyError::Format(format!(
                        "Unsupported PKCS#7 digest algorithm {digest_oid}"
                    )));
                }
            };

            let mut at = 3usize;
            let signed_attrs = if si_fields[at].tag == 0xA0 {
                let attrs = &si_fields[at];
                at += 1;
                Some(attrs)
            } else {
                None
            };
            if si_fields.len() < at + 2 {
                return Err(VerifyError::Format(format!(
                    "Truncated PKCS#7 SignerInfo in {block_name}"
                )));
            }
            let sig_alg_parts = si_fields[at].clone().expect(0x30)?.children_ber()?;
            let sig_alg_oid = sig_alg_parts
                .first()
                .ok_or_else(|| {
                    VerifyError::Format(format!("Missing signature OID in {block_name}"))
                })?
                .clone()
                .parse_oid()?;
            #[derive(Clone, Copy)]
            enum V1SigScheme {
                Rsa,
                Ecdsa,
                Ed25519,
            }
            let v1_scheme = match (sig_alg_oid.as_str(), &matched_cert.pub_key) {
                (OID_RSA_ENCRYPTION, SigningPublicKey::Rsa(_)) => V1SigScheme::Rsa,
                (OID_SHA1_WITH_RSA, SigningPublicKey::Rsa(_))
                    if digest_kind == DigestKind::Sha1 =>
                {
                    V1SigScheme::Rsa
                }
                (OID_SHA256_WITH_RSA, SigningPublicKey::Rsa(_))
                    if digest_kind == DigestKind::Sha256 =>
                {
                    V1SigScheme::Rsa
                }
                (OID_SHA384_WITH_RSA, SigningPublicKey::Rsa(_))
                    if digest_kind == DigestKind::Sha384 =>
                {
                    V1SigScheme::Rsa
                }
                (OID_SHA512_WITH_RSA, SigningPublicKey::Rsa(_))
                    if digest_kind == DigestKind::Sha512 =>
                {
                    V1SigScheme::Rsa
                }
                (OID_ECDSA_WITH_SHA1, SigningPublicKey::Ecdsa(_))
                    if digest_kind == DigestKind::Sha1 =>
                {
                    V1SigScheme::Ecdsa
                }
                (OID_ECDSA_WITH_SHA256, SigningPublicKey::Ecdsa(_))
                    if digest_kind == DigestKind::Sha256 =>
                {
                    V1SigScheme::Ecdsa
                }
                (OID_ECDSA_WITH_SHA384, SigningPublicKey::Ecdsa(_))
                    if digest_kind == DigestKind::Sha384 =>
                {
                    V1SigScheme::Ecdsa
                }
                (OID_ECDSA_WITH_SHA512, SigningPublicKey::Ecdsa(_))
                    if digest_kind == DigestKind::Sha512 =>
                {
                    V1SigScheme::Ecdsa
                }
                (OID_ED25519, SigningPublicKey::Ed25519(_)) => V1SigScheme::Ed25519,
                _ => {
                    return Err(VerifyError::Format(format!(
                        "Unsupported PKCS#7 signature algorithm {sig_alg_oid}"
                    )));
                }
            };
            let sig_bytes = si_fields[at + 1].clone().expect(0x04)?.value();

            let sf_hash = hash_for_digest_kind(digest_kind, &sf_bytes);

            let msg_to_verify: Vec<u8> = if let Some(attrs) = signed_attrs {
                let attr_list = attrs.children_ber()?;
                let mut md_values: Vec<Vec<u8>> = Vec::new();
                let mut ct_values: Vec<String> = Vec::new();
                let mut reencoded_body = Vec::new();
                for attr in attr_list {
                    reencoded_body.extend_from_slice(attr.raw());
                    let parts = attr.expect(0x30)?.children_ber()?;
                    if parts.len() < 2 {
                        return Err(VerifyError::Format(format!(
                            "Malformed signedAttribute in {block_name}"
                        )));
                    }
                    let attr_oid = parts[0].clone().parse_oid()?;
                    let values = parts[1].clone().expect(0x31)?.children_ber()?;
                    if attr_oid == OID_MESSAGE_DIGEST {
                        for v in values {
                            md_values.push(v.expect(0x04)?.value().to_vec());
                        }
                    } else if attr_oid == OID_CONTENT_TYPE {
                        for v in values {
                            ct_values.push(v.parse_oid()?);
                        }
                    }
                }
                if !ct_values.is_empty() && (ct_values.len() != 1 || ct_values[0] != OID_DATA) {
                    return Err(VerifyError::Format(format!(
                        "Unexpected PKCS#7 contentType attribute in {block_name}"
                    )));
                }
                if md_values.len() != 1 || md_values[0] != sf_hash {
                    return Err(VerifyError::Format(format!(
                        "PKCS#7 signedAttrs messageDigest mismatch in {block_name}"
                    )));
                }
                encode_der_set(&reencoded_body)
            } else {
                sf_bytes.clone()
            };

            match (v1_scheme, &matched_cert.pub_key) {
                (V1SigScheme::Rsa, SigningPublicKey::Rsa(rsa_key)) => {
                    verify_rsa_pkcs1_v15(rsa_key, digest_kind, &msg_to_verify, sig_bytes)?;
                }
                (V1SigScheme::Ecdsa, SigningPublicKey::Ecdsa(ec_key)) => {
                    verify_ecdsa(ec_key, digest_kind, &msg_to_verify, sig_bytes)?;
                }
                (V1SigScheme::Ed25519, SigningPublicKey::Ed25519(ed_key)) => {
                    verify_ed25519(ed_key, &msg_to_verify, sig_bytes)?;
                }
                _ => {
                    return Err(VerifyError::Format(format!(
                        "Unsupported PKCS#7 signature algorithm {sig_alg_oid}"
                    )));
                }
            }

            let cert_digest = format_lower_hex(&Sha256Hasher::digest(matched_cert.raw));
            if !digests.contains(&cert_digest) {
                digests.push(cert_digest);
            }
        }

        let sf_sections = parse_jar_manifest_sections(&sf_bytes)?;
        let sf_main = sf_sections.first().ok_or_else(|| {
            VerifyError::Format(format!("{sf_name} lacks main signature section"))
        })?;
        check_v1_apk_signed_rollback(sf_main, sf_name)?;
        verify_v1_manifest_digests(sf_main, "Digest-Manifest", &manifest_bytes, sf_name)?;
    }

    for entry_name in content_entries {
        if is_v1_signature_related_entry(&entry_name) {
            continue;
        }
        let sec = manifest_entries.get(&entry_name).ok_or_else(|| {
            VerifyError::Format(format!(
                "APK entry {entry_name} missing from META-INF/MANIFEST.MF"
            ))
        })?;
        let data = read_zip_entry_bounded(&mut archive, &entry_name, MAX_V1_ENTRY)?;
        verify_v1_manifest_digests(sec, "Digest", &data, &entry_name)?;
    }

    if digests.is_empty() {
        return Err(VerifyError::Format("APK is not signed".to_owned()));
    }
    Ok(digests)
}
