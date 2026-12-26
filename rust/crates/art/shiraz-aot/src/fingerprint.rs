// SPDX-License-Identifier: GPL-3.0-only
//! AOT fingerprint schemas, Python-compatible canonical JSON hashing, and ELF/stat helpers.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_platform::abi::current_machine;
use shiraz_platform::paths::{cache_home, current_env};
use shiraz_types::HostOs;

use crate::error::{AotError, Result};

pub const BOOT_JARS: [&str; 5] = [
    "core-oj-hostdex.jar",
    "core-libart-hostdex.jar",
    "okhttp-hostdex.jar",
    "bouncycastle-hostdex.jar",
    "wolfssljni-hostdex.jar",
];

pub const BUNDLED_TTF_FONTS: [&str; 9] = [
    "NotoSansArabic-Regular.ttf",
    "NotoSansArabic-Bold.ttf",
    "NotoSansHebrew-Regular.ttf",
    "NotoSansHebrew-Bold.ttf",
    "NotoSans-Regular.ttf",
    "NotoSans-Bold.ttf",
    "NotoSansSymbols-Regular.ttf",
    "NotoSansSymbols2-Regular.ttf",
    "NotoColorEmoji.ttf",
];

pub const DEFAULT_WARM_MAX_BYTES: usize = 384 * 1024 * 1024;

/// The managed class path contains both the SDK overrides and their framework.
pub fn sdk_overlay_name() -> String {
    format!(
        "shiraz-sdk-{}.jar",
        shiraz_types::android::SdkLevel::default()
    )
}

/// Use the same input, dex location, OAT stem and class loader context throughout.
/// Low-level users without a managed SDK retain the plain framework.
pub(crate) fn framework_name(stage: &Path) -> String {
    let bundle = sdk_overlay_name();
    if std::fs::symlink_metadata(stage.join(&bundle)).is_ok_and(|m| m.is_file()) {
        bundle
    } else {
        "shiraz-framework.jar".into()
    }
}

type ShaCacheMap = HashMap<(PathBuf, u64, i128), String>;
static SHA_CACHE: OnceLock<Mutex<ShaCacheMap>> = OnceLock::new();

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSig {
    pub path: String,
    pub size: u64,
    pub mtime_ns: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BootFingerprint {
    pub version: u32,
    pub isa: String,
    pub compiler: FileSig,
    pub jars: BTreeMap<String, FileSig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameworkFingerprint {
    pub version: u32,
    pub boot_hash: String,
    pub framework_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarmPoolFingerprint {
    pub version: u32,
    pub warm_pool_sha256: String,
    pub framework_hash: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppFingerprint {
    pub version: u32,
    pub apk_sha256: String,
    pub framework_hash: String,
    pub compiler_filter: String,
}

/// Maps a machine architecture string (`x86_64`, `aarch64`, `arm64`) to ART ISA name.
pub fn art_isa_for_machine(machine: &str) -> Result<&'static str> {
    match machine {
        "x86_64" => Ok("x86_64"),
        "aarch64" | "arm64" => Ok("arm64"),
        _ => Err(AotError::UnsupportedArch(machine.to_owned())),
    }
}

/// Returns the active host ART ISA (`"x86_64"` or `"arm64"`).
pub fn art_isa() -> Result<&'static str> {
    let machine = current_machine();
    art_isa_for_machine(&machine)
}

/// Resolves `$XDG_CACHE_HOME/shiraz/aot` (Linux XDG convention matching `aot_cache.py`).
pub fn aot_cache_root(env: Option<&BTreeMap<String, String>>) -> Result<PathBuf> {
    let owned_env;
    let env_ref = match env {
        Some(e) => e,
        None => {
            owned_env = current_env();
            &owned_env
        }
    };
    let base = cache_home(env_ref, HostOs::Linux)?;
    Ok(PathBuf::from(base).join("aot"))
}

/// Checks whether `path` is a regular file (following symlinks) >= 16 bytes with `\x7fELF` header.
pub fn verify_elf(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() < 16 {
        return false;
    }
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 4];
    file.read_exact(&mut magic).is_ok() && magic == *b"\x7fELF"
}

/// Returns `(size, mtime_ns)` for `path` (following symlinks), or `None` if unavailable.
pub fn stat_sig(path: &Path) -> Option<(u64, i128)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), metadata_mtime_ns(&meta)))
}

