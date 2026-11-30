// SPDX-License-Identifier: GPL-3.0-only
//! Persistent NDJSON parity driver for `tests/parity/part2_apk_parity.py`.

use std::io::{self, BufRead, Write};
use std::path::Path;
use std::time::Instant;

use serde_json::{Value, json};
use shiraz_apk::{
    Dex, Manifest, ResourceTable, android_attributes_iter, application_metadata,
    application_metadata_properties, extract_icon, inspect_apk_path, inspect_elf, inspect_manifest,
    normalize_manifest_flags, registry_metadata_for_apk, resolve_label,
    resolve_manifest_flag_boolean, select_manifest_flag,
};

fn decode_hex(hex: &str) -> std::result::Result<Vec<u8>, String> {
    if !hex.len().is_multiple_of(2) {
        return Err("odd hex length".to_owned());
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    let bytes = hex.as_bytes();
    for pair in bytes.as_chunks::<2>().0 {
        let s = std::str::from_utf8(pair).map_err(|_| "invalid hex utf8".to_owned())?;
        let b = u8::from_str_radix(s, 16).map_err(|_| "invalid hex byte".to_owned())?;
        out.push(b);
    }
    Ok(out)
}

fn handle(req: Value) -> Value {
    let op = req.get("op").and_then(Value::as_str).unwrap_or("");
    match op {
        "android_attributes" => {
            let entries: Vec<(u32, &str)> = android_attributes_iter().collect();
            json!({"ok": true, "entries": entries})
        }
        "inspect_elf" => {
            let hex = req.get("hex").and_then(Value::as_str).unwrap_or("");
            match decode_hex(hex).and_then(|b| inspect_elf(&b).map_err(|e| e.to_string())) {
                Ok(report) => json!({"ok": true, "report": report}),
                Err(err) => json!({"ok": false, "error": err}),
            }
        }
        "inspect_dex" => {
            let hex = req.get("hex").and_then(Value::as_str).unwrap_or("");
            match decode_hex(hex).and_then(|b| Dex::parse(&b).map_err(|e| e.to_string())) {
                Ok(dex) => json!({
                    "ok": true,
                    "types": dex.types,
                    "methods": dex.methods,
                    "fields": dex.fields,
                    "defined": dex.defined,
                }),
                Err(err) => json!({"ok": false, "error": err}),
            }
        }
        "inspect_manifest" => {
            let hex = req.get("hex").and_then(Value::as_str).unwrap_or("");
            match decode_hex(hex).and_then(|b| inspect_manifest(&b).map_err(|e| e.to_string())) {
                Ok(manifest) => json!({"ok": true, "manifest": manifest}),
                Err(err) => json!({"ok": false, "error": err}),
            }
        }
        "inspect_apk" => {
            let path = req.get("path").and_then(Value::as_str).unwrap_or("");
            let require_dex = req
                .get("require_dex")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            match inspect_apk_path(Path::new(path), require_dex) {
                Ok(report) => json!({"ok": true, "report": report}),
                Err(err) => json!({"ok": false, "error": err.to_string()}),
            }
        }
        "resolve_label" => {
            let path = req.get("path").and_then(Value::as_str).unwrap_or("");
            let p = Path::new(path);
            let warmup = req.get("warmup").and_then(Value::as_bool).unwrap_or(false);
            if warmup {
                let _ = resolve_label(p);
            }
            let t0 = Instant::now();
            let res = resolve_label(p);
            let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            match res {
                Ok(label) => json!({"ok": true, "label": label, "elapsed_ms": elapsed_ms}),
                Err(err) => {
                    json!({"ok": false, "error": err.to_string(), "elapsed_ms": elapsed_ms})
                }
            }
        }
        "extract_icon" => {
            let path = req.get("path").and_then(Value::as_str).unwrap_or("");
            let out_dir = req.get("output_dir").and_then(Value::as_str).unwrap_or("");
            match extract_icon(Path::new(path), Path::new(out_dir)) {
                Ok(record) => {
                    let icon_json = std::fs::read_to_string(Path::new(out_dir).join("icon.json"))
                        .unwrap_or_default();
                    json!({"ok": true, "record": record, "icon_json": icon_json})
                }
                Err(err) => json!({"ok": false, "error": err.to_string()}),
            }
        }
        "normalize_manifest_flags" => {
            let path = req.get("path").and_then(Value::as_str).unwrap_or("");
            let manifest_val = req.get("manifest").cloned().unwrap_or(Value::Null);
            match serde_json::from_value::<Manifest>(manifest_val) {
                Ok(manifest) => match normalize_manifest_flags(Path::new(path), &manifest) {
                    Ok(norm) => json!({"ok": true, "manifest": norm}),
                    Err(err) => json!({"ok": false, "error": err.to_string()}),
                },
                Err(err) => json!({"ok": false, "error": format!("bad manifest json: {err}")}),
            }
        }
        "select_flag" => {
            let hex = req.get("arsc_hex").and_then(Value::as_str).unwrap_or("");
            let ident = req.get("ident").and_then(Value::as_u64).unwrap_or(0) as u32;
            let sdk = req.get("sdk").and_then(Value::as_u64).unwrap_or(27) as u16;
            let ui_type = req.get("ui_type").and_then(Value::as_u64).unwrap_or(1) as u8;
            match decode_hex(hex)
                .and_then(|b| ResourceTable::parse(b).map_err(|e| e.to_string()))
                .and_then(|t| {
                    select_manifest_flag(&t, ident, sdk, ui_type).map_err(|e| e.to_string())
                }) {
                Ok((kind, value)) => json!({"ok": true, "kind": kind, "value": value}),
                Err(err) => json!({"ok": false, "error": err}),
            }
        }
        "resolve_flag_boolean" => {
            let hex = req.get("arsc_hex").and_then(Value::as_str).unwrap_or("");
            let ident = req.get("ident").and_then(Value::as_u64).unwrap_or(0) as u32;
            match decode_hex(hex)
                .and_then(|b| ResourceTable::parse(b).map_err(|e| e.to_string()))
                .and_then(|t| resolve_manifest_flag_boolean(&t, ident).map_err(|e| e.to_string()))
            {
                Ok(val) => json!({"ok": true, "value": val}),
                Err(err) => json!({"ok": false, "error": err}),
            }
        }
        "application_metadata" => {
            let source_dir = req.get("source_dir").and_then(Value::as_str).unwrap_or("");
            let data_dir = req.get("data_dir").and_then(Value::as_str).unwrap_or("");
            let normalize_from = req.get("apk_path").and_then(Value::as_str);
            let manifest_val = req.get("manifest").cloned().unwrap_or(Value::Null);
            match serde_json::from_value::<Manifest>(manifest_val) {
                Ok(manifest) => {
                    let effective = if let Some(apk) = normalize_from {
                        normalize_manifest_flags(Path::new(apk), &manifest)
                    } else {
                        Ok(manifest)
                    };
                    match effective.and_then(|m| application_metadata(&m, source_dir, data_dir)) {
                        Ok(values) => {
                            let props = application_metadata_properties(&values);
                            json!({"ok": true, "values": values, "properties": props})
                        }
                        Err(err) => json!({"ok": false, "error": err.to_string()}),
                    }
                }
                Err(err) => json!({"ok": false, "error": format!("bad manifest json: {err}")}),
            }
        }
        "registry_metadata" => {
            let path = req.get("path").and_then(Value::as_str).unwrap_or("");
            let data_dir = req.get("data_dir").and_then(Value::as_str).unwrap_or("");
            let installer = req.get("installer").and_then(Value::as_str);
            let require_dex = req
                .get("require_dex")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            match inspect_apk_path(Path::new(path), require_dex).and_then(|report| {
                registry_metadata_for_apk(Path::new(path), Path::new(data_dir), &report, installer)
            }) {
                Ok(values) => {
                    let props = application_metadata_properties(&values);
                    json!({"ok": true, "values": values, "properties": props})
                }
                Err(err) => json!({"ok": false, "error": err.to_string()}),
            }
        }
        other => json!({"ok": false, "error": format!("unknown op: {other}")}),
    }
}

fn main() {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<Value>(trimmed) {
            Ok(req) => handle(req),
            Err(err) => json!({"ok": false, "error": format!("invalid json: {err}")}),
        };
        if serde_json::to_writer(&mut out, &resp).is_err()
            || out.write_all(b"\n").is_err()
            || out.flush().is_err()
        {
            break;
        }
    }
}
