// SPDX-License-Identifier: GPL-3.0-only
//! Flatpak `.flatpak` single-file bundle assembler over `shiraz-ostree` and `SHIRAZFP` bases.

use std::io::Cursor;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;

use serde::{Deserialize, Serialize};
use shiraz_apk::{application_metadata_from_reader, inspect_apk_bytes};
use shiraz_ostree::flatpak_header::{FlatpakDirRef, decode_shirazfp, has_flatpak_magic};
use shiraz_ostree::static_delta::{
    DeltaPart, DeltaPartBuilder, S_IFREG, build_superblock, ostree_commit_value,
    ostree_dirtree_bytes,
};
use shiraz_ostree::{
    DEFAULT_RUNTIME_REPO, OSTREE_OBJECT_DIR_TREE, base64_decode, flatpak_app_id,
    flatpak_desktop_entry, flatpak_metadata_ini, flatpak_metainfo_xml, hex_decode_32,
};
use shiraz_types::is_valid_java_name;

use crate::appimage::{extract_apk_native_libs, needs_digitalis, target_abi_and_machine};
use crate::{
    PkgError, Result, default_app_title, hex_lower, is_valid_semver, property_escape, sha256_bytes,
};

const FALLBACK_ICON_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="256" height="256" viewBox="0 0 256 256"><rect width="256" height="256" rx="48" fill="#3b5b8c"/><path d="M64 176l64-96 64 96z" fill="#fff"/></svg>"##;

/// Options controlling `.flatpak` bundle assembly from a `SHIRAZFP` base and APK.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlatpakBuildOptions {
    pub allow_network: bool,
    pub allow_digitalis: bool,
    pub app_id: Option<String>,
    pub title: Option<String>,
    pub version: String,
    pub timestamp: u64,
    pub runtime_repo: Option<String>,
}

impl Default for FlatpakBuildOptions {
    fn default() -> Self {
        Self {
            allow_network: true,
            allow_digitalis: false,
            app_id: None,
            title: None,
            version: "0.1.0".to_owned(),
            timestamp: 0,
            runtime_repo: None,
        }
    }
}

/// Completed `.flatpak` bundle bytes and derived metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlatpakBuildResult {
    pub bytes: Vec<u8>,
    pub sha256_hex: String,
    pub app_id: String,
    pub package: String,
    pub architecture: String,
    pub filename: String,
    pub metadata_ini: String,
    pub digitalis: bool,
    pub native: bool,
}

fn parse_dir_ref(name: &str, r: &FlatpakDirRef) -> Result<(String, [u8; 32], [u8; 32])> {
    Ok((
        name.to_owned(),
        hex_decode_32(&r.tree)?,
        hex_decode_32(&r.meta)?,
    ))
}

fn parse_dir_tuple(entry: &[String]) -> Result<(String, [u8; 32], [u8; 32])> {
    if entry.len() != 3 {
        return Err(PkgError::InvalidArchive(
            "expected [name, tree_sha256, meta_sha256] in SHIRAZFP dir list".to_owned(),
        ));
    }
    Ok((
        entry[0].clone(),
        hex_decode_32(&entry[1])?,
        hex_decode_32(&entry[2])?,
    ))
}

fn parse_file_tuple(entry: &[String]) -> Result<(String, [u8; 32])> {
    if entry.len() != 2 {
        return Err(PkgError::InvalidArchive(
            "expected [name, sha256] in SHIRAZFP file list".to_owned(),
        ));
    }
    Ok((entry[0].clone(), hex_decode_32(&entry[1])?))
}

