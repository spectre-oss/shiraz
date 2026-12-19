// SPDX-License-Identifier: GPL-3.0-only
//! Bounded `index-v1.jar` verifier, `index-v1.json` parser, catalog builder, and APK digest check.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashSet};
use std::io::{Cursor, Read, Seek};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_verify::{
    DigestKind, base64_encode, format_lower_hex, hash_for_digest_kind,
    v1_jar::parse_jar_manifest_sections,
};
use zip::ZipArchive;

use crate::{
    API_LEVEL, FDroidError, HOST_ABI, INDEX_NAME, MAX_APK, MAX_INDEX_JAR, MAX_INDEX_JSON,
    MAX_SIGNATURE_FILE, REPO, REPO_FINGERPRINT, Result, pkcs7::verify_pkcs7,
};

/// Maximum number of ZIP entries allowed inside `index-v1.jar`.
pub const MAX_INDEX_JAR_ENTRIES: usize = 16;
/// Maximum number of recent releases retained per catalog app.
pub const MAX_RELEASES: usize = 16;
/// Maximum character length for sanitized plain-text descriptions.
pub const DEFAULT_DESCRIPTION_LIMIT: usize = 4000;
/// Maximum allowed length for HTTPS URLs retained in catalog entries.
pub const MAX_URL_LEN: usize = 2048;

/// Verified F-Droid catalog metadata and selected app entries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Catalog {
    pub repo: CatalogRepo,
    pub apps: Vec<CatalogApp>,
}

/// Repository header inside a built catalog.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CatalogRepo {
    pub name: Option<String>,
    pub address: String,
    pub timestamp: Option<Value>,
    pub fingerprint: String,
}

/// One signed APK release entry retained for update verification.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CatalogRelease {
    pub version_code: i64,
    pub sha256: String,
    pub signer: String,
}

/// One application entry in the built catalog (schema-compatible with `fdroid.py`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CatalogApp {
    #[serde(rename = "packageName")]
    pub package_name: String,
    pub name: String,
    pub summary: String,
    pub description: String,
    #[serde(rename = "authorName")]
    pub author_name: Option<String>,
    #[serde(rename = "sourceCode")]
    pub source_code: Option<String>,
    #[serde(rename = "antiFeatures")]
    pub anti_features: Vec<String>,
    pub screenshots: Vec<String>,
    pub license: Option<Value>,
    pub categories: Vec<Value>,
    #[serde(rename = "iconURL")]
    pub icon_url: Option<String>,
    #[serde(rename = "lastUpdated")]
    pub last_updated: Option<Value>,
    pub added: Option<Value>,
    #[serde(rename = "versionName")]
    pub version_name: Option<Value>,
    #[serde(rename = "versionCode")]
    pub version_code: Option<i64>,
    #[serde(rename = "apkName")]
    pub apk_name: Option<String>,
    pub sha256: Option<String>,
    pub size: Option<u64>,
    pub nativecode: Vec<String>,
    #[serde(rename = "minSdk")]
    pub min_sdk: Option<Value>,
    pub compatible: bool,
    pub reason: Option<String>,
    #[serde(rename = "webURL")]
    pub web_url: String,
    pub releases: Vec<CatalogRelease>,
}

/// Validate an F-Droid package name matching `[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z0-9_]+)+`.
pub fn is_valid_package_name(s: &str) -> bool {
    if s.is_empty() || !s.is_ascii() {
        return false;
    }
    let mut parts = s.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    let first_bytes = first.as_bytes();
    let Some((&lead, rest)) = first_bytes.split_first() else {
        return false;
    };
    if !lead.is_ascii_alphabetic()
        || !rest
            .iter()
            .copied()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return false;
    }
    let mut extra = 0usize;
    for part in parts {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return false;
        }
        extra += 1;
    }
    extra >= 1
}

