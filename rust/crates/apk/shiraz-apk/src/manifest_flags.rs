// SPDX-License-Identifier: GPL-3.0-only
//! Bounded static manifest flags for the Rust normal-UI enrollment profile.

use shiraz_types::android::SdkLevel;
use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Seek};

use crate::arsc::{MAX_TABLE, ResourceTable, ResourceValue};
use crate::error::{ApkError, Result};
use crate::manifest::Manifest;
use crate::zip_bounds::BoundedZip;

pub const DEFAULT_FLAG_SDK: u16 = shiraz_types::android::API_LEVEL;
pub const DEFAULT_FLAG_UI_TYPE: u8 = 1;
pub const MAX_PENDING_FLAGS: usize = 4096;

/// Abstraction over a resource configuration source (`ResourceTable` or test double).
pub trait FlagValueSource {
    fn flag_values(&self, ident: u32) -> Result<Vec<ResourceValue>>;
    fn flag_string(&self, index: u32) -> Result<String>;
}

impl FlagValueSource for ResourceTable {
    fn flag_values(&self, ident: u32) -> Result<Vec<ResourceValue>> {
        self.values(ident)
    }

    fn flag_string(&self, index: u32) -> Result<String> {
        self.string(index)
    }
}

/// Select the best resource entry for `ident` under `(sdk, ui_type)` rejecting unsupported qualifiers.
pub fn select_manifest_flag<S: FlagValueSource>(
    source: &S,
    ident: u32,
    sdk: u16,
    ui_type: u8,
) -> Result<(u8, u32)> {
    let mut candidates: Vec<((bool, u16), (u8, u32))> = Vec::new();
    for val in source.flag_values(ident)? {
        let mut config = val.config;
        let version = if config.len() >= 28 {
            u16::from_le_bytes([config[24], config[25]])
        } else {
            0
        };
        let mode = if config.len() >= 32 { config[29] } else { 0 };
        let ui = mode & 15;
        if version > sdk || (ui != 0 && ui != ui_type) {
            continue;
        }
        let header_clear = config.len().min(4);
        for b in &mut config[..header_clear] {
            *b = 0;
        }
        if config.len() >= 28 {
            config[24] = 0;
            config[25] = 0;
        }
        if config.len() >= 32 {
            config[29] &= 0xF0;
        }
        if config.iter().any(|&b| b != 0) {
            return Err(ApkError::Format(
                "Manifest flag uses unsupported configuration qualifiers".to_owned(),
            ));
        }
        candidates.push(((ui != 0, version), (val.data_type, val.data)));
    }

    let Some(max_rank) = candidates.iter().map(|(rank, _)| *rank).max() else {
        return Err(ApkError::Format(
            "Manifest flag has no matching resource configuration".to_owned(),
        ));
    };

    let distinct: HashSet<(u8, u32)> = candidates
        .into_iter()
        .filter(|(rank, _)| *rank == max_rank)
        .map(|(_, val)| val)
        .collect();
    if distinct.len() != 1 {
        return Err(ApkError::Format(
            "Ambiguous manifest flag resource configuration".to_owned(),
        ));
    }
    distinct.into_iter().next().ok_or_else(|| {
        ApkError::Format("Ambiguous manifest flag resource configuration".to_owned())
    })
}

/// Follow up to 8 `TYPE_REFERENCE` hops with cycle detection.
pub fn resolve_manifest_flag_value<S: FlagValueSource>(
    source: &S,
    ident: u32,
) -> Result<(u8, u32)> {
    resolve_value(source, ident, SdkLevel::default())
}

fn resolve_value<S: FlagValueSource>(
    source: &S,
    mut ident: u32,
    sdk: SdkLevel,
) -> Result<(u8, u32)> {
    let mut seen = HashSet::new();
    for _ in 0..9 {
        if !seen.insert(ident) {
            return Err(ApkError::Format("Cyclic manifest flag resource".to_owned()));
        }
        let (kind, value) = select_manifest_flag(source, ident, sdk.level(), DEFAULT_FLAG_UI_TYPE)?;
        if kind == 1 {
            ident = value;
            continue;
        }
        return Ok((kind, value));
    }
    Err(ApkError::Format(
        "Manifest flag reference depth exceeded".to_owned(),
    ))
}