#[cfg(unix)]
fn metadata_mtime_ns(meta: &std::fs::Metadata) -> i128 {
    use std::os::unix::fs::MetadataExt;
    (meta.mtime() as i128) * 1_000_000_000 + (meta.mtime_nsec() as i128)
}

#[cfg(not(unix))]
fn metadata_mtime_ns(meta: &std::fs::Metadata) -> i128 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i128)
        .unwrap_or(0)
}

/// Returns a `FileSig` matching `aot_cache._file_sig(path)`.
pub fn file_sig(path: &Path) -> Result<FileSig> {
    let meta = std::fs::metadata(path).map_err(|err| AotError::io(path, err))?;
    let ns = metadata_mtime_ns(&meta).clamp(i64::MIN as i128, i64::MAX as i128) as i64;
    Ok(FileSig {
        path: path.to_string_lossy().into_owned(),
        size: meta.len(),
        mtime_ns: ns,
    })
}

/// Computes SHA-256 hex digest of `path`, memoized by `(path, size, mtime_ns)`.
pub fn sha256_file_cached(path: &Path) -> Result<String> {
    let meta = std::fs::metadata(path).map_err(|err| AotError::io(path, err))?;
    let key = (path.to_path_buf(), meta.len(), metadata_mtime_ns(&meta));
    let cache = SHA_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(cached) = cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&key)
        .cloned()
    {
        return Ok(cached);
    }

    let mut file = File::open(path).map_err(|err| AotError::io(path, err))?;
    let mut hasher = Sha256Hasher::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|err| AotError::io(path, err))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hex_lower(&hasher.finalize());
    cache
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(key, digest.clone());
    Ok(digest)
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn format_python_json_string(s: &str, out: &mut String) {
    use std::fmt::Write as _;
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || (c as u32) >= 0x7f => {
                let code = c as u32;
                if code < 0x10000 {
                    let _ = write!(out, "\\u{code:04x}");
                } else {
                    let n = code - 0x10000;
                    let hi = 0xd800 + ((n >> 10) & 0x3ff);
                    let lo = 0xdc00 + (n & 0x3ff);
                    let _ = write!(out, "\\u{hi:04x}\\u{lo:04x}");
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write_python_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(n) => out.push_str(&n.to_string()),
        Value::String(s) => format_python_json_string(s, out),
        Value::Array(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push_str(", ");
                }
                write_python_json(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for (idx, key) in keys.iter().enumerate() {
                if idx > 0 {
                    out.push_str(", ");
                }
                format_python_json_string(key, out);
                out.push_str(": ");
                if let Some(val) = map.get(*key) {
                    write_python_json(val, out);
                }
            }
            out.push('}');
        }
    }
}

/// Formats `value` identically to Python `json.dumps(value, sort_keys=True, ensure_ascii=True)`.
pub fn python_json_dumps_sorted(value: &Value) -> String {
    let mut out = String::new();
    write_python_json(value, &mut out);
    out
}

/// Computes SHA-256 hex digest of `python_json_dumps_sorted(value)`.
pub fn python_json_sha256(value: &Value) -> String {
    let serialized = python_json_dumps_sorted(value);
    let digest = Sha256Hasher::digest(serialized.as_bytes());
    hex_lower(&digest)
}

impl BootFingerprint {
    pub fn to_value(&self) -> Value {
        let mut jars_map = Map::new();
        for (name, sig) in &self.jars {
            jars_map.insert(
                name.clone(),
                serde_json::json!({
                    "path": sig.path,
                    "size": sig.size,
                    "mtime_ns": sig.mtime_ns,
                }),
            );
        }
        serde_json::json!({
            "version": self.version,
            "isa": self.isa,
            "compiler": {
                "path": self.compiler.path,
                "size": self.compiler.size,
                "mtime_ns": self.compiler.mtime_ns,
            },
            "jars": Value::Object(jars_map),
        })
    }
}

impl FrameworkFingerprint {
    pub fn to_value(&self) -> Value {
        serde_json::json!({
            "version": self.version,
            "boot_hash": self.boot_hash,
            "framework_sha256": self.framework_sha256,
        })
    }
}

impl WarmPoolFingerprint {
    pub fn to_value(&self) -> Value {
        serde_json::json!({
            "version": self.version,
            "warm_pool_sha256": self.warm_pool_sha256,
            "framework_hash": self.framework_hash,
        })
    }
}

impl AppFingerprint {
    pub fn to_value(&self) -> Value {
        serde_json::json!({
            "version": self.version,
            "apk_sha256": self.apk_sha256,
            "framework_hash": self.framework_hash,
            "compiler_filter": self.compiler_filter,
        })
    }
}

/// Builds the boot image fingerprint matching `aot_cache._boot_fingerprint(host, isa)`.
pub fn build_boot_fingerprint(host: &Path, isa: &str) -> Result<BootFingerprint> {
    let compiler = file_sig(&host.join("bin").join("dex2oat"))?;
    let mut jars = BTreeMap::new();
    for name in BOOT_JARS {
        jars.insert(
            name.to_owned(),
            file_sig(&host.join("framework").join(name))?,
        );
    }
    Ok(BootFingerprint {
        version: 1,
        isa: isa.to_owned(),
        compiler,
        jars,
    })
}

/// Builds the framework fingerprint matching `aot_cache._framework_fingerprint(root, boot_fp)`.
pub fn build_framework_fingerprint(
    root: &Path,
    boot_fp: &BootFingerprint,
) -> Result<FrameworkFingerprint> {
    let fw = root.join("build").join("shiraz-framework.jar");
    let boot_hash = python_json_sha256(&boot_fp.to_value());
    let framework_sha256 = sha256_file_cached(&fw)?;
    Ok(FrameworkFingerprint {
        version: 1,
        boot_hash,
        framework_sha256,
    })
}

/// Include the generated SDK in the framework identity. App and warm-pool
/// fingerprints already incorporate the hash of this entire marker.
pub(crate) fn staged_framework_fingerprint(
    root: &Path,
    boot_fp: &BootFingerprint,
    stage: &Path,
) -> Result<Value> {
    let mut value = build_framework_fingerprint(root, boot_fp)?.to_value();
    let name = sdk_overlay_name();
    let overlay = stage.join(&name);
    if overlay.is_file() {
        // Child OAT files record this cache-local dependency as an absolute
        // location. Relocating the cache must invalidate those files too.
        value["sdk"] = Value::String(name);
        value["sdk_location"] = Value::String(overlay.display().to_string());
        value["sdk_sha256"] = Value::String(sha256_file_cached(&overlay)?);
    }
    Ok(value)
}

/// Lists all 15 expected ART boot image files under `boot_dir/<isa>/`.
pub fn expected_boot_files(boot_dir: &Path, isa: &str) -> Vec<PathBuf> {
    let images = boot_dir.join(isa);
    let mut out = Vec::with_capacity(BOOT_JARS.len() * 3);
    for (index, name) in BOOT_JARS.iter().enumerate() {
        let stem = if index == 0 {
            "boot".to_owned()
        } else {
            let base = Path::new(name)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(name);
            format!("boot-{base}")
        };
        for suffix in [".art", ".oat", ".vdex"] {
            out.push(images.join(format!("{stem}{suffix}")));
        }
    }
    out
}
