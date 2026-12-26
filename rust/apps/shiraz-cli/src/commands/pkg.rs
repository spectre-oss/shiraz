// SPDX-License-Identifier: GPL-3.0-only
//! Packaging subcommands (`pkg appimage`, `pkg flatpak`, `pkg deb`).

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use shiraz_pkg::appimage::{AppImageBuildOptions, build_appimage_from_base, rust_base_identity};
use shiraz_pkg::deb::{DebConfig, build_deb_file};
use shiraz_pkg::flatpak::{FlatpakBuildOptions, build_flatpak_from_base};

use crate::commands::{CliError, CliResult, read_shiraz_version, resolve_shiraz_paths};

#[derive(Debug, Args)]
pub struct PkgArgs {
    #[command(subcommand)]
    pub command: PkgCommand,
}

#[derive(Debug, Subcommand)]
pub enum PkgCommand {
    /// Assemble a SHIRAZ01-tagged AppImage from a base image and APK
    Appimage(AppimageArgs),
    /// Assemble a single-file .flatpak bundle from a SHIRAZFP base and APK
    Flatpak(FlatpakArgs),
    /// Build a Debian .deb package archive containing a binary
    Deb(DebArgs),
}

#[derive(Debug, Args)]
pub struct AppimageArgs {
    #[arg(long, help = "Base AppImage binary")]
    pub base: PathBuf,
    #[arg(long, help = "Input Android APK file")]
    pub apk: PathBuf,
    #[arg(long, help = "Destination AppImage output path")]
    pub output: PathBuf,
    #[arg(
        long,
        help = "Enable Digitalis ARM64-on-x86_64 native bridge metadata and payload directory"
    )]
    pub digitalis: bool,
    #[arg(long, help = "Target architecture (default: bundled CPU)")]
    pub arch: Option<String>,
    #[arg(long, help = "Display name override")]
    pub name: Option<String>,
    #[arg(long, help = "Bundled Shiraz version for unmarked bases")]
    pub version: Option<String>,
}

#[derive(Debug, Args)]
pub struct FlatpakArgs {
    #[arg(long, help = "Input SHIRAZFP base archive (.flatpak-base)")]
    pub base: PathBuf,
    #[arg(long, help = "Input Android APK file")]
    pub apk: PathBuf,
    #[arg(long, help = "Destination .flatpak output path")]
    pub output: PathBuf,
    #[arg(
        long,
        help = "Strip network; permission from generated Flatpak metadata"
    )]
    pub no_internet: bool,
    #[arg(long, help = "Allow Digitalis ARM64-on-x86_64 native bridge")]
    pub digitalis: bool,
    #[arg(long, help = "Reverse-DNS Flatpak App ID override")]
    pub app_id: Option<String>,
    #[arg(long, help = "Display name override")]
    pub name: Option<String>,
    #[arg(long, help = "Shiraz version string override")]
    pub version: Option<String>,
}

#[derive(Debug, Args)]
pub struct DebArgs {
    #[arg(long, help = "Debian package name")]
    pub package: String,
    #[arg(long, help = "Debian package version")]
    pub version: String,
    #[arg(long, help = "Debian architecture (e.g. amd64, arm64)")]
    pub arch: String,
    #[arg(long, help = "Path to executable binary packaged under /usr/bin/")]
    pub binary: PathBuf,
    #[arg(long, help = "Destination .deb output path")]
    pub output: PathBuf,
    #[arg(long, help = "Optional Maintainer field")]
    pub maintainer: Option<String>,
    #[arg(long, help = "Optional Depends field")]
    pub depends: Option<String>,
    #[arg(long, help = "Optional Description field")]
    pub description: Option<String>,
}

fn default_host_arch() -> String {
    match std::env::consts::ARCH {
        "aarch64" => "aarch64".to_owned(),
        _ => "x86_64".to_owned(),
    }
}

fn appimage_target(
    base: &Path,
    arch: Option<String>,
    version: Option<String>,
) -> CliResult<(String, String)> {
    let mut image = std::fs::File::open(base)?;
    let len = image.metadata()?.len();
    image.seek(SeekFrom::Start(len.saturating_sub(128)))?;
    let mut tail = Vec::new();
    image.take(128).read_to_end(&mut tail)?;
    if let Some((cpu, release)) = rust_base_identity(&tail)? {
        if arch.as_deref().is_some_and(|a| a != cpu)
            || version.as_deref().is_some_and(|v| v != release)
        {
            return Err(CliError::Message(format!(
                "AppImage base contains Shiraz {release} for {cpu}. Remove conflicting --arch or --version."
            )));
        }
        Ok((cpu.to_owned(), release.to_owned()))
    } else {
        // Locally generated bases from before the tag require an explicit
        // version. Never inherit VERSION from an unrelated checkout.
        let version = version.ok_or_else(|| CliError::Message(
            "Missing Rust runtime identity. Download the latest Shiraz Browser Base or specify --version for an unmarked Rust base.".to_owned()))?;
        Ok((arch.unwrap_or_else(default_host_arch), version))
    }
}

pub fn cmd_pkg(args: PkgArgs) -> CliResult<i32> {
    match args.command {
        PkgCommand::Appimage(sub) => {
            let (architecture, version) = appimage_target(&sub.base, sub.arch, sub.version)?;
            let options = AppImageBuildOptions {
                architecture,
                version,
                name: sub.name,
                digitalis: sub.digitalis,
            };
            let footer = build_appimage_from_base(&sub.base, &sub.apk, &sub.output, &options)?;
            println!(
                "APPIMAGE_READY {} size={} sha256={}",
                sub.output.display(),
                footer.file_size,
                footer.sha256_hex
            );
            Ok(0)
        }
        PkgCommand::Flatpak(sub) => {
            let (root, _) = resolve_shiraz_paths();
            let version = sub.version.unwrap_or_else(|| read_shiraz_version(&root));
            let options = FlatpakBuildOptions {
                allow_network: !sub.no_internet,
                allow_digitalis: sub.digitalis,
                app_id: sub.app_id,
                title: sub.name,
                version,
                timestamp: 0,
                runtime_repo: None,
            };
            let result = build_flatpak_from_base(&sub.base, &sub.apk, &sub.output, &options)?;
            println!(
                "FLATPAK_READY {} app_id={} sha256={}",
                sub.output.display(),
                result.app_id,
                result.sha256_hex
            );
            Ok(0)
        }
        PkgCommand::Deb(sub) => {
            let binary_bytes = std::fs::read(&sub.binary)?;
            let binary_name = sub
                .binary
                .file_name()
                .and_then(|n| n.to_str())
                .ok_or_else(|| CliError::Message("invalid UTF-8 binary filename".to_owned()))?
                .to_owned();
            let mut cfg = DebConfig::new(
                sub.package,
                sub.version,
                sub.arch,
                binary_name,
                binary_bytes,
            );
            if let Some(m) = sub.maintainer {
                cfg.maintainer = m;
            }
            if let Some(d) = sub.depends {
                cfg.depends = d;
            }
            if let Some(desc) = sub.description {
                cfg.description = desc;
            }
            build_deb_file(&cfg, &sub.output)?;
            println!("DEB_READY {}", sub.output.display());
            Ok(0)
        }
    }
}
