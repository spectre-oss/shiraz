// SPDX-License-Identifier: GPL-3.0-only
//! Unit and regression tests for `shiraz-verify`.

use std::fs;
use std::path::Path;

use sha2::{Digest, Sha256 as Sha256Hasher, Sha512 as Sha512Hasher};
use tempfile::TempDir;

use crate::cert::{extract_cert_info, parse_signing_spki};
use crate::crypto::{
    BigUint, ChunkDigestKind, DigestKind, EcCurve, EcJacPoint, Ed25519Curve, EdPoint, RsaPublicKey,
    SigningPublicKey, base64_encode, digest_message_pkcs1, ec_is_on_curve, ec_shamir_mul,
    ed_decode_point, ed_scalar_mul, ed25519_curve, format_lower_hex, hash_for_digest_kind, mgf1,
    sha1_digest, verify_ecdsa, verify_ed25519, verify_rsa_pkcs1_v15, verify_rsa_pss,
};
use crate::v2_v3_block::{
    ALG_ECDSA_SHA256, ALG_ECDSA_SHA512, ALG_RSA_PKCS1_SHA256, ALG_RSA_PKCS1_SHA512,
    ALG_RSA_PSS_SHA256, ATTR_PROOF_OF_ROTATION, ATTR_STRIPPING_PROTECTION, BLOCK_MAGIC, CHUNK_SIZE,
    SCHEME_V2, SCHEME_V3, SCHEME_V31,
};
use crate::{
    MAX_APK_BYTES, Result, VerifiedSignature, VerifyError, VerifyOptions, verify_apk_bytes,
    verify_apk_bytes_with_options, verify_apk_path,
};

struct ApkSignerVerifier;

impl ApkSignerVerifier {
    fn verify_apk(&self, path: &std::path::Path) -> Result<VerifiedSignature> {
        verify_apk_path(path)
    }
}

fn parse_rsa_spki(spki_der: &[u8]) -> Result<RsaPublicKey> {
    match parse_signing_spki(spki_der)? {
        SigningPublicKey::Rsa(k) => Ok(k),
        _ => Err(VerifyError::Format("Expected RSA SPKI".to_owned())),
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for &(name, data) in entries {
        let offset = out.len() as u32;
        let name_bytes = name.as_bytes();
        let sum = crc32(data);
        let size = data.len() as u32;

        out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&sum.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&sum.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);

    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn base_unsigned_zip() -> Vec<u8> {
    let manifest =
        br#"<manifest package="org.example.sigtest" versionCode="1"><application/></manifest>"#;
    let mut dex = vec![0u8; 112];
    dex[..8].copy_from_slice(b"dex\n035\0");
    dex[32..36].copy_from_slice(&112u32.to_le_bytes());
    dex[36..40].copy_from_slice(&112u32.to_le_bytes());
    build_stored_zip(&[("AndroidManifest.xml", manifest), ("classes.dex", &dex)])
}

fn length_prefixed(item: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + item.len());
    out.extend_from_slice(&(item.len() as u32).to_le_bytes());
    out.extend_from_slice(item);
    out
}

fn compute_zip_chunked_digest(
    orig: &[u8],
    cd_offset: usize,
    eocd_offset: usize,
    new_cd_offset: u32,
    kind: ChunkDigestKind,
) -> Vec<u8> {
    let mut patched_eocd = orig[eocd_offset..].to_vec();
    patched_eocd[16..20].copy_from_slice(&new_cd_offset.to_le_bytes());

    let mut chunk_digests = Vec::new();
    for section in [
        &orig[..cd_offset],
        &orig[cd_offset..eocd_offset],
        &patched_eocd,
    ] {
        for chunk in section.chunks(CHUNK_SIZE) {
            let len_le = (chunk.len() as u32).to_le_bytes();
            let d = match kind {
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
            chunk_digests.push(d);
        }
    }
    let count_le = (chunk_digests.len() as u32).to_le_bytes();
    match kind {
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
    }
}

const TEST_KEY1_N: [u8; 128] = [
    0xd9, 0xcf, 0xe3, 0x35, 0x7f, 0x51, 0x06, 0xc5, 0xca, 0x2a, 0x9a, 0xf8, 0x59, 0xc3, 0x4a, 0x14,
    0x34, 0x59, 0x44, 0x57, 0x00, 0x92, 0x6f, 0xad, 0xf2, 0x3c, 0xfc, 0x19, 0xdd, 0x88, 0x4f, 0xda,
    0x4e, 0xf7, 0xaa, 0x18, 0xc5, 0x01, 0x9a, 0xa6, 0xb0, 0x2e, 0xd8, 0x64, 0x01, 0x05, 0x25, 0x5c,
    0x9e, 0x7c, 0x48, 0xc6, 0xfa, 0x19, 0x83, 0xe0, 0x41, 0x1b, 0x90, 0x2c, 0x21, 0xd2, 0xaf, 0xf8,
    0x2b, 0xad, 0x41, 0x85, 0xbf, 0xf8, 0x56, 0xee, 0xd1, 0xbb, 0x8e, 0x55, 0xb4, 0x0f, 0x39, 0x79,
    0xeb, 0x4c, 0xc4, 0x48, 0x61, 0xd8, 0xbc, 0xac, 0x7a, 0xeb, 0x51, 0xf6, 0x36, 0x9d, 0xfa, 0x52,
    0x5b, 0x87, 0xd1, 0xf1, 0x0e, 0x3f, 0x11, 0x55, 0x01, 0xc0, 0x95, 0x31, 0x26, 0x49, 0xd5, 0x56,
    0x55, 0x51, 0xdf, 0x1b, 0xbd, 0x57, 0xdd, 0xc4, 0x13, 0x90, 0xaf, 0x54, 0xc9, 0x16, 0x34, 0x11,
];
const TEST_KEY1_D: [u8; 128] = [
    0x57, 0xac, 0x82, 0x7c, 0xaa, 0x3e, 0xe7, 0x46, 0xfe, 0x55, 0xa0, 0x03, 0x8f, 0xbe, 0x38, 0x37,
    0x61, 0xca, 0xfc, 0xe3, 0x38, 0x6b, 0xb9, 0x60, 0x7f, 0x3d, 0x65, 0x0c, 0xd4, 0x4b, 0x66, 0x39,
    0x2d, 0xc8, 0x2b, 0x43, 0xc5, 0x29, 0x1c, 0x23, 0x34, 0x8f, 0xe6, 0xb2, 0x7a, 0x66, 0xa3, 0xdf,
    0x60, 0x3c, 0x0e, 0xdf, 0x69, 0x14, 0x94, 0x2c, 0xd4, 0x88, 0x4f, 0xc4, 0x33, 0xe9, 0x26, 0xc3,
    0x34, 0x36, 0xaa, 0xbc, 0xdc, 0x2b, 0x5c, 0xf6, 0xa4, 0x2a, 0x07, 0xf5, 0x8c, 0xdc, 0xd0, 0xbd,
    0x3d, 0xb0, 0x5b, 0x85, 0x72, 0x4d, 0xc7, 0x35, 0x0d, 0xb9, 0x96, 0x8d, 0x06, 0xc2, 0xfa, 0x70,
    0x09, 0x98, 0x72, 0x63, 0x5e, 0xab, 0x8b, 0xc2, 0x2e, 0xbb, 0x20, 0x31, 0x85, 0x5a, 0x49, 0x21,
    0x50, 0x77, 0x89, 0xb1, 0xb6, 0x3f, 0x2c, 0x4e, 0x33, 0x5e, 0x63, 0xda, 0x6b, 0x82, 0x38, 0x71,
];
const TEST_KEY2_N: [u8; 128] = [
    0xe6, 0x7b, 0x02, 0xec, 0xeb, 0x61, 0xca, 0x21, 0x85, 0x34, 0x39, 0x10, 0x78, 0x17, 0x2f, 0x0c,
    0xfb, 0x11, 0xed, 0xe3, 0x1a, 0x75, 0x31, 0x05, 0xbf, 0x86, 0xbc, 0x01, 0x11, 0xa8, 0x19, 0x00,
    0x62, 0x83, 0x9c, 0xc7, 0x7e, 0xe8, 0x81, 0x46, 0x71, 0x5e, 0x03, 0x3a, 0x36, 0x95, 0xc9, 0x72,
    0xb1, 0x17, 0x63, 0xd5, 0x80, 0x2b, 0xf7, 0x36, 0x57, 0xf4, 0x49, 0xaf, 0x83, 0x3e, 0x95, 0x5b,
    0x4b, 0x9e, 0xc3, 0x0c, 0xe0, 0x91, 0xb6, 0x17, 0x93, 0x09, 0x6e, 0xd5, 0x11, 0x60, 0x8a, 0xfd,
    0xac, 0x80, 0x70, 0x9f, 0x68, 0xff, 0x70, 0xbd, 0x44, 0xd7, 0xa7, 0x8a, 0x3b, 0x68, 0x80, 0xb9,
    0xcb, 0x64, 0x33, 0x85, 0x2c, 0x4a, 0x60, 0x99, 0xd7, 0x0b, 0x18, 0x2e, 0x74, 0xd8, 0x5e, 0x14,
    0x39, 0xa6, 0x51, 0x98, 0xb1, 0x38, 0x41, 0x70, 0x35, 0xd8, 0x9f, 0x5c, 0x86, 0x0c, 0xf1, 0x3f,
];
const TEST_KEY2_D: [u8; 128] = [
    0x16, 0xc5, 0x72, 0x8d, 0x8b, 0xd7, 0xf6, 0x8b, 0x87, 0x48, 0x98, 0x96, 0xba, 0xf6, 0xb7, 0x6c,
    0x55, 0xe5, 0xf8, 0x95, 0xe6, 0x88, 0x4b, 0x96, 0xa0, 0xcc, 0xa4, 0x08, 0x8b, 0x01, 0x0b, 0xaf,
    0x51, 0x0c, 0x65, 0xd2, 0x04, 0x04, 0xde, 0xb8, 0xe1, 0xfc, 0x82, 0xdf, 0x1e, 0x83, 0x80, 0x0a,
    0xb7, 0xda, 0x72, 0xbf, 0xa6, 0x51, 0x31, 0xb4, 0x89, 0xce, 0x15, 0xf5, 0xa4, 0x46, 0xeb, 0xa4,
    0x90, 0x78, 0xf2, 0x84, 0x17, 0xdc, 0x28, 0x97, 0xf0, 0x29, 0xad, 0x4c, 0x58, 0xae, 0x2c, 0x79,
    0x1c, 0xa6, 0xf3, 0x58, 0x0e, 0x90, 0xe2, 0xf0, 0xe7, 0x41, 0xbf, 0x42, 0x69, 0xce, 0xd3, 0x38,
    0xb4, 0x3f, 0x1b, 0x1b, 0x4c, 0xd8, 0x35, 0x47, 0x00, 0xd8, 0xa5, 0x3e, 0x47, 0x9d, 0x19, 0xc3,
    0x3e, 0xac, 0x57, 0xb0, 0x24, 0xef, 0xc9, 0x44, 0x73, 0xa4, 0xad, 0xa3, 0xe8, 0x4d, 0x9d, 0x99,
];
const TEST_RSA_E: [u8; 3] = [0x01, 0x00, 0x01]; // 65537

fn der_positive_int(bytes: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(bytes.len() + 1);
    if bytes.first().is_some_and(|&b| (b & 0x80) != 0) {
        body.push(0x00);
    }
    body.extend_from_slice(bytes);
    der_tlv(0x02, &body)
}

fn build_rsa_spki_der(n_bytes: &[u8], e_bytes: &[u8]) -> Vec<u8> {
    let mut rsa_pub_body = Vec::new();
    rsa_pub_body.extend_from_slice(&der_positive_int(n_bytes));
    rsa_pub_body.extend_from_slice(&der_positive_int(e_bytes));
    let rsa_pub = der_tlv(0x30, &rsa_pub_body);

    let mut bit_str = Vec::with_capacity(1 + rsa_pub.len());
    bit_str.push(0x00);
    bit_str.extend_from_slice(&rsa_pub);

    let mut alg_body = Vec::new();
    alg_body.extend_from_slice(&der_tlv(
        0x06,
        &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x01],
    ));
    alg_body.extend_from_slice(&der_tlv(0x05, &[]));
    let alg = der_tlv(0x30, &alg_body);

    let mut spki_body = Vec::new();
    spki_body.extend_from_slice(&alg);
    spki_body.extend_from_slice(&der_tlv(0x03, &bit_str));
    der_tlv(0x30, &spki_body)
}

fn sign_pkcs1_v15(n_bytes: &[u8], d_bytes: &[u8], kind: DigestKind, msg: &[u8]) -> Vec<u8> {
    let n = BigUint::from_be_bytes(n_bytes);
    let d = BigUint::from_be_bytes(d_bytes);
    let k = n_bytes.len();
    let (prefix, digest) = digest_message_pkcs1(kind, msg);
    let t_len = prefix.len() + digest.len();
    let ps_len = k - 3 - t_len;
    let mut em = Vec::with_capacity(k);
    em.push(0x00);
    em.push(0x01);
    em.extend(std::iter::repeat_n(0xFFu8, ps_len));
    em.push(0x00);
    em.extend_from_slice(prefix);
    em.extend_from_slice(&digest);
    let m = BigUint::from_be_bytes(&em);
    m.modpow(&d, &n).to_be_bytes_padded(k).unwrap()
}

fn sign_pss_sha512(n_bytes: &[u8], d_bytes: &[u8], msg: &[u8]) -> Vec<u8> {
    let n = BigUint::from_be_bytes(n_bytes);
    let d = BigUint::from_be_bytes(d_bytes);
    let n_bits = n.bit_len();
    let em_bits = n_bits - 1;
    let em_len = em_bits.div_ceil(8);
    let h_len = 64usize;
    let s_len = 64usize;
    // For 1024-bit RSA (em_len=128), 2*64+2=130 doesn't fit SHA-512 PSS;
    // SHA-256 PSS (2*32+2=66 <= 128) fits cleanly. Keep this helper for SHA-256 PSS.
    let _ = (h_len, s_len, em_len, n, d, msg);
    unreachable!()
}

fn sign_pss_sha256(n_bytes: &[u8], d_bytes: &[u8], msg: &[u8]) -> Vec<u8> {
    let n = BigUint::from_be_bytes(n_bytes);
    let d = BigUint::from_be_bytes(d_bytes);
    let k = n_bytes.len();
    let em_bits = n.bit_len() - 1;
    let em_len = em_bits.div_ceil(8);
    let h_len = 32usize;
    let s_len = 32usize;
    let m_hash = Sha256Hasher::digest(msg);
    let salt = [0x42u8; 32];
    let mut m_prime = Vec::with_capacity(8 + h_len + s_len);
    m_prime.extend_from_slice(&[0u8; 8]);
    m_prime.extend_from_slice(&m_hash);
    m_prime.extend_from_slice(&salt);
    let h = Sha256Hasher::digest(&m_prime);

    let db_len = em_len - h_len - 1;
    let mut db = vec![0u8; db_len];
    db[em_len - h_len - s_len - 2] = 0x01;
    db[db_len - s_len..].copy_from_slice(&salt);
    let mask = mgf1(&h, db_len, ChunkDigestKind::Sha256);
    let mut masked_db = vec![0u8; db_len];
    for i in 0..db_len {
        masked_db[i] = db[i] ^ mask[i];
    }
    let unused_bits = 8 * em_len - em_bits;
    masked_db[0] &= 0xFFu8 >> unused_bits;

    let mut em = Vec::with_capacity(em_len);
    em.extend_from_slice(&masked_db);
    em.extend_from_slice(&h);
    em.push(0xBC);
    let m = BigUint::from_be_bytes(&em);
    m.modpow(&d, &n).to_be_bytes_padded(k).unwrap()
}

fn build_test_cert(n_bytes: &[u8], d_bytes: &[u8], serial: u8, cn: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let spki = build_rsa_spki_der(n_bytes, &TEST_RSA_E);
    let version = der_tlv(0xA0, &der_tlv(0x02, &[0x02])); // v3
    let serial_der = der_tlv(0x02, &[serial]);
    let sig_alg = {
        let mut b = Vec::new();
        b.extend_from_slice(&der_tlv(
            0x06,
            &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0B],
        ));
        b.extend_from_slice(&der_tlv(0x05, &[]));
        der_tlv(0x30, &b)
    };
    let cn_attr = {
        let mut atv = Vec::new();
        atv.extend_from_slice(&der_tlv(0x06, &[0x55, 0x04, 0x03]));
        atv.extend_from_slice(&der_tlv(0x0C, cn));
        der_tlv(0x30, &der_tlv(0x31, &der_tlv(0x30, &atv)))
    };
    let validity = {
        let mut v = Vec::new();
        v.extend_from_slice(&der_tlv(0x17, b"250101000000Z"));
        v.extend_from_slice(&der_tlv(0x17, b"350101000000Z"));
        der_tlv(0x30, &v)
    };

    let mut tbs_body = Vec::new();
    tbs_body.extend_from_slice(&version);
    tbs_body.extend_from_slice(&serial_der);
    tbs_body.extend_from_slice(&sig_alg);
    tbs_body.extend_from_slice(&cn_attr);
    tbs_body.extend_from_slice(&validity);
    tbs_body.extend_from_slice(&cn_attr);
    tbs_body.extend_from_slice(&spki);
    let tbs = der_tlv(0x30, &tbs_body);

    let cert_sig = sign_pkcs1_v15(n_bytes, d_bytes, DigestKind::Sha256, &tbs);
    let mut cert_sig_bits = vec![0x00];
    cert_sig_bits.extend_from_slice(&cert_sig);

    let mut cert_body = Vec::new();
    cert_body.extend_from_slice(&tbs);
    cert_body.extend_from_slice(&sig_alg);
    cert_body.extend_from_slice(&der_tlv(0x03, &cert_sig_bits));
    (der_tlv(0x30, &cert_body), spki)
}

