// SPDX-License-Identifier: GPL-3.0-only
//! Static APK inspection, planning, icon, label, and metadata subcommands.

use std::path::PathBuf;

use clap::Args;
use serde_json::{Map, Value, json};
use shiraz_apk::{
    application_metadata_properties, extract_icon, inspect_apk_path, registry_metadata_for_apk,
    resolve_label,
};
use shiraz_platform::paths::resolve_non_strict;

use crate::commands::{CliError, CliResult, resolve_shiraz_paths};

#[derive(Debug, Args)]
pub struct InspectArgs {
    #[command(flatten)]
    pub sdk: super::SdkOptions,
    pub apk: PathBuf,
}

#[derive(Debug, Args)]
pub struct PlanArgs {
    pub apk: PathBuf,
    #[arg(long)]
    pub output: PathBuf,
}

#[derive(Debug, Args)]
pub struct IconArgs {
    pub apk: PathBuf,
    #[arg(long, help = "Receives icon.json and the unchanged icon image files")]
    pub output_dir: PathBuf,
}

#[derive(Debug, Args)]
pub struct LabelArgs {
    pub apk: PathBuf,
}

#[derive(Debug, Args)]
pub struct MetadataArgs {
    pub apk: PathBuf,
    #[arg(long, help = "Package name of the app that requested the installation")]
    pub installer: Option<String>,
}

/// Validates against `[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z0-9_]+)+` (`fdroid.PACKAGE`).
fn is_valid_fdroid_package(s: &str) -> bool {
    let mut parts = s.split('.');
    let Some(first) = parts.next() else {
        return false;
    };
    let fb = first.as_bytes();
    if fb.is_empty()
        || !fb[0].is_ascii_alphabetic()
        || !fb[1..]
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return false;
    }
    let mut count = 0usize;
    for part in parts {
        let pb = part.as_bytes();
        if pb.is_empty() || !pb.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'_') {
            return false;
        }
        count += 1;
    }
    count >= 1
}

pub fn cmd_inspect(args: InspectArgs) -> CliResult<i32> {
    let mut report = inspect_apk_path(&args.apk, true)?;
    if let Some(sdk) = args.sdk.use_sdk {
        report.manifest =
            shiraz_apk::normalize_manifest_flags_for_sdk(&args.apk, &report.manifest, sdk)?;
        let minimum = report.manifest.min_sdk.as_deref();
        let mut output = serde_json::to_value(&report)?;
        output["sdk"] = serde_json::json!({
            "selected": sdk.level(),
            "min_sdk_satisfied": sdk.supports(minimum),
            "managed_framework": shiraz_types::android::ART_FRAMEWORK_API,
            "managed_min_sdk_satisfied": shiraz_types::android::supports_min_sdk(minimum, shiraz_types::android::ART_FRAMEWORK_API)
        });
        println!("{}", serde_json::to_string_pretty(&output)?);
    } else {
        println!("{}", serde_json::to_string_pretty(&report)?);
    }
    Ok(0)
}

pub fn cmd_plan(args: PlanArgs) -> CliResult<i32> {
    let (root, _) = resolve_shiraz_paths();
    let output = resolve_non_strict(&args.output)?;
    let apk_resolved = resolve_non_strict(&args.apk)?;

    let allowed_roots = ["build", "dist", "context"]
        .into_iter()
        .map(|name| resolve_non_strict(&root.join(name)).unwrap_or_else(|_| root.join(name)))
        .collect::<Vec<_>>();

    if !allowed_roots
        .iter()
        .any(|allowed| output.starts_with(allowed) && output != *allowed)
    {
        return Err(CliError::Message(
            "write generated plans under build/, dist/, or context/".to_owned(),
        ));
    }
    if output == apk_resolved {
        return Err(CliError::Message(
            "output must not overwrite input APK".to_owned(),
        ));
    }

    let report = inspect_apk_path(&args.apk, true)?;
    let mut val = serde_json::to_value(&report)?;
    if let Value::Object(ref mut obj) = val {
        let mut pkg_map = Map::new();
        pkg_map.insert(
            "format".to_owned(),
            Value::String("future ELF or small relocatable package".to_owned()),
        );
        pkg_map.insert("art_aot".to_owned(), Value::String("pending".to_owned()));
        pkg_map.insert(
            "tree_shaking".to_owned(),
            Value::String("disabled until dynamic requirements are handled".to_owned()),
        );
        obj.insert("packaging".to_owned(), Value::Object(pkg_map));
    }
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut text = serde_json::to_string_pretty(&val)?;
    text.push('\n');
    std::fs::write(&output, text)?;
    Ok(0)
}

pub fn cmd_icon(args: IconArgs) -> CliResult<i32> {
    let record = extract_icon(&args.apk, &args.output_dir)?;
    print!("{}", record.to_canonical_json()?);
    Ok(0)
}

pub fn cmd_label(args: LabelArgs) -> CliResult<i32> {
    let label = resolve_label(&args.apk)?;
    println!("{}", serde_json::to_string(&json!({ "label": label }))?);
    Ok(0)
}

pub fn cmd_metadata(args: MetadataArgs) -> CliResult<i32> {
    if let Some(ref inst) = args.installer
        && !is_valid_fdroid_package(inst)
    {
        return Err(CliError::Message(
            "Invalid installer package name".to_owned(),
        ));
    }
    let (root, _) = resolve_shiraz_paths();
    let report = inspect_apk_path(&args.apk, true)?;
    let data_dir = shiraz_art::art_command::app_data_path(
        &root,
        &report.manifest.package,
        &super::current_env_map(),
    )?;
    let facts =
        registry_metadata_for_apk(&args.apk, &data_dir, &report, args.installer.as_deref())?;
    use std::io::Write;
    let mut stdout = std::io::stdout().lock();
    stdout.write_all(application_metadata_properties(&facts).as_bytes())?;
    stdout.flush()?;
    Ok(0)
}
