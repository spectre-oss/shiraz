// SPDX-License-Identifier: GPL-3.0-only
//! CLI differential parity harness for `tests/parity/part1_core_wire.py`.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};

use serde_json::{Map, Value, json};
use shiraz_types::{
    Abi, ComponentName, DeviceProfile, HostOs, LaunchSettings, PackageName, ProcessName,
    SandboxPolicy, Uid, default_host_page_size, elf_needs_copy_load, native_abi,
    normalize_settings, supports_native_abis,
};
use shiraz_wire::base64;
use shiraz_wire::broker_1zhs;
use shiraz_wire::daemon_ipc::{
    DaemonReply, DaemonRequest, DaemonStatus, InstalledReceipt, UninstalledReceipt,
};
use shiraz_wire::error::WireError;
use shiraz_wire::host_control::{ControlOp, ControlReply, HostIdentity, decode_control_frame};
use shiraz_wire::job_definition::{JobDefinition, JobLaunch};
use shiraz_wire::job_work::{JobWorkItemWire, JobWorkReply, JobWorkRequest};
use shiraz_wire::pending_intent::{
    PendingIntentReply, PendingIntentRequest, PendingIntentStatus, parse_live_reference,
};
use shiraz_wire::process_ctl::{PidReportBuffer, encode_pid_report};
use shiraz_wire::properties::encode_properties_text;
use shiraz_wire::shzf::ShzfHeader;
use shiraz_wire::shzmap::{ShzMapCatalog, ShzMapping};
use shiraz_wire::spr::{SprValue, decode_spr, encode_spr, spr_filename};
use shiraz_wire::sync_dispatch::{SyncDispatchClaim, SyncExtra};
use shiraz_wire::warm_pool::{WarmPoolHandoff, decode_handoff_payload, encode_handoff_payload};

fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

fn from_hex(s: &str) -> Result<Vec<u8>, String> {
    if !s.len().is_multiple_of(2) {
        return Err("odd hex length".to_owned());
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let (pairs, _) = s.as_bytes().as_chunks::<2>();
    for &[hi, lo] in pairs {
        let h = hex_val(hi).ok_or_else(|| "invalid hex".to_owned())?;
        let l = hex_val(lo).ok_or_else(|| "invalid hex".to_owned())?;
        out.push((h << 4) | l);
    }
    Ok(out)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn req_str<'a>(obj: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    obj.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("missing string {key}"))
}

fn req_u64(obj: &Map<String, Value>, key: &str) -> Result<u64, String> {
    obj.get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("missing u64 {key}"))
}

