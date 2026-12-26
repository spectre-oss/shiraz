// SPDX-License-Identifier: GPL-3.0-only
//! Self-healing NixOS / private-loader runtime environment bootstrap matching `nix_env.py`.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::abi::current_machine;
use crate::paths::resolve_non_strict;

/// Packaged tools may themselves be executable wrappers. Let the kernel
/// select their interpreter: passing a script to an ELF loader fails with 127.
pub fn is_script(path: &Path) -> bool {
    use std::io::Read;
    if !path.is_file() {
        return false;
    }
    let mut magic = [0; 2];
    std::fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut magic))
        .is_ok()
        && magic == *b"#!"
}

/// Core runtime shared libraries whose `/nix/store` dirs may be needed after upgrades.
pub const NIX_CORE_LIB_GLOBS: [(&str, &str); 10] = [
    ("*libglvnd*", "libEGL.so.1"),
    ("*libdrm*", "libdrm.so.2"),
    ("*mesa*libgbm*", "libgbm.so.1"),
    ("*wayland*", "libwayland-client.so.0"),
    ("*libxkbcommon*", "libxkbcommon.so.0"),
    ("*dbus*-lib", "libdbus-1.so.3"),
    ("*alsa-lib*", "libasound.so.2"),
    ("*libpulseaudio*", "libpulse.so.0"),
    ("*gcc*-lib", "libstdc++.so.6"),
    ("*libgcc*", "libgcc_s.so.1"),
];

const AARCH64_LOADERS: &[&str] = &["/lib/ld-linux-aarch64.so.1"];
const X86_64_LOADERS: &[&str] = &[
    "/lib64/ld-linux-x86-64.so.2",
    "/lib/x86_64-linux-gnu/ld-linux-x86-64.so.2",
];

static CACHED_NIX_DEFAULTS: OnceLock<BTreeMap<String, String>> = OnceLock::new();

/// Overridable host paths/metadata for deterministic testing of NixOS recovery logic.
#[derive(Debug, Clone)]
pub struct NixHostContext<'a> {
    pub machine: Cow<'a, str>,
    pub proc_maps_path: Cow<'a, Path>,
    pub etc_nixos_path: Cow<'a, Path>,
    pub nix_store_path: Cow<'a, Path>,
    pub opengl_driver_dir: Cow<'a, Path>,
    pub system_sw_lib_dir: Cow<'a, Path>,
    pub egl_vendor_json: Cow<'a, Path>,
    pub stub_ld_override: Option<bool>,
    pub live_loader_override: Option<Option<&'a str>>,
    pub loader_paths_override: Option<&'a [&'a str]>,
}

impl<'a> NixHostContext<'a> {
    pub fn linux_host() -> Self {
        Self {
            machine: Cow::Owned(current_machine()),
            proc_maps_path: Cow::Borrowed(Path::new("/proc/self/maps")),
            etc_nixos_path: Cow::Borrowed(Path::new("/etc/NIXOS")),
            nix_store_path: Cow::Borrowed(Path::new("/nix/store")),
            opengl_driver_dir: Cow::Borrowed(Path::new("/run/opengl-driver/lib")),
            system_sw_lib_dir: Cow::Borrowed(Path::new("/run/current-system/sw/lib")),
            egl_vendor_json: Cow::Borrowed(Path::new(
                "/run/opengl-driver/share/glvnd/egl_vendor.d/50_mesa.json",
            )),
            stub_ld_override: None,
            live_loader_override: None,
            loader_paths_override: None,
        }
    }
}

