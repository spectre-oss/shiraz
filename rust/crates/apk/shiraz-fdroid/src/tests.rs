// SPDX-License-Identifier: GPL-3.0-only
//! Unit and integration tests for `shiraz-fdroid`.

use std::collections::BTreeMap;
use std::io::{Cursor, Write};

use serde_json::{Value, json};
use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_verify::{
    DigestKind, OID_MESSAGE_DIGEST, OID_RSA_ENCRYPTION, OID_SHA1, OID_SHA256, OID_SIGNED_DATA,
    base64_encode, format_lower_hex, hash_for_digest_kind,
};
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

use crate::{
    MAX_INDEX_JAR, MAX_SIGNATURE_FILE, build_catalog, is_valid_package_name, plain_text,
    verify_apk_bytes, verify_index_jar, verify_index_jar_with_default_pin, verify_pkcs7,
};

// Deterministic 2048-bit RSA keypair matching `tests/test_fdroid.py` (seed 20261111).
const TEST_N_HEX: &str = concat!(
    "876decbf31cdcf01961a9f2a1d9ed46bf48763fec3f46c26c5c84e8fefd02653",
    "b6b2599cf8a7e88bab990d6ad5ce511a8b03e4a18843edc6c64b70a67b916972",
    "fecea05dbf15ddb52cdd8d2f53e2f73f72edc45db64b1dbe5ed282ee9a57a548",
    "c9f96d8dbb22b6f1e959894908685443479b2021a541e2c8fdf7bd8d022687c6",
    "7eb5fe1b5cb2505bb5c2f815e69ce4b39c43db433b443add6580ea02fda22616",
    "e4eff568026851301d0aa4076f0bd4f874c3231041d036d087c3f862775faaafd",
    "4f5346ddf4fdc97aaea137c9e42e7ca18f5d15b746a490546cb00ff62fbb65db",
    "753234f80e253e1aeb7039398efada6fc4a7703a9d9e4bcf7ee5993020a1c6b"
);
const TEST_D_HEX: &str = concat!(
    "8632a20f4f5dbe4bb71f082b2690d5b367eaa566b56c45a322077bf9db4bea3e",
    "b7e20134af9d4aace44c5464521b1078f9d9d0bb5418e3cc3d8051cf56d0dfaa",
    "08de5d40a7f215f0cad57b6ab3784b427f33268b29f14336fa2525832443c74f",
    "da7c2457f660cee1e63647f8abb11e1651256170959e3508afc8c6f6ac73dbc3",
    "9f95937900832e5018df91fabcb9426104a6fed618671f1c96da3b1edfd40aba",
    "add379c043187d3a97b045a1cbd780544a62dcc0b94d887b3b77554530c75005",
    "15899efd76771e99a98e080e9fb062cf229f63eb1f2638d097757055dfc92c0f",
    "cb3a89fda2b80f846d8965d053a773680622377861aee5a39bc9b279e4adad61"
);
const TEST_CERT_HEX: &str = concat!(
    "3082015a30820143a003020102020107300d06092a864886f70d01010b050030",
    "003000300030820122300d06092a864886f70d01010105000382010f00308201",
    "0a0282010100876decbf31cdcf01961a9f2a1d9ed46bf48763fec3f46c26c5c8",
    "4e8fefd02653b6b2599cf8a7e88bab990d6ad5ce511a8b03e4a18843edc6c64b",
    "70a67b916972fecea05dbf15ddb52cdd8d2f53e2f73f72edc45db64b1dbe5ed2",
    "82ee9a57a548c9f96d8dbb22b6f1e959894908685443479b2021a541e2c8fdf7",
    "bd8d022687c67eb5fe1b5cb2505bb5c2f815e69ce4b39c43db433b443add6580",
    "ea02fda22616e4eff568026851301d0aa4076f0bd4f874c3231041d036d087c3",
    "f862775faaafd4f5346ddf4fdc97aaea137c9e42e7ca18f5d15b746a490546cb",
    "00ff62fbb65db753234f80e253e1aeb7039398efada6fc4a7703a9d9e4bcf7ee",
    "5993020a1c6b0203010001300d06092a864886f70d01010b050003020001"
);
const TEST_FINGERPRINT: &str = "4d59b60e98aecc38642af23ef08a500245bab3ca1e68f43210545887d751774b";

