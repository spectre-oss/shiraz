// SPDX-License-Identifier: GPL-3.0-only
//! Cross-platform host OS directories, binary/library naming, daemon XDG paths, and embed checks.

use std::collections::BTreeMap;
use std::path::PathBuf;

use shiraz_types::{HostOs, PackageName};

use crate::error::{PlatformError, Result};
pub use crate::paths_host::{
    control_socket_path, darwin_socket_directory, darwin_socket_directory_with_uid,
    default_registry_dir, resolve_non_strict, runtime_dir, status_json_path,
    validate_embed_paths_host, xdg_cache_home, xdg_config_home, xdg_data_home, xdg_runtime_dir,
    xdg_state_home,
};

/// Captures a snapshot of the current process environment.
pub fn current_env() -> BTreeMap<String, String> {
    std::env::vars().collect()
}

/// The single media socket a confined app may see. Never follow a symlink,
/// substitute a different remote, or expose the surrounding runtime directory.
pub fn pipewire_socket(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        use std::path::Path;
        let dir = env
            .get("PIPEWIRE_RUNTIME_DIR")
            .filter(|s| !s.is_empty())
            .or_else(|| env.get("XDG_RUNTIME_DIR"))
            .map(Path::new)
            .filter(|path| path.is_absolute())?;
        let remote = env
            .get("PIPEWIRE_REMOTE")
            .filter(|s| !s.is_empty())
            .map(String::as_str)
            .unwrap_or("pipewire-0");
        let sock = dir.join(remote);
        let suffix = sock.file_name()?.to_str()?.strip_prefix("pipewire-")?;
        if sock.parent() != Some(dir)
            || suffix.is_empty()
            || !suffix
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        {
            return None;
        }
        sock.symlink_metadata()
            .ok()?
            .file_type()
            .is_socket()
            .then_some(sock)
    }
    #[cfg(not(unix))]
    {
        let _ = env;
        None
    }
}

fn validate_stem(stem: &str) -> Result<()> {
    if stem.is_empty() || stem.contains('/') || stem.contains('\\') {
        return Err(PlatformError::InvalidStem(stem.to_owned()));
    }
    Ok(())
}

/// Returns the runtime JNI library filename (`lib<stem>.so` on Linux/Darwin, `<stem>.dll` on Windows).
pub fn shared_library_name(stem: &str, os: HostOs) -> Result<String> {
    validate_stem(stem)?;
    Ok(match os {
        HostOs::Windows => format!("{stem}.dll"),
        HostOs::Linux | HostOs::Darwin => format!("lib{stem}.so"),
    })
}

/// Returns the native host OS dynamic library name (`.so` / `.dylib` / `.dll`).
pub fn host_shared_library_name(stem: &str, os: HostOs) -> Result<String> {
    validate_stem(stem)?;
    Ok(match os {
        HostOs::Darwin => format!("lib{stem}.dylib"),
        HostOs::Windows => format!("{stem}.dll"),
        HostOs::Linux => format!("lib{stem}.so"),
    })
}

/// Returns the native executable filename (`<stem>.exe` on Windows).
pub fn executable_name(stem: &str, os: HostOs) -> Result<String> {
    validate_stem(stem)?;
    if os == HostOs::Windows {
        let bytes = stem.as_bytes();
        if bytes.len() >= 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".exe") {
            return Ok(stem.to_owned());
        }
        return Ok(format!("{stem}.exe"));
    }
    Ok(stem.to_owned())
}

/// Checks whether `raw` is an absolute path according to `os` (`PurePosixPath` / `PureWindowsPath`).
pub fn is_os_absolute(os: HostOs, raw: &str) -> bool {
    if raw.is_empty() {
        return false;
    }
    match os {
        HostOs::Linux | HostOs::Darwin => raw.starts_with('/'),
        HostOs::Windows => is_windows_absolute(raw),
    }
}

fn is_windows_absolute(raw: &str) -> bool {
    let normalized: String = raw
        .chars()
        .map(|c| if c == '/' { '\\' } else { c })
        .collect();
    let bytes = normalized.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\' {
        return true;
    }
    if let Some(rest) = normalized.strip_prefix("\\\\") {
        // UNC paths: \\server\share... (rejects \\server without share, \\\, etc.)
        let mut parts = rest.split('\\');
        let server = parts.next().unwrap_or("");
        let share = parts.next().unwrap_or("");
        return !server.is_empty() && !share.is_empty();
    }
    false
}

fn normalize_posix_base(base: &str) -> String {
    if base == "//" || (base.starts_with("//") && !base.starts_with("///")) {
        let trimmed = base.trim_end_matches('/');
        if trimmed.is_empty() {
            "//".to_owned()
        } else {
            collapse_posix_slashes(base)
        }
    } else {
        collapse_posix_slashes(base)
    }
}

