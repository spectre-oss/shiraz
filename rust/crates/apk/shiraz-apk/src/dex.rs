// SPDX-License-Identifier: GPL-3.0-only
//! Bounded DEX parser and APK inventory inspector (`src/shiraz/apk.py`).

use std::collections::BTreeSet;
use std::io::{Read, Seek, SeekFrom};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::elf::{ElfReport, inspect_elf};
use crate::error::{ApkError, Result};
use crate::manifest::{Manifest, inspect_manifest};
use crate::zip_bounds::{BoundedZip, MAX_ENTRY, MAX_NATIVE_ENTRY, is_native_so_path};

const FRAMEWORK_PREFIXES: [&str; 4] = ["Landroid/", "Lcom/android/", "Ldalvik/", "Llibcore/"];
/// D8 stores a debug build's checksum map in one string, over 1 MiB for large apps.
const MAX_DEX_STRING: usize = 8 * 1024 * 1024;
/// Total size of the type, prototype, method and field names built from one DEX.
/// Many references may share one long string, so the file size does not bound them.
const MAX_DEX_INVENTORY: usize = 128 * 1024 * 1024;
const ANALYSIS_KIND: &str = "conservative DEX identifier inventory; not call-graph reachability";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DexInfo {
    pub name: String,
    pub types: usize,
    pub methods: usize,
    pub classes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeLibraryReport {
    pub name: String,
    pub abi: String,
    pub machine: u16,
    pub bytes: u64,
    pub bits: u8,
    pub needed: Vec<String>,
    pub undefined_symbols: Vec<String>,
    pub has_dynamic_symbol_table: bool,
    pub inventory_kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApkReport {
    pub schema: u32,
    pub apk_sha256: String,
    pub manifest: Manifest,
    pub dex: Vec<DexInfo>,
    pub framework_types: Vec<String>,
    pub framework_methods: Vec<String>,
    pub framework_fields: Vec<String>,
    pub native_libraries: Vec<NativeLibraryReport>,
    pub native_abis: Vec<String>,
    pub host_native_candidate: bool,
    pub analysis_kind: String,
    pub limitations: Vec<String>,
    pub runnable: Option<serde_json::Value>,
    pub compatibility_verified: bool,
}

#[derive(Debug, Clone)]
pub struct Dex {
    pub strings: Vec<String>,
    pub types: Vec<String>,
    pub protos: Vec<String>,
    pub methods: Vec<String>,
    pub fields: Vec<String>,
    pub defined: BTreeSet<String>,
}

impl Dex {
    fn bounds(data: &[u8], offset: usize, size: usize) -> Result<()> {
        let end = offset
            .checked_add(size)
            .ok_or_else(|| ApkError::Format("DEX offset outside file".to_owned()))?;
        if end > data.len() {
            return Err(ApkError::Format("DEX offset outside file".to_owned()));
        }
        Ok(())
    }

    fn u32(data: &[u8], off: usize) -> Result<u32> {
        Self::bounds(data, off, 4)?;
        Ok(u32::from_le_bytes([
            data[off],
            data[off + 1],
            data[off + 2],
            data[off + 3],
        ]))
    }

    fn u16(data: &[u8], off: usize) -> Result<u16> {
        Self::bounds(data, off, 2)?;
        Ok(u16::from_le_bytes([data[off], data[off + 1]]))
    }

    fn table(data: &[u8], header: usize, width: usize) -> Result<(usize, usize)> {
        let count = Self::u32(data, header)? as usize;
        let offset = Self::u32(data, header + 4)? as usize;
        if count > 0 && offset < 112 {
            return Err(ApkError::Format("DEX table overlaps header".to_owned()));
        }
        let total = count
            .checked_mul(width)
            .ok_or_else(|| ApkError::Format("DEX offset outside file".to_owned()))?;
        Self::bounds(data, offset, total)?;
        Ok((offset, count))
    }

    fn index(count: usize, idx: usize) -> Result<usize> {
        if idx >= count {
            return Err(ApkError::Format("DEX index outside table".to_owned()));
        }
        Ok(idx)
    }

    /// Parse a DEX binary image (versions `035`, `037`–`041`).
    pub fn parse(data: &[u8]) -> Result<Self> {
        Self::scan::<true>(data, String::new()).map(|(dex, _)| dex)
    }

    // Both paths check the very same tables, references, string boundaries
    // and prototype lists. A launch does not require millions of formatted,
    // sorted method names for the static analysis report.
    fn scan<const INVENTORY: bool>(data: &[u8], name: String) -> Result<(Self, DexInfo)> {
        if data.len() < 112
            || !matches!(
                &data[..8],
                b"dex\n035\0"
                    | b"dex\n037\0"
                    | b"dex\n038\0"
                    | b"dex\n039\0"
                    | b"dex\n040\0"
                    | b"dex\n041\0"
            )
        {
            return Err(ApkError::Format(
                "unsupported or truncated DEX (supported: 035, 037–041)".to_owned(),
            ));
        }
        if Self::u32(data, 32)? as usize != data.len()
            || Self::u32(data, 36)? != 112
            || Self::u32(data, 40)? != 0x1234_5678
        {
            return Err(ApkError::Format(
                "invalid DEX header size, file size, or endian tag".to_owned(),
            ));
        }

        let (str_off, str_count) = Self::table(data, 56, 4)?;
        let capacity = |count| if INVENTORY { count } else { 0 };
        let mut strings = Vec::with_capacity(capacity(str_count));
        let mut string_bytes = 0;
        for i in 0..str_count {
            let mut pos = Self::u32(data, str_off + i * 4)? as usize;
            let mut terminated = false;
            for _ in 0..5 {
                Self::bounds(data, pos, 1)?;
                let byte = data[pos];
                pos += 1;
                if byte < 128 {
                    terminated = true;
                    break;
                }
            }
            if !terminated {
                return Err(ApkError::Format("invalid string ULEB128".to_owned()));
            }
            let search_end = data.len().min(pos.saturating_add(MAX_DEX_STRING + 1));
            let Some(rel_nul) = data[pos..search_end].iter().position(|&b| b == 0) else {
                return Err(ApkError::Format(
                    "unterminated or oversized DEX string".to_owned(),
                ));
            };
            if rel_nul > MAX_DEX_STRING {
                return Err(ApkError::Format(
                    "unterminated or oversized DEX string".to_owned(),
                ));
            }
            // Distinct strings cannot overlap, so repeated offsets must not multiply the work.
            string_bytes += rel_nul;
            if string_bytes > data.len() {
                return Err(ApkError::Format("overlapping DEX strings".to_owned()));
            }
            if INVENTORY {
                strings.push(String::from_utf8_lossy(&data[pos..pos + rel_nul]).into_owned());
            }
        }

        let mut inventory_bytes = 0usize;
        let mut charge = |size: usize| {
            inventory_bytes = inventory_bytes.saturating_add(size);
            if inventory_bytes > MAX_DEX_INVENTORY {
                return Err(ApkError::Format("oversized DEX inventory".to_owned()));
            }
            Ok(())
        };
        let (type_off, type_count) = Self::table(data, 64, 4)?;
        let mut types = Vec::with_capacity(capacity(type_count));
        for i in 0..type_count {
            let str_idx = Self::u32(data, type_off + i * 4)? as usize;
            Self::index(str_count, str_idx)?;
            if INVENTORY {
                charge(strings[str_idx].len())?;
                types.push(strings[str_idx].clone());
            }
        }

        let (proto_off, proto_count) = Self::table(data, 72, 12)?;
        let mut protos = Vec::with_capacity(capacity(proto_count));
        for i in 0..proto_count {
            let off = proto_off + i * 12;
            let ret_idx = Self::u32(data, off + 4)? as usize;
            Self::index(type_count, ret_idx)?;
            let params_off = Self::u32(data, off + 8)? as usize;
            let mut params = String::new();
            if params_off != 0 {
                let pcount = Self::u32(data, params_off)? as usize;
                let pbytes = pcount
                    .checked_mul(2)
                    .ok_or_else(|| ApkError::Format("DEX offset outside file".to_owned()))?;
                Self::bounds(data, params_off + 4, pbytes)?;
                for j in 0..pcount {
                    let tidx = usize::from(Self::u16(data, params_off + 4 + j * 2)?);
                    Self::index(type_count, tidx)?;
                    if INVENTORY {
                        charge(types[tidx].len())?;
                        params.push_str(&types[tidx]);
                    }
                }
            }
            if INVENTORY {
                charge(types[ret_idx].len())?;
                protos.push(format!("({params}){}", types[ret_idx]));
            }
        }

        let (method_off, method_count) = Self::table(data, 88, 8)?;
        let mut methods = Vec::with_capacity(capacity(method_count));
        for i in 0..method_count {
            let off = method_off + i * 8;
            let owner = Self::index(type_count, usize::from(Self::u16(data, off)?))?;
            let proto = Self::index(proto_count, usize::from(Self::u16(data, off + 2)?))?;
            let name = Self::index(str_count, Self::u32(data, off + 4)? as usize)?;
            if INVENTORY {
                charge(types[owner].len() + strings[name].len() + protos[proto].len())?;
                methods.push(format!(
                    "{}->{}{}",
                    types[owner], strings[name], protos[proto]
                ));
            }
        }

        let (class_off, class_count) = Self::table(data, 96, 32)?;
        let mut defined = BTreeSet::new();
        for i in 0..class_count {
            let tidx = Self::u32(data, class_off + i * 32)? as usize;
            Self::index(type_count, tidx)?;
            if INVENTORY {
                defined.insert(types[tidx].clone());
            }
        }

        let (field_off, field_count) = Self::table(data, 80, 8)?;
        let mut fields = Vec::with_capacity(capacity(field_count));
        for i in 0..field_count {
            let off = field_off + i * 8;
            let owner = Self::index(type_count, usize::from(Self::u16(data, off)?))?;
            let kind = Self::index(type_count, usize::from(Self::u16(data, off + 2)?))?;
            let name = Self::index(str_count, Self::u32(data, off + 4)? as usize)?;
            if INVENTORY {
                charge(types[owner].len() + strings[name].len() + types[kind].len())?;
                fields.push(format!(
                    "{}->{}:{}",
                    types[owner], strings[name], types[kind]
                ));
            }
        }

        let info = DexInfo {
            name,
            types: type_count,
            methods: method_count,
            classes: if INVENTORY {
                defined.len()
            } else {
                class_count
            },
        };
        Ok((
            Self {
                strings,
                types,
                protos,
                methods,
                fields,
                defined,
            },
            info,
        ))
    }
}

/// Match `^classes(?:[2-9]|[1-9][0-9]+)?\.dex$`.
pub fn is_dex_entry_name(name: &str) -> bool {
    if name == "classes.dex" {
        return true;
    }
    let Some(mid) = name
        .strip_prefix("classes")
        .and_then(|s| s.strip_suffix(".dex"))
    else {
        return false;
    };
    !mid.is_empty()
        && mid.bytes().all(|b| b.is_ascii_digit())
        && !mid.starts_with('0')
        && mid != "1"
}

/// Match `descriptor.lstrip('[').startswith(('Landroid/', 'Lcom/android/', 'Ldalvik/', 'Llibcore/'))`.
pub fn is_framework_descriptor(descriptor: &str) -> bool {
    let trimmed = descriptor.trim_start_matches('[');
    FRAMEWORK_PREFIXES
        .iter()
        .any(|prefix| trimmed.starts_with(prefix))
}

/// Verify native library directory ABI agrees with ELF `EI_CLASS` and `e_machine`.
pub fn check_abi_agreement(abi_dir: &str, bits: u8, machine: u16) -> Result<()> {
    let expected = match abi_dir {
        "x86_64" => Some((2u8, 62u16)),
        "x86" => Some((1u8, 3u16)),
        "arm64-v8a" => Some((2u8, 183u16)),
        "armeabi-v7a" => Some((1u8, 40u16)),
        _ => None,
    };
    if let Some((exp_bits, exp_machine)) = expected
        && (bits, machine) != (exp_bits, exp_machine)
    {
        return Err(ApkError::Format(
            "native library ABI directory disagrees with ELF header".to_owned(),
        ));
    }
    Ok(())
}

fn sha256_hex_stream<R: Read + Seek>(reader: &mut R) -> Result<String> {
    reader.seek(SeekFrom::Start(0))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest: [u8; 32] = hasher.finalize().into();
    Ok(shiraz_types::Sha256::from_bytes(digest).into_inner())
}

/// Some packages place compressed dex modules or opaque data in lib/<abi>
/// to take advantage of split delivery. Never pass these bytes to an ELF loader.
/// Only the outer signature is classified, without inflating nested archives.
pub fn is_native_sidecar(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"\x7fKOM\x01\0\0\0") || bytes.starts_with(b"NBL1\x02\0\0\0") {
        return true;
    }
    if bytes.len() < 30 || !bytes.starts_with(b"PK\x03\x04") {
        return false;
    }
    let len = usize::from(u16::from_le_bytes([bytes[26], bytes[27]]));
    bytes
        .get(30..30 + len)
        .and_then(|name| std::str::from_utf8(name).ok())
        .is_some_and(is_dex_entry_name)
}

/// Inspect an APK from any `Read + Seek` stream (`wasm32`-safe).
pub fn inspect_apk_reader<R: Read + Seek>(
    reader: &mut R,
    require_dex: bool,
    host_machine: Option<&str>,
) -> Result<ApkReport> {
    let budget = crate::zip_bounds::apk_budget(reader.seek(SeekFrom::End(0))?);
    reader.seek(SeekFrom::Start(0))?;
    inspect_apk_reader_with_limits(
        reader,
        require_dex,
        host_machine,
        budget,
        MAX_ENTRY,
        MAX_NATIVE_ENTRY,
        crate::zip_bounds::MAX_ASSET_ENTRY,
    )
}

/// Inspect an APK with explicit ZIP bounds (used for limit testing).
pub fn inspect_apk_reader_with_limits<R: Read + Seek>(
    reader: &mut R,
    require_dex: bool,
    host_machine: Option<&str>,
    max_total: u64,
    max_entry: u64,
    max_native_entry: u64,
    max_asset_entry: u64,
) -> Result<ApkReport> {
    let apk_sha256 = sha256_hex_stream(reader)?;
    reader.seek(SeekFrom::Start(0))?;
    let zip = BoundedZip::open_with_limits(
        reader,
        true,
        max_total,
        max_entry,
        max_native_entry,
        max_asset_entry,
    )?;
    inspect_zip::<true, _>(zip, apk_sha256, require_dex, host_machine)
}

/// Validate a private, already hashed copy for launching. The digest must
/// describe this exact archive. This is not an API reference inventory.
pub fn inspect_staged_apk<R: Read + Seek>(
    zip: BoundedZip<R>,
    digest: &shiraz_types::Sha256,
    require_dex: bool,
) -> Result<ApkReport> {
    inspect_zip::<false, _>(zip, digest.to_string(), require_dex, None)
}

fn inspect_zip<const INVENTORY: bool, R: Read + Seek>(
    mut zip: BoundedZip<R>,
    apk_sha256: String,
    require_dex: bool,
    host_machine: Option<&str>,
) -> Result<ApkReport> {
    let manifest_bytes = zip.read_entry("AndroidManifest.xml", None)?;
    let manifest = inspect_manifest(&manifest_bytes).map_err(|e| match e {
        ApkError::Manifest(msg) => ApkError::Format(msg),
        other => other,
    })?;

    let metas: Vec<_> = zip.entries().to_vec();
    let mut dex_files = Vec::new();
    let mut native_libraries = Vec::new();
    let mut native_abis = BTreeSet::new();
    let mut sidecars = 0usize;
    let mut all_types = BTreeSet::new();
    let mut methods = BTreeSet::new();
    let mut fields = BTreeSet::new();
    let mut defined = BTreeSet::new();

    for meta in metas {
        if is_dex_entry_name(&meta.name) {
            let bytes = zip.read_by_meta(&meta, meta.limit)?;
            let (dex, info) = Dex::scan::<INVENTORY>(&bytes, meta.name.clone())?;
            dex_files.push(info);
            all_types.extend(dex.types);
            methods.extend(dex.methods);
            fields.extend(dex.fields);
            defined.extend(dex.defined);
        }
        if is_native_so_path(&meta.name) {
            let abi = meta.name.split('/').nth(1).unwrap_or_default().to_owned();
            let bytes = zip.read_by_meta(&meta, meta.limit)?;
            if is_native_sidecar(&bytes) {
                sidecars += 1;
                continue;
            }
            if bytes.len() < 20 || &bytes[..4] != b"\x7fELF" || bytes[5] != 1 {
                return Err(ApkError::Format(
                    "native library has invalid or unsupported ELF header".to_owned(),
                ));
            }
            let bits = bytes[4];
            let machine = u16::from_le_bytes([bytes[18], bytes[19]]);
            check_abi_agreement(&abi, bits, machine)?;
            let elf: ElfReport = inspect_elf(&bytes).map_err(|e| match e {
                ApkError::Elf(msg) => ApkError::Format(msg),
                other => other,
            })?;
            // Validate every ELF even on the launch path. Discard its
            // symbol inventory immediately unless requested by an inspector.
            if !INVENTORY {
                native_abis.insert(abi);
                continue;
            }
            native_abis.insert(abi.clone());
            native_libraries.push(NativeLibraryReport {
                name: meta.name,
                abi,
                machine: elf.machine,
                bytes: meta.size,
                bits: elf.bits,
                needed: elf.needed,
                undefined_symbols: elf.undefined_symbols,
                has_dynamic_symbol_table: elf.has_dynamic_symbol_table,
                inventory_kind: elf.inventory_kind,
            });
        }
    }

    if require_dex && dex_files.is_empty() {
        return Err(ApkError::Format(
            "APK has no supported classes.dex files".to_owned(),
        ));
    }

    dex_files.sort_by(|a, b| a.name.cmp(&b.name));
    native_libraries.sort_by(|a, b| a.name.cmp(&b.name));

    let framework_types: Vec<String> = all_types
        .difference(&defined)
        .filter(|t| is_framework_descriptor(t))
        .cloned()
        .collect();
    let framework_methods: Vec<String> = methods
        .into_iter()
        .filter(|m| {
            let owner = m.split("->").next().unwrap_or("");
            is_framework_descriptor(owner) && !defined.contains(owner)
        })
        .collect();
    let framework_fields: Vec<String> = fields
        .into_iter()
        .filter(|f| {
            let owner = f.split("->").next().unwrap_or("");
            is_framework_descriptor(owner) && !defined.contains(owner)
        })
        .collect();

    let native_abis: Vec<String> = native_abis.into_iter().collect();
    let abi_refs: Vec<&str> = native_abis.iter().map(String::as_str).collect();
    let host_native_candidate = shiraz_types::supports_native_abis(&abi_refs, host_machine);

    let mut report = ApkReport {
        schema: 1,
        apk_sha256,
        manifest,
        dex: dex_files,
        framework_types,
        framework_methods,
        framework_fields,
        native_libraries,
        native_abis,
        host_native_candidate,
        analysis_kind: if INVENTORY { ANALYSIS_KIND } else { "launch validation" }.to_owned(),
        limitations: vec![
            "Reflection, JNI, dynamic loading and resource XML may introduce additional API requirements.".to_owned(),
            "Native ELF inventory does not resolve imported symbols or Bionic ABI compatibility.".to_owned(),
            "Only an experimental programmatic Activity/View/Canvas startup subset is available. Resources, services, input dispatch, redraw and bundling remain incomplete.".to_owned(),
        ],
        runnable: None,
        compatibility_verified: false,
    };
    if sidecars != 0 {
        report.limitations.push(format!("{sidecars} non-ELF data files under lib/ were excluded from native loading. Nested code was not inspected."));
    }
    Ok(report)
}

/// Inspect an APK from an in-memory byte slice (`wasm32`-safe).
pub fn inspect_apk_bytes(
    data: &[u8],
    require_dex: bool,
    host_machine: Option<&str>,
) -> Result<ApkReport> {
    let mut cursor = std::io::Cursor::new(data);
    inspect_apk_reader(&mut cursor, require_dex, host_machine)
}

#[cfg(not(target_arch = "wasm32"))]
static NEXT_INSPECT_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(not(target_arch = "wasm32"))]
/// In-memory inspect cache key. The last element is the SHA-256 of the cache
/// file contents: file size and mtime alone cannot detect a same-size rewrite of
/// the cache file when the filesystem timestamp does not advance between writes.
type MemInspectKey = (
    std::path::PathBuf,
    std::path::PathBuf,
    bool,
    u64,
    i128,
    u64,
    i128,
    [u8; 32],
);