fn decode_hex(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    assert_eq!(bytes.len() % 2, 0);
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let hi = (pair[0] as char).to_digit(16).unwrap() as u8;
        let lo = (pair[1] as char).to_digit(16).unwrap() as u8;
        out.push((hi << 4) | lo);
    }
    out
}

fn sha256_hex(data: &[u8]) -> String {
    format_lower_hex(&Sha256Hasher::digest(data))
}

fn tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(content.len() + 6);
    out.push(tag);
    let n = content.len();
    if n < 0x80 {
        out.push(n as u8);
    } else {
        let raw = (n as u32).to_be_bytes();
        let trimmed: Vec<u8> = raw.into_iter().skip_while(|&b| b == 0).collect();
        out.push(0x80 | (trimmed.len() as u8));
        out.extend_from_slice(&trimmed);
    }
    out.extend_from_slice(content);
    out
}

fn seq(items: &[&[u8]]) -> Vec<u8> {
    let mut body = Vec::new();
    for item in items {
        body.extend_from_slice(item);
    }
    tlv(0x30, &body)
}

fn der_small_int(v: u8) -> Vec<u8> {
    tlv(0x02, &[v])
}

fn der_oid(text: &str) -> Vec<u8> {
    let parts: Vec<u32> = text.split('.').map(|p| p.parse().unwrap()).collect();
    let mut body = vec![(40 * parts[0] + parts[1]) as u8];
    for &part in &parts[2..] {
        let mut p = part;
        let mut chunk = vec![(p & 0x7F) as u8];
        p >>= 7;
        while p > 0 {
            chunk.push(0x80 | ((p & 0x7F) as u8));
            p >>= 7;
        }
        chunk.reverse();
        body.extend_from_slice(&chunk);
    }
    tlv(0x06, &body)
}

// Minimal test-only big-endian unsigned integer modpow for synthetic RSA-2048 signing.
fn be_trim(mut v: Vec<u8>) -> Vec<u8> {
    if let Some(pos) = v.iter().position(|&b| b != 0) {
        v.drain(0..pos);
        v
    } else {
        vec![0]
    }
}

fn be_to_limbs(bytes: &[u8]) -> Vec<u32> {
    let mut limbs = Vec::with_capacity(bytes.len().div_ceil(4));
    let mut i = bytes.len();
    while i > 0 {
        let start = i.saturating_sub(4);
        let mut word = 0u32;
        for &b in &bytes[start..i] {
            word = (word << 8) | u32::from(b);
        }
        limbs.push(word);
        i = start;
    }
    while limbs.len() > 1 && limbs.last() == Some(&0) {
        limbs.pop();
    }
    limbs
}

fn limbs_to_be_padded(limbs: &[u32], len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    for (idx, &limb) in limbs.iter().enumerate() {
        let bytes = limb.to_be_bytes();
        for (j, &b) in bytes.iter().rev().enumerate() {
            let pos = idx * 4 + j;
            if pos < len {
                out[len - 1 - pos] = b;
            }
        }
    }
    out
}

fn limbs_cmp(a: &[u32], b: &[u32]) -> std::cmp::Ordering {
    let al = a.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1);
    let bl = b.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1);
    al.cmp(&bl).then_with(|| {
        for i in (0..al).rev() {
            let ord = a[i].cmp(&b[i]);
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
        }
        std::cmp::Ordering::Equal
    })
}

fn limbs_sub_in_place(a: &mut [u32], b: &[u32]) {
    let mut borrow = 0i64;
    for (i, slot) in a.iter_mut().enumerate() {
        let bv = i64::from(*b.get(i).unwrap_or(&0));
        let diff = i64::from(*slot) - bv - borrow;
        if diff < 0 {
            *slot = (diff + (1i64 << 32)) as u32;
            borrow = 1;
        } else {
            *slot = diff as u32;
            borrow = 0;
        }
    }
}

