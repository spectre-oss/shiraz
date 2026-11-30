// SPDX-License-Identifier: GPL-3.0-only
//! APK XML/ARSC service descriptors (`authenticators`, `sync_adapters`), sticky owner
//! reconciliation, and owner/descriptor resolution.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::path::Path;

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use shiraz_apk::arsc::MAX_TABLE;
use shiraz_apk::{
    BoundedZip, Manifest, MetaDataVal, ResourceTable, ServiceDecl, XmlNode, parse_xml,
};

use crate::error::{RegistryError, Result};
use crate::schema::{
    MAX_BROKER_REPLY_BYTES, MAX_QUERY_RECORDS, PackageRegistry, PackageRow, authenticate_caller_tx,
    is_app_enabled, manifest_items, parse_manifest_bool, parse_package_row,
};

const AUTH_ACTION: &str = "android.accounts.AccountAuthenticator";
const SYNC_ACTION: &str = "android.content.SyncAdapter";
const MAX_DESCRIPTOR_SERVICES: usize = 128;
const MAX_DESCRIPTOR_XML_BYTES: u64 = 1024 * 1024;
const MAX_REF_DEPTH: usize = 8;
const MAX_REF_VISITS: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthenticatorDescriptor {
    #[serde(rename = "type")]
    pub kind: String,
    pub component: String,
    pub custom_tokens: bool,
    pub label: u32,
    pub icon: u32,
    #[serde(rename = "smallIcon")]
    pub small_icon: u32,
    #[serde(rename = "accountPreferences")]
    pub account_preferences: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncAdapterDescriptor {
    pub component: String,
    pub authority: String,
    pub account_type: String,
    pub user_visible: bool,
    pub supports_uploading: bool,
    pub always_syncable: bool,
    pub allow_parallel_syncs: bool,
    pub settings_activity: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthenticatorOwner {
    #[serde(rename = "type")]
    pub kind: String,
    pub package: String,
    pub uid: u32,
    pub signers: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncAdapterOwner {
    pub authority: String,
    pub account_type: String,
    pub package: String,
    pub uid: u32,
    pub signers: String,
}

enum ResolvedRes {
    Str(String),
    Int(u32),
}

struct DescriptorResolver {
    archive: BoundedZip<File>,
    table: Option<ResourceTable>,
    visits: usize,
}

impl DescriptorResolver {
    fn open(apk: &Path) -> Result<Self> {
        let file = File::open(apk)?;
        let archive = BoundedZip::open(file, false)?;
        Ok(Self {
            archive,
            table: None,
            visits: 0,
        })
    }

    fn read_exact_entry(&mut self, name: &str, limit: u64) -> Result<Vec<u8>> {
        if !self.archive.contains(name) {
            return Err(RegistryError::Format(
                "Missing or duplicate service descriptor resource".to_owned(),
            ));
        }
        let meta = self
            .archive
            .entry(name)
            .ok_or_else(|| {
                RegistryError::Format("Missing or duplicate service descriptor resource".to_owned())
            })?
            .clone();
        if meta.size > limit {
            return Err(RegistryError::Format(
                "Service descriptor resource size limit".to_owned(),
            ));
        }
        self.archive
            .read_by_meta(&meta, limit)
            .map_err(|_| RegistryError::Format("Service descriptor resource size limit".to_owned()))
    }

    fn resolve(&mut self, ident: u32, depth: usize) -> Result<(u8, ResolvedRes)> {
        self.visits += 1;
        if depth > MAX_REF_DEPTH || self.visits > MAX_REF_VISITS {
            return Err(RegistryError::Format(
                "Service descriptor reference budget exceeded".to_owned(),
            ));
        }
        if self.table.is_none() {
            let bytes = self.read_exact_entry("resources.arsc", MAX_TABLE as u64)?;
            self.table = Some(ResourceTable::parse(bytes)?);
        }
        let values: BTreeSet<(u8, u32)> = {
            let table = self
                .table
                .as_ref()
                .ok_or_else(|| RegistryError::Format("Missing resource table".to_owned()))?;
            table
                .values(ident)?
                .into_iter()
                .map(|v| (v.data_type, v.data))
                .collect()
        };
        if values.len() != 1 {
            return Err(RegistryError::Format(
                "Missing or configuration-dependent service descriptor resource".to_owned(),
            ));
        }
        let Some(&(kind, value)) = values.iter().next() else {
            return Err(RegistryError::Format(
                "Missing or configuration-dependent service descriptor resource".to_owned(),
            ));
        };
        if kind == 1 {
            return self.resolve(value, depth + 1);
        }
        if kind == 3 {
            let table = self
                .table
                .as_ref()
                .ok_or_else(|| RegistryError::Format("Missing resource table".to_owned()))?;
            let text = table.string(value)?;
            Ok((kind, ResolvedRes::Str(text)))
        } else {
            Ok((kind, ResolvedRes::Int(value)))
        }
    }
}

fn parse_resource_id(value: &str) -> Result<u32> {
    let Some(body) = value.strip_prefix('@') else {
        return Err(RegistryError::Format(
            "Unresolved service descriptor resource name".to_owned(),
        ));
    };
    let parsed: u64 = if let Some(hex) = body.strip_prefix("0x") {
        if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(RegistryError::Format(
                "Unresolved service descriptor resource name".to_owned(),
            ));
        }
        u64::from_str_radix(hex, 16).map_err(|_| {
            RegistryError::Format("Unresolved service descriptor resource name".to_owned())
        })?
    } else {
        if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
            return Err(RegistryError::Format(
                "Unresolved service descriptor resource name".to_owned(),
            ));
        }
        body.parse::<u64>().map_err(|_| {
            RegistryError::Format("Unresolved service descriptor resource name".to_owned())
        })?
    };
    if parsed == 0 || parsed > u64::from(u32::MAX) {
        return Err(RegistryError::Format(
            "Invalid service descriptor resource ID".to_owned(),
        ));
    }
    Ok(parsed as u32)
}

fn node_android_attr(root: &XmlNode, name: &str) -> Option<String> {
    let attr = root.android_attr(name)?;
    if let Some(ref typed) = attr.typed
        && (typed.data_type == 1 || typed.data_type == 7)
    {
        return Some(format!("@0x{:08x}", typed.data));
    }
    Some(attr.value.clone())
}

fn is_xml_resource_name(raw: &str) -> bool {
    let Some(rest) = raw.strip_prefix("xml/") else {
        return false;
    };
    !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn is_safe_descriptor_xml_path(path: &str) -> bool {
    path.starts_with("res/")
        && !path.contains('\\')
        && !path.contains('\0')
        && !path.split('/').any(|seg| seg == "..")
}

fn inspect_service_descriptors<T>(
    apk: &Path,
    manifest: &Manifest,
    action: &str,
    meta_key: &str,
    root_tag: &str,
    mut decode: impl FnMut(&ServiceDecl, &XmlNode, &mut DescriptorResolver) -> Result<T>,
) -> Result<Vec<T>> {
    let services: Vec<&ServiceDecl> = manifest
        .services
        .iter()
        .filter(|svc| {
            svc.filters
                .iter()
                .any(|f| f.action.iter().any(|a| a == action))
        })
        .collect();
    if services.is_empty() {
        return Ok(Vec::new());
    }
    if services.len() > MAX_DESCRIPTOR_SERVICES {
        return Err(RegistryError::Format(
            "Service descriptor service count limit".to_owned(),
        ));
    }

    let mut resolver = DescriptorResolver::open(apk)?;
    let mut out = Vec::with_capacity(services.len());

    for service in services {
        let meta_entries: Vec<_> = service
            .metadata
            .iter()
            .filter(|m| m.name == meta_key)
            .collect();
        if meta_entries.len() != 1 || meta_entries[0].name_resource.is_some() {
            return Err(RegistryError::Format(
                "Service descriptor requires one literal metadata key".to_owned(),
            ));
        }
        let meta = meta_entries[0];
        let xml_path = match meta.kind.as_str() {
            "resource" => {
                let res_id = match meta.value {
                    MetaDataVal::Int(n) if n > 0 && n <= i64::from(u32::MAX) => n as u32,
                    _ => {
                        return Err(RegistryError::Format(
                            "Invalid service descriptor resource ID".to_owned(),
                        ));
                    }
                };
                match resolver.resolve(res_id, 0)? {
                    (3, ResolvedRes::Str(path)) => path,
                    _ => {
                        return Err(RegistryError::Format(
                            "Service descriptor XML resource is not a file".to_owned(),
                        ));
                    }
                }
            }
            "resource_name" => match &meta.value {
                MetaDataVal::Str(name) if is_xml_resource_name(name) => {
                    format!("res/{name}.xml")
                }
                _ => {
                    return Err(RegistryError::Format(
                        "Service descriptor metadata must reference XML".to_owned(),
                    ));
                }
            },
            _ => {
                return Err(RegistryError::Format(
                    "Service descriptor metadata must reference XML".to_owned(),
                ));
            }
        };

        if !is_safe_descriptor_xml_path(&xml_path) {
            return Err(RegistryError::Format(
                "Unsafe service descriptor XML resource path".to_owned(),
            ));
        }

        let data = resolver.read_exact_entry(&xml_path, MAX_DESCRIPTOR_XML_BYTES)?;
        let root = parse_xml(&data)
            .map_err(|_| RegistryError::Format("Malformed service descriptor XML".to_owned()))?;
        if root.tag != root_tag || !root.children.is_empty() {
            return Err(RegistryError::Format(
                "Invalid service descriptor XML root".to_owned(),
            ));
        }
        out.push(decode(service, &root, &mut resolver)?);
    }

    Ok(out)
}

pub fn inspect_authenticators(
    apk: &Path,
    manifest: &Manifest,
) -> Result<Vec<AuthenticatorDescriptor>> {
    inspect_service_descriptors(
        apk,
        manifest,
        AUTH_ACTION,
        AUTH_ACTION,
        "account-authenticator",
        |service, root, resolver| {
            let mut account_type = node_android_attr(root, "accountType");
            if let Some(ref raw) = account_type
                && raw.starts_with('@')
            {
                let res_id = parse_resource_id(raw)?;
                match resolver.resolve(res_id, 0)? {
                    (3, ResolvedRes::Str(s)) => account_type = Some(s),
                    _ => {
                        return Err(RegistryError::Format(
                            "Authenticator account type must be a string".to_owned(),
                        ));
                    }
                }
            }
            let Some(account_type) = account_type else {
                return Err(RegistryError::Format(
                    "Invalid authenticator account type".to_owned(),
                ));
            };
            if account_type.is_empty()
                || account_type.chars().count() > 1024
                || account_type.contains('\0')
            {
                return Err(RegistryError::Format(
                    "Invalid authenticator account type".to_owned(),
                ));
            }

            let mut custom =
                node_android_attr(root, "customTokens").unwrap_or_else(|| "false".to_owned());
            if custom.starts_with('@') {
                let res_id = parse_resource_id(&custom)?;
                match resolver.resolve(res_id, 0)? {
                    (0x12, ResolvedRes::Int(v)) => {
                        custom = if v != 0 { "true" } else { "false" }.to_owned();
                    }
                    _ => {
                        return Err(RegistryError::Format(
                            "Authenticator customTokens must be boolean".to_owned(),
                        ));
                    }
                }
            }
            if !matches!(custom.as_str(), "true" | "false" | "0" | "1") {
                return Err(RegistryError::Format(
                    "Invalid authenticator customTokens".to_owned(),
                ));
            }
            let custom_tokens = matches!(custom.as_str(), "true" | "1");

            let res_field = |name: &str| -> Result<u32> {
                match node_android_attr(root, name) {
                    Some(v) if !v.is_empty() => parse_resource_id(&v),
                    _ => Ok(0),
                }
            };

            Ok(AuthenticatorDescriptor {
                kind: account_type,
                component: service.name.clone(),
                custom_tokens,
                label: res_field("label")?,
                icon: res_field("icon")?,
                small_icon: res_field("smallIcon")?,
                account_preferences: res_field("accountPreferences")?,
            })
        },
    )
}

fn sync_string_attr(
    root: &XmlNode,
    resolver: &mut DescriptorResolver,
    name: &str,
    required: bool,
) -> Result<Option<String>> {
    let mut val = node_android_attr(root, name);
    if val.is_none() && !required {
        return Ok(None);
    }
    if let Some(ref raw) = val
        && raw.starts_with('@')
    {
        let res_id = parse_resource_id(raw)?;
        match resolver.resolve(res_id, 0)? {
            (3, ResolvedRes::Str(s)) => val = Some(s),
            _ => {
                return Err(RegistryError::Format(
                    "Sync adapter string resource required".to_owned(),
                ));
            }
        }
    }
    let Some(s) = val else {
        return Err(RegistryError::Format(format!(
            "Invalid sync adapter {name}"
        )));
    };
    if s.is_empty() || s.chars().count() > 1024 || s.contains('\0') {
        return Err(RegistryError::Format(format!(
            "Invalid sync adapter {name}"
        )));
    }
    Ok(Some(s))
}

fn sync_bool_attr(
    root: &XmlNode,
    resolver: &mut DescriptorResolver,
    name: &str,
    default: bool,
) -> Result<bool> {
    let Some(raw) = node_android_attr(root, name) else {
        return Ok(default);
    };
    if raw.starts_with('@') {
        let res_id = parse_resource_id(&raw)?;
        return match resolver.resolve(res_id, 0)? {
            (0x12, ResolvedRes::Int(v)) => Ok(v != 0),
            _ => Err(RegistryError::Format(
                "Sync adapter boolean resource required".to_owned(),
            )),
        };
    }
    match raw.as_str() {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(RegistryError::Format(format!(
            "Invalid sync adapter {name}"
        ))),
    }
}

pub fn inspect_sync_adapters(
    apk: &Path,
    manifest: &Manifest,
) -> Result<Vec<SyncAdapterDescriptor>> {
    inspect_service_descriptors(
        apk,
        manifest,
        SYNC_ACTION,
        SYNC_ACTION,
        "sync-adapter",
        |service, root, resolver| {
            let authority = sync_string_attr(root, resolver, "contentAuthority", true)?
                .ok_or_else(|| {
                    RegistryError::Format("Invalid sync adapter contentAuthority".to_owned())
                })?;
            let account_type =
                sync_string_attr(root, resolver, "accountType", true)?.ok_or_else(|| {
                    RegistryError::Format("Invalid sync adapter accountType".to_owned())
                })?;
            let user_visible = sync_bool_attr(root, resolver, "userVisible", true)?;
            let supports_uploading = sync_bool_attr(root, resolver, "supportsUploading", true)?;
            let always_syncable = sync_bool_attr(root, resolver, "isAlwaysSyncable", false)?;
            let allow_parallel_syncs = sync_bool_attr(root, resolver, "allowParallelSyncs", false)?;
            let settings_activity = sync_string_attr(root, resolver, "settingsActivity", false)?;

            Ok(SyncAdapterDescriptor {
                component: service.name.clone(),
                authority,
                account_type,
                user_visible,
                supports_uploading,
                always_syncable,
                allow_parallel_syncs,
                settings_activity,
            })
        },
    )
}

fn load_packages_ordered_by_uid(conn: &Connection) -> Result<Vec<PackageRow>> {
    let mut stmt = conn.prepare(
        "SELECT package, uid, version, sha256, signers, manifest FROM packages ORDER BY uid",
    )?;
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(parse_package_row(row)?);
    }
    Ok(out)
}

fn find_matching_service<'a>(
    manifest: &'a Value,
    component: &str,
    ambiguous_msg: &str,
) -> Result<&'a Value> {
    let matches: Vec<&Value> = manifest_items(manifest, "services")
        .iter()
        .filter(|svc| svc.get("name").and_then(Value::as_str) == Some(component))
        .collect();
    if matches.len() != 1 {
        return Err(RegistryError::Format(ambiguous_msg.to_owned()));
    }
    Ok(matches[0])
}