/// Validate a 64-character lowercase hexadecimal SHA-256 string.
pub fn is_lower_hex_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_safe_sf_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("META-INF/") else {
        return false;
    };
    let Some(stem) = rest.strip_suffix(".SF") else {
        return false;
    };
    !stem.is_empty()
        && stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn read_bounded<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
    limit: u64,
) -> Result<Vec<u8>> {
    let mut entry = archive
        .by_name(name)
        .map_err(|err| FDroidError::Format(format!("Invalid archive entry {name}: {err}")))?;
    let declared = entry.size();
    if declared > limit {
        return Err(FDroidError::Format(format!("{name} exceeds {limit} bytes")));
    }
    let mut out = Vec::new();
    entry
        .by_ref()
        .take(limit.saturating_add(1))
        .read_to_end(&mut out)?;
    if out.len() as u64 > limit || out.len() as u64 != declared {
        return Err(FDroidError::Format(format!(
            "{name} size does not match its directory entry"
        )));
    }
    Ok(out)
}

/// Verify an `index-v1.jar` using the pinned default `f-droid.org` certificate fingerprint.
pub fn verify_index_jar_with_default_pin(data: &[u8]) -> Result<Vec<u8>> {
    verify_index_jar(data, REPO_FINGERPRINT)
}

/// Verify a signed `index-v1.jar` against `fingerprint` and return the verified `index-v1.json` bytes.
pub fn verify_index_jar(data: &[u8], fingerprint: &str) -> Result<Vec<u8>> {
    if data.len() as u64 > MAX_INDEX_JAR {
        return Err(FDroidError::Format(format!(
            "Repository index JAR exceeds {MAX_INDEX_JAR} bytes"
        )));
    }
    let mut archive = ZipArchive::new(Cursor::new(data)).map_err(|err| {
        FDroidError::Format(format!("Repository index is not a ZIP archive: {err}"))
    })?;
    let entry_count = archive.len();
    if entry_count > MAX_INDEX_JAR_ENTRIES {
        return Err(FDroidError::Format(
            "Unexpected repository index archive layout".to_owned(),
        ));
    }

    let mut names = HashSet::with_capacity(entry_count);
    let mut signature_files = Vec::new();
    for i in 0..entry_count {
        let entry = archive
            .by_index(i)
            .map_err(|err| FDroidError::Format(format!("Invalid archive entry: {err}")))?;
        let name = entry.name().to_owned();
        if !names.insert(name.clone()) {
            return Err(FDroidError::Format(
                "Unexpected repository index archive layout".to_owned(),
            ));
        }
        if is_safe_sf_name(&name) {
            signature_files.push(name);
        }
    }

    if signature_files.len() != 1
        || !names.contains(INDEX_NAME)
        || !names.contains("META-INF/MANIFEST.MF")
    {
        return Err(FDroidError::Format(
            "Repository index archive lacks one signature, manifest or index".to_owned(),
        ));
    }
    let sf_name = &signature_files[0];
    let block_name = format!("{}.RSA", &sf_name[..sf_name.len() - 3]);
    if !names.contains(&block_name) {
        return Err(FDroidError::Format(
            "Repository index signature is not RSA".to_owned(),
        ));
    }

    let signed = read_bounded(&mut archive, sf_name, MAX_SIGNATURE_FILE)?;
    let block = read_bounded(&mut archive, &block_name, MAX_SIGNATURE_FILE)?;
    let manifest = read_bounded(&mut archive, "META-INF/MANIFEST.MF", MAX_SIGNATURE_FILE)?;
    verify_pkcs7(&block, &signed, fingerprint)?;

    let sf_sections = parse_jar_manifest_sections(&signed)?;
    let main = sf_sections.first().ok_or_else(|| {
        FDroidError::Format("Signature file does not match the JAR manifest".to_owned())
    })?;

    // Strongest digest the signature file offers (SHA-256 preferred over SHA-1).
    let (digest_kind, label) = if main.contains_key("SHA-256-Digest-Manifest") {
        (DigestKind::Sha256, "SHA-256")
    } else if main.contains_key("SHA1-Digest-Manifest") {
        (DigestKind::Sha1, "SHA1")
    } else {
        return Err(FDroidError::Format(
            "Signature file does not match the JAR manifest".to_owned(),
        ));
    };
    let manifest_key = format!("{label}-Digest-Manifest");
    let expected_manifest = main.get(&manifest_key).ok_or_else(|| {
        FDroidError::Format("Signature file does not match the JAR manifest".to_owned())
    })?;
    let actual_manifest = base64_encode(&hash_for_digest_kind(digest_kind, &manifest));
    if actual_manifest != *expected_manifest {
        return Err(FDroidError::Format(
            "Signature file does not match the JAR manifest".to_owned(),
        ));
    }

    let manifest_sections = parse_jar_manifest_sections(&manifest)?;
    let index_entries: Vec<&BTreeMap<String, String>> = manifest_sections
        .iter()
        .filter(|s| s.get("Name").map(String::as_str) == Some(INDEX_NAME))
        .collect();
    let entry_key = format!("{label}-Digest");
    if index_entries.len() != 1 || !index_entries[0].contains_key(&entry_key) {
        return Err(FDroidError::Format(
            "JAR manifest lacks the index digest".to_owned(),
        ));
    }
    let expected_index = index_entries[0]
        .get(&entry_key)
        .ok_or_else(|| FDroidError::Format("JAR manifest lacks the index digest".to_owned()))?;

    let index = read_bounded(&mut archive, INDEX_NAME, MAX_INDEX_JSON)?;
    let actual_index = base64_encode(&hash_for_digest_kind(digest_kind, &index));
    if actual_index != *expected_index {
        return Err(FDroidError::Format(
            "Repository index does not match its signed digest".to_owned(),
        ));
    }
    Ok(index)
}