fn build_v2_signer_bytes(
    content_digest: &[u8],
    digest_alg_id: u32,
    sig_alg_id: u32,
    cert: &[u8],
    pub_key: &[u8],
    n_bytes: &[u8],
    d_bytes: &[u8],
) -> Vec<u8> {
    let mut digest_entry = Vec::new();
    digest_entry.extend_from_slice(&digest_alg_id.to_le_bytes());
    digest_entry.extend_from_slice(&length_prefixed(content_digest));
    let digests = length_prefixed(&digest_entry);
    let certs = length_prefixed(cert);

    let mut signed_data = Vec::new();
    signed_data.extend_from_slice(&length_prefixed(&digests));
    signed_data.extend_from_slice(&length_prefixed(&certs));
    signed_data.extend_from_slice(&0u32.to_le_bytes()); // additional_attributes

    let sig_bytes = match sig_alg_id {
        ALG_RSA_PSS_SHA256 => sign_pss_sha256(n_bytes, d_bytes, &signed_data),
        ALG_RSA_PKCS1_SHA256 => sign_pkcs1_v15(n_bytes, d_bytes, DigestKind::Sha256, &signed_data),
        ALG_RSA_PKCS1_SHA512 => sign_pkcs1_v15(n_bytes, d_bytes, DigestKind::Sha512, &signed_data),
        _ => b"FORGED_SIG".to_vec(),
    };

    let mut sig_entry = Vec::new();
    sig_entry.extend_from_slice(&sig_alg_id.to_le_bytes());
    sig_entry.extend_from_slice(&length_prefixed(&sig_bytes));
    let sigs = length_prefixed(&sig_entry);

    let mut signer = Vec::new();
    signer.extend_from_slice(&length_prefixed(&signed_data));
    signer.extend_from_slice(&length_prefixed(&sigs));
    signer.extend_from_slice(&length_prefixed(pub_key));
    signer
}

#[allow(clippy::too_many_arguments)]
fn build_v3_signer_bytes(
    content_digest: &[u8],
    digest_alg_id: u32,
    sig_alg_id: u32,
    cert: &[u8],
    pub_key: &[u8],
    n_bytes: &[u8],
    d_bytes: &[u8],
    signer_sdk: (u32, u32),
    signed_sdk: (u32, u32),
    additional_attrs: &[u8],
) -> Vec<u8> {
    let mut digest_entry = Vec::new();
    digest_entry.extend_from_slice(&digest_alg_id.to_le_bytes());
    digest_entry.extend_from_slice(&length_prefixed(content_digest));
    let digests = length_prefixed(&digest_entry);
    let certs = length_prefixed(cert);

    let mut signed_data = Vec::new();
    signed_data.extend_from_slice(&length_prefixed(&digests));
    signed_data.extend_from_slice(&length_prefixed(&certs));
    signed_data.extend_from_slice(&signed_sdk.0.to_le_bytes());
    signed_data.extend_from_slice(&signed_sdk.1.to_le_bytes());
    signed_data.extend_from_slice(&length_prefixed(additional_attrs));

    let sig_bytes = match sig_alg_id {
        ALG_RSA_PSS_SHA256 => sign_pss_sha256(n_bytes, d_bytes, &signed_data),
        ALG_RSA_PKCS1_SHA256 => sign_pkcs1_v15(n_bytes, d_bytes, DigestKind::Sha256, &signed_data),
        ALG_RSA_PKCS1_SHA512 => sign_pkcs1_v15(n_bytes, d_bytes, DigestKind::Sha512, &signed_data),
        _ => b"FORGED_SIG".to_vec(),
    };

    let mut sig_entry = Vec::new();
    sig_entry.extend_from_slice(&sig_alg_id.to_le_bytes());
    sig_entry.extend_from_slice(&length_prefixed(&sig_bytes));
    let sigs = length_prefixed(&sig_entry);

    let mut signer = Vec::new();
    signer.extend_from_slice(&length_prefixed(&signed_data));
    signer.extend_from_slice(&signer_sdk.0.to_le_bytes());
    signer.extend_from_slice(&signer_sdk.1.to_le_bytes());
    signer.extend_from_slice(&length_prefixed(&sigs));
    signer.extend_from_slice(&length_prefixed(pub_key));
    signer
}

fn wrap_signing_block(pairs_list: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut pairs = Vec::new();
    for (id, val) in pairs_list {
        let pair_len = (4 + val.len()) as u64;
        pairs.extend_from_slice(&pair_len.to_le_bytes());
        pairs.extend_from_slice(&id.to_le_bytes());
        pairs.extend_from_slice(val);
    }
    let block_size = (pairs.len() + 24) as u64;
    let mut sig_block = Vec::new();
    sig_block.extend_from_slice(&block_size.to_le_bytes());
    sig_block.extend_from_slice(&pairs);
    sig_block.extend_from_slice(&block_size.to_le_bytes());
    sig_block.extend_from_slice(BLOCK_MAGIC);
    sig_block
}

fn assemble_apk_with_pairs<F>(orig: &[u8], kind: ChunkDigestKind, make_pairs: F) -> Vec<u8>
where
    F: FnOnce(&[u8]) -> Vec<(u32, Vec<u8>)>,
{
    let eocd_pos = orig.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
    let cd_offset =
        u32::from_le_bytes(orig[eocd_pos + 16..eocd_pos + 20].try_into().unwrap()) as usize;

    let real_digest = compute_zip_chunked_digest(orig, cd_offset, eocd_pos, cd_offset as u32, kind);
    let sig_block = wrap_signing_block(&make_pairs(&real_digest));
    let new_cd_offset = (cd_offset + sig_block.len()) as u32;

    let mut out = Vec::with_capacity(orig.len() + sig_block.len());
    out.extend_from_slice(&orig[..cd_offset]);
    out.extend_from_slice(&sig_block);
    out.extend_from_slice(&orig[cd_offset..]);
    let new_eocd_pos = eocd_pos + sig_block.len();
    out[new_eocd_pos + 16..new_eocd_pos + 20].copy_from_slice(&new_cd_offset.to_le_bytes());
    out
}

fn sha256_hex_bytes(data: &[u8]) -> String {
    let mut h = Sha256Hasher::new();
    h.update(data);
    format_lower_hex(&h.finalize())
}

fn der_tlv(tag: u8, value: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    if value.len() < 128 {
        out.push(value.len() as u8);
    } else {
        let bytes = (value.len() as u32).to_be_bytes();
        let trimmed: Vec<u8> = bytes.into_iter().skip_while(|&b| b == 0).collect();
        out.push(0x80 | (trimmed.len() as u8));
        out.extend_from_slice(&trimmed);
    }
    out.extend_from_slice(value);
    out
}

fn ber_indefinite_tlv(tag: u8, value: &[u8]) -> Vec<u8> {
    let mut out = vec![tag, 0x80];
    out.extend_from_slice(value);
    out.extend_from_slice(&[0x00, 0x00]);
    out
}

fn build_pkcs7_signed_data_with_signer(
    cert: Option<&[u8]>,
    sf_bytes: Option<&[u8]>,
    n_bytes: &[u8],
    d_bytes: &[u8],
    use_signed_attrs: bool,
    use_sha1: bool,
    indefinite: bool,
) -> Vec<u8> {
    let oid_signed_data = [0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x02];
    let version = der_tlv(0x02, &[0x01]);
    let digest_algs = der_tlv(0x31, &[]);
    let encap_content = der_tlv(0x30, &[]);

    let signer_infos = if let (Some(cert_der), Some(sf)) = (cert, sf_bytes) {
        let info = extract_cert_info(cert_der).unwrap();
        let mut sid_body = Vec::new();
        sid_body.extend_from_slice(info.issuer_raw);
        sid_body.extend_from_slice(info.serial_raw);
        let sid = der_tlv(0x30, &sid_body);

        let (digest_oid, kind) = if use_sha1 {
            (&[0x2B, 0x0E, 0x03, 0x02, 0x1A][..], DigestKind::Sha1)
        } else {
            (
                &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01][..],
                DigestKind::Sha256,
            )
        };
        let digest_alg = {
            let mut b = Vec::new();
            b.extend_from_slice(&der_tlv(0x06, digest_oid));
            b.extend_from_slice(&der_tlv(0x05, &[]));
            der_tlv(0x30, &b)
        };
        let sig_alg = {
            let mut b = Vec::new();
            b.extend_from_slice(&der_tlv(
                0x06,
                &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x01],
            ));
            b.extend_from_slice(&der_tlv(0x05, &[]));
            der_tlv(0x30, &b)
        };

        let mut si_body = Vec::new();
        si_body.extend_from_slice(&der_tlv(0x02, &[0x01]));
        si_body.extend_from_slice(&sid);
        si_body.extend_from_slice(&digest_alg);

        let sig_bytes = if use_signed_attrs {
            let sf_hash = hash_for_digest_kind(kind, sf);
            let ct_attr = {
                let oid = der_tlv(
                    0x06,
                    &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x03],
                );
                let val = der_tlv(
                    0x31,
                    &der_tlv(
                        0x06,
                        &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x01],
                    ),
                );
                let mut a = Vec::new();
                a.extend_from_slice(&oid);
                a.extend_from_slice(&val);
                der_tlv(0x30, &a)
            };
            let md_attr = {
                let oid = der_tlv(
                    0x06,
                    &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x04],
                );
                let val = der_tlv(0x31, &der_tlv(0x04, &sf_hash));
                let mut a = Vec::new();
                a.extend_from_slice(&oid);
                a.extend_from_slice(&val);
                der_tlv(0x30, &a)
            };
            let mut attrs_inner = Vec::new();
            attrs_inner.extend_from_slice(&ct_attr);
            attrs_inner.extend_from_slice(&md_attr);
            si_body.extend_from_slice(&der_tlv(0xA0, &attrs_inner));
            let set_bytes = der_tlv(0x31, &attrs_inner);
            sign_pkcs1_v15(n_bytes, d_bytes, kind, &set_bytes)
        } else {
            sign_pkcs1_v15(n_bytes, d_bytes, kind, sf)
        };

        si_body.extend_from_slice(&sig_alg);
        si_body.extend_from_slice(&der_tlv(0x04, &sig_bytes));
        der_tlv(0x31, &der_tlv(0x30, &si_body))
    } else {
        der_tlv(0x31, &[])
    };

    let mut sd_fields = Vec::new();
    sd_fields.extend_from_slice(&version);
    sd_fields.extend_from_slice(&digest_algs);
    sd_fields.extend_from_slice(&encap_content);
    if let Some(c) = cert {
        sd_fields.extend_from_slice(&der_tlv(0xA0, c));
    }
    sd_fields.extend_from_slice(&signer_infos);

    let signed_data = der_tlv(0x30, &sd_fields);
    let oid_tlv = der_tlv(0x06, &oid_signed_data);
    if indefinite {
        let a0 = ber_indefinite_tlv(0xA0, &signed_data);
        let mut outer = Vec::new();
        outer.extend_from_slice(&oid_tlv);
        outer.extend_from_slice(&a0);
        ber_indefinite_tlv(0x30, &outer)
    } else {
        let a0 = der_tlv(0xA0, &signed_data);
        let mut outer = Vec::new();
        outer.extend_from_slice(&oid_tlv);
        outer.extend_from_slice(&a0);
        der_tlv(0x30, &outer)
    }
}

#[test]
fn sha1_and_biguint_primitives_match_vectors() {
    assert_eq!(
        format_lower_hex(&sha1_digest(b"abc")),
        "a9993e364706816aba3e25717850c26c9cd0d89d"
    );
    let msg = b"apk-signer-rsa-roundtrip";
    let sig = sign_pkcs1_v15(&TEST_KEY1_N, &TEST_KEY1_D, DigestKind::Sha256, msg);
    let (_cert, spki) = build_test_cert(&TEST_KEY1_N, &TEST_KEY1_D, 1, b"Test1");
    let key = parse_rsa_spki(&spki).unwrap();
    verify_rsa_pkcs1_v15(&key, DigestKind::Sha256, msg, &sig).unwrap();
    let pss_sig = sign_pss_sha256(&TEST_KEY1_N, &TEST_KEY1_D, msg);
    verify_rsa_pss(&key, ChunkDigestKind::Sha256, msg, &pss_sig).unwrap();
    let _ = sign_pss_sha512;
}