fn limbs_shl1(a: &mut Vec<u32>, bit: u32) {
    let mut carry = bit;
    for limb in a.iter_mut() {
        let next = *limb >> 31;
        *limb = (*limb << 1) | carry;
        carry = next;
    }
    if carry != 0 {
        a.push(carry);
    }
}

fn limbs_r2_mod(m: &[u32]) -> Vec<u32> {
    let k = m.len();
    let mut r = vec![0u32; k];
    r[0] = 1;
    // Compute 2^(64*k) mod m via k*64 doublings.
    for _ in 0..(k * 64) {
        limbs_shl1(&mut r, 0);
        if limbs_cmp(&r, m) != std::cmp::Ordering::Less {
            limbs_sub_in_place(&mut r, m);
        }
        r.truncate(k);
    }
    r
}

fn mont_inv32(n0: u32) -> u32 {
    let mut inv = 1u32;
    for _ in 0..5 {
        inv = inv.wrapping_mul(2u32.wrapping_sub(n0.wrapping_mul(inv)));
    }
    inv.wrapping_neg()
}

fn mont_mul(a: &[u32], b: &[u32], m: &[u32], n0_inv: u32) -> Vec<u32> {
    let k = m.len();
    let mut t = vec![0u32; k + 2];
    for i in 0..k {
        let ai = u64::from(*a.get(i).unwrap_or(&0));
        let mut carry = 0u64;
        for (j, slot) in t.iter_mut().enumerate().take(k) {
            let bj = u64::from(*b.get(j).unwrap_or(&0));
            let sum = u64::from(*slot) + ai * bj + carry;
            *slot = sum as u32;
            carry = sum >> 32;
        }
        let sum = u64::from(t[k]) + carry;
        t[k] = sum as u32;
        t[k + 1] = t[k + 1].wrapping_add((sum >> 32) as u32);

        let u = u64::from(t[0].wrapping_mul(n0_inv));
        let mut carry = 0u64;
        for j in 0..k {
            let sum = u64::from(t[j]) + u * u64::from(m[j]) + carry;
            if j > 0 {
                t[j - 1] = sum as u32;
            }
            carry = sum >> 32;
        }
        let sum = u64::from(t[k]) + carry;
        t[k - 1] = sum as u32;
        let sum2 = u64::from(t[k + 1]) + (sum >> 32);
        t[k] = sum2 as u32;
        t[k + 1] = (sum2 >> 32) as u32;
    }
    let mut out = t[..k].to_vec();
    if t[k] != 0 || limbs_cmp(&out, m) != std::cmp::Ordering::Less {
        limbs_sub_in_place(&mut out, m);
    }
    out
}

fn modpow_be(base: &[u8], exp: &[u8], modulus: &[u8], out_len: usize) -> Vec<u8> {
    let m = be_to_limbs(&be_trim(modulus.to_vec()));
    let k = m.len();
    let n0_inv = mont_inv32(m[0]);
    let r2 = limbs_r2_mod(&m);
    let mut base_limbs = be_to_limbs(&be_trim(base.to_vec()));
    base_limbs.resize(k, 0);
    let mut one = vec![0u32; k];
    one[0] = 1;

    let mut b = mont_mul(&base_limbs, &r2, &m, n0_inv);
    let mut res = mont_mul(&one, &r2, &m, n0_inv);
    for &byte in exp.iter().rev() {
        for bit in 0..8 {
            if (byte >> bit) & 1 != 0 {
                res = mont_mul(&res, &b, &m, n0_inv);
            }
            b = mont_mul(&b, &b, &m, n0_inv);
        }
    }
    let final_res = mont_mul(&res, &one, &m, n0_inv);
    limbs_to_be_padded(&final_res, out_len)
}

