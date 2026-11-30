// SPDX-License-Identifier: GPL-3.0-only
//! Persistent NDJSON stdin/stdout parity driver for `shiraz-registry`.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::path::Path;

use serde_json::{Value, json};
use shiraz_registry::{
    DynamicReceiverCandidate, EnrollOptions, IntentFilterQuery, LookupKey, PackageLease,
    PackageRegistry, ProviderAccess, RegistryError, StaticSignerVerifier, SubjectSelector,
};
use shiraz_types::Sha256;

fn err_json(err: RegistryError) -> Value {
    json!({
        "ok": false,
        "error_kind": err.error_kind(),
        "error": err.to_string(),
    })
}

fn str_field<'a>(req: &'a Value, key: &str) -> Result<&'a str, RegistryError> {
    req.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| RegistryError::InvalidArgument(format!("Missing string field: {key}")))
}

fn opt_str_field<'a>(req: &'a Value, key: &str) -> Option<&'a str> {
    req.get(key).and_then(Value::as_str)
}

fn i64_field(req: &Value, key: &str) -> Result<i64, RegistryError> {
    req.get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| RegistryError::InvalidArgument(format!("Missing integer field: {key}")))
}

fn bool_field(req: &Value, key: &str, default: bool) -> bool {
    req.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn open_registry(req: &Value) -> Result<PackageRegistry, RegistryError> {
    let root = str_field(req, "root")?;
    PackageRegistry::open(Path::new(root))
}

fn parse_query(req: &Value) -> IntentFilterQuery {
    let categories = req
        .get("categories")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    IntentFilterQuery {
        mime: opt_str_field(req, "mime").map(str::to_owned),
        scheme: opt_str_field(req, "scheme").map(str::to_owned),
        has_data: bool_field(req, "has_data", false),
        categories,
    }
}

fn inspect_schema(reg: &PackageRegistry) -> Result<Value, RegistryError> {
    let conn = reg.connect()?;
    let user_version: i32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    let foreign_keys: i32 = conn.pragma_query_value(None, "foreign_keys", |r| r.get(0))?;
    let journal_mode: String = conn.pragma_query_value(None, "journal_mode", |r| r.get(0))?;
    let synchronous: i32 = conn.pragma_query_value(None, "synchronous", |r| r.get(0))?;
    let busy_timeout: i64 = conn.pragma_query_value(None, "busy_timeout", |r| r.get(0))?;

    let mut objects = Vec::new();
    let mut table_names = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT type, name, tbl_name, sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let kind: String = r.get(0)?;
            let name: String = r.get(1)?;
            let tbl_name: String = r.get(2)?;
            let sql: Option<String> = r.get(3)?;
            if kind == "table" {
                table_names.push(name.clone());
            }
            objects.push(json!({
                "type": kind,
                "name": name,
                "tbl_name": tbl_name,
                "sql": sql,
            }));
        }
    }

    let mut table_infos: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    for tbl in table_names {
        let sql = format!("PRAGMA table_info({tbl})");
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query([])?;
        let mut cols = Vec::new();
        while let Some(r) = rows.next()? {
            cols.push(json!({
                "cid": r.get::<_, i64>(0)?,
                "name": r.get::<_, String>(1)?,
                "type": r.get::<_, String>(2)?,
                "notnull": r.get::<_, i64>(3)?,
                "dflt_value": r.get::<_, Option<String>>(4)?,
                "pk": r.get::<_, i64>(5)?,
            }));
        }
        table_infos.insert(tbl, cols);
    }

    Ok(json!({
        "ok": true,
        "user_version": user_version,
        "pragmas": {
            "foreign_keys": foreign_keys,
            "journal_mode": journal_mode.to_ascii_lowercase(),
            "synchronous": synchronous,
            "busy_timeout": busy_timeout,
        },
        "objects": objects,
        "table_info": table_infos,
    }))
}

