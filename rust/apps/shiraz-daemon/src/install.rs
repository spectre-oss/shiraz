// SPDX-License-Identifier: GPL-3.0-only
//! Host-side approval for application-initiated package installation.

#![forbid(unsafe_code)]

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use shiraz_broker::{Identity, install::PackageChange};
use shiraz_registry::{PackageRegistry, RegistryError};

use crate::apps::{publish_app, strict_abi_from_env};
use crate::server::{ShirazDaemon, resolve_wayland_display};
use crate::status::{DaemonRuntimeError, Result};

#[derive(Debug, PartialEq, Eq)]
enum Decision {
    Approve,
    Cancel,
    Unavailable,
}

// A generic successful exit (for example an older helper ignoring an option)
// must never grant consent. The helper must explicitly signal a button press.
fn decision(code: Option<i32>, removal: bool) -> Decision {
    match code {
        Some(10) if !removal => Decision::Approve,
        Some(12) if removal => Decision::Approve,
        Some(11) => Decision::Cancel,
        _ => Decision::Unavailable,
    }
}

fn confirm(
    program: &Path,
    daemon: &ShirazDaemon,
    caller: &str,
    package: &str,
    version: i64,
    previous: Option<i64>,
    removal: bool,
) -> Decision {
    let env = &daemon.env;
    let stop = &daemon.stop_flag;
    let mut command = Command::new(program);
    command.env_clear();
    for key in [
        "PATH",
        "HOME",
        "XDG_RUNTIME_DIR",
        "DISPLAY",
        "XDG_DATA_DIRS",
        "DBUS_SESSION_BUS_ADDRESS",
        "LANG",
        "LC_ALL",
    ] {
        if let Some(value) = env.get(key) {
            command.env(key, value);
        }
    }
    // Wisp can start the warm daemon before it has exported its Wayland
    // socket. Resolve it at request time just as a normal app launch does.
    let configured = daemon
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .wayland_display
        .clone();
    let display = resolve_wayland_display(None, &configured, env);
    if !display.is_empty() {
        command.env("WAYLAND_DISPLAY", display);
    }
    let Ok(mut child) = command
        .arg(if removal {
            "--confirm-shiraz-removal"
        } else {
            "--confirm-shiraz-install"
        })
        .args([caller, package])
        .arg(version.to_string())
        .arg(if removal {
            "remove".to_owned()
        } else {
            previous.map_or_else(|| "new".to_owned(), |v| v.to_string())
        })
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return Decision::Unavailable;
    };
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return decision(status.code(), removal),
            Ok(None) if Instant::now() < deadline && !stop.load(Ordering::Acquire) => {
                std::thread::sleep(Duration::from_millis(40));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Decision::Cancel;
            }
        }
    }
}

pub(crate) fn register(daemon: &Arc<ShirazDaemon>, program: PathBuf) -> Result<()> {
    if !program.is_absolute() {
        return Err(DaemonRuntimeError::Config(
            "SHIRAZ_INSTALL_CONFIRM must be an absolute path".to_owned(),
        ));
    }
    let weak = Arc::downgrade(daemon);
    daemon
        .session
        .broker()
        .set_package_manager(move |caller, expected, change| {
            let Some(daemon) = weak.upgrade() else {
                return json!({"status":2,"message":"System installer unavailable"});
            };
            match change {
                PackageChange::Install(apk) => install(&daemon, &program, caller, expected, apk),
                PackageChange::Remove => remove(&daemon, &program, caller, expected),
            }
        })
        .map_err(|e| DaemonRuntimeError::Config(e.to_string()))
}