#[test]
fn v2_valid_forged_spki_mismatch_and_tampered_rejected() {
    let tmp = TempDir::new().unwrap();
    let (cert, spki) = build_test_cert(&TEST_KEY1_N, &TEST_KEY1_D, 1, b"Signer1");
    let (_cert2, spki2) = build_test_cert(&TEST_KEY2_N, &TEST_KEY2_D, 2, b"Signer2");
    let expected_cert = sha256_hex_bytes(&cert);

    // 1. Valid RSA-PKCS1-SHA256 v2 APK
    let apk_bytes =
        assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha256, |digest| {
            let signer = build_v2_signer_bytes(
                digest,
                ALG_RSA_PKCS1_SHA256,
                ALG_RSA_PKCS1_SHA256,
                &cert,
                &spki,
                &TEST_KEY1_N,
                &TEST_KEY1_D,
            );
            let signers = length_prefixed(&signer);
            vec![(SCHEME_V2, length_prefixed(&signers))]
        });

    let valid_path = tmp.path().join("v2_valid.apk");
    fs::write(&valid_path, &apk_bytes).unwrap();
    let verified = ApkSignerVerifier.verify_apk(&valid_path).unwrap();
    assert_eq!(verified.verified_signers_sha256.len(), 1);
    assert_eq!(verified.verified_signers_sha256[0].as_str(), expected_cert);

    // 1b. Trailing bytes after additional_attributes in signed_data -> rejected
    let aosp_apk =
        assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha256, |digest| {
            let mut digest_entry = Vec::new();
            digest_entry.extend_from_slice(&ALG_RSA_PKCS1_SHA256.to_le_bytes());
            digest_entry.extend_from_slice(&length_prefixed(digest));
            let digests = length_prefixed(&digest_entry);
            let certs = length_prefixed(&cert);
            let mut signed_data = Vec::new();
            signed_data.extend_from_slice(&length_prefixed(&digests));
            signed_data.extend_from_slice(&length_prefixed(&certs));
            signed_data.extend_from_slice(&0u32.to_le_bytes()); // additional_attributes
            signed_data.extend_from_slice(&0u32.to_le_bytes()); // trailing bytes after additional_attributes
            let sig = sign_pkcs1_v15(&TEST_KEY1_N, &TEST_KEY1_D, DigestKind::Sha256, &signed_data);
            let mut sig_entry = Vec::new();
            sig_entry.extend_from_slice(&ALG_RSA_PKCS1_SHA256.to_le_bytes());
            sig_entry.extend_from_slice(&length_prefixed(&sig));
            let sigs = length_prefixed(&sig_entry);
            let mut signer = Vec::new();
            signer.extend_from_slice(&length_prefixed(&signed_data));
            signer.extend_from_slice(&length_prefixed(&sigs));
            signer.extend_from_slice(&length_prefixed(&spki));
            vec![(SCHEME_V2, length_prefixed(&length_prefixed(&signer)))]
        });
    // 1. Exact AOSP v2 4-byte zero padding passes (matches real Firefox Beta APKs),
    //    while arbitrary non-zero trailing bytes are rejected.
    let aosp_path = tmp.path().join("v2_aosp_trailing_zero.apk");
    fs::write(&aosp_path, &aosp_apk).unwrap();
    let aosp_verified = ApkSignerVerifier.verify_apk(&aosp_path).unwrap();
    assert_eq!(aosp_verified.verified_signers_sha256.len(), 1);
    assert_eq!(
        aosp_verified.verified_signers_sha256[0].as_str(),
        sha256_hex_bytes(&cert)
    );
    let bad_trailing_apk =
        assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha256, |digest| {
            let mut digest_entry = Vec::new();
            digest_entry.extend_from_slice(&ALG_RSA_PKCS1_SHA256.to_le_bytes());
            digest_entry.extend_from_slice(&length_prefixed(digest));
            let digests = length_prefixed(&digest_entry);
            let certs = length_prefixed(&cert);
            let mut signed_data = Vec::new();
            signed_data.extend_from_slice(&length_prefixed(&digests));
            signed_data.extend_from_slice(&length_prefixed(&certs));
            signed_data.extend_from_slice(&0u32.to_le_bytes()); // additional_attributes
            signed_data.extend_from_slice(&1u32.to_le_bytes()); // invalid non-zero trailing bytes
            let sig = sign_pkcs1_v15(&TEST_KEY1_N, &TEST_KEY1_D, DigestKind::Sha256, &signed_data);
            let mut sig_entry = Vec::new();
            sig_entry.extend_from_slice(&ALG_RSA_PKCS1_SHA256.to_le_bytes());
            sig_entry.extend_from_slice(&length_prefixed(&sig));
            let sigs = length_prefixed(&sig_entry);
            let mut signer = Vec::new();
            signer.extend_from_slice(&length_prefixed(&signed_data));
            signer.extend_from_slice(&length_prefixed(&sigs));
            signer.extend_from_slice(&length_prefixed(&spki));
            vec![(SCHEME_V2, length_prefixed(&length_prefixed(&signer)))]
        });
    let bad_trailing_path = tmp.path().join("v2_bad_trailing.apk");
    fs::write(&bad_trailing_path, &bad_trailing_apk).unwrap();
    let err_trailing = ApkSignerVerifier
        .verify_apk(&bad_trailing_path)
        .unwrap_err();
    assert!(
        err_trailing.to_string().contains("Trailing bytes"),
        "unexpected trailing-bytes error: {err_trailing}"
    );

    // 2. Valid RSA-PSS-SHA256 v2 APK
    let pss_apk =
        assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha256, |digest| {
            let signer = build_v2_signer_bytes(
                digest,
                ALG_RSA_PSS_SHA256,
                ALG_RSA_PSS_SHA256,
                &cert,
                &spki,
                &TEST_KEY1_N,
                &TEST_KEY1_D,
            );
            let signers = length_prefixed(&signer);
            vec![(SCHEME_V2, length_prefixed(&signers))]
        });
    let pss_path = tmp.path().join("v2_pss.apk");
    fs::write(&pss_path, &pss_apk).unwrap();
    assert!(ApkSignerVerifier.verify_apk(&pss_path).is_ok());

    // 3. Forged signature ("FORGED_SIG") -> rejected
    let forged_apk =
        assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha256, |digest| {
            let mut digest_entry = Vec::new();
            digest_entry.extend_from_slice(&ALG_RSA_PKCS1_SHA256.to_le_bytes());
            digest_entry.extend_from_slice(&length_prefixed(digest));
            let digests = length_prefixed(&digest_entry);
            let certs = length_prefixed(&cert);
            let mut signed_data = Vec::new();
            signed_data.extend_from_slice(&length_prefixed(&digests));
            signed_data.extend_from_slice(&length_prefixed(&certs));
            signed_data.extend_from_slice(&0u32.to_le_bytes());
            let mut sig_entry = Vec::new();
            sig_entry.extend_from_slice(&ALG_RSA_PKCS1_SHA256.to_le_bytes());
            sig_entry.extend_from_slice(&length_prefixed(b"FORGED_SIG"));
            let sigs = length_prefixed(&sig_entry);
            let mut bad_signer = Vec::new();
            bad_signer.extend_from_slice(&length_prefixed(&signed_data));
            bad_signer.extend_from_slice(&length_prefixed(&sigs));
            bad_signer.extend_from_slice(&length_prefixed(&spki));
            vec![(SCHEME_V2, length_prefixed(&length_prefixed(&bad_signer)))]
        });
    let forged_path = tmp.path().join("v2_forged.apk");
    fs::write(&forged_path, forged_apk).unwrap();
    assert!(ApkSignerVerifier.verify_apk(&forged_path).is_err());

    // 4. SPKI mismatch (cert signed with key1, signer public_key is key2) -> rejected
    let mismatch_apk =
        assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha256, |digest| {
            let signer = build_v2_signer_bytes(
                digest,
                ALG_RSA_PKCS1_SHA256,
                ALG_RSA_PKCS1_SHA256,
                &cert,
                &spki2,
                &TEST_KEY2_N,
                &TEST_KEY2_D,
            );
            vec![(SCHEME_V2, length_prefixed(&length_prefixed(&signer)))]
        });
    let mismatch_path = tmp.path().join("v2_spki_mismatch.apk");
    fs::write(&mismatch_path, mismatch_apk).unwrap();
    let err_spki = ApkSignerVerifier.verify_apk(&mismatch_path).unwrap_err();
    assert!(err_spki.to_string().contains("SubjectPublicKeyInfo"));

    // 5. Unsupported ECDSA-only (0x0201) -> fails closed
    let ecdsa_apk =
        assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha256, |digest| {
            let signer = build_v2_signer_bytes(
                digest,
                0x0201,
                0x0201,
                &cert,
                &spki,
                &TEST_KEY1_N,
                &TEST_KEY1_D,
            );
            vec![(SCHEME_V2, length_prefixed(&length_prefixed(&signer)))]
        });
    let ecdsa_path = tmp.path().join("v2_ecdsa_unsupported.apk");
    fs::write(&ecdsa_path, ecdsa_apk).unwrap();
    let err_ec = ApkSignerVerifier.verify_apk(&ecdsa_path).unwrap_err();
    assert!(
        err_ec
            .to_string()
            .contains("Unsupported APK signature algorithm")
    );

    // 6. Tamper 1 byte inside ZIP entry data -> digest failure
    let mut tampered_bytes = apk_bytes;
    tampered_bytes[12] ^= 0x01;
    let tampered_path = tmp.path().join("v2_tampered.apk");
    fs::write(&tampered_path, tampered_bytes).unwrap();
    let err = ApkSignerVerifier.verify_apk(&tampered_path).unwrap_err();
    assert!(err.to_string().contains("digest verification failed"));
}

#[test]
fn v3_valid_and_sha512_succeeds() {
    let tmp = TempDir::new().unwrap();
    let (cert, spki) = build_test_cert(&TEST_KEY1_N, &TEST_KEY1_D, 1, b"V3Signer");
    let expected_cert = sha256_hex_bytes(&cert);

    // Include a valid stripping-protection attribute (4-byte ID + 4-byte LE scheme ID 3)
    let attr_item = {
        let mut a = Vec::new();
        a.extend_from_slice(&ATTR_STRIPPING_PROTECTION.to_le_bytes());
        a.extend_from_slice(&3u32.to_le_bytes());
        length_prefixed(&a)
    };

    let apk_bytes =
        assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha256, |digest| {
            let signer = build_v3_signer_bytes(
                digest,
                ALG_RSA_PSS_SHA256,
                ALG_RSA_PSS_SHA256,
                &cert,
                &spki,
                &TEST_KEY1_N,
                &TEST_KEY1_D,
                (28, 0x7FFF_FFFF),
                (28, 0x7FFF_FFFF),
                &attr_item,
            );
            let signers = length_prefixed(&signer);
            vec![(SCHEME_V3, length_prefixed(&signers))]
        });

    let path = tmp.path().join("v3_valid.apk");
    fs::write(&path, apk_bytes).unwrap();
    let verified = ApkSignerVerifier.verify_apk(&path).unwrap();
    assert_eq!(verified.verified_signers_sha256.len(), 1);
    assert_eq!(verified.verified_signers_sha256[0].as_str(), expected_cert);

    // Also verify v3 with SHA-512 content digest (0x0104 = RSA-PKCS1-SHA512)
    let apk_512 =
        assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha512, |digest| {
            let signer = build_v3_signer_bytes(
                digest,
                ALG_RSA_PKCS1_SHA512,
                ALG_RSA_PKCS1_SHA512,
                &cert,
                &spki,
                &TEST_KEY1_N,
                &TEST_KEY1_D,
                (28, 0x7FFF_FFFF),
                (28, 0x7FFF_FFFF),
                &[],
            );
            let signers = length_prefixed(&signer);
            vec![(SCHEME_V3, length_prefixed(&signers))]
        });
    let path_512 = tmp.path().join("v3_sha512.apk");
    fs::write(&path_512, apk_512).unwrap();
    let verified_512 = ApkSignerVerifier.verify_apk(&path_512).unwrap();
    assert_eq!(
        verified_512.verified_signers_sha256[0].as_str(),
        expected_cert
    );
}