fn sign_rsa_pkcs1(message: &[u8], kind: DigestKind) -> Vec<u8> {
    let n_bytes = decode_hex(TEST_N_HEX);
    let d_bytes = decode_hex(TEST_D_HEX);
    let k = n_bytes.len();
    let prefix: &[u8] = match kind {
        DigestKind::Sha1 => &[
            0x30, 0x21, 0x30, 0x09, 0x06, 0x05, 0x2B, 0x0E, 0x03, 0x02, 0x1A, 0x05, 0x00, 0x04,
            0x14,
        ],
        DigestKind::Sha256 => &[
            0x30, 0x31, 0x30, 0x0D, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02,
            0x01, 0x05, 0x00, 0x04, 0x20,
        ],
        _ => panic!("unsupported test digest"),
    };
    let digest = hash_for_digest_kind(kind, message);
    let tail_len = prefix.len() + digest.len();
    let ps_len = k - 3 - tail_len;
    let mut em = Vec::with_capacity(k);
    em.push(0x00);
    em.push(0x01);
    em.extend(std::iter::repeat_n(0xFFu8, ps_len));
    em.push(0x00);
    em.extend_from_slice(prefix);
    em.extend_from_slice(&digest);
    modpow_be(&em, &d_bytes, &n_bytes, k)
}

fn build_pkcs7(signed: &[u8], kind: DigestKind, with_attrs: bool, corrupt: bool) -> Vec<u8> {
    let cert = decode_hex(TEST_CERT_HEX);
    let digest_oid_str = match kind {
        DigestKind::Sha1 => OID_SHA1,
        DigestKind::Sha256 => OID_SHA256,
        _ => panic!("unsupported test digest"),
    };
    let null = [0x05u8, 0x00];
    let alg = seq(&[&der_oid(digest_oid_str), &null]);
    let rsa_alg = seq(&[&der_oid(OID_RSA_ENCRYPTION), &null]);
    let version1 = der_small_int(1);
    let issuer_serial = seq(&[&seq(&[]), &der_small_int(7)]);

    let (attrs_field, mut sig) = if with_attrs {
        let md = hash_for_digest_kind(kind, signed);
        let attr = seq(&[&der_oid(OID_MESSAGE_DIGEST), &tlv(0x31, &tlv(0x04, &md))]);
        let sig = sign_rsa_pkcs1(&tlv(0x31, &attr), kind);
        (Some(tlv(0xA0, &attr)), sig)
    } else {
        (None, sign_rsa_pkcs1(signed, kind))
    };
    if corrupt {
        let last = sig.len() - 1;
        sig[last] ^= 1;
    }
    let sig_oct = tlv(0x04, &sig);

    let signer = if let Some(ref attrs) = attrs_field {
        seq(&[&version1, &issuer_serial, &alg, attrs, &rsa_alg, &sig_oct])
    } else {
        seq(&[&version1, &issuer_serial, &alg, &rsa_alg, &sig_oct])
    };
    let encap = seq(&[&der_oid("1.2.840.113549.1.7.1")]);
    let signed_data = seq(&[
        &version1,
        &tlv(0x31, &alg),
        &encap,
        &tlv(0xA0, &cert),
        &tlv(0x31, &signer),
    ]);
    seq(&[&der_oid(OID_SIGNED_DATA), &tlv(0xA0, &signed_data)])
}

fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for &(name, data) in entries {
            writer.start_file(name, opts).unwrap();
            writer.write_all(data).unwrap();
        }
        writer.finish().unwrap();
    }
    cursor.into_inner()
}