/// Resolve a boolean manifest flag to `"true"` or `"false"`.
pub fn resolve_manifest_flag_boolean<S: FlagValueSource>(source: &S, ident: u32) -> Result<String> {
    resolve_boolean(source, ident, SdkLevel::default())
}

fn resolve_boolean<S: FlagValueSource>(source: &S, ident: u32, sdk: SdkLevel) -> Result<String> {
    let (kind, value) = resolve_value(source, ident, sdk)?;
    if kind != 18 {
        return Err(ApkError::Format(
            "Manifest flag resource is not boolean".to_owned(),
        ));
    }
    Ok(if value != 0 { "true" } else { "false" }.to_owned())
}

fn is_valid_process_resource(value: &str) -> bool {
    if value.is_empty() || value.len() > 1024 || !value.is_ascii() {
        return false;
    }
    let rest = value.strip_prefix(':').unwrap_or(value);
    let bytes = rest.as_bytes();
    let Some((&first, tail)) = bytes.split_first() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == b'_')
        && tail
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.')
}

#[derive(Clone, Copy)]
enum ComponentGroup {
    Profileable,
    Activity,
    Alias,
    Service,
    Receiver,
    Provider,
}

#[derive(Clone, Copy)]
enum FlagField {
    Shell,
    Enabled,
    Exported,
    Process,
}

impl FlagField {
    fn is_process(self) -> bool {
        matches!(self, Self::Process)
    }
}

struct PendingFlag {
    group: ComponentGroup,
    index: usize,
    field: FlagField,
    ident: u32,
}

fn parse_at_resource_id(raw: &str, res_id: Option<u32>) -> Result<u32> {
    if let Some(id) = res_id {
        if id == 0 {
            return Err(ApkError::Format(
                "Invalid manifest flag resource ID".to_owned(),
            ));
        }
        return Ok(id);
    }
    let body = raw.strip_prefix('@').unwrap_or(raw);
    let parsed = if let Some(hex) = body.strip_prefix("0x") {
        if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ApkError::Format(
                "Unresolved manifest flag resource name".to_owned(),
            ));
        }
        u64::from_str_radix(hex, 16)
            .map_err(|_| ApkError::Format("Invalid manifest flag resource ID".to_owned()))?
    } else if !body.is_empty() && body.bytes().all(|b| b.is_ascii_digit()) {
        body.parse::<u64>()
            .map_err(|_| ApkError::Format("Invalid manifest flag resource ID".to_owned()))?
    } else {
        return Err(ApkError::Format(
            "Unresolved manifest flag resource name".to_owned(),
        ));
    };
    if parsed == 0 || parsed > u64::from(u32::MAX) {
        return Err(ApkError::Format(
            "Invalid manifest flag resource ID".to_owned(),
        ));
    }
    Ok(parsed as u32)
}