#[test]
fn v3_malformed_sdk_range_or_tampered_fails_without_v2_fallback() {
    let tmp = TempDir::new().unwrap();
    let (cert_v3, spki_v3) = build_test_cert(&TEST_KEY1_N, &TEST_KEY1_D, 1, b"V3");
    let (cert_v2, spki_v2) = build_test_cert(&TEST_KEY2_N, &TEST_KEY2_D, 2, b"V2");
    let base = base_unsigned_zip();

    // Case 1: min_sdk > max_sdk in v3 alongside a VALID v2 pair -> must fail closed, no fallback!
    let bad_range_apk = assemble_apk_with_pairs(&base, ChunkDigestKind::Sha256, |digest| {
        let v3_signer = build_v3_signer_bytes(
            digest,
            ALG_RSA_PKCS1_SHA256,
            ALG_RSA_PKCS1_SHA256,
            &cert_v3,
            &spki_v3,
            &TEST_KEY1_N,
            &TEST_KEY1_D,
            (34, 28),
            (34, 28),
            &[],
        );
        let v2_signer = build_v2_signer_bytes(
            digest,
            ALG_RSA_PKCS1_SHA256,
            ALG_RSA_PKCS1_SHA256,
            &cert_v2,
            &spki_v2,
            &TEST_KEY2_N,
            &TEST_KEY2_D,
        );
        vec![
            (SCHEME_V3, length_prefixed(&length_prefixed(&v3_signer))),
            (SCHEME_V2, length_prefixed(&length_prefixed(&v2_signer))),
        ]
    });
    let p1 = tmp.path().join("v3_bad_range_with_v2.apk");
    fs::write(&p1, bad_range_apk).unwrap();
    let err1 = ApkSignerVerifier.verify_apk(&p1).unwrap_err();
    assert!(err1.to_string().contains("invalid SDK version range"));

    // Case 2: signer (min, max) disagrees with signed_data (min, max) alongside VALID v2 -> fails closed
    let mismatch_apk = assemble_apk_with_pairs(&base, ChunkDigestKind::Sha256, |digest| {
        let v3_signer = build_v3_signer_bytes(
            digest,
            ALG_RSA_PKCS1_SHA256,
            ALG_RSA_PKCS1_SHA256,
            &cert_v3,
            &spki_v3,
            &TEST_KEY1_N,
            &TEST_KEY1_D,
            (28, 35),
            (29, 35),
            &[],
        );
        let v2_signer = build_v2_signer_bytes(
            digest,
            ALG_RSA_PKCS1_SHA256,
            ALG_RSA_PKCS1_SHA256,
            &cert_v2,
            &spki_v2,
            &TEST_KEY2_N,
            &TEST_KEY2_D,
        );
        vec![
            (SCHEME_V3, length_prefixed(&length_prefixed(&v3_signer))),
            (SCHEME_V2, length_prefixed(&length_prefixed(&v2_signer))),
        ]
    });
    let p2 = tmp.path().join("v3_mismatch_with_v2.apk");
    fs::write(&p2, mismatch_apk).unwrap();
    let err2 = ApkSignerVerifier.verify_apk(&p2).unwrap_err();
    assert!(err2.to_string().contains("disagrees with signed_data"));

    // Case 3: truncated v3 signer alongside VALID v2 -> fails closed
    let truncated_v3_apk = assemble_apk_with_pairs(&base, ChunkDigestKind::Sha256, |digest| {
        let wrong_layout_signer = build_v2_signer_bytes(
            digest,
            ALG_RSA_PKCS1_SHA256,
            ALG_RSA_PKCS1_SHA256,
            &cert_v3,
            &spki_v3,
            &TEST_KEY1_N,
            &TEST_KEY1_D,
        );
        let v2_signer = build_v2_signer_bytes(
            digest,
            ALG_RSA_PKCS1_SHA256,
            ALG_RSA_PKCS1_SHA256,
            &cert_v2,
            &spki_v2,
            &TEST_KEY2_N,
            &TEST_KEY2_D,
        );
        vec![
            (
                SCHEME_V3,
                length_prefixed(&length_prefixed(&wrong_layout_signer)),
            ),
            (SCHEME_V2, length_prefixed(&length_prefixed(&v2_signer))),
        ]
    });
    let p3 = tmp.path().join("v3_truncated_with_v2.apk");
    fs::write(&p3, truncated_v3_apk).unwrap();
    assert!(ApkSignerVerifier.verify_apk(&p3).is_err());

    // Case 4: corrupted v3 content digest alongside VALID v2 digest -> fails closed
    let tampered_v3_apk = assemble_apk_with_pairs(&base, ChunkDigestKind::Sha256, |digest| {
        let mut bad_digest = digest.to_vec();
        bad_digest[0] ^= 0xFF;
        let v3_signer = build_v3_signer_bytes(
            &bad_digest,
            ALG_RSA_PKCS1_SHA256,
            ALG_RSA_PKCS1_SHA256,
            &cert_v3,
            &spki_v3,
            &TEST_KEY1_N,
            &TEST_KEY1_D,
            (28, 35),
            (28, 35),
            &[],
        );
        let v2_signer = build_v2_signer_bytes(
            digest,
            ALG_RSA_PKCS1_SHA256,
            ALG_RSA_PKCS1_SHA256,
            &cert_v2,
            &spki_v2,
            &TEST_KEY2_N,
            &TEST_KEY2_D,
        );
        vec![
            (SCHEME_V3, length_prefixed(&length_prefixed(&v3_signer))),
            (SCHEME_V2, length_prefixed(&length_prefixed(&v2_signer))),
        ]
    });
    let p4 = tmp.path().join("v3_bad_digest_with_v2.apk");
    fs::write(&p4, tampered_v3_apk).unwrap();
    let err4 = ApkSignerVerifier.verify_apk(&p4).unwrap_err();
    assert!(err4.to_string().contains("digest verification failed"));

    // Case 5: truncated v3 signed_data alongside VALID v2 -> fails closed
    let trunc_sd_apk = assemble_apk_with_pairs(&base, ChunkDigestKind::Sha256, |digest| {
        let mut digest_entry = Vec::new();
        digest_entry.extend_from_slice(&ALG_RSA_PKCS1_SHA256.to_le_bytes());
        digest_entry.extend_from_slice(&length_prefixed(digest));
        let digests = length_prefixed(&digest_entry);
        let certs = length_prefixed(&cert_v3);
        let mut trunc_sd = Vec::new();
        trunc_sd.extend_from_slice(&length_prefixed(&digests));
        trunc_sd.extend_from_slice(&length_prefixed(&certs));

        let mut sig_entry = Vec::new();
        sig_entry.extend_from_slice(&ALG_RSA_PKCS1_SHA256.to_le_bytes());
        sig_entry.extend_from_slice(&length_prefixed(&sign_pkcs1_v15(
            &TEST_KEY1_N,
            &TEST_KEY1_D,
            DigestKind::Sha256,
            &trunc_sd,
        )));
        let sigs = length_prefixed(&sig_entry);

        let mut v3_signer = Vec::new();
        v3_signer.extend_from_slice(&length_prefixed(&trunc_sd));
        v3_signer.extend_from_slice(&28u32.to_le_bytes());
        v3_signer.extend_from_slice(&35u32.to_le_bytes());
        v3_signer.extend_from_slice(&length_prefixed(&sigs));
        v3_signer.extend_from_slice(&length_prefixed(&spki_v3));

        let v2_signer = build_v2_signer_bytes(
            digest,
            ALG_RSA_PKCS1_SHA256,
            ALG_RSA_PKCS1_SHA256,
            &cert_v2,
            &spki_v2,
            &TEST_KEY2_N,
            &TEST_KEY2_D,
        );
        vec![
            (SCHEME_V3, length_prefixed(&length_prefixed(&v3_signer))),
            (SCHEME_V2, length_prefixed(&length_prefixed(&v2_signer))),
        ]
    });
    let p5 = tmp.path().join("v3_trunc_sd_with_v2.apk");
    fs::write(&p5, trunc_sd_apk).unwrap();
    assert!(ApkSignerVerifier.verify_apk(&p5).is_err());
}

#[test]
fn dual_signed_v3_and_v2_prefers_v3() {
    let tmp = TempDir::new().unwrap();
    let (cert_v3, spki_v3) = build_test_cert(&TEST_KEY1_N, &TEST_KEY1_D, 1, b"V3");
    let (cert_v2, spki_v2) = build_test_cert(&TEST_KEY2_N, &TEST_KEY2_D, 2, b"V2");
    let expected_v3 = sha256_hex_bytes(&cert_v3);

    let dual_apk =
        assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha256, |digest| {
            let v3_signer = build_v3_signer_bytes(
                digest,
                ALG_RSA_PKCS1_SHA256,
                ALG_RSA_PKCS1_SHA256,
                &cert_v3,
                &spki_v3,
                &TEST_KEY1_N,
                &TEST_KEY1_D,
                (28, 0x7FFF_FFFF),
                (28, 0x7FFF_FFFF),
                &[],
            );
            let v2_signer = build_v2_signer_bytes(
                digest,
                ALG_RSA_PKCS1_SHA256,
                ALG_RSA_PKCS1_SHA256,
                &cert_v2,
                &spki_v2,
                &TEST_KEY2_N,
                &TEST_KEY2_D,
            );
            vec![
                (SCHEME_V2, length_prefixed(&length_prefixed(&v2_signer))),
                (SCHEME_V3, length_prefixed(&length_prefixed(&v3_signer))),
            ]
        });

    let path = tmp.path().join("dual_v3_v2.apk");
    fs::write(&path, dual_apk).unwrap();
    let verified = ApkSignerVerifier.verify_apk(&path).unwrap();
    assert_eq!(verified.verified_signers_sha256.len(), 1);
    assert_eq!(verified.verified_signers_sha256[0].as_str(), expected_v3);
}

#[test]
fn v1_jar_signed_valid_ber_and_rejections() {
    let tmp = TempDir::new().unwrap();
    let (cert, _) = build_test_cert(&TEST_KEY1_N, &TEST_KEY1_D, 1, b"V1Signer");
    let expected_cert = sha256_hex_bytes(&cert);
    let android_manifest = b"<manifest package=\"org.v1\"/>";
    let manifest_digest = base64_encode(&Sha256Hasher::digest(android_manifest));
    let manifest_mf = format!(
        "Manifest-Version: 1.0\r\n\r\nName: AndroidManifest.xml\r\nSHA-256-Digest: {manifest_digest}\r\n\r\n"
    );
    let mf_digest = base64_encode(&Sha256Hasher::digest(manifest_mf.as_bytes()));
    let cert_sf = format!("Signature-Version: 1.0\r\nSHA-256-Digest-Manifest: {mf_digest}\r\n\r\n");

    // 1. Valid DER PKCS#7 SignedData with signedAttrs (SHA-256)
    let pkcs7_der = build_pkcs7_signed_data_with_signer(
        Some(&cert),
        Some(cert_sf.as_bytes()),
        &TEST_KEY1_N,
        &TEST_KEY1_D,
        true,
        false,
        false,
    );
    let v1_valid = build_stored_zip(&[
        ("AndroidManifest.xml", android_manifest),
        ("META-INF/MANIFEST.MF", manifest_mf.as_bytes()),
        ("META-INF/CERT.SF", cert_sf.as_bytes()),
        ("META-INF/CERT.RSA", &pkcs7_der),
    ]);
    let p_valid = tmp.path().join("v1_valid.apk");
    fs::write(&p_valid, v1_valid).unwrap();
    let verified = ApkSignerVerifier.verify_apk(&p_valid).unwrap();
    assert_eq!(verified.verified_signers_sha256[0].as_str(), expected_cert);

    // 2. Valid BER indefinite-length PKCS#7 SignedData with SHA-1 direct signature
    let manifest_sha1 = base64_encode(&sha1_digest(android_manifest));
    let mf_sha1_text = format!(
        "Manifest-Version: 1.0\r\n\r\nName: AndroidManifest.xml\r\nSHA1-Digest: {manifest_sha1}\r\n\r\n"
    );
    let mf_sha1_digest = base64_encode(&sha1_digest(mf_sha1_text.as_bytes()));
    let sf_sha1 =
        format!("Signature-Version: 1.0\r\nSHA1-Digest-Manifest: {mf_sha1_digest}\r\n\r\n");
    let pkcs7_ber = build_pkcs7_signed_data_with_signer(
        Some(&cert),
        Some(sf_sha1.as_bytes()),
        &TEST_KEY1_N,
        &TEST_KEY1_D,
        false,
        true,
        true,
    );
    let v1_ber = build_stored_zip(&[
        ("AndroidManifest.xml", android_manifest),
        ("META-INF/MANIFEST.MF", mf_sha1_text.as_bytes()),
        ("META-INF/CERT.SF", sf_sha1.as_bytes()),
        ("META-INF/CERT.RSA", &pkcs7_ber),
    ]);
    let p_ber = tmp.path().join("v1_ber.apk");
    fs::write(&p_ber, v1_ber).unwrap();
    let verified_ber = ApkSignerVerifier.verify_apk(&p_ber).unwrap();
    assert_eq!(
        verified_ber.verified_signers_sha256[0].as_str(),
        expected_cert
    );

    // 3. Empty signerInfos SET -> rejected
    let pkcs7_empty_si = build_pkcs7_signed_data_with_signer(
        Some(&cert),
        None,
        &TEST_KEY1_N,
        &TEST_KEY1_D,
        true,
        false,
        false,
    );
    let v1_empty_si = build_stored_zip(&[
        ("AndroidManifest.xml", android_manifest),
        ("META-INF/MANIFEST.MF", manifest_mf.as_bytes()),
        ("META-INF/CERT.SF", cert_sf.as_bytes()),
        ("META-INF/CERT.RSA", &pkcs7_empty_si),
    ]);
    let p_empty_si = tmp.path().join("v1_empty_si.apk");
    fs::write(&p_empty_si, v1_empty_si).unwrap();
    let err_empty_si = ApkSignerVerifier.verify_apk(&p_empty_si).unwrap_err();
    assert!(err_empty_si.to_string().contains("has no SignerInfo"));

    // 4. Forged ZIP entry not matching MANIFEST.MF -> rejected
    let v1_tampered = build_stored_zip(&[
        ("AndroidManifest.xml", b"<manifest package=\"org.evil\"/>"),
        ("META-INF/MANIFEST.MF", manifest_mf.as_bytes()),
        ("META-INF/CERT.SF", cert_sf.as_bytes()),
        ("META-INF/CERT.RSA", &pkcs7_der),
    ]);
    let p_tampered = tmp.path().join("v1_tampered.apk");
    fs::write(&p_tampered, v1_tampered).unwrap();
    assert!(ApkSignerVerifier.verify_apk(&p_tampered).is_err());

    // 5. Missing .SF -> rejected
    let v1_no_sf = build_stored_zip(&[
        ("AndroidManifest.xml", android_manifest),
        ("META-INF/MANIFEST.MF", manifest_mf.as_bytes()),
        ("META-INF/CERT.RSA", &pkcs7_der),
    ]);
    let p_no_sf = tmp.path().join("v1_no_sf.apk");
    fs::write(&p_no_sf, v1_no_sf).unwrap();
    let err_no_sf = ApkSignerVerifier.verify_apk(&p_no_sf).unwrap_err();
    assert!(err_no_sf.to_string().contains("not signed"));

    // 6. Missing certificate in PKCS#7 -> rejected
    let pkcs7_no_cert = build_pkcs7_signed_data_with_signer(
        None,
        None,
        &TEST_KEY1_N,
        &TEST_KEY1_D,
        true,
        false,
        false,
    );
    let v1_no_cert = build_stored_zip(&[
        ("AndroidManifest.xml", android_manifest),
        ("META-INF/MANIFEST.MF", manifest_mf.as_bytes()),
        ("META-INF/CERT.SF", cert_sf.as_bytes()),
        ("META-INF/CERT.RSA", &pkcs7_no_cert),
    ]);
    let p_no_cert = tmp.path().join("v1_no_cert.apk");
    fs::write(&p_no_cert, v1_no_cert).unwrap();
    let err_no_cert = ApkSignerVerifier.verify_apk(&p_no_cert).unwrap_err();
    assert!(err_no_cert.to_string().contains("has no certificate"));
}

fn strip_signing_block_and_add_sig_evil(orig: &[u8]) -> Vec<u8> {
    let eocd_pos = orig.windows(4).rposition(|w| w == b"PK\x05\x06").unwrap();
    let cd_offset =
        u32::from_le_bytes(orig[eocd_pos + 16..eocd_pos + 20].try_into().unwrap()) as usize;
    let cd_size =
        u32::from_le_bytes(orig[eocd_pos + 12..eocd_pos + 16].try_into().unwrap()) as usize;
    let total_entries = u16::from_le_bytes(orig[eocd_pos + 10..eocd_pos + 12].try_into().unwrap());
    let disk_entries = u16::from_le_bytes(orig[eocd_pos + 8..eocd_pos + 10].try_into().unwrap());

    assert_eq!(&orig[cd_offset - 16..cd_offset], BLOCK_MAGIC);
    let block_size =
        u64::from_le_bytes(orig[cd_offset - 24..cd_offset - 16].try_into().unwrap()) as usize;
    let block_start = cd_offset - block_size - 8;

    let evil_name = b"META-INF/SIG-EVIL";
    let evil_data = b"unauthenticated-payload";
    let evil_crc = crc32(evil_data);
    let evil_len = evil_data.len() as u32;
    let evil_offset = block_start as u32;

    let mut evil_local = Vec::new();
    evil_local.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
    evil_local.extend_from_slice(&20u16.to_le_bytes());
    evil_local.extend_from_slice(&0u16.to_le_bytes());
    evil_local.extend_from_slice(&0u16.to_le_bytes());
    evil_local.extend_from_slice(&0u16.to_le_bytes());
    evil_local.extend_from_slice(&0u16.to_le_bytes());
    evil_local.extend_from_slice(&evil_crc.to_le_bytes());
    evil_local.extend_from_slice(&evil_len.to_le_bytes());
    evil_local.extend_from_slice(&evil_len.to_le_bytes());
    evil_local.extend_from_slice(&(evil_name.len() as u16).to_le_bytes());
    evil_local.extend_from_slice(&0u16.to_le_bytes());
    evil_local.extend_from_slice(evil_name);
    evil_local.extend_from_slice(evil_data);

    let mut evil_cd = Vec::new();
    evil_cd.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
    evil_cd.extend_from_slice(&20u16.to_le_bytes());
    evil_cd.extend_from_slice(&20u16.to_le_bytes());
    evil_cd.extend_from_slice(&0u16.to_le_bytes());
    evil_cd.extend_from_slice(&0u16.to_le_bytes());
    evil_cd.extend_from_slice(&0u16.to_le_bytes());
    evil_cd.extend_from_slice(&0u16.to_le_bytes());
    evil_cd.extend_from_slice(&evil_crc.to_le_bytes());
    evil_cd.extend_from_slice(&evil_len.to_le_bytes());
    evil_cd.extend_from_slice(&evil_len.to_le_bytes());
    evil_cd.extend_from_slice(&(evil_name.len() as u16).to_le_bytes());
    evil_cd.extend_from_slice(&0u16.to_le_bytes());
    evil_cd.extend_from_slice(&0u16.to_le_bytes());
    evil_cd.extend_from_slice(&0u16.to_le_bytes());
    evil_cd.extend_from_slice(&0u16.to_le_bytes());
    evil_cd.extend_from_slice(&0u32.to_le_bytes());
    evil_cd.extend_from_slice(&evil_offset.to_le_bytes());
    evil_cd.extend_from_slice(evil_name);

    let new_cd_offset = (block_start + evil_local.len()) as u32;
    let new_cd_size = (cd_size + evil_cd.len()) as u32;
    let mut new_eocd = orig[eocd_pos..].to_vec();
    new_eocd[8..10].copy_from_slice(&(disk_entries + 1).to_le_bytes());
    new_eocd[10..12].copy_from_slice(&(total_entries + 1).to_le_bytes());
    new_eocd[12..16].copy_from_slice(&new_cd_size.to_le_bytes());
    new_eocd[16..20].copy_from_slice(&new_cd_offset.to_le_bytes());

    let mut out = Vec::with_capacity(orig.len());
    out.extend_from_slice(&orig[..block_start]);
    out.extend_from_slice(&evil_local);
    out.extend_from_slice(&orig[cd_offset..eocd_pos]);
    out.extend_from_slice(&evil_cd);
    out.extend_from_slice(&new_eocd);
    out
}

