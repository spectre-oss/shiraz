// SPDX-License-Identifier: GPL-3.0-only
//! Entry point for `shiraz-cli`.

use std::process::ExitCode;

fn main() -> ExitCode {
    shiraz_cli::run_entrypoint()
}
