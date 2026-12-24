// SPDX-License-Identifier: GPL-3.0-only
//! Signing certificate extraction (`signer`), fail-closed verification (`verify-signature`),
//! and package registry enrollment (`register-package`).

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use clap::Args;
use serde_json::json;
use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_registry::{ApkSignerVerifier, EnrollOptions, PackageRegistry};
use zip::ZipArchive;

use crate::commands::{CliError, CliResult};

const BLOCK_MAGIC: &[u8; 16] = b"APK Sig Block 42";
const SCHEME_V2: u32 = 0x7109_871A;
const SCHEME_V3: u32 = 0xF053_68C0;
const SCHEME_V31: u32 = 0x1B93_AD61;
const MAX_EOCD_SEARCH: u64 = 0xFFFF + 22;
const MAX_SIGNING_BLOCK: u64 = 64 * 1024 * 1024;
const MAX_V1_BLOCK: u64 = 1024 * 1024;
const MAX_SIGNERS: usize = 16;
const MAX_CERTIFICATES: usize = 16;
const MAX_BER_DEPTH: usize = 16;
const OID_SIGNED_DATA: &str = "1.2.840.113549.1.7.2";

#[derive(Debug, Args)]
pub struct ApkArg {
    pub apk: PathBuf,
}

#[derive(Debug, Args)]
pub struct RegisterPackageArgs {
    #[command(flatten)]
    pub sdk: super::SdkOptions,
    pub apk: PathBuf,
    #[arg(long)]
    pub registry: PathBuf,
    #[arg(long, help = "Reject enrollment of a different package")]
    pub expected_package: Option<String>,
    #[arg(long, help = "Require these exact verified APK bytes")]
    pub expected_sha256: Option<String>,
    #[arg(long, help = "Require the currently registered SHA-256, or absent")]
    pub expected_current: Option<String>,
}

fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256Hasher::new();
    hasher.update(data);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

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
    ) -> CliResult<Self> {
        if depth > 64 {
            return Err(CliError::Message("DER nesting exceeds limit".to_owned()));
        }
        if start + 2 > data.len() {
            return Err(CliError::Message("Truncated DER element".to_owned()));
        }
        let tag = data[start];
        if (tag & 0x1F) == 0x1F {
            return Err(CliError::Message(
                "Unsupported DER high tag number".to_owned(),
            ));
        }
        let len_byte = data[start + 1];
        let mut at = start + 2;
        if (len_byte & 0x80) != 0 {
            let count = (len_byte & 0x7F) as usize;
            if count == 0 {
                if !allow_indefinite || (tag & 0x20) == 0 || depth >= MAX_BER_DEPTH {
                    return Err(CliError::Message("Unsupported DER length".to_owned()));
                }
                let mut cur = at;
                loop {
                    if cur + 2 > data.len() {
                        return Err(CliError::Message(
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
                return Err(CliError::Message("Unsupported DER length".to_owned()));
            }
            if !allow_indefinite && data[at] == 0 {
                return Err(CliError::Message("Non-minimal DER length".to_owned()));
            }
            let mut val = 0usize;
            for &b in &data[at..at + count] {
                val = (val << 8) | usize::from(b);
            }
            if !allow_indefinite && val < 128 {
                return Err(CliError::Message("Non-minimal DER length".to_owned()));
            }
            at += count;
            let end = at
                .checked_add(val)
                .ok_or_else(|| CliError::Message("DER length overflow".to_owned()))?;
            if end > data.len() {
                return Err(CliError::Message(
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
            .ok_or_else(|| CliError::Message("DER length overflow".to_owned()))?;
        if end > data.len() {
            return Err(CliError::Message(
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

    fn full(data: &'a [u8]) -> CliResult<Self> {
        let el = Self::parse_inner(data, 0, false, 0)?;
        if el.end != data.len() {
            return Err(CliError::Message(
                "Trailing bytes after DER element".to_owned(),
            ));
        }
        Ok(el)
    }

    fn full_ber(data: &'a [u8]) -> CliResult<Self> {
        let el = Self::parse_inner(data, 0, true, 0)?;
        if el.end != data.len() {
            return Err(CliError::Message(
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

    fn expect(self, tag: u8) -> CliResult<Self> {
        if self.tag != tag {
            return Err(CliError::Message(format!(
                "Unexpected DER tag 0x{:02x}, expected 0x{tag:02x}",
                self.tag
            )));
        }
        Ok(self)
    }

    fn children_ber(&self) -> CliResult<Vec<Self>> {
        if (self.tag & 0x20) == 0 {
            return Err(CliError::Message(
                "DER element is not constructed".to_owned(),
            ));
        }
        let mut out = Vec::new();
        let mut at = self.content;
        while at < self.content_end {
            let child = Self::parse_inner(self.data, at, true, 1)?;
            if child.end > self.content_end {
                return Err(CliError::Message("DER child exceeds its parent".to_owned()));
            }
            at = child.end;
            out.push(child);
        }
        Ok(out)
    }

    fn parse_oid(self) -> CliResult<String> {
        let raw = self.expect(0x06)?.value();
        if raw.is_empty() || (raw[raw.len() - 1] & 0x80) != 0 {
            return Err(CliError::Message("Empty object identifier".to_owned()));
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
            return Err(CliError::Message("Malformed object identifier".to_owned()));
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

fn read_u32_le(data: &[u8], at: usize) -> CliResult<u32> {
    let end = at
        .checked_add(4)
        .ok_or_else(|| CliError::Message("Truncated APK signing block item".to_owned()))?;
    let slice: [u8; 4] = data
        .get(at..end)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| CliError::Message("Truncated APK signing block item".to_owned()))?;
    Ok(u32::from_le_bytes(slice))
}

fn read_u64_le(data: &[u8], at: usize) -> CliResult<u64> {
    let end = at
        .checked_add(8)
        .ok_or_else(|| CliError::Message("Truncated APK signing block pair".to_owned()))?;
    let slice: [u8; 8] = data
        .get(at..end)
        .and_then(|s| s.try_into().ok())
        .ok_or_else(|| CliError::Message("Truncated APK signing block pair".to_owned()))?;
    Ok(u64::from_le_bytes(slice))
}

fn prefixed(data: &[u8], at: usize) -> CliResult<(&[u8], usize)> {
    let length = usize::try_from(read_u32_le(data, at)?)
        .map_err(|_| CliError::Message("APK signing block length overflow".to_owned()))?;
    let end = at
        .checked_add(4)
        .and_then(|v| v.checked_add(length))
        .ok_or_else(|| CliError::Message("APK signing block item overflow".to_owned()))?;
    if end > data.len() {
        return Err(CliError::Message(
            "APK signing block item exceeds its container".to_owned(),
        ));
    }
    Ok((&data[at + 4..end], end))
}

fn sequence(data: &[u8], limit: usize) -> CliResult<Vec<&[u8]>> {
    let mut items = Vec::new();
    let mut at = 0usize;
    while at < data.len() {
        let (item, next) = prefixed(data, at)?;
        items.push(item);
        if items.len() > limit {
            return Err(CliError::Message(
                "Too many APK signing block items".to_owned(),
            ));
        }
        at = next;
    }
    Ok(items)
}

fn signing_block(file: &mut File) -> CliResult<BTreeMap<u32, Vec<u8>>> {
    let size = file.seek(SeekFrom::End(0))?;
    let tail_size = size.min(MAX_EOCD_SEARCH) as usize;
    file.seek(SeekFrom::Start(size - tail_size as u64))?;
    let mut tail = vec![0u8; tail_size];
    file.read_exact(&mut tail)?;

    let eocd = tail
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .ok_or_else(|| CliError::Message("APK has no ZIP end of central directory".to_owned()))?;
    if eocd + 22 > tail.len() {
        return Err(CliError::Message(
            "APK has no ZIP end of central directory".to_owned(),
        ));
    }
    let eocd_offset = (size - tail_size as u64) + eocd as u64;
    let central = u64::from(read_u32_le(&tail, eocd + 16)?);
    if central < 32 || central > eocd_offset {
        return Ok(BTreeMap::new());
    }
    file.seek(SeekFrom::Start(central - 24))?;
    let mut footer = [0u8; 24];
    file.read_exact(&mut footer)?;
    if &footer[8..] != BLOCK_MAGIC {
        return Ok(BTreeMap::new());
    }
    let block_size = read_u64_le(&footer, 0)?;
    if !(24..=MAX_SIGNING_BLOCK).contains(&block_size) || block_size + 8 > central {
        return Err(CliError::Message(
            "APK signing block size is invalid".to_owned(),
        ));
    }
    file.seek(SeekFrom::Start(central - block_size - 8))?;
    let mut block = vec![0u8; (block_size + 8) as usize];
    file.read_exact(&mut block)?;
    if read_u64_le(&block, 0)? != block_size {
        return Err(CliError::Message(
            "APK signing block sizes disagree".to_owned(),
        ));
    }

    let mut pairs = BTreeMap::new();
    let mut at = 8usize;
    let end = block.len().saturating_sub(24);
    while at < end {
        if end - at < 12 {
            return Err(CliError::Message(
                "Truncated APK signing block pair".to_owned(),
            ));
        }
        let raw_len = read_u64_le(&block, at)?;
        let length = usize::try_from(raw_len)
            .map_err(|_| CliError::Message("APK signing block pair length overflow".to_owned()))?;
        let next = at
            .checked_add(8)
            .and_then(|v| v.checked_add(length))
            .ok_or_else(|| {
                CliError::Message("APK signing block pair length overflow".to_owned())
            })?;
        if length < 4 || next > end {
            return Err(CliError::Message(
                "APK signing block pair exceeds the block".to_owned(),
            ));
        }
        let ident = read_u32_le(&block, at + 8)?;
        pairs
            .entry(ident)
            .or_insert_with(|| block[at + 12..next].to_vec());
        at = next;
    }
    Ok(pairs)
}

fn scheme_certificates(value: &[u8]) -> CliResult<Vec<String>> {
    let (signers, _) = prefixed(value, 0)?;
    let mut digests = Vec::new();
    for signer in sequence(signers, MAX_SIGNERS)? {
        let (signed_data, _) = prefixed(signer, 0)?;
        let (_, at) = prefixed(signed_data, 0)?;
        let (certificates, _) = prefixed(signed_data, at)?;
        let chain = sequence(certificates, MAX_CERTIFICATES)?;
        if chain.is_empty() {
            return Err(CliError::Message(
                "APK signer has no certificate".to_owned(),
            ));
        }
        let cert = Der::full(chain[0])?;
        digests.push(sha256_hex(cert.raw()));
    }
    if digests.is_empty() {
        return Err(CliError::Message(
            "APK signature scheme block has no signers".to_owned(),
        ));
    }
    Ok(digests)
}

fn v1_certificates(file: File) -> CliResult<Vec<String>> {
    let mut archive = ZipArchive::new(file)?;
    let mut names = Vec::new();
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        let name = entry.name().to_owned();
        if name.starts_with("META-INF/")
            && name.matches('/').count() == 1
            && (name.to_ascii_uppercase().ends_with(".RSA")
                || name.to_ascii_uppercase().ends_with(".DSA")
                || name.to_ascii_uppercase().ends_with(".EC"))
        {
            names.push(name);
        }
    }
    names.sort();

    let mut digests = Vec::new();
    for name in names {
        let mut entry = archive.by_name(&name)?;
        if entry.size() > MAX_V1_BLOCK {
            return Err(CliError::Message(format!("{name} exceeds size limit")));
        }
        let mut raw = Vec::new();
        entry
            .by_ref()
            .take(MAX_V1_BLOCK + 1)
            .read_to_end(&mut raw)?;
        if raw.len() as u64 > MAX_V1_BLOCK {
            return Err(CliError::Message(format!("{name} exceeds size limit")));
        }

        let content = Der::full_ber(&raw)?.expect(0x30)?.children_ber()?;
        if content.len() != 2 {
            return Err(CliError::Message(format!(
                "{name} is not PKCS#7 SignedData"
            )));
        }
        let mut iter = content.into_iter();
        let oid_el = iter
            .next()
            .ok_or_else(|| CliError::Message(format!("{name} is not PKCS#7 SignedData")))?;
        let data_el = iter
            .next()
            .ok_or_else(|| CliError::Message(format!("{name} is not PKCS#7 SignedData")))?;
        if oid_el.parse_oid()? != OID_SIGNED_DATA {
            return Err(CliError::Message(format!(
                "{name} is not PKCS#7 SignedData"
            )));
        }
        let a0_children = data_el.expect(0xA0)?.children_ber()?;
        let inner_seq = a0_children
            .into_iter()
            .next()
            .ok_or_else(|| CliError::Message(format!("{name} is not PKCS#7 SignedData")))?
            .expect(0x30)?;
        let fields = inner_seq.children_ber()?;
        let certs_el = fields
            .into_iter()
            .find(|f| f.tag == 0xA0)
            .ok_or_else(|| CliError::Message(format!("{name} has no certificate")))?;
        let certs = certs_el.children_ber()?;
        let first_cert = certs
            .first()
            .ok_or_else(|| CliError::Message(format!("{name} has no certificate")))?;
        let digest = sha256_hex(first_cert.raw());
        if !digests.contains(&digest) {
            digests.push(digest);
        }
    }
    Ok(digests)
}

pub fn certificate_digests(apk: &Path) -> CliResult<Vec<String>> {
    let mut file = File::open(apk)?;
    let pairs = signing_block(&mut file)?;
    for scheme in [SCHEME_V31, SCHEME_V3, SCHEME_V2] {
        if let Some(val) = pairs.get(&scheme) {
            return scheme_certificates(val);
        }
    }
    let file2 = File::open(apk)?;
    let digests = v1_certificates(file2)?;
    if digests.is_empty() {
        return Err(CliError::Message("APK is not signed".to_owned()));
    }
    Ok(digests)
}

pub fn cmd_signer(args: ApkArg) -> CliResult<i32> {
    let certs = certificate_digests(&args.apk)?;
    println!(
        "{}",
        serde_json::to_string(&json!({ "certificates": certs }))?
    );
    Ok(0)
}

pub fn cmd_verify_signature(args: ApkArg) -> CliResult<i32> {
    use shiraz_registry::SignerVerifier as _;
    let verified = ApkSignerVerifier.verify_apk(&args.apk)?;
    println!("{}", serde_json::to_string(&verified)?);
    Ok(0)
}

pub fn cmd_register_package(args: RegisterPackageArgs) -> CliResult<i32> {
    let reg = PackageRegistry::open(&args.registry)?;
    let enrolled = reg.enroll_with_sdk(
        &args.apk,
        &ApkSignerVerifier,
        EnrollOptions {
            expected_package: args.expected_package.as_deref(),
            expected_sha256: args.expected_sha256.as_deref(),
            expected_current: args.expected_current.as_deref(),
        },
        args.sdk.use_sdk.unwrap_or_default(),
    )?;
    println!("{}", serde_json::to_string(&enrolled)?);
    Ok(0)
}