#[test]
fn v1_rejects_x_android_apk_signed_v2_v3_downgrade() {
    let tmp = TempDir::new().unwrap();
    let (cert, spki) = build_test_cert(&TEST_KEY1_N, &TEST_KEY1_D, 1, b"DowngradeTest");
    let expected_cert = sha256_hex_bytes(&cert);
    let android_manifest = b"<manifest package=\"org.downgrade\"/>";
    let manifest_digest = base64_encode(&Sha256Hasher::digest(android_manifest));
    let manifest_mf = format!(
        "Manifest-Version: 1.0\r\n\r\nName: AndroidManifest.xml\r\nSHA-256-Digest: {manifest_digest}\r\n\r\n"
    );
    let mf_digest = base64_encode(&Sha256Hasher::digest(manifest_mf.as_bytes()));

    for (label, hdr_line, should_accept) in [
        ("v2", "X-Android-APK-Signed: 2", false),
        ("v3", "X-Android-APK-Signed: 3", false),
        ("v2_v3_mixed_case", "x-android-apk-signed: 2, 3", false),
        ("v4_only", "X-Android-APK-Signed: 4", true),
    ] {
        let sf = format!(
            "Signature-Version: 1.0\r\n{hdr_line}\r\nSHA-256-Digest-Manifest: {mf_digest}\r\n\r\n"
        );
        let pkcs7 = build_pkcs7_signed_data_with_signer(
            Some(&cert),
            Some(sf.as_bytes()),
            &TEST_KEY1_N,
            &TEST_KEY1_D,
            true,
            false,
            false,
        );
        let apk = build_stored_zip(&[
            ("AndroidManifest.xml", android_manifest),
            ("META-INF/MANIFEST.MF", manifest_mf.as_bytes()),
            ("META-INF/CERT.SF", sf.as_bytes()),
            ("META-INF/CERT.RSA", &pkcs7),
        ]);
        let p = tmp.path().join(format!("v1_{label}.apk"));
        fs::write(&p, apk).unwrap();
        let res = ApkSignerVerifier.verify_apk(&p);
        if should_accept {
            assert_eq!(
                res.unwrap().verified_signers_sha256[0].as_str(),
                expected_cert
            );
        } else {
            let err = res.unwrap_err();
            assert!(
                err.to_string().contains("X-Android-APK-Signed"),
                "expected rollback error for {label}, got: {err}"
            );
        }
    }

    // Synthetic dual-signed (v1 + v2 with X-Android-APK-Signed: 2): valid verifies cleanly,
    // stripping v2 block + appending META-INF/SIG-EVIL fails closed.
    let sf_v2 = format!(
        "Signature-Version: 1.0\r\nX-Android-APK-Signed: 2\r\nSHA-256-Digest-Manifest: {mf_digest}\r\n\r\n"
    );
    let pkcs7_v2 = build_pkcs7_signed_data_with_signer(
        Some(&cert),
        Some(sf_v2.as_bytes()),
        &TEST_KEY1_N,
        &TEST_KEY1_D,
        true,
        false,
        false,
    );
    let v1_base = build_stored_zip(&[
        ("AndroidManifest.xml", android_manifest),
        ("META-INF/MANIFEST.MF", manifest_mf.as_bytes()),
        ("META-INF/CERT.SF", sf_v2.as_bytes()),
        ("META-INF/CERT.RSA", &pkcs7_v2),
    ]);
    let dual_v2 = assemble_apk_with_pairs(&v1_base, ChunkDigestKind::Sha256, |digest| {
        let signer = build_v2_signer_bytes(
            digest,
            ALG_RSA_PKCS1_SHA256,
            ALG_RSA_PKCS1_SHA256,
            &cert,
            &spki,
            &TEST_KEY1_N,
            &TEST_KEY1_D,
        );
        vec![(SCHEME_V2, length_prefixed(&length_prefixed(&signer)))]
    });
    let p_dual = tmp.path().join("dual_v2.apk");
    fs::write(&p_dual, &dual_v2).unwrap();
    assert_eq!(
        ApkSignerVerifier
            .verify_apk(&p_dual)
            .unwrap()
            .verified_signers_sha256[0]
            .as_str(),
        expected_cert
    );

    let downgraded = strip_signing_block_and_add_sig_evil(&dual_v2);
    let p_down = tmp.path().join("dual_v2_stripped_sig_evil.apk");
    fs::write(&p_down, downgraded).unwrap();
    let err_down = ApkSignerVerifier.verify_apk(&p_down).unwrap_err();
    assert!(err_down.to_string().contains("X-Android-APK-Signed"));

    // Real Delta Chat APK check when fixture is present on host.
    let dc_path =
        Path::new("/home/spectre/shiraz/tmp-shiraz-check/deltachat-gplay-release-2.62.0.apk");
    if dc_path.is_file() {
        let dc_verified = ApkSignerVerifier.verify_apk(dc_path).unwrap();
        assert_eq!(dc_verified.verified_signers_sha256.len(), 1);
        let dc_bytes = fs::read(dc_path).unwrap();
        let dc_downgraded = strip_signing_block_and_add_sig_evil(&dc_bytes);
        let p_dc_down = tmp.path().join("dc_stripped_sig_evil.apk");
        fs::write(&p_dc_down, dc_downgraded).unwrap();
        let dc_err = ApkSignerVerifier.verify_apk(&p_dc_down).unwrap_err();
        assert!(
            dc_err.to_string().contains("X-Android-APK-Signed"),
            "expected X-Android-APK-Signed rejection for stripped Delta Chat, got: {dc_err}"
        );
    }
}

#[test]
fn rsa_spki_rejects_oversized_public_exponent() {
    // 64-bit odd exponent passes parse_rsa_spki; 65-bit odd exponent is rejected.
    let e_64 = [0xFFu8; 8];
    let spki_64 = build_rsa_spki_der(&TEST_KEY1_N, &e_64);
    assert!(parse_rsa_spki(&spki_64).is_ok());

    let mut e_65 = vec![0x01u8];
    e_65.extend_from_slice(&[0x00u8; 7]);
    e_65.push(0x01u8); // (1 << 64) + 1 = 65 bits
    let spki_65 = build_rsa_spki_der(&TEST_KEY1_N, &e_65);
    let err_65 = parse_rsa_spki(&spki_65).unwrap_err();
    assert!(
        err_65.to_string().contains("64-bit limit"),
        "unexpected error for 65-bit e: {err_65}"
    );

    // Crafted v2 APK with 64 KiB odd exponent e = 0x01 || 0xff * 65535 must fail in milliseconds.
    let tmp = TempDir::new().unwrap();
    let (cert, _) = build_test_cert(&TEST_KEY1_N, &TEST_KEY1_D, 1, b"DosTest");
    let mut huge_e = vec![0x01u8];
    huge_e.resize(65_536, 0xFF);
    let huge_spki = build_rsa_spki_der(&TEST_KEY1_N, &huge_e);

    let dos_apk =
        assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha256, |digest| {
            let signer = build_v2_signer_bytes(
                digest,
                ALG_RSA_PKCS1_SHA256,
                ALG_RSA_PKCS1_SHA256,
                &cert,
                &huge_spki,
                &TEST_KEY1_N,
                &TEST_KEY1_D,
            );
            vec![(SCHEME_V2, length_prefixed(&length_prefixed(&signer)))]
        });
    let p_dos = tmp.path().join("v2_huge_e.apk");
    fs::write(&p_dos, dos_apk).unwrap();

    let t0 = std::time::Instant::now();
    let err_dos = ApkSignerVerifier.verify_apk(&p_dos).unwrap_err();
    let dt = t0.elapsed();
    assert!(
        dt < std::time::Duration::from_secs(1),
        "64 KiB exponent check took too long: {dt:?}"
    );
    assert!(
        err_dos.to_string().contains("64-bit limit"),
        "unexpected error for 64 KiB e: {err_dos}"
    );
}

fn ec_scalar_mul_affine(curve: EcCurve, scalar: &BigUint) -> (BigUint, BigUint) {
    let params = curve.params();
    let pt = ec_shamir_mul(&params, scalar, &BigUint::zero(), &params.gx, &params.gy);
    let EcJacPoint::Point { x, y, z } = pt else {
        panic!("point at infinity");
    };
    let z_inv = z.mod_inv_prime(&params.p).unwrap();
    let z2_inv = z_inv.mul_mod(&z_inv, &params.p);
    let z3_inv = z2_inv.mul_mod(&z_inv, &params.p);
    (x.mul_mod(&z2_inv, &params.p), y.mul_mod(&z3_inv, &params.p))
}

fn build_ec_spki_der(curve: EcCurve, priv_d: &BigUint) -> Vec<u8> {
    let (qx, qy) = ec_scalar_mul_affine(curve, priv_d);
    let coord_len = curve.coord_len();
    let mut pt_bytes = Vec::with_capacity(1 + 2 * coord_len);
    pt_bytes.push(0x04);
    pt_bytes.extend_from_slice(&qx.to_be_bytes_padded(coord_len).unwrap());
    pt_bytes.extend_from_slice(&qy.to_be_bytes_padded(coord_len).unwrap());

    let curve_oid_bytes: &[u8] = match curve {
        EcCurve::P256 => &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07],
        EcCurve::P384 => &[0x2B, 0x81, 0x04, 0x00, 0x22],
    };
    let mut alg_body = Vec::new();
    alg_body.extend_from_slice(&der_tlv(0x06, &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01]));
    alg_body.extend_from_slice(&der_tlv(0x06, curve_oid_bytes));

    let mut bit_str = vec![0x00];
    bit_str.extend_from_slice(&pt_bytes);

    let mut spki_body = Vec::new();
    spki_body.extend_from_slice(&der_tlv(0x30, &alg_body));
    spki_body.extend_from_slice(&der_tlv(0x03, &bit_str));
    der_tlv(0x30, &spki_body)
}

fn sign_ecdsa_der(
    curve: EcCurve,
    priv_d: &BigUint,
    nonce_k: &BigUint,
    kind: DigestKind,
    msg: &[u8],
) -> Vec<u8> {
    let params = curve.params();
    let (rx, _) = ec_scalar_mul_affine(curve, nonce_k);
    let r = rx.rem(&params.n);
    assert!(!r.is_zero());

    let digest = hash_for_digest_kind(kind, msg);
    let n_bits = params.n.bit_len();
    let d_bits = digest.len() * 8;
    let mut z = BigUint::from_be_bytes(&digest);
    if d_bits > n_bits {
        z = z.shr_bits(d_bits - n_bits);
    }
    let z = z.rem(&params.n);

    let k_inv = nonce_k.mod_inv_prime(&params.n).unwrap();
    let s = k_inv.mul_mod(
        &z.add_mod(&r.mul_mod(priv_d, &params.n), &params.n),
        &params.n,
    );
    assert!(!s.is_zero());

    let r_be = r.to_be_bytes_padded(curve.coord_len()).unwrap();
    let s_be = s.to_be_bytes_padded(curve.coord_len()).unwrap();
    let r_trim = match r_be.iter().position(|&b| b != 0) {
        Some(pos) => &r_be[pos..],
        None => &[0u8],
    };
    let s_trim = match s_be.iter().position(|&b| b != 0) {
        Some(pos) => &s_be[pos..],
        None => &[0u8],
    };
    let mut body = Vec::new();
    body.extend_from_slice(&der_positive_int(r_trim));
    body.extend_from_slice(&der_positive_int(s_trim));
    der_tlv(0x30, &body)
}

fn build_x509_cert_with_spki(spki: &[u8], serial: u8, cn: &[u8]) -> Vec<u8> {
    let version = der_tlv(0xA0, &der_tlv(0x02, &[0x02]));
    let serial_der = der_tlv(0x02, &[serial]);
    let sig_alg = {
        let mut b = Vec::new();
        b.extend_from_slice(&der_tlv(
            0x06,
            &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02],
        ));
        der_tlv(0x30, &b)
    };
    let cn_attr = {
        let mut atv = Vec::new();
        atv.extend_from_slice(&der_tlv(0x06, &[0x55, 0x04, 0x03]));
        atv.extend_from_slice(&der_tlv(0x0C, cn));
        der_tlv(0x30, &der_tlv(0x31, &der_tlv(0x30, &atv)))
    };
    let validity = {
        let mut v = Vec::new();
        v.extend_from_slice(&der_tlv(0x17, b"250101000000Z"));
        v.extend_from_slice(&der_tlv(0x17, b"350101000000Z"));
        der_tlv(0x30, &v)
    };
    let mut tbs_body = Vec::new();
    tbs_body.extend_from_slice(&version);
    tbs_body.extend_from_slice(&serial_der);
    tbs_body.extend_from_slice(&sig_alg);
    tbs_body.extend_from_slice(&cn_attr);
    tbs_body.extend_from_slice(&validity);
    tbs_body.extend_from_slice(&cn_attr);
    tbs_body.extend_from_slice(spki);
    let tbs = der_tlv(0x30, &tbs_body);

    let mut cert_body = Vec::new();
    cert_body.extend_from_slice(&tbs);
    cert_body.extend_from_slice(&sig_alg);
    cert_body.extend_from_slice(&der_tlv(
        0x03,
        &[0x00, 0x30, 0x06, 0x02, 0x01, 0x01, 0x02, 0x01, 0x01],
    ));
    der_tlv(0x30, &cert_body)
}