fn collapse_posix_slashes(raw: &str) -> String {
    if raw == "/" {
        return "/".to_owned();
    }
    let keep_double = raw.starts_with("//") && !raw.starts_with("///");
    let rest = if keep_double { &raw[2..] } else { raw };
    let mut out = String::with_capacity(raw.len());
    if keep_double {
        out.push_str("//");
    }
    let mut prev_slash = keep_double;
    for ch in rest.chars() {
        if ch == '/' {
            if !prev_slash {
                out.push('/');
            }
            prev_slash = true;
        } else {
            out.push(ch);
            prev_slash = false;
        }
    }
    if out.len() > 1 && !(keep_double && out == "//") {
        while out.ends_with('/') && !(keep_double && out == "//") && out != "/" {
            out.pop();
        }
    }
    out
}

fn normalize_windows_base(base: &str) -> String {
    let mut out = String::with_capacity(base.len());
    let mut chars = base.chars().peekable();
    let is_unc = (base.starts_with("\\\\") || base.starts_with("//"))
        && !base.starts_with("\\\\\\")
        && !base.starts_with("///");
    if is_unc {
        out.push_str("\\\\");
        chars.next();
        chars.next();
    }
    let mut prev_sep = is_unc;
    for ch in chars {
        let c = if ch == '/' { '\\' } else { ch };
        if c == '\\' {
            if !prev_sep {
                out.push('\\');
            }
            prev_sep = true;
        } else {
            out.push(c);
            prev_sep = false;
        }
    }
    let bytes = out.as_bytes();
    let is_drive_root =
        bytes.len() == 3 && bytes[0].is_ascii_alphabetic() && &bytes[1..3] == b":\\";
    if !is_drive_root && !(is_unc && out == "\\\\") {
        while out.ends_with('\\') {
            out.pop();
        }
    }
    out
}

/// Joins `base` and `segments` using `PurePosixPath` or `PureWindowsPath` semantics.
pub fn join_os_path(os: HostOs, base: &str, segments: &[&str]) -> String {
    match os {
        HostOs::Linux | HostOs::Darwin => {
            let mut out = normalize_posix_base(base);
            for seg in segments {
                let clean = seg.trim_matches('/');
                if clean.is_empty() {
                    continue;
                }
                if !out.ends_with('/') {
                    out.push('/');
                }
                out.push_str(clean);
            }
            out
        }
        HostOs::Windows => {
            let mut out = normalize_windows_base(base);
            for seg in segments {
                let clean = seg.trim_matches(|c| c == '/' || c == '\\');
                if clean.is_empty() {
                    continue;
                }
                if !out.ends_with('\\') {
                    out.push('\\');
                }
                for ch in clean.chars() {
                    out.push(if ch == '/' { '\\' } else { ch });
                }
            }
            out
        }
    }
}

fn env_get<'a>(env: &'a BTreeMap<String, String>, key: &str) -> &'a str {
    env.get(key).map(String::as_str).unwrap_or("")
}

fn os_home(env: &BTreeMap<String, String>, os: HostOs) -> Result<String> {
    if os == HostOs::Windows {
        for key in ["USERPROFILE", "HOME"] {
            let val = env_get(env, key);
            if is_os_absolute(os, val) {
                return Ok(normalize_windows_base(val));
            }
        }
        let drive = env_get(env, "HOMEDRIVE");
        let path = env_get(env, "HOMEPATH");
        if !drive.is_empty() && !path.is_empty() {
            let combined = format!("{drive}{path}");
            if is_os_absolute(os, &combined) {
                return Ok(normalize_windows_base(&combined));
            }
        }
        return Err(PlatformError::MissingHomeDir(
            "An absolute USERPROFILE or LOCALAPPDATA directory is required on Windows".to_owned(),
        ));
    }
    let home = env_get(env, "HOME");
    if !is_os_absolute(os, home) {
        return Err(PlatformError::MissingHomeDir(
            "An absolute HOME or XDG base directory is required".to_owned(),
        ));
    }
    Ok(normalize_posix_base(home))
}

fn xdg_override(env: &BTreeMap<String, String>, xdg_key: &str, os: HostOs) -> Option<String> {
    let host_key = format!("SHIRAZ_HOST_{xdg_key}");
    for key in [host_key.as_str(), xdg_key] {
        let val = env_get(env, key);
        if is_os_absolute(os, val) {
            return Some(match os {
                HostOs::Windows => normalize_windows_base(val),
                HostOs::Linux | HostOs::Darwin => normalize_posix_base(val),
            });
        }
    }
    None
}

