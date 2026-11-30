// SPDX-License-Identifier: GPL-3.0-only
//! Multicall native shiraz CLI (`shiraz`, `shiraz-ctl`, `shiraz-launch`, `shiraz-install-apk`).

pub mod commands;
pub mod multicall;

use std::ffi::OsString;
use std::process::ExitCode;

pub fn run_entrypoint() -> ExitCode {
    let raw_args: Vec<OsString> = std::env::args_os().collect();
    run_with_raw_args(&raw_args)
}

pub fn run_with_raw_args(raw_args: &[OsString]) -> ExitCode {
    let (argv0, rest) = match raw_args.split_first() {
        Some((first, tail)) => (first.as_os_str(), tail),
        None => (std::ffi::OsStr::new("shiraz"), &[][..]),
    };

    match multicall::dispatch_argv0(argv0, rest) {
        multicall::Argv0Action::ExecDaemon(daemon_args) => {
            let err = multicall::exec_sibling_daemon(&daemon_args);
            eprintln!("shiraz: Failed to execute shiraz-daemon: {err}");
            ExitCode::from(1)
        }
        multicall::Argv0Action::CliArgs(effective_args) => {
            if let Some(rc) = multicall::try_fast_ipc(&effective_args) {
                return rc;
            }
            if let Some(rc) = multicall::try_fast_label(&effective_args) {
                return rc;
            }
            if effective_args.len() == 1 && effective_args[0] == "--version" {
                let (root, _) = commands::resolve_shiraz_paths();
                println!("Shiraz {}", commands::read_shiraz_version(&root));
                return ExitCode::SUCCESS;
            }
            commands::run_cli(effective_args)
        }
    }
}