fn handle_request(req: &Value) -> Result<Value, String> {
    let obj = req.as_object().ok_or("request must be JSON object")?;
    let op = req_str(obj, "op")?;
    match op {
        "types_package_name" => {
            let p = PackageName::parse(req_str(obj, "value")?).map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "value": p.as_str()}))
        }
        "types_component_qualify" => {
            let c = ComponentName::qualify_with_str(req_str(obj, "package")?, req_str(obj, "raw")?)
                .map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "value": c.as_str()}))
        }
        "types_process_normalize" => {
            let p = ProcessName::normalize(req_str(obj, "package")?, req_str(obj, "raw")?)
                .map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "value": p.as_str()}))
        }
        "types_uid" => {
            let u: Uid = serde_json::from_value(obj.get("value").cloned().unwrap_or(Value::Null))
                .map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "value": u.get()}))
        }
        "types_abi" => {
            let machine = obj.get("machine").and_then(Value::as_str);
            let abi = native_abi(machine).map(|a| a.as_str());
            let abis: Vec<&str> = obj
                .get("abis")
                .and_then(Value::as_array)
                .map(|arr| arr.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let supports = supports_native_abis(&abis, machine);
            Ok(json!({"ok": true, "abi": abi, "supports": supports}))
        }
        "types_host_os" => {
            let os = HostOs::parse(req_str(obj, "system")?).map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "os": os.as_str(), "tag": os.host_tag()}))
        }
        "types_page_size" => {
            let os = HostOs::parse(req_str(obj, "system")?).map_err(|e| e.to_string())?;
            let abi = obj
                .get("machine")
                .and_then(Value::as_str)
                .and_then(Abi::from_host_machine);
            let page_size = default_host_page_size(os, abi);
            let p_align = obj.get("p_align").and_then(Value::as_u64);
            let copy_load = elf_needs_copy_load(p_align, page_size).map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "page_size": page_size, "copy_load": copy_load}))
        }
        "types_normalize_settings" => {
            let settings: LaunchSettings =
                normalize_settings(obj.get("settings")).map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "settings": settings}))
        }
        "types_launch_settings_serde" => {
            let settings: LaunchSettings =
                serde_json::from_value(obj.get("settings").cloned().unwrap_or(Value::Null))
                    .map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "settings": settings}))
        }
        "types_sandbox_policy" => {
            let policy: SandboxPolicy =
                serde_json::from_value(obj.get("policy").cloned().unwrap_or(Value::Null))
                    .map_err(|e| e.to_string())?;
            policy.validate().map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "policy": policy}))
        }
        "types_device_profile" => {
            let expected = match obj.get("expected_abi") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(Abi::parse(s).map_err(|e| e.to_string())?),
                Some(_) => return Err("invalid expected_abi".to_owned()),
            };
            let profile = DeviceProfile::parse_and_validate(req_str(obj, "text")?, expected)
                .map_err(|e| e.to_string())?;
            Ok(json!({
                "ok": true,
                "values": profile.values(),
                "properties_text": profile.to_properties_text()
            }))
        }
        "1zhs_encode" => {
            let value = obj.get("value").ok_or("missing value")?;
            let fd_count = req_u64(obj, "fd_count")? as u32;
            let max_bytes = req_u64(obj, "max_bytes")? as usize;
            let frame = broker_1zhs::encode_packet(value, fd_count, max_bytes)
                .map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "hex": to_hex(&frame)}))
        }
        "1zhs_decode" => {
            let frame = from_hex(req_str(obj, "hex")?)?;
            let max_bytes = req_u64(obj, "max_bytes")? as usize;
            let max_desc = req_u64(obj, "max_descriptors")? as usize;
            let (value, fd_count) = broker_1zhs::decode_packet(&frame, max_bytes, max_desc)
                .map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "value": value, "fd_count": fd_count}))
        }
        "1zhs_decode_payload" => {
            let frame = from_hex(req_str(obj, "hex")?)?;
            let max_bytes = req_u64(obj, "max_bytes")? as usize;
            let max_desc = req_u64(obj, "max_descriptors")? as usize;
            let (payload, fd_count) = broker_1zhs::decode_payload(&frame, max_bytes, max_desc)
                .map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "payload_hex": to_hex(payload), "fd_count": fd_count}))
        }
        "warm_pool_encode" => {
            let env_pairs = parse_pairs(obj.get("env_pairs"))?;
            let prop_pairs = parse_pairs(obj.get("prop_pairs"))?;
            let activity_args = obj
                .get("activity_args")
                .and_then(Value::as_array)
                .ok_or("missing activity_args")?
                .iter()
                .map(|v| v.as_str().map(str::to_owned).ok_or("bad arg"))
                .collect::<Result<Vec<_>, _>>()?;
            let payload = WarmPoolHandoff {
                data_dir: req_str(obj, "data_dir")?.to_owned(),
                app_lib_dir: req_str(obj, "app_lib_dir")?.to_owned(),
                cp_apk: req_str(obj, "cp_apk")?.to_owned(),
                env_pairs,
                prop_pairs,
                activity_args,
            };
            let bytes = encode_handoff_payload(&payload).map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "hex": to_hex(&bytes)}))
        }
        "warm_pool_decode" => {
            let bytes = from_hex(req_str(obj, "hex")?)?;
            let h = decode_handoff_payload(&bytes).map_err(|e| e.to_string())?;
            Ok(json!({
                "ok": true,
                "data_dir": h.data_dir,
                "app_lib_dir": h.app_lib_dir,
                "cp_apk": h.cp_apk,
                "env_pairs": h.env_pairs,
                "prop_pairs": h.prop_pairs,
                "activity_args": h.activity_args,
            }))
        }
        "daemon_status_encode" => {
            let status: DaemonStatus =
                serde_json::from_value(obj.get("status").cloned().unwrap_or(Value::Null))
                    .map_err(|e| e.to_string())?;
            let text = status.encode_status_json().map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "text": text}))
        }
        "daemon_status_decode" => {
            let status = DaemonStatus::decode_status_json(req_str(obj, "text")?.as_bytes())
                .map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "status": status}))
        }
        "daemon_request_roundtrip" => {
            let line = req_str(obj, "line")?;
            let req = DaemonRequest::decode_line(line.as_bytes()).map_err(|e| e.to_string())?;
            let val = req.to_json_value().map_err(|e| e.to_string())?;
            let encoded = req.encode_line().map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "value": val, "line": String::from_utf8_lossy(&encoded)}))
        }
        "daemon_reply_roundtrip" => {
            let kind = req_str(obj, "kind")?;
            let reply = match kind {
                "error" => DaemonReply::Error {
                    error: req_str(obj, "error")?.to_owned(),
                },
                "shutdown" => DaemonReply::Shutdown,
                "stop_all" => DaemonReply::StopAll {
                    stopped: vec!["com.example.a".into()],
                },
                "install" => DaemonReply::Install {
                    installed: serde_json::from_value::<InstalledReceipt>(
                        obj.get("installed").cloned().unwrap_or(Value::Null),
                    )
                    .map_err(|e| e.to_string())?,
                },
                "uninstall" => DaemonReply::Uninstall {
                    uninstalled: serde_json::from_value::<UninstalledReceipt>(
                        obj.get("uninstalled").cloned().unwrap_or(Value::Null),
                    )
                    .map_err(|e| e.to_string())?,
                },
                _ => return Err("unknown daemon reply kind".to_owned()),
            };
            let line = reply.encode_line().map_err(|e| e.to_string())?;
            let decoded = DaemonReply::decode_line_value(&line).map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "value": decoded}))
        }
        "host_control_decode" => {
            let bytes = from_hex(req_str(obj, "line_hex")?)?;
            match decode_control_frame(&bytes) {
                Ok(parsed) => {
                    let (op_name, payload) = match parsed {
                        ControlOp::Start {
                            package,
                            sha256,
                            requester,
                            settings,
                        } => (
                            "start",
                            json!({"package": package, "sha256": sha256, "requester": requester, "settings": settings}),
                        ),
                        ControlOp::Stop { package, launch_id } => {
                            ("stop", json!({"package": package, "launch_id": launch_id}))
                        }
                        ControlOp::Retire {
                            package,
                            sha256,
                            uid,
                        } => (
                            "retire",
                            json!({"package": package, "sha256": sha256, "uid": uid}),
                        ),
                        ControlOp::Quiesce {
                            package,
                            sha256,
                            uid,
                        } => (
                            "quiesce",
                            json!({"package": package, "sha256": sha256, "uid": uid}),
                        ),
                        ControlOp::Resume {
                            package,
                            sha256,
                            uid,
                        } => (
                            "resume",
                            json!({"package": package, "sha256": sha256, "uid": uid}),
                        ),
                        ControlOp::Identity { package } => {
                            ("identity", json!({"package": package}))
                        }
                        ControlOp::Status => ("status", json!({})),
                        ControlOp::Shutdown => ("shutdown", json!({})),
                    };
                    Ok(json!({"ok": true, "op_name": op_name, "parsed": payload}))
                }
                Err(WireError::InvalidControlFrame) => Ok(
                    json!({"ok": false, "error_kind": "frame", "error": "Invalid control frame"}),
                ),
                Err(e) => Ok(json!({"ok": false, "error_kind": "request", "error": e.to_string()})),
            }
        }
        "host_control_reply" => {
            let kind = req_str(obj, "kind")?;
            let reply = match kind {
                "identity" => ControlReply::Identity {
                    finished: vec![],
                    found: true,
                    identity: Some(HostIdentity {
                        package: "test.app".into(),
                        uid: Uid::new(10000).map_err(|e| e.to_string())?,
                        sha256: shiraz_types::Sha256::parse(&"a".repeat(64))
                            .map_err(|e| e.to_string())?,
                    }),
                    quiesced: false,
                },
                "error" => ControlReply::Error {
                    finished: Some(vec![]),
                    error: req_str(obj, "error")?.to_owned(),
                },
                _ => return Err("unknown host_control_reply kind".to_owned()),
            };
            let line = reply.encode_line().map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "line": String::from_utf8_lossy(&line)}))
        }
        "process_ctl_encode_pid" => {
            let pid = req_u64(obj, "pid")? as u32;
            let bytes = encode_pid_report(pid).map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "hex": to_hex(&bytes)}))
        }
        "process_ctl_decode_chunks" => {
            let chunks = obj
                .get("chunks_hex")
                .and_then(Value::as_array)
                .ok_or("missing chunks_hex")?;
            let mut buf = PidReportBuffer::new();
            let mut last = None;
            for c in chunks {
                let raw = from_hex(c.as_str().ok_or("bad chunk hex")?)?;
                last = buf.push(&raw).map_err(|e| e.to_string())?;
            }
            Ok(json!({"ok": true, "pid": last}))
        }
        "pending_intent_b64_decode" => {
            let raw = base64::decode_bounded(req_str(obj, "b64")?, req_u64(obj, "limit")? as usize)
                .map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "hex": to_hex(&raw)}))
        }
        "pending_intent_b64_encode" => {
            let raw = from_hex(req_str(obj, "hex")?)?;
            Ok(json!({"ok": true, "b64": base64::encode(&raw)}))
        }
        "pending_intent_request_decode" => {
            let parsed = PendingIntentRequest::decode_json(req_str(obj, "json")?.as_bytes())
                .map_err(|e| e.to_string())?;
            let encoded = parsed.encode_json().map_err(|e| e.to_string())?;
            let v: Value = serde_json::from_slice(&encoded).map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "request": v}))
        }
        "pending_intent_reply_decode" => {
            let parsed = PendingIntentReply::decode_json(req_str(obj, "json")?.as_bytes())
                .map_err(|e| e.to_string())?;
            let encoded = parsed.encode_json().map_err(|e| e.to_string())?;
            let v: Value = serde_json::from_slice(&encoded).map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "reply": v}))
        }
        "pending_intent_status_decode" => {
            let delivery = obj
                .get("delivery")
                .and_then(Value::as_bool)
                .ok_or("missing delivery")?;
            let status =
                PendingIntentStatus::decode_json(req_str(obj, "json")?.as_bytes(), delivery)
                    .map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "code": status as u8}))
        }
        "pending_intent_live_ref" => {
            let raw = from_hex(req_str(obj, "payload_hex")?)?;
            let parsed = parse_live_reference(&raw).map_err(|e| e.to_string())?;
            Ok(json!({
                "ok": true,
                "ref": parsed.map(|(n, s)| json!([n.as_str(), s.as_str()]))
            }))
        }
        "sync_dispatch_encode" => {
            let claim: SyncDispatchClaim =
                serde_json::from_value(obj.get("claim").cloned().unwrap_or(Value::Null))
                    .map_err(|e| e.to_string())?;
            let bytes = claim.encode().map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "hex": to_hex(&bytes)}))
        }
        "sync_dispatch_decode" => {
            let bytes = from_hex(req_str(obj, "hex")?)?;
            let claim = SyncDispatchClaim::decode(&bytes).map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "claim": claim}))
        }
        "sync_extra_f32_edge" => {
            let mode = req_str(obj, "mode")?;
            match mode {
                "f32_max_roundtrip" => {
                    let s = serde_json::to_string(&SyncExtra::Float(f32::MAX))
                        .map_err(|e| e.to_string())?;
                    let back: SyncExtra = serde_json::from_str(&s).map_err(|e| e.to_string())?;
                    Ok(json!({
                        "ok": true,
                        "serialized": s,
                        "roundtrip_eq": back == SyncExtra::Float(f32::MAX),
                    }))
                }
                "f32_nan_serialize" => {
                    let res = serde_json::to_string(&SyncExtra::Float(f32::NAN));
                    Ok(json!({"ok": res.is_ok(), "error": res.err().map(|e| e.to_string())}))
                }
                "decode_json" => {
                    let raw = req_str(obj, "json")?;
                    let extra: SyncExtra = serde_json::from_str(raw).map_err(|e| e.to_string())?;
                    Ok(json!({"ok": true, "extra": extra}))
                }
                _ => Err("unknown sync_extra_f32_edge mode".to_owned()),
            }
        }
        "sync_extra_double_roundtrip" => {
            let raw = req_str(obj, "json")?;
            let first: SyncExtra = serde_json::from_str(raw).map_err(|e| e.to_string())?;
            let serialized = serde_json::to_string(&first).map_err(|e| e.to_string())?;
            let second: SyncExtra = serde_json::from_str(&serialized).map_err(|e| e.to_string())?;
            let bits_eq = match (&first, &second) {
                (SyncExtra::Double(a), SyncExtra::Double(b)) => a.to_bits() == b.to_bits(),
                _ => first == second,
            };
            Ok(json!({
                "ok": true,
                "serialized": serialized,
                "roundtrip_eq": first == second && bits_eq,
            }))
        }
        "job_work_request_decode" => {
            let req = JobWorkRequest::decode_json(req_str(obj, "json")?.as_bytes())
                .map_err(|e| e.to_string())?;
            let encoded = req.encode_json().map_err(|e| e.to_string())?;
            let v: Value = serde_json::from_slice(&encoded).map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "request": v}))
        }
        "job_work_reply_roundtrip" => {
            let kind = req_str(obj, "kind")?;
            let drained = obj.get("drained").and_then(Value::as_bool).unwrap_or(false);
            let reply = if kind == "dequeue" {
                let item = match obj.get("item") {
                    Some(Value::Object(m)) => Some(JobWorkItemWire {
                        id: m.get("id").and_then(Value::as_i64).unwrap_or(0) as i32,
                        deliveries: m.get("deliveries").and_then(Value::as_i64).unwrap_or(0) as i32,
                        payload: from_hex(
                            m.get("payload_hex").and_then(Value::as_str).unwrap_or(""),
                        )?,
                    }),
                    _ => None,
                };
                JobWorkReply::Dequeue { item, drained }
            } else {
                let completed = obj
                    .get("completed")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                JobWorkReply::Complete { completed, drained }
            };
            let bytes = reply.encode_json().map_err(|e| e.to_string())?;
            if kind == "dequeue" {
                JobWorkReply::decode_dequeue_json(&bytes).map_err(|e| e.to_string())?;
            } else {
                JobWorkReply::decode_complete_json(&bytes).map_err(|e| e.to_string())?;
            }
            let v: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "reply": v}))
        }
        "job_definition_validate" => {
            let def = JobDefinition::decode_json(req_str(obj, "json")?.as_bytes())
                .map_err(|e| e.to_string())?;
            let canonical = def.to_canonical_json_bytes().map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "canonical_json": String::from_utf8_lossy(&canonical)}))
        }
        "job_launch_validate" => {
            let launch = JobLaunch::decode_json(req_str(obj, "json")?.as_bytes())
                .map_err(|e| e.to_string())?;
            let canonical = launch.encode_json().map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "canonical_json": String::from_utf8_lossy(&canonical)}))
        }
        "properties_text" => {
            let entries = obj
                .get("entries")
                .and_then(Value::as_array)
                .ok_or("missing entries")?;
            let mut vec_entries: Vec<(String, Option<String>)> = Vec::with_capacity(entries.len());
            for item in entries {
                let pair = item.as_array().ok_or("entry must be [k, v]")?;
                let k = pair
                    .first()
                    .and_then(Value::as_str)
                    .ok_or("bad key")?
                    .to_owned();
                let v = match pair.get(1) {
                    Some(Value::Null) | None => None,
                    Some(Value::String(s)) => Some(s.clone()),
                    Some(other) => Some(other.to_string()),
                };
                vec_entries.push((k, v));
            }
            let text =
                encode_properties_text(vec_entries.iter().map(|(k, v)| (k.as_str(), v.as_deref())));
            Ok(json!({"ok": true, "text": text}))
        }
        "spr_filename" => {
            let name = req_str(obj, "name")?;
            let filename = spr_filename(name).map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "filename": filename}))
        }
        "spr_encode" => {
            let map = parse_spr_entries(obj.get("entries"))?;
            let bytes = encode_spr(&map).map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "hex": to_hex(&bytes)}))
        }
        "spr_decode" => {
            let bytes = from_hex(req_str(obj, "hex")?)?;
            let map = decode_spr(&bytes).map_err(|e| e.to_string())?;
            let out = spr_entries_to_json(&map);
            Ok(json!({"ok": true, "entries": out}))
        }
        "shzmap_encode" => {
            let uuid_bytes = from_hex(req_str(obj, "uuid_hex")?)?;
            let uuid: [u8; 16] = uuid_bytes
                .try_into()
                .map_err(|_| "uuid must be 16 bytes".to_owned())?;
            let mappings_val = obj
                .get("mappings")
                .and_then(Value::as_array)
                .ok_or("missing mappings")?;
            let mut mappings = Vec::with_capacity(mappings_val.len());
            for item in mappings_val {
                let m = item.as_object().ok_or("mapping must be object")?;
                mappings.push(ShzMapping {
                    vm_start: req_u64(m, "vm_start")?,
                    size: req_u64(m, "size")?,
                    file_offset: req_u64(m, "file_offset")?,
                    st_dev: req_u64(m, "st_dev")?,
                    st_ino: req_u64(m, "st_ino")?,
                    path: from_hex(req_str(m, "path_hex")?)?,
                });
            }
            let cat = ShzMapCatalog { uuid, mappings };
            let bytes = cat.encode().map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "hex": to_hex(&bytes)}))
        }
        "shzmap_decode" => {
            let bytes = from_hex(req_str(obj, "hex")?)?;
            let cat = ShzMapCatalog::decode(&bytes).map_err(|e| e.to_string())?;
            let mappings: Vec<Value> = cat
                .mappings
                .iter()
                .map(|m| {
                    json!({
                        "vm_start": m.vm_start,
                        "size": m.size,
                        "file_offset": m.file_offset,
                        "st_dev": m.st_dev,
                        "st_ino": m.st_ino,
                        "path_hex": to_hex(&m.path),
                    })
                })
                .collect();
            Ok(json!({"ok": true, "uuid_hex": to_hex(&cat.uuid), "mappings": mappings}))
        }
        "shzf_encode" => {
            let h = obj
                .get("header")
                .and_then(Value::as_object)
                .ok_or("missing header")?;
            let hdr = ShzfHeader {
                version: req_u64(h, "version")? as u32,
                revision: req_u64(h, "revision")?,
                width: req_u64(h, "width")? as u32,
                height: req_u64(h, "height")? as u32,
                stride: req_u64(h, "stride")? as u32,
                flags: req_u64(h, "flags")? as u32,
                pid: req_u64(h, "pid")? as u32,
            };
            let bytes = hdr.encode().map_err(|e| e.to_string())?;
            Ok(json!({"ok": true, "hex": to_hex(&bytes)}))
        }
        "shzf_decode" => {
            let bytes = from_hex(req_str(obj, "hex")?)?;
            let hdr = ShzfHeader::decode(&bytes).map_err(|e| e.to_string())?;
            Ok(json!({
                "ok": true,
                "header": {
                    "version": hdr.version,
                    "revision": hdr.revision,
                    "width": hdr.width,
                    "height": hdr.height,
                    "stride": hdr.stride,
                    "flags": hdr.flags,
                    "pid": hdr.pid,
                }
            }))
        }
        _ => Err(format!("unknown parity op: {op}")),
    }
}