fn handle_request(req: &Value) -> Value {
    let Some(op) = req.get("op").and_then(Value::as_str) else {
        return json!({"ok": false, "error_kind": "value", "error": "Missing op"});
    };

    let res: Result<Value, RegistryError> = (|| match op {
        "open_and_inspect_schema" => {
            let reg = open_registry(req)?;
            inspect_schema(&reg)
        }
        "enroll" => {
            let reg = open_registry(req)?;
            let apk = Path::new(str_field(req, "apk")?);
            let signer_strs = req
                .get("signers")
                .and_then(Value::as_array)
                .ok_or_else(|| {
                    RegistryError::InvalidArgument("Missing signers array".to_owned())
                })?;
            let mut signers = Vec::with_capacity(signer_strs.len());
            for s in signer_strs {
                let raw = s.as_str().ok_or_else(|| {
                    RegistryError::InvalidArgument("Signer must be string".to_owned())
                })?;
                signers.push(Sha256::parse(raw)?);
            }
            let verifier = StaticSignerVerifier::new(signers)?;
            let opts = EnrollOptions {
                expected_package: opt_str_field(req, "expected_package"),
                expected_sha256: opt_str_field(req, "expected_sha256"),
                expected_current: opt_str_field(req, "expected_current"),
            };
            let enrolled = reg.enroll_with(apk, &verifier, opts)?;
            Ok(json!({"ok": true, "enrolled": enrolled}))
        }
        "retire" => {
            let reg = open_registry(req)?;
            let pkg = str_field(req, "package")?;
            let sha = str_field(req, "expected_sha256")?;
            let uid = i64_field(req, "expected_uid")?;
            let retired = reg.retire(pkg, sha, uid)?;
            Ok(json!({"ok": true, "retired": retired}))
        }
        "identity" => {
            let reg = open_registry(req)?;
            let id = reg.identity(str_field(req, "package")?)?;
            Ok(json!({"ok": true, "identity": id}))
        }
        "launch_apk" => {
            let reg = open_registry(req)?;
            let path = reg.launch_apk(
                str_field(req, "package")?,
                str_field(req, "expected_sha256")?,
            )?;
            Ok(json!({"ok": true, "path": path.to_string_lossy()}))
        }
        "authenticate_process" => {
            let reg = open_registry(req)?;
            let pkg = str_field(req, "package")?;
            let uid = i64_field(req, "uid")?;
            let uid_u32 = u32::try_from(uid).map_err(|_| {
                RegistryError::Permission("Process package generation changed".to_owned())
            })?;
            let sha = str_field(req, "sha256")?;
            reg.authenticate_process(pkg, uid_u32, sha)?;
            Ok(json!({"ok": true}))
        }
        "acquire_lease_and_check" => {
            let reg = open_registry(req)?;
            let pkg = str_field(req, "package")?;
            let sha = str_field(req, "expected_sha256")?;
            let lease = reg.lease(pkg, sha)?;
            if let Some(upgrade_apk) = opt_str_field(req, "upgrade_apk") {
                let signer_strs = req
                    .get("signers")
                    .and_then(Value::as_array)
                    .ok_or_else(|| RegistryError::InvalidArgument("Missing signers".to_owned()))?;
                let mut signers = Vec::new();
                for s in signer_strs {
                    signers.push(Sha256::parse(s.as_str().unwrap_or(""))?);
                }
                let verifier = StaticSignerVerifier::new(signers)?;
                let upgrade_res =
                    reg.enroll_with(Path::new(upgrade_apk), &verifier, EnrollOptions::default());
                return Ok(json!({
                    "ok": true,
                    "identity": lease.identity(),
                    "upgrade_result": match upgrade_res {
                        Ok(e) => json!({"ok": true, "enrolled": e}),
                        Err(err) => err_json(err),
                    }
                }));
            }
            Ok(json!({"ok": true, "identity": lease.identity()}))
        }
        "lookup_package" => {
            let reg = open_registry(req)?;
            let caller_uid = i64_field(req, "caller_uid")?;
            let caller_sha256 = str_field(req, "caller_sha256")?;
            let key = if bool_field(req, "all_packages", false) {
                LookupKey::All
            } else if let Some(uid) = req.get("uid").and_then(Value::as_i64) {
                LookupKey::Uid(uid)
            } else if let Some(pkg) = opt_str_field(req, "package") {
                LookupKey::Package(pkg)
            } else {
                return Err(RegistryError::InvalidArgument(
                    "Exactly one package lookup key is required".to_owned(),
                ));
            };
            let packages = reg.lookup_package(caller_uid, caller_sha256, key)?;
            Ok(json!({"ok": true, "packages": packages}))
        }
        "list_packages_host" => {
            let reg = open_registry(req)?;
            let packages = reg.list_packages_host()?;
            Ok(json!({"ok": true, "packages": packages}))
        }
        "package_metadata" => {
            let reg = open_registry(req)?;
            let caller_uid = i64_field(req, "caller_uid")?;
            let caller_sha256 = str_field(req, "caller_sha256")?;
            let package = str_field(req, "package")?;
            let stream = bool_field(req, "stream", false);
            let metadata = if let Some(data_root) = opt_str_field(req, "data_apps_root") {
                reg.package_metadata_with_data_root(
                    caller_uid,
                    caller_sha256,
                    package,
                    Path::new(data_root),
                    stream,
                )?
            } else {
                reg.package_metadata(caller_uid, caller_sha256, package, stream)?
            };
            Ok(json!({"ok": true, "metadata": metadata}))
        }
        "check_permission" => {
            let reg = open_registry(req)?;
            let caller_uid = i64_field(req, "caller_uid")?;
            let caller_sha256 = str_field(req, "caller_sha256")?;
            let permission = str_field(req, "permission")?;
            let kind = str_field(req, "kind")?;
            let subject = match kind {
                "package" => SubjectSelector::Package(str_field(req, "subject")?),
                "uid" => SubjectSelector::Uid(i64_field(req, "subject")?),
                _ => {
                    return Err(RegistryError::InvalidArgument(
                        "Invalid permission selector".to_owned(),
                    ));
                }
            };
            let grant = reg.check_permission(caller_uid, caller_sha256, permission, subject)?;
            Ok(json!({"ok": true, "grant": grant}))
        }
        "compare_signatures" => {
            let reg = open_registry(req)?;
            let caller_uid = i64_field(req, "caller_uid")?;
            let caller_sha256 = str_field(req, "caller_sha256")?;
            let kind = str_field(req, "kind")?;
            let (first, second) = match kind {
                "package" => (
                    SubjectSelector::Package(str_field(req, "first")?),
                    SubjectSelector::Package(str_field(req, "second")?),
                ),
                "uid" => (
                    SubjectSelector::Uid(i64_field(req, "first")?),
                    SubjectSelector::Uid(i64_field(req, "second")?),
                ),
                _ => {
                    return Err(RegistryError::InvalidArgument(
                        "Invalid signature selector".to_owned(),
                    ));
                }
            };
            let verdict = reg.compare_signatures(caller_uid, caller_sha256, first, second)?;
            Ok(json!({"ok": true, "verdict": verdict}))
        }
        "authorize_launcher" => {
            let reg = open_registry(req)?;
            let res = reg.authorize_launcher(
                i64_field(req, "caller_uid")?,
                str_field(req, "target_package")?,
                str_field(req, "caller_sha256")?,
                str_field(req, "target_sha256")?,
            )?;
            Ok(json!({"ok": true, "result": res}))
        }
        "resolve_activity" => {
            let reg = open_registry(req)?;
            let res = reg.resolve_activity(
                i64_field(req, "caller_uid")?,
                str_field(req, "caller_sha256")?,
                str_field(req, "target_package")?,
                str_field(req, "component")?,
            )?;
            Ok(json!({"ok": true, "result": res}))
        }
        "authorize_service" => {
            let reg = open_registry(req)?;
            let res = reg.authorize_service(
                i64_field(req, "caller_uid")?,
                str_field(req, "target_package")?,
                str_field(req, "component")?,
                opt_str_field(req, "caller_sha256"),
            )?;
            Ok(json!({"ok": true, "result": res}))
        }
        "resolve_service_action" => {
            let reg = open_registry(req)?;
            let query = parse_query(req);
            let res = reg.resolve_service_action(
                i64_field(req, "caller_uid")?,
                str_field(req, "target_package")?,
                str_field(req, "action")?,
                str_field(req, "caller_sha256")?,
                &query,
            )?;
            Ok(json!({"ok": true, "result": res}))
        }
        "authorize_job" => {
            let reg = open_registry(req)?;
            let res = reg.authorize_job(
                i64_field(req, "caller_uid")?,
                str_field(req, "caller_sha256")?,
                str_field(req, "component")?,
            )?;
            Ok(json!({"ok": true, "result": res}))
        }
        "authorize_receiver" => {
            let reg = open_registry(req)?;
            let res = reg.authorize_receiver(
                i64_field(req, "caller_uid")?,
                str_field(req, "target_package")?,
                str_field(req, "component")?,
                str_field(req, "caller_sha256")?,
                opt_str_field(req, "target_sha256"),
                opt_str_field(req, "recipient_permission"),
            )?;
            Ok(json!({"ok": true, "result": res}))
        }
        "query_receivers" => {
            let reg = open_registry(req)?;
            let query = parse_query(req);
            let res = reg.query_receivers(
                i64_field(req, "caller_uid")?,
                str_field(req, "target_package")?,
                str_field(req, "action")?,
                str_field(req, "caller_sha256")?,
                opt_str_field(req, "recipient_permission"),
                &query,
            )?;
            Ok(json!({"ok": true, "receivers": res}))
        }
        "filter_dynamic_receivers" => {
            let reg = open_registry(req)?;
            let candidates_val = req
                .get("candidates")
                .ok_or_else(|| RegistryError::InvalidArgument("Missing candidates".to_owned()))?;
            let candidates: Vec<DynamicReceiverCandidate> =
                serde_json::from_value(candidates_val.clone())?;
            let res = reg.filter_dynamic_receivers(
                i64_field(req, "caller_uid")?,
                str_field(req, "caller_sha256")?,
                &candidates,
                opt_str_field(req, "recipient_permission"),
            )?;
            Ok(json!({"ok": true, "receivers": res}))
        }
        "resolve_provider" => {
            let reg = open_registry(req)?;
            let access = match str_field(req, "access")? {
                "read" => ProviderAccess::Read,
                "write" => ProviderAccess::Write,
                _ => {
                    return Err(RegistryError::InvalidArgument(
                        "Provider access must be read or write".to_owned(),
                    ));
                }
            };
            let res = reg.resolve_provider(
                i64_field(req, "caller_uid")?,
                str_field(req, "caller_sha256")?,
                str_field(req, "authority")?,
                access,
            )?;
            Ok(json!({"ok": true, "result": res}))
        }
        "resolve_authenticator" => {
            let reg = open_registry(req)?;
            let res = reg.resolve_authenticator(
                i64_field(req, "caller_uid")?,
                str_field(req, "caller_sha256")?,
                str_field(req, "account_type")?,
            )?;
            Ok(json!({"ok": true, "result": res}))
        }
        "resolve_add_account" => {
            let reg = open_registry(req)?;
            let res = reg.resolve_add_account(
                i64_field(req, "caller_uid")?,
                str_field(req, "caller_sha256")?,
                str_field(req, "account_type")?,
            )?;
            Ok(json!({"ok": true, "result": res}))
        }
        "list_authenticators" => {
            let reg = open_registry(req)?;
            let res = reg.list_authenticators(
                i64_field(req, "caller_uid")?,
                str_field(req, "caller_sha256")?,
            )?;
            Ok(json!({"ok": true, "authenticators": res}))
        }
        "list_sync_adapters" => {
            let reg = open_registry(req)?;
            let res = reg.list_sync_adapters(
                i64_field(req, "caller_uid")?,
                str_field(req, "caller_sha256")?,
                bool_field(req, "selected_only", false),
            )?;
            Ok(json!({"ok": true, "sync_adapters": res}))
        }
        "authenticator_owners" => {
            let reg = open_registry(req)?;
            let res = reg.authenticator_owners()?;
            Ok(json!({"ok": true, "owners": res}))
        }
        "sync_adapter_owners" => {
            let reg = open_registry(req)?;
            let res = reg.sync_adapter_owners()?;
            Ok(json!({"ok": true, "owners": res}))
        }
        other => Err(RegistryError::InvalidArgument(format!(
            "Unknown op: {other}"
        ))),
    })();

    match res {
        Ok(val) => val,
        Err(err) => err_json(err),
    }
}

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    let mut active_lease: Option<PackageLease> = None;

    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                let _ = writeln!(
                    out,
                    "{}",
                    json!({"ok": false, "error_kind": "value", "error": format!("bad json: {err}")})
                );
                let _ = out.flush();
                continue;
            }
        };

        let op = req.get("op").and_then(Value::as_str);
        if op == Some("hold_lease") {
            let resp = (|| -> Result<Value, RegistryError> {
                let reg = open_registry(&req)?;
                let lease = reg.lease(
                    str_field(&req, "package")?,
                    str_field(&req, "expected_sha256")?,
                )?;
                let id_val = serde_json::to_value(lease.identity())?;
                active_lease = Some(lease);
                Ok(json!({"ok": true, "identity": id_val}))
            })();
            let _ = writeln!(out, "{}", resp.unwrap_or_else(err_json));
            let _ = out.flush();
            continue;
        }
        if op == Some("release_lease") {
            active_lease = None;
            let _ = writeln!(out, "{}", json!({"ok": true}));
            let _ = out.flush();
            continue;
        }

        let resp = handle_request(&req);
        let _ = writeln!(out, "{resp}");
        let _ = out.flush();
    }
    drop(active_lease);
}