fn merge_descriptor_entry(row: &PackageRow, service: &Value, descriptor: &Value) -> Value {
    let mut obj = descriptor.as_object().cloned().unwrap_or_else(Map::new);
    obj.insert("package".to_owned(), Value::String(row.package.clone()));
    obj.insert("uid".to_owned(), Value::Number(row.uid.into()));
    obj.insert("apk_sha256".to_owned(), Value::String(row.sha256.clone()));
    let process = service
        .get("process")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&row.package);
    obj.insert("process".to_owned(), Value::String(process.to_owned()));
    Value::Object(obj)
}

type CandidateEntry = (PackageRow, Value, Value);

fn authenticator_candidates_tx(conn: &Connection) -> Result<BTreeMap<String, Vec<CandidateEntry>>> {
    let mut candidates: BTreeMap<String, Vec<CandidateEntry>> = BTreeMap::new();
    for row in load_packages_ordered_by_uid(conn)? {
        if !is_app_enabled(&row.manifest)? {
            continue;
        }
        let mut seen = HashSet::new();
        for descriptor in manifest_items(&row.manifest, "authenticators") {
            let component = descriptor
                .get("component")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    RegistryError::Format(
                        "Authenticator service identity is ambiguous or absent".to_owned(),
                    )
                })?;
            let service = find_matching_service(
                &row.manifest,
                component,
                "Authenticator service identity is ambiguous or absent",
            )?;
            if !parse_manifest_bool(service.get("enabled"), true)? {
                continue;
            }
            let kind = descriptor
                .get("type")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    RegistryError::Format("Invalid authenticator account type".to_owned())
                })?;
            if !seen.insert(kind.to_owned()) {
                return Err(RegistryError::Format(
                    "Duplicate authenticator type in one package".to_owned(),
                ));
            }
            candidates.entry(kind.to_owned()).or_default().push((
                row.clone(),
                service.clone(),
                descriptor.clone(),
            ));
        }
    }
    Ok(candidates)
}