fn loader_info(machine: &str) -> Option<(&'static str, &'static [&'static str])> {
    match machine {
        "aarch64" | "arm64" => Some(("ld-linux-aarch64.so.1", AARCH64_LOADERS)),
        "x86_64" => Some(("ld-linux-x86-64.so.2", X86_64_LOADERS)),
        _ => None,
    }
}

/// Checks whether the system dynamic linker is NixOS `stub-ld` (or `/etc/NIXOS` without real ld.so).
pub fn is_nixos_stub_ld(ctx: &NixHostContext<'_>) -> bool {
    if let Some(ov) = ctx.stub_ld_override {
        return ov;
    }
    let Some((_, default_paths)) = loader_info(&ctx.machine) else {
        return false;
    };
    let system_paths = ctx.loader_paths_override.unwrap_or(default_paths);
    for &raw in system_paths {
        let p = Path::new(raw);
        if (p.exists() || p.is_symlink())
            && let Ok(resolved) = resolve_non_strict(p)
            && resolved.to_string_lossy().contains("stub-ld")
        {
            return true;
        }
    }
    if !ctx.etc_nixos_path.exists() {
        return false;
    }
    !system_paths.iter().any(|&raw| {
        let p = Path::new(raw);
        p.is_file()
            && resolve_non_strict(p)
                .map(|r| !r.to_string_lossy().contains("stub-ld"))
                .unwrap_or(false)
    })
}

/// Scans `/proc/self/maps` (or `ctx.proc_maps_path`) for the live non-stub dynamic linker.
pub fn live_loader_from_proc_maps(ctx: &NixHostContext<'_>) -> Option<String> {
    if let Some(ov) = ctx.live_loader_override {
        return ov.map(ToOwned::to_owned);
    }
    let (loader_name, _) = loader_info(&ctx.machine)?;
    let contents = std::fs::read_to_string(&ctx.proc_maps_path).ok()?;
    let suffix = format!("/{loader_name}");
    for line in contents.lines() {
        let mapped = match split_proc_maps_path(line) {
            Some(p) => p,
            None => continue,
        };
        if mapped.ends_with(&suffix) && !mapped.contains("stub-ld") && Path::new(mapped).is_file() {
            return Some(mapped.to_owned());
        }
    }
    None
}

fn split_proc_maps_path(line: &str) -> Option<&str> {
    // Equivalent to Python `line.split(None, 5)` -> trimmed field 6
    let mut rest = line.trim_start();
    for _ in 0..5 {
        let idx = rest.find(char::is_whitespace)?;
        rest = rest[idx..].trim_start();
    }
    if rest.is_empty() {
        None
    } else {
        Some(rest.trim())
    }
}

/// Parses `export KEY="VAL"` / `'VAL'` / `VAL` lines from `<root>/bin/_shiraz-env.sh`.
pub fn parse_shiraz_env_script(root: &Path) -> BTreeMap<String, String> {
    let script = root.join("bin").join("_shiraz-env.sh");
    let Ok(contents) = std::fs::read_to_string(&script) else {
        return BTreeMap::new();
    };
    let root_str = root.to_string_lossy();
    let mut parsed = BTreeMap::new();
    for line in contents.lines() {
        if let Some((key, raw_val)) = parse_export_line(line) {
            if raw_val.contains("${") {
                continue;
            }
            parsed.insert(key, raw_val.replace("$ROOT", root_str.as_ref()));
        }
    }
    parsed
}

fn parse_export_line(line: &str) -> Option<(String, String)> {
    let trimmed = line.trim_start();
    let after_export = trimmed.strip_prefix("export")?;
    if !after_export.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = after_export.trim_start();
    let eq_idx = rest.find('=')?;
    let key = &rest[..eq_idx];
    if key.is_empty() {
        return None;
    }
    let mut key_bytes = key.bytes();
    let first = key_bytes.next()?;
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return None;
    }
    if !key_bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }

    let val_part = &rest[eq_idx + 1..];
    let unquoted_fallback = || {
        let end = val_part
            .find(|c: char| c.is_whitespace() || c == '#')
            .unwrap_or(val_part.len());
        &val_part[..end]
    };
    let val = if let Some(inner) = val_part.strip_prefix('"') {
        match inner.find('"') {
            Some(end) => &inner[..end],
            None => unquoted_fallback(),
        }
    } else if let Some(inner) = val_part.strip_prefix('\'') {
        match inner.find('\'') {
            Some(end) => &inner[..end],
            None => unquoted_fallback(),
        }
    } else {
        unquoted_fallback()
    };
    Some((key.to_owned(), val.to_owned()))
}