fn safe_filename_slug(title: &str) -> String {
    let mut slug = String::with_capacity(title.len());
    let mut prev_dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            slug.push(ch);
            prev_dash = false;
        } else if !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    let trimmed = slug.trim_matches(['-', '.']);
    if trimmed.is_empty() {
        "App".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// Validate a reverse-DNS Flatpak App ID (at least 3 dot-separated segments, max 255 chars).
pub fn is_valid_flatpak_app_id(app_id: &str) -> bool {
    if app_id.is_empty() || app_id.len() > 255 {
        return false;
    }
    let parts: Vec<&str> = app_id.split('.').collect();
    if parts.len() < 3 {
        return false;
    }
    for (idx, part) in parts.iter().enumerate() {
        let bytes = part.as_bytes();
        let Some(&first) = bytes.first() else {
            return false;
        };
        if !(first.is_ascii_alphabetic() || first == b'_') {
            return false;
        }
        let valid_rest = if idx == 0 {
            bytes[1..]
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'_')
        } else {
            bytes[1..]
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
        };
        if !valid_rest {
            return false;
        }
    }
    true
}

/// Assemble a single-file `.flatpak` bundle from a `SHIRAZFP` base archive and an APK (`wasm32`-safe).
///
/// Honors `options.allow_network`: when `false`, `[Context]` in `/metadata` emits `shared=ipc;`
/// without `network;`.
pub fn assemble_flatpak_from_base(
    base_bytes: &[u8],
    apk_bytes: &[u8],
    options: &FlatpakBuildOptions,
) -> Result<FlatpakBuildResult> {
    if !is_valid_semver(&options.version) {
        return Err(PkgError::InvalidInput(format!(
            "invalid semver version: {}",
            options.version
        )));
    }
    let base = decode_shirazfp(base_bytes)?;
    let architecture = base.index.architecture.clone();
    let (abi, machine) = target_abi_and_machine(&architecture)?;
    let dirmeta_0755 = hex_decode_32(&base.index.dirmeta_0755_sha256)?;

    let report = inspect_apk_bytes(apk_bytes, false, None)?;
    let manifest = &report.manifest;
    let package = manifest.package.clone();
    let application = manifest
        .application_class
        .clone()
        .unwrap_or_else(|| "android.app.Application".to_owned());
    let activity = manifest
        .launcher_activities
        .first()
        .and_then(|l| l.target.clone())
        .ok_or_else(|| PkgError::InvalidInput("APK has no enabled launcher".to_owned()))?;
    if !is_valid_java_name(&package)
        || !is_valid_java_name(&application)
        || !is_valid_java_name(&activity)
    {
        return Err(PkgError::InvalidInput(
            "invalid APK component names".to_owned(),
        ));
    }

    let need_dig = needs_digitalis(&report.native_abis, &architecture);
    let allow_dig = options.allow_digitalis || base.index.digitalis;
    let (selected_abi, selected_machine, use_digitalis) = if need_dig {
        if !allow_dig {
            return Err(PkgError::UnsupportedArchitecture(
                "APK has only arm64-v8a native libraries on x86_64; enable Digitalis".to_owned(),
            ));
        }
        ("arm64-v8a", 183u16, true)
    } else {
        (abi, machine, false)
    };

    let native_libs = if !report.native_abis.is_empty() {
        let libs = extract_apk_native_libs(apk_bytes, selected_abi, selected_machine)?;
        if libs.is_empty() {
            return Err(PkgError::UnsupportedArchitecture(format!(
                "APK has no {selected_abi} native library candidate"
            )));
        }
        libs
    } else {
        Vec::new()
    };

    let mut cursor = Cursor::new(apk_bytes);
    let mut props = application_metadata_from_reader(&mut cursor, manifest, "", "")?;
    props.remove("sourceDir");
    props.remove("dataDir");
    let application_properties = shiraz_apk::application_metadata_properties(&props);

    let app_id = options
        .app_id
        .clone()
        .unwrap_or_else(|| flatpak_app_id(&package));
    if !is_valid_flatpak_app_id(&app_id) {
        return Err(PkgError::InvalidInput(format!(
            "invalid Flatpak App ID: {app_id}"
        )));
    }
    let title = options
        .title
        .clone()
        .or_else(|| manifest.application_label.clone())
        .unwrap_or_else(|| default_app_title(&package));

    let launch_props = format!(
        "activity={}\naot=false\napplication={}\ndigitalis={}\nnative={}\nnative_abi={}\npackage={}\nsha256={}\nversion={}\n",
        property_escape(&activity),
        property_escape(&application),
        use_digitalis,
        !native_libs.is_empty(),
        if native_libs.is_empty() {
            ""
        } else {
            selected_abi
        },
        property_escape(&package),
        report.apk_sha256,
        property_escape(&options.version),
    );
    let metadata_ini = flatpak_metadata_ini(
        &app_id,
        &architecture,
        &base.index.runtime_branch,
        options.allow_network,
    );
    let desktop = flatpak_desktop_entry(&app_id, &title);
    let metainfo = flatpak_metainfo_xml(&app_id, &title, &package, &options.version);

    let part0 = DeltaPart {
        part_bytes: base.part0_bytes.clone(),
        sha256: hex_decode_32(&base.index.part0.sha256)?,
        compressed_size: base.index.part0.compressed_size,
        uncompressed_size: base.index.part0.uncompressed_size,
        objects: base64_decode(&base.index.part0.objects_b64)?,
    };

    let mut part1 = DeltaPartBuilder::new();
    let mut added_installed = 0u64;
    fn add_regular_file(
        part: &mut DeltaPartBuilder,
        added_installed: &mut u64,
        content: &[u8],
    ) -> Result<[u8; 32]> {
        *added_installed = added_installed.saturating_add(content.len() as u64);
        Ok(part.add_file(S_IFREG | 0o644, content, 0, 0)?)
    }

    let apk_obj = add_regular_file(&mut part1, &mut added_installed, apk_bytes)?;
    let launch_obj = add_regular_file(&mut part1, &mut added_installed, launch_props.as_bytes())?;
    let app_props_obj = add_regular_file(
        &mut part1,
        &mut added_installed,
        application_properties.as_bytes(),
    )?;

    let mut shiraz_files: Vec<(String, [u8; 32])> = Vec::new();
    for entry in &base.index.files_root.usr_share_shiraz_static_files {
        shiraz_files.push(parse_file_tuple(entry)?);
    }
    shiraz_files.push(("original.apk".to_owned(), apk_obj));
    shiraz_files.push(("launch.properties".to_owned(), launch_obj));
    shiraz_files.push(("application.properties".to_owned(), app_props_obj));

    let mut shiraz_dirs: Vec<(String, [u8; 32], [u8; 32])> = Vec::new();
    for entry in &base.index.files_root.usr_share_shiraz_static_dirs {
        shiraz_dirs.push(parse_dir_tuple(entry)?);
    }
    let shiraz_file_refs: Vec<(&str, [u8; 32])> =
        shiraz_files.iter().map(|(n, c)| (n.as_str(), *c)).collect();
    let shiraz_dir_refs: Vec<(&str, [u8; 32], [u8; 32])> = shiraz_dirs
        .iter()
        .map(|(n, t, m)| (n.as_str(), *t, *m))
        .collect();
    let shiraz_tree = part1.add_meta(
        OSTREE_OBJECT_DIR_TREE,
        &ostree_dirtree_bytes(&shiraz_file_refs, &shiraz_dir_refs)?,
    );

    let mut usr_share_dirs: Vec<(String, [u8; 32], [u8; 32])> = Vec::new();
    for entry in &base.index.files_root.usr_share_other_dirs {
        usr_share_dirs.push(parse_dir_tuple(entry)?);
    }
    usr_share_dirs.push(("shiraz".to_owned(), shiraz_tree, dirmeta_0755));
    let usr_share_refs: Vec<(&str, [u8; 32], [u8; 32])> = usr_share_dirs
        .iter()
        .map(|(n, t, m)| (n.as_str(), *t, *m))
        .collect();
    let usr_share_tree = part1.add_meta(
        OSTREE_OBJECT_DIR_TREE,
        &ostree_dirtree_bytes(&[], &usr_share_refs)?,
    );

    let bin_dir = parse_dir_ref("bin", &base.index.files_root.bin)?;
    let usr_bin_dir = parse_dir_ref("bin", &base.index.files_root.usr_bin)?;
    let usr_lib_dir = parse_dir_ref("lib", &base.index.files_root.usr_lib)?;
    let usr_art_dir = parse_dir_ref("art", &base.index.files_root.usr_art)?;

    let mut usr_dirs: Vec<(String, [u8; 32], [u8; 32])> = vec![
        usr_art_dir,
        usr_bin_dir,
        usr_lib_dir,
        ("share".to_owned(), usr_share_tree, dirmeta_0755),
    ];

    if !native_libs.is_empty() {
        let mut native_entries: Vec<(String, [u8; 32])> = Vec::with_capacity(native_libs.len());
        for (name, data) in &native_libs {
            let digest = add_regular_file(&mut part1, &mut added_installed, data)?;
            native_entries.push((name.clone(), digest));
        }
        let native_refs: Vec<(&str, [u8; 32])> = native_entries
            .iter()
            .map(|(n, c)| (n.as_str(), *c))
            .collect();
        let android_lib_tree = part1.add_meta(
            OSTREE_OBJECT_DIR_TREE,
            &ostree_dirtree_bytes(&native_refs, &[])?,
        );
        let dir_name = if use_digitalis {
            "android-lib-arm64"
        } else {
            "android-lib"
        };
        usr_dirs.push((dir_name.to_owned(), android_lib_tree, dirmeta_0755));
    }

    let usr_dir_refs: Vec<(&str, [u8; 32], [u8; 32])> = usr_dirs
        .iter()
        .map(|(n, t, m)| (n.as_str(), *t, *m))
        .collect();
    let usr_tree = part1.add_meta(
        OSTREE_OBJECT_DIR_TREE,
        &ostree_dirtree_bytes(&[], &usr_dir_refs)?,
    );

    let desktop_name = format!("{app_id}.desktop");
    let metainfo_name = format!("{app_id}.metainfo.xml");
    let icon_name = format!("{app_id}.svg");
    let desktop_obj = add_regular_file(&mut part1, &mut added_installed, desktop.as_bytes())?;
    let metainfo_obj = add_regular_file(&mut part1, &mut added_installed, metainfo.as_bytes())?;
    let icon_obj = add_regular_file(
        &mut part1,
        &mut added_installed,
        FALLBACK_ICON_SVG.as_bytes(),
    )?;

    let apps_tree = part1.add_meta(
        OSTREE_OBJECT_DIR_TREE,
        &ostree_dirtree_bytes(&[(desktop_name.as_str(), desktop_obj)], &[])?,
    );
    let metainfo_tree = part1.add_meta(
        OSTREE_OBJECT_DIR_TREE,
        &ostree_dirtree_bytes(&[(metainfo_name.as_str(), metainfo_obj)], &[])?,
    );
    let icon_apps_tree = part1.add_meta(
        OSTREE_OBJECT_DIR_TREE,
        &ostree_dirtree_bytes(&[(icon_name.as_str(), icon_obj)], &[])?,
    );
    let icon_size_tree = part1.add_meta(
        OSTREE_OBJECT_DIR_TREE,
        &ostree_dirtree_bytes(&[], &[("apps", icon_apps_tree, dirmeta_0755)])?,
    );
    let hicolor_tree = part1.add_meta(
        OSTREE_OBJECT_DIR_TREE,
        &ostree_dirtree_bytes(&[], &[("scalable", icon_size_tree, dirmeta_0755)])?,
    );
    let icons_tree = part1.add_meta(
        OSTREE_OBJECT_DIR_TREE,
        &ostree_dirtree_bytes(&[], &[("hicolor", hicolor_tree, dirmeta_0755)])?,
    );
    let exported_share_tree = part1.add_meta(
        OSTREE_OBJECT_DIR_TREE,
        &ostree_dirtree_bytes(
            &[],
            &[
                ("applications", apps_tree, dirmeta_0755),
                ("icons", icons_tree, dirmeta_0755),
                ("metainfo", metainfo_tree, dirmeta_0755),
            ],
        )?,
    );
    let export_tree = part1.add_meta(
        OSTREE_OBJECT_DIR_TREE,
        &ostree_dirtree_bytes(&[], &[("share", exported_share_tree, dirmeta_0755)])?,
    );
    let files_tree = part1.add_meta(
        OSTREE_OBJECT_DIR_TREE,
        &ostree_dirtree_bytes(
            &[],
            &[
                (bin_dir.0.as_str(), bin_dir.1, bin_dir.2),
                ("share", exported_share_tree, dirmeta_0755),
                ("usr", usr_tree, dirmeta_0755),
            ],
        )?,
    );
    let metadata_obj = add_regular_file(&mut part1, &mut added_installed, metadata_ini.as_bytes())?;
    let root_tree = part1.add_meta(
        OSTREE_OBJECT_DIR_TREE,
        &ostree_dirtree_bytes(
            &[("metadata", metadata_obj)],
            &[
                ("export", export_tree, dirmeta_0755),
                ("files", files_tree, dirmeta_0755),
            ],
        )?,
    );

    let part1_built = part1.finish(false)?;
    let ref_name = format!("app/{app_id}/{architecture}/stable");
    let total_installed = base.index.installed_size.saturating_add(added_installed);
    let total_download = part0
        .compressed_size
        .saturating_add(part1_built.compressed_size);
    let commit_val = ostree_commit_value(
        &root_tree,
        &dirmeta_0755,
        &ref_name,
        &metadata_ini,
        total_installed,
        total_download,
        &format!("Export {app_id}"),
        options.timestamp,
    )?;

    let runtime_repo = options
        .runtime_repo
        .as_deref()
        .filter(|s| !s.is_empty())
        .or_else(|| {
            (!base.index.runtime_repo.is_empty()).then_some(base.index.runtime_repo.as_str())
        })
        .unwrap_or(DEFAULT_RUNTIME_REPO);

    let bytes = build_superblock(
        &ref_name,
        &metadata_ini,
        &commit_val,
        &[part0, part1_built],
        options.timestamp,
        runtime_repo,
    )?;
    if !has_flatpak_magic(&bytes) {
        return Err(PkgError::InvalidArchive(
            "generated Flatpak bundle missing magic header".to_owned(),
        ));
    }

    let sha = hex_lower(&sha256_bytes(&bytes));
    let filename = format!(
        "{}-Shiraz-{}-{}.flatpak",
        safe_filename_slug(&title),
        options.version,
        architecture
    );
    Ok(FlatpakBuildResult {
        bytes,
        sha256_hex: sha,
        app_id,
        package,
        architecture,
        filename,
        metadata_ini,
        digitalis: use_digitalis,
        native: !native_libs.is_empty(),
    })
}

/// Read `base_path` (`SHIRAZFP`) and `apk_path`, assemble a `.flatpak` bundle, and write `output_path`.
#[cfg(not(target_arch = "wasm32"))]
pub fn build_flatpak_from_base(
    base_path: &Path,
    apk_path: &Path,
    output_path: &Path,
    options: &FlatpakBuildOptions,
) -> Result<FlatpakBuildResult> {
    let base_bytes = std::fs::read(base_path)?;
    let apk_bytes = std::fs::read(apk_path)?;
    let result = assemble_flatpak_from_base(&base_bytes, &apk_bytes, options)?;
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = output_path.with_extension("flatpak.tmp");
    std::fs::write(&tmp, &result.bytes)?;
    std::fs::rename(&tmp, output_path)?;
    Ok(result)
}