/// Returns `true` if `authenticator_owners` already matches `reconcile_authenticator_owners_tx`.
pub(crate) fn authenticator_owners_reconciled_tx(conn: &Connection) -> Result<bool> {
    let candidates = authenticator_candidates_tx(conn)?;
    let mut previous: HashMap<String, (String, i64, String)> = HashMap::new();
    {
        let mut stmt =
            conn.prepare("SELECT type, package, uid, signers FROM authenticator_owners")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            previous.insert(row.get(0)?, (row.get(1)?, row.get(2)?, row.get(3)?));
        }
    }
    if previous.len() != candidates.len() {
        return Ok(false);
    }
    for (kind, entries) in &candidates {
        let Some((p_pkg, p_uid, p_signers)) = previous.get(kind) else {
            return Ok(false);
        };
        if !entries.iter().any(|(row, _, _)| {
            &row.package == p_pkg && row.uid == *p_uid && &row.signers == p_signers
        }) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Reconciles `authenticator_owners` deterministically inside the caller's write transaction.
pub fn reconcile_authenticator_owners_tx(conn: &Connection) -> Result<()> {
    let candidates = authenticator_candidates_tx(conn)?;
    let mut previous: HashMap<String, (String, i64, String)> = HashMap::new();
    {
        let mut stmt =
            conn.prepare("SELECT type, package, uid, signers FROM authenticator_owners")?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            previous.insert(row.get(0)?, (row.get(1)?, row.get(2)?, row.get(3)?));
        }
    }

    for (kind, entries) in &candidates {
        let mut selected = &entries[0].0;
        if let Some((p_pkg, p_uid, p_signers)) = previous.get(kind) {
            for (row, _, _) in entries {
                if &row.package == p_pkg && row.uid == *p_uid && &row.signers == p_signers {
                    selected = row;
                    break;
                }
            }
        }
        conn.execute(
            "INSERT OR REPLACE INTO authenticator_owners VALUES(?,?,?,?)",
            rusqlite::params![kind, selected.package, selected.uid, selected.signers],
        )?;
    }

    for kind in previous.keys() {
        if !candidates.contains_key(kind) {
            conn.execute("DELETE FROM authenticator_owners WHERE type=?", [kind])?;
        }
    }
    Ok(())
}