fn glob_matches(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0usize;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == b'?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

fn add_dir_if_exists(dirs: &mut Vec<String>, seen: &mut HashSet<String>, candidate: &str) {
    if candidate.is_empty() || seen.contains(candidate) {
        return;
    }
    if Path::new(candidate).is_dir() {
        seen.insert(candidate.to_owned());
        dirs.push(candidate.to_owned());
    }
}

/// Discovers deduplicated live Nix library directories for `SHIRAZ_PREPEND_LIBRARY_PATH`.
pub fn discover_live_nix_lib_dirs(
    existing_dirs: &[String],
    loader_path: Option<&str>,
    ctx: &NixHostContext<'_>,
) -> Vec<String> {
    let mut dirs: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    add_dir_if_exists(
        &mut dirs,
        &mut seen,
        &ctx.opengl_driver_dir.to_string_lossy(),
    );
    for d in existing_dirs {
        add_dir_if_exists(&mut dirs, &mut seen, d);
    }
    if let Some(loader) = loader_path
        && let Some(parent) = Path::new(loader).parent()
    {
        add_dir_if_exists(&mut dirs, &mut seen, &parent.to_string_lossy());
    }
    if let Ok(contents) = std::fs::read_to_string(&ctx.proc_maps_path) {
        for line in contents.lines() {
            if let Some(mapped) = split_proc_maps_path(line)
                && mapped.starts_with("/nix/store/")
                && mapped.contains(".so")
                && let Some(parent) = Path::new(mapped).parent()
            {
                add_dir_if_exists(&mut dirs, &mut seen, &parent.to_string_lossy());
            }
        }
    }
    add_dir_if_exists(
        &mut dirs,
        &mut seen,
        &ctx.system_sw_lib_dir.to_string_lossy(),
    );

    if ctx.nix_store_path.is_dir() {
        let mut store_entries: Option<Vec<PathBuf>> = None;
        let arch_hint = ctx.machine.as_ref();
        for &(glob_pat, soname) in &NIX_CORE_LIB_GLOBS {
            if dirs.iter().any(|d| Path::new(d).join(soname).is_file()) {
                continue;
            }
            let entries = store_entries.get_or_insert_with(|| {
                let mut v = Vec::new();
                if let Ok(rd) = std::fs::read_dir(&ctx.nix_store_path) {
                    for entry in rd.flatten() {
                        v.push(entry.path());
                    }
                }
                v.sort();
                v
            });
            let mut matched: Vec<&PathBuf> = entries
                .iter()
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|name| glob_matches(glob_pat, name))
                })
                .collect();
            // Partition: arch_hint in name first, preserving sorted order within each group.
            matched.sort_by_key(|p| {
                let has_arch = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|name| name.contains(arch_hint));
                !has_arch
            });
            for entry in matched {
                let lib_dir = entry.join("lib");
                if lib_dir.join(soname).is_file() {
                    add_dir_if_exists(&mut dirs, &mut seen, &lib_dir.to_string_lossy());
                    break;
                }
            }
        }
    }

    dirs
}

/// Computes NixOS runtime defaults on Linux using the active host context.
pub fn compute_nix_runtime_defaults(root: Option<&Path>) -> BTreeMap<String, String> {
    if !cfg!(target_os = "linux") {
        return BTreeMap::new();
    }
    compute_nix_runtime_defaults_with_context(root, &NixHostContext::linux_host())
}

/// Computes NixOS runtime defaults against an explicit `NixHostContext`.
pub fn compute_nix_runtime_defaults_with_context(
    root: Option<&Path>,
    ctx: &NixHostContext<'_>,
) -> BTreeMap<String, String> {
    let resolved_root = match root {
        Some(r) => r.to_path_buf(),
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
    };
    let script_env = parse_shiraz_env_script(&resolved_root);
    let nixos = is_nixos_stub_ld(ctx);
    if !nixos && !script_env.contains_key("SHIRAZ_RUNTIME_LOADER") {
        return BTreeMap::new();
    }

    let mut defaults = BTreeMap::new();
    let mut loader = live_loader_from_proc_maps(ctx);
    if loader.is_none()
        && let Some(cand) = script_env.get("SHIRAZ_RUNTIME_LOADER")
        && !cand.is_empty()
        && Path::new(cand).is_file()
    {
        loader = Some(cand.clone());
    }
    if loader.is_none()
        && let Some((loader_name, _)) = loader_info(&ctx.machine)
    {
        let bundled = resolved_root.join(".local/lib").join(loader_name);
        if bundled.is_file() {
            loader = Some(bundled.to_string_lossy().into_owned());
        }
    }
    if let Some(ref l) = loader {
        defaults.insert("SHIRAZ_RUNTIME_LOADER".to_owned(), l.clone());
    }

    let raw_prepend = script_env
        .get("SHIRAZ_PREPEND_LIBRARY_PATH")
        .map(String::as_str)
        .unwrap_or("");
    let script_dirs: Vec<String> = raw_prepend
        .split(':')
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    let live_dirs = discover_live_nix_lib_dirs(&script_dirs, loader.as_deref(), ctx);
    if !live_dirs.is_empty() {
        defaults.insert(
            "SHIRAZ_PREPEND_LIBRARY_PATH".to_owned(),
            live_dirs.join(":"),
        );
    }

    let local_lib_nix = resolved_root.join(".local/lib-nix");
    if local_lib_nix.is_dir() {
        defaults.insert(
            "SHIRAZ_LOCAL_LIB_DIR".to_owned(),
            local_lib_nix.to_string_lossy().into_owned(),
        );
    } else if let Some(cand) = script_env.get("SHIRAZ_LOCAL_LIB_DIR")
        && Path::new(cand).is_dir()
    {
        defaults.insert("SHIRAZ_LOCAL_LIB_DIR".to_owned(), cand.clone());
    }

    if ctx.egl_vendor_json.is_file() {
        defaults.insert(
            "__EGL_VENDOR_LIBRARY_FILENAMES".to_owned(),
            ctx.egl_vendor_json.to_string_lossy().into_owned(),
        );
    }
    if let Some(egl_lib) = live_dirs
        .iter()
        .map(|d| Path::new(d).join("libEGL.so.1"))
        .find(|p| p.is_file())
    {
        defaults.insert(
            "SHIRAZ_EGL_LIBRARY".to_owned(),
            egl_lib.to_string_lossy().into_owned(),
        );
    }

    let optional_files = [
        (
            "SHIRAZ_JAVA_TRUST_STORE",
            resolved_root.join(".local/share/shiraz/cacerts.jks"),
        ),
        (
            "FONTCONFIG_FILE",
            resolved_root.join(".local/share/shiraz/fonts.conf"),
        ),
        (
            "ALSA_CONFIG_PATH",
            resolved_root.join(".local/share/alsa/alsa.conf"),
        ),
    ];
    for (key, path) in optional_files {
        if path.is_file() {
            defaults.insert(key.to_owned(), path.to_string_lossy().into_owned());
        }
    }

    let optional_dirs = [
        ("ALSA_CONFIG_DIR", resolved_root.join(".local/share/alsa")),
        (
            "XKB_CONFIG_ROOT",
            resolved_root.join(".local/share/X11/xkb"),
        ),
    ];
    for (key, path) in optional_dirs {
        if path.is_dir() {
            defaults.insert(key.to_owned(), path.to_string_lossy().into_owned());
        }
    }

    defaults.insert("SHIRAZ_FAST_INSPECT".to_owned(), "1".to_owned());
    defaults.insert("SHIRAZ_CACHE_NATIVE_LIBS".to_owned(), "1".to_owned());
    if matches!(ctx.machine.as_ref(), "aarch64" | "arm64") {
        defaults.insert(
            "SHIRAZ_HOST_SDL_RENDER_DRIVER".to_owned(),
            "opengles2".to_owned(),
        );
    }

    defaults
}

