// SPDX-License-Identifier: GPL-3.0-only
//! Build-time companion for AppImages. Never runs inside the guest.
#![forbid(unsafe_code)]

use shiraz_types::android::SdkLevel;
use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let [version] = args.as_slice()
        && version == OsStr::new("--version")
    {
        println!(
            "Shiraz Rust AppImage framework {} SDK {}",
            include_str!("../../../../../../VERSION").trim(),
            SdkLevel::default()
        );
        return Ok(());
    }
    let [source, destination] = args.as_slice() else {
        return Err("Usage: shiraz-appimage-framework FRAMEWORK.jar OUTPUT.jar".into());
    };
    let bytes = shiraz_art::bundle_framework(Path::new(source))?;
    OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(destination)?
        .write_all(&bytes)?;
    Ok(())
}
