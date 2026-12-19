// SPDX-License-Identifier: GPL-3.0-only
//! Pure-Rust ASN.1 DER/BER parser, OIDs, SHA-1/SHA-2 wrappers, `BigUint`,
//! RSA PKCS#1 v1.5, RSA-PSS/MGF1, ECDSA (P-256/P-384), and Ed25519 verification.

#![forbid(unsafe_code)]

use sha2::{Digest, Sha256 as Sha256Hasher, Sha384 as Sha384Hasher, Sha512 as Sha512Hasher};

use crate::{Result, VerifyError};

pub const MAX_BER_DEPTH: usize = 16;
pub const MIN_RSA_BITS: usize = 1024;
pub const MAX_RSA_BITS: usize = 16_384;
pub const MAX_RSA_EXPONENT_BITS: usize = 64;

pub const OID_SIGNED_DATA: &str = "1.2.840.113549.1.7.2";
pub const OID_DATA: &str = "1.2.840.113549.1.7.1";
pub const OID_CONTENT_TYPE: &str = "1.2.840.113549.1.9.3";
pub const OID_MESSAGE_DIGEST: &str = "1.2.840.113549.1.9.4";
pub const OID_RSA_ENCRYPTION: &str = "1.2.840.113549.1.1.1";
pub const OID_SHA1_WITH_RSA: &str = "1.2.840.113549.1.1.5";
pub const OID_RSASSA_PSS: &str = "1.2.840.113549.1.1.10";
pub const OID_SHA256_WITH_RSA: &str = "1.2.840.113549.1.1.11";
pub const OID_SHA384_WITH_RSA: &str = "1.2.840.113549.1.1.12";
pub const OID_SHA512_WITH_RSA: &str = "1.2.840.113549.1.1.13";
pub const OID_EC_PUBLIC_KEY: &str = "1.2.840.10045.2.1";
pub const OID_CURVE_P256: &str = "1.2.840.10045.3.1.7";
pub const OID_CURVE_P384: &str = "1.3.132.0.34";
pub const OID_ECDSA_WITH_SHA1: &str = "1.2.840.10045.4.1";
pub const OID_ECDSA_WITH_SHA256: &str = "1.2.840.10045.4.3.2";
pub const OID_ECDSA_WITH_SHA384: &str = "1.2.840.10045.4.3.3";
pub const OID_ECDSA_WITH_SHA512: &str = "1.2.840.10045.4.3.4";
pub const OID_ED25519: &str = "1.3.101.112";
pub const OID_SHA1: &str = "1.3.14.3.2.26";
pub const OID_SHA256: &str = "2.16.840.1.101.3.4.2.1";
pub const OID_SHA384: &str = "2.16.840.1.101.3.4.2.2";
pub const OID_SHA512: &str = "2.16.840.1.101.3.4.2.3";
pub const OID_EXT_SKI: &str = "2.5.29.14";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkDigestKind {
    Sha256,
    Sha512,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DigestKind {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

/// Encodes bytes as lowercase hexadecimal.
pub fn format_lower_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[derive(Clone)]
pub struct Der<'a> {
    pub(crate) data: &'a [u8],
    pub(crate) start: usize,
    pub tag: u8,
    pub(crate) content: usize,
    pub(crate) content_end: usize,
    pub(crate) end: usize,
}

impl<'a> Der<'a> {
    fn parse_inner(
        data: &'a [u8],
        start: usize,
        allow_indefinite: bool,
        depth: usize,
    ) -> Result<Self> {
        if depth > 64 {
            return Err(VerifyError::Format("DER nesting exceeds limit".to_owned()));
        }
        if start + 2 > data.len() {
            return Err(VerifyError::Format("Truncated DER element".to_owned()));
        }
        let tag = data[start];
        if (tag & 0x1F) == 0x1F {
            return Err(VerifyError::Format(
                "Unsupported DER high tag number".to_owned(),
            ));
        }
        let len_byte = data[start + 1];
        let mut at = start + 2;
        if (len_byte & 0x80) != 0 {
            let count = (len_byte & 0x7F) as usize;
            if count == 0 {
                if !allow_indefinite || (tag & 0x20) == 0 || depth >= MAX_BER_DEPTH {
                    return Err(VerifyError::Format("Unsupported DER length".to_owned()));
                }
                let mut cur = at;
                loop {
                    if cur + 2 > data.len() {
                        return Err(VerifyError::Format(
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
                return Err(VerifyError::Format("Unsupported DER length".to_owned()));
            }
            if !allow_indefinite && data[at] == 0 {
                return Err(VerifyError::Format("Non-minimal DER length".to_owned()));
            }
            let mut val = 0usize;
            for &b in &data[at..at + count] {
                val = (val << 8) | usize::from(b);
            }
            if !allow_indefinite && val < 128 {
                return Err(VerifyError::Format("Non-minimal DER length".to_owned()));
            }
            at += count;
            let end = at
                .checked_add(val)
                .ok_or_else(|| VerifyError::Format("DER length overflow".to_owned()))?;
            if end > data.len() {
                return Err(VerifyError::Format(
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
            .ok_or_else(|| VerifyError::Format("DER length overflow".to_owned()))?;
        if end > data.len() {
            return Err(VerifyError::Format(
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

    pub fn full(data: &'a [u8]) -> Result<Self> {
        let el = Self::parse_inner(data, 0, false, 0)?;
        if el.end != data.len() {
            return Err(VerifyError::Format(
                "Trailing bytes after DER element".to_owned(),
            ));
        }
        Ok(el)
    }

    pub fn full_ber(data: &'a [u8]) -> Result<Self> {
        let el = Self::parse_inner(data, 0, true, 0)?;
        if el.end != data.len() {
            return Err(VerifyError::Format(
                "Trailing bytes after DER element".to_owned(),
            ));
        }
        Ok(el)
    }

    pub fn raw(&self) -> &'a [u8] {
        &self.data[self.start..self.end]
    }

    pub fn value(&self) -> &'a [u8] {
        &self.data[self.content..self.content_end]
    }

    pub fn expect(self, tag: u8) -> Result<Self> {
        if self.tag != tag {
            return Err(VerifyError::Format(format!(
                "Unexpected DER tag 0x{:02x}, expected 0x{tag:02x}",
                self.tag
            )));
        }
        Ok(self)
    }

    pub fn children_strict(&self) -> Result<Vec<Self>> {
        self.children_inner(false, 0)
    }

    pub fn children_ber(&self) -> Result<Vec<Self>> {
        self.children_inner(true, 0)
    }

    fn children_inner(&self, allow_indefinite: bool, depth: usize) -> Result<Vec<Self>> {
        if (self.tag & 0x20) == 0 {
            return Err(VerifyError::Format(
                "DER element is not constructed".to_owned(),
            ));
        }
        let mut out = Vec::new();
        let mut at = self.content;
        while at < self.content_end {
            let child = Self::parse_inner(self.data, at, allow_indefinite, depth + 1)?;
            if child.end > self.content_end {
                return Err(VerifyError::Format(
                    "DER child exceeds its parent".to_owned(),
                ));
            }
            at = child.end;
            out.push(child);
        }
        Ok(out)
    }

    pub fn parse_oid(self) -> Result<String> {
        let raw = self.expect(0x06)?.value();
        if raw.is_empty() || (raw[raw.len() - 1] & 0x80) != 0 {
            return Err(VerifyError::Format(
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
            return Err(VerifyError::Format(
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

pub fn sha1_digest(data: &[u8]) -> [u8; 20] {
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
pub struct BigUint {
    // Little-endian base-2^32 limbs, no trailing zero limbs.
    pub limbs: Vec<u32>,
}

impl BigUint {
    pub fn zero() -> Self {
        Self { limbs: Vec::new() }
    }

    pub fn one() -> Self {
        Self { limbs: vec![1] }
    }

    pub fn from_u64(val: u64) -> Self {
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

    pub fn from_be_bytes(bytes: &[u8]) -> Self {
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

    pub fn from_le_bytes(bytes: &[u8]) -> Self {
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

    pub fn to_be_bytes_padded(&self, len: usize) -> Result<Vec<u8>> {
        let mut out = vec![0u8; len];
        for (limb_idx, &limb) in self.limbs.iter().enumerate() {
            let bytes = limb.to_be_bytes();
            for (byte_offset, &b) in bytes.iter().rev().enumerate() {
                let pos_from_end = limb_idx * 4 + byte_offset;
                if pos_from_end < len {
                    out[len - 1 - pos_from_end] = b;
                } else if b != 0 {
                    return Err(VerifyError::Format(
                        "Integer exceeds expected modulus byte length".to_owned(),
                    ));
                }
            }
        }
        Ok(out)
    }

    pub fn bit_len(&self) -> usize {
        let Some(&top) = self.limbs.last() else {
            return 0;
        };
        (self.limbs.len() - 1) * 32 + (32 - top.leading_zeros() as usize)
    }

    pub fn is_zero(&self) -> bool {
        self.limbs.is_empty()
    }

    pub fn is_odd(&self) -> bool {
        self.limbs.first().is_some_and(|&l| (l & 1) != 0)
    }

    pub fn ge_three(&self) -> bool {
        self.limbs.len() > 1 || self.limbs.first().is_some_and(|&l| l >= 3)
    }

    pub fn bit(&self, bit_idx: usize) -> bool {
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

    pub fn add(&self, other: &Self) -> Self {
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

    pub fn sub(&self, other: &Self) -> Self {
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

    pub fn shr_bits(&self, bits: usize) -> Self {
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

    pub fn mul(&self, other: &Self) -> Self {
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

    pub fn rem(&self, modulus: &Self) -> Self {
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

    pub fn add_mod(&self, other: &Self, modulus: &Self) -> Self {
        let sum = self.rem(modulus).add(&other.rem(modulus));
        if sum.cmp_val(modulus) != std::cmp::Ordering::Less {
            sum.sub(modulus)
        } else {
            sum
        }
    }

    pub fn sub_mod(&self, other: &Self, modulus: &Self) -> Self {
        let a = self.rem(modulus);
        let b = other.rem(modulus);
        if a.cmp_val(&b) != std::cmp::Ordering::Less {
            a.sub(&b)
        } else {
            a.add(modulus).sub(&b)
        }
    }

    pub fn mul_mod(&self, other: &Self, modulus: &Self) -> Self {
        self.mul(other).rem(modulus)
    }

    pub(crate) fn modpow(&self, exp: &Self, modulus: &Self) -> Self {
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

    pub(crate) fn mod_inv_prime(&self, prime: &Self) -> Option<Self> {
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

pub fn parse_der_positive_uint(el: Der<'_>) -> Result<BigUint> {
    let raw = el.expect(0x02)?.value();
    if raw.is_empty() || (raw[0] & 0x80) != 0 {
        return Err(VerifyError::Format(
            "Invalid or negative DER RSA integer".to_owned(),
        ));
    }
    if raw.len() > 1 && raw[0] == 0x00 && (raw[1] & 0x80) == 0 {
        return Err(VerifyError::Format(
            "Non-minimal DER RSA integer encoding".to_owned(),
        ));
    }
    Ok(BigUint::from_be_bytes(raw))
}

#[derive(Debug, Clone)]
pub struct RsaPublicKey {
    pub n: BigUint,
    pub e: BigUint,
    pub n_bits: usize,
    pub k_bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EcCurve {
    P256,
    P384,
}

#[derive(Debug, Clone)]
pub struct EcPublicKey {
    pub curve: EcCurve,
    pub x: BigUint,
    pub y: BigUint,
}

#[derive(Debug, Clone)]
pub enum SigningPublicKey {
    Rsa(RsaPublicKey),
    Ecdsa(EcPublicKey),
    Ed25519([u8; 32]),
}

pub(crate) struct EcCurveParams {
    pub(crate) p: BigUint,
    pub(crate) b: BigUint,
    pub(crate) n: BigUint,
    pub(crate) gx: BigUint,
    pub(crate) gy: BigUint,
}

impl EcCurve {
    pub fn coord_len(self) -> usize {
        match self {
            Self::P256 => 32,
            Self::P384 => 48,
        }
    }

    pub(crate) fn params(self) -> EcCurveParams {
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
pub(crate) enum EcJacPoint {
    Infinity,
    Point { x: BigUint, y: BigUint, z: BigUint },
}

pub(crate) fn ec_is_on_curve(curve: &EcCurveParams, x: &BigUint, y: &BigUint) -> bool {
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

pub(crate) fn ec_shamir_mul(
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

pub fn hash_for_digest_kind(kind: DigestKind, msg: &[u8]) -> Vec<u8> {
    match kind {
        DigestKind::Sha1 => sha1_digest(msg).to_vec(),
        DigestKind::Sha256 => Sha256Hasher::digest(msg).to_vec(),
        DigestKind::Sha384 => Sha384Hasher::digest(msg).to_vec(),
        DigestKind::Sha512 => Sha512Hasher::digest(msg).to_vec(),
    }
}

pub fn verify_ecdsa_digest(key: &EcPublicKey, digest: &[u8], sig_der: &[u8]) -> Result<()> {
    let seq = Der::full(sig_der)?.expect(0x30)?.children_strict()?;
    if seq.len() != 2 {
        return Err(VerifyError::Format(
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
        return Err(VerifyError::Format(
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
        VerifyError::Format("ECDSA signature scalar is not invertible".to_owned())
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
        return Err(VerifyError::Format(
            "APK ECDSA signature verification failed (point at infinity)".to_owned(),
        ));
    };
    let rz_sq = rz_proj.mul_mod(&rz_proj, &curve.p);
    let rz_sq_inv = rz_sq
        .mod_inv_prime(&curve.p)
        .ok_or_else(|| VerifyError::Format("APK ECDSA signature verification failed".to_owned()))?;
    let rx_affine = rx_proj.mul_mod(&rz_sq_inv, &curve.p);
    if rx_affine.rem(&curve.n) != r {
        return Err(VerifyError::Format(
            "APK ECDSA signature verification failed".to_owned(),
        ));
    }
    Ok(())
}

pub fn verify_ecdsa(key: &EcPublicKey, kind: DigestKind, msg: &[u8], sig_der: &[u8]) -> Result<()> {
    let digest = hash_for_digest_kind(kind, msg);
    verify_ecdsa_digest(key, &digest, sig_der)
}

pub(crate) struct Ed25519Curve {
    pub(crate) p: BigUint,
    pub(crate) l: BigUint,
    pub(crate) d: BigUint,
    pub(crate) two_d: BigUint,
    pub(crate) sqrt_m1: BigUint,
    pub(crate) p_minus_5_div_8: BigUint,
    pub(crate) bx: BigUint,
    pub(crate) by: BigUint,
}

#[derive(Clone)]
pub(crate) struct EdPoint {
    pub(crate) x: BigUint,
    pub(crate) y: BigUint,
    pub(crate) z: BigUint,
    pub(crate) t: BigUint,
}

pub(crate) fn ed25519_curve() -> Ed25519Curve {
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

pub(crate) fn ed_decode_point(curve: &Ed25519Curve, enc: &[u8; 32]) -> Result<EdPoint> {
    let p = &curve.p;
    let mut y_bytes = *enc;
    let sign_bit = (y_bytes[31] >> 7) & 1;
    y_bytes[31] &= 0x7F;
    let y = BigUint::from_le_bytes(&y_bytes);
    if y.cmp_val(p) != std::cmp::Ordering::Less {
        return Err(VerifyError::Format(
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
            return Err(VerifyError::Format(
                "Ed25519 compressed point is not on curve".to_owned(),
            ));
        }
    }
    if x.is_zero() && sign_bit == 1 {
        return Err(VerifyError::Format(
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

pub(crate) fn ed_add(p1: &EdPoint, p2: &EdPoint, curve: &Ed25519Curve) -> EdPoint {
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

pub(crate) fn ed_neg(pt: &EdPoint, curve: &Ed25519Curve) -> EdPoint {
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

pub(crate) fn ed_scalar_mul(pt: &EdPoint, scalar: &BigUint, curve: &Ed25519Curve) -> EdPoint {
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

pub fn verify_ed25519(pubkey: &[u8; 32], msg: &[u8], sig: &[u8]) -> Result<()> {
    if sig.len() != 64 {
        return Err(VerifyError::Format(
            "Ed25519 signature must be 64 bytes".to_owned(),
        ));
    }
    let curve = ed25519_curve();
    let a_pt = ed_decode_point(&curve, pubkey)?;
    let r_bytes: [u8; 32] = sig[..32]
        .try_into()
        .map_err(|_| VerifyError::Format("Invalid Ed25519 R component".to_owned()))?;
    let s = BigUint::from_le_bytes(&sig[32..64]);
    if s.cmp_val(&curve.l) != std::cmp::Ordering::Less {
        return Err(VerifyError::Format(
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
        return Err(VerifyError::Format(
            "APK Ed25519 signature verification failed".to_owned(),
        ));
    }
    Ok(())
}

pub fn digest_message_pkcs1(kind: DigestKind, msg: &[u8]) -> (&'static [u8], Vec<u8>) {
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

pub fn verify_rsa_pkcs1_v15_digest(
    key: &RsaPublicKey,
    prefix: &[u8],
    digest: &[u8],
    sig: &[u8],
) -> Result<()> {
    if sig.len() != key.k_bytes {
        return Err(VerifyError::Format(
            "RSA PKCS#1 v1.5 signature length mismatch".to_owned(),
        ));
    }
    let s = BigUint::from_be_bytes(sig);
    if s.cmp_val(&key.n) != std::cmp::Ordering::Less {
        return Err(VerifyError::Format(
            "RSA signature integer out of modulus range".to_owned(),
        ));
    }
    let em = s.modpow(&key.e, &key.n).to_be_bytes_padded(key.k_bytes)?;
    let t_len = prefix.len() + digest.len();
    if key.k_bytes < t_len + 11 {
        return Err(VerifyError::Format(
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
        return Err(VerifyError::Format(
            "APK RSA PKCS#1 v1.5 signature verification failed".to_owned(),
        ));
    }
    Ok(())
}

pub fn verify_rsa_pkcs1_v15(
    key: &RsaPublicKey,
    kind: DigestKind,
    msg: &[u8],
    sig: &[u8],
) -> Result<()> {
    let (prefix, digest) = digest_message_pkcs1(kind, msg);
    verify_rsa_pkcs1_v15_digest(key, prefix, &digest, sig)
}

pub fn mgf1(seed: &[u8], mask_len: usize, kind: ChunkDigestKind) -> Vec<u8> {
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

pub fn verify_rsa_pss(
    key: &RsaPublicKey,
    kind: ChunkDigestKind,
    msg: &[u8],
    sig: &[u8],
) -> Result<()> {
    if sig.len() != key.k_bytes {
        return Err(VerifyError::Format(
            "RSA-PSS signature length mismatch".to_owned(),
        ));
    }
    let s = BigUint::from_be_bytes(sig);
    if s.cmp_val(&key.n) != std::cmp::Ordering::Less {
        return Err(VerifyError::Format(
            "RSA-PSS signature integer out of modulus range".to_owned(),
        ));
    }
    let em_full = s.modpow(&key.e, &key.n).to_be_bytes_padded(key.k_bytes)?;
    let em_bits = key.n_bits - 1;
    let em_len = em_bits.div_ceil(8);
    let em = if em_len < em_full.len() {
        if em_full[0] != 0 {
            return Err(VerifyError::Format(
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
        return Err(VerifyError::Format(
            "APK RSA-PSS signature verification failed".to_owned(),
        ));
    }

    let db_len = em_len - h_len - 1;
    let masked_db = &em[..db_len];
    let h = &em[db_len..em_len - 1];

    let unused_bits = 8 * em_len - em_bits;
    let top_mask = 0xFFu8 >> unused_bits;
    if (masked_db[0] & !top_mask) != 0 {
        return Err(VerifyError::Format(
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
        return Err(VerifyError::Format(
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
        return Err(VerifyError::Format(
            "APK RSA-PSS signature verification failed".to_owned(),
        ));
    }
    Ok(())
}

pub fn base64_encode(input: &[u8]) -> String {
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

pub fn encode_der_set(body: &[u8]) -> Vec<u8> {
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