fn ed25519_encode_point(pt: &EdPoint, curve: &Ed25519Curve) -> [u8; 32] {
    let z_inv = pt.z.mod_inv_prime(&curve.p).unwrap();
    let x = pt.x.mul_mod(&z_inv, &curve.p);
    let y = pt.y.mul_mod(&z_inv, &curve.p);
    let y_be = y.to_be_bytes_padded(32).unwrap();
    let mut out = [0u8; 32];
    for (i, &b) in y_be.iter().rev().enumerate() {
        out[i] = b;
    }
    if x.is_odd() {
        out[31] |= 0x80;
    }
    out
}

fn ed25519_le_bytes(val: &BigUint) -> [u8; 32] {
    let be = val.to_be_bytes_padded(32).unwrap();
    let mut out = [0u8; 32];
    for (i, &b) in be.iter().rev().enumerate() {
        out[i] = b;
    }
    out
}

fn ed25519_derive_and_sign(seed: &[u8; 32], msg: &[u8]) -> ([u8; 32], [u8; 64]) {
    let curve = ed25519_curve();
    let h = Sha512Hasher::digest(seed);
    let mut a_bytes = [0u8; 32];
    a_bytes.copy_from_slice(&h[..32]);
    a_bytes[0] &= 248;
    a_bytes[31] &= 127;
    a_bytes[31] |= 64;
    let a = BigUint::from_le_bytes(&a_bytes);
    let b_pt = EdPoint {
        x: curve.bx.clone(),
        y: curve.by.clone(),
        z: BigUint::one(),
        t: curve.bx.mul_mod(&curve.by, &curve.p),
    };
    let pk_pt = ed_scalar_mul(&b_pt, &a, &curve);
    let pk = ed25519_encode_point(&pk_pt, &curve);

    let mut rh = Sha512Hasher::new();
    rh.update(&h[32..64]);
    rh.update(msg);
    let r = BigUint::from_le_bytes(&rh.finalize()).rem(&curve.l);
    let r_pt = ed_scalar_mul(&b_pt, &r, &curve);
    let r_enc = ed25519_encode_point(&r_pt, &curve);

    let mut kh = Sha512Hasher::new();
    kh.update(r_enc);
    kh.update(pk);
    kh.update(msg);
    let k = BigUint::from_le_bytes(&kh.finalize()).rem(&curve.l);
    let s = r.add_mod(&k.mul_mod(&a, &curve.l), &curve.l);
    let s_enc = ed25519_le_bytes(&s);

    let mut sig = [0u8; 64];
    sig[..32].copy_from_slice(&r_enc);
    sig[32..64].copy_from_slice(&s_enc);
    (pk, sig)
}

fn build_ed25519_spki_der(pk: &[u8; 32]) -> Vec<u8> {
    let alg = der_tlv(0x30, &der_tlv(0x06, &[0x2B, 0x65, 0x70]));
    let mut bit_str = vec![0x00];
    bit_str.extend_from_slice(pk);
    let mut body = Vec::new();
    body.extend_from_slice(&alg);
    body.extend_from_slice(&der_tlv(0x03, &bit_str));
    der_tlv(0x30, &body)
}

#[allow(clippy::too_many_arguments)]
fn build_cms_signed_data_custom(
    cert_der: &[u8],
    sf_bytes: &[u8],
    digest_oid_bytes: &[u8],
    digest_kind: DigestKind,
    sig_alg_oid_bytes: &[u8],
    use_signed_attrs: bool,
    indefinite: bool,
    sign_fn: impl FnOnce(&[u8]) -> Vec<u8>,
) -> Vec<u8> {
    let oid_signed_data = [0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x02];
    let version = der_tlv(0x02, &[0x01]);
    let digest_alg = der_tlv(0x30, &der_tlv(0x06, digest_oid_bytes));
    let digest_algs = der_tlv(0x31, &digest_alg);
    let encap_content = der_tlv(
        0x30,
        &der_tlv(
            0x06,
            &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x01],
        ),
    );

    let info = extract_cert_info(cert_der).unwrap();
    let mut sid_body = Vec::new();
    sid_body.extend_from_slice(info.issuer_raw);
    sid_body.extend_from_slice(info.serial_raw);
    let sid = der_tlv(0x30, &sid_body);

    let sig_alg = der_tlv(0x30, &der_tlv(0x06, sig_alg_oid_bytes));
    let mut si_body = Vec::new();
    si_body.extend_from_slice(&der_tlv(0x02, &[0x01]));
    si_body.extend_from_slice(&sid);
    si_body.extend_from_slice(&digest_alg);

    let sig_bytes = if use_signed_attrs {
        let sf_hash = hash_for_digest_kind(digest_kind, sf_bytes);
        let ct_attr = {
            let oid = der_tlv(
                0x06,
                &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x03],
            );
            let val = der_tlv(
                0x31,
                &der_tlv(
                    0x06,
                    &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x01],
                ),
            );
            let mut a = Vec::new();
            a.extend_from_slice(&oid);
            a.extend_from_slice(&val);
            der_tlv(0x30, &a)
        };
        let md_attr = {
            let oid = der_tlv(
                0x06,
                &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x04],
            );
            let val = der_tlv(0x31, &der_tlv(0x04, &sf_hash));
            let mut a = Vec::new();
            a.extend_from_slice(&oid);
            a.extend_from_slice(&val);
            der_tlv(0x30, &a)
        };
        let mut attrs_inner = Vec::new();
        attrs_inner.extend_from_slice(&ct_attr);
        attrs_inner.extend_from_slice(&md_attr);
        si_body.extend_from_slice(&der_tlv(0xA0, &attrs_inner));
        let set_bytes = der_tlv(0x31, &attrs_inner);
        sign_fn(&set_bytes)
    } else {
        sign_fn(sf_bytes)
    };

    si_body.extend_from_slice(&sig_alg);
    si_body.extend_from_slice(&der_tlv(0x04, &sig_bytes));
    let signer_infos = der_tlv(0x31, &der_tlv(0x30, &si_body));

    let mut sd_fields = Vec::new();
    sd_fields.extend_from_slice(&version);
    sd_fields.extend_from_slice(&digest_algs);
    sd_fields.extend_from_slice(&encap_content);
    sd_fields.extend_from_slice(&der_tlv(0xA0, cert_der));
    sd_fields.extend_from_slice(&signer_infos);

    let signed_data = der_tlv(0x30, &sd_fields);
    let oid_tlv = der_tlv(0x06, &oid_signed_data);
    if indefinite {
        let a0 = ber_indefinite_tlv(0xA0, &signed_data);
        let mut outer = Vec::new();
        outer.extend_from_slice(&oid_tlv);
        outer.extend_from_slice(&a0);
        ber_indefinite_tlv(0x30, &outer)
    } else {
        let a0 = der_tlv(0xA0, &signed_data);
        let mut outer = Vec::new();
        outer.extend_from_slice(&oid_tlv);
        outer.extend_from_slice(&a0);
        der_tlv(0x30, &outer)
    }
}