fn collect_pending(manifest: &Manifest) -> Result<Vec<PendingFlag>> {
    let mut pending = Vec::new();
    let mut push_opt = |group: ComponentGroup,
                        index: usize,
                        field: FlagField,
                        val: Option<&str>,
                        res: Option<u32>|
     -> Result<()> {
        if let Some(s) = val
            && s.starts_with('@')
        {
            let ident = parse_at_resource_id(s, res)?;
            pending.push(PendingFlag {
                group,
                index,
                field,
                ident,
            });
        }
        Ok(())
    };

    if let Some(app) = &manifest.application_info.app {
        for (i, item) in app.profileable.iter().enumerate() {
            push_opt(
                ComponentGroup::Profileable,
                i,
                FlagField::Enabled,
                item.enabled.as_deref(),
                None,
            )?;
            push_opt(
                ComponentGroup::Profileable,
                i,
                FlagField::Shell,
                item.shell.as_deref(),
                None,
            )?;
        }
    }
    for (i, item) in manifest.activities.iter().enumerate() {
        push_opt(
            ComponentGroup::Activity,
            i,
            FlagField::Enabled,
            item.enabled.as_deref(),
            item.enabled_res,
        )?;
        push_opt(
            ComponentGroup::Activity,
            i,
            FlagField::Exported,
            Some(item.exported.as_str()),
            item.exported_res,
        )?;
        push_opt(
            ComponentGroup::Activity,
            i,
            FlagField::Process,
            Some(item.process.as_str()),
            None,
        )?;
    }
    for (i, item) in manifest.activity_aliases.iter().enumerate() {
        push_opt(
            ComponentGroup::Alias,
            i,
            FlagField::Enabled,
            item.enabled.as_deref(),
            None,
        )?;
        push_opt(
            ComponentGroup::Alias,
            i,
            FlagField::Exported,
            Some(item.exported.as_str()),
            None,
        )?;
    }
    for (i, item) in manifest.services.iter().enumerate() {
        push_opt(
            ComponentGroup::Service,
            i,
            FlagField::Enabled,
            item.enabled.as_deref(),
            item.enabled_res,
        )?;
        push_opt(
            ComponentGroup::Service,
            i,
            FlagField::Exported,
            Some(item.exported.as_str()),
            item.exported_res,
        )?;
        push_opt(
            ComponentGroup::Service,
            i,
            FlagField::Process,
            Some(item.process.as_str()),
            None,
        )?;
    }
    for (i, item) in manifest.receivers.iter().enumerate() {
        push_opt(
            ComponentGroup::Receiver,
            i,
            FlagField::Enabled,
            item.enabled.as_deref(),
            item.enabled_res,
        )?;
        push_opt(
            ComponentGroup::Receiver,
            i,
            FlagField::Exported,
            item.exported.as_deref(),
            item.exported_res,
        )?;
        push_opt(
            ComponentGroup::Receiver,
            i,
            FlagField::Process,
            Some(item.process.as_str()),
            None,
        )?;
    }
    for (i, item) in manifest.providers.iter().enumerate() {
        push_opt(
            ComponentGroup::Provider,
            i,
            FlagField::Enabled,
            item.enabled.as_deref(),
            None,
        )?;
        push_opt(
            ComponentGroup::Provider,
            i,
            FlagField::Exported,
            item.exported.as_deref(),
            None,
        )?;
        push_opt(
            ComponentGroup::Provider,
            i,
            FlagField::Process,
            Some(item.process.as_str()),
            None,
        )?;
    }

    if pending.len() > MAX_PENDING_FLAGS {
        return Err(ApkError::Format(
            "Manifest resource flag count limit".to_owned(),
        ));
    }
    Ok(pending)
}

fn apply_resolved(
    result: &mut Manifest,
    pending: &[PendingFlag],
    resolved: &BTreeMap<(u32, bool), String>,
) {
    for p in pending {
        let Some(val) = resolved.get(&(p.ident, p.field.is_process())) else {
            continue;
        };
        match (p.group, p.field) {
            (ComponentGroup::Profileable, FlagField::Enabled | FlagField::Shell) => {
                let app = result
                    .application_info
                    .app
                    .as_mut()
                    .expect("pending profileable flag");
                let flag = &mut app.profileable[p.index];
                if matches!(p.field, FlagField::Shell) {
                    flag.shell = Some(val.clone());
                } else {
                    flag.enabled = Some(val.clone());
                }
            }
            (_, FlagField::Shell)
            | (ComponentGroup::Profileable, FlagField::Process | FlagField::Exported) => {
                unreachable!("invalid field in pending flags")
            }
            (ComponentGroup::Activity, FlagField::Enabled) => {
                result.activities[p.index].enabled = Some(val.clone());
            }
            (ComponentGroup::Activity, FlagField::Exported) => {
                result.activities[p.index].exported = val.clone();
            }
            (ComponentGroup::Activity, FlagField::Process) => {
                result.activities[p.index].process = val.clone();
            }
            (ComponentGroup::Alias, FlagField::Enabled) => {
                result.activity_aliases[p.index].enabled = Some(val.clone());
            }
            (ComponentGroup::Alias, FlagField::Exported) => {
                result.activity_aliases[p.index].exported = val.clone();
            }
            (ComponentGroup::Service, FlagField::Enabled) => {
                result.services[p.index].enabled = Some(val.clone());
            }
            (ComponentGroup::Service, FlagField::Exported) => {
                result.services[p.index].exported = val.clone();
            }
            (ComponentGroup::Service, FlagField::Process) => {
                result.services[p.index].process = val.clone();
            }
            (ComponentGroup::Receiver, FlagField::Enabled) => {
                result.receivers[p.index].enabled = Some(val.clone());
            }
            (ComponentGroup::Receiver, FlagField::Exported) => {
                result.receivers[p.index].exported = Some(val.clone());
            }
            (ComponentGroup::Receiver, FlagField::Process) => {
                result.receivers[p.index].process = val.clone();
            }
            (ComponentGroup::Provider, FlagField::Enabled) => {
                result.providers[p.index].enabled = Some(val.clone());
            }
            (ComponentGroup::Provider, FlagField::Exported) => {
                result.providers[p.index].exported = Some(val.clone());
            }
            (ComponentGroup::Provider, FlagField::Process) => {
                result.providers[p.index].process = val.clone();
            }
            (ComponentGroup::Alias, FlagField::Process) => {}
        }
    }
}

