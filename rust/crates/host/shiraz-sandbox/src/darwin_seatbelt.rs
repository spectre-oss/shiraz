// SPDX-License-Identifier: GPL-3.0-only
//! macOS Seatbelt (SBPL v1) profile, App Sandbox entitlements, and `sandbox-exec` wrapper.

use std::collections::BTreeMap;

use shiraz_types::SandboxPolicy;

use crate::error::{Result, SandboxError};
use crate::policy::dedup_preserve_order;

const FIXED_SEATBELT_READ_SUBPATHS: [&str; 12] = [
    "/System",
    "/usr/lib",
    "/usr/share",
    "/Library/Fonts",
    "/Library/Keychains",
    "/Library/Preferences",
    "/Library/Security",
    "/private/var/db/dyld",
    "/private/var/db/mds",
    "/private/var/db/crls",
    "/private/var/db/timezone",
    "/dev",
];

fn has_control_chars(s: &str) -> bool {
    s.bytes().any(|b| b <= 0x1F || b == 0x7F)
}

/// Escapes `\` and `"` in SBPL string literals and rejects ASCII control characters.
pub fn escape_sbpl(value: &str) -> Result<String> {
    if has_control_chars(value) {
        return Err(SandboxError::InvalidArgument(format!(
            "Control characters are not permitted in SBPL paths: {value:?}"
        )));
    }
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    Ok(out)
}

/// Generates a macOS Seatbelt (SBPL v1) profile matching `sandbox.py:build_macos_seatbelt_profile`.
pub fn build_macos_seatbelt_profile(policy: &SandboxPolicy) -> Result<String> {
    let mut lines: Vec<String> = vec![
        "(version 1)".to_owned(),
        format!(
            ";; Shiraz per-app Seatbelt isolation profile for {}",
            policy.package_name
        ),
        "(deny default)".to_owned(),
        "(import \"bsd.sb\")".to_owned(),
        "(allow process-exec)".to_owned(),
        "(allow process-fork)".to_owned(),
        "(allow signal (target self))".to_owned(),
        "(allow mach-lookup)".to_owned(),
        "(allow iokit-open)".to_owned(),
        // Permit AVCaptureDevice camera inventory discovery; NativeCapture.cameraOpen still
        // enforces Android CAMERA permission and macOS TCC host consent.
        "(allow device-camera)".to_owned(),
        "(allow ipc-posix-shm)".to_owned(),
        "(allow sysctl-read)".to_owned(),
        "(allow file-read-metadata)".to_owned(),
        "(allow file-read*".to_owned(),
    ];
    for subpath in FIXED_SEATBELT_READ_SUBPATHS {
        lines.push(format!("  (subpath \"{subpath}\")"));
    }
    for path in dedup_preserve_order(policy.read_only_paths.iter().cloned()) {
        lines.push(format!("  (subpath \"{}\")", escape_sbpl(&path)?));
    }
    lines.push(")".to_owned());

    let mut rw_raw = Vec::with_capacity(2 + policy.extra_read_write_paths.len());
    rw_raw.push(policy.data_dir.clone());
    rw_raw.push(policy.cache_dir.clone());
    rw_raw.extend(policy.extra_read_write_paths.iter().cloned());
    let rw_paths = dedup_preserve_order(rw_raw);

    lines.push("(allow file-read* file-write*".to_owned());
    for path in &rw_paths {
        lines.push(format!("  (subpath \"{}\")", escape_sbpl(path)?));
    }
    lines.extend([
        "  (literal \"/dev/null\")".to_owned(),
        "  (literal \"/dev/zero\")".to_owned(),
        "  (literal \"/dev/dtracehelper\")".to_owned(),
        "  (subpath \"/dev/fd\")".to_owned(),
        "  (subpath \"/private/tmp\")".to_owned(),
        "  (subpath \"/tmp\")".to_owned(),
        ")".to_owned(),
    ]);
    lines.push("(allow file-issue-extension".to_owned());
    for path in &rw_paths {
        lines.push(format!("  (subpath \"{}\")", escape_sbpl(path)?));
    }
    lines.push(")".to_owned());
    if !policy.read_only_paths.is_empty() {
        lines.push("(allow file-issue-extension".to_owned());
        lines.push("  (require-all".to_owned());
        lines.push("    (extension-class \"com.apple.app-sandbox.read\")".to_owned());
        lines.push("    (require-any".to_owned());
        for path in dedup_preserve_order(policy.read_only_paths.iter().cloned()) {
            lines.push(format!("      (subpath \"{}\")", escape_sbpl(&path)?));
        }
        lines.push("    )))".to_owned());
    }

    if policy.allow_jit {
        lines.push("(allow process-info-codesignature)".to_owned());
    }
    if policy.allow_network {
        lines.push("(allow network-outbound network-inbound network-bind)".to_owned());
    } else {
        lines.push("(deny network*)".to_owned());
    }

    let mut out = lines.join("\n");
    out.push('\n');
    Ok(out)
}

/// Builds macOS App Sandbox + Hardened Runtime entitlements dictionary.
pub fn build_macos_entitlements(
    policy: &SandboxPolicy,
    disable_library_validation: bool,
) -> BTreeMap<String, bool> {
    let mut entitlements = BTreeMap::new();
    entitlements.insert("com.apple.security.app-sandbox".to_owned(), true);
    entitlements.insert(
        "com.apple.security.files.user-selected.read-write".to_owned(),
        true,
    );
    if policy.allow_jit {
        entitlements.insert("com.apple.security.cs.allow-jit".to_owned(), true);
    }
    if policy.allow_network {
        entitlements.insert("com.apple.security.network.client".to_owned(), true);
    }
    if disable_library_validation {
        entitlements.insert(
            "com.apple.security.cs.disable-library-validation".to_owned(),
            true,
        );
    }
    entitlements
}

/// Wraps an argv slice with `/usr/bin/sandbox-exec -f <profile>`.
pub fn wrap_macos_seatbelt_command(command: &[String], profile_path: &str) -> Result<Vec<String>> {
    if command.is_empty() {
        return Err(SandboxError::InvalidArgument(
            "Command must not be empty".to_owned(),
        ));
    }
    if profile_path.is_empty() || has_control_chars(profile_path) {
        return Err(SandboxError::InvalidArgument(format!(
            "Invalid Seatbelt profile path: {profile_path:?}"
        )));
    }
    let mut wrapped = Vec::with_capacity(3 + command.len());
    wrapped.push("/usr/bin/sandbox-exec".to_owned());
    wrapped.push("-f".to_owned());
    wrapped.push(profile_path.to_owned());
    wrapped.extend(command.iter().cloned());
    Ok(wrapped)
}