fn build_index_jar(
    index: &[u8],
    kind: DigestKind,
    with_attrs: bool,
    corrupt_sig: bool,
    tamper_index: Option<&[u8]>,
    tamper_manifest: Option<&[u8]>,
) -> Vec<u8> {
    let label = match kind {
        DigestKind::Sha1 => "SHA1",
        DigestKind::Sha256 => "SHA-256",
        _ => panic!("unsupported test digest"),
    };
    let b64 = |data: &[u8]| base64_encode(&hash_for_digest_kind(kind, data));
    let manifest = format!(
        "Manifest-Version: 1.0\r\n\r\nName: index-v1.json\r\n{label}-Digest: {}\r\n\r\n",
        b64(index)
    )
    .into_bytes();
    let sf = format!(
        "Signature-Version: 1.0\r\n{label}-Digest-Manifest: {}\r\n\r\nName: index-v1.json\r\n{label}-Digest: x\r\n\r\n",
        b64(&manifest)
    )
    .into_bytes();
    let rsa_block = build_pkcs7(&sf, kind, with_attrs, corrupt_sig);
    let manifest_entry = tamper_manifest.unwrap_or(&manifest);
    let index_entry = tamper_index.unwrap_or(index);
    build_zip(&[
        ("META-INF/MANIFEST.MF", manifest_entry),
        ("META-INF/TEST.SF", &sf),
        ("META-INF/TEST.RSA", &rsa_block),
        ("index-v1.json", index_entry),
    ])
}

fn sample_package(code: i64, extra: Value) -> Value {
    let mut base = json!({
        "apkName": format!("org.example.app_{code}.apk"),
        "hash": sha256_hex(code.to_string().as_bytes()),
        "hashType": "sha256",
        "size": 3,
        "versionCode": code,
        "versionName": code.to_string(),
        "minSdkVersion": 21,
    });
    if let (Some(map), Some(extra_map)) = (base.as_object_mut(), extra.as_object()) {
        for (k, v) in extra_map {
            map.insert(k.clone(), v.clone());
        }
    }
    base
}

fn sample_index() -> Vec<u8> {
    serde_json::to_vec(&json!({
        "repo": {
            "name": "Test",
            "timestamp": 1,
            "webBaseUrl": "https://f-droid.org/packages"
        },
        "apps": [
            {
                "packageName": "org.example.app",
                "suggestedVersionCode": "20",
                "localized": {
                    "en-US": {
                        "name": "Example",
                        "summary": "S",
                        "icon": "i.png"
                    }
                }
            },
            {
                "packageName": "org.example.x86",
                "name": "X86",
                "icon": "x.png"
            },
            {
                "packageName": "org.example.new",
                "name": "New"
            },
            {
                "packageName": "../evil",
                "name": "Evil"
            }
        ],
        "packages": {
            "org.example.app": [
                sample_package(30, json!({})),
                sample_package(20, json!({})),
                sample_package(10, json!({}))
            ],
            "org.example.x86": [
                sample_package(5, json!({"nativecode": ["x86_64"]}))
            ],
            "org.example.new": [
                sample_package(9, json!({"minSdkVersion": 33}))
            ]
        }
    }))
    .unwrap()
}

#[test]
fn signed_index_verifies_sha256_and_sha1() {
    let index = sample_index();
    for kind in [DigestKind::Sha256, DigestKind::Sha1] {
        for with_attrs in [true, false] {
            let jar = build_index_jar(&index, kind, with_attrs, false, None, None);
            let verified = verify_index_jar(&jar, TEST_FINGERPRINT).unwrap();
            assert_eq!(verified, index);
        }
    }
}

