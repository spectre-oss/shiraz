// SPDX-License-Identifier: GPL-3.0-only
//! Entry point for `shiraz-daemon`.

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use shiraz_daemon::{DaemonConfig, run_daemon};

#[derive(Debug, Parser)]
#[command(
    name = "shiraz-daemon",
    about = "Run the persistent SpectreOS Shiraz warm runtime daemon"
)]
struct Args {
    /// Override PackageRegistry directory
    #[arg(long)]
    registry: Option<PathBuf>,

    /// Disable memory pre-warming
    #[arg(long)]
    no_prewarm: bool,

    /// Disable AOT compilation
    #[arg(long)]
    no_aot: bool,

    /// Sandbox launched Android apps (default)
    #[arg(long)]
    sandbox: bool,

    /// Disable default sandboxing for launched apps
    #[arg(long)]
    no_sandbox: bool,

    #[arg(long, default_value_t = 400)]
    width: i32,

    #[arg(long, default_value_t = 765)]
    height: i32,

    #[arg(long, default_value_t = 1.0)]
    scale: f64,
}

fn main() -> ExitCode {
    let args = Args::parse();
    if args.sandbox && args.no_sandbox {
        eprintln!("shiraz: Cannot combine --sandbox and --no-sandbox");
        return ExitCode::from(1);
    }
    let config = DaemonConfig {
        registry_dir: args.registry,
        prewarm_memory: !args.no_prewarm,
        aot_enabled: !args.no_aot,
        sandbox: !args.no_sandbox,
        width: args.width,
        height: args.height,
        scale: args.scale,
        shiraz_root: None,
        host_dir: None,
        env: shiraz_platform::paths::current_env(),
    };

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("shiraz-daemon: {err}");
            return ExitCode::FAILURE;
        }
    };

    if let Err(err) = rt.block_on(run_daemon(config)) {
        eprintln!("shiraz-daemon: {err}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