/// Returns the persistent Shiraz application data root for `os`.
pub fn data_home(env: &BTreeMap<String, String>, os: HostOs) -> Result<String> {
    if let Some(ov) = xdg_override(env, "XDG_DATA_HOME", os) {
        return Ok(join_os_path(os, &ov, &["shiraz"]));
    }
    match os {
        HostOs::Darwin => {
            let home = os_home(env, os)?;
            Ok(join_os_path(
                os,
                &home,
                &["Library", "Application Support", "Shiraz"],
            ))
        }
        HostOs::Windows => {
            let local = env_get(env, "LOCALAPPDATA");
            if is_os_absolute(os, local) {
                Ok(join_os_path(os, local, &["Shiraz"]))
            } else {
                let home = os_home(env, os)?;
                Ok(join_os_path(os, &home, &["AppData", "Local", "Shiraz"]))
            }
        }
        HostOs::Linux => {
            let home = os_home(env, os)?;
            Ok(join_os_path(os, &home, &[".local", "share", "shiraz"]))
        }
    }
}

/// Returns the Shiraz cache root for `os`.
pub fn cache_home(env: &BTreeMap<String, String>, os: HostOs) -> Result<String> {
    if let Some(ov) = xdg_override(env, "XDG_CACHE_HOME", os) {
        return Ok(join_os_path(os, &ov, &["shiraz"]));
    }
    match os {
        HostOs::Darwin => {
            let home = os_home(env, os)?;
            Ok(join_os_path(os, &home, &["Library", "Caches", "Shiraz"]))
        }
        HostOs::Windows => {
            let local = env_get(env, "LOCALAPPDATA");
            if is_os_absolute(os, local) {
                Ok(join_os_path(os, local, &["Shiraz", "Cache"]))
            } else {
                let home = os_home(env, os)?;
                Ok(join_os_path(
                    os,
                    &home,
                    &["AppData", "Local", "Shiraz", "Cache"],
                ))
            }
        }
        HostOs::Linux => {
            let home = os_home(env, os)?;
            Ok(join_os_path(os, &home, &[".cache", "shiraz"]))
        }
    }
}

/// Returns the Shiraz configuration root for `os`.
pub fn config_home(env: &BTreeMap<String, String>, os: HostOs) -> Result<String> {
    if let Some(ov) = xdg_override(env, "XDG_CONFIG_HOME", os) {
        return Ok(join_os_path(os, &ov, &["shiraz"]));
    }
    match os {
        HostOs::Darwin => {
            let home = os_home(env, os)?;
            Ok(join_os_path(
                os,
                &home,
                &["Library", "Application Support", "Shiraz", "Config"],
            ))
        }
        HostOs::Windows => {
            let roaming = env_get(env, "APPDATA");
            if is_os_absolute(os, roaming) {
                Ok(join_os_path(os, roaming, &["Shiraz"]))
            } else {
                let home = os_home(env, os)?;
                Ok(join_os_path(os, &home, &["AppData", "Roaming", "Shiraz"]))
            }
        }
        HostOs::Linux => {
            let home = os_home(env, os)?;
            Ok(join_os_path(os, &home, &[".config", "shiraz"]))
        }
    }
}

/// Returns the Shiraz state/audit root for `os`.
pub fn state_home(env: &BTreeMap<String, String>, os: HostOs) -> Result<String> {
    if let Some(ov) = xdg_override(env, "XDG_STATE_HOME", os) {
        return Ok(join_os_path(os, &ov, &["shiraz"]));
    }
    match os {
        HostOs::Darwin => {
            let home = os_home(env, os)?;
            Ok(join_os_path(
                os,
                &home,
                &["Library", "Application Support", "Shiraz", "State"],
            ))
        }
        HostOs::Windows => {
            let local = env_get(env, "LOCALAPPDATA");
            if is_os_absolute(os, local) {
                Ok(join_os_path(os, local, &["Shiraz", "State"]))
            } else {
                let home = os_home(env, os)?;
                Ok(join_os_path(
                    os,
                    &home,
                    &["AppData", "Local", "Shiraz", "State"],
                ))
            }
        }
        HostOs::Linux => {
            let home = os_home(env, os)?;
            Ok(join_os_path(os, &home, &[".local", "state", "shiraz"]))
        }
    }
}

/// Returns per-APK persistent data directory on `os`.
pub fn app_data_dir(
    package: &PackageName,
    env: &BTreeMap<String, String>,
    os: HostOs,
) -> Result<String> {
    let base = data_home(env, os)?;
    Ok(join_os_path(os, &base, &[package.as_str()]))
}

/// Returns per-APK cache directory on `os`.
pub fn app_cache_dir(
    package: &PackageName,
    env: &BTreeMap<String, String>,
    os: HostOs,
) -> Result<String> {
    let base = cache_home(env, os)?;
    Ok(join_os_path(os, &base, &[package.as_str()]))
}

/// Converts a pure OS path string returned by this module to a concrete `PathBuf`.
pub fn host_path(pure: &str) -> PathBuf {
    PathBuf::from(pure)
}