#[test]
fn rejects_wrong_pin_bad_signature_and_tampered_index_or_manifest() {
    let index = sample_index();

    // Default pin mismatch
    let jar = build_index_jar(&index, DigestKind::Sha256, true, false, None, None);
    let err = verify_index_jar_with_default_pin(&jar)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("pinned fingerprint"),
        "unexpected error: {err}"
    );

    // Tampered PKCS#7 signature
    let bad_sig = build_index_jar(&index, DigestKind::Sha256, true, true, None, None);
    let err = verify_index_jar(&bad_sig, TEST_FINGERPRINT)
        .unwrap_err()
        .to_string();
    assert!(err.contains("does not verify"), "unexpected error: {err}");

    // Tampered index-v1.json
    let tampered_bytes = String::from_utf8(index.clone())
        .unwrap()
        .replace("Example", "Exampl3")
        .into_bytes();
    let bad_idx = build_index_jar(
        &index,
        DigestKind::Sha256,
        true,
        false,
        Some(&tampered_bytes),
        None,
    );
    let err = verify_index_jar(&bad_idx, TEST_FINGERPRINT)
        .unwrap_err()
        .to_string();
    assert!(err.contains("signed digest"), "unexpected error: {err}");

    // Tampered MANIFEST.MF (.SF digest mismatch)
    let bad_manifest = build_index_jar(
        &index,
        DigestKind::Sha256,
        true,
        false,
        None,
        Some(b"Manifest-Version: 1.0\r\n\r\n"),
    );
    let err = verify_index_jar(&bad_manifest, TEST_FINGERPRINT)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("does not match the JAR manifest"),
        "unexpected error: {err}"
    );
}

#[test]
fn rejects_malformed_and_oversized_archives() {
    assert!(verify_index_jar(b"not a zip", TEST_FINGERPRINT).is_err());

    // Oversized JAR
    let huge_jar = vec![0u8; (MAX_INDEX_JAR + 1) as usize];
    let err = verify_index_jar(&huge_jar, TEST_FINGERPRINT)
        .unwrap_err()
        .to_string();
    assert!(err.contains("exceeds"), "unexpected error: {err}");

    // Oversized signature file (.SF > 64 KiB)
    let big_sf = vec![b'A'; (MAX_SIGNATURE_FILE + 1) as usize];
    let jar_big_sf = build_zip(&[
        ("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0\r\n\r\n"),
        ("META-INF/TEST.SF", &big_sf),
        ("META-INF/TEST.RSA", b"dummy"),
        ("index-v1.json", b"{}"),
    ]);
    let err = verify_index_jar(&jar_big_sf, TEST_FINGERPRINT)
        .unwrap_err()
        .to_string();
    assert!(err.contains("exceeds"), "unexpected error: {err}");

    // Oversized PKCS#7 block (.RSA > 64 KiB)
    let big_rsa = vec![0u8; (MAX_SIGNATURE_FILE + 1) as usize];
    let jar_big_rsa = build_zip(&[
        ("META-INF/MANIFEST.MF", b"Manifest-Version: 1.0\r\n\r\n"),
        ("META-INF/TEST.SF", b"Signature-Version: 1.0\r\n\r\n"),
        ("META-INF/TEST.RSA", &big_rsa),
        ("index-v1.json", b"{}"),
    ]);
    let err = verify_index_jar(&jar_big_rsa, TEST_FINGERPRINT)
        .unwrap_err()
        .to_string();
    assert!(err.contains("exceeds"), "unexpected error: {err}");

    // Direct oversized index-v1.json (> 256 MiB)
    let big_index = vec![b' '; (crate::MAX_INDEX_JSON + 1) as usize];
    let jar_big_idx = build_index_jar(&big_index, DigestKind::Sha256, true, false, None, None);
    let err = verify_index_jar(&jar_big_idx, TEST_FINGERPRINT)
        .unwrap_err()
        .to_string();
    assert!(err.contains("exceeds"), "unexpected error: {err}");

    // Malformed PKCS#7 / DER
    assert!(
        verify_pkcs7(
            &[0x30, 0x84, 0xFF, 0xFF, 0xFF, 0xFF],
            b"sf",
            TEST_FINGERPRINT
        )
        .is_err()
    );

    // Signed attributes messageDigest mismatch
    let sf = b"Signature-Version: 1.0\r\n\r\n";
    let block = build_pkcs7(sf, DigestKind::Sha256, true, false);
    let err = verify_pkcs7(&block, b"different sf", TEST_FINGERPRINT)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("Signed attributes do not match"),
        "unexpected error: {err}"
    );
}