fn install(
    daemon: &Arc<ShirazDaemon>,
    program: &Path,
    caller: &Identity,
    expected: &str,
    apk: File,
) -> Value {
    let Ok(registry) = PackageRegistry::open(&daemon.registry_dir) else {
        return json!({"status":1,"message":"Package registry unavailable"});
    };
    let mut answer = None;
    let mut replacing = false;
    let result = registry.enroll_download(
        apk,
        (!expected.is_empty()).then_some(expected),
        strict_abi_from_env(&daemon.env),
        |package, version, previous| {
            replacing = previous.is_some();
            if package == caller.package || daemon.stop_flag.load(Ordering::Acquire) {
                return Err(RegistryError::Permission(
                    "Cannot update the running installer".to_owned(),
                ));
            }
            answer = Some(confirm(
                program,
                daemon,
                &caller.package,
                package,
                version,
                previous,
                false,
            ));
            if answer != Some(Decision::Approve)
                || daemon.stop_flag.load(Ordering::Acquire)
                || !registry.can_request_package_install(
                    i64::from(caller.uid),
                    &caller.sha256,
                    &caller.package,
                )?
            {
                return Err(RegistryError::Permission(
                    "Installation not approved".to_owned(),
                ));
            }
            Ok(())
        },
    );
    let enrolled = match result {
        Ok(enrolled) => enrolled,
        Err(_) if answer == Some(Decision::Cancel) => {
            return json!({"status":3,"message":"Installation cancelled"});
        }
        Err(_) if answer == Some(Decision::Unavailable) => {
            return json!({"status":1,"message":"Cannot open the system approval dialog"});
        }
        Err(RegistryError::Permission(_)) => {
            return json!({"status":2,"message":"Installation not approved"});
        }
        Err(RegistryError::LockBusy(_)) => {
            return json!({"status":5,"message":"Close the installed app before updating"});
        }
        Err(RegistryError::Io(e)) if e.kind() == std::io::ErrorKind::StorageFull => {
            return json!({"status":6,"message":"Not enough storage"});
        }
        Err(_) => {
            return json!({"status":4,"message":"APK verification or compatibility check failed"});
        }
    };
    let package = enrolled.package.clone();
    // Compilation is an idle job, never part of the approval round trip.
    let published = publish_app(
        &registry,
        enrolled,
        &daemon.aot_root,
        &daemon.root,
        &daemon.host,
        false,
        &daemon.env,
    );
    daemon.invalidate_apps_cache();
    daemon.bump_state_gen();
    let _ = daemon.publish_status_sync();
    daemon.trigger_optimize();
    if published.is_err() {
        return json!({"status":1,"message":"Package enrolled but launcher entry creation failed"});
    }
    json!({"status":0,"package":package,"replacing":replacing})
}

fn remove(daemon: &ShirazDaemon, program: &Path, caller: &Identity, package: &str) -> Value {
    // Capture the exact installed generation before asking. An approved
    // removal retains user data and never force-closes a running application.
    if package.is_empty() || package == caller.package || daemon.stop_flag.load(Ordering::Acquire) {
        return json!({"status":2,"message":"Cannot remove the running installer"});
    }
    let Ok(registry) = PackageRegistry::open(&daemon.registry_dir) else {
        return json!({"status":1,"message":"Package registry unavailable"});
    };
    let Ok(installed) = registry.list_packages_host() else {
        return json!({"status":1,"message":"Cannot read installed packages"});
    };
    let Some(target) = installed.into_iter().find(|p| p.package == package) else {
        return json!({"status":4,"message":"Package is not installed"});
    };
    match confirm(
        program,
        daemon,
        &caller.package,
        package,
        target.version,
        None,
        true,
    ) {
        Decision::Cancel => return json!({"status":3,"message":"Uninstall cancelled"}),
        Decision::Unavailable => {
            return json!({"status":1,"message":"Cannot open the system approval dialog"});
        }
        Decision::Approve => {}
    }
    if daemon.stop_flag.load(Ordering::Acquire)
        || !registry
            .can_request_package_removal(i64::from(caller.uid), &caller.sha256, &caller.package)
            .unwrap_or(false)
    {
        return json!({"status":2,"message":"Uninstall request expired"});
    }
    let mut desktop_ok = false;
    let result =
        registry.retire_when_idle(package, &target.apk_sha256, i64::from(target.uid), || {
            desktop_ok = shiraz_desktop::remove_desktop_entry(package, &daemon.env).is_ok();
        });
    match result {
        Ok(true) => {
            daemon.invalidate_apps_cache();
            daemon.bump_state_gen();
            let _ = daemon.publish_status_sync();
            if !desktop_ok {
                return json!({"status":1,"message":"App uninstalled but desktop cleanup failed"});
            }
            json!({"status":0,"package":package})
        }
        Err(RegistryError::LockBusy(_)) => {
            json!({"status":5,"message":"Close the app before uninstalling"})
        }
        _ => json!({"status":5,"message":"Installed application changed before removal"}),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_user_approval_succeeds() {
        assert_eq!(decision(Some(10), false), Decision::Approve);
        assert_eq!(decision(Some(12), true), Decision::Approve);
        assert_eq!(decision(Some(12), false), Decision::Unavailable);
        assert_eq!(decision(Some(10), true), Decision::Unavailable);
        assert_eq!(decision(Some(11), true), Decision::Cancel);
        assert_eq!(decision(Some(11), false), Decision::Cancel);
        for code in [None, Some(0), Some(1), Some(2), Some(127)] {
            assert_eq!(decision(code, false), Decision::Unavailable);
            assert_eq!(decision(code, true), Decision::Unavailable);
        }
    }
}
