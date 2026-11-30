// SPDX-License-Identifier: GPL-3.0-only
//! Launcher icon extraction (`src/shiraz/app_icon.py`, `wasm32`-safe core).

use std::collections::BTreeMap;
use std::io::{Read, Seek};

use serde::{Deserialize, Serialize};

use crate::arsc::{
    DENSITY_ANY, DENSITY_NONE, MAX_DEPTH, MAX_MANIFEST, MAX_TABLE, ResourceTable, TYPE_REFERENCE,
    TYPE_STRING,
};
use crate::axml::{XmlNode, parse_xml};
use crate::error::{ApkError, Result};
use crate::manifest::inspect_manifest;
use crate::zip_bounds::{BoundedZip, is_safe_entry_name};

pub const MAX_XML: usize = 1024 * 1024;
pub const MAX_IMAGE: usize = 8 * 1024 * 1024;
pub const MAX_VISITS: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IconRecord {
    pub schema: u32,
    pub kind: String,
    pub resource: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background_color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub foreground: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub foreground_color: Option<String>,
}

impl IconRecord {
    /// Serialize `icon.json` with sorted keys, 2-space indent, and trailing `\n` matching Python.
    pub fn to_canonical_json(&self) -> Result<String> {
        let mut map: BTreeMap<&'static str, serde_json::Value> = BTreeMap::new();
        map.insert("schema", serde_json::Value::from(self.schema));
        map.insert("kind", serde_json::Value::from(self.kind.as_str()));
        map.insert("resource", serde_json::Value::from(self.resource.as_str()));
        if let Some(ref v) = self.image {
            map.insert("image", serde_json::Value::from(v.as_str()));
        }
        if let Some(ref v) = self.background {
            map.insert("background", serde_json::Value::from(v.as_str()));
        }
        if let Some(ref v) = self.background_color {
            map.insert("background_color", serde_json::Value::from(v.as_str()));
        }
        if let Some(ref v) = self.foreground {
            map.insert("foreground", serde_json::Value::from(v.as_str()));
        }
        if let Some(ref v) = self.foreground_color {
            map.insert("foreground_color", serde_json::Value::from(v.as_str()));
        }
        let mut s = serde_json::to_string_pretty(&map)
            .map_err(|e| ApkError::Format(format!("failed to serialize icon.json: {e}")))?;
        s.push('\n');
        Ok(s)
    }
}

pub fn image_suffix(name: &str) -> Option<&'static str> {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".9.png") {
        return None;
    }
    if lower.ends_with(".png") {
        Some(".png")
    } else if lower.ends_with(".webp") {
        Some(".webp")
    } else if lower.ends_with(".jpg") {
        Some(".jpg")
    } else if lower.ends_with(".jpeg") {
        Some(".jpeg")
    } else {
        None
    }
}

fn magic_matches(suffix: &str, data: &[u8]) -> bool {
    match suffix {
        ".png" => data.starts_with(b"\x89PNG\r\n\x1a\n"),
        ".webp" => data.starts_with(b"RIFF"),
        ".jpg" | ".jpeg" => data.starts_with(b"\xff\xd8\xff"),
        _ => false,
    }
}

fn density_rank(density: u16) -> u16 {
    if density == 0 || density == DENSITY_NONE {
        160
    } else {
        density
    }
}

#[derive(Clone)]
enum CandidateKind {
    File(String),
    Color(u32),
}

#[derive(Clone)]
struct Candidate {
    density: u16,
    kind: CandidateKind,
}

#[derive(Clone)]
enum LayerValue {
    File(String),
    Color(u32),
}

enum ResolvedIcon {
    Bitmap {
        image: String,
    },
    Adaptive {
        background: Option<LayerValue>,
        foreground: Option<LayerValue>,
    },
}

struct IconResolver<'a, R: Read + Seek> {
    zip: &'a mut BoundedZip<R>,
    table: ResourceTable,
    visits: usize,
}

impl<'a, R: Read + Seek> IconResolver<'a, R> {
    fn read_resource(&mut self, name: &str, limit: usize) -> Result<Vec<u8>> {
        if !name.starts_with("res/") || !is_safe_entry_name(name) {
            return Err(ApkError::Format(format!("unsafe resource path {name:?}")));
        }
        if !self.zip.contains(name) {
            return Err(ApkError::Format(format!("APK is missing {name}")));
        }
        self.zip.read_entry(name, Some(limit as u64))
    }

