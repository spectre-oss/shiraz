// SPDX-License-Identifier: GPL-3.0-only
//! Daemon XDG directories, non-strict path resolution, Darwin socket layout, and embed host checks.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_types::EmbedPaths;

use crate::error::{PlatformError, Result};

fn env_get<'a>(env: &'a BTreeMap<String, String>, key: &str) -> &'a str {
    env.get(key).map(String::as_str).unwrap_or("")
}

fn daemon_home_dir(env: &BTreeMap<String, String>) -> Result<PathBuf> {
    let from_env = env_get(env, "HOME");
    if !from_env.is_empty() && Path::new(from_env).is_absolute() {
        return Ok(PathBuf::from(from_env));
    }
    if from_env.is_empty()
        && let Some(proc_home) = std::env::var_os("HOME").filter(|v| Path::new(v).is_absolute())
    {
        return Ok(PathBuf::from(proc_home));
    }
    Err(PlatformError::MissingHomeDir(
        "HOME is required to resolve daemon XDG directory".to_owned(),
    ))
}

fn daemon_xdg_base(
    env: &BTreeMap<String, String>,
    key: &str,
    default_suffix: &[&str],
) -> Result<PathBuf> {
    let val = env_get(env, key);
    if !val.is_empty() {
        let p = PathBuf::from(val);
        if p.is_absolute() {
            return Ok(p);
        }
    }
    let mut base = daemon_home_dir(env)?;
    for seg in default_suffix {
        base.push(seg);
    }
    Ok(base)
}

fn create_dir_0700(path: &Path) -> Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder
        .create(path)
        .map_err(|err| PlatformError::io(path, err))
}

/// Matches `spectre_daemon.xdg_config_home(env)`.
pub fn xdg_config_home(env: &BTreeMap<String, String>) -> Result<PathBuf> {
    daemon_xdg_base(env, "XDG_CONFIG_HOME", &[".config"])
}

/// Matches `spectre_daemon.xdg_data_home(env)`.
pub fn xdg_data_home(env: &BTreeMap<String, String>) -> Result<PathBuf> {
    daemon_xdg_base(env, "XDG_DATA_HOME", &[".local", "share"])
}

/// Matches `spectre_daemon.xdg_cache_home(env)`.
pub fn xdg_cache_home(env: &BTreeMap<String, String>) -> Result<PathBuf> {
    daemon_xdg_base(env, "XDG_CACHE_HOME", &[".cache"])
}

/// Persistent per-user state, including launch logs.
pub fn xdg_state_home(env: &BTreeMap<String, String>) -> Result<PathBuf> {
    daemon_xdg_base(env, "XDG_STATE_HOME", &[".local", "state"])
}

/// Matches `spectre_daemon.xdg_runtime_dir(env)`.
pub fn xdg_runtime_dir(env: &BTreeMap<String, String>) -> Result<PathBuf> {
    let val = env_get(env, "XDG_RUNTIME_DIR");
    if !val.is_empty() {
        let p = PathBuf::from(val);
        if p.is_absolute() {
            return Ok(p);
        }
    }
    let uid = current_uid();
    let fallback = std::env::temp_dir().join(format!("shiraz-rt-{uid}"));
    create_dir_0700(&fallback)?;
    Ok(fallback)
}

/// Matches `spectre_daemon.default_registry_dir(env)`.
pub fn default_registry_dir(env: &BTreeMap<String, String>) -> Result<PathBuf> {
    Ok(xdg_data_home(env)?.join("shiraz").join("registry"))
}

/// Matches `spectre_daemon.runtime_dir(env)`.
pub fn runtime_dir(env: &BTreeMap<String, String>) -> Result<PathBuf> {
    let dir = xdg_runtime_dir(env)?.join("shiraz");
    create_dir_0700(&dir)?;
    Ok(dir)
}

/// Matches `spectre_daemon.control_socket_path(env)`.
pub fn control_socket_path(env: &BTreeMap<String, String>) -> Result<PathBuf> {
    Ok(runtime_dir(env)?.join("control.sock"))
}

/// Matches `spectre_daemon.status_json_path(env)`.
pub fn status_json_path(env: &BTreeMap<String, String>) -> Result<PathBuf> {
    Ok(runtime_dir(env)?.join("status.json"))
}

pub(crate) fn current_uid() -> u32 {
    #[cfg(unix)]
    {
        rustix::process::getuid().as_raw()
    }
    #[cfg(not(unix))]
    {
        0
    }
}