fn parse_pairs(val: Option<&Value>) -> Result<Vec<(String, String)>, String> {
    let arr = val.and_then(Value::as_array).ok_or("missing pairs array")?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let pair = item.as_array().ok_or("pair must be 2-array")?;
        if pair.len() != 2 {
            return Err("pair must have 2 elements".to_owned());
        }
        let k = pair[0]
            .as_str()
            .ok_or("pair key must be string")?
            .to_owned();
        let v = pair[1]
            .as_str()
            .ok_or("pair val must be string")?
            .to_owned();
        out.push((k, v));
    }
    Ok(out)
}

fn parse_spr_entries(val: Option<&Value>) -> Result<BTreeMap<String, SprValue>, String> {
    let obj = val
        .and_then(Value::as_object)
        .ok_or("missing spr entries")?;
    let mut map = BTreeMap::new();
    for (k, node) in obj {
        let m = node.as_object().ok_or("spr node must be object")?;
        let kind = req_str(m, "type")?;
        let v = m.get("value").ok_or("missing spr value")?;
        let parsed = match kind {
            "string" => SprValue::String(v.as_str().ok_or("bad spr string")?.to_owned()),
            "int" => SprValue::Int(
                v.as_i64()
                    .and_then(|n| i32::try_from(n).ok())
                    .ok_or("bad spr int")?,
            ),
            "long" => SprValue::Long(v.as_i64().ok_or("bad spr long")?),
            "float_bits" => SprValue::FloatBits(
                v.as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or("bad spr float_bits")?,
            ),
            "boolean" => SprValue::Boolean(v.as_bool().ok_or("bad spr bool")?),
            "string_set" => {
                let arr = v.as_array().ok_or("bad spr string_set")?;
                let items = arr
                    .iter()
                    .map(|e| {
                        if e.is_null() {
                            Ok(None)
                        } else {
                            e.as_str().map(|s| Some(s.to_owned())).ok_or("bad set item")
                        }
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                SprValue::StringSet(items)
            }
            _ => return Err(format!("unknown spr type {kind}")),
        };
        map.insert(k.clone(), parsed);
    }
    Ok(map)
}

fn spr_entries_to_json(map: &BTreeMap<String, SprValue>) -> Value {
    let mut out = Map::new();
    for (k, v) in map {
        let node = match v {
            SprValue::String(s) => json!({"type": "string", "value": s}),
            SprValue::Int(i) => json!({"type": "int", "value": i}),
            SprValue::Long(l) => json!({"type": "long", "value": l}),
            SprValue::FloatBits(bits) => json!({"type": "float_bits", "value": bits}),
            SprValue::Boolean(b) => json!({"type": "boolean", "value": b}),
            SprValue::StringSet(items) => json!({"type": "string_set", "value": items}),
        };
        out.insert(k.clone(), node);
    }
    Value::Object(out)
}

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(err) => {
                let _ = writeln!(out, "{}", json!({"ok": false, "error": err.to_string()}));
                break;
            }
        };
        if line.trim().is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<Value>(&line) {
            Ok(val) => match handle_request(&val) {
                Ok(ok_val) => ok_val,
                Err(err) => json!({"ok": false, "error": err}),
            },
            Err(err) => json!({"ok": false, "error": err.to_string()}),
        };
        let _ = writeln!(out, "{resp}");
        let _ = out.flush();
    }
}
