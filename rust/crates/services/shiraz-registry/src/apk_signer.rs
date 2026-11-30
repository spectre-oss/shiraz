// SPDX-License-Identifier: GPL-3.0-only
//! Genuine in-process APK Signature Scheme v1/v2/v3 certificate extraction and
//! content-digest verification for `PackageRegistry::enroll_with`.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use sha2::{Digest, Sha256 as Sha256Hasher, Sha384 as Sha384Hasher, Sha512 as Sha512Hasher};
use shiraz_types::Sha256;
use zip::ZipArchive;

use crate::enroll::{SignerVerifier, VerifiedApk};
use crate::error::{RegistryError, Result};
use crate::lease::{format_lower_hex, sha256_file_hex};

const BLOCK_MAGIC: &[u8; 16] = b"APK Sig Block 42";
const SCHEME_V2: u32 = 0x7109_871A;
const SCHEME_V3: u32 = 0xF053_68C0;
const SCHEME_V31: u32 = 0x1B93_AD61;
const ATTR_PROOF_OF_ROTATION: u32 = 0x3BA0_6F8C;
const MAX_EOCD_SEARCH: u64 = 0xFFFF + 22;
const MAX_SIGNING_BLOCK: u64 = 64 * 1024 * 1024;
const MAX_V1_BLOCK: u64 = 1024 * 1024;
const MAX_V1_MANIFEST: u64 = 16 * 1024 * 1024;
const MAX_V1_ENTRY: u64 = 256 * 1024 * 1024;
const MAX_SIGNERS: usize = 16;
const MAX_CERTIFICATES: usize = 16;
const MAX_DIGESTS: usize = 16;
const MAX_SIGNATURES: usize = 16;
const MAX_ADDITIONAL_ATTRIBUTES: usize = 64;
const MAX_BER_DEPTH: usize = 16;
const CHUNK_SIZE: usize = 1024 * 1024;
const MIN_RSA_BITS: usize = 1024;
const MAX_RSA_BITS: usize = 16_384;
const MAX_RSA_EXPONENT_BITS: usize = 64;
const OID_SIGNED_DATA: &str = "1.2.840.113549.1.7.2";
const OID_DATA: &str = "1.2.840.113549.1.7.1";
const OID_CONTENT_TYPE: &str = "1.2.840.113549.1.9.3";
const OID_MESSAGE_DIGEST: &str = "1.2.840.113549.1.9.4";
const OID_RSA_ENCRYPTION: &str = "1.2.840.113549.1.1.1";
const OID_SHA1_WITH_RSA: &str = "1.2.840.113549.1.1.5";
const OID_RSASSA_PSS: &str = "1.2.840.113549.1.1.10";
const OID_SHA256_WITH_RSA: &str = "1.2.840.113549.1.1.11";
const OID_SHA384_WITH_RSA: &str = "1.2.840.113549.1.1.12";
const OID_SHA512_WITH_RSA: &str = "1.2.840.113549.1.1.13";
const OID_EC_PUBLIC_KEY: &str = "1.2.840.10045.2.1";
const OID_CURVE_P256: &str = "1.2.840.10045.3.1.7";
const OID_CURVE_P384: &str = "1.3.132.0.34";
const OID_ECDSA_WITH_SHA1: &str = "1.2.840.10045.4.1";
const OID_ECDSA_WITH_SHA256: &str = "1.2.840.10045.4.3.2";
const OID_ECDSA_WITH_SHA384: &str = "1.2.840.10045.4.3.3";
const OID_ECDSA_WITH_SHA512: &str = "1.2.840.10045.4.3.4";
const OID_ED25519: &str = "1.3.101.112";
const OID_SHA1: &str = "1.3.14.3.2.26";
const OID_SHA256: &str = "2.16.840.1.101.3.4.2.1";
const OID_SHA384: &str = "2.16.840.1.101.3.4.2.2";
const OID_SHA512: &str = "2.16.840.1.101.3.4.2.3";
const OID_EXT_SKI: &str = "2.5.29.14";

const ALG_RSA_PSS_SHA256: u32 = 0x0101;
const ALG_RSA_PSS_SHA512: u32 = 0x0102;
const ALG_RSA_PKCS1_SHA256: u32 = 0x0103;
const ALG_RSA_PKCS1_SHA512: u32 = 0x0104;
const ALG_ECDSA_SHA256: u32 = 0x0201;
const ALG_ECDSA_SHA512: u32 = 0x0202;

// APK Signature Scheme v2/v3/v3.1 signature algorithm IDs using 1 MiB chunked SHA-256 / SHA-512.
fn content_digest_kind(alg_id: u32) -> Option<ChunkDigestKind> {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChunkDigestKind {
    Sha256,
    Sha512,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DigestKind {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

/// Verifier that checks APK Signature Scheme v2/v3 content digests and signer certificates
/// (or v1 JAR `META-INF` signatures + PKCS#7 certificates) in-process.
#[derive(Debug, Clone, Copy, Default)]
pub struct ApkSignerVerifier;

impl SignerVerifier for ApkSignerVerifier {
    fn verify_apk(&self, frozen_apk: &Path) -> Result<VerifiedApk> {
        let apk_hex = sha256_file_hex(frozen_apk)?;
        let apk_sha256 = Sha256::parse(&apk_hex)?;

        let mut file = File::open(frozen_apk)?;
        let mut raw_digests = verify_and_extract_signers(&mut file)?;
        raw_digests.sort();
        raw_digests.dedup();
        if raw_digests.is_empty() || raw_digests.len() > MAX_SIGNERS {
            return Err(RegistryError::Format(
                "APK must have 1..=16 verified signers".to_owned(),
            ));
        }
        let mut signers = Vec::with_capacity(raw_digests.len());
        for d in raw_digests {
            signers.push(Sha256::parse(&d)?);
        }
        Ok(VerifiedApk {
            apk_sha256,
            verified_signers_sha256: signers,
        })
    }
}

#[derive(Clone)]
struct Der<'a> {
    data: &'a [u8],
    start: usize,
    tag: u8,
    content: usize,
    content_end: usize,
    end: usize,
}

impl<'a> Der<'a> {
    fn parse_inner(
        data: &'a [u8],
        start: usize,
        allow_indefinite: bool,
        depth: usize,
    ) -> Result<Self> {
        if depth > 64 {
            return Err(RegistryError::Format(
                "DER nesting exceeds limit".to_owned(),
            ));
        }
        if start + 2 > data.len() {
            return Err(RegistryError::Format("Truncated DER element".to_owned()));
        }
        let tag = data[start];
        if (tag & 0x1F) == 0x1F {
            return Err(RegistryError::Format(
                "Unsupported DER high tag number".to_owned(),
            ));
        }
        let len_byte = data[start + 1];
        let mut at = start + 2;
        if (len_byte & 0x80) != 0 {
            let count = (len_byte & 0x7F) as usize;
            if count == 0 {
                if !allow_indefinite || (tag & 0x20) == 0 || depth >= MAX_BER_DEPTH {
                    return Err(RegistryError::Format("Unsupported DER length".to_owned()));
                }
                let mut cur = at;
                loop {
                    if cur + 2 > data.len() {
                        return Err(RegistryError::Format(
                            "Unterminated BER indefinite length element".to_owned(),
                        ));
                    }
                    if data[cur] == 0x00 && data[cur + 1] == 0x00 {
                        return Ok(Self {
                            data,
                            start,
                            tag,
                            content: at,
                            content_end: cur,
                            end: cur + 2,
                        });
                    }
                    let child = Self::parse_inner(data, cur, true, depth + 1)?;
                    cur = child.end;
                }
            }
            if count > 4 || at + count > data.len() {
                return Err(RegistryError::Format("Unsupported DER length".to_owned()));
            }
            if !allow_indefinite && data[at] == 0 {
                return Err(RegistryError::Format("Non-minimal DER length".to_owned()));
            }
            let mut val = 0usize;
            for &b in &data[at..at + count] {
                val = (val << 8) | usize::from(b);
            }
            if !allow_indefinite && val < 128 {
                return Err(RegistryError::Format("Non-minimal DER length".to_owned()));
            }
            at += count;
            let end = at
                .checked_add(val)
                .ok_or_else(|| RegistryError::Format("DER length overflow".to_owned()))?;
            if end > data.len() {
                return Err(RegistryError::Format(
                    "DER element exceeds its container".to_owned(),
                ));
            }
            return Ok(Self {
                data,
                start,
                tag,
                content: at,
                content_end: end,
                end,
            });
        }
        let length = usize::from(len_byte);
        let end = at
            .checked_add(length)
            .ok_or_else(|| RegistryError::Format("DER length overflow".to_owned()))?;
        if end > data.len() {
            return Err(RegistryError::Format(
                "DER element exceeds its container".to_owned(),
            ));
        }
        Ok(Self {
            data,
            start,
            tag,
            content: at,
            content_end: end,
            end,
        })
    }

    fn full(data: &'a [u8]) -> Result<Self> {
        let el = Self::parse_inner(data, 0, false, 0)?;
        if el.end != data.len() {
            return Err(RegistryError::Format(
                "Trailing bytes after DER element".to_owned(),
            ));
        }
        Ok(el)
    }

    fn full_ber(data: &'a [u8]) -> Result<Self> {
        let el = Self::parse_inner(data, 0, true, 0)?;
        if el.end != data.len() {
            return Err(RegistryError::Format(
                "Trailing bytes after DER element".to_owned(),
            ));
        }
        Ok(el)
    }

    fn raw(&self) -> &'a [u8] {
        &self.data[self.start..self.end]
    }

    fn value(&self) -> &'a [u8] {
        &self.data[self.content..self.content_end]
    }

    fn expect(self, tag: u8) -> Result<Self> {
        if self.tag != tag {
            return Err(RegistryError::Format(format!(
                "Unexpected DER tag 0x{:02x}, expected 0x{tag:02x}",
                self.tag
            )));
        }
        Ok(self)
    }

    fn children_strict(&self) -> Result<Vec<Self>> {
        self.children_inner(false, 0)
    }

    fn children_ber(&self) -> Result<Vec<Self>> {
        self.children_inner(true, 0)
    }

    fn children_inner(&self, allow_indefinite: bool, depth: usize) -> Result<Vec<Self>> {
        if (self.tag & 0x20) == 0 {
            return Err(RegistryError::Format(
                "DER element is not constructed".to_owned(),
            ));
        }
        let mut out = Vec::new();
        let mut at = self.content;
        while at < self.content_end {
            let child = Self::parse_inner(self.data, at, allow_indefinite, depth + 1)?;
            if child.end > self.content_end {
                return Err(RegistryError::Format(
                    "DER child exceeds its parent".to_owned(),
                ));
            }
            at = child.end;
            out.push(child);
        }
        Ok(out)
    }

    fn parse_oid(self) -> Result<String> {
        let raw = self.expect(0x06)?.value();
        if raw.is_empty() || (raw[raw.len() - 1] & 0x80) != 0 {
            return Err(RegistryError::Format(
                "Empty or malformed object identifier".to_owned(),
            ));
        }
        let mut parts = Vec::new();
        let mut value: u64 = 0;
        for &byte in raw {
            value = (value << 7) | u64::from(byte & 0x7F);
            if (byte & 0x80) == 0 {
                parts.push(value);
                value = 0;
            }
        }
        if parts.is_empty() {
            return Err(RegistryError::Format(
                "Malformed object identifier".to_owned(),
            ));
        }
        let first = (parts[0] / 40).min(2);
        let second = parts[0] - 40 * first;
        let mut out = format!("{first}.{second}");
        for p in &parts[1..] {
            out.push('.');
            out.push_str(&p.to_string());
        }
        Ok(out)
    }
}

fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for &chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (i, &word) in chunk.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(word);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDCu32),
                _ => (b ^ c ^ d, 0xCA62_C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BigUint {
    // Little-endian base-2^32 limbs, no trailing zero limbs.
    limbs: Vec<u32>,
}

impl BigUint {
    fn zero() -> Self {
        Self { limbs: Vec::new() }
    }

    fn one() -> Self {
        Self { limbs: vec![1] }
    }

    fn from_u64(val: u64) -> Self {
        if val == 0 {
            Self::zero()
        } else if val <= u64::from(u32::MAX) {
            Self {
                limbs: vec![val as u32],
            }
        } else {
            Self {
                limbs: vec![val as u32, (val >> 32) as u32],
            }
        }
    }

    fn trim(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    fn from_be_bytes(bytes: &[u8]) -> Self {
        let stripped = match bytes.iter().position(|&b| b != 0) {
            Some(pos) => &bytes[pos..],
            None => return Self { limbs: Vec::new() },
        };
        let mut limbs = Vec::with_capacity(stripped.len().div_ceil(4));
        let mut idx = stripped.len();
        while idx > 0 {
            let start = idx.saturating_sub(4);
            let mut val = 0u32;
            for &b in &stripped[start..idx] {
                val = (val << 8) | u32::from(b);
            }
            limbs.push(val);
            idx = start;
        }
        let mut out = Self { limbs };
        out.trim();
        out
    }

    fn from_le_bytes(bytes: &[u8]) -> Self {
        let mut limbs = Vec::with_capacity(bytes.len().div_ceil(4));
        for chunk in bytes.chunks(4) {
            let mut val = 0u32;
            for (i, &b) in chunk.iter().enumerate() {
                val |= u32::from(b) << (i * 8);
            }
            limbs.push(val);
        }
        let mut out = Self { limbs };
        out.trim();
        out
    }

    fn to_be_bytes_padded(&self, len: usize) -> Result<Vec<u8>> {
        let mut out = vec![0u8; len];
        for (limb_idx, &limb) in self.limbs.iter().enumerate() {
            let bytes = limb.to_be_bytes();
            for (byte_offset, &b) in bytes.iter().rev().enumerate() {
                let pos_from_end = limb_idx * 4 + byte_offset;
                if pos_from_end < len {
                    out[len - 1 - pos_from_end] = b;
                } else if b != 0 {
                    return Err(RegistryError::Format(
                        "Integer exceeds expected modulus byte length".to_owned(),
                    ));
                }
            }
        }
        Ok(out)
    }

    fn bit_len(&self) -> usize {
        let Some(&top) = self.limbs.last() else {
            return 0;
        };
        (self.limbs.len() - 1) * 32 + (32 - top.leading_zeros() as usize)
    }

    fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    fn is_odd(&self) -> bool {
        self.limbs.first().is_some_and(|&l| (l & 1) != 0)
    }

    fn ge_three(&self) -> bool {
        self.limbs.len() > 1 || self.limbs.first().is_some_and(|&l| l >= 3)
    }

    fn bit(&self, bit_idx: usize) -> bool {
        let word = bit_idx / 32;
        let offset = bit_idx % 32;
        self.limbs
            .get(word)
            .is_some_and(|&l| ((l >> offset) & 1) != 0)
    }

    fn cmp_val(&self, other: &Self) -> std::cmp::Ordering {
        if self.limbs.len() != other.limbs.len() {
            return self.limbs.len().cmp(&other.limbs.len());
        }
        for (&a, &b) in self.limbs.iter().rev().zip(other.limbs.iter().rev()) {
            if a != b {
                return a.cmp(&b);
            }
        }
        std::cmp::Ordering::Equal
    }

    fn add(&self, other: &Self) -> Self {
        let n = self.limbs.len().max(other.limbs.len());
        let mut out = Vec::with_capacity(n + 1);
        let mut carry = 0u64;
        for i in 0..n {
            let a = u64::from(self.limbs.get(i).copied().unwrap_or(0));
            let b = u64::from(other.limbs.get(i).copied().unwrap_or(0));
            let sum = a + b + carry;
            out.push(sum as u32);
            carry = sum >> 32;
        }
        if carry != 0 {
            out.push(carry as u32);
        }
        let mut res = Self { limbs: out };
        res.trim();
        res
    }

    fn sub(&self, other: &Self) -> Self {
        let mut out = Vec::with_capacity(self.limbs.len());
        let mut borrow = 0i64;
        for i in 0..self.limbs.len() {
            let a = i64::from(self.limbs[i]);
            let b = i64::from(other.limbs.get(i).copied().unwrap_or(0));
            let diff = a - b - borrow;
            if diff < 0 {
                out.push((diff + (1i64 << 32)) as u32);
                borrow = 1;
            } else {
                out.push(diff as u32);
                borrow = 0;
            }
        }
        let mut res = Self { limbs: out };
        res.trim();
        res
    }

    fn shr_bits(&self, bits: usize) -> Self {
        let word_shift = bits / 32;
        let bit_shift = bits % 32;
        if word_shift >= self.limbs.len() {
            return Self::zero();
        }
        let mut out = Vec::with_capacity(self.limbs.len() - word_shift);
        for i in word_shift..self.limbs.len() {
            let lo = self.limbs[i] >> bit_shift;
            let hi = if bit_shift > 0 && i + 1 < self.limbs.len() {
                self.limbs[i + 1] << (32 - bit_shift)
            } else {
                0
            };
            out.push(lo | hi);
        }
        let mut res = Self { limbs: out };
        res.trim();
        res
    }

    fn mul(&self, other: &Self) -> Self {
        if self.is_zero() || other.is_zero() {
            return Self { limbs: Vec::new() };
        }
        let mut out = vec![0u32; self.limbs.len() + other.limbs.len()];
        for (i, &a) in self.limbs.iter().enumerate() {
            let mut carry = 0u64;
            let a64 = u64::from(a);
            for (j, &b) in other.limbs.iter().enumerate() {
                let prod = a64 * u64::from(b) + u64::from(out[i + j]) + carry;
                out[i + j] = prod as u32;
                carry = prod >> 32;
            }
            out[i + other.limbs.len()] = out[i + other.limbs.len()].wrapping_add(carry as u32);
        }
        let mut res = Self { limbs: out };
        res.trim();
        res
    }

    fn cmp_shifted(&self, rhs: &Self, word_shift: usize, bit_shift: usize) -> std::cmp::Ordering {
        let rhs_top_words = rhs.limbs.len() + word_shift + usize::from(bit_shift > 0);
        let max_len = self.limbs.len().max(rhs_top_words);
        for idx in (0..max_len).rev() {
            let a = self.limbs.get(idx).copied().unwrap_or(0);
            let b = shifted_limb(&rhs.limbs, word_shift, bit_shift, idx);
            if a != b {
                return a.cmp(&b);
            }
        }
        std::cmp::Ordering::Equal
    }

    fn sub_shifted(&mut self, rhs: &Self, word_shift: usize, bit_shift: usize) {
        let mut borrow = 0i64;
        let max_len = self.limbs.len();
        for idx in word_shift..max_len {
            let a = i64::from(self.limbs[idx]);
            let b = i64::from(shifted_limb(&rhs.limbs, word_shift, bit_shift, idx));
            let diff = a - b - borrow;
            if diff < 0 {
                self.limbs[idx] = (diff + (1i64 << 32)) as u32;
                borrow = 1;
            } else {
                self.limbs[idx] = diff as u32;
                borrow = 0;
            }
        }
        self.trim();
    }

    fn rem(&self, modulus: &Self) -> Self {
        let mut rem = self.clone();
        let mod_bits = modulus.bit_len();
        if mod_bits == 0 {
            return rem;
        }
        while rem.cmp_val(modulus) != std::cmp::Ordering::Less {
            let rem_bits = rem.bit_len();
            let mut shift = rem_bits - mod_bits;
            if rem.cmp_shifted(modulus, shift / 32, shift % 32) == std::cmp::Ordering::Less {
                shift -= 1;
            }
            rem.sub_shifted(modulus, shift / 32, shift % 32);
        }
        rem
    }

    fn add_mod(&self, other: &Self, modulus: &Self) -> Self {
        let sum = self.rem(modulus).add(&other.rem(modulus));
        if sum.cmp_val(modulus) != std::cmp::Ordering::Less {
            sum.sub(modulus)
        } else {
            sum
        }
    }

    fn sub_mod(&self, other: &Self, modulus: &Self) -> Self {
        let a = self.rem(modulus);
        let b = other.rem(modulus);
        if a.cmp_val(&b) != std::cmp::Ordering::Less {
            a.sub(&b)
        } else {
            a.add(modulus).sub(&b)
        }
    }

    fn mul_mod(&self, other: &Self, modulus: &Self) -> Self {
        self.mul(other).rem(modulus)
    }

    fn modpow(&self, exp: &Self, modulus: &Self) -> Self {
        let mut base = self.rem(modulus);
        let mut result = Self { limbs: vec![1] }.rem(modulus);
        let exp_bits = exp.bit_len();
        for bit_idx in 0..exp_bits {
            if exp.bit(bit_idx) {
                result = result.mul(&base).rem(modulus);
            }
            if bit_idx + 1 < exp_bits {
                base = base.mul(&base).rem(modulus);
            }
        }
        result
    }

    fn mod_inv_prime(&self, prime: &Self) -> Option<Self> {
        let a = self.rem(prime);
        if a.is_zero() || !prime.ge_three() {
            return None;
        }
        let exp = prime.sub(&Self::from_u64(2));
        Some(a.modpow(&exp, prime))
    }
}

#[inline]
fn shifted_limb(limbs: &[u32], word_shift: usize, bit_shift: usize, idx: usize) -> u32 {
    if idx < word_shift {
        return 0;
    }
    let j = idx - word_shift;
    let lo = limbs.get(j).copied().unwrap_or(0) << bit_shift;
    let hi = if bit_shift > 0 && j > 0 {
        limbs.get(j - 1).copied().unwrap_or(0) >> (32 - bit_shift)
    } else {
        0
    };
    lo | hi
}

fn parse_der_positive_uint(el: Der<'_>) -> Result<BigUint> {
    let raw = el.expect(0x02)?.value();
    if raw.is_empty() || (raw[0] & 0x80) != 0 {
        return Err(RegistryError::Format(
            "Invalid or negative DER RSA integer".to_owned(),
        ));
    }
    if raw.len() > 1 && raw[0] == 0x00 && (raw[1] & 0x80) == 0 {
        return Err(RegistryError::Format(
            "Non-minimal DER RSA integer encoding".to_owned(),
        ));
    }
    Ok(BigUint::from_be_bytes(raw))
}

#[derive(Debug, Clone)]
struct RsaPublicKey {
    n: BigUint,
    e: BigUint,
    n_bits: usize,
    k_bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EcCurve {
    P256,
    P384,
}

#[derive(Debug, Clone)]
struct EcPublicKey {
    curve: EcCurve,
    x: BigUint,
    y: BigUint,
}

#[derive(Debug, Clone)]
enum SigningPublicKey {
    Rsa(RsaPublicKey),
    Ecdsa(EcPublicKey),
    Ed25519([u8; 32]),
}

struct EcCurveParams {
    p: BigUint,
    b: BigUint,
    n: BigUint,
    gx: BigUint,
    gy: BigUint,
}

impl EcCurve {
    fn coord_len(self) -> usize {
        match self {
            Self::P256 => 32,
            Self::P384 => 48,
        }
    }

    fn params(self) -> EcCurveParams {
        match self {
            Self::P256 => EcCurveParams {
                p: BigUint::from_be_bytes(&[
                    0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
                    0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
                ]),
                b: BigUint::from_be_bytes(&[
                    0x5a, 0xc6, 0x35, 0xd8, 0xaa, 0x3a, 0x93, 0xe7, 0xb3, 0xeb, 0xbd, 0x55, 0x76,
                    0x98, 0x86, 0xbc, 0x65, 0x1d, 0x06, 0xb0, 0xcc, 0x53, 0xb0, 0xf6, 0x3b, 0xce,
                    0x3c, 0x3e, 0x27, 0xd2, 0x60, 0x4b,
                ]),
                n: BigUint::from_be_bytes(&[
                    0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff, 0xff,
                    0xff, 0xff, 0xff, 0xbc, 0xe6, 0xfa, 0xad, 0xa7, 0x17, 0x9e, 0x84, 0xf3, 0xb9,
                    0xca, 0xc2, 0xfc, 0x63, 0x25, 0x51,
                ]),
                gx: BigUint::from_be_bytes(&[
                    0x6b, 0x17, 0xd1, 0xf2, 0xe1, 0x2c, 0x42, 0x47, 0xf8, 0xbc, 0xe6, 0xe5, 0x63,
                    0xa4, 0x40, 0xf2, 0x77, 0x03, 0x7d, 0x81, 0x2d, 0xeb, 0x33, 0xa0, 0xf4, 0xa1,
                    0x39, 0x45, 0xd8, 0x98, 0xc2, 0x96,
                ]),
                gy: BigUint::from_be_bytes(&[
                    0x4f, 0xe3, 0x42, 0xe2, 0xfe, 0x1a, 0x7f, 0x9b, 0x8e, 0xe7, 0xeb, 0x4a, 0x7c,
                    0x0f, 0x9e, 0x16, 0x2b, 0xce, 0x33, 0x57, 0x6b, 0x31, 0x5e, 0xce, 0xcb, 0xb6,
                    0x40, 0x68, 0x37, 0xbf, 0x51, 0xf5,
                ]),
            },
            Self::P384 => EcCurveParams {
                p: BigUint::from_be_bytes(&[
                    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
                    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
                    0xff, 0xff, 0xff, 0xff, 0xff, 0xfe, 0xff, 0xff, 0xff, 0xff, 0x00, 0x00, 0x00,
                    0x00, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff, 0xff, 0xff,
                ]),
                b: BigUint::from_be_bytes(&[
                    0xb3, 0x31, 0x2f, 0xa7, 0xe2, 0x3e, 0xe7, 0xe4, 0x98, 0x8e, 0x05, 0x6b, 0xe3,
                    0xf8, 0x2d, 0x19, 0x18, 0x1d, 0x9c, 0x6e, 0xfe, 0x81, 0x41, 0x12, 0x03, 0x14,
                    0x08, 0x8f, 0x50, 0x13, 0x87, 0x5a, 0xc6, 0x56, 0x39, 0x8d, 0x8a, 0x2e, 0xd1,
                    0x9d, 0x2a, 0x85, 0xc8, 0xed, 0xd3, 0xec, 0x2a, 0xef,
                ]),
                n: BigUint::from_be_bytes(&[
                    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
                    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xc7, 0x63,
                    0x4d, 0x81, 0xf4, 0x37, 0x2d, 0xdf, 0x58, 0x1a, 0x0d, 0xb2, 0x48, 0xb0, 0xa7,
                    0x7a, 0xec, 0xec, 0x19, 0x6a, 0xcc, 0xc5, 0x29, 0x73,
                ]),
                gx: BigUint::from_be_bytes(&[
                    0xaa, 0x87, 0xca, 0x22, 0xbe, 0x8b, 0x05, 0x37, 0x8e, 0xb1, 0xc7, 0x1e, 0xf3,
                    0x20, 0xad, 0x74, 0x6e, 0x1d, 0x3b, 0x62, 0x8b, 0xa7, 0x9b, 0x98, 0x59, 0xf7,
                    0x41, 0xe0, 0x82, 0x54, 0x2a, 0x38, 0x55, 0x02, 0xf2, 0x5d, 0xbf, 0x55, 0x29,
                    0x6c, 0x3a, 0x54, 0x5e, 0x38, 0x72, 0x76, 0x0a, 0xb7,
                ]),
                gy: BigUint::from_be_bytes(&[
                    0x36, 0x17, 0xde, 0x4a, 0x96, 0x26, 0x2c, 0x6f, 0x5d, 0x9e, 0x98, 0xbf, 0x92,
                    0x92, 0xdc, 0x29, 0xf8, 0xf4, 0x1d, 0xbd, 0x28, 0x9a, 0x14, 0x7c, 0xe9, 0xda,
                    0x31, 0x13, 0xb5, 0xf0, 0xb8, 0xc0, 0x0a, 0x60, 0xb1, 0xce, 0x1d, 0x7e, 0x81,
                    0x9d, 0x7a, 0x43, 0x1d, 0x7c, 0x90, 0xea, 0x0e, 0x5f,
                ]),
            },
        }
    }
}

#[derive(Clone)]
enum EcJacPoint {
    Infinity,
    Point {
        x: BigUint,
        y: BigUint,
        z: BigUint,
    },
}

fn ec_is_on_curve(curve: &EcCurveParams, x: &BigUint, y: &BigUint) -> bool {
    if x.cmp_val(&curve.p) != std::cmp::Ordering::Less
        || y.cmp_val(&curve.p) != std::cmp::Ordering::Less
    {
        return false;
    }
    let lhs = y.mul_mod(y, &curve.p);
    let x3 = x.mul_mod(x, &curve.p).mul_mod(x, &curve.p);
    let three_x = BigUint::from_u64(3).mul_mod(x, &curve.p);
    let rhs = x3.sub_mod(&three_x, &curve.p).add_mod(&curve.b, &curve.p);
    lhs == rhs
}

fn ec_point_double(pt: &EcJacPoint, curve: &EcCurveParams) -> EcJacPoint {
    let EcJacPoint::Point { x, y, z } = pt else {
        return EcJacPoint::Infinity;
    };
    if y.is_zero() || z.is_zero() {
        return EcJacPoint::Infinity;
    }
    let p = &curve.p;
    let delta = z.mul_mod(z, p);
    let gamma = y.mul_mod(y, p);
    let beta = x.mul_mod(&gamma, p);
    let x_minus_d = x.sub_mod(&delta, p);
    let x_plus_d = x.add_mod(&delta, p);
    let alpha = BigUint::from_u64(3)
        .mul_mod(&x_minus_d, p)
        .mul_mod(&x_plus_d, p);
    let two_beta = beta.add_mod(&beta, p);
    let four_beta = two_beta.add_mod(&two_beta, p);
    let eight_beta = four_beta.add_mod(&four_beta, p);
    let x3 = alpha.mul_mod(&alpha, p).sub_mod(&eight_beta, p);
    let y_plus_z = y.add_mod(z, p);
    let z3 = y_plus_z
        .mul_mod(&y_plus_z, p)
        .sub_mod(&gamma, p)
        .sub_mod(&delta, p);
    if z3.is_zero() {
        return EcJacPoint::Infinity;
    }
    let gamma_sq = gamma.mul_mod(&gamma, p);
    let two_gs = gamma_sq.add_mod(&gamma_sq, p);
    let four_gs = two_gs.add_mod(&two_gs, p);
    let eight_gs = four_gs.add_mod(&four_gs, p);
    let y3 = alpha
        .mul_mod(&four_beta.sub_mod(&x3, p), p)
        .sub_mod(&eight_gs, p);
    EcJacPoint::Point {
        x: x3,
        y: y3,
        z: z3,
    }
}

fn ec_point_add(p1: &EcJacPoint, p2: &EcJacPoint, curve: &EcCurveParams) -> EcJacPoint {
    let EcJacPoint::Point {
        x: x1,
        y: y1,
        z: z1,
    } = p1
    else {
        return p2.clone();
    };
    let EcJacPoint::Point {
        x: x2,
        y: y2,
        z: z2,
    } = p2
    else {
        return p1.clone();
    };
    let p = &curve.p;
    let z1z1 = z1.mul_mod(z1, p);
    let z2z2 = z2.mul_mod(z2, p);
    let u1 = x1.mul_mod(&z2z2, p);
    let u2 = x2.mul_mod(&z1z1, p);
    let s1 = y1.mul_mod(z2, p).mul_mod(&z2z2, p);
    let s2 = y2.mul_mod(z1, p).mul_mod(&z1z1, p);
    if u1 == u2 {
        if s1 == s2 {
            return ec_point_double(p1, curve);
        }
        return EcJacPoint::Infinity;
    }
    let h = u2.sub_mod(&u1, p);
    let r = s2.sub_mod(&s1, p);
    let h2 = h.add_mod(&h, p);
    let i = h2.mul_mod(&h2, p);
    let j = h.mul_mod(&i, p);
    let r2 = r.add_mod(&r, p);
    let v = u1.mul_mod(&i, p);
    let two_v = v.add_mod(&v, p);
    let x3 = r2.mul_mod(&r2, p).sub_mod(&j, p).sub_mod(&two_v, p);
    let s1_j = s1.mul_mod(&j, p);
    let two_s1_j = s1_j.add_mod(&s1_j, p);
    let y3 = r2.mul_mod(&v.sub_mod(&x3, p), p).sub_mod(&two_s1_j, p);
    let z1_plus_z2 = z1.add_mod(z2, p);
    let z3 = z1_plus_z2
        .mul_mod(&z1_plus_z2, p)
        .sub_mod(&z1z1, p)
        .sub_mod(&z2z2, p)
        .mul_mod(&h, p);
    if z3.is_zero() {
        EcJacPoint::Infinity
    } else {
        EcJacPoint::Point {
            x: x3,
            y: y3,
            z: z3,
        }
    }
}

fn ec_shamir_mul(
    curve: &EcCurveParams,
    u1: &BigUint,
    u2: &BigUint,
    qx: &BigUint,
    qy: &BigUint,
) -> EcJacPoint {
    let g_pt = EcJacPoint::Point {
        x: curve.gx.clone(),
        y: curve.gy.clone(),
        z: BigUint::one(),
    };
    let q_pt = EcJacPoint::Point {
        x: qx.clone(),
        y: qy.clone(),
        z: BigUint::one(),
    };
    let gpq_pt = ec_point_add(&g_pt, &q_pt, curve);
    let max_bits = u1.bit_len().max(u2.bit_len());
    let mut acc = EcJacPoint::Infinity;
    for idx in (0..max_bits).rev() {
        acc = ec_point_double(&acc, curve);
        match (u1.bit(idx), u2.bit(idx)) {
            (false, false) => {}
            (true, false) => acc = ec_point_add(&acc, &g_pt, curve),
            (false, true) => acc = ec_point_add(&acc, &q_pt, curve),
            (true, true) => acc = ec_point_add(&acc, &gpq_pt, curve),
        }
    }
    acc
}

fn hash_for_digest_kind(kind: DigestKind, msg: &[u8]) -> Vec<u8> {
    match kind {
        DigestKind::Sha1 => sha1_digest(msg).to_vec(),
        DigestKind::Sha256 => Sha256Hasher::digest(msg).to_vec(),
        DigestKind::Sha384 => Sha384Hasher::digest(msg).to_vec(),
        DigestKind::Sha512 => Sha512Hasher::digest(msg).to_vec(),
    }
}

fn verify_ecdsa_digest(key: &EcPublicKey, digest: &[u8], sig_der: &[u8]) -> Result<()> {
    let seq = Der::full(sig_der)?.expect(0x30)?.children_strict()?;
    if seq.len() != 2 {
        return Err(RegistryError::Format(
            "Malformed DER ECDSA signature".to_owned(),
        ));
    }
    let r = parse_der_positive_uint(seq[0].clone())?;
    let s = parse_der_positive_uint(seq[1].clone())?;
    let curve = key.curve.params();
    if r.is_zero()
        || s.is_zero()
        || r.cmp_val(&curve.n) != std::cmp::Ordering::Less
        || s.cmp_val(&curve.n) != std::cmp::Ordering::Less
    {
        return Err(RegistryError::Format(
            "ECDSA signature scalars out of curve order range".to_owned(),
        ));
    }
    let n_bits = curve.n.bit_len();
    let d_bits = digest.len().saturating_mul(8);
    let mut z = BigUint::from_be_bytes(digest);
    if d_bits > n_bits {
        z = z.shr_bits(d_bits - n_bits);
    }
    let z = z.rem(&curve.n);
    let w = s.mod_inv_prime(&curve.n).ok_or_else(|| {
        RegistryError::Format("ECDSA signature scalar is not invertible".to_owned())
    })?;
    let u1 = z.mul_mod(&w, &curve.n);
    let u2 = r.mul_mod(&w, &curve.n);
    let r_pt = ec_shamir_mul(&curve, &u1, &u2, &key.x, &key.y);
    let EcJacPoint::Point {
        x: rx_proj,
        z: rz_proj,
        ..
    } = r_pt
    else {
        return Err(RegistryError::Format(
            "APK ECDSA signature verification failed (point at infinity)".to_owned(),
        ));
    };
    let rz_sq = rz_proj.mul_mod(&rz_proj, &curve.p);
    let rz_sq_inv = rz_sq.mod_inv_prime(&curve.p).ok_or_else(|| {
        RegistryError::Format("APK ECDSA signature verification failed".to_owned())
    })?;
    let rx_affine = rx_proj.mul_mod(&rz_sq_inv, &curve.p);
    if rx_affine.rem(&curve.n) != r {
        return Err(RegistryError::Format(
            "APK ECDSA signature verification failed".to_owned(),
        ));
    }
    Ok(())
}

fn verify_ecdsa(key: &EcPublicKey, kind: DigestKind, msg: &[u8], sig_der: &[u8]) -> Result<()> {
    let digest = hash_for_digest_kind(kind, msg);
    verify_ecdsa_digest(key, &digest, sig_der)
}

struct Ed25519Curve {
    p: BigUint,
    l: BigUint,
    d: BigUint,
    two_d: BigUint,
    sqrt_m1: BigUint,
    p_minus_5_div_8: BigUint,
    bx: BigUint,
    by: BigUint,
}

#[derive(Clone)]
struct EdPoint {
    x: BigUint,
    y: BigUint,
    z: BigUint,
    t: BigUint,
}

fn ed25519_curve() -> Ed25519Curve {
    let p = BigUint::from_be_bytes(&[
        0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff, 0xed,
    ]);
    let l = BigUint::from_be_bytes(&[
        0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x14, 0xde, 0xf9, 0xde, 0xa2, 0xf7, 0x9c, 0xd6, 0x58, 0x12, 0x63, 0x1a, 0x5c, 0xf5,
        0xd3, 0xed,
    ]);
    let d = BigUint::from_be_bytes(&[
        0x52, 0x03, 0x6c, 0xee, 0x2b, 0x6f, 0xfe, 0x73, 0x8c, 0xc7, 0x40, 0x79, 0x77, 0x79, 0xe8,
        0x98, 0x00, 0x70, 0x0a, 0x4d, 0x41, 0x41, 0xd8, 0xab, 0x75, 0xeb, 0x4d, 0xca, 0x13, 0x59,
        0x78, 0xa3,
    ]);
    let two_d = d.add_mod(&d, &p);
    let sqrt_m1 = BigUint::from_be_bytes(&[
        0x2b, 0x83, 0x24, 0x80, 0x4f, 0xc1, 0xdf, 0x0b, 0x2b, 0x4d, 0x00, 0x99, 0x3d, 0xfb, 0xd7,
        0xa7, 0x2f, 0x43, 0x18, 0x06, 0xad, 0x2f, 0xe4, 0x78, 0xc4, 0xee, 0x1b, 0x27, 0x4a, 0x0e,
        0xa0, 0xb0,
    ]);
    // (p - 5) / 8 = 2^252 - 3
    let p_minus_5_div_8 = p.sub(&BigUint::from_u64(5)).shr_bits(3);
    let bx = BigUint::from_be_bytes(&[
        0x21, 0x69, 0x36, 0xd3, 0xcd, 0x6e, 0x53, 0xfe, 0xc0, 0xa4, 0xe2, 0x31, 0xfd, 0xd6, 0xdc,
        0x5c, 0x69, 0x2c, 0xc7, 0x60, 0x95, 0x25, 0xa7, 0xb2, 0xc9, 0x56, 0x2d, 0x60, 0x8f, 0x25,
        0xd5, 0x1a,
    ]);
    let by = BigUint::from_be_bytes(&[
        0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
        0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66, 0x66,
        0x66, 0x58,
    ]);
    Ed25519Curve {
        p,
        l,
        d,
        two_d,
        sqrt_m1,
        p_minus_5_div_8,
        bx,
        by,
    }
}

fn ed_decode_point(curve: &Ed25519Curve, enc: &[u8; 32]) -> Result<EdPoint> {
    let p = &curve.p;
    let mut y_bytes = *enc;
    let sign_bit = (y_bytes[31] >> 7) & 1;
    y_bytes[31] &= 0x7F;
    let y = BigUint::from_le_bytes(&y_bytes);
    if y.cmp_val(p) != std::cmp::Ordering::Less {
        return Err(RegistryError::Format(
            "Ed25519 point y-coordinate is non-canonical".to_owned(),
        ));
    }
    let y2 = y.mul_mod(&y, p);
    let u = y2.sub_mod(&BigUint::one(), p);
    let v = curve.d.mul_mod(&y2, p).add_mod(&BigUint::one(), p);
    let v3 = v.mul_mod(&v, p).mul_mod(&v, p);
    let v7 = v3.mul_mod(&v3, p).mul_mod(&v, p);
    let uv7 = u.mul_mod(&v7, p);
    let mut x = u
        .mul_mod(&v3, p)
        .mul_mod(&uv7.modpow(&curve.p_minus_5_div_8, p), p);
    let vx2 = v.mul_mod(&x, p).mul_mod(&x, p);
    if vx2 != u {
        let neg_u = p.sub(&u).rem(p);
        if vx2 == neg_u {
            x = x.mul_mod(&curve.sqrt_m1, p);
        } else {
            return Err(RegistryError::Format(
                "Ed25519 compressed point is not on curve".to_owned(),
            ));
        }
    }
    if x.is_zero() && sign_bit == 1 {
        return Err(RegistryError::Format(
            "Ed25519 point has invalid negative zero x-coordinate".to_owned(),
        ));
    }
    if u8::from(x.is_odd()) != sign_bit && !x.is_zero() {
        x = p.sub(&x);
    }
    let t = x.mul_mod(&y, p);
    Ok(EdPoint {
        x,
        y,
        z: BigUint::one(),
        t,
    })
}

fn ed_add(p1: &EdPoint, p2: &EdPoint, curve: &Ed25519Curve) -> EdPoint {
    let p = &curve.p;
    let a = p1.y.sub_mod(&p1.x, p).mul_mod(&p2.y.sub_mod(&p2.x, p), p);
    let b = p1.y.add_mod(&p1.x, p).mul_mod(&p2.y.add_mod(&p2.x, p), p);
    let c = p1.t.mul_mod(&curve.two_d, p).mul_mod(&p2.t, p);
    let d_term = p1.z.add_mod(&p1.z, p).mul_mod(&p2.z, p);
    let e = b.sub_mod(&a, p);
    let f = d_term.sub_mod(&c, p);
    let g = d_term.add_mod(&c, p);
    let h = b.add_mod(&a, p);
    EdPoint {
        x: e.mul_mod(&f, p),
        y: g.mul_mod(&h, p),
        t: e.mul_mod(&h, p),
        z: f.mul_mod(&g, p),
    }
}

fn ed_neg(pt: &EdPoint, curve: &Ed25519Curve) -> EdPoint {
    let p = &curve.p;
    EdPoint {
        x: if pt.x.is_zero() {
            BigUint::zero()
        } else {
            p.sub(&pt.x)
        },
        y: pt.y.clone(),
        z: pt.z.clone(),
        t: if pt.t.is_zero() {
            BigUint::zero()
        } else {
            p.sub(&pt.t)
        },
    }
}

fn ed_scalar_mul(pt: &EdPoint, scalar: &BigUint, curve: &Ed25519Curve) -> EdPoint {
    let mut acc = EdPoint {
        x: BigUint::zero(),
        y: BigUint::one(),
        z: BigUint::one(),
        t: BigUint::zero(),
    };
    for idx in (0..scalar.bit_len()).rev() {
        acc = ed_add(&acc, &acc, curve);
        if scalar.bit(idx) {
            acc = ed_add(&acc, pt, curve);
        }
    }
    acc
}

fn verify_ed25519(pubkey: &[u8; 32], msg: &[u8], sig: &[u8]) -> Result<()> {
    if sig.len() != 64 {
        return Err(RegistryError::Format(
            "Ed25519 signature must be 64 bytes".to_owned(),
        ));
    }
    let curve = ed25519_curve();
    let a_pt = ed_decode_point(&curve, pubkey)?;
    let r_bytes: [u8; 32] = sig[..32]
        .try_into()
        .map_err(|_| RegistryError::Format("Invalid Ed25519 R component".to_owned()))?;
    let s = BigUint::from_le_bytes(&sig[32..64]);
    if s.cmp_val(&curve.l) != std::cmp::Ordering::Less {
        return Err(RegistryError::Format(
            "Ed25519 signature S scalar is non-canonical".to_owned(),
        ));
    }
    let r_pt = ed_decode_point(&curve, &r_bytes)?;
    let mut h = Sha512Hasher::new();
    h.update(r_bytes);
    h.update(pubkey);
    h.update(msg);
    let digest = h.finalize();
    let k = BigUint::from_le_bytes(&digest).rem(&curve.l);

    let b_pt = EdPoint {
        x: curve.bx.clone(),
        y: curve.by.clone(),
        z: BigUint::one(),
        t: curve.bx.mul_mod(&curve.by, &curve.p),
    };
    let sb = ed_scalar_mul(&b_pt, &s, &curve);
    let ka = ed_scalar_mul(&a_pt, &k, &curve);
    let r_neg = ed_neg(&r_pt, &curve);
    let ka_neg = ed_neg(&ka, &curve);
    let mut diff = ed_add(&sb, &r_neg, &curve);
    diff = ed_add(&diff, &ka_neg, &curve);
    for _ in 0..3 {
        diff = ed_add(&diff, &diff, &curve);
    }
    if diff.z.is_zero() || !diff.x.is_zero() || diff.y != diff.z {
        return Err(RegistryError::Format(
            "APK Ed25519 signature verification failed".to_owned(),
        ));
    }
    Ok(())
}

fn parse_signing_spki(spki_der: &[u8]) -> Result<SigningPublicKey> {
    let seq = Der::full(spki_der)?.expect(0x30)?.children_strict()?;
    if seq.len() != 2 {
        return Err(RegistryError::Format(
            "Malformed SubjectPublicKeyInfo".to_owned(),
        ));
    }
    let alg_seq = seq[0].clone().expect(0x30)?.children_strict()?;
    if alg_seq.is_empty() {
        return Err(RegistryError::Format(
            "Malformed SubjectPublicKeyInfo algorithm".to_owned(),
        ));
    }
    let alg_oid = alg_seq[0].clone().parse_oid()?;
    let bits = seq[1].clone().expect(0x03)?.value();
    if bits.is_empty() || bits[0] != 0 {
        return Err(RegistryError::Format(
            "Malformed SubjectPublicKeyInfo BIT STRING".to_owned(),
        ));
    }
    let raw_key = &bits[1..];
    match alg_oid.as_str() {
        OID_RSA_ENCRYPTION | OID_RSASSA_PSS => {
            let rsa_seq = Der::full(raw_key)?.expect(0x30)?.children_strict()?;
            if rsa_seq.len() != 2 {
                return Err(RegistryError::Format("Malformed RSA public key".to_owned()));
            }
            let n = parse_der_positive_uint(rsa_seq[0].clone())?;
            let e = parse_der_positive_uint(rsa_seq[1].clone())?;
            let n_bits = n.bit_len();
            let e_bits = e.bit_len();
            if !(MIN_RSA_BITS..=MAX_RSA_BITS).contains(&n_bits)
                || !n.is_odd()
                || !e.ge_three()
                || !e.is_odd()
            {
                return Err(RegistryError::Format(
                    "APK RSA public key is invalid or below 1024-bit minimum".to_owned(),
                ));
            }
            if e_bits > MAX_RSA_EXPONENT_BITS {
                return Err(RegistryError::Format(format!(
                    "APK RSA public exponent exceeds {MAX_RSA_EXPONENT_BITS}-bit limit ({e_bits} bits)"
                )));
            }
            let k_bytes = n_bits.div_ceil(8);
            Ok(SigningPublicKey::Rsa(RsaPublicKey {
                n,
                e,
                n_bits,
                k_bytes,
            }))
        }
        OID_EC_PUBLIC_KEY => {
            if alg_seq.len() != 2 {
                return Err(RegistryError::Format(
                    "EC SubjectPublicKeyInfo missing curve parameter".to_owned(),
                ));
            }
            let curve_oid = alg_seq[1].clone().parse_oid()?;
            let curve = match curve_oid.as_str() {
                OID_CURVE_P256 => EcCurve::P256,
                OID_CURVE_P384 => EcCurve::P384,
                _ => {
                    return Err(RegistryError::Format(format!(
                        "Unsupported EC curve OID: {curve_oid}"
                    )));
                }
            };
            let coord_len = curve.coord_len();
            if raw_key.len() != 1 + 2 * coord_len || raw_key[0] != 0x04 {
                return Err(RegistryError::Format(
                    "EC public key must be an uncompressed SEC1 point".to_owned(),
                ));
            }
            let x = BigUint::from_be_bytes(&raw_key[1..1 + coord_len]);
            let y = BigUint::from_be_bytes(&raw_key[1 + coord_len..]);
            let params = curve.params();
            if !ec_is_on_curve(&params, &x, &y) {
                return Err(RegistryError::Format(
                    "EC public key point is not on curve".to_owned(),
                ));
            }
            Ok(SigningPublicKey::Ecdsa(EcPublicKey { curve, x, y }))
        }
        OID_ED25519 => {
            if alg_seq.len() > 1
                && (alg_seq.len() != 2 || alg_seq[1].tag != 0x05 || !alg_seq[1].value().is_empty())
            {
                return Err(RegistryError::Format(
                    "Invalid Ed25519 SubjectPublicKeyInfo parameters".to_owned(),
                ));
            }
            let key_bytes: [u8; 32] = raw_key.try_into().map_err(|_| {
                RegistryError::Format("Ed25519 public key must be 32 bytes".to_owned())
            })?;
            let curve = ed25519_curve();
            let _ = ed_decode_point(&curve, &key_bytes)?;
            Ok(SigningPublicKey::Ed25519(key_bytes))
        }
        _ => Err(RegistryError::Format(format!(
            "Unsupported APK signing public key algorithm: {alg_oid}"
        ))),
    }
}

struct CertInfo<'a> {
    raw: &'a [u8],
    serial_raw: &'a [u8],
    issuer_raw: &'a [u8],
    spki_raw: &'a [u8],
    ski: Option<Vec<u8>>,
    pub_key: SigningPublicKey,
}

fn extract_cert_info(cert_der: &[u8]) -> Result<CertInfo<'_>> {
    let outer = Der::full(cert_der)?.expect(0x30)?;
    let cert_raw = outer.raw();
    let cert_children = outer.children_strict()?;
    if cert_children.len() != 3 {
        return Err(RegistryError::Format(
            "Malformed X.509 certificate".to_owned(),
        ));
    }
    let tbs = cert_children[0].clone().expect(0x30)?.children_strict()?;
    let idx = usize::from(tbs.first().is_some_and(|f| f.tag == 0xA0));
    if tbs.len() < idx + 6 {
        return Err(RegistryError::Format(
            "Malformed X.509 TBSCertificate".to_owned(),
        ));
    }
    let serial_raw = tbs[idx].clone().expect(0x02)?.raw();
    let _sig_alg = tbs[idx + 1].clone().expect(0x30)?;
    let issuer_raw = tbs[idx + 2].clone().expect(0x30)?.raw();
    let _validity = tbs[idx + 3].clone().expect(0x30)?;
    let _subject = tbs[idx + 4].clone().expect(0x30)?;
    let spki_raw = tbs[idx + 5].clone().expect(0x30)?.raw();
    let pub_key = parse_signing_spki(spki_raw)?;

    let mut ski: Option<Vec<u8>> = None;
    for field in &tbs[idx + 6..] {
        if field.tag == 0xA3 {
            let exts_seq = field.children_strict()?;
            if let Some(exts) = exts_seq.first() {
                for ext in exts.clone().expect(0x30)?.children_strict()? {
                    let ext_parts = ext.expect(0x30)?.children_strict()?;
                    if ext_parts.len() >= 2 && ext_parts[0].clone().parse_oid()? == OID_EXT_SKI {
                        let oct = ext_parts
                            .last()
                            .ok_or_else(|| RegistryError::Format("Malformed SKI ext".to_owned()))?
                            .clone()
                            .expect(0x04)?
                            .value();
                        let ski_oct = Der::full(oct)?.expect(0x04)?.value().to_vec();
                        ski = Some(ski_oct);
                    }
                }
            }
        }
    }

    Ok(CertInfo {
        raw: cert_raw,
        serial_raw,
        issuer_raw,
        spki_raw,
        ski,
        pub_key,
    })
}

fn digest_message_pkcs1(kind: DigestKind, msg: &[u8]) -> (&'static [u8], Vec<u8>) {
    // DER DigestInfo prefixes per RFC 8017 §9.2.
    const SHA1_PREFIX: &[u8] = &[
        0x30, 0x21, 0x30, 0x09, 0x06, 0x05, 0x2B, 0x0E, 0x03, 0x02, 0x1A, 0x05, 0x00, 0x04, 0x14,
    ];
    const SHA256_PREFIX: &[u8] = &[
        0x30, 0x31, 0x30, 0x0D, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01,
        0x05, 0x00, 0x04, 0x20,
    ];
    const SHA384_PREFIX: &[u8] = &[
        0x30, 0x41, 0x30, 0x0D, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02,
        0x05, 0x00, 0x04, 0x30,
    ];
    const SHA512_PREFIX: &[u8] = &[
        0x30, 0x51, 0x30, 0x0D, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03,
        0x05, 0x00, 0x04, 0x40,
    ];
    match kind {
        DigestKind::Sha1 => (SHA1_PREFIX, sha1_digest(msg).to_vec()),
        DigestKind::Sha256 => (SHA256_PREFIX, Sha256Hasher::digest(msg).to_vec()),
        DigestKind::Sha384 => (SHA384_PREFIX, Sha384Hasher::digest(msg).to_vec()),
        DigestKind::Sha512 => (SHA512_PREFIX, Sha512Hasher::digest(msg).to_vec()),
    }
}

fn verify_rsa_pkcs1_v15_digest(
    key: &RsaPublicKey,
    prefix: &[u8],
    digest: &[u8],
    sig: &[u8],
) -> Result<()> {
    if sig.len() != key.k_bytes {
        return Err(RegistryError::Format(
            "RSA PKCS#1 v1.5 signature length mismatch".to_owned(),
        ));
    }
    let s = BigUint::from_be_bytes(sig);
    if s.cmp_val(&key.n) != std::cmp::Ordering::Less {
        return Err(RegistryError::Format(
            "RSA signature integer out of modulus range".to_owned(),
        ));
    }
    let em = s.modpow(&key.e, &key.n).to_be_bytes_padded(key.k_bytes)?;
    let t_len = prefix.len() + digest.len();
    if key.k_bytes < t_len + 11 {
        return Err(RegistryError::Format(
            "RSA key modulus too small for PKCS#1 v1.5 digest".to_owned(),
        ));
    }
    let ps_end = key.k_bytes - t_len - 1;
    let valid = em[0] == 0x00
        && em[1] == 0x01
        && em[2..ps_end].iter().all(|&b| b == 0xFF)
        && em[ps_end] == 0x00
        && &em[ps_end + 1..ps_end + 1 + prefix.len()] == prefix
        && &em[ps_end + 1 + prefix.len()..] == digest;
    if !valid {
        return Err(RegistryError::Format(
            "APK RSA PKCS#1 v1.5 signature verification failed".to_owned(),
        ));
    }
    Ok(())
}

fn verify_rsa_pkcs1_v15(
    key: &RsaPublicKey,
    kind: DigestKind,
    msg: &[u8],
    sig: &[u8],
) -> Result<()> {
    let (prefix, digest) = digest_message_pkcs1(kind, msg);
    verify_rsa_pkcs1_v15_digest(key, prefix, &digest, sig)
}

fn mgf1(seed: &[u8], mask_len: usize, kind: ChunkDigestKind) -> Vec<u8> {
    let mut out = Vec::with_capacity(mask_len + 64);
    let mut counter = 0u32;
    while out.len() < mask_len {
        let c_bytes = counter.to_be_bytes();
        match kind {
            ChunkDigestKind::Sha256 => {
                let mut h = Sha256Hasher::new();
                h.update(seed);
                h.update(c_bytes);
                out.extend_from_slice(&h.finalize());
            }
            ChunkDigestKind::Sha512 => {
                let mut h = Sha512Hasher::new();
                h.update(seed);
                h.update(c_bytes);
                out.extend_from_slice(&h.finalize());
            }
        }
        counter += 1;
    }
    out.truncate(mask_len);
    out
}

fn verify_rsa_pss(key: &RsaPublicKey, kind: ChunkDigestKind, msg: &[u8], sig: &[u8]) -> Result<()> {
    if sig.len() != key.k_bytes {
        return Err(RegistryError::Format(
            "RSA-PSS signature length mismatch".to_owned(),
        ));
    }
    let s = BigUint::from_be_bytes(sig);
    if s.cmp_val(&key.n) != std::cmp::Ordering::Less {
        return Err(RegistryError::Format(
            "RSA-PSS signature integer out of modulus range".to_owned(),
        ));
    }
    let em_full = s.modpow(&key.e, &key.n).to_be_bytes_padded(key.k_bytes)?;
    let em_bits = key.n_bits - 1;
    let em_len = em_bits.div_ceil(8);
    let em = if em_len < em_full.len() {
        if em_full[0] != 0 {
            return Err(RegistryError::Format(
                "APK RSA-PSS signature leading octet invalid".to_owned(),
            ));
        }
        &em_full[1..]
    } else {
        &em_full[..]
    };

    let (m_hash, h_len, s_len) = match kind {
        ChunkDigestKind::Sha256 => (Sha256Hasher::digest(msg).to_vec(), 32usize, 32usize),
        ChunkDigestKind::Sha512 => (Sha512Hasher::digest(msg).to_vec(), 64usize, 64usize),
    };
    if em_len < h_len + s_len + 2 || em[em_len - 1] != 0xBC {
        return Err(RegistryError::Format(
            "APK RSA-PSS signature verification failed".to_owned(),
        ));
    }

    let db_len = em_len - h_len - 1;
    let masked_db = &em[..db_len];
    let h = &em[db_len..em_len - 1];

    let unused_bits = 8 * em_len - em_bits;
    let top_mask = 0xFFu8 >> unused_bits;
    if (masked_db[0] & !top_mask) != 0 {
        return Err(RegistryError::Format(
            "APK RSA-PSS signature padding mask mismatch".to_owned(),
        ));
    }

    let mut db = mgf1(h, db_len, kind);
    for (b, &m) in db.iter_mut().zip(masked_db.iter()) {
        *b ^= m;
    }
    db[0] &= top_mask;

    let ps_len = em_len - h_len - s_len - 2;
    if db[..ps_len].iter().any(|&b| b != 0) || db[ps_len] != 0x01 {
        return Err(RegistryError::Format(
            "APK RSA-PSS signature salt separator invalid".to_owned(),
        ));
    }
    let salt = &db[db_len - s_len..];
    let h_prime = match kind {
        ChunkDigestKind::Sha256 => {
            let mut hasher = Sha256Hasher::new();
            hasher.update([0u8; 8]);
            hasher.update(&m_hash);
            hasher.update(salt);
            hasher.finalize().to_vec()
        }
        ChunkDigestKind::Sha512 => {
            let mut hasher = Sha512Hasher::new();
            hasher.update([0u8; 8]);
            hasher.update(&m_hash);
            hasher.update(salt);
            hasher.finalize().to_vec()
        }
    };
    if h != h_prime.as_slice() {
        return Err(RegistryError::Format(
            "APK RSA-PSS signature verification failed".to_owned(),
        ));
    }
    Ok(())
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn parse_jar_manifest_sections(bytes: &[u8]) -> Result<Vec<BTreeMap<String, String>>> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| RegistryError::Format("JAR manifest is not valid UTF-8".to_owned()))?;
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut lines: Vec<String> = Vec::new();
    for line in normalized.split('\n') {
        if let Some(cont) = line.strip_prefix(' ') {
            if let Some(prev) = lines.last_mut() {
                prev.push_str(cont);
            } else {
                return Err(RegistryError::Format(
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
            return Err(RegistryError::Format(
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

fn read_u32_le(data: &[u8], at: usize) -> Result<u32> {
    let end = at
        .checked_add(4)
        .ok_or_else(|| RegistryError::Format("Truncated APK signing block item".to_owned()))?;
    let slice: [u8; 4] = data
        .get(at..end)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| RegistryError::Format("Truncated APK signing block item".to_owned()))?;
    Ok(u32::from_le_bytes(slice))
}

fn read_u64_le(data: &[u8], at: usize) -> Result<u64> {
    let end = at
        .checked_add(8)
        .ok_or_else(|| RegistryError::Format("Truncated APK signing block pair".to_owned()))?;
    let slice: [u8; 8] = data
        .get(at..end)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| RegistryError::Format("Truncated APK signing block pair".to_owned()))?;
    Ok(u64::from_le_bytes(slice))
}

fn prefixed(data: &[u8], at: usize) -> Result<(&[u8], usize)> {
    let length = usize::try_from(read_u32_le(data, at)?)
        .map_err(|_| RegistryError::Format("APK signing block length overflow".to_owned()))?;
    let end = at
        .checked_add(4)
        .and_then(|v| v.checked_add(length))
        .ok_or_else(|| RegistryError::Format("APK signing block item overflow".to_owned()))?;
    if end > data.len() {
        return Err(RegistryError::Format(
            "APK signing block item exceeds its container".to_owned(),
        ));
    }
    Ok((&data[at + 4..end], end))
}

fn sequence(data: &[u8], limit: usize) -> Result<Vec<&[u8]>> {
    let mut items = Vec::new();
    let mut at = 0usize;
    while at < data.len() {
        let (item, next) = prefixed(data, at)?;
        items.push(item);
        if items.len() > limit {
            return Err(RegistryError::Format(
                "Too many APK signing block items".to_owned(),
            ));
        }
        at = next;
    }
    Ok(items)
}

struct SigningBlockInfo {
    block_start: u64,
    cd_offset: u64,
    eocd_offset: u64,
    file_size: u64,
    patched_eocd: Vec<u8>,
    pairs: BTreeMap<u32, Vec<u8>>,
}

fn read_signing_block(file: &mut File) -> Result<Option<SigningBlockInfo>> {
    let size = file.seek(SeekFrom::End(0))?;
    let tail_size = size.min(MAX_EOCD_SEARCH) as usize;
    file.seek(SeekFrom::Start(size - tail_size as u64))?;
    let mut tail = vec![0u8; tail_size];
    file.read_exact(&mut tail)?;

    let eocd_rel = tail
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .ok_or_else(|| {
            RegistryError::Format("APK has no ZIP end of central directory".to_owned())
        })?;
    if eocd_rel + 22 > tail.len() {
        return Err(RegistryError::Format(
            "APK has no ZIP end of central directory".to_owned(),
        ));
    }
    let eocd_offset = (size - tail_size as u64) + eocd_rel as u64;
    let cd_offset = u64::from(read_u32_le(&tail, eocd_rel + 16)?);
    if cd_offset < 32 || cd_offset > eocd_offset {
        return Ok(None);
    }

    file.seek(SeekFrom::Start(cd_offset - 24))?;
    let mut footer = [0u8; 24];
    file.read_exact(&mut footer)?;
    if &footer[8..] != BLOCK_MAGIC {
        return Ok(None);
    }

    let block_size = read_u64_le(&footer, 0)?;
    if !(24..=MAX_SIGNING_BLOCK).contains(&block_size) || block_size + 8 > cd_offset {
        return Err(RegistryError::Format(
            "APK signing block size is invalid".to_owned(),
        ));
    }
    let block_start = cd_offset - block_size - 8;
    file.seek(SeekFrom::Start(block_start))?;
    let mut block = vec![0u8; (block_size + 8) as usize];
    file.read_exact(&mut block)?;
    if read_u64_le(&block, 0)? != block_size {
        return Err(RegistryError::Format(
            "APK signing block sizes disagree".to_owned(),
        ));
    }

    let mut pairs = BTreeMap::new();
    let mut at = 8usize;
    let end = block.len().saturating_sub(24);
    while at < end {
        if end - at < 12 {
            return Err(RegistryError::Format(
                "Truncated APK signing block pair".to_owned(),
            ));
        }
        let raw_len = read_u64_le(&block, at)?;
        let length = usize::try_from(raw_len).map_err(|_| {
            RegistryError::Format("APK signing block pair length overflow".to_owned())
        })?;
        let next = at
            .checked_add(8)
            .and_then(|v| v.checked_add(length))
            .ok_or_else(|| {
                RegistryError::Format("APK signing block pair length overflow".to_owned())
            })?;
        if length < 4 || next > end {
            return Err(RegistryError::Format(
                "APK signing block pair exceeds the block".to_owned(),
            ));
        }
        let ident = read_u32_le(&block, at + 8)?;
        pairs
            .entry(ident)
            .or_insert_with(|| block[at + 12..next].to_vec());
        at = next;
    }

    let block_start_u32 = u32::try_from(block_start).map_err(|_| {
        RegistryError::Format("APK signing block offset exceeds ZIP32 limit".to_owned())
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

fn compute_chunked_digest(
    file: &mut File,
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
            file.seek(SeekFrom::Start(start))?;
        }
        while pos < end {
            let take = usize::try_from((end - pos).min(CHUNK_SIZE as u64))
                .map_err(|_| RegistryError::Format("APK section size overflow".to_owned()))?;
            let chunk: &[u8] = if idx == 2 {
                let rel_start = (pos - start) as usize;
                &info.patched_eocd[rel_start..rel_start + take]
            } else {
                file.read_exact(&mut buf[..take])?;
                &buf[..take]
            };

            let len_le = u32::try_from(take)
                .map_err(|_| RegistryError::Format("Chunk length overflow".to_owned()))?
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
        .map_err(|_| RegistryError::Format("Too many APK chunks".to_owned()))?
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

fn verify_scheme_signers(
    file: &mut File,
    info: &SigningBlockInfo,
    scheme: u32,
    value: &[u8],
) -> Result<Vec<String>> {
    let (signers_bytes, after_signers) = prefixed(value, 0)?;
    if after_signers != value.len() {
        return Err(RegistryError::Format(
            "Trailing bytes after APK signing block signers".to_owned(),
        ));
    }
    let mut cert_digests = Vec::new();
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
                return Err(RegistryError::Format(
                    "APK v3/v3.1 signer has invalid SDK version range".to_owned(),
                ));
            }
            Some((min_sdk, max_sdk))
        } else {
            None
        };
        let (signatures_bytes, after_sigs) = prefixed(signer, signer_at)?;
        let (public_key, after_pk) = prefixed(signer, after_sigs)?;
        if after_pk != signer.len() {
            return Err(RegistryError::Format(
                "Trailing bytes in APK signer record".to_owned(),
            ));
        }

        let sig_items = sequence(signatures_bytes, MAX_SIGNATURES)?;
        if public_key.is_empty() || sig_items.is_empty() {
            return Err(RegistryError::Format(
                "APK v2/v3 signer missing signatures or public key".to_owned(),
            ));
        }
        let mut parsed_sigs: Vec<(u32, &[u8])> = Vec::with_capacity(sig_items.len());
        for sig in sig_items {
            if sig.len() < 8 {
                return Err(RegistryError::Format(
                    "Truncated APK v2/v3 signature entry".to_owned(),
                ));
            }
            let alg_id = read_u32_le(sig, 0)?;
            let (sig_bytes, after_sig) = prefixed(sig, 4)?;
            if sig_bytes.is_empty() || after_sig != sig.len() {
                return Err(RegistryError::Format(
                    "Malformed APK v2/v3 signature entry".to_owned(),
                ));
            }
            parsed_sigs.push((alg_id, sig_bytes));
        }
        let pub_key = parse_signing_spki(public_key)?;

        let (digests_bytes, at) = prefixed(signed_data, 0)?;
        let digest_items = sequence(digests_bytes, MAX_DIGESTS)?;
        if digest_items.is_empty() {
            return Err(RegistryError::Format(
                "APK v2/v3 signer has no content digests".to_owned(),
            ));
        }

        let (certificates, mut sd_at) = prefixed(signed_data, at)?;
        let chain = sequence(certificates, MAX_CERTIFICATES)?;
        if chain.is_empty() {
            return Err(RegistryError::Format(
                "APK signer has no certificate".to_owned(),
            ));
        }
        let leaf_cert = extract_cert_info(chain[0])?;
        if leaf_cert.spki_raw != public_key {
            return Err(RegistryError::Format(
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
                return Err(RegistryError::Format(
                    "APK v3/v3.1 signed_data has invalid SDK version range".to_owned(),
                ));
            }
            if signed_min_sdk != signer_min_sdk || signed_max_sdk != signer_max_sdk {
                return Err(RegistryError::Format(
                    "APK v3/v3.1 signer SDK version range disagrees with signed_data".to_owned(),
                ));
            }
        }

        let (additional_attrs, _after_attrs) = prefixed(signed_data, sd_at)?;
        for attr in sequence(additional_attrs, MAX_ADDITIONAL_ATTRIBUTES)? {
            if attr.len() < 4 {
                return Err(RegistryError::Format(
                    "Truncated APK signed_data additional attribute".to_owned(),
                ));
            }
            let attr_id = read_u32_le(attr, 0)?;
            if attr_id == ATTR_PROOF_OF_ROTATION && attr.len() == 4 {
                return Err(RegistryError::Format(
                    "Empty APK v3/v3.1 proof-of-rotation attribute".to_owned(),
                ));
            }
        }

        let mut verified_sha256_digest = false;
        let mut verified_sha512_digest = false;
        for item in digest_items {
            if item.len() < 8 {
                return Err(RegistryError::Format(
                    "Truncated APK v2/v3 digest entry".to_owned(),
                ));
            }
            let alg_id = read_u32_le(item, 0)?;
            let (expected_digest, after_digest) = prefixed(item, 4)?;
            if expected_digest.is_empty() || after_digest != item.len() {
                return Err(RegistryError::Format(
                    "Malformed APK v2/v3 digest entry".to_owned(),
                ));
            }
            if let Some(kind) = content_digest_kind(alg_id) {
                let actual = match kind {
                    ChunkDigestKind::Sha256 => {
                        if cached_sha256.is_none() {
                            cached_sha256 =
                                Some(compute_chunked_digest(file, info, ChunkDigestKind::Sha256)?);
                        }
                        cached_sha256.as_deref().unwrap_or_default()
                    }
                    ChunkDigestKind::Sha512 => {
                        if cached_sha512.is_none() {
                            cached_sha512 =
                                Some(compute_chunked_digest(file, info, ChunkDigestKind::Sha512)?);
                        }
                        cached_sha512.as_deref().unwrap_or_default()
                    }
                };
                if actual != expected_digest {
                    return Err(RegistryError::Format(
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
            return Err(RegistryError::Format(
                "APK v2/v3 signer has no supported content digest algorithm".to_owned(),
            ));
        }

        let mut verified_sigs = 0usize;
        for (alg_id, sig_bytes) in parsed_sigs {
            match (alg_id, &pub_key) {
                (ALG_RSA_PSS_SHA256, SigningPublicKey::Rsa(rsa_key)) => {
                    if !verified_sha256_digest {
                        return Err(RegistryError::Format(
                            "APK v2/v3 RSA-PSS-SHA256 signature missing SHA-256 content digest"
                                .to_owned(),
                        ));
                    }
                    verify_rsa_pss(rsa_key, ChunkDigestKind::Sha256, signed_data, sig_bytes)?;
                    verified_sigs += 1;
                }
                (ALG_RSA_PSS_SHA512, SigningPublicKey::Rsa(rsa_key)) => {
                    if !verified_sha512_digest {
                        return Err(RegistryError::Format(
                            "APK v2/v3 RSA-PSS-SHA512 signature missing SHA-512 content digest"
                                .to_owned(),
                        ));
                    }
                    verify_rsa_pss(rsa_key, ChunkDigestKind::Sha512, signed_data, sig_bytes)?;
                    verified_sigs += 1;
                }
                (ALG_RSA_PKCS1_SHA256, SigningPublicKey::Rsa(rsa_key)) => {
                    if !verified_sha256_digest {
                        return Err(RegistryError::Format(
                            "APK v2/v3 RSA-PKCS1-SHA256 signature missing SHA-256 content digest"
                                .to_owned(),
                        ));
                    }
                    verify_rsa_pkcs1_v15(rsa_key, DigestKind::Sha256, signed_data, sig_bytes)?;
                    verified_sigs += 1;
                }
                (ALG_RSA_PKCS1_SHA512, SigningPublicKey::Rsa(rsa_key)) => {
                    if !verified_sha512_digest {
                        return Err(RegistryError::Format(
                            "APK v2/v3 RSA-PKCS1-SHA512 signature missing SHA-512 content digest"
                                .to_owned(),
                        ));
                    }
                    verify_rsa_pkcs1_v15(rsa_key, DigestKind::Sha512, signed_data, sig_bytes)?;
                    verified_sigs += 1;
                }
                (ALG_ECDSA_SHA256, SigningPublicKey::Ecdsa(ec_key)) => {
                    if !verified_sha256_digest {
                        return Err(RegistryError::Format(
                            "APK v2/v3 ECDSA-SHA256 signature missing SHA-256 content digest"
                                .to_owned(),
                        ));
                    }
                    verify_ecdsa(ec_key, DigestKind::Sha256, signed_data, sig_bytes)?;
                    verified_sigs += 1;
                }
                (ALG_ECDSA_SHA512, SigningPublicKey::Ecdsa(ec_key)) => {
                    if !verified_sha512_digest {
                        return Err(RegistryError::Format(
                            "APK v2/v3 ECDSA-SHA512 signature missing SHA-512 content digest"
                                .to_owned(),
                        ));
                    }
                    verify_ecdsa(ec_key, DigestKind::Sha512, signed_data, sig_bytes)?;
                    verified_sigs += 1;
                }
                _ => {}
            }
        }
        if verified_sigs == 0 {
            return Err(RegistryError::Format(
                "Unsupported APK signature algorithm".to_owned(),
            ));
        }

        let mut h = Sha256Hasher::new();
        h.update(chain[0]);
        cert_digests.push(format_lower_hex(&h.finalize()));
    }

    if cert_digests.is_empty() {
        return Err(RegistryError::Format(
            "APK signature scheme block has no signers".to_owned(),
        ));
    }
    Ok(cert_digests)
}

fn read_zip_entry_bounded(
    archive: &mut ZipArchive<File>,
    name: &str,
    limit: u64,
) -> Result<Vec<u8>> {
    let mut entry = archive
        .by_name(name)
        .map_err(|err| RegistryError::Format(format!("Invalid APK entry {name}: {err}")))?;
    let declared = entry.size();
    if declared > limit {
        return Err(RegistryError::Format(format!("{name} exceeds size limit")));
    }
    let mut raw = Vec::new();
    entry
        .by_ref()
        .take(declared.min(limit).saturating_add(1))
        .read_to_end(&mut raw)?;
    if raw.len() as u64 != declared || raw.len() as u64 > limit {
        return Err(RegistryError::Format(format!(
            "{name} size does not match ZIP directory"
        )));
    }
    Ok(raw)
}

fn encode_der_set(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 6);
    out.push(0x31);
    if body.len() < 128 {
        out.push(body.len() as u8);
    } else {
        let bytes = (body.len() as u32).to_be_bytes();
        let trimmed: Vec<u8> = bytes.into_iter().skip_while(|&b| b == 0).collect();
        out.push(0x80 | (trimmed.len() as u8));
        out.extend_from_slice(&trimmed);
    }
    out.extend_from_slice(body);
    out
}

fn is_v1_signature_related_entry(name: &str) -> bool {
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

fn verify_v1_manifest_digests(
    section: &BTreeMap<String, String>,
    suffix: &str,
    data: &[u8],
    context: &str,
) -> Result<()> {
    let mut checked = 0usize;
    let sha256_key = format!("SHA-256-{suffix}");
    if let Some(expected) = section.get(&sha256_key) {
        if base64_encode(&Sha256Hasher::digest(data)) != *expected {
            return Err(RegistryError::Format(format!(
                "{context} SHA-256 digest mismatch"
            )));
        }
        checked += 1;
    }
    let sha384_key = format!("SHA-384-{suffix}");
    if let Some(expected) = section.get(&sha384_key) {
        if base64_encode(&Sha384Hasher::digest(data)) != *expected {
            return Err(RegistryError::Format(format!(
                "{context} SHA-384 digest mismatch"
            )));
        }
        checked += 1;
    }
    let sha512_key = format!("SHA-512-{suffix}");
    if let Some(expected) = section.get(&sha512_key) {
        if base64_encode(&Sha512Hasher::digest(data)) != *expected {
            return Err(RegistryError::Format(format!(
                "{context} SHA-512 digest mismatch"
            )));
        }
        checked += 1;
    }
    for sha1_key in [format!("SHA1-{suffix}"), format!("SHA-1-{suffix}")] {
        if let Some(expected) = section.get(&sha1_key) {
            if base64_encode(&sha1_digest(data)) != *expected {
                return Err(RegistryError::Format(format!(
                    "{context} SHA-1 digest mismatch"
                )));
            }
            checked += 1;
        }
    }
    if checked == 0 {
        return Err(RegistryError::Format(format!(
            "{context} lacks a supported digest"
        )));
    }
    Ok(())
}

fn check_v1_apk_signed_rollback(sf_main: &BTreeMap<String, String>, sf_name: &str) -> Result<()> {
    for (hdr_key, hdr_val) in sf_main {
        if hdr_key.eq_ignore_ascii_case("X-Android-APK-Signed") {
            for token in hdr_val.split(',') {
                let trimmed = token.trim();
                if let Ok(scheme_id) = trimmed.parse::<u32>()
                    && matches!(scheme_id, 2 | 3 | 31)
                {
                    return Err(RegistryError::Format(format!(
                        "{sf_name} declares X-Android-APK-Signed scheme {scheme_id}, \
                         rejecting v1 fallback without verified v2/v3/v3.1 signature"
                    )));
                }
            }
        }
    }
    Ok(())
}

fn verify_v1_signers(file: File) -> Result<Vec<String>> {
    let mut archive = ZipArchive::new(file)
        .map_err(|err| RegistryError::Format(format!("Invalid APK archive: {err}")))?;
    let mut manifest_name: Option<String> = None;
    let mut sf_map: BTreeMap<String, String> = BTreeMap::new();
    let mut sig_blocks: Vec<(String, String)> = Vec::new();
    let mut content_entries: Vec<String> = Vec::new();
    let mut seen_names = std::collections::HashSet::new();

    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|err| RegistryError::Format(format!("Invalid APK entry: {err}")))?;
        let name = entry.name().to_owned();
        if !seen_names.insert(name.clone()) {
            return Err(RegistryError::Format(format!(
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
        return Err(RegistryError::Format("APK is not signed".to_owned()));
    };
    if sf_map.is_empty() || sig_blocks.is_empty() {
        return Err(RegistryError::Format("APK is not signed".to_owned()));
    }
    sig_blocks.sort_by(|a, b| a.1.cmp(&b.1));
    if sig_blocks.len() > MAX_SIGNERS {
        return Err(RegistryError::Format(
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
            RegistryError::Format(format!("APK signature {block_name} lacks matching .SF"))
        })?;
        let sf_bytes = read_zip_entry_bounded(&mut archive, sf_name, MAX_V1_MANIFEST)?;
        let raw = read_zip_entry_bounded(&mut archive, &block_name, MAX_V1_BLOCK)?;

        let content = Der::full_ber(&raw)?.expect(0x30)?.children_ber()?;
        if content.len() != 2 {
            return Err(RegistryError::Format(format!(
                "{block_name} is not PKCS#7 SignedData"
            )));
        }
        let mut iter = content.into_iter();
        let oid_el = iter.next().ok_or_else(|| {
            RegistryError::Format(format!("{block_name} is not PKCS#7 SignedData"))
        })?;
        let data_el = iter.next().ok_or_else(|| {
            RegistryError::Format(format!("{block_name} is not PKCS#7 SignedData"))
        })?;
        if oid_el.parse_oid()? != OID_SIGNED_DATA {
            return Err(RegistryError::Format(format!(
                "{block_name} is not PKCS#7 SignedData"
            )));
        }
        let a0_children = data_el.expect(0xA0)?.children_ber()?;
        let inner_seq = a0_children
            .into_iter()
            .next()
            .ok_or_else(|| RegistryError::Format(format!("{block_name} is not PKCS#7 SignedData")))?
            .expect(0x30)?;
        let fields = inner_seq.children_ber()?;
        let certs_el = fields
            .iter()
            .find(|f| f.tag == 0xA0)
            .ok_or_else(|| RegistryError::Format(format!("{block_name} has no certificate")))?;
        let certs = certs_el.children_ber()?;
        if certs.is_empty() || certs.len() > MAX_CERTIFICATES {
            return Err(RegistryError::Format(format!(
                "{block_name} has invalid certificate count"
            )));
        }
        let mut cert_infos = Vec::with_capacity(certs.len());
        for c in &certs {
            cert_infos.push(extract_cert_info(c.raw())?);
        }

        let signer_infos_el = fields
            .last()
            .ok_or_else(|| RegistryError::Format(format!("{block_name} has no signerInfos")))?
            .clone()
            .expect(0x31)?;
        let signer_infos = signer_infos_el.children_ber()?;
        if signer_infos.is_empty() || signer_infos.len() > MAX_SIGNERS {
            return Err(RegistryError::Format(format!(
                "{block_name} has no SignerInfo"
            )));
        }

        for si in signer_infos {
            let si_fields = si.expect(0x30)?.children_ber()?;
            if si_fields.len() < 5 {
                return Err(RegistryError::Format(format!(
                    "Malformed PKCS#7 SignerInfo in {block_name}"
                )));
            }
            let sid = &si_fields[1];
            let matched_cert = match sid.tag {
                0x30 => {
                    let parts = sid.children_ber()?;
                    if parts.len() != 2 {
                        return Err(RegistryError::Format(format!(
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
                RegistryError::Format(format!(
                    "{block_name} SignerInfo does not match any bundled certificate"
                ))
            })?;

            let digest_alg_parts = si_fields[2].clone().expect(0x30)?.children_ber()?;
            let digest_oid = digest_alg_parts
                .first()
                .ok_or_else(|| {
                    RegistryError::Format(format!("Missing digest OID in {block_name}"))
                })?
                .clone()
                .parse_oid()?;
            let digest_kind = match digest_oid.as_str() {
                OID_SHA1 => DigestKind::Sha1,
                OID_SHA256 => DigestKind::Sha256,
                OID_SHA384 => DigestKind::Sha384,
                OID_SHA512 => DigestKind::Sha512,
                _ => {
                    return Err(RegistryError::Format(format!(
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
                return Err(RegistryError::Format(format!(
                    "Truncated PKCS#7 SignerInfo in {block_name}"
                )));
            }
            let sig_alg_parts = si_fields[at].clone().expect(0x30)?.children_ber()?;
            let sig_alg_oid = sig_alg_parts
                .first()
                .ok_or_else(|| {
                    RegistryError::Format(format!("Missing signature OID in {block_name}"))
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
                    return Err(RegistryError::Format(format!(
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
                        return Err(RegistryError::Format(format!(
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
                    return Err(RegistryError::Format(format!(
                        "Unexpected PKCS#7 contentType attribute in {block_name}"
                    )));
                }
                if md_values.len() != 1 || md_values[0] != sf_hash {
                    return Err(RegistryError::Format(format!(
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
                    return Err(RegistryError::Format(format!(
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
            RegistryError::Format(format!("{sf_name} lacks main signature section"))
        })?;
        check_v1_apk_signed_rollback(sf_main, sf_name)?;
        verify_v1_manifest_digests(sf_main, "Digest-Manifest", &manifest_bytes, sf_name)?;
    }

    for entry_name in content_entries {
        if is_v1_signature_related_entry(&entry_name) {
            continue;
        }
        let sec = manifest_entries.get(&entry_name).ok_or_else(|| {
            RegistryError::Format(format!(
                "APK entry {entry_name} missing from META-INF/MANIFEST.MF"
            ))
        })?;
        let data = read_zip_entry_bounded(&mut archive, &entry_name, MAX_V1_ENTRY)?;
        verify_v1_manifest_digests(sec, "Digest", &data, &entry_name)?;
    }

    if digests.is_empty() {
        return Err(RegistryError::Format("APK is not signed".to_owned()));
    }
    Ok(digests)
}

fn verify_and_extract_signers(file: &mut File) -> Result<Vec<String>> {
    if let Some(info) = read_signing_block(file)? {
        for scheme in [SCHEME_V31, SCHEME_V3, SCHEME_V2] {
            if let Some(val) = info.pairs.get(&scheme) {
                return verify_scheme_signers(file, &info, scheme, val);
            }
        }
    }
    file.seek(SeekFrom::Start(0))?;
    let cloned = file.try_clone()?;
    verify_v1_signers(cloned)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    fn parse_rsa_spki(spki_der: &[u8]) -> Result<RsaPublicKey> {
        match parse_signing_spki(spki_der)? {
            SigningPublicKey::Rsa(k) => Ok(k),
            _ => Err(RegistryError::Format("Expected RSA SPKI".to_owned())),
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
        0xd9, 0xcf, 0xe3, 0x35, 0x7f, 0x51, 0x06, 0xc5, 0xca, 0x2a, 0x9a, 0xf8, 0x59, 0xc3, 0x4a,
        0x14, 0x34, 0x59, 0x44, 0x57, 0x00, 0x92, 0x6f, 0xad, 0xf2, 0x3c, 0xfc, 0x19, 0xdd, 0x88,
        0x4f, 0xda, 0x4e, 0xf7, 0xaa, 0x18, 0xc5, 0x01, 0x9a, 0xa6, 0xb0, 0x2e, 0xd8, 0x64, 0x01,
        0x05, 0x25, 0x5c, 0x9e, 0x7c, 0x48, 0xc6, 0xfa, 0x19, 0x83, 0xe0, 0x41, 0x1b, 0x90, 0x2c,
        0x21, 0xd2, 0xaf, 0xf8, 0x2b, 0xad, 0x41, 0x85, 0xbf, 0xf8, 0x56, 0xee, 0xd1, 0xbb, 0x8e,
        0x55, 0xb4, 0x0f, 0x39, 0x79, 0xeb, 0x4c, 0xc4, 0x48, 0x61, 0xd8, 0xbc, 0xac, 0x7a, 0xeb,
        0x51, 0xf6, 0x36, 0x9d, 0xfa, 0x52, 0x5b, 0x87, 0xd1, 0xf1, 0x0e, 0x3f, 0x11, 0x55, 0x01,
        0xc0, 0x95, 0x31, 0x26, 0x49, 0xd5, 0x56, 0x55, 0x51, 0xdf, 0x1b, 0xbd, 0x57, 0xdd, 0xc4,
        0x13, 0x90, 0xaf, 0x54, 0xc9, 0x16, 0x34, 0x11,
    ];
    const TEST_KEY1_D: [u8; 128] = [
        0x57, 0xac, 0x82, 0x7c, 0xaa, 0x3e, 0xe7, 0x46, 0xfe, 0x55, 0xa0, 0x03, 0x8f, 0xbe, 0x38,
        0x37, 0x61, 0xca, 0xfc, 0xe3, 0x38, 0x6b, 0xb9, 0x60, 0x7f, 0x3d, 0x65, 0x0c, 0xd4, 0x4b,
        0x66, 0x39, 0x2d, 0xc8, 0x2b, 0x43, 0xc5, 0x29, 0x1c, 0x23, 0x34, 0x8f, 0xe6, 0xb2, 0x7a,
        0x66, 0xa3, 0xdf, 0x60, 0x3c, 0x0e, 0xdf, 0x69, 0x14, 0x94, 0x2c, 0xd4, 0x88, 0x4f, 0xc4,
        0x33, 0xe9, 0x26, 0xc3, 0x34, 0x36, 0xaa, 0xbc, 0xdc, 0x2b, 0x5c, 0xf6, 0xa4, 0x2a, 0x07,
        0xf5, 0x8c, 0xdc, 0xd0, 0xbd, 0x3d, 0xb0, 0x5b, 0x85, 0x72, 0x4d, 0xc7, 0x35, 0x0d, 0xb9,
        0x96, 0x8d, 0x06, 0xc2, 0xfa, 0x70, 0x09, 0x98, 0x72, 0x63, 0x5e, 0xab, 0x8b, 0xc2, 0x2e,
        0xbb, 0x20, 0x31, 0x85, 0x5a, 0x49, 0x21, 0x50, 0x77, 0x89, 0xb1, 0xb6, 0x3f, 0x2c, 0x4e,
        0x33, 0x5e, 0x63, 0xda, 0x6b, 0x82, 0x38, 0x71,
    ];
    const TEST_KEY2_N: [u8; 128] = [
        0xe6, 0x7b, 0x02, 0xec, 0xeb, 0x61, 0xca, 0x21, 0x85, 0x34, 0x39, 0x10, 0x78, 0x17, 0x2f,
        0x0c, 0xfb, 0x11, 0xed, 0xe3, 0x1a, 0x75, 0x31, 0x05, 0xbf, 0x86, 0xbc, 0x01, 0x11, 0xa8,
        0x19, 0x00, 0x62, 0x83, 0x9c, 0xc7, 0x7e, 0xe8, 0x81, 0x46, 0x71, 0x5e, 0x03, 0x3a, 0x36,
        0x95, 0xc9, 0x72, 0xb1, 0x17, 0x63, 0xd5, 0x80, 0x2b, 0xf7, 0x36, 0x57, 0xf4, 0x49, 0xaf,
        0x83, 0x3e, 0x95, 0x5b, 0x4b, 0x9e, 0xc3, 0x0c, 0xe0, 0x91, 0xb6, 0x17, 0x93, 0x09, 0x6e,
        0xd5, 0x11, 0x60, 0x8a, 0xfd, 0xac, 0x80, 0x70, 0x9f, 0x68, 0xff, 0x70, 0xbd, 0x44, 0xd7,
        0xa7, 0x8a, 0x3b, 0x68, 0x80, 0xb9, 0xcb, 0x64, 0x33, 0x85, 0x2c, 0x4a, 0x60, 0x99, 0xd7,
        0x0b, 0x18, 0x2e, 0x74, 0xd8, 0x5e, 0x14, 0x39, 0xa6, 0x51, 0x98, 0xb1, 0x38, 0x41, 0x70,
        0x35, 0xd8, 0x9f, 0x5c, 0x86, 0x0c, 0xf1, 0x3f,
    ];
    const TEST_KEY2_D: [u8; 128] = [
        0x16, 0xc5, 0x72, 0x8d, 0x8b, 0xd7, 0xf6, 0x8b, 0x87, 0x48, 0x98, 0x96, 0xba, 0xf6, 0xb7,
        0x6c, 0x55, 0xe5, 0xf8, 0x95, 0xe6, 0x88, 0x4b, 0x96, 0xa0, 0xcc, 0xa4, 0x08, 0x8b, 0x01,
        0x0b, 0xaf, 0x51, 0x0c, 0x65, 0xd2, 0x04, 0x04, 0xde, 0xb8, 0xe1, 0xfc, 0x82, 0xdf, 0x1e,
        0x83, 0x80, 0x0a, 0xb7, 0xda, 0x72, 0xbf, 0xa6, 0x51, 0x31, 0xb4, 0x89, 0xce, 0x15, 0xf5,
        0xa4, 0x46, 0xeb, 0xa4, 0x90, 0x78, 0xf2, 0x84, 0x17, 0xdc, 0x28, 0x97, 0xf0, 0x29, 0xad,
        0x4c, 0x58, 0xae, 0x2c, 0x79, 0x1c, 0xa6, 0xf3, 0x58, 0x0e, 0x90, 0xe2, 0xf0, 0xe7, 0x41,
        0xbf, 0x42, 0x69, 0xce, 0xd3, 0x38, 0xb4, 0x3f, 0x1b, 0x1b, 0x4c, 0xd8, 0x35, 0x47, 0x00,
        0xd8, 0xa5, 0x3e, 0x47, 0x9d, 0x19, 0xc3, 0x3e, 0xac, 0x57, 0xb0, 0x24, 0xef, 0xc9, 0x44,
        0x73, 0xa4, 0xad, 0xa3, 0xe8, 0x4d, 0x9d, 0x99,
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

    fn sign_pkcs1_v15(
        n_bytes: &[u8],
        d_bytes: &[u8],
        kind: DigestKind,
        msg: &[u8],
    ) -> Vec<u8> {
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

    fn build_test_cert(
        n_bytes: &[u8],
        d_bytes: &[u8],
        serial: u8,
        cn: &[u8],
    ) -> (Vec<u8>, Vec<u8>) {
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
            ALG_RSA_PKCS1_SHA256 => {
                sign_pkcs1_v15(n_bytes, d_bytes, DigestKind::Sha256, &signed_data)
            }
            ALG_RSA_PKCS1_SHA512 => {
                sign_pkcs1_v15(n_bytes, d_bytes, DigestKind::Sha512, &signed_data)
            }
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
            ALG_RSA_PKCS1_SHA256 => {
                sign_pkcs1_v15(n_bytes, d_bytes, DigestKind::Sha256, &signed_data)
            }
            ALG_RSA_PKCS1_SHA512 => {
                sign_pkcs1_v15(n_bytes, d_bytes, DigestKind::Sha512, &signed_data)
            }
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

        let real_digest =
            compute_zip_chunked_digest(orig, cd_offset, eocd_pos, cd_offset as u32, kind);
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

        // 1b. AOSP V2SchemeSigner trailing 4-byte 0x00000000 in signed_data -> accepted when signed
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
                signed_data.extend_from_slice(&0u32.to_le_bytes()); // AOSP V2SchemeSigner trailing empty field
                let sig = sign_pkcs1_v15(
                    &TEST_KEY1_N,
                    &TEST_KEY1_D,
                    DigestKind::Sha256,
                    &signed_data,
                );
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
        let aosp_path = tmp.path().join("v2_aosp_trailing_zero.apk");
        fs::write(&aosp_path, &aosp_apk).unwrap();
        assert_eq!(
            ApkSignerVerifier
                .verify_apk(&aosp_path)
                .unwrap()
                .verified_signers_sha256[0]
                .as_str(),
            expected_cert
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

        // Include a valid additional attribute (4-byte ID + payload)
        let attr_item = {
            let mut a = Vec::new();
            a.extend_from_slice(&0xBEEF_F00Du32.to_le_bytes());
            a.extend_from_slice(&[0x01, 0x02]);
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
        let cert_sf =
            format!("Signature-Version: 1.0\r\nSHA-256-Digest-Manifest: {mf_digest}\r\n\r\n");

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
        let total_entries =
            u16::from_le_bytes(orig[eocd_pos + 10..eocd_pos + 12].try_into().unwrap());
        let disk_entries =
            u16::from_le_bytes(orig[eocd_pos + 8..eocd_pos + 10].try_into().unwrap());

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
        (
            x.mul_mod(&z2_inv, &params.p),
            y.mul_mod(&z3_inv, &params.p),
        )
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
        let s = k_inv.mul_mod(&z.add_mod(&r.mul_mod(priv_d, &params.n), &params.n), &params.n);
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
            b.extend_from_slice(&der_tlv(0x06, &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02]));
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
        cert_body.extend_from_slice(&der_tlv(0x03, &[0x00, 0x30, 0x06, 0x02, 0x01, 0x01, 0x02, 0x01, 0x01]));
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
        let encap_content = der_tlv(0x30, &der_tlv(0x06, &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x01]));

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
                let oid = der_tlv(0x06, &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x03]);
                let val = der_tlv(0x31, &der_tlv(0x06, &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x01]));
                let mut a = Vec::new();
                a.extend_from_slice(&oid);
                a.extend_from_slice(&val);
                der_tlv(0x30, &a)
            };
            let md_attr = {
                let oid = der_tlv(0x06, &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x04]);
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

        let build_ec_v2 = |digest: &[u8], curve: EcCurve, d: &BigUint, k: &BigUint, cert: &[u8], spki: &[u8], alg_id: u32, dkind: DigestKind| -> Vec<u8> {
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
        let v2_p256 = assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha256, |digest| {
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
            ApkSignerVerifier.verify_apk(&p_256).unwrap().verified_signers_sha256[0].as_str(),
            fp_p256
        );

        // Tampered APK byte -> rejected
        let mut tampered_256 = v2_p256.clone();
        tampered_256[14] ^= 0x01;
        let p_256_tamp = tmp.path().join("v2_ec_p256_tampered.apk");
        fs::write(&p_256_tamp, tampered_256).unwrap();
        assert!(ApkSignerVerifier.verify_apk(&p_256_tamp).is_err());

        // 2. v3.1 ECDSA P-384 (0x0202) with proof-of-rotation attr 0x3BA0_6F8C + SDK range
        let rot_attr = {
            let mut a = Vec::new();
            a.extend_from_slice(&ATTR_PROOF_OF_ROTATION.to_le_bytes());
            a.extend_from_slice(&1u32.to_le_bytes()); // version=1
            a.extend_from_slice(&0u32.to_le_bytes()); // levels length=0
            length_prefixed(&a)
        };
        let v31_p384 = assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha512, |digest| {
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
            signed_data.extend_from_slice(&length_prefixed(&rot_attr));
            let sig = sign_ecdsa_der(EcCurve::P384, &d_p384, &k_p384, DigestKind::Sha512, &signed_data);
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
        });
        let p_384 = tmp.path().join("v31_ec_p384.apk");
        fs::write(&p_384, v31_p384).unwrap();
        assert_eq!(
            ApkSignerVerifier.verify_apk(&p_384).unwrap().verified_signers_sha256[0].as_str(),
            fp_p384
        );

        // 3. Dual-signed v3.1 + v3 + v2 prefers v3.1, and invalid v3.1 fails closed without fallback
        let (rsa_cert, rsa_spki) = build_test_cert(&TEST_KEY1_N, &TEST_KEY1_D, 5, b"RSA-V2");
        let dual_v31_valid = assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha256, |digest| {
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
            ApkSignerVerifier.verify_apk(&p_dual31).unwrap().verified_signers_sha256[0].as_str(),
            fp_p256
        );

        let bad_v31_with_valid_v2 = assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha256, |digest| {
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
        let non_canon = der_tlv(0x30, &[der_tlv(0x02, &[0x00, 0x01]), der_tlv(0x02, &[0x01])].concat());
        assert!(verify_ecdsa(&parsed_ec, DigestKind::Sha256, b"msg", &non_canon).is_err());
        // r = 0 rejected
        let zero_r = der_tlv(0x30, &[der_tlv(0x02, &[0x00]), der_tlv(0x02, &[0x01])].concat());
        assert!(verify_ecdsa(&parsed_ec, DigestKind::Sha256, b"msg", &zero_r).is_err());
        // s == n rejected
        let n_bytes = EcCurve::P256.params().n.to_be_bytes_padded(32).unwrap();
        let s_ge_n = der_tlv(0x30, &[der_tlv(0x02, &[0x01]), der_positive_int(&n_bytes)].concat());
        assert!(verify_ecdsa(&parsed_ec, DigestKind::Sha256, b"msg", &s_ge_n).is_err());
        // Off-curve EC SPKI rejected
        let mut off_curve_spki = spki_p256.clone();
        let last = off_curve_spki.len() - 1;
        off_curve_spki[last] ^= 0x01;
        assert!(parse_signing_spki(&off_curve_spki).is_err());
        // ECDSA key paired with RSA alg_id (0x0103) fails closed
        let ec_with_rsa_alg = assemble_apk_with_pairs(&base_unsigned_zip(), ChunkDigestKind::Sha256, |digest| {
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
        let cert_sf = format!(
            "Signature-Version: 1.0\r\nSHA-256-Digest-Manifest: {mf_digest}\r\n\r\n"
        );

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
            ApkSignerVerifier.verify_apk(&p_ec256).unwrap().verified_signers_sha256[0].as_str(),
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
            ApkSignerVerifier.verify_apk(&p_ec384).unwrap().verified_signers_sha256[0].as_str(),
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
            ApkSignerVerifier.verify_apk(&p_ed).unwrap().verified_signers_sha256[0].as_str(),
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
}