fn sync_adapter_candidates_tx(
    conn: &Connection,
) -> Result<BTreeMap<(String, String), Vec<CandidateEntry>>> {
    let mut candidates: BTreeMap<(String, String), Vec<CandidateEntry>> = BTreeMap::new();
    for row in load_packages_ordered_by_uid(conn)? {
        if !is_app_enabled(&row.manifest)? {
            continue;
        }
        let mut seen = HashSet::new();
        for descriptor in manifest_items(&row.manifest, "sync_adapters") {
            let component = descriptor
                .get("component")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    RegistryError::Format(
                        "Sync adapter service identity is ambiguous or absent".to_owned(),
                    )
                })?;
            let service = find_matching_service(
                &row.manifest,
                component,
                "Sync adapter service identity is ambiguous or absent",
            )?;
            if !parse_manifest_bool(service.get("enabled"), true)? {
                continue;
            }
            let authority = descriptor
                .get("authority")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    RegistryError::Format("Invalid sync adapter contentAuthority".to_owned())
                })?;
            let account_type = descriptor
                .get("account_type")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    RegistryError::Format("Invalid sync adapter accountType".to_owned())
                })?;
            let key = (authority.to_owned(), account_type.to_owned());
            if !seen.insert(key.clone()) {
                return Err(RegistryError::Format(
                    "Duplicate sync authority/account pair in one package".to_owned(),
                ));
            }
            candidates.entry(key).or_default().push((
                row.clone(),
                service.clone(),
                descriptor.clone(),
            ));
        }
    }
    Ok(candidates)
}