#[test]
fn rejects_too_many_jar_entries_and_missing_rsa() {
    let mut entries: Vec<(String, Vec<u8>)> = vec![
        ("META-INF/MANIFEST.MF".to_owned(), b"x".to_vec()),
        ("META-INF/TEST.SF".to_owned(), b"x".to_vec()),
        ("META-INF/TEST.RSA".to_owned(), b"x".to_vec()),
        ("index-v1.json".to_owned(), b"{}".to_vec()),
    ];
    for i in 0..13 {
        entries.push((format!("extra_{i}"), b"x".to_vec()));
    }
    let refs: Vec<(&str, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_slice()))
        .collect();
    let jar = build_zip(&refs);
    assert!(verify_index_jar(&jar, TEST_FINGERPRINT).is_err());

    // Missing matching .RSA
    let no_rsa = build_zip(&[
        ("META-INF/MANIFEST.MF", b"x"),
        ("META-INF/TEST.SF", b"x"),
        ("index-v1.json", b"{}"),
    ]);
    let err = verify_index_jar(&no_rsa, TEST_FINGERPRINT)
        .unwrap_err()
        .to_string();
    assert!(err.contains("not RSA"), "unexpected error: {err}");
}

#[test]
fn catalog_selection_reasons_releases_and_details() {
    let catalog = build_catalog(&sample_index(), crate::REPO).unwrap();
    let apps: BTreeMap<_, _> = catalog
        .apps
        .iter()
        .map(|a| (a.package_name.as_str(), a))
        .collect();
    assert!(!apps.contains_key("../evil"));
    assert!(is_valid_package_name("org.example.2fa"));
    assert!(!is_valid_package_name("../evil"));

    let app = apps["org.example.app"];
    assert_eq!(app.name, "Example");
    assert_eq!(app.version_code, Some(20));
    assert!(app.compatible);
    assert_eq!(
        app.icon_url.as_deref(),
        Some("https://f-droid.org/repo/org.example.app/en-US/i.png")
    );

    let x86 = apps["org.example.x86"];
    assert!(!x86.compatible);
    assert!(x86.reason.as_deref().unwrap_or("").contains("x86_64"));

    let too_new = apps["org.example.new"];
    assert!(!too_new.compatible);
    assert!(too_new.reason.as_deref().unwrap_or("").contains("API 33"));

    // Releases and details
    let mut parsed: Value = serde_json::from_slice(&sample_index()).unwrap();
    let signer = "d".repeat(64);
    for entry in parsed["packages"]["org.example.app"]
        .as_array_mut()
        .unwrap()
    {
        entry["signer"] = Value::String(signer.clone());
    }
    parsed["apps"][0]["authorName"] = json!("Ada");
    parsed["apps"][0]["sourceCode"] = json!("https://example.org/src");
    parsed["apps"][0]["antiFeatures"] = json!(["Ads", 3]);
    parsed["apps"][0]["localized"]["en-US"]["description"] =
        json!("<p>One &amp; two</p><ul><li>A</li></ul><script>x</script>");
    parsed["apps"][0]["localized"]["en-US"]["phoneScreenshots"] =
        json!(["1.png", "../escape.png", ".hidden.png"]);
    parsed["apps"][1]["sourceCode"] = json!("http://insecure.example/src");

    let detailed = build_catalog(&serde_json::to_vec(&parsed).unwrap(), crate::REPO).unwrap();
    let detailed_map: BTreeMap<_, _> = detailed
        .apps
        .iter()
        .map(|a| (a.package_name.as_str(), a))
        .collect();
    let d_app = detailed_map["org.example.app"];
    assert_eq!(
        d_app
            .releases
            .iter()
            .map(|r| r.version_code)
            .collect::<Vec<_>>(),
        vec![30, 20, 10]
    );
    assert!(detailed_map["org.example.x86"].releases.is_empty());
    assert_eq!(d_app.description, "One & two\n\n• A");
    assert_eq!(d_app.author_name.as_deref(), Some("Ada"));
    assert_eq!(
        d_app.source_code.as_deref(),
        Some("https://example.org/src")
    );
    assert_eq!(d_app.anti_features, vec!["Ads"]);
    assert_eq!(
        d_app.screenshots,
        vec!["https://f-droid.org/repo/org.example.app/en-US/phoneScreenshots/1.png"]
    );
    assert!(detailed_map["org.example.x86"].source_code.is_none());
    assert!(plain_text(&"x".repeat(5000), 4000).ends_with('…'));
}

