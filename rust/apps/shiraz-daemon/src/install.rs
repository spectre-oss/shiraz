// SPDX-License-Identifier: GPL-3.0-only
//! Host-side approval for application-initiated package installation.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use shiraz_broker::Identity;
use shiraz_registry::{PackageRegistry, RegistryError};

use crate::apps::{publish_app, strict_abi_from_env};
use crate::server::ShirazDaemon;
use crate::status::{DaemonRuntimeError, Result};

#[derive(Debug, PartialEq, Eq)]
enum Decision {
    Approve,
    Cancel,
    Unavailable,
}

// A generic successful exit (for example an older helper ignoring an option)
// must never grant consent. The helper must explicitly signal a button press.
fn decision(code: Option<i32>) -> Decision {
    match code {
        Some(10) => Decision::Approve,
        Some(11) => Decision::Cancel,
        _ => Decision::Unavailable,
    }
}

fn confirm(
    program: &Path,
    env: &BTreeMap<String, String>,
    stop: &AtomicBool,
    caller: &str,
    package: &str,
    version: i64,
    previous: Option<i64>,
) -> Decision {
    let mut command = Command::new(program);
    command.env_clear();
    for key in [
        "PATH",
        "HOME",
        "XDG_RUNTIME_DIR",
        "WAYLAND_DISPLAY",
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
    let Ok(mut child) = command
        .arg("--confirm-shiraz-install")
        .args([caller, package])
        .arg(version.to_string())
        .arg(previous.map_or_else(|| "new".to_owned(), |v| v.to_string()))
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
            Ok(Some(status)) => return decision(status.code()),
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
        .set_package_installer(move |caller, expected, apk| {
            let Some(daemon) = weak.upgrade() else {
                return json!({"status":2,"message":"System installer unavailable"});
            };
            install(&daemon, &program, caller, expected, apk)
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
    let mut cancelled = false;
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
            let answer = confirm(
                program,
                &daemon.env,
                &daemon.stop_flag,
                &caller.package,
                package,
                version,
                previous,
            );
            cancelled = answer == Decision::Cancel;
            if answer != Decision::Approve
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
        Err(_) if cancelled => return json!({"status":3,"message":"Installation cancelled"}),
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
    daemon.trigger_optimize();
    if published.is_err() {
        return json!({"status":1,"message":"Package enrolled but launcher entry creation failed"});
    }
    json!({"status":0,"package":package,"replacing":replacing})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_user_approval_succeeds() {
        assert_eq!(decision(Some(10)), Decision::Approve);
        assert_eq!(decision(Some(11)), Decision::Cancel);
        for code in [None, Some(0), Some(1), Some(2), Some(127)] {
            assert_eq!(decision(code), Decision::Unavailable);
        }
    }
}
