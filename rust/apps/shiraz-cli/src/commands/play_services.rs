// SPDX-License-Identifier: GPL-3.0-only
//! Host controls for local Play services compatibility.
use std::collections::BTreeMap;

use clap::{Args, Subcommand};
use serde_json::json;
use shiraz_play_services::{Policy, REFERENCE, catalog, config_path};

use super::{CliResult, current_env_map, print_pretty_sorted_json};

#[derive(Debug, Default, Args)]
pub struct GoogleOptions {
    /// Enable Shiraz's local Play services for this launch. Off by default
    #[arg(long, conflicts_with = "disable_google_services")]
    enable_google_services: bool,
    /// Disable Play services for this launch even when enabled in config.json
    #[arg(long)]
    disable_google_services: bool,
}

impl GoogleOptions {
    pub fn choice(&self) -> Option<bool> {
        if self.enable_google_services {
            Some(true)
        } else if self.disable_google_services {
            Some(false)
        } else {
            None
        }
    }

    pub fn apply(&self, env: &mut BTreeMap<String, String>) -> CliResult<()> {
        Policy::resolve(env, self.choice())?.apply(env);
        Ok(())
    }
}

#[derive(Debug, Args)]
pub struct PlayServicesArgs {
    #[command(subcommand)]
    action: Action,
}

#[derive(Debug, Subcommand)]
enum Action {
    /// Show which Play services are implemented and the effective config
    #[command(visible_alias = "list")]
    Status {
        /// Machine-readable state, actions, Binder interfaces and features
        #[arg(long)]
        json: bool,
    },
    /// Show microG, ZXing and Natural Earth notices and the Apache 2.0 license
    License,
}

pub fn cmd_play_services(args: PlayServicesArgs) -> CliResult<i32> {
    match args.action {
        Action::License => print!(
            "{}\n{}\n{}\n{}",
            include_str!("../../../../../LICENSES/MICROG-GMSCORE-NOTICE.txt"),
            include_str!("../../../../../LICENSES/ZXING-NOTICE.txt"),
            include_str!("../../../../../LICENSES/NATURAL-EARTH-NOTICE.txt"),
            include_str!("../../../../../LICENSES/Apache-2.0.txt")
        ),
        Action::Status { json } => {
            let env = current_env_map();
            let config = config_path(&env);
            let mode = Policy::resolve(&env, None)?;
            let info = catalog();
            if json {
                print_pretty_sorted_json(json!({
                    "mode":mode, "config":config, "automatic_google_requests":false,
                    "reference":REFERENCE, "catalog":info,
                }))?;
            } else {
                println!(
                    "Shiraz Play services · {}",
                    if mode == Policy::Local {
                        "enabled locally"
                    } else {
                        "off"
                    }
                );
                if let Some(config) = config {
                    println!("Config · {}", config.display());
                }
                println!(
                    "Use --enable-google-services on a launch or set enable_google_services to true in config.json."
                );
                println!(
                    "Shiraz sends no automatic Google requests. Apps control their own connections unless launched with --no-network."
                );
                println!("Protocol reference · microG GmsCore · {REFERENCE}");
                println!("Local service adapters · {}", info.services.len());
                for service in &info.services {
                    println!("  {} · {}", service.name, service.description);
                }
                println!("Content providers");
                for (authority, description) in &info.providers {
                    println!("  {authority} · {description}");
                }
                println!("Embedded modules");
                for (module, entry) in &info.modules {
                    println!("  {module} v{} · {}", entry.version, entry.description);
                }
                println!("Unavailable");
                println!(
                    "  {} broker IDs explicitly return API_DISABLED. See --json for the action names.",
                    info.disabled.len()
                );
                for subject in &info.unavailable {
                    println!("  {subject}");
                }
            }
        }
    }
    Ok(0)
}