fn decode_hex_vec(hex: &str) -> Vec<u8> {
    assert_eq!(hex.len() % 2, 0);
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn ec_curves_and_ed25519_rfc8032_vectors() {
    for curve in [EcCurve::P256, EcCurve::P384] {
        let params = curve.params();
        assert!(ec_is_on_curve(&params, &params.gx, &params.gy));
        let order_g = ec_shamir_mul(&params, &params.n, &BigUint::zero(), &params.gx, &params.gy);
        assert!(matches!(order_g, EcJacPoint::Infinity));
    }

    // RFC 8032 §7.1 TEST 1, TEST 2, TEST 3
    let vectors: &[(&str, &[u8], &str)] = &[
        (
            "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a",
            b"",
            "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b",
        ),
        (
            "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c",
            b"\x72",
            "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00",
        ),
        (
            "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025",
            b"\xaf\x82",
            "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a",
        ),
    ];
    for (pk_hex, msg, sig_hex) in vectors {
        let pk: [u8; 32] = decode_hex_vec(pk_hex).try_into().unwrap();
        let sig = decode_hex_vec(sig_hex);
        verify_ed25519(&pk, msg, &sig).expect("RFC 8032 vector should verify");

        // Wrong message fails
        assert!(verify_ed25519(&pk, b"wrong", &sig).is_err());

        // Flipped signature bit fails
        let mut bad_sig = sig.clone();
        bad_sig[63] ^= 0x01;
        assert!(verify_ed25519(&pk, msg, &bad_sig).is_err());

        // Non-canonical S == L fails
        let curve = ed25519_curve();
        let mut s_eq_l = sig.clone();
        s_eq_l[32..64].copy_from_slice(&ed25519_le_bytes(&curve.l));
        assert!(verify_ed25519(&pk, msg, &s_eq_l).is_err());
    }

    // Non-canonical public key y == p fails
    let curve = ed25519_curve();
    let bad_y = ed25519_le_bytes(&curve.p);
    assert!(ed_decode_point(&curve, &bad_y).is_err());
    // Negative zero point (x == 0, sign == 1 -> y = 1, bit 255 = 1) fails
    let mut neg_zero = [0u8; 32];
    neg_zero[0] = 1;
    neg_zero[31] = 0x80;
    assert!(ed_decode_point(&curve, &neg_zero).is_err());
}

#[test]
fn ecdsa_p256_p384_and_v31_verification_and_security_rejections() {
    let tmp = TempDir::new().unwrap();
    let d_p256 = BigUint::from_be_bytes(&[0x19u8; 32]);
    let k_p256 = BigUint::from_be_bytes(&[0x23u8; 32]);
    let spki_p256 = build_ec_spki_der(EcCurve::P256, &d_p256);
    let cert_p256 = build_x509_cert_with_spki(&spki_p256, 1, b"EC-P256");
    let fp_p256 = sha256_hex_bytes(&cert_p256);

    let d_p384 = BigUint::from_be_bytes(&[0x31u8; 48]);
    let k_p384 = BigUint::from_be_bytes(&[0x47u8; 48]);
    let spki_p384 = build_ec_spki_der(EcCurve::P384, &d_p384);
    let cert_p384 = build_x509_cert_with_spki(&spki_p384, 2, b"EC-P384");
    let fp_p384 = sha256_hex_bytes(&cert_p384);

    let build_ec_v2 = |digest: &[u8],
                       curve: EcCurve,
                       d: &BigUint,
                       k: &BigUint,
                       cert: &[u8],
                       spki: &[u8],
                       alg_id: u32,
                       dkind: DigestKind|
     -> Vec<u8> {
        let mut digest_entry = Vec::new();
        digest_entry.extend_from_slice(&alg_id.to_le_bytes());
        digest_entry.extend_from_slice(&length_prefixed(digest));
        let digests = length_prefixed(&digest_entry);
        let certs = length_prefixed(cert);
        let mut signed_data = Vec::new();
        signed_data.extend_from_slice(&length_prefixed(&digests));
        signed_data.extend_from_slice(&length_prefixed(&certs));
        signed_data.extend_from_slice(&0u32.to_le_bytes());
        let sig = sign_ecdsa_der(curve, d, k, dkind, &signed_data);
        let mut sig_entry = Vec::new();
        sig_entry.extend_from_slice(&alg_id.to_le_bytes());
        sig_entry.extend_from_slice(&length_prefixed(&sig));
        let sigs = length_prefixed(&sig_entry);
        let mut signer = Vec::new();
        signer.extend_from_slice(&length_prefixed(&signed_data));
        signer.extend_from_slice(&length_prefixed(&sigs));
        signer.extend_from_slice(&length_prefixed(spki));
        signer
    };

    // 1. v2 ECDSA P-256 (0x0201)
    let v2_p256 =
        assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha256, |digest| {
            let s = build_ec_v2(
                digest,
                EcCurve::P256,
                &d_p256,
                &k_p256,
                &cert_p256,
                &spki_p256,
                ALG_ECDSA_SHA256,
                DigestKind::Sha256,
            );
            vec![(SCHEME_V2, length_prefixed(&length_prefixed(&s)))]
        });
    let p_256 = tmp.path().join("v2_ec_p256.apk");
    fs::write(&p_256, &v2_p256).unwrap();
    assert_eq!(
        ApkSignerVerifier
            .verify_apk(&p_256)
            .unwrap()
            .verified_signers_sha256[0]
            .as_str(),
        fp_p256
    );

    // Tampered APK byte -> rejected
    let mut tampered_256 = v2_p256.clone();
    tampered_256[14] ^= 0x01;
    let p_256_tamp = tmp.path().join("v2_ec_p256_tampered.apk");
    fs::write(&p_256_tamp, tampered_256).unwrap();
    assert!(ApkSignerVerifier.verify_apk(&p_256_tamp).is_err());

    // 2. v3.1 ECDSA P-384 (0x0202) with real 2-level Proof-of-Rotation (0x3BA0_6F8C)
    let build_por_attr = |version: u32, levels: &[Vec<u8>]| -> Vec<u8> {
        let mut levels_body = Vec::new();
        for lvl in levels {
            levels_body.extend_from_slice(&length_prefixed(lvl));
        }
        let mut a = Vec::new();
        a.extend_from_slice(&ATTR_PROOF_OF_ROTATION.to_le_bytes());
        a.extend_from_slice(&version.to_le_bytes());
        a.extend_from_slice(&length_prefixed(&levels_body));
        length_prefixed(&a)
    };
    let build_por_level =
        |cert: &[u8], sd_alg: u32, flags: u32, sig_alg: u32, sig: &[u8]| -> Vec<u8> {
            let mut sd = Vec::new();
            sd.extend_from_slice(&length_prefixed(cert));
            sd.extend_from_slice(&sd_alg.to_le_bytes());
            let mut lvl = Vec::new();
            lvl.extend_from_slice(&length_prefixed(&sd));
            lvl.extend_from_slice(&flags.to_le_bytes());
            lvl.extend_from_slice(&sig_alg.to_le_bytes());
            lvl.extend_from_slice(&length_prefixed(sig));
            lvl
        };
    let build_v31_with_attr = |attr_bytes: &[u8]| -> Vec<u8> {
        assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha512, |digest| {
            let mut digest_entry = Vec::new();
            digest_entry.extend_from_slice(&ALG_ECDSA_SHA512.to_le_bytes());
            digest_entry.extend_from_slice(&length_prefixed(digest));
            let digests = length_prefixed(&digest_entry);
            let certs = length_prefixed(&cert_p384);
            let mut signed_data = Vec::new();
            signed_data.extend_from_slice(&length_prefixed(&digests));
            signed_data.extend_from_slice(&length_prefixed(&certs));
            signed_data.extend_from_slice(&33u32.to_le_bytes());
            signed_data.extend_from_slice(&0x7FFF_FFFFu32.to_le_bytes());
            signed_data.extend_from_slice(&length_prefixed(attr_bytes));
            let sig = sign_ecdsa_der(
                EcCurve::P384,
                &d_p384,
                &k_p384,
                DigestKind::Sha512,
                &signed_data,
            );
            let mut sig_entry = Vec::new();
            sig_entry.extend_from_slice(&ALG_ECDSA_SHA512.to_le_bytes());
            sig_entry.extend_from_slice(&length_prefixed(&sig));
            let sigs = length_prefixed(&sig_entry);
            let mut signer = Vec::new();
            signer.extend_from_slice(&length_prefixed(&signed_data));
            signer.extend_from_slice(&33u32.to_le_bytes());
            signer.extend_from_slice(&0x7FFF_FFFFu32.to_le_bytes());
            signer.extend_from_slice(&length_prefixed(&sigs));
            signer.extend_from_slice(&length_prefixed(&spki_p384));
            vec![(SCHEME_V31, length_prefixed(&length_prefixed(&signer)))]
        })
    };

    // Valid 2-level rotated chain: P-256 (root) signs P-384 (leaf)
    let mut level1_sd = Vec::new();
    level1_sd.extend_from_slice(&length_prefixed(&cert_p384));
    level1_sd.extend_from_slice(&ALG_ECDSA_SHA256.to_le_bytes());
    let level1_sig = sign_ecdsa_der(
        EcCurve::P256,
        &d_p256,
        &k_p256,
        DigestKind::Sha256,
        &level1_sd,
    );
    let valid_por = build_por_attr(
        1,
        &[
            build_por_level(&cert_p256, 0, 0x1F, 0, &[]),
            build_por_level(
                &cert_p384,
                ALG_ECDSA_SHA256,
                0x1F,
                ALG_ECDSA_SHA256,
                &level1_sig,
            ),
        ],
    );
    let v31_p384 = build_v31_with_attr(&valid_por);
    let verified_v31 = verify_apk_bytes(&v31_p384).unwrap();
    assert_eq!(verified_v31.verified_signers_sha256[0].as_str(), fp_p384);
    assert_eq!(verified_v31.scheme, Some(SCHEME_V31));
    assert_eq!(verified_v31.rotation_lineage_sha256.len(), 2);
    assert_eq!(verified_v31.rotation_lineage_sha256[0].as_str(), fp_p256);
    assert_eq!(verified_v31.rotation_lineage_sha256[1].as_str(), fp_p384);

    // Empty levels -> rejected
    let empty_por = build_por_attr(1, &[]);
    assert!(verify_apk_bytes(&build_v31_with_attr(&empty_por)).is_err());

    // Unsupported version -> rejected
    let bad_ver_por = build_por_attr(
        2,
        &[
            build_por_level(&cert_p256, 0, 0x1F, 0, &[]),
            build_por_level(
                &cert_p384,
                ALG_ECDSA_SHA256,
                0x1F,
                ALG_ECDSA_SHA256,
                &level1_sig,
            ),
        ],
    );
    assert!(verify_apk_bytes(&build_v31_with_attr(&bad_ver_por)).is_err());

    // Tampered level 1 signature -> rejected
    let mut bad_sig = level1_sig.clone();
    let last = bad_sig.len() - 1;
    bad_sig[last] ^= 0x01;
    let bad_sig_por = build_por_attr(
        1,
        &[
            build_por_level(&cert_p256, 0, 0x1F, 0, &[]),
            build_por_level(
                &cert_p384,
                ALG_ECDSA_SHA256,
                0x1F,
                ALG_ECDSA_SHA256,
                &bad_sig,
            ),
        ],
    );
    assert!(verify_apk_bytes(&build_v31_with_attr(&bad_sig_por)).is_err());

    // Mismatched leaf cert (lineage ends at P-256 instead of signer's P-384 cert) -> rejected
    let mismatched_leaf_por = build_por_attr(1, &[build_por_level(&cert_p256, 0, 0x1F, 0, &[])]);
    assert!(verify_apk_bytes(&build_v31_with_attr(&mismatched_leaf_por)).is_err());

    // Mismatched sd_sig_alg != sig_alg -> rejected
    let mismatched_alg_por = build_por_attr(
        1,
        &[
            build_por_level(&cert_p256, 0, 0x1F, 0, &[]),
            build_por_level(
                &cert_p384,
                ALG_ECDSA_SHA512,
                0x1F,
                ALG_ECDSA_SHA256,
                &level1_sig,
            ),
        ],
    );
    assert!(verify_apk_bytes(&build_v31_with_attr(&mismatched_alg_por)).is_err());

    // 3. Dual-signed v3.1 + v3 + v2 prefers v3.1, and invalid v3.1 fails closed without fallback
    let (rsa_cert, rsa_spki) = build_test_cert(&TEST_KEY1_N, &TEST_KEY1_D, 5, b"RSA-V2");
    let dual_v31_valid =
        assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha256, |digest| {
            let v2_s = build_v2_signer_bytes(
                digest,
                ALG_RSA_PKCS1_SHA256,
                ALG_RSA_PKCS1_SHA256,
                &rsa_cert,
                &rsa_spki,
                &TEST_KEY1_N,
                &TEST_KEY1_D,
            );
            let mut digest_entry = Vec::new();
            digest_entry.extend_from_slice(&ALG_ECDSA_SHA256.to_le_bytes());
            digest_entry.extend_from_slice(&length_prefixed(digest));
            let mut sd = Vec::new();
            sd.extend_from_slice(&length_prefixed(&length_prefixed(&digest_entry)));
            sd.extend_from_slice(&length_prefixed(&length_prefixed(&cert_p256)));
            sd.extend_from_slice(&33u32.to_le_bytes());
            sd.extend_from_slice(&0x7FFF_FFFFu32.to_le_bytes());
            sd.extend_from_slice(&0u32.to_le_bytes());
            let sig = sign_ecdsa_der(EcCurve::P256, &d_p256, &k_p256, DigestKind::Sha256, &sd);
            let mut sig_entry = Vec::new();
            sig_entry.extend_from_slice(&ALG_ECDSA_SHA256.to_le_bytes());
            sig_entry.extend_from_slice(&length_prefixed(&sig));
            let mut v31_s = Vec::new();
            v31_s.extend_from_slice(&length_prefixed(&sd));
            v31_s.extend_from_slice(&33u32.to_le_bytes());
            v31_s.extend_from_slice(&0x7FFF_FFFFu32.to_le_bytes());
            v31_s.extend_from_slice(&length_prefixed(&length_prefixed(&sig_entry)));
            v31_s.extend_from_slice(&length_prefixed(&spki_p256));
            vec![
                (SCHEME_V2, length_prefixed(&length_prefixed(&v2_s))),
                (SCHEME_V31, length_prefixed(&length_prefixed(&v31_s))),
            ]
        });
    let p_dual31 = tmp.path().join("dual_v31_v2.apk");
    fs::write(&p_dual31, dual_v31_valid).unwrap();
    assert_eq!(
        ApkSignerVerifier
            .verify_apk(&p_dual31)
            .unwrap()
            .verified_signers_sha256[0]
            .as_str(),
        fp_p256
    );

    let bad_v31_with_valid_v2 =
        assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha256, |digest| {
            let v2_s = build_v2_signer_bytes(
                digest,
                ALG_RSA_PKCS1_SHA256,
                ALG_RSA_PKCS1_SHA256,
                &rsa_cert,
                &rsa_spki,
                &TEST_KEY1_N,
                &TEST_KEY1_D,
            );
            let mut digest_entry = Vec::new();
            digest_entry.extend_from_slice(&ALG_ECDSA_SHA256.to_le_bytes());
            digest_entry.extend_from_slice(&length_prefixed(digest));
            let mut sd = Vec::new();
            sd.extend_from_slice(&length_prefixed(&length_prefixed(&digest_entry)));
            sd.extend_from_slice(&length_prefixed(&length_prefixed(&cert_p256)));
            sd.extend_from_slice(&35u32.to_le_bytes());
            sd.extend_from_slice(&33u32.to_le_bytes()); // invalid min > max
            sd.extend_from_slice(&0u32.to_le_bytes());
            let sig = sign_ecdsa_der(EcCurve::P256, &d_p256, &k_p256, DigestKind::Sha256, &sd);
            let mut sig_entry = Vec::new();
            sig_entry.extend_from_slice(&ALG_ECDSA_SHA256.to_le_bytes());
            sig_entry.extend_from_slice(&length_prefixed(&sig));
            let mut v31_s = Vec::new();
            v31_s.extend_from_slice(&length_prefixed(&sd));
            v31_s.extend_from_slice(&35u32.to_le_bytes());
            v31_s.extend_from_slice(&33u32.to_le_bytes());
            v31_s.extend_from_slice(&length_prefixed(&length_prefixed(&sig_entry)));
            v31_s.extend_from_slice(&length_prefixed(&spki_p256));
            vec![
                (SCHEME_V2, length_prefixed(&length_prefixed(&v2_s))),
                (SCHEME_V31, length_prefixed(&length_prefixed(&v31_s))),
            ]
        });
    let p_bad31 = tmp.path().join("bad_v31_with_v2.apk");
    fs::write(&p_bad31, bad_v31_with_valid_v2).unwrap();
    assert!(ApkSignerVerifier.verify_apk(&p_bad31).is_err());

    // 4. Forged / non-canonical ECDSA DER / off-curve SPKI / wrong key type rejections
    let parsed_ec = match parse_signing_spki(&spki_p256).unwrap() {
        SigningPublicKey::Ecdsa(k) => k,
        _ => panic!("expected EC key"),
    };
    let valid_sig = sign_ecdsa_der(EcCurve::P256, &d_p256, &k_p256, DigestKind::Sha256, b"msg");
    verify_ecdsa(&parsed_ec, DigestKind::Sha256, b"msg", &valid_sig).unwrap();
    assert!(verify_ecdsa(&parsed_ec, DigestKind::Sha256, b"tampered", &valid_sig).is_err());
    // Non-canonical DER integer (extra leading zero when MSB is 0)
    let non_canon = der_tlv(
        0x30,
        &[der_tlv(0x02, &[0x00, 0x01]), der_tlv(0x02, &[0x01])].concat(),
    );
    assert!(verify_ecdsa(&parsed_ec, DigestKind::Sha256, b"msg", &non_canon).is_err());
    // r = 0 rejected
    let zero_r = der_tlv(
        0x30,
        &[der_tlv(0x02, &[0x00]), der_tlv(0x02, &[0x01])].concat(),
    );
    assert!(verify_ecdsa(&parsed_ec, DigestKind::Sha256, b"msg", &zero_r).is_err());
    // s == n rejected
    let n_bytes = EcCurve::P256.params().n.to_be_bytes_padded(32).unwrap();
    let s_ge_n = der_tlv(
        0x30,
        &[der_tlv(0x02, &[0x01]), der_positive_int(&n_bytes)].concat(),
    );
    assert!(verify_ecdsa(&parsed_ec, DigestKind::Sha256, b"msg", &s_ge_n).is_err());
    // Off-curve EC SPKI rejected
    let mut off_curve_spki = spki_p256.clone();
    let last = off_curve_spki.len() - 1;
    off_curve_spki[last] ^= 0x01;
    assert!(parse_signing_spki(&off_curve_spki).is_err());
    // ECDSA key paired with RSA alg_id (0x0103) fails closed
    let ec_with_rsa_alg =
        assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha256, |digest| {
            let mut digest_entry = Vec::new();
            digest_entry.extend_from_slice(&ALG_RSA_PKCS1_SHA256.to_le_bytes());
            digest_entry.extend_from_slice(&length_prefixed(digest));
            let mut sd = Vec::new();
            sd.extend_from_slice(&length_prefixed(&length_prefixed(&digest_entry)));
            sd.extend_from_slice(&length_prefixed(&length_prefixed(&cert_p256)));
            sd.extend_from_slice(&0u32.to_le_bytes());
            let sig = sign_ecdsa_der(EcCurve::P256, &d_p256, &k_p256, DigestKind::Sha256, &sd);
            let mut sig_entry = Vec::new();
            sig_entry.extend_from_slice(&ALG_RSA_PKCS1_SHA256.to_le_bytes());
            sig_entry.extend_from_slice(&length_prefixed(&sig));
            let mut signer = Vec::new();
            signer.extend_from_slice(&length_prefixed(&sd));
            signer.extend_from_slice(&length_prefixed(&length_prefixed(&sig_entry)));
            signer.extend_from_slice(&length_prefixed(&spki_p256));
            vec![(SCHEME_V2, length_prefixed(&length_prefixed(&signer)))]
        });
    let p_mismatch_alg = tmp.path().join("ec_with_rsa_alg.apk");
    fs::write(&p_mismatch_alg, ec_with_rsa_alg).unwrap();
    assert!(ApkSignerVerifier.verify_apk(&p_mismatch_alg).is_err());
}