/// Returns `true` if `sync_adapter_owners` already matches `reconcile_sync_adapter_owners_tx`.
pub(crate) fn sync_adapter_owners_reconciled_tx(conn: &Connection) -> Result<bool> {
    let candidates = sync_adapter_candidates_tx(conn)?;
    let mut previous: HashMap<(String, String), (String, i64, String)> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT authority, account_type, package, uid, signers FROM sync_adapter_owners",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            previous.insert(
                (row.get(0)?, row.get(1)?),
                (row.get(2)?, row.get(3)?, row.get(4)?),
            );
        }
    }
    if previous.len() != candidates.len() {
        return Ok(false);
    }
    for (key, entries) in &candidates {
        let Some((p_pkg, p_uid, p_signers)) = previous.get(key) else {
            return Ok(false);
        };
        if !entries.iter().any(|(row, _, _)| {
            &row.package == p_pkg && row.uid == *p_uid && &row.signers == p_signers
        }) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Reconciles `sync_adapter_owners` deterministically inside the caller's write transaction.
pub fn reconcile_sync_adapter_owners_tx(conn: &Connection) -> Result<()> {
    let candidates = sync_adapter_candidates_tx(conn)?;
    let mut previous: HashMap<(String, String), (String, i64, String)> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT authority, account_type, package, uid, signers FROM sync_adapter_owners",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            previous.insert(
                (row.get(0)?, row.get(1)?),
                (row.get(2)?, row.get(3)?, row.get(4)?),
            );
        }
    }

    for (key, entries) in &candidates {
        let mut selected = &entries[0].0;
        if let Some((p_pkg, p_uid, p_signers)) = previous.get(key) {
            for (row, _, _) in entries {
                if &row.package == p_pkg && row.uid == *p_uid && &row.signers == p_signers {
                    selected = row;
                    break;
                }
            }
        }
        conn.execute(
            "INSERT OR REPLACE INTO sync_adapter_owners VALUES(?,?,?,?,?)",
            rusqlite::params![
                key.0,
                key.1,
                selected.package,
                selected.uid,
                selected.signers
            ],
        )?;
    }

    for key in previous.keys() {
        if !candidates.contains_key(key) {
            conn.execute(
                "DELETE FROM sync_adapter_owners WHERE authority=? AND account_type=?",
                rusqlite::params![key.0, key.1],
            )?;
        }
    }
    Ok(())
}