    fn candidates(&mut self, res_id: u32, depth: usize) -> Result<Vec<Candidate>> {
        if depth > MAX_DEPTH {
            return Err(ApkError::Format(
                "resource reference chain too deep".to_owned(),
            ));
        }
        let mut found = Vec::new();
        for val in self.table.values(res_id)? {
            self.visits += 1;
            if self.visits > MAX_VISITS {
                return Err(ApkError::Format(
                    "launcher icon references exceed lookup budget".to_owned(),
                ));
            }
            if val.data_type == TYPE_REFERENCE && val.data != 0 {
                found.extend(self.candidates(val.data, depth + 1)?);
            } else if val.data_type == TYPE_STRING {
                found.push(Candidate {
                    density: val.density,
                    kind: CandidateKind::File(self.table.string(val.data)?),
                });
            } else if (0x1C..=0x1F).contains(&val.data_type) {
                found.push(Candidate {
                    density: val.density,
                    kind: CandidateKind::Color(val.data),
                });
            }
        }
        Ok(found)
    }

    fn raster(&mut self, res_id: u32) -> Result<Option<String>> {
        let mut best: Option<(u16, String)> = None;
        for cand in self.candidates(res_id, 0)? {
            if cand.density == DENSITY_ANY {
                continue;
            }
            if let CandidateKind::File(path) = cand.kind
                && image_suffix(&path).is_some()
            {
                let key = (density_rank(cand.density), path);
                if best.as_ref().is_none_or(|b| key > *b) {
                    best = Some(key);
                }
            }
        }
        Ok(best.map(|(_, path)| path))
    }

    fn parse_drawable_xml(&mut self, name: &str) -> Result<XmlNode> {
        let bytes = self.read_resource(name, MAX_XML)?;
        parse_xml(&bytes).map_err(|e| ApkError::Format(format!("{name}: {e}")))
    }

