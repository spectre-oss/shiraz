// SPDX-License-Identifier: GPL-3.0-only
//! F-Droid repository CLI subcommand (fail-closed while `shiraz-fdroid` is a scaffold).

use std::path::PathBuf;

use clap::{Args, Subcommand};

use crate::commands::{CliError, CliResult};

#[derive(Debug, Args)]
pub struct FdroidArgs {
    #[command(subcommand)]
    pub action: FdroidAction,
}

#[derive(Debug, Subcommand)]
pub enum FdroidAction {
    #[command(about = "Download and verify the index, write <cache>/catalog.json")]
    Sync {
        #[arg(long)]
        cache: PathBuf,
        #[arg(
            long,
            default_value_t = 0,
            help = "Reuse a catalog younger than this many seconds"
        )]
        max_age: i64,
    },
    #[command(about = "Download one catalog APK, SHA-256 checked against the signed index")]
    Fetch {
        package: String,
        #[arg(long)]
        cache: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
}

pub fn cmd_fdroid(_args: FdroidArgs) -> CliResult<i32> {
    Err(CliError::Message(
        "F-Droid client is not implemented in this build".to_owned(),
    ))
}