/// Populates missing or stale NixOS runtime variables into `env` on Linux.
pub fn ensure_nix_runtime_env(env: &mut BTreeMap<String, String>, root: Option<&Path>) {
    if !cfg!(target_os = "linux") {
        return;
    }
    if root.is_none() {
        let existing_loader = env
            .get("SHIRAZ_RUNTIME_LOADER")
            .map(|s| s.trim())
            .unwrap_or("");
        let loader_valid = !existing_loader.is_empty() && Path::new(existing_loader).is_file();
        let has_prepend = env
            .get("SHIRAZ_PREPEND_LIBRARY_PATH")
            .is_some_and(|s| !s.is_empty());
        if loader_valid && has_prepend {
            return;
        }
        let defaults = CACHED_NIX_DEFAULTS.get_or_init(|| compute_nix_runtime_defaults(None));
        apply_nix_defaults(env, defaults, loader_valid);
    } else {
        ensure_nix_runtime_env_with_context(env, root, &NixHostContext::linux_host());
    }
}

/// Populates missing or stale NixOS runtime variables into `env` using `ctx`.
pub fn ensure_nix_runtime_env_with_context(
    env: &mut BTreeMap<String, String>,
    root: Option<&Path>,
    ctx: &NixHostContext<'_>,
) {
    let existing_loader = env
        .get("SHIRAZ_RUNTIME_LOADER")
        .map(|s| s.trim())
        .unwrap_or("");
    let loader_valid = !existing_loader.is_empty() && Path::new(existing_loader).is_file();
    let has_prepend = env
        .get("SHIRAZ_PREPEND_LIBRARY_PATH")
        .is_some_and(|s| !s.is_empty());
    if loader_valid && has_prepend {
        return;
    }
    let defaults = compute_nix_runtime_defaults_with_context(root, ctx);
    apply_nix_defaults(env, &defaults, loader_valid);
}

fn apply_nix_defaults(
    env: &mut BTreeMap<String, String>,
    defaults: &BTreeMap<String, String>,
    loader_valid: bool,
) {
    if defaults.is_empty() {
        return;
    }
    if !loader_valid && let Some(loader) = defaults.get("SHIRAZ_RUNTIME_LOADER") {
        env.insert("SHIRAZ_RUNTIME_LOADER".to_owned(), loader.clone());
    }
    for (key, value) in defaults {
        if key == "SHIRAZ_RUNTIME_LOADER" {
            continue;
        }
        let missing_or_empty = env.get(key).is_none_or(String::is_empty);
        if missing_or_empty {
            env.insert(key.clone(), value.clone());
        }
    }
}