    fn layer(&mut self, element: &XmlNode, depth: usize) -> Result<Option<LayerValue>> {
        if depth > MAX_DEPTH {
            return Err(ApkError::Format("drawable nesting too deep".to_owned()));
        }
        for attr_name in ["drawable", "src"] {
            if let Some(typed) = element
                .android_attr(attr_name)
                .and_then(|a| a.typed.as_ref())
            {
                if (0x1C..=0x1F).contains(&typed.data_type) {
                    return Ok(Some(LayerValue::Color(typed.data)));
                }
                if typed.data_type == TYPE_REFERENCE && typed.data != 0 {
                    return self.drawable(typed.data, depth + 1);
                }
            }
        }
        for child in &element.children {
            if matches!(
                child.tag.as_str(),
                "bitmap" | "inset" | "layer-list" | "item"
            ) && let Some(found) = self.layer(child, depth + 1)?
            {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    fn drawable(&mut self, res_id: u32, depth: usize) -> Result<Option<LayerValue>> {
        if let Some(raster) = self.raster(res_id)? {
            return Ok(Some(LayerValue::File(raster)));
        }
        let cands = self.candidates(res_id, 0)?;
        for cand in &cands {
            if let CandidateKind::Color(color) = cand.kind {
                return Ok(Some(LayerValue::Color(color)));
            }
        }
        for cand in cands {
            if let CandidateKind::File(path) = cand.kind
                && path.ends_with(".xml")
            {
                let root = self.parse_drawable_xml(&path)?;
                if matches!(root.tag.as_str(), "bitmap" | "inset" | "layer-list") {
                    return self.layer(&root, depth);
                }
                return Err(ApkError::Format(format!(
                    "unsupported icon drawable <{}> (vector icons are not rendered yet)",
                    root.tag
                )));
            }
        }
        Ok(None)
    }

    fn resolve(&mut self, res_id: u32) -> Result<ResolvedIcon> {
        if let Some(image) = self.raster(res_id)? {
            return Ok(ResolvedIcon::Bitmap { image });
        }
        for cand in self.candidates(res_id, 0)? {
            if let CandidateKind::File(path) = cand.kind {
                if !path.ends_with(".xml") {
                    continue;
                }
                let root = self.parse_drawable_xml(&path)?;
                if root.tag != "adaptive-icon" {
                    return Err(ApkError::Format(format!(
                        "unsupported launcher icon <{}>",
                        root.tag
                    )));
                }
                let mut background = None;
                let mut foreground = None;
                for child in &root.children {
                    if child.tag == "background" {
                        background = self.layer(child, 0)?;
                    } else if child.tag == "foreground" {
                        foreground = self.layer(child, 0)?;
                    }
                }
                if background.is_none() && foreground.is_none() {
                    return Err(ApkError::Format(
                        "adaptive icon has no supported layers".to_owned(),
                    ));
                }
                return Ok(ResolvedIcon::Adaptive {
                    background,
                    foreground,
                });
            }
        }
        Err(ApkError::Format(
            "launcher icon has no supported image".to_owned(),
        ))
    }
}

/// Extracted icon record paired with `(filename, raw_image_bytes)` payloads.
pub type ExtractedIcon = (IconRecord, Vec<(String, Vec<u8>)>);

/// Extract launcher icon metadata and payloads from any `Read + Seek` APK stream (`wasm32`-safe).
pub fn extract_icon_from_reader<R: Read + Seek>(reader: &mut R) -> Result<ExtractedIcon> {
    let mut zip = BoundedZip::open(reader, false)?;
    if !zip.contains("AndroidManifest.xml") {
        return Err(ApkError::Format(
            "APK is missing AndroidManifest.xml".to_owned(),
        ));
    }
    if !zip.contains("resources.arsc") {
        return Err(ApkError::Format("APK is missing resources.arsc".to_owned()));
    }
    let manifest_bytes = zip.read_entry("AndroidManifest.xml", Some(MAX_MANIFEST as u64))?;
    let manifest = inspect_manifest(&manifest_bytes).map_err(|e| match e {
        ApkError::Manifest(msg) => ApkError::Format(format!("manifest: {msg}")),
        other => other,
    })?;
    let res_id = manifest.application_icon;
    if res_id == 0 {
        return Err(ApkError::Format(
            "APK declares no application icon".to_owned(),
        ));
    }
    let table_bytes = zip.read_entry("resources.arsc", Some(MAX_TABLE as u64))?;
    let table = ResourceTable::parse(table_bytes)?;

    let mut resolver = IconResolver {
        zip: &mut zip,
        table,
        visits: 0,
    };
    let resolved = resolver.resolve(res_id)?;

    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut store = |target_stem: &str, source: &str| -> Result<String> {
        let suffix = image_suffix(source);
        let data = resolver.read_resource(source, MAX_IMAGE)?;
        let Some(sfx) = suffix else {
            return Err(ApkError::Format(format!(
                "{source} is not a supported image"
            )));
        };
        if !magic_matches(sfx, &data) {
            return Err(ApkError::Format(format!(
                "{source} is not a supported image"
            )));
        }
        let ext = if sfx == ".jpeg" { ".jpg" } else { sfx };
        let filename = format!("{target_stem}{ext}");
        files.push((filename.clone(), data));
        Ok(filename)
    };

    let resource_str = format!("0x{res_id:08x}");
    let record = match resolved {
        ResolvedIcon::Bitmap { image } => {
            let stored_name = store("icon", &image)?;
            IconRecord {
                schema: 1,
                kind: "bitmap".to_owned(),
                resource: resource_str,
                image: Some(stored_name),
                background: None,
                background_color: None,
                foreground: None,
                foreground_color: None,
            }
        }
        ResolvedIcon::Adaptive {
            background,
            foreground,
        } => {
            let mut rec = IconRecord {
                schema: 1,
                kind: "adaptive".to_owned(),
                resource: resource_str,
                image: None,
                background: None,
                background_color: None,
                foreground: None,
                foreground_color: None,
            };
            match background {
                Some(LayerValue::File(p)) => rec.background = Some(store("background", &p)?),
                Some(LayerValue::Color(c)) => rec.background_color = Some(format!("#{c:08x}")),
                None => {}
            }
            match foreground {
                Some(LayerValue::File(p)) => rec.foreground = Some(store("foreground", &p)?),
                Some(LayerValue::Color(c)) => rec.foreground_color = Some(format!("#{c:08x}")),
                None => {}
            }
            rec
        }
    };

    Ok((record, files))
}

/// Extract launcher icon files and `icon.json` into `output_dir` on the host filesystem.
#[cfg(not(target_arch = "wasm32"))]
pub fn extract_icon(
    apk_path: &std::path::Path,
    output_dir: &std::path::Path,
) -> Result<IconRecord> {
    match std::fs::symlink_metadata(output_dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
                return Err(ApkError::Format(
                    "icon output must be a real directory".to_owned(),
                ));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }

    let mut file = std::fs::File::open(apk_path)?;
    let (record, payloads) = extract_icon_from_reader(&mut file)?;

    std::fs::create_dir_all(output_dir)?;
    for (filename, data) in payloads {
        let target = output_dir.join(&filename);
        if let Ok(meta) = std::fs::symlink_metadata(&target)
            && meta.file_type().is_symlink()
        {
            return Err(ApkError::Format(
                "icon output file must not be a symlink".to_owned(),
            ));
        }
        std::fs::write(&target, data)?;
    }

    let json_path = output_dir.join("icon.json");
    if let Ok(meta) = std::fs::symlink_metadata(&json_path)
        && meta.file_type().is_symlink()
    {
        return Err(ApkError::Format(
            "icon output file must not be a symlink".to_owned(),
        ));
    }
    std::fs::write(&json_path, record.to_canonical_json()?)?;

    Ok(record)
}
