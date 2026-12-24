// SPDX-License-Identifier: GPL-3.0-only
//! Linux pre-exec sandbox helper replacing Python `sandbox_exec.py`.
//!
//! Usage:
//!     shiraz-sandbox-exec <plan.json> [--private-root <dir> [--pass-fd=N ...]] -- <command...>

#![forbid(unsafe_code)]

use std::ffi::{OsStr, OsString};
use std::process::{Command, ExitCode};

use shiraz_sandbox::policy::LinuxExecPlan;

#[cfg(target_os = "linux")]
mod private_root;

fn run() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().collect();
    #[cfg(target_os = "linux")]
    let mut args = args;
    #[cfg(target_os = "linux")]
    let mut pass_fds = Vec::new();
    #[cfg(target_os = "linux")]
    let mut isolated_network = None;
    #[cfg(target_os = "linux")]
    let mut digitalis_system = None;
    #[cfg(target_os = "linux")]
    let root = if args.len() >= 6 && args[2] == "--private-root" {
        args.remove(2);
        let dir = std::path::PathBuf::from(args.remove(2));
        if args[2] == "--socket-pairs-only" || args[2] == "--isolated-network" {
            isolated_network = Some(args.remove(2) == "--isolated-network");
        }
        if args[2] == "--digitalis-system" && args.len() >= 6 {
            args.remove(2);
            digitalis_system = Some(std::path::PathBuf::from(args.remove(2)));
        }
        while let Some(fd) = args
            .get(2)
            .and_then(|a| a.to_str())
            .and_then(|s| s.strip_prefix("--pass-fd="))
        {
            let Ok(fd @ 3..) = fd.parse::<i32>() else {
                eprintln!("shiraz sandbox: invalid pass-fd");
                return ExitCode::from(2);
            };
            pass_fds.push(fd);
            args.remove(2);
        }
        Some(dir)
    } else {
        None
    };
    if args.len() < 4 || args[2] != OsStr::new("--") || args[1].is_empty() || args[3].is_empty() {
        eprintln!("usage: shiraz-sandbox-exec <plan.json> -- <command...>");
        return ExitCode::from(2);
    }

    let plan_raw = match std::fs::read_to_string(&args[1]) {
        Ok(text) => text,
        Err(err) => {
            eprintln!("shiraz sandbox: failed to read plan: {err}");
            return ExitCode::from(126);
        }
    };
    let plan: LinuxExecPlan = match serde_json::from_str(&plan_raw) {
        Ok(p) => p,
        Err(err) => {
            eprintln!("shiraz sandbox: invalid plan JSON: {err}");
            return ExitCode::from(126);
        }
    };
    if let Err(err) = plan.validate() {
        eprintln!("shiraz sandbox: invalid plan: {err}");
        return ExitCode::from(126);
    }

    #[cfg(target_os = "linux")]
    {
        use shiraz_sandbox::linux_landlock::{apply_linux_landlock, apply_no_new_privs};
        use shiraz_sandbox::linux_namespaces::{LinuxNamespaceConfig, apply_linux_namespaces};
        use shiraz_sandbox::linux_seccomp::{PrivateSockets, apply_linux_seccomp_no_network};
        use shiraz_sandbox::rlimits::apply_linux_rlimits;

        let mut plan = plan;
        let private = root.is_some();
        if isolated_network
            .is_some_and(|network| network == plan.seccomp_deny_network || pass_fds.len() > 1)
        {
            eprintln!(
                "shiraz sandbox: isolation requires a matching network plan and at most one window descriptor"
            );
            return ExitCode::from(126);
        }
        let allow_fallback = root.is_none()
            && std::env::var_os("SHIRAZ_SANDBOX_ALLOW_FALLBACK").as_deref()
                == Some(OsStr::new("1"));

        let ns_cfg = plan.namespaces.clone().or_else(|| {
            if std::env::var_os("SHIRAZ_SANDBOX_NAMESPACES").as_deref() == Some(OsStr::new("1")) {
                Some(LinuxNamespaceConfig {
                    user: true,
                    uts: true,
                    ipc: true,
                    net: plan.seccomp_deny_network,
                })
            } else {
                None
            }
        });
        if let Some(dir) = root {
            if let Err(err) =
                private_root::enter(&dir, &mut plan, &pass_fds, digitalis_system.as_deref())
            {
                eprintln!("shiraz sandbox: private filesystem unavailable ({err})");
                return ExitCode::from(126);
            }
        } else if let Some(ref cfg) = ns_cfg
            && let Err(err) = apply_linux_namespaces(cfg)
        {
            if allow_fallback {
                eprintln!("SHIRAZ_SANDBOX_WARN linux-namespaces-unavailable");
            } else {
                eprintln!("shiraz sandbox: namespaces failed ({err})");
                return ExitCode::from(126);
            }
        }

        if let Err(err) = apply_linux_rlimits(plan.rlimit_as_bytes, plan.rlimit_nproc) {
            eprintln!("shiraz sandbox: rlimit failed ({err})");
            return ExitCode::from(126);
        }

        if let Err(err) = apply_linux_landlock(&plan.read_only_paths, &plan.read_write_paths) {
            if err.is_enosys() && allow_fallback {
                eprintln!("SHIRAZ_SANDBOX_WARN linux-landlock-unavailable");
                if plan.no_new_privs
                    && let Err(nnp_err) = apply_no_new_privs()
                {
                    eprintln!("shiraz sandbox: prctl(PR_SET_NO_NEW_PRIVS) failed ({nnp_err})");
                    return ExitCode::from(126);
                }
            } else {
                eprintln!("shiraz sandbox: Landlock failed ({err})");
                return ExitCode::from(126);
            }
        }

        let filter = if private {
            let sockets = match isolated_network {
                Some(true) => PrivateSockets::IpOnly,
                Some(false) => PrivateSockets::PairsOnly,
                None if plan.seccomp_deny_network => PrivateSockets::Offline,
                None => PrivateSockets::Online,
            };
            shiraz_sandbox::linux_seccomp::apply_private_seccomp(sockets)
        } else if plan.seccomp_deny_network {
            apply_linux_seccomp_no_network()
        } else {
            Ok(())
        };
        if let Err(err) = filter {
            eprintln!("shiraz sandbox: seccomp failed ({err})");
            return ExitCode::from(126);
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = Command::new(&args[3]).args(&args[4..]).exec();
        eprintln!("shiraz sandbox: execvp failed: {err}");
        ExitCode::from(127)
    }

    #[cfg(not(unix))]
    {
        match Command::new(&args[3]).args(&args[4..]).status() {
            Ok(status) => {
                let code = status.code().unwrap_or(1);
                ExitCode::from(u8::try_from(code).unwrap_or(1))
            }
            Err(err) => {
                eprintln!("shiraz sandbox: spawn failed: {err}");
                ExitCode::from(127)
            }
        }
    }
}

fn main() -> ExitCode {
    run()
}