#[cfg(not(target_arch = "wasm32"))]
type MemInspectMap = std::collections::HashMap<MemInspectKey, std::sync::Arc<ApkReport>>;

#[cfg(not(target_arch = "wasm32"))]
static MEM_INSPECT_CACHE: std::sync::OnceLock<std::sync::Mutex<MemInspectMap>> =
    std::sync::OnceLock::new();

#[cfg(not(target_arch = "wasm32"))]
const MAX_MEM_INSPECT_ENTRIES: usize = 16;

#[cfg(not(target_arch = "wasm32"))]
#[derive(Serialize, Deserialize)]
struct FastInspectCache {
    size: u64,
    mtime_ns: i128,
    report: ApkReport,
}

#[cfg(not(target_arch = "wasm32"))]
fn env_fast_inspect_cache_root() -> Option<std::path::PathBuf> {
    if std::env::var_os("SHIRAZ_FAST_INSPECT").as_deref() != Some(std::ffi::OsStr::new("1")) {
        return None;
    }
    match std::env::var_os("XDG_CACHE_HOME") {
        Some(val) if std::path::Path::new(&val).is_absolute() => {
            Some(std::path::PathBuf::from(val))
        }
        _ => std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".cache")),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn map_fast_inspect_cache_root(
    env: &std::collections::BTreeMap<String, String>,
) -> Option<std::path::PathBuf> {
    let fast_on = env
        .get("SHIRAZ_FAST_INSPECT")
        .map(String::as_str)
        .map(|v| v == "1")
        .unwrap_or_else(|| {
            std::env::var_os("SHIRAZ_FAST_INSPECT").as_deref() == Some(std::ffi::OsStr::new("1"))
        });
    if !fast_on {
        return None;
    }
    if let Some(val) = env.get("XDG_CACHE_HOME")
        && std::path::Path::new(val).is_absolute()
    {
        return Some(std::path::PathBuf::from(val));
    }
    if let Some(h) = env.get("HOME").filter(|s| !s.is_empty()) {
        return Some(std::path::PathBuf::from(h).join(".cache"));
    }
    match std::env::var_os("XDG_CACHE_HOME") {
        Some(val) if std::path::Path::new(&val).is_absolute() => {
            Some(std::path::PathBuf::from(val))
        }
        _ => std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".cache")),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn fast_inspect_cache_path_in(
    cache_root: Option<&std::path::Path>,
    resolved: &std::path::Path,
    require_dex: bool,
) -> Option<std::path::PathBuf> {
    let root = cache_root?;
    // Older reports lack URI constraints for intent filters.
    let key = format!(
        "uri1:sdk{}:{}:{}",
        shiraz_types::android::API_LEVEL,
        resolved.to_string_lossy(),
        u8::from(require_dex)
    );
    let digest: [u8; 32] = Sha256::digest(key.as_bytes()).into();
    let hex = shiraz_types::Sha256::from_bytes(digest).into_inner();
    Some(
        root.join("shiraz")
            .join("inspect")
            .join(format!("{hex}.json")),
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn mtime_nanos(meta: &std::fs::Metadata) -> Option<i128> {
    let modified = meta.modified().ok()?;
    let dur = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(i128::from(dur.as_secs()) * 1_000_000_000 + i128::from(dur.subsec_nanos()))
}

/// Inspect an APK file path on the host filesystem, honoring `SHIRAZ_FAST_INSPECT=1` cache.
#[cfg(not(target_arch = "wasm32"))]
pub fn inspect_apk_path(path: &std::path::Path, require_dex: bool) -> Result<ApkReport> {
    let cache_root = env_fast_inspect_cache_root();
    Ok((*inspect_apk_path_with_cache_arc(path, require_dex, cache_root.as_deref())?).clone())
}

/// Inspect an APK file path honoring `SHIRAZ_FAST_INSPECT=1` from an explicit environment map.
#[cfg(not(target_arch = "wasm32"))]
pub fn inspect_apk_path_with_env(
    path: &std::path::Path,
    require_dex: bool,
    env: &std::collections::BTreeMap<String, String>,
) -> Result<ApkReport> {
    Ok((*inspect_apk_path_with_env_arc(path, require_dex, env)?).clone())
}

/// Zero-copy cached APK inspection returning `Arc<ApkReport>` (avoids deep cloning on launch).
#[cfg(not(target_arch = "wasm32"))]
pub fn inspect_apk_path_with_env_arc(
    path: &std::path::Path,
    require_dex: bool,
    env: &std::collections::BTreeMap<String, String>,
) -> Result<std::sync::Arc<ApkReport>> {
    let cache_root = map_fast_inspect_cache_root(env);
    inspect_apk_path_with_cache_arc(path, require_dex, cache_root.as_deref())
}

/// Inspect an APK file path using an explicit `cache_root` (enabling isolated cache testing).
#[cfg(not(target_arch = "wasm32"))]
pub fn inspect_apk_path_with_cache(
    path: &std::path::Path,
    require_dex: bool,
    cache_root: Option<&std::path::Path>,
) -> Result<ApkReport> {
    Ok((*inspect_apk_path_with_cache_arc(path, require_dex, cache_root)?).clone())
}

/// Zero-copy `Arc<ApkReport>` inspection using an explicit `cache_root`.
#[cfg(not(target_arch = "wasm32"))]
pub fn inspect_apk_path_with_cache_arc(
    path: &std::path::Path,
    require_dex: bool,
    cache_root: Option<&std::path::Path>,
) -> Result<std::sync::Arc<ApkReport>> {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let cache_path = fast_inspect_cache_path_in(cache_root, &resolved, require_dex);
    if let Some(ref cp) = cache_path
        && let Ok(meta) = std::fs::metadata(&resolved)
        && let Some(ns) = mtime_nanos(&meta)
        && let Ok(cmeta) = std::fs::symlink_metadata(cp)
        && cmeta.file_type().is_file()
        && !cmeta.file_type().is_symlink()
        && let Some(cns) = mtime_nanos(&cmeta)
    {
        // Read the small cache file before the in-memory lookup so the key can
        // include its content digest; a stale entry is never served when the
        // file was rewritten in place with the same size and timestamp.
        if let Ok(raw) = std::fs::read(cp) {
            let mem_key = (
                cp.clone(),
                resolved.clone(),
                require_dex,
                meta.len(),
                ns,
                cmeta.len(),
                cns,
                <[u8; 32]>::from(Sha256::digest(&raw)),
            );
            if let Some(hit) = MEM_INSPECT_CACHE
                .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&mem_key)
                .cloned()
            {
                return Ok(hit);
            }
            if let Ok(cached) = serde_json::from_slice::<FastInspectCache>(&raw)
                && cached.size == meta.len()
                && cached.mtime_ns == ns
            {
                let arc = std::sync::Arc::new(cached.report);
                let mut guard = MEM_INSPECT_CACHE
                    .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if guard.len() >= MAX_MEM_INSPECT_ENTRIES {
                    guard.clear();
                }
                guard.insert(mem_key, std::sync::Arc::clone(&arc));
                return Ok(arc);
            }
        }
    }

    let mut file = std::fs::File::open(path)?;
    let post_open_stat = if cache_path.is_some() {
        file.metadata()
            .ok()
            .and_then(|m| mtime_nanos(&m).map(|ns| (m.len(), ns)))
    } else {
        None
    };
    let report = std::sync::Arc::new(inspect_apk_reader(&mut file, require_dex, None)?);

    if let (Some(cp), Some((sz, ns))) = (cache_path, post_open_stat) {
        if let Some(parent) = cp.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(bytes) = serde_json::to_vec(&FastInspectCache {
            size: sz,
            mtime_ns: ns,
            report: (*report).clone(),
        }) {
            let digest = <[u8; 32]>::from(Sha256::digest(&bytes));
            let stem = cp.file_stem().and_then(|s| s.to_str()).unwrap_or("inspect");
            let seq = NEXT_INSPECT_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let tmp = cp.with_file_name(format!(".{stem}.tmp.{}.{seq}", std::process::id()));
            if std::fs::write(&tmp, bytes).is_err() || std::fs::rename(&tmp, &cp).is_err() {
                let _ = std::fs::remove_file(&tmp);
            } else if let Ok(cmeta) = std::fs::symlink_metadata(&cp)
                && cmeta.file_type().is_file()
                && !cmeta.file_type().is_symlink()
                && let Some(cns) = mtime_nanos(&cmeta)
            {
                let mut guard = MEM_INSPECT_CACHE
                    .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if guard.len() >= MAX_MEM_INSPECT_ENTRIES {
                    guard.clear();
                }
                guard.insert(
                    (cp, resolved, require_dex, sz, ns, cmeta.len(), cns, digest),
                    std::sync::Arc::clone(&report),
                );
            }
        }
    }

    Ok(report)
}