/// Returns owner-selected enabled sync adapters inside an active SQLite transaction.
pub fn selected_sync_adapters_tx(conn: &Connection) -> Result<Vec<Value>> {
    let mut owners: HashMap<(String, String), (String, i64, String)> = HashMap::new();
    {
        let mut stmt = conn.prepare(
            "SELECT authority, account_type, package, uid, signers FROM sync_adapter_owners",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            owners.insert(
                (row.get(0)?, row.get(1)?),
                (row.get(2)?, row.get(3)?, row.get(4)?),
            );
        }
    }

    let mut result = Vec::new();
    for (key, entries) in sync_adapter_candidates_tx(conn)? {
        let Some((o_pkg, o_uid, o_signers)) = owners.get(&key) else {
            return Err(RegistryError::Format(
                "Sync adapter owner unavailable or ambiguous".to_owned(),
            ));
        };
        let matching: Vec<_> = entries
            .iter()
            .filter(|(row, _, _)| {
                &row.package == o_pkg && row.uid == *o_uid && &row.signers == o_signers
            })
            .collect();
        if matching.len() != 1 {
            return Err(RegistryError::Format(
                "Sync adapter owner unavailable or ambiguous".to_owned(),
            ));
        }
        let (row, service, descriptor) = matching[0];
        result.push(merge_descriptor_entry(row, service, descriptor));
    }
    Ok(result)
}