/// Verify an in-memory APK byte slice against an expected lowercase SHA-256 hex digest and `MAX_APK`.
pub fn verify_apk_bytes(bytes: &[u8], expected_sha256: &str) -> Result<String> {
    if bytes.len() as u64 > MAX_APK {
        return Err(FDroidError::Format(format!("APK exceeds {MAX_APK} bytes")));
    }
    if !is_lower_hex_sha256(expected_sha256) {
        return Err(FDroidError::Format(
            "Expected SHA-256 digest is invalid".to_owned(),
        ));
    }
    let actual = format_lower_hex(&Sha256Hasher::digest(bytes));
    if actual != expected_sha256 {
        return Err(FDroidError::Format(format!(
            "APK SHA-256 {actual} does not match the signed index"
        )));
    }
    Ok(actual)
}

/// Accept only bounded `https://` URLs.
pub fn https_url(value: Option<&Value>) -> Option<String> {
    let s = value?.as_str()?;
    if s.starts_with("https://") && s.len() <= MAX_URL_LEN {
        Some(s.to_owned())
    } else {
        None
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return Some(0);
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn find_closing_tag(lower_bytes: &[u8], from: usize, tag_name: &str) -> Option<(usize, usize)> {
    // Search for `</{tag_name}\s*>` within 65536 bytes of `from`.
    let limit = lower_bytes.len().min(from.saturating_add(65_536));
    let haystack = &lower_bytes[from..limit];
    let needle = format!("</{tag_name}");
    let needle_bytes = needle.as_bytes();
    let mut offset = 0usize;
    while let Some(rel) = find_subslice(&haystack[offset..], needle_bytes) {
        let start = offset + rel;
        let mut idx = start + needle_bytes.len();
        while idx < haystack.len() && haystack[idx].is_ascii_whitespace() {
            idx += 1;
        }
        if idx < haystack.len() && haystack[idx] == b'>' {
            return Some((from + start, from + idx + 1));
        }
        offset = start + needle_bytes.len();
    }
    None
}

fn is_tag_boundary(b: u8) -> bool {
    b.is_ascii_whitespace() || b == b'>' || b == b'/'
}

fn strip_script_and_style(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let lower_bytes = lower.as_bytes();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let mut matched_end = None;
            for tag in ["script", "style"] {
                let tag_bytes = tag.as_bytes();
                let open_len = 1 + tag_bytes.len();
                if i + open_len <= lower_bytes.len()
                    && &lower_bytes[i + 1..i + open_len] == tag_bytes
                    && (i + open_len == bytes.len() || is_tag_boundary(bytes[i + open_len]))
                    && let Some(open_gt_rel) =
                        lower_bytes[i + open_len..].iter().position(|&b| b == b'>')
                {
                    let body_start = i + open_len + open_gt_rel + 1;
                    if let Some((_close_start, close_end)) =
                        find_closing_tag(lower_bytes, body_start, tag)
                    {
                        matched_end = Some(close_end);
                        break;
                    }
                }
            }
            if let Some(end) = matched_end {
                i = end;
                continue;
            }
        }
        if let Some(c) = input[i..].chars().next() {
            out.push(c);
            i += c.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// Convert an HTML fragment from catalog descriptions into bounded readable plain text.
pub fn plain_text(value: &str, limit: usize) -> String {
    let stripped = strip_script_and_style(value);
    let mut text = String::with_capacity(stripped.len());
    let bytes = stripped.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let max_scan = bytes.len().min(i.saturating_add(514));
            if let Some(rel_gt) = bytes[i + 1..max_scan].iter().position(|&b| b == b'>')
                && rel_gt <= 512
                && let Ok(inner) = std::str::from_utf8(&bytes[i + 1..i + 1 + rel_gt])
            {
                let inner_lower = inner.to_ascii_lowercase();
                let inner_trimmed = inner_lower.trim_end();
                if inner_trimmed == "br"
                    || inner_trimmed == "br/"
                    || inner_trimmed == "br /"
                    || inner_lower == "/p"
                    || inner_lower == "/li"
                {
                    text.push('\n');
                } else if inner_lower == "li"
                    || inner_lower.strip_prefix("li").is_some_and(|rest| {
                        rest.starts_with(char::is_whitespace) || rest.starts_with('/')
                    })
                {
                    text.push_str("\n• ");
                }
                i += rel_gt + 2;
                continue;
            }
        }
        if let Some(c) = stripped[i..].chars().next() {
            text.push(c);
            i += c.len_utf8();
        } else {
            break;
        }
    }

    let decoded = text
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ")
        .replace("&amp;", "&");

    // Collapse `\n[ \t]*\n[\s]*` into `\n\n`.
    let mut collapsed = String::with_capacity(decoded.len());
    let chars: Vec<char> = decoded.chars().collect();
    let mut idx = 0usize;
    while idx < chars.len() {
        if chars[idx] == '\n' {
            let mut j = idx + 1;
            while j < chars.len() && (chars[j] == ' ' || chars[j] == '\t') {
                j += 1;
            }
            if j < chars.len() && chars[j] == '\n' {
                j += 1;
                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                collapsed.push_str("\n\n");
                idx = j;
                continue;
            }
        }
        collapsed.push(chars[idx]);
        idx += 1;
    }

    let trimmed = collapsed.trim();
    let total_chars = trimmed.chars().count();
    if total_chars > limit {
        let mut out: String = trimmed.chars().take(limit).collect();
        while out.ends_with(char::is_whitespace) {
            out.pop();
        }
        out.push('…');
        out
    } else {
        trimmed.to_owned()
    }
}

fn parse_i64_flexible(value: Option<&Value>) -> Option<i64> {
    match value? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse::<i64>().ok(),
        _ => None,
    }
}