/// Resolves `path` using Python `pathlib.Path.resolve(strict=False)` (`posixpath.realpath`)
/// left-to-right component resolution: canonicalizes existing prefixes and symlinks as they
/// are traversed, detects symlink loops, and collapses `.` / `..` cleanly across both existing
/// canonical directories and non-existent suffixes.
#[cfg(unix)]
pub fn resolve_non_strict(path: &Path) -> Result<PathBuf> {
    use std::collections::HashMap;
    use std::ffi::{OsStr, OsString};
    use std::os::unix::ffi::OsStrExt;

    enum StackItem {
        Part(OsString),
        SymlinkDone(PathBuf),
    }

    let raw = path.as_os_str().as_bytes();
    let mut resolved = if raw.starts_with(b"/") {
        PathBuf::from("/")
    } else {
        std::env::current_dir().map_err(|err| PlatformError::io(path, err))?
    };

    let mut rest: Vec<StackItem> = raw
        .split(|&b| b == b'/')
        .rev()
        .map(|seg| StackItem::Part(OsStr::from_bytes(seg).to_os_string()))
        .collect();
    let mut seen: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();

    while let Some(item) = rest.pop() {
        match item {
            StackItem::SymlinkDone(link_path) => {
                seen.insert(link_path, Some(resolved.clone()));
            }
            StackItem::Part(name) => {
                let bytes = name.as_bytes();
                if bytes.is_empty() || bytes == b"." {
                    continue;
                }
                if bytes == b".." {
                    resolved.pop();
                    continue;
                }
                let newpath = resolved.join(&name);
                match std::fs::symlink_metadata(&newpath) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        if let Some(cached) = seen.get(&newpath) {
                            match cached {
                                Some(target_resolved) => {
                                    resolved = target_resolved.clone();
                                    continue;
                                }
                                None => {
                                    resolved = newpath;
                                    continue;
                                }
                            }
                        }
                        match std::fs::read_link(&newpath) {
                            Ok(target) => {
                                let target_bytes = target.as_os_str().as_bytes();
                                if target_bytes.starts_with(b"/") {
                                    resolved = PathBuf::from("/");
                                }
                                seen.insert(newpath.clone(), None);
                                rest.push(StackItem::SymlinkDone(newpath));
                                for seg in target_bytes.split(|&b| b == b'/').rev() {
                                    rest.push(StackItem::Part(
                                        OsStr::from_bytes(seg).to_os_string(),
                                    ));
                                }
                            }
                            Err(_) => {
                                resolved = newpath;
                            }
                        }
                    }
                    Ok(_) | Err(_) => {
                        resolved = newpath;
                    }
                }
            }
        }
    }

    Ok(resolved)
}

#[cfg(not(unix))]
pub fn resolve_non_strict(path: &Path) -> Result<PathBuf> {
    use std::path::Component;
    let mut out = if path.is_absolute() {
        PathBuf::new()
    } else {
        std::env::current_dir().map_err(|err| PlatformError::io(path, err))?
    };

    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(seg) => {
                out.push(seg);
                if out.exists()
                    && let Ok(canon) = std::fs::canonicalize(&out)
                {
                    out = canon;
                }
            }
        }
    }
    Ok(out)
}

/// Matches `host_layout.darwin_socket_directory(root)` for the active UID.
pub fn darwin_socket_directory(root: &Path) -> Result<PathBuf> {
    darwin_socket_directory_with_uid(root, current_uid())
}

/// Deterministic `host_layout.darwin_socket_directory(root)` with explicit UID.
pub fn darwin_socket_directory_with_uid(root: &Path, uid: u32) -> Result<PathBuf> {
    let resolved = resolve_non_strict(root)?;
    let preferred = resolved.join(".local").join("sockets");
    let byte_len = path_byte_len(&preferred);
    if byte_len + 1 + 32 < 104 {
        return Ok(preferred);
    }
    let mut hasher = Sha256Hasher::new();
    hasher.update(path_bytes(&resolved));
    let digest = hasher.finalize();
    let hex = format!(
        "{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7]
    );
    Ok(PathBuf::from("/tmp").join(format!("shiraz-local-{uid}-{hex}")))
}

fn path_bytes(path: &Path) -> &[u8] {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes()
    }
    #[cfg(not(unix))]
    {
        path.to_string_lossy().as_bytes()
    }
}

fn path_byte_len(path: &Path) -> usize {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().len()
    }
    #[cfg(not(unix))]
    {
        path.to_string_lossy().len()
    }
}

/// Host filesystem validation of `EmbedPaths` matching `launch_settings.py:28-48`.
pub fn validate_embed_paths_host(embed: &EmbedPaths) -> Result<()> {
    embed.validate()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let input_path = Path::new(&embed.input);
        let frame_path = Path::new(&embed.frame);
        let parent = input_path.parent().ok_or_else(|| {
            PlatformError::InvalidEmbedHostPath(
                "Embed paths must be distinct files in one directory".to_owned(),
            )
        })?;
        let dir_meta = std::fs::symlink_metadata(parent).map_err(|_| {
            PlatformError::InvalidEmbedHostPath("Embed paths must exist".to_owned())
        })?;
        let input_meta = std::fs::symlink_metadata(input_path).map_err(|_| {
            PlatformError::InvalidEmbedHostPath("Embed paths must exist".to_owned())
        })?;
        let frame_meta = std::fs::symlink_metadata(frame_path).map_err(|_| {
            PlatformError::InvalidEmbedHostPath("Embed paths must exist".to_owned())
        })?;

        let uid = current_uid();
        let canonical_parent = std::fs::canonicalize(parent).map_err(|_| {
            PlatformError::InvalidEmbedHostPath(
                "Embed directory must be a private real directory".to_owned(),
            )
        })?;
        if !dir_meta.is_dir()
            || dir_meta.uid() != uid
            || (dir_meta.mode() & 0o7777) != 0o700
            || canonical_parent != parent
        {
            return Err(PlatformError::InvalidEmbedHostPath(
                "Embed directory must be a private real directory".to_owned(),
            ));
        }

        for file_meta in [input_meta, frame_meta] {
            if !file_meta.is_file()
                || file_meta.uid() != uid
                || (file_meta.mode() & 0o077) != 0
                || file_meta.nlink() != 1
            {
                return Err(PlatformError::InvalidEmbedHostPath(
                    "Embed files must be private regular files".to_owned(),
                ));
            }
        }
    }
    Ok(())
}