fn resolve_pending<S: FlagValueSource>(
    source: &S,
    pending: &[PendingFlag],
    sdk: SdkLevel,
    cache: &mut BTreeMap<(u32, bool), String>,
) -> Result<()> {
    for p in pending {
        let key = (p.ident, p.field.is_process());
        if cache.contains_key(&key) {
            continue;
        }
        let resolved = if p.field.is_process() {
            let (kind, value) = resolve_value(source, p.ident, sdk)?;
            if kind != 3 {
                return Err(ApkError::Format(
                    "Manifest process resource is not a string".to_owned(),
                ));
            }
            let s = source.flag_string(value)?;
            if !is_valid_process_resource(&s) {
                return Err(ApkError::Format(
                    "Invalid manifest process resource".to_owned(),
                ));
            }
            s
        } else {
            resolve_boolean(source, p.ident, sdk)?
        };
        cache.insert(key, resolved);
    }
    Ok(())
}

/// Resolve component visibility/process flags against an already-parsed `ResourceTable`.
pub fn normalize_manifest_flags_with_table(
    manifest: &Manifest,
    table: &ResourceTable,
) -> Result<Manifest> {
    let mut result = manifest.clone();
    let pending = collect_pending(&result)?;
    if pending.is_empty() {
        return Ok(result);
    }
    let mut cache = BTreeMap::new();
    resolve_pending(table, &pending, SdkLevel::default(), &mut cache)?;
    apply_resolved(&mut result, &pending, &cache);
    Ok(result)
}

/// Resolve component visibility/process flags from any `Read + Seek` APK stream (`wasm32`-safe).
pub fn normalize_manifest_flags_from_reader<R: Read + Seek>(
    reader: &mut R,
    manifest: &Manifest,
) -> Result<Manifest> {
    let mut result = manifest.clone();
    let pending = collect_pending(&result)?;
    if pending.is_empty() {
        return Ok(result);
    }
    let mut zip = BoundedZip::open(reader, false)?;
    if !zip.contains("resources.arsc") {
        return Err(ApkError::Format(
            "Missing or duplicate manifest resource table".to_owned(),
        ));
    }
    let meta_size = zip.entry("resources.arsc").map(|m| m.size).unwrap_or(0);
    if meta_size > MAX_TABLE as u64 {
        return Err(ApkError::Format(
            "Manifest resource table exceeds limit".to_owned(),
        ));
    }
    let arsc_bytes = zip.read_entry("resources.arsc", Some(MAX_TABLE as u64))?;
    let table = ResourceTable::parse(arsc_bytes)?;
    let mut cache = BTreeMap::new();
    resolve_pending(&table, &pending, SdkLevel::default(), &mut cache)?;
    apply_resolved(&mut result, &pending, &cache);
    Ok(result)
}

#[cfg(not(target_arch = "wasm32"))]
static NEXT_FLAGS_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[cfg(not(target_arch = "wasm32"))]
type MemFlagsKey = (std::path::PathBuf, std::path::PathBuf, Vec<i128>, Vec<i128>);

#[cfg(not(target_arch = "wasm32"))]
type ResolvedFlagsMap = BTreeMap<(u32, bool), String>;

#[cfg(not(target_arch = "wasm32"))]
type MemFlagsMap = std::collections::HashMap<MemFlagsKey, ResolvedFlagsMap>;

#[cfg(not(target_arch = "wasm32"))]
static MEM_FLAGS_CACHE: std::sync::OnceLock<std::sync::Mutex<MemFlagsMap>> =
    std::sync::OnceLock::new();

#[cfg(not(target_arch = "wasm32"))]
const MAX_MEM_FLAGS_ENTRIES: usize = 32;