#[test]
fn verify_apk_bytes_checks_sha256() {
    let payload = b"20";
    let good_hash = sha256_hex(payload);
    assert_eq!(verify_apk_bytes(payload, &good_hash).unwrap(), good_hash);

    let err = verify_apk_bytes(b"bad", &good_hash)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("does not match the signed index"),
        "unexpected error: {err}"
    );
    assert!(verify_apk_bytes(payload, "not-a-hash").is_err());
}

#[cfg(feature = "http")]
#[test]
fn fetch_guards_https_compatibility_and_sha256_cleanup() {
    use std::fs;
    use tempfile::TempDir;

    let err = crate::download_bytes("http://f-droid.org/repo/x.apk", 10)
        .unwrap_err()
        .to_string();
    assert!(err.contains("HTTPS"), "unexpected error: {err}");

    let temp = TempDir::new().unwrap();
    let cache = temp.path();
    let out = cache.join("apks");
    let catalog = build_catalog(&sample_index(), crate::REPO).unwrap();
    fs::write(
        cache.join("catalog.json"),
        serde_json::to_vec(&catalog).unwrap(),
    )
    .unwrap();

    let err = crate::fetch_apk(cache, "../evil", &out)
        .unwrap_err()
        .to_string();
    assert!(err.contains("Invalid package"), "unexpected error: {err}");

    let err = crate::fetch_apk(cache, "org.example.x86", &out)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("cannot run in Shiraz"),
        "unexpected error: {err}"
    );

    // Missing catalog
    let empty_dir = TempDir::new().unwrap();
    let err = crate::fetch_apk(empty_dir.path(), "org.example.app", &out)
        .unwrap_err()
        .to_string();
    assert!(err.contains("sync first"), "unexpected error: {err}");

    // finalize_verified_apk mismatch deletes temp file
    fs::create_dir_all(&out).unwrap();
    let tmp_bad = out.join(".download-bad");
    fs::write(&tmp_bad, b"bad").unwrap();
    let dst_bad = out.join("bad.apk");
    let err = crate::finalize_verified_apk(
        &tmp_bad,
        &dst_bad,
        &sha256_hex(b"bad"),
        &sha256_hex(b"20"),
        "bad.apk",
    )
    .unwrap_err()
    .to_string();
    assert!(
        err.contains("does not match the signed index"),
        "unexpected error: {err}"
    );
    assert!(!tmp_bad.exists());
    assert!(!dst_bad.exists());

    // finalize_verified_apk match atomically moves into place
    let tmp_ok = out.join(".download-ok");
    fs::write(&tmp_ok, b"20").unwrap();
    let dst_ok = out.join("ok.apk");
    let ok_hash = sha256_hex(b"20");
    crate::finalize_verified_apk(&tmp_ok, &dst_ok, &ok_hash, &ok_hash, "ok.apk").unwrap();
    assert!(!tmp_ok.exists());
    assert_eq!(fs::read(&dst_ok).unwrap(), b"20");
}

#[test]
fn plain_text_handles_multibyte_utf8_near_angle_brackets() {
    let got = plain_text("a<•bullet>b<script>x()</script>日本語•text<br/>end", 200);
    assert!(got.contains("日本語•text"), "got: {got:?}");
    assert!(!got.contains("x()"), "got: {got:?}");
    assert!(got.contains("end"), "got: {got:?}");
    // Also exercise multi-byte char crossing the 514-byte tag scan cutoff.
    let long = format!("<{}日本語•tail", "x".repeat(512));
    let long_got = plain_text(&long, 600);
    assert!(long_got.contains("日本語•tail"), "got: {long_got:?}");
}
