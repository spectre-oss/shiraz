// SPDX-License-Identifier: GPL-3.0-only
//! Prepare a matching framework resource package from a local Android SDK.
use super::{CliResult, SdkOptions, resolve_shiraz_paths};
use clap::Args;
use std::path::PathBuf;

#[derive(Debug, Args)]
pub struct SdkResources {
    #[arg(
        value_name = "ANDROID_JAR",
        help = "Trusted platforms/android-LEVEL/android.jar from the Android SDK"
    )]
    platform: PathBuf,
    #[command(flatten)]
    sdk: SdkOptions,
}

pub fn install(args: SdkResources) -> CliResult<i32> {
    let (root, _) = resolve_shiraz_paths();
    let level = args.sdk.use_sdk.unwrap_or_default();
    let path = shiraz_art::sdk_resources::install(&root, &args.platform, level)?;
    println!(
        "Installed Android SDK {level} resources at {}",
        path.display()
    );
    Ok(0)
}