#[cfg(not(target_arch = "wasm32"))]
#[derive(serde::Serialize, serde::Deserialize)]
struct FlagsCacheFile {
    stamp: Vec<i128>,
    values: Vec<(u32, bool, String)>,
}

#[cfg(not(target_arch = "wasm32"))]
fn env_fast_flags_cache_root() -> Option<std::path::PathBuf> {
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
fn map_fast_flags_cache_root(env: &BTreeMap<String, String>) -> Option<std::path::PathBuf> {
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
fn fast_flags_cache_path_in(
    cache_root: Option<&std::path::Path>,
    resolved: &std::path::Path,
    sdk: SdkLevel,
) -> Option<std::path::PathBuf> {
    use sha2::{Digest, Sha256};

    let root = cache_root?;
    let digest: [u8; 32] = Sha256::digest(resolved.to_string_lossy().as_bytes()).into();
    let hex = shiraz_types::Sha256::from_bytes(digest).into_inner();
    Some(
        root.join("shiraz")
            .join("manifest_flags")
            .join(format!("{hex}-v{sdk}-ui{DEFAULT_FLAG_UI_TYPE}.json")),
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn stamp_from_metadata(meta: &std::fs::Metadata) -> Option<Vec<i128>> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(vec![
            i128::from(meta.dev()),
            i128::from(meta.ino()),
            i128::from(meta.size()),
            i128::from(meta.mtime_nsec()),
            i128::from(meta.ctime_nsec()),
        ])
    }
    #[cfg(not(unix))]
    {
        let mtime = meta
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        Some(vec![i128::from(meta.len()), i128::from(mtime.as_nanos())])
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn file_stamp(resolved: &std::path::Path) -> Option<Vec<i128>> {
    let meta = std::fs::symlink_metadata(resolved).ok()?;
    stamp_from_metadata(&meta)
}

/// Resolve component visibility/process flags on a host APK path, honoring `SHIRAZ_FAST_INSPECT=1`.
#[cfg(not(target_arch = "wasm32"))]
pub fn normalize_manifest_flags(
    apk_path: &std::path::Path,
    manifest: &Manifest,
) -> Result<Manifest> {
    let cache_root = env_fast_flags_cache_root();
    normalize_manifest_flags_with_cache(apk_path, manifest, cache_root.as_deref())
}

/// Resolve component visibility/process flags honoring `SHIRAZ_FAST_INSPECT=1` from `env`.
#[cfg(not(target_arch = "wasm32"))]
pub fn normalize_manifest_flags_with_env(
    apk_path: &std::path::Path,
    manifest: &Manifest,
    env: &BTreeMap<String, String>,
) -> Result<Manifest> {
    let cache_root = map_fast_flags_cache_root(env);
    let sdk = env
        .get(SdkLevel::ENV)
        .map(|v| v.parse::<SdkLevel>())
        .transpose()
        .map_err(|e| ApkError::Format(e.to_owned()))?
        .unwrap_or_default();
    if !sdk.supports(manifest.min_sdk.as_deref()) {
        return Err(ApkError::Format(format!(
            "APK requires minSdkVersion {}, selected SDK is {sdk}",
            manifest.min_sdk.as_deref().unwrap_or_default()
        )));
    }
    normalize_for_sdk(apk_path, manifest, cache_root.as_deref(), sdk)
}

/// Resolve component visibility/process flags using an explicit `cache_root` (for isolated tests).
#[cfg(not(target_arch = "wasm32"))]
pub fn normalize_manifest_flags_with_cache(
    apk_path: &std::path::Path,
    manifest: &Manifest,
    cache_root: Option<&std::path::Path>,
) -> Result<Manifest> {
    normalize_for_sdk(apk_path, manifest, cache_root, SdkLevel::default())
}

#[cfg(not(target_arch = "wasm32"))]
pub fn normalize_manifest_flags_for_sdk(
    apk_path: &std::path::Path,
    manifest: &Manifest,
    sdk: SdkLevel,
) -> Result<Manifest> {
    normalize_for_sdk(
        apk_path,
        manifest,
        env_fast_flags_cache_root().as_deref(),
        sdk,
    )
}

#[cfg(not(target_arch = "wasm32"))]
fn normalize_for_sdk(
    apk_path: &std::path::Path,
    manifest: &Manifest,
    cache_root: Option<&std::path::Path>,
    sdk: SdkLevel,
) -> Result<Manifest> {
    let mut result = manifest.clone();
    let pending = collect_pending(&result)?;
    if pending.is_empty() {
        return Ok(result);
    }

    let resolved = std::fs::canonicalize(apk_path).unwrap_or_else(|_| apk_path.to_path_buf());
    let cache_path = fast_flags_cache_path_in(cache_root, &resolved, sdk);
    let stamp = cache_path.as_ref().and_then(|_| file_stamp(&resolved));
    let mut cache: BTreeMap<(u32, bool), String> = BTreeMap::new();

    if let (Some(cp), Some(st)) = (&cache_path, &stamp)
        && let Ok(meta) = std::fs::symlink_metadata(cp)
        && meta.file_type().is_file()
        && !meta.file_type().is_symlink()
        && let Some(cstamp) = stamp_from_metadata(&meta)
    {
        let mem_key = (cp.clone(), resolved.clone(), st.clone(), cstamp);
        if let Some(mem_hit) = MEM_FLAGS_CACHE
            .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&mem_key)
            .cloned()
        {
            cache = mem_hit;
        } else if let Ok(raw) = std::fs::read(cp)
            && let Ok(loaded) = serde_json::from_slice::<FlagsCacheFile>(&raw)
            && loaded.stamp == *st
        {
            for (id, is_proc, val) in loaded.values {
                cache.insert((id, is_proc), val);
            }
            let mut guard = MEM_FLAGS_CACHE
                .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if guard.len() >= MAX_MEM_FLAGS_ENTRIES {
                guard.clear();
            }
            guard.insert(mem_key, cache.clone());
        }
    }

    let all_cached = pending
        .iter()
        .all(|p| cache.contains_key(&(p.ident, p.field.is_process())));
    if all_cached {
        apply_resolved(&mut result, &pending, &cache);
        return Ok(result);
    }

    let mut file = std::fs::File::open(apk_path)?;
    let post_open_stamp = cache_path
        .as_ref()
        .and_then(|_| file.metadata().ok())
        .and_then(|meta| stamp_from_metadata(&meta));
    let mut zip = BoundedZip::open(&mut file, false)?;
    if !zip.contains("resources.arsc") {
        return Err(ApkError::Format(
            "Missing or duplicate manifest resource table".to_owned(),
        ));
    }
    let meta_size = zip.entry("resources.arsc").map(|m| m.size).unwrap_or(0);
    if meta_size > MAX_TABLE as u64 {
        return Err(ApkError::Format(
            "Manifest resource table exceeds limit".to_owned(),
        ));
    }
    let arsc_bytes = zip.read_entry("resources.arsc", Some(MAX_TABLE as u64))?;
    let table = ResourceTable::parse(arsc_bytes)?;
    resolve_pending(&table, &pending, sdk, &mut cache)?;
    apply_resolved(&mut result, &pending, &cache);

    if let (Some(cp), Some(st)) = (cache_path, post_open_stamp) {
        if let Some(parent) = cp.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let entries: Vec<(u32, bool, String)> = cache
            .iter()
            .map(|(&(id, is_proc), val)| (id, is_proc, val.clone()))
            .collect();
        if let Ok(bytes) = serde_json::to_vec(&FlagsCacheFile {
            stamp: st.clone(),
            values: entries,
        }) {
            let stem = cp.file_stem().and_then(|s| s.to_str()).unwrap_or("flags");
            let seq = NEXT_FLAGS_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let tmp = cp.with_file_name(format!(".{stem}.tmp.{}.{seq}", std::process::id()));
            if std::fs::write(&tmp, bytes).is_err() || std::fs::rename(&tmp, &cp).is_err() {
                let _ = std::fs::remove_file(&tmp);
            } else if let Ok(meta) = std::fs::symlink_metadata(&cp)
                && meta.file_type().is_file()
                && !meta.file_type().is_symlink()
                && let Some(cstamp) = stamp_from_metadata(&meta)
            {
                let mut guard = MEM_FLAGS_CACHE
                    .get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if guard.len() >= MAX_MEM_FLAGS_ENTRIES {
                    guard.clear();
                }
                guard.insert((cp, resolved, st, cstamp), cache);
            }
        }
    }

    Ok(result)
}