fn validate_account_type(account_type: &str) -> Result<()> {
    if account_type.is_empty() || account_type.chars().count() > 1024 || account_type.contains('\0')
    {
        return Err(RegistryError::InvalidArgument(
            "Invalid account type".to_owned(),
        ));
    }
    if serde_json::to_vec(account_type)?.len() > 32_768 {
        return Err(RegistryError::InvalidArgument(
            "Account value byte limit".to_owned(),
        ));
    }
    Ok(())
}

impl PackageRegistry {
    /// Returns all current `authenticator_owners` rows ordered by `type`.
    pub fn authenticator_owners(&self) -> Result<Vec<AuthenticatorOwner>> {
        self.with_tx(|tx| {
            let mut stmt = tx.prepare(
                "SELECT type, package, uid, signers FROM authenticator_owners ORDER BY type",
            )?;
            let mut rows = stmt.query([])?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                out.push(AuthenticatorOwner {
                    kind: row.get(0)?,
                    package: row.get(1)?,
                    uid: row.get::<_, i64>(2)? as u32,
                    signers: row.get(3)?,
                });
            }
            Ok(out)
        })
    }

    /// Returns all current `sync_adapter_owners` rows ordered by `(authority, account_type)`.
    pub fn sync_adapter_owners(&self) -> Result<Vec<SyncAdapterOwner>> {
        self.with_tx(|tx| {
            let mut stmt = tx.prepare(
                "SELECT authority, account_type, package, uid, signers FROM sync_adapter_owners ORDER BY authority, account_type",
            )?;
            let mut rows = stmt.query([])?;
            let mut out = Vec::new();
            while let Some(row) = rows.next()? {
                out.push(SyncAdapterOwner {
                    authority: row.get(0)?,
                    account_type: row.get(1)?,
                    package: row.get(2)?,
                    uid: row.get::<_, i64>(3)? as u32,
                    signers: row.get(4)?,
                });
            }
            Ok(out)
        })
    }

    /// Lists owner-selected enabled authenticators for an authenticated caller.
    pub fn list_authenticators(&self, caller_uid: i64, caller_sha256: &str) -> Result<Vec<Value>> {
        self.with_tx(|tx| {
            authenticate_caller_tx(tx, caller_uid, caller_sha256)?;
            let mut owners: HashMap<String, (String, i64, String)> = HashMap::new();
            {
                let mut stmt =
                    tx.prepare("SELECT type, package, uid, signers FROM authenticator_owners")?;
                let mut rows = stmt.query([])?;
                while let Some(row) = rows.next()? {
                    owners.insert(row.get(0)?, (row.get(1)?, row.get(2)?, row.get(3)?));
                }
            }

            let mut result = Vec::new();
            for (kind, entries) in authenticator_candidates_tx(tx)? {
                let Some((o_pkg, o_uid, o_signers)) = owners.get(&kind) else {
                    return Err(RegistryError::Format(
                        "Authenticator owner unavailable".to_owned(),
                    ));
                };
                let selected: Vec<_> = entries
                    .iter()
                    .filter(|(row, _, _)| {
                        &row.package == o_pkg && row.uid == *o_uid && &row.signers == o_signers
                    })
                    .collect();
                if selected.len() != 1 {
                    return Err(RegistryError::Format(
                        "Authenticator owner identity changed".to_owned(),
                    ));
                }
                let (row, service, descriptor) = selected[0];
                result.push(merge_descriptor_entry(row, service, descriptor));
                if result.len() > MAX_QUERY_RECORDS {
                    return Err(RegistryError::Format(
                        "Authenticator enumeration count limit".to_owned(),
                    ));
                }
            }
            let reply_len =
                serde_json::to_vec(&json!({"ok": true, "authenticators": &result}))?.len();
            if reply_len > MAX_BROKER_REPLY_BYTES {
                return Err(RegistryError::Format(
                    "Authenticator enumeration reply size limit".to_owned(),
                ));
            }
            Ok(result)
        })
    }

    /// Resolves an authenticator owner for a managed session (requires matching caller signers).
    pub fn resolve_authenticator(
        &self,
        caller_uid: i64,
        caller_sha256: &str,
        account_type: &str,
    ) -> Result<Value> {
        self.resolve_authenticator_inner(caller_uid, caller_sha256, account_type, true)
    }

    /// Resolves an authenticator owner for an add-account session (cross-signer allowed).
    pub fn resolve_add_account(
        &self,
        caller_uid: i64,
        caller_sha256: &str,
        account_type: &str,
    ) -> Result<Value> {
        self.resolve_authenticator_inner(caller_uid, caller_sha256, account_type, false)
    }

    fn resolve_authenticator_inner(
        &self,
        caller_uid: i64,
        caller_sha256: &str,
        account_type: &str,
        managed: bool,
    ) -> Result<Value> {
        validate_account_type(account_type)?;
        self.with_tx(|tx| {
            let caller = authenticate_caller_tx(tx, caller_uid, caller_sha256)?;
            let mut stmt =
                tx.prepare("SELECT package, uid, signers FROM authenticator_owners WHERE type=?")?;
            let mut rows = stmt.query([account_type])?;
            let owner = rows
                .next()?
                .map(|r| -> rusqlite::Result<(String, i64, String)> {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })
                .transpose()?;
            let Some((o_pkg, o_uid, o_signers)) = owner else {
                return Err(RegistryError::Permission(
                    "Caller does not manage this account type".to_owned(),
                ));
            };
            if managed && caller.signers != o_signers {
                return Err(RegistryError::Permission(
                    "Caller does not manage this account type".to_owned(),
                ));
            }

            let candidates = authenticator_candidates_tx(tx)?;
            let entries = candidates
                .get(account_type)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let selected: Vec<_> = entries
                .iter()
                .filter(|(row, _, _)| {
                    row.package == o_pkg && row.uid == o_uid && row.signers == o_signers
                })
                .collect();
            if selected.len() != 1 {
                return Err(RegistryError::Permission(
                    "Authenticator owner unavailable".to_owned(),
                ));
            }
            let (row, service, descriptor) = selected[0];
            if parse_manifest_bool(service.get("isolated"), false)?
                || parse_manifest_bool(service.get("externalService"), false)?
            {
                return Err(RegistryError::Format(
                    "Isolated/external authenticator services are unsupported".to_owned(),
                ));
            }
            let result = merge_descriptor_entry(row, service, descriptor);
            if serde_json::to_vec(&result)?.len() > MAX_BROKER_REPLY_BYTES {
                return Err(RegistryError::Format(
                    "Authenticator resolution reply size limit".to_owned(),
                ));
            }
            Ok(result)
        })
    }

    /// Lists enabled sync adapters (all candidates, or owner-selected only if `selected_only`).
    pub fn list_sync_adapters(
        &self,
        caller_uid: i64,
        caller_sha256: &str,
        selected_only: bool,
    ) -> Result<Vec<Value>> {
        self.with_tx(|tx| {
            authenticate_caller_tx(tx, caller_uid, caller_sha256)?;
            let mut stmt = tx.prepare(
                "SELECT package, uid, version, sha256, signers, manifest FROM packages ORDER BY package",
            )?;
            let mut rows = stmt.query([])?;
            let mut result = Vec::new();
            while let Some(raw_row) = rows.next()? {
                let row = parse_package_row(raw_row)?;
                if !is_app_enabled(&row.manifest)? {
                    continue;
                }
                for descriptor in manifest_items(&row.manifest, "sync_adapters") {
                    let component = descriptor
                        .get("component")
                        .and_then(Value::as_str)
                        .ok_or_else(|| {
                            RegistryError::Format(
                                "Sync adapter service identity is ambiguous or absent".to_owned(),
                            )
                        })?;
                    let service = find_matching_service(
                        &row.manifest,
                        component,
                        "Sync adapter service identity is ambiguous or absent",
                    )?;
                    if !parse_manifest_bool(service.get("enabled"), true)? {
                        continue;
                    }
                    result.push(merge_descriptor_entry(&row, service, descriptor));
                    if result.len() > MAX_QUERY_RECORDS {
                        return Err(RegistryError::Format(
                            "Sync adapter enumeration count limit".to_owned(),
                        ));
                    }
                }
            }
            if selected_only {
                result = selected_sync_adapters_tx(tx)?;
            }
            let reply_len =
                serde_json::to_vec(&json!({"ok": true, "sync_adapters": &result}))?.len();
            if reply_len > MAX_BROKER_REPLY_BYTES {
                return Err(RegistryError::Format(
                    "Sync adapter enumeration reply size limit".to_owned(),
                ));
            }
            Ok(result)
        })
    }
}
