// SPDX-License-Identifier: GPL-3.0-only
//! Desktop launcher install/uninstall subcommands (`install-desktop`, `uninstall-desktop`).

use std::path::PathBuf;

use clap::Args;
use serde_json::json;
use shiraz_apk::{inspect_apk_path, resolve_label};
use shiraz_desktop::{DesktopInstallOptions, install_desktop_app, uninstall_desktop_app};

use crate::commands::{
    CliError, CliResult, print_pretty_sorted_json, read_shiraz_version, resolve_shiraz_paths,
};

#[derive(Debug, Args)]
pub struct InstallDesktopArgs {
    pub apk: PathBuf,
    #[arg(long, help = "Override launcher display name")]
    pub name: Option<String>,
    #[arg(long, help = "Optional PNG or ICNS icon file")]
    pub icon: Option<PathBuf>,
    #[arg(
        long,
        help = "Launch the installed app inside the native OS sandbox (default)"
    )]
    pub sandbox: bool,
    #[arg(
        long,
        help = "Disable the default OS sandbox for the installed launcher"
    )]
    pub no_sandbox: bool,
    #[arg(long, help = "Deny network access inside the installed app sandbox")]
    pub no_network: bool,
    #[arg(long, help = "Override the target OS applications/launcher directory")]
    pub applications_dir: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub struct UninstallDesktopArgs {
    pub package: String,
    #[arg(long, help = "Override the target OS applications/launcher directory")]
    pub applications_dir: Option<PathBuf>,
}

pub fn cmd_install_desktop(args: InstallDesktopArgs) -> CliResult<i32> {
    if args.no_sandbox && (args.sandbox || args.no_network) {
        return Err(CliError::Message(
            "--no-sandbox cannot be combined with --sandbox or --no-network".to_owned(),
        ));
    }

    let (root, _) = resolve_shiraz_paths();
    let report = inspect_apk_path(&args.apk, true)?;
    let package = report.manifest.package.clone();
    let label = args
        .name
        .filter(|s| !s.is_empty())
        .or_else(|| resolve_label(&args.apk).ok().filter(|s| !s.is_empty()))
        .unwrap_or_else(|| package.clone());

    let mut opts = DesktopInstallOptions::new(&args.apk, package, label);
    opts.icon_path = args.icon;
    opts.sandbox = !args.no_sandbox;
    opts.allow_network = !args.no_network;
    opts.applications_dir = args.applications_dir;
    opts.shiraz_version = Some(read_shiraz_version(&root));

    let installed = install_desktop_app(&opts)?;
    print_pretty_sorted_json(serde_json::to_value(installed)?)?;
    Ok(0)
}

pub fn cmd_uninstall_desktop(args: UninstallDesktopArgs) -> CliResult<i32> {
    let removed = uninstall_desktop_app(&args.package, args.applications_dir.as_deref(), None)?;
    let removed_strs: Vec<String> = removed
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    print_pretty_sorted_json(json!({
        "package": args.package,
        "removed": removed_strs,
    }))?;
    Ok(0)
}