fn package_version_code(pkg: &Value) -> i64 {
    pkg.get("versionCode").and_then(Value::as_i64).unwrap_or(0)
}

fn localized<'a>(app: &'a Value, key: &str) -> (Option<&'a Value>, Option<String>) {
    let Some(loc_map) = app.get("localized").and_then(Value::as_object) else {
        return (None, None);
    };
    let mut ordered: Vec<&str> = Vec::with_capacity(3 + loc_map.len());
    for preferred in ["en-US", "en", "en-GB"] {
        if loc_map.contains_key(preferred) {
            ordered.push(preferred);
        }
    }
    let mut rest: Vec<&str> = loc_map
        .keys()
        .map(String::as_str)
        .filter(|k| !matches!(*k, "en-US" | "en" | "en-GB"))
        .collect();
    rest.sort_unstable();
    ordered.extend(rest);

    for locale in ordered {
        if let Some(val) = loc_map
            .get(locale)
            .and_then(Value::as_object)
            .and_then(|obj| obj.get(key))
            && is_truthy(val)
        {
            return (Some(val), Some(locale.to_owned()));
        }
    }
    (None, None)
}

fn is_truthy(val: &Value) -> bool {
    match val {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn non_empty_str(val: Option<&Value>) -> Option<&str> {
    val.and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn string_list(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Select the best APK entry for Shiraz (`API_LEVEL`, `HOST_ABI`), returning `(package, reason)`.
///
/// `reason` is `None` when the returned package is compatible; otherwise it explains why no
/// compatible APK could be selected.
pub fn choose_package(app: &Value, packages: &[Value]) -> (Option<Value>, Option<String>) {
    let ceiling = parse_i64_flexible(app.get("suggestedVersionCode"));
    let mut candidates: Vec<&Value> = packages.iter().collect();
    candidates.sort_by_key(|p| std::cmp::Reverse(package_version_code(p)));

    if let Some(max_vc) = ceiling
        && candidates.iter().any(|p| package_version_code(p) <= max_vc)
    {
        candidates.retain(|p| package_version_code(p) <= max_vc);
    }

    let mut reason = "No APK listed".to_owned();
    for package in &candidates {
        let native = string_list(package.get("nativecode"));
        if !native.is_empty() && !native.iter().any(|abi| abi == HOST_ABI) {
            reason = format!("Native code only for {}", native.join(", "));
            continue;
        }
        let min_sdk = parse_i64_flexible(package.get("minSdkVersion")).unwrap_or(1);
        if min_sdk > API_LEVEL {
            reason = format!("Requires Android API {min_sdk}");
            continue;
        }
        let hash_type = package.get("hashType").and_then(Value::as_str);
        let hash = package.get("hash").and_then(Value::as_str).unwrap_or("");
        if hash_type != Some("sha256") || !is_lower_hex_sha256(hash) {
            reason = "APK has no SHA-256 hash".to_owned();
            continue;
        }
        return (Some((*package).clone()), None);
    }

    (candidates.first().map(|p| (*p).clone()), Some(reason))
}

/// Return up to `MAX_RELEASES` newest listed APKs with valid SHA-256 and signer digests.
pub fn releases(packages: &[Value]) -> Vec<CatalogRelease> {
    let mut sorted: Vec<&Value> = packages.iter().collect();
    sorted.sort_by_key(|p| std::cmp::Reverse(package_version_code(p)));

    let mut result = Vec::new();
    for package in sorted {
        if package.get("hashType").and_then(Value::as_str) != Some("sha256") {
            continue;
        }
        let Some(code) = package.get("versionCode").and_then(Value::as_i64) else {
            continue;
        };
        let Some(digest) = package.get("hash").and_then(Value::as_str) else {
            continue;
        };
        let Some(signer) = package.get("signer").and_then(Value::as_str) else {
            continue;
        };
        if !is_lower_hex_sha256(digest) || !is_lower_hex_sha256(signer) {
            continue;
        }
        result.push(CatalogRelease {
            version_code: code,
            sha256: digest.to_owned(),
            signer: signer.to_owned(),
        });
        if result.len() == MAX_RELEASES {
            break;
        }
    }
    result
}

/// Parse verified `index-v1.json` bytes into a normalized catalog compatible with `fdroid.py`.
pub fn build_catalog(index: &[u8], address: &str) -> Result<Catalog> {
    let data: Value = serde_json::from_slice(index)?;
    let repo_obj = data.get("repo").and_then(Value::as_object);
    let packages_map = data.get("packages").and_then(Value::as_object);
    let web_base = repo_obj
        .and_then(|r| r.get("webBaseUrl"))
        .and_then(Value::as_str)
        .unwrap_or("https://f-droid.org/packages");

    let mut apps = Vec::new();
    if let Some(app_list) = data.get("apps").and_then(Value::as_array) {
        for app in app_list {
            let Some(name) = app.get("packageName").and_then(Value::as_str) else {
                continue;
            };
            if !is_valid_package_name(name) {
                continue;
            }
            let empty = Vec::new();
            let listed = packages_map
                .and_then(|m| m.get(name))
                .and_then(Value::as_array)
                .unwrap_or(&empty);
            let (Some(package), reason) = choose_package(app, listed) else {
                continue;
            };

            let title = non_empty_str(app.get("name"))
                .or_else(|| non_empty_str(localized(app, "name").0))
                .unwrap_or(name)
                .to_owned();
            let summary = non_empty_str(app.get("summary"))
                .or_else(|| non_empty_str(localized(app, "summary").0))
                .unwrap_or("")
                .to_owned();
            let (loc_icon, loc_icon_locale) = localized(app, "icon");
            let icon_url = if let (Some(icon_str), Some(locale)) =
                (non_empty_str(loc_icon), loc_icon_locale)
            {
                Some(format!("{address}/{name}/{locale}/{icon_str}"))
            } else {
                non_empty_str(app.get("icon"))
                    .map(|icon_str| format!("{address}/icons-640/{icon_str}"))
            };

            let (loc_desc, _) = localized(app, "description");
            let desc_src = non_empty_str(loc_desc)
                .or_else(|| non_empty_str(app.get("description")))
                .unwrap_or("");
            let description = plain_text(desc_src, DEFAULT_DESCRIPTION_LIMIT);

            let (loc_shots, shot_locale) = localized(app, "phoneScreenshots");
            let screenshots = match (loc_shots.and_then(Value::as_array), shot_locale) {
                (Some(shots), Some(locale)) => shots
                    .iter()
                    .take(6)
                    .filter_map(Value::as_str)
                    .filter(|s| !s.contains('/') && !s.starts_with('.'))
                    .map(|s| format!("{address}/{name}/{locale}/phoneScreenshots/{s}"))
                    .collect(),
                _ => Vec::new(),
            };

            let author_name = app
                .get("authorName")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let source_code = https_url(app.get("sourceCode"));
            let anti_features = string_list(app.get("antiFeatures"));
            let license = app.get("license").cloned();
            let categories = app
                .get("categories")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let last_updated = app.get("lastUpdated").cloned();
            let added = app.get("added").cloned();

            let version_name = package.get("versionName").cloned();
            let version_code = package.get("versionCode").and_then(Value::as_i64);
            let apk_name = package
                .get("apkName")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let sha256 = package
                .get("hash")
                .and_then(Value::as_str)
                .map(str::to_owned);
            let size = package.get("size").and_then(Value::as_u64);
            let nativecode = string_list(package.get("nativecode"));
            let min_sdk = package.get("minSdkVersion").cloned();
            let compatible = reason.is_none();

            apps.push(CatalogApp {
                package_name: name.to_owned(),
                name: title,
                summary,
                description,
                author_name,
                source_code,
                anti_features,
                screenshots,
                license,
                categories,
                icon_url,
                last_updated,
                added,
                version_name,
                version_code,
                apk_name,
                sha256,
                size,
                nativecode,
                min_sdk,
                compatible,
                reason,
                web_url: format!("{web_base}/{name}/"),
                releases: releases(listed),
            });
        }
    }

    apps.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.package_name.cmp(&b.package_name))
    });

    Ok(Catalog {
        repo: CatalogRepo {
            name: repo_obj
                .and_then(|r| r.get("name"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            address: address.to_owned(),
            timestamp: repo_obj.and_then(|r| r.get("timestamp")).cloned(),
            fingerprint: REPO_FINGERPRINT.to_owned(),
        },
        apps,
    })
}

/// Convenience wrapper using the default `REPO` address.
pub fn build_default_catalog(index: &[u8]) -> Result<Catalog> {
    build_catalog(index, REPO)
}
