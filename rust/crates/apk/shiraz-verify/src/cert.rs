// SPDX-License-Identifier: GPL-3.0-only
//! X.509 certificate extraction, SubjectPublicKeyInfo parsing, and SKI lookup.

#![forbid(unsafe_code)]

use crate::crypto::{
    BigUint, Der, EcCurve, EcPublicKey, MAX_RSA_BITS, MAX_RSA_EXPONENT_BITS, MIN_RSA_BITS,
    OID_CURVE_P256, OID_CURVE_P384, OID_EC_PUBLIC_KEY, OID_ED25519, OID_EXT_SKI,
    OID_RSA_ENCRYPTION, OID_RSASSA_PSS, RsaPublicKey, SigningPublicKey, ec_is_on_curve,
    ed_decode_point, ed25519_curve, parse_der_positive_uint,
};
use crate::{Result, VerifyError};

pub fn parse_signing_spki(spki_der: &[u8]) -> Result<SigningPublicKey> {
    let seq = Der::full(spki_der)?.expect(0x30)?.children_strict()?;
    if seq.len() != 2 {
        return Err(VerifyError::Format(
            "Malformed SubjectPublicKeyInfo".to_owned(),
        ));
    }
    let alg_seq = seq[0].clone().expect(0x30)?.children_strict()?;
    if alg_seq.is_empty() {
        return Err(VerifyError::Format(
            "Malformed SubjectPublicKeyInfo algorithm".to_owned(),
        ));
    }
    let alg_oid = alg_seq[0].clone().parse_oid()?;
    let bits = seq[1].clone().expect(0x03)?.value();
    if bits.is_empty() || bits[0] != 0 {
        return Err(VerifyError::Format(
            "Malformed SubjectPublicKeyInfo BIT STRING".to_owned(),
        ));
    }
    let raw_key = &bits[1..];
    match alg_oid.as_str() {
        OID_RSA_ENCRYPTION | OID_RSASSA_PSS => {
            let rsa_seq = Der::full(raw_key)?.expect(0x30)?.children_strict()?;
            if rsa_seq.len() != 2 {
                return Err(VerifyError::Format("Malformed RSA public key".to_owned()));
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
                return Err(VerifyError::Format(
                    "APK RSA public key is invalid or below 1024-bit minimum".to_owned(),
                ));
            }
            if e_bits > MAX_RSA_EXPONENT_BITS {
                return Err(VerifyError::Format(format!(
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
                return Err(VerifyError::Format(
                    "EC SubjectPublicKeyInfo missing curve parameter".to_owned(),
                ));
            }
            let curve_oid = alg_seq[1].clone().parse_oid()?;
            let curve = match curve_oid.as_str() {
                OID_CURVE_P256 => EcCurve::P256,
                OID_CURVE_P384 => EcCurve::P384,
                _ => {
                    return Err(VerifyError::Format(format!(
                        "Unsupported EC curve OID: {curve_oid}"
                    )));
                }
            };
            let coord_len = curve.coord_len();
            if raw_key.len() != 1 + 2 * coord_len || raw_key[0] != 0x04 {
                return Err(VerifyError::Format(
                    "EC public key must be an uncompressed SEC1 point".to_owned(),
                ));
            }
            let x = BigUint::from_be_bytes(&raw_key[1..1 + coord_len]);
            let y = BigUint::from_be_bytes(&raw_key[1 + coord_len..]);
            let params = curve.params();
            if !ec_is_on_curve(&params, &x, &y) {
                return Err(VerifyError::Format(
                    "EC public key point is not on curve".to_owned(),
                ));
            }
            Ok(SigningPublicKey::Ecdsa(EcPublicKey { curve, x, y }))
        }
        OID_ED25519 => {
            if alg_seq.len() > 1
                && (alg_seq.len() != 2 || alg_seq[1].tag != 0x05 || !alg_seq[1].value().is_empty())
            {
                return Err(VerifyError::Format(
                    "Invalid Ed25519 SubjectPublicKeyInfo parameters".to_owned(),
                ));
            }
            let key_bytes: [u8; 32] = raw_key.try_into().map_err(|_| {
                VerifyError::Format("Ed25519 public key must be 32 bytes".to_owned())
            })?;
            let curve = ed25519_curve();
            let _ = ed_decode_point(&curve, &key_bytes)?;
            Ok(SigningPublicKey::Ed25519(key_bytes))
        }
        _ => Err(VerifyError::Format(format!(
            "Unsupported APK signing public key algorithm: {alg_oid}"
        ))),
    }
}

pub struct CertInfo<'a> {
    pub raw: &'a [u8],
    pub serial_raw: &'a [u8],
    pub issuer_raw: &'a [u8],
    pub spki_raw: &'a [u8],
    pub ski: Option<Vec<u8>>,
    pub pub_key: SigningPublicKey,
}

pub fn extract_cert_info(cert_der: &[u8]) -> Result<CertInfo<'_>> {
    let outer = Der::full(cert_der)?.expect(0x30)?;
    let cert_raw = outer.raw();
    let cert_children = outer.children_strict()?;
    if cert_children.len() != 3 {
        return Err(VerifyError::Format(
            "Malformed X.509 certificate".to_owned(),
        ));
    }
    let tbs = cert_children[0].clone().expect(0x30)?.children_strict()?;
    let idx = usize::from(tbs.first().is_some_and(|f| f.tag == 0xA0));
    if tbs.len() < idx + 6 {
        return Err(VerifyError::Format(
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
                            .ok_or_else(|| VerifyError::Format("Malformed SKI ext".to_owned()))?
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