#[test]
fn v1_jar_ecdsa_ed25519_cms_and_v31_rollback_rejected() {
    let tmp = TempDir::new().unwrap();
    let android_manifest = b"<manifest package=\"org.v1.modern\"/>";
    let manifest_digest = base64_encode(&Sha256Hasher::digest(android_manifest));
    let manifest_mf = format!(
        "Manifest-Version: 1.0\r\n\r\nName: AndroidManifest.xml\r\nSHA-256-Digest: {manifest_digest}\r\n\r\n"
    );
    let mf_digest = base64_encode(&Sha256Hasher::digest(manifest_mf.as_bytes()));
    let cert_sf = format!("Signature-Version: 1.0\r\nSHA-256-Digest-Manifest: {mf_digest}\r\n\r\n");

    // 1. v1 JAR ECDSA P-256 (ecdsa-with-SHA256) with signedAttrs
    let d_p256 = BigUint::from_be_bytes(&[0x15u8; 32]);
    let k_p256 = BigUint::from_be_bytes(&[0x27u8; 32]);
    let spki_p256 = build_ec_spki_der(EcCurve::P256, &d_p256);
    let cert_p256 = build_x509_cert_with_spki(&spki_p256, 1, b"V1-EC256");
    let cms_p256 = build_cms_signed_data_custom(
        &cert_p256,
        cert_sf.as_bytes(),
        &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01],
        DigestKind::Sha256,
        &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02],
        true,
        false,
        |data| sign_ecdsa_der(EcCurve::P256, &d_p256, &k_p256, DigestKind::Sha256, data),
    );
    let v1_ec256_apk = build_stored_zip(&[
        ("AndroidManifest.xml", android_manifest),
        ("META-INF/MANIFEST.MF", manifest_mf.as_bytes()),
        ("META-INF/CERT.SF", cert_sf.as_bytes()),
        ("META-INF/CERT.EC", &cms_p256),
    ]);
    let p_ec256 = tmp.path().join("v1_ec256.apk");
    fs::write(&p_ec256, v1_ec256_apk).unwrap();
    assert_eq!(
        ApkSignerVerifier
            .verify_apk(&p_ec256)
            .unwrap()
            .verified_signers_sha256[0]
            .as_str(),
        sha256_hex_bytes(&cert_p256)
    );

    // 2. v1 JAR ECDSA P-384 (ecdsa-with-SHA384 + OID_SHA384) direct .SF (no signedAttrs)
    let d_p384 = BigUint::from_be_bytes(&[0x33u8; 48]);
    let k_p384 = BigUint::from_be_bytes(&[0x41u8; 48]);
    let spki_p384 = build_ec_spki_der(EcCurve::P384, &d_p384);
    let cert_p384 = build_x509_cert_with_spki(&spki_p384, 2, b"V1-EC384");
    let cms_p384 = build_cms_signed_data_custom(
        &cert_p384,
        cert_sf.as_bytes(),
        &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02], // SHA-384
        DigestKind::Sha384,
        &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x03], // ecdsa-with-SHA384
        false,
        false,
        |data| sign_ecdsa_der(EcCurve::P384, &d_p384, &k_p384, DigestKind::Sha384, data),
    );
    let v1_ec384_apk = build_stored_zip(&[
        ("AndroidManifest.xml", android_manifest),
        ("META-INF/MANIFEST.MF", manifest_mf.as_bytes()),
        ("META-INF/CERT.SF", cert_sf.as_bytes()),
        ("META-INF/CERT.EC", &cms_p384),
    ]);
    let p_ec384 = tmp.path().join("v1_ec384.apk");
    fs::write(&p_ec384, v1_ec384_apk).unwrap();
    assert_eq!(
        ApkSignerVerifier
            .verify_apk(&p_ec384)
            .unwrap()
            .verified_signers_sha256[0]
            .as_str(),
        sha256_hex_bytes(&cert_p384)
    );

    // 3. v1 JAR Ed25519 (BER indefinite CMS SignedData, SHA-512 digestAlg, signedAttrs DER SET)
    let seed = [0x5Au8; 32];
    let (ed_pk, _) = ed25519_derive_and_sign(&seed, b"");
    let ed_spki = build_ed25519_spki_der(&ed_pk);
    let ed_cert = build_x509_cert_with_spki(&ed_spki, 3, b"V1-Ed25519");
    let cms_ed = build_cms_signed_data_custom(
        &ed_cert,
        cert_sf.as_bytes(),
        &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03], // SHA-512
        DigestKind::Sha512,
        &[0x2B, 0x65, 0x70], // 1.3.101.112
        true,
        true,
        |data| ed25519_derive_and_sign(&seed, data).1.to_vec(),
    );
    let v1_ed_apk = build_stored_zip(&[
        ("AndroidManifest.xml", android_manifest),
        ("META-INF/MANIFEST.MF", manifest_mf.as_bytes()),
        ("META-INF/CERT.SF", cert_sf.as_bytes()),
        ("META-INF/CERT.EC", &cms_ed),
    ]);
    let p_ed = tmp.path().join("v1_ed25519.apk");
    fs::write(&p_ed, v1_ed_apk).unwrap();
    assert_eq!(
        ApkSignerVerifier
            .verify_apk(&p_ed)
            .unwrap()
            .verified_signers_sha256[0]
            .as_str(),
        sha256_hex_bytes(&ed_cert)
    );

    // Tampered .SF with Ed25519 CMS fails
    let mut bad_sf = cert_sf.clone();
    bad_sf.push_str("X-Tamper: 1\r\n");
    let v1_ed_bad_sf = build_stored_zip(&[
        ("AndroidManifest.xml", android_manifest),
        ("META-INF/MANIFEST.MF", manifest_mf.as_bytes()),
        ("META-INF/CERT.SF", bad_sf.as_bytes()),
        ("META-INF/CERT.EC", &cms_ed),
    ]);
    let p_ed_bad = tmp.path().join("v1_ed25519_bad_sf.apk");
    fs::write(&p_ed_bad, v1_ed_bad_sf).unwrap();
    assert!(ApkSignerVerifier.verify_apk(&p_ed_bad).is_err());

    // 4. v1 rollback rejection when X-Android-APK-Signed declares 31
    let sf_v31 = format!(
        "Signature-Version: 1.0\r\nX-Android-APK-Signed: 2, 3, 31\r\nSHA-256-Digest-Manifest: {mf_digest}\r\n\r\n"
    );
    let cms_v31_rb = build_cms_signed_data_custom(
        &ed_cert,
        sf_v31.as_bytes(),
        &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03],
        DigestKind::Sha512,
        &[0x2B, 0x65, 0x70],
        true,
        false,
        |data| ed25519_derive_and_sign(&seed, data).1.to_vec(),
    );
    let v1_rb_31 = build_stored_zip(&[
        ("AndroidManifest.xml", android_manifest),
        ("META-INF/MANIFEST.MF", manifest_mf.as_bytes()),
        ("META-INF/CERT.SF", sf_v31.as_bytes()),
        ("META-INF/CERT.EC", &cms_v31_rb),
    ]);
    let p_rb_31 = tmp.path().join("v1_rollback_31.apk");
    fs::write(&p_rb_31, v1_rb_31).unwrap();
    let err_rb = ApkSignerVerifier.verify_apk(&p_rb_31).unwrap_err();
    assert!(err_rb.to_string().contains("X-Android-APK-Signed"));
}

#[test]
fn security_checks_size_cap_dup_ids_trailing_attrs_stripping_and_sdk_ranges() {
    assert_eq!(MAX_APK_BYTES, 1024 * 1024 * 1024);

    let (cert1, spki1) = build_test_cert(&TEST_KEY1_N, &TEST_KEY1_D, 1, b"S1");
    let (cert2, spki2) = build_test_cert(&TEST_KEY2_N, &TEST_KEY2_D, 2, b"S2");
    let base = base_unsigned_zip();

    // (a) Size cap enforced before parsing
    let valid_v2 = assemble_apk_with_pairs(&base, ChunkDigestKind::Sha256, |digest| {
        let s = build_v2_signer_bytes(
            digest,
            ALG_RSA_PKCS1_SHA256,
            ALG_RSA_PKCS1_SHA256,
            &cert1,
            &spki1,
            &TEST_KEY1_N,
            &TEST_KEY1_D,
        );
        vec![(SCHEME_V2, length_prefixed(&length_prefixed(&s)))]
    });
    assert!(verify_apk_bytes(&valid_v2).is_ok());
    let err_cap = verify_apk_bytes_with_options(
        &valid_v2,
        &VerifyOptions {
            max_apk_bytes: Some((valid_v2.len() - 1) as u64),
        },
    )
    .unwrap_err();
    assert!(
        err_cap.to_string().contains("maximum allowed size"),
        "{err_cap}"
    );

    // (b) Duplicate APK Signing Block IDs rejected
    let dup_id_apk = assemble_apk_with_pairs(&base, ChunkDigestKind::Sha256, |digest| {
        let s1 = build_v2_signer_bytes(
            digest,
            ALG_RSA_PKCS1_SHA256,
            ALG_RSA_PKCS1_SHA256,
            &cert1,
            &spki1,
            &TEST_KEY1_N,
            &TEST_KEY1_D,
        );
        let s2 = build_v2_signer_bytes(
            digest,
            ALG_RSA_PKCS1_SHA256,
            ALG_RSA_PKCS1_SHA256,
            &cert2,
            &spki2,
            &TEST_KEY2_N,
            &TEST_KEY2_D,
        );
        vec![
            (SCHEME_V2, length_prefixed(&length_prefixed(&s1))),
            (SCHEME_V2, length_prefixed(&length_prefixed(&s2))),
        ]
    });
    let err_dup = verify_apk_bytes(&dup_id_apk).unwrap_err();
    assert!(
        err_dup
            .to_string()
            .contains("Duplicate APK signing block ID"),
        "{err_dup}"
    );

    // Helper to build a v2 signer with custom additional_attrs and optional trailing byte in signed_data
    let build_v2_with_attrs = |digest: &[u8], attrs_bytes: &[u8], trailing: &[u8]| -> Vec<u8> {
        let mut digest_entry = Vec::new();
        digest_entry.extend_from_slice(&ALG_RSA_PKCS1_SHA256.to_le_bytes());
        digest_entry.extend_from_slice(&length_prefixed(digest));
        let digests = length_prefixed(&digest_entry);
        let certs = length_prefixed(&cert1);
        let mut signed_data = Vec::new();
        signed_data.extend_from_slice(&length_prefixed(&digests));
        signed_data.extend_from_slice(&length_prefixed(&certs));
        signed_data.extend_from_slice(&length_prefixed(attrs_bytes));
        signed_data.extend_from_slice(trailing);
        let sig = sign_pkcs1_v15(&TEST_KEY1_N, &TEST_KEY1_D, DigestKind::Sha256, &signed_data);
        let mut sig_entry = Vec::new();
        sig_entry.extend_from_slice(&ALG_RSA_PKCS1_SHA256.to_le_bytes());
        sig_entry.extend_from_slice(&length_prefixed(&sig));
        let sigs = length_prefixed(&sig_entry);
        let mut signer = Vec::new();
        signer.extend_from_slice(&length_prefixed(&signed_data));
        signer.extend_from_slice(&length_prefixed(&sigs));
        signer.extend_from_slice(&length_prefixed(&spki1));
        signer
    };

    // (c) Trailing bytes after additional_attrs rejected
    let trailing_apk = assemble_apk_with_pairs(&base, ChunkDigestKind::Sha256, |digest| {
        let s = build_v2_with_attrs(digest, &[], &[0xDE, 0xAD]);
        vec![(SCHEME_V2, length_prefixed(&length_prefixed(&s)))]
    });
    let err_trail = verify_apk_bytes(&trailing_apk).unwrap_err();
    assert!(
        err_trail.to_string().contains("Trailing bytes"),
        "{err_trail}"
    );

    // (d) 0xBEEF_F00D stripping-protection enforcement
    let make_strip_attr = |payload: &[u8]| -> Vec<u8> {
        let mut a = Vec::new();
        a.extend_from_slice(&ATTR_STRIPPING_PROTECTION.to_le_bytes());
        a.extend_from_slice(payload);
        length_prefixed(&a)
    };
    // v2 declaring protection=3 without v3 block -> rejected!
    let stripped_v3_apk = assemble_apk_with_pairs(&base, ChunkDigestKind::Sha256, |digest| {
        let attr = make_strip_attr(&3u32.to_le_bytes());
        let s = build_v2_with_attrs(digest, &attr, &[]);
        vec![(SCHEME_V2, length_prefixed(&length_prefixed(&s)))]
    });
    let err_strip = verify_apk_bytes(&stripped_v3_apk).unwrap_err();
    assert!(
        err_strip.to_string().contains("stripping-protection"),
        "{err_strip}"
    );

    // v2 declaring protection=2 without v3 block -> allowed!
    let strip_v2_ok = assemble_apk_with_pairs(&base, ChunkDigestKind::Sha256, |digest| {
        let attr = make_strip_attr(&2u32.to_le_bytes());
        let s = build_v2_with_attrs(digest, &attr, &[]);
        vec![(SCHEME_V2, length_prefixed(&length_prefixed(&s)))]
    });
    assert!(verify_apk_bytes(&strip_v2_ok).is_ok());

    // v2 declaring invalid protection ID=99 -> rejected!
    let strip_bad_id = assemble_apk_with_pairs(&base, ChunkDigestKind::Sha256, |digest| {
        let attr = make_strip_attr(&99u32.to_le_bytes());
        let s = build_v2_with_attrs(digest, &attr, &[]);
        vec![(SCHEME_V2, length_prefixed(&length_prefixed(&s)))]
    });
    assert!(verify_apk_bytes(&strip_bad_id).is_err());

    // v2 declaring malformed stripping protection length -> rejected!
    let strip_bad_len = assemble_apk_with_pairs(&base, ChunkDigestKind::Sha256, |digest| {
        let attr = make_strip_attr(&[3u8, 0u8]);
        let s = build_v2_with_attrs(digest, &attr, &[]);
        vec![(SCHEME_V2, length_prefixed(&length_prefixed(&s)))]
    });
    assert!(verify_apk_bytes(&strip_bad_len).is_err());

    // (f) Multi-signer v3 SDK range validation
    let disjoint_v3 = assemble_apk_with_pairs(&base, ChunkDigestKind::Sha256, |digest| {
        let s1 = build_v3_signer_bytes(
            digest,
            ALG_RSA_PKCS1_SHA256,
            ALG_RSA_PKCS1_SHA256,
            &cert1,
            &spki1,
            &TEST_KEY1_N,
            &TEST_KEY1_D,
            (24, 27),
            (24, 27),
            &[],
        );
        let s2 = build_v3_signer_bytes(
            digest,
            ALG_RSA_PKCS1_SHA256,
            ALG_RSA_PKCS1_SHA256,
            &cert2,
            &spki2,
            &TEST_KEY2_N,
            &TEST_KEY2_D,
            (28, 0x7FFF_FFFF),
            (28, 0x7FFF_FFFF),
            &[],
        );
        let mut body = Vec::new();
        body.extend_from_slice(&length_prefixed(&s1));
        body.extend_from_slice(&length_prefixed(&s2));
        vec![(SCHEME_V3, length_prefixed(&body))]
    });
    let ok_disjoint = verify_apk_bytes(&disjoint_v3).unwrap();
    assert_eq!(ok_disjoint.verified_signers_sha256.len(), 2);

    let overlapping_v3 = assemble_apk_with_pairs(&base, ChunkDigestKind::Sha256, |digest| {
        let s1 = build_v3_signer_bytes(
            digest,
            ALG_RSA_PKCS1_SHA256,
            ALG_RSA_PKCS1_SHA256,
            &cert1,
            &spki1,
            &TEST_KEY1_N,
            &TEST_KEY1_D,
            (24, 30),
            (24, 30),
            &[],
        );
        let s2 = build_v3_signer_bytes(
            digest,
            ALG_RSA_PKCS1_SHA256,
            ALG_RSA_PKCS1_SHA256,
            &cert2,
            &spki2,
            &TEST_KEY2_N,
            &TEST_KEY2_D,
            (28, 0x7FFF_FFFF),
            (28, 0x7FFF_FFFF),
            &[],
        );
        let mut body = Vec::new();
        body.extend_from_slice(&length_prefixed(&s1));
        body.extend_from_slice(&length_prefixed(&s2));
        vec![(SCHEME_V3, length_prefixed(&body))]
    });
    let err_overlap = verify_apk_bytes(&overlapping_v3).unwrap_err();
    assert!(
        err_overlap
            .to_string()
            .contains("overlapping SDK version ranges"),
        "{err_overlap}"
    );

    let duplicate_range_v3 = assemble_apk_with_pairs(&base, ChunkDigestKind::Sha256, |digest| {
        let s1 = build_v3_signer_bytes(
            digest,
            ALG_RSA_PKCS1_SHA256,
            ALG_RSA_PKCS1_SHA256,
            &cert1,
            &spki1,
            &TEST_KEY1_N,
            &TEST_KEY1_D,
            (28, 0x7FFF_FFFF),
            (28, 0x7FFF_FFFF),
            &[],
        );
        let s2 = build_v3_signer_bytes(
            digest,
            ALG_RSA_PKCS1_SHA256,
            ALG_RSA_PKCS1_SHA256,
            &cert2,
            &spki2,
            &TEST_KEY2_N,
            &TEST_KEY2_D,
            (28, 0x7FFF_FFFF),
            (28, 0x7FFF_FFFF),
            &[],
        );
        let mut body = Vec::new();
        body.extend_from_slice(&length_prefixed(&s1));
        body.extend_from_slice(&length_prefixed(&s2));
        vec![(SCHEME_V3, length_prefixed(&body))]
    });
    assert!(verify_apk_bytes(&duplicate_range_v3).is_err());
}
