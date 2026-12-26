// SPDX-License-Identifier: GPL-3.0-only
//! Native `SHIRAZ01` AppImage launcher replacing `packaging/app_run.cpp`.

mod host_mesa;
mod offline;
mod overlay;

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use shiraz_desktop::{DesktopInstallOptions, install::install_packaged_app};
use shiraz_platform::abi::{HostOs, current_machine, host_page_size, native_abi};
use shiraz_platform::lock::{atomic_write_private, ensure_private_dir};
use shiraz_platform::paths::resolve_non_strict;
use shiraz_sandbox::linux_landlock::landlock_abi_version;
use shiraz_sandbox::linux_namespaces::probe_user_namespaces;
use shiraz_sandbox::resolve_sandbox_backend;

use crate::overlay::{ShirazFooter, inspect_footer};

#[cfg(target_arch = "aarch64")]
mod arch {
    pub const HOST_LOADER: &str = "ld-linux-aarch64.so.1";
    pub const SYSTEM_LOADER: &str = "/lib/ld-linux-aarch64.so.1";
    pub const MULTIARCH: &str = "aarch64-linux-gnu";
    pub const ART_ISA: &str = "arm64";
}

#[cfg(target_arch = "x86_64")]
mod arch {
    pub const HOST_LOADER: &str = "ld-linux-x86-64.so.2";
    pub const SYSTEM_LOADER: &str = "/lib64/ld-linux-x86-64.so.2";
    pub const MULTIARCH: &str = "x86_64-linux-gnu";
    pub const ART_ISA: &str = "x86_64";
}

const BOOT_JARS: [&str; 5] = [
    "core-oj-hostdex.jar",
    "core-libart-hostdex.jar",
    "okhttp-hostdex.jar",
    "bouncycastle-hostdex.jar",
    "wolfssljni-hostdex.jar",
];

const LINUX_RO_SYSTEM_PATHS: [&str; 9] = [
    "/usr", "/lib", "/lib64", "/bin", "/etc", "/proc", "/sys", "/dev", "/nix",
];

const HELP_TEXT: &str = "\
Usage: AppRun [--width N] [--height N] [--frames N]
              [--snapshot /absolute/new.ppm] [--data-dir /absolute/directory]
              [--appdir /absolute/AppDir]
              [--sandbox | --no-sandbox] [--no-internet]
              [--version] [--launcher-version] [--diagnose] [--json] [--help]
       AppRun install  (extract runtime and register a per-user desktop launcher)
Runs this packaged APK using standalone ART and Shiraz.
Linux Landlock filesystem sandboxing is enabled by default outside Flatpak;
pass --no-sandbox to opt out. --no-internet blocks direct network sockets and
requires sandboxing (cannot be combined with --no-sandbox).
Default display: 720x1280. SHIRAZ_ART_MODE=jit (default), aot, or interpreter.
SHIRAZ_ART_HEAP_MB: Java heap cap in MiB, 128..512 (default 512).
SHIRAZ_ART_INIT_HEAP_MB: optional initial Java heap in MiB, 16..heap cap.
SHIRAZ_SANDBOX_NAMESPACES=1 enables user/UTS/IPC (+net under --no-internet) namespaces.
App data lives under XDG_DATA_HOME/shiraz-apps/<package>. Temporary files use
XDG_CACHE_HOME and logs use XDG_STATE_HOME/shiraz-apps/<package>/runs.
Use an external timeout command for a wall-clock limit. This experimental runtime does not promise full APK compatibility.
";

#[derive(Debug, Clone, Default)]
struct CliOptions {
    help: bool,
    version: bool,
    diagnose: bool,
    json: bool,
    install: bool,
    no_internet: bool,
    no_sandbox: bool,
    explicit_sandbox: bool,
    width: u32,
    height: u32,
    frames: i32,
    snapshot: String,
    data_dir: Option<PathBuf>,
    appdir: Option<PathBuf>,
}

#[derive(Debug, Clone)]
struct LaunchFacts {
    package: String,
    application: String,
    activity: String,
    sha256: String,
    version: String,
    aot: bool,
    native: bool,
    digitalis: bool,
}

#[derive(Debug, Clone, Serialize)]
struct DiagnosticPaths {
    pipewire_socket: Option<String>,
    alsa_config_dir: Option<String>,
    alsa_config_path: Option<String>,
    alsa_plugin_dir: Option<String>,
    spa_plugin_dir: Option<String>,
    pipewire_module_dir: Option<String>,
    pipewire_config_dir: Option<String>,
    xkb_config_root: Option<String>,
    mesa_egl_vendor: Option<String>,
    fonts_conf: Option<String>,
    font_dir: Option<String>,
    platform_egl: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct DiagnosticReport {
    appdir: String,
    packaged_layout: bool,
    container: String,
    launch_properties_present: bool,
    package: Option<String>,
    version: Option<String>,
    art_mode: String,
    packaged_aot: bool,
    runtime_base_aot: bool,
    arm64_bridge: String,
    sandbox_backend: String,
    sandbox_policy: String,
    landlock_abi: i32,
    user_namespaces_available: bool,
    network_policy: String,
    host_abi: String,
    host_machine: String,
    page_size_bytes: usize,
    overlay_source: Option<String>,
    overlay_status: String,
    overlay_footer: Option<ShirazFooter>,
    heap_cap_mib: u32,
    initial_heap_mib: Option<u32>,
    data_dir: Option<String>,
    cache_dir: Option<String>,
    log_dir: Option<String>,
    paths: DiagnosticPaths,
}

fn read_limited_text(path: &Path, limit: usize) -> Result<String, String> {
    let file =
        fs::File::open(path).map_err(|err| format!("Cannot read {}: {err}", path.display()))?;
    let mut buf = Vec::new();
    let max_read = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
    file.take(max_read)
        .read_to_end(&mut buf)
        .map_err(|err| format!("Cannot finish reading {}: {err}", path.display()))?;
    if buf.len() > limit {
        return Err(format!("File exceeds launcher limit: {}", path.display()));
    }
    if buf.contains(&0) {
        return Err("NUL in launcher metadata".to_owned());
    }
    String::from_utf8(buf).map_err(|err| format!("Invalid UTF-8 in {}: {err}", path.display()))
}

fn is_valid_component(value: &str) -> bool {
    if value.is_empty() || value.len() > 1024 {
        return false;
    }
    for segment in value.split('.') {
        let mut chars = segment.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        if !(first.is_ascii_alphabetic() || first == '_' || first == '$') {
            return false;
        }
        if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$') {
            return false;
        }
    }
    true
}

fn is_valid_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn is_valid_version(value: &str) -> bool {
    let mut parts = value.split('.');
    match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(a), Some(b), Some(c), None) => [a, b, c]
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|ch| ch.is_ascii_digit())),
        _ => false,
    }
}

fn parse_bool_prop(values: &BTreeMap<String, String>, key: &str) -> Result<bool, String> {
    match values.get(key).map(String::as_str).unwrap_or("false") {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("Invalid packaged {key} mode")),
    }
}

fn parse_launch_properties(text: &str) -> Result<LaunchFacts, String> {
    if text.len() > 16_384 {
        return Err("launch.properties exceeds 16384 byte limit".to_owned());
    }
    if text.contains('\0') {
        return Err("NUL in launcher metadata".to_owned());
    }
    let mut values = BTreeMap::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            continue;
        }
        let Some((key, val)) = line.split_once('=') else {
            return Err("Malformed launch.properties".to_owned());
        };
        if values.insert(key.to_owned(), val.to_owned()).is_some() {
            return Err("Malformed launch.properties".to_owned());
        }
    }
    for key in ["package", "application", "activity", "sha256", "version"] {
        if !values.contains_key(key) {
            return Err(format!("Missing launch property: {key}"));
        }
    }
    for key in ["package", "application", "activity"] {
        let Some(v) = values.get(key) else {
            return Err(format!("Missing launch property: {key}"));
        };
        if !is_valid_component(v) {
            return Err("Invalid component metadata".to_owned());
        }
    }
    let sha256 = values.get("sha256").cloned().unwrap_or_default();
    if !is_valid_sha256(&sha256) {
        return Err("Invalid packaged APK fingerprint".to_owned());
    }
    let version = values.get("version").cloned().unwrap_or_default();
    if !is_valid_version(&version) {
        return Err("Invalid runtime version".to_owned());
    }

    Ok(LaunchFacts {
        package: values.get("package").cloned().unwrap_or_default(),
        application: values.get("application").cloned().unwrap_or_default(),
        activity: values.get("activity").cloned().unwrap_or_default(),
        sha256,
        version,
        aot: parse_bool_prop(&values, "aot")?,
        native: parse_bool_prop(&values, "native")?,
        digitalis: parse_bool_prop(&values, "digitalis")?,
    })
}

fn parse_number(value: &str, low: u32, high: u32, name: &str) -> Result<u32, String> {
    if value.is_empty() || value.len() > 10 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("Invalid {name}"));
    }
    let n = value
        .parse::<u64>()
        .map_err(|_| format!("Invalid {name}"))?;
    if n > u64::from(high) {
        return Err(format!("{name} exceeds limit"));
    }
    if n < u64::from(low) {
        return Err(format!("{name} below minimum"));
    }
    u32::try_from(n).map_err(|_| format!("Invalid {name}"))
}

fn parse_args(args: &[String]) -> Result<CliOptions, String> {
    let mut opts = CliOptions {
        width: 720,
        height: 1280,
        frames: -1,
        snapshot: "-".to_owned(),
        ..CliOptions::default()
    };

    // Handle --help / -h BEFORE reading launch.properties (commit 4eb99d9c).
    if args.iter().any(|a| a == "--help" || a == "-h") {
        opts.help = true;
        return Ok(opts);
    }

    if args.len() == 1 && args[0] == "install" {
        opts.install = true;
        return Ok(opts);
    }

    let mut i = 0usize;
    while i < args.len() {
        let opt = args[i].as_str();
        match opt {
            "install" => {
                opts.install = true;
            }
            "--version" => opts.version = true,
            "--sandbox" => opts.explicit_sandbox = true,
            "--no-sandbox" => opts.no_sandbox = true,
            "--no-internet" => opts.no_internet = true,
            "--diagnose" => opts.diagnose = true,
            "--json" => opts.json = true,
            "--width" | "--height" | "--frames" | "--snapshot" | "--data-dir" | "--appdir" => {
                i += 1;
                let Some(val) = args.get(i) else {
                    return Err(format!("Missing value for {opt}"));
                };
                match opt {
                    "--width" => opts.width = parse_number(val, 1, 8192, "width")?,
                    "--height" => opts.height = parse_number(val, 1, 8192, "height")?,
                    "--frames" => {
                        let parsed = parse_number(val, 1, 1_000_000, "frames")?;
                        opts.frames = i32::try_from(parsed).map_err(|_| "Invalid frames")?;
                    }
                    "--snapshot" => opts.snapshot = val.clone(),
                    "--data-dir" => opts.data_dir = Some(PathBuf::from(val)),
                    "--appdir" => opts.appdir = Some(PathBuf::from(val)),
                    _ => {}
                }
            }
            _ => return Err(format!("Unknown option: {opt}")),
        }
        i += 1;
    }

    if opts.no_sandbox && opts.explicit_sandbox {
        return Err("Cannot combine --sandbox and --no-sandbox".to_owned());
    }
    if opts.no_sandbox && opts.no_internet {
        return Err(
            "Cannot combine --no-sandbox and --no-internet (--no-internet requires sandboxing)"
                .to_owned(),
        );
    }
    if u64::from(opts.width) * u64::from(opts.height) > 16 * 1024 * 1024 {
        return Err("Display exceeds 16 million pixel limit".to_owned());
    }
    Ok(opts)
}

fn absolute_canonical(path: &Path, label: &str) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err(format!("{label} must be absolute"));
    }
    resolve_non_strict(path).map_err(|err| format!("Failed to resolve {label}: {err}"))
}

fn resolve_xdg(name: &str, fallback: &str) -> Result<PathBuf, String> {
    if let Some(val) = std::env::var_os(name).filter(|v| !v.is_empty()) {
        let p = PathBuf::from(val);
        if p.is_absolute() {
            return absolute_canonical(&p, name);
        }
    }
    let home = std::env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| "Set an absolute HOME or XDG data/cache directory".to_owned())?;
    Ok(absolute_canonical(&home, "HOME")?.join(fallback))
}

fn is_in_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
        || std::env::var_os("FLATPAK_ID").is_some_and(|v| !v.is_empty())
}

fn resolve_appdir(explicit: Option<&Path>) -> Result<(PathBuf, bool), String> {
    if let Some(dir) = explicit {
        let resolved = absolute_canonical(dir, "appdir")?;
        let packaged = resolved.join("usr/share/shiraz").is_dir();
        return Ok((resolved, packaged));
    }
    if let Some(env_dir) = std::env::var_os("SHIRAZ_APPDIR").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(env_dir);
        if p.is_absolute() {
            let resolved = resolve_non_strict(&p).unwrap_or(p);
            let packaged = resolved.join("usr/share/shiraz").is_dir();
            return Ok((resolved, packaged));
        }
    }
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| fs::canonicalize(&p).ok().or(Some(p)))
        .ok_or_else(|| "Cannot determine launcher executable path".to_owned())?;
    let bin_dir = exe.parent();
    let usr_dir = bin_dir.and_then(Path::parent);
    if bin_dir.and_then(Path::file_name) == Some(OsStr::new("bin"))
        && usr_dir.and_then(Path::file_name) == Some(OsStr::new("usr"))
        && let Some(root) = usr_dir.and_then(Path::parent)
    {
        return Ok((root.to_path_buf(), true));
    }
    let fallback = bin_dir.unwrap_or_else(|| Path::new(".")).to_path_buf();
    Ok((fallback, false))
}

fn properties_escape(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        match b {
            b'\\' | b' ' | b'=' | b':' | b'#' | b'!' => {
                out.push('\\');
                out.push(b as char);
            }
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            b'\x0c' => out.push_str("\\f"),
            0..=31 => {
                out.push_str("\\u00");
                out.push(HEX[usize::from(b >> 4)] as char);
                out.push(HEX[usize::from(b & 15)] as char);
            }
            _ => out.push(b as char),
        }
    }
    out
}

fn require_file(file: &Path) -> Result<(), String> {
    if !file.is_file() {
        return Err(format!("Missing packaged runtime file: {}", file.display()));
    }
    Ok(())
}

fn check_runtime_base_aot(art: &Path, share: &Path) -> bool {
    for (idx, jar) in BOOT_JARS.iter().enumerate() {
        let stem = if idx == 0 {
            "boot".to_owned()
        } else {
            let base = Path::new(jar)
                .file_stem()
                .and_then(OsStr::to_str)
                .unwrap_or(jar);
            format!("boot-{base}")
        };
        for ext in [".art", ".oat", ".vdex"] {
            if !art
                .join("framework")
                .join(arch::ART_ISA)
                .join(format!("{stem}{ext}"))
                .is_file()
            {
                return false;
            }
        }
    }
    for ext in [".odex", ".vdex"] {
        if !share
            .join("oat")
            .join(arch::ART_ISA)
            .join(format!("shiraz-framework{ext}"))
            .is_file()
        {
            return false;
        }
    }
    true
}

fn parse_art_mode() -> Result<String, String> {
    let mode = std::env::var("SHIRAZ_ART_MODE").unwrap_or_else(|_| "jit".to_owned());
    if matches!(mode.as_str(), "jit" | "aot" | "interpreter") {
        Ok(mode)
    } else {
        Err("SHIRAZ_ART_MODE must be jit, aot, or interpreter".to_owned())
    }
}

fn parse_heap_settings() -> Result<(u32, Option<u32>), String> {
    let heap_mib = match std::env::var("SHIRAZ_ART_HEAP_MB") {
        Ok(val) => parse_number(&val, 128, 512, "SHIRAZ_ART_HEAP_MB")?,
        Err(_) => 512,
    };
    let init_heap_mib = match std::env::var("SHIRAZ_ART_INIT_HEAP_MB") {
        Ok(val) => Some(parse_number(&val, 16, heap_mib, "SHIRAZ_ART_INIT_HEAP_MB")?),
        Err(_) => None,
    };
    Ok((heap_mib, init_heap_mib))
}

fn existing_dir(path: &Path) -> Option<String> {
    path.is_dir().then(|| path.to_string_lossy().into_owned())
}

fn existing_file(path: &Path) -> Option<String> {
    path.is_file().then(|| path.to_string_lossy().into_owned())
}

fn detect_pipewire_socket() -> Option<String> {
    shiraz_platform::paths::pipewire_socket(&shiraz_platform::paths::current_env())
        .map(|sock| sock.to_string_lossy().into_owned())
}

fn probe_diagnostic_paths(root: &Path) -> DiagnosticPaths {
    let usr = root.join("usr");
    let share = usr.join("share/shiraz");
    let lib = usr.join("lib");
    let platform_egl = Path::new("/usr/lib")
        .join(arch::MULTIARCH)
        .join("libEGL.so.1");
    DiagnosticPaths {
        pipewire_socket: detect_pipewire_socket(),
        alsa_config_dir: existing_dir(&usr.join("share/alsa")),
        alsa_config_path: existing_file(&usr.join("share/alsa/alsa.conf")),
        alsa_plugin_dir: existing_dir(&lib.join("alsa-lib")),
        spa_plugin_dir: existing_dir(&lib.join("spa-0.2")),
        pipewire_module_dir: existing_dir(&lib.join("pipewire-0.3")),
        pipewire_config_dir: existing_dir(&usr.join("share/pipewire")),
        xkb_config_root: existing_dir(&usr.join("share/X11/xkb")),
        mesa_egl_vendor: existing_file(&usr.join("share/glvnd/egl_vendor.d/50_mesa.json")),
        fonts_conf: existing_file(&share.join("fonts.conf")),
        font_dir: existing_dir(&share.join("fonts")),
        platform_egl: existing_file(&platform_egl),
    }
}

fn overlay_probe_target() -> Option<PathBuf> {
    if let Some(appimage) = std::env::var_os("APPIMAGE").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(appimage));
    }
    std::env::current_exe().ok()
}

fn run_diagnose(root: &Path, packaged_layout: bool, opts: &CliOptions) -> Result<(), String> {
    let usr = root.join("usr");
    let share = usr.join("share/shiraz");
    let art = usr.join("art");
    let in_flatpak = is_in_flatpak();
    let launch_props_path = share.join("launch.properties");
    let (launch_properties_present, facts) = if launch_props_path.is_file() {
        let text = read_limited_text(&launch_props_path, 16_384)?;
        (true, Some(parse_launch_properties(&text)?))
    } else {
        (false, None)
    };

    let mode = parse_art_mode()?;
    let (heap_mib, init_heap_mib) = parse_heap_settings()?;
    let namespaces_enabled =
        std::env::var_os("SHIRAZ_SANDBOX_NAMESPACES").as_deref() == Some(OsStr::new("1"));
    let sandbox_backend = resolve_sandbox_backend(None)
        .map(str::to_owned)
        .unwrap_or_else(|err| format!("unavailable ({err})"));
    let landlock_abi = landlock_abi_version();
    let user_namespaces_available = probe_user_namespaces();
    let sandbox_policy = if in_flatpak {
        "flatpak".to_owned()
    } else if opts.no_sandbox {
        "disabled (--no-sandbox)".to_owned()
    } else if namespaces_enabled {
        "landlock+namespaces (enforced at launch)".to_owned()
    } else {
        "landlock (enforced at launch)".to_owned()
    };
    let network_policy = if opts.no_internet {
        "offline (enforced at launch)".to_owned()
    } else {
        "unrestricted".to_owned()
    };

    let machine = current_machine();
    let detected_abi = native_abi(Some(&machine));
    let host_abi = detected_abi
        .map(|a| format!("{a:?}"))
        .unwrap_or_else(|| "unknown".to_owned());
    let page_size_bytes = host_page_size(HostOs::current(), detected_abi);

    let overlay_source = overlay_probe_target();
    let (overlay_status, overlay_footer) = match overlay_source.as_deref() {
        Some(target) => match inspect_footer(target) {
            Ok(Some(footer)) => ("present".to_owned(), Some(footer)),
            Ok(None) => ("none".to_owned(), None),
            Err(err) => (format!("invalid ({err})"), None),
        },
        None => ("unavailable".to_owned(), None),
    };

    let pkg_for_dirs = facts.as_ref().map(|f| f.package.as_str());
    let app_dir = |key, fallback| {
        let path = resolve_xdg(key, fallback).ok()?.join("shiraz-apps");
        let path = match pkg_for_dirs {
            Some(pkg) => path.join(pkg),
            None => path,
        };
        resolve_non_strict(&path).ok()
    };
    let data_dir = match &opts.data_dir {
        Some(dir) => absolute_canonical(dir, "data directory").ok(),
        None => app_dir("XDG_DATA_HOME", ".local/share"),
    }
    .map(|p| p.to_string_lossy().into_owned());
    let cache_dir = app_dir("XDG_CACHE_HOME", ".cache").map(|p| p.to_string_lossy().into_owned());
    let log_dir = app_dir("XDG_STATE_HOME", ".local/state")
        .map(|p| p.join("runs").to_string_lossy().into_owned());

    let packaged_aot = facts.as_ref().is_some_and(|f| f.aot);
    let runtime_base_aot = !packaged_aot && check_runtime_base_aot(&art, &share);
    let arm64_bridge = if facts.as_ref().is_some_and(|f| f.digitalis) {
        "digitalis (bundled)".to_owned()
    } else {
        "none".to_owned()
    };

    let report = DiagnosticReport {
        appdir: root.to_string_lossy().into_owned(),
        packaged_layout,
        container: if in_flatpak { "flatpak" } else { "none" }.to_owned(),
        launch_properties_present,
        package: facts.as_ref().map(|f| f.package.clone()),
        version: facts.as_ref().map(|f| f.version.clone()),
        art_mode: mode,
        packaged_aot,
        runtime_base_aot,
        arm64_bridge,
        sandbox_backend,
        sandbox_policy,
        landlock_abi,
        user_namespaces_available,
        network_policy,
        host_abi,
        host_machine: machine,
        page_size_bytes,
        overlay_source: overlay_source.map(|p| p.to_string_lossy().into_owned()),
        overlay_status,
        overlay_footer,
        heap_cap_mib: heap_mib,
        initial_heap_mib: init_heap_mib,
        data_dir,
        cache_dir,
        log_dir,
        paths: probe_diagnostic_paths(root),
    };

    if opts.json {
        let json = serde_json::to_string_pretty(&report)
            .map_err(|err| format!("Failed to serialize diagnostic JSON: {err}"))?;
        println!("{json}");
        return Ok(());
    }

    println!("AppDir: {}", report.appdir);
    println!(
        "Packaged layout: {}",
        if report.packaged_layout { "yes" } else { "no" }
    );
    if report.container == "flatpak" {
        println!("Container: flatpak");
    }
    println!(
        "launch.properties: {}",
        if report.launch_properties_present {
            "present"
        } else {
            "missing"
        }
    );
    if let Some(ref pkg) = report.package {
        println!("Package: {pkg}");
    }
    if let Some(ref ver) = report.version {
        println!("Runtime: {ver}");
    }
    println!("ART mode: {}", report.art_mode);
    println!(
        "Packaged AOT: {}",
        if report.packaged_aot { "yes" } else { "no" }
    );
    if report.runtime_base_aot {
        println!("Runtime base AOT: yes");
    }
    println!("ARM64 bridge: {}", report.arm64_bridge);
    println!("Sandbox backend: {}", report.sandbox_backend);
    println!("Landlock ABI: {}", report.landlock_abi);
    println!(
        "User namespaces: {}",
        if report.user_namespaces_available {
            "available"
        } else {
            "unavailable"
        }
    );
    println!("Sandbox policy: {}", report.sandbox_policy);
    println!("Network policy: {}", report.network_policy);
    println!("Host ABI: {} ({})", report.host_abi, report.host_machine);
    println!("Page size bytes: {}", report.page_size_bytes);
    println!("SHIRAZ01 overlay: {}", report.overlay_status);
    if let Some(ref f) = report.overlay_footer {
        println!("SHIRAZ01 size bytes: {}", f.payload_size);
        println!("SHIRAZ01 sha256: {}", f.sha256);
    }
    println!("Java heap cap MiB: {}", report.heap_cap_mib);
    if let Some(init) = report.initial_heap_mib {
        println!("Java initial heap MiB: {init}");
    }
    if let Some(ref d) = report.data_dir {
        println!("Data: {d}");
    }
    if let Some(ref c) = report.cache_dir {
        println!("Cache: {c}");
    }
    if let Some(ref logs) = report.log_dir {
        println!("Logs: {logs}");
    }
    fn fmt_opt(v: &Option<String>) -> &str {
        v.as_deref().unwrap_or("absent")
    }
    println!(
        "PipeWire socket: {}",
        fmt_opt(&report.paths.pipewire_socket)
    );
    println!(
        "ALSA config dir: {}",
        fmt_opt(&report.paths.alsa_config_dir)
    );
    println!(
        "ALSA config path: {}",
        fmt_opt(&report.paths.alsa_config_path)
    );
    println!(
        "ALSA plugin dir: {}",
        fmt_opt(&report.paths.alsa_plugin_dir)
    );
    println!("SPA plugin dir: {}", fmt_opt(&report.paths.spa_plugin_dir));
    println!(
        "PipeWire module dir: {}",
        fmt_opt(&report.paths.pipewire_module_dir)
    );
    println!(
        "PipeWire config dir: {}",
        fmt_opt(&report.paths.pipewire_config_dir)
    );
    println!(
        "XKB config root: {}",
        fmt_opt(&report.paths.xkb_config_root)
    );
    println!(
        "Mesa EGL vendor: {}",
        fmt_opt(&report.paths.mesa_egl_vendor)
    );
    println!("Fonts config: {}", fmt_opt(&report.paths.fonts_conf));
    println!("Font dir: {}", fmt_opt(&report.paths.font_dir));
    println!("Platform EGL: {}", fmt_opt(&report.paths.platform_egl));
    println!("Diagnostics complete (application not launched).");
    Ok(())
}

fn copy_appdir_recursive(src: &Path, dst: &Path, root: &Path) -> Result<(), String> {
    let entries =
        fs::read_dir(src).map_err(|err| format!("Cannot read AppDir {}: {err}", src.display()))?;
    fs::create_dir_all(dst)
        .map_err(|err| format!("Cannot create staging dir {}: {err}", dst.display()))?;
    for entry_res in entries {
        let entry = entry_res.map_err(|err| format!("AppDir walk error: {err}"))?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)
            .map_err(|err| format!("Cannot stat {}: {err}", path.display()))?;
        let target_path = dst.join(entry.file_name());
        if meta.file_type().is_symlink() {
            let resolved = resolve_non_strict(&path)
                .map_err(|err| format!("Cannot resolve symlink {}: {err}", path.display()))?;
            if !resolved.starts_with(root) {
                return Err(format!(
                    "Packaged symlink escapes AppDir: {}",
                    path.display()
                ));
            }
            let link_target = fs::read_link(&path)
                .map_err(|err| format!("Cannot read symlink {}: {err}", path.display()))?;
            #[cfg(unix)]
            std::os::unix::fs::symlink(&link_target, &target_path)
                .map_err(|err| format!("Cannot copy symlink {}: {err}", path.display()))?;
            #[cfg(not(unix))]
            return Err("Symlinks unsupported on this platform".to_owned());
        } else if meta.is_dir() {
            copy_appdir_recursive(&path, &target_path, root)?;
        } else if meta.is_file() {
            fs::copy(&path, &target_path)
                .map_err(|err| format!("Cannot copy {}: {err}", path.display()))?;
        } else {
            return Err(format!(
                "Unsupported file type in AppDir: {}",
                path.display()
            ));
        }
    }
    Ok(())
}

fn desktop_label_from_entry(desktop_path: &Path) -> Option<String> {
    let text = read_limited_text(desktop_path, 65_536).ok()?;
    for line in text.lines() {
        if let Some(name) = line.strip_prefix("Name=") {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

fn migrate_legacy_launcher(data_dir: &Path, package: &str) {
    let (legacy, product) = match package {
        "chat.delta" => ("shiraz-messenger", "Messenger-Shiraz-"),
        "net.osmand.plus" => ("shiraz-osmand", "OsmAnd-Shiraz-"),
        _ => return,
    };
    let old = data_dir
        .join("applications")
        .join(format!("{legacy}.desktop"));
    let Ok(meta) = fs::symlink_metadata(&old) else {
        return;
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return;
    }
    let Ok(text) = read_limited_text(&old, 65_536) else {
        return;
    };
    if text.contains("X-AppImage-Version=") && text.contains(product) {
        let archive = data_dir.join("shiraz/legacy-launchers");
        if fs::create_dir_all(&archive).is_ok() {
            let _ = fs::rename(
                &old,
                archive.join(format!("{legacy}.desktop.{}", std::process::id())),
            );
        }
    }
}

fn install_desktop_from_appdir(
    root: &Path,
    payload_root: &Path,
    facts: &LaunchFacts,
    opts: &CliOptions,
) -> Result<(), String> {
    if is_in_flatpak() {
        return Err("Flatpak apps are already installed via flatpak".to_owned());
    }
    let data = resolve_xdg("XDG_DATA_HOME", ".local/share")?;
    let base = data
        .join("shiraz/desktop")
        .join(&facts.package)
        .join(arch::ART_ISA);
    ensure_private_dir(&base).map_err(|err| {
        format!(
            "Cannot create desktop install base {}: {err}",
            base.display()
        )
    })?;

    let lock_path = base.join(".install.lock");
    let _install_lock = shiraz_platform::lock::AdvisoryLock::acquire(
        &lock_path,
        shiraz_platform::lock::LockMode::Exclusive,
        false,
    )
    .map_err(|_| "Another desktop installation is running".to_owned())?;

    let sha16 = &facts.sha256[..16];
    let target = base.join(format!("{}-{sha16}", facts.version));
    if let Ok(meta) = fs::symlink_metadata(&target)
        && meta.file_type().is_symlink()
    {
        return Err("Installed runtime must not be a symlink".to_owned());
    }
    let source_apprun = root.join("AppRun");
    require_file(&source_apprun)?;
    let source_icon = root.join("shiraz-icon.png");
    let canonical_root = fs::canonicalize(root)
        .map_err(|err| format!("Cannot canonicalize AppDir {}: {err}", root.display()))?;
    if !target.exists() {
        let stage = tempfile::Builder::new()
            .prefix(".install-")
            .tempdir_in(&base)
            .map_err(|err| format!("Cannot create install staging dir: {err}"))?;
        copy_appdir_recursive(&canonical_root, stage.path(), &canonical_root)?;
        if payload_root != root {
            overlay::install_payload(payload_root, stage.path())
                .map_err(|err| format!("Cannot install application payload: {err}"))?;
        }
        fs::rename(stage.path(), &target)
            .map_err(|err| format!("Cannot finalize installed runtime: {err}"))?;
        let _ = stage.keep();
    }

    let installed_apk = target.join("usr/share/shiraz/original.apk");
    require_file(&installed_apk)?;
    let installed_apprun = target.join("AppRun");
    require_file(&installed_apprun)?;

    let label = desktop_label_from_entry(&target.join("shiraz.desktop"))
        .or_else(|| {
            fs::File::open(&installed_apk)
                .ok()
                .and_then(|mut f| shiraz_apk::fast_resolve_label_from_reader(&mut f).ok())
        })
        .unwrap_or_else(|| facts.package.clone());

    let mut install_opts = DesktopInstallOptions::new(&installed_apk, &facts.package, &label);
    let icon_candidate = target.join("shiraz-icon.png");
    if source_icon.is_file() && icon_candidate.is_file() {
        install_opts.icon_path = Some(icon_candidate);
    }
    install_opts.sandbox = !opts.no_sandbox;
    install_opts.allow_network = !opts.no_internet;
    install_opts.applications_dir = Some(data.join("applications"));
    install_opts.executable = Some(installed_apprun.to_string_lossy().into_owned());
    install_opts.shiraz_version = Some(facts.version.clone());

    let result = install_packaged_app(&install_opts)
        .map_err(|err| format!("Desktop installation failed: {err}"))?;
    migrate_legacy_launcher(&data, &facts.package);
    println!(
        "Installed {}\nLauncher: {}\nRuntime: {}",
        facts.package,
        result.launcher.display(),
        target.display()
    );
    Ok(())
}

fn update_install_timestamps(data: &Path, sha: &str) -> Result<(i64, i64), String> {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(1);
    let (mut first, mut last) = (now_ms, now_ms);
    let record = data.join(".package-install.native");
    if record.exists() {
        let text = read_limited_text(&record, 256)?;
        let lines: Vec<&str> = text.split('\n').collect();
        if lines.len() != 4 || !lines[3].is_empty() || !is_valid_sha256(lines[0]) {
            return Err("Malformed installation record".to_owned());
        }
        first = parse_timestamp(lines[1])?;
        last = parse_timestamp(lines[2])?;
        if last < first {
            return Err("Installation timestamp order".to_owned());
        }
        if lines[0] != sha {
            if last >= 9_999_999_999_999_999 {
                return Err("Installation timestamp limit".to_owned());
            }
            last = now_ms.max(last + 1);
        }
    }
    let body = format!("{sha}\n{first}\n{last}\n");
    atomic_write_private(&record, body.as_bytes())
        .map_err(|err| format!("Cannot update installation record: {err}"))?;
    Ok((first, last))
}

fn parse_timestamp(value: &str) -> Result<i64, String> {
    if value.is_empty() || value.len() > 16 || !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Invalid installation timestamp".to_owned());
    }
    let n = value
        .parse::<i64>()
        .map_err(|_| "Invalid installation timestamp".to_owned())?;
    if n <= 0 {
        return Err("Invalid installation timestamp".to_owned());
    }
    Ok(n)
}

// The launcher execs ART, so a TempDir destructor cannot clean up on exit.
// Each active work directory holds its own lease. A custom --data-dir may
// share this package's cache with another instance, even on the same APK.
#[cfg(unix)]
fn clean_finished_runs(runs: &Path) {
    if !fs::symlink_metadata(runs).is_ok_and(|m| m.is_dir()) {
        return;
    }
    use std::os::unix::fs::OpenOptionsExt;
    let Ok(entries) = fs::read_dir(runs) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !entry.file_type().is_ok_and(|f| f.is_dir())
            || !entry.file_name().to_str().is_some_and(|s| {
                s.strip_prefix("run-").is_some_and(|suffix| {
                    suffix.len() == 6 && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
                })
            })
        {
            continue;
        }
        let Ok(lease) = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path.join(".shiraz-run-lease"))
        else {
            continue;
        };
        if !lease.metadata().is_ok_and(|m| m.is_file()) || lease.try_lock().is_err() {
            continue;
        }
        // Remove only disposable launcher-created files. Leave any logs
        // alone if a user points XDG_STATE_HOME and XDG_CACHE_HOME together.
        for child in ["android-data", "home", "tmp", "cache"] {
            let _ = fs::remove_dir_all(path.join(child));
        }
        let _ = fs::remove_file(path.join("application.properties"));
        let _ = fs::remove_file(path.join(".shiraz-run-lease"));
        let _ = fs::remove_dir(&path);
    }
}

#[cfg(unix)]
fn open_and_lock_session(data: &Path) -> Result<fs::File, String> {
    inherit_lock(&data.join(".session.lock"))
}

#[cfg(unix)]
fn inherit_lock(lock_path: &Path) -> Result<fs::File, String> {
    use std::os::unix::fs::OpenOptionsExt;
    // Intentionally omit O_CLOEXEC so the flock lease stays held by the exec'd ART process.
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(lock_path)
        .map_err(|err| format!("open session lock: {err}"))?;
    use std::os::unix::io::AsRawFd;
    // Clear O_CLOEXEC explicitly because Rust's stdlib sets it by default.
    let fd = file.as_raw_fd();
    // SAFETY: `fd` is a valid open descriptor owned by `file`.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    // SAFETY: Clears only FD_CLOEXEC so the exec'd child inherits the flock lease.
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) } < 0 {
        return Err(format!(
            "inherit session lock: {}",
            std::io::Error::last_os_error()
        ));
    }
    // SAFETY: `fd` is valid; non-blocking exclusive flock matches `app_run.cpp`.
    let rc = unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        return Err("This data directory already has a running session".to_owned());
    }
    Ok(file)
}

#[cfg(not(unix))]
fn open_and_lock_session(data: &Path) -> Result<fs::File, String> {
    let lock_path = data.join(".session.lock");
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .open(&lock_path)
        .map_err(|err| format!("open session lock: {err}"))
}

#[cfg(unix)]
fn redirect_stdio_to_logs(work: &Path) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::IntoRawFd;
    for (target_fd, filename) in [
        (libc::STDOUT_FILENO, "stdout.log"),
        (libc::STDERR_FILENO, "stderr.log"),
    ] {
        let log_path = work.join(filename);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&log_path)
            .map_err(|err| format!("create log {}: {err}", log_path.display()))?;
        let raw_fd = file.into_raw_fd();
        // SAFETY: `raw_fd` is valid and `target_fd` is STDOUT/STDERR.
        let rc = unsafe { libc::dup2(raw_fd, target_fd) };
        if raw_fd != target_fd {
            // SAFETY: Close original duplicate descriptor.
            unsafe {
                libc::close(raw_fd);
            }
        }
        if rc < 0 {
            return Err(format!(
                "redirect log {}: {}",
                log_path.display(),
                std::io::Error::last_os_error()
            ));
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn apply_appimage_sandbox(
    root: &Path,
    payload_root: &Path,
    data: &Path,
    cache: &Path,
    snapshot: &str,
) -> Result<(), String> {
    use shiraz_sandbox::linux_landlock::{apply_linux_landlock, apply_no_new_privs};

    let mut ro = Vec::new();
    let add_existing = |list: &mut Vec<String>, path: &Path| {
        if path.is_absolute() && path.exists() {
            list.push(path.to_string_lossy().into_owned());
        }
    };
    add_existing(&mut ro, root);
    if payload_root != root {
        add_existing(&mut ro, payload_root);
    }
    if let Some(input) = std::env::var_os("SHIRAZ_LIVE_INPUT") {
        let path = Path::new(&input);
        if path.symlink_metadata().is_ok_and(|m| m.is_file()) {
            add_existing(&mut ro, path);
        }
    }
    for sys_path in LINUX_RO_SYSTEM_PATHS {
        add_existing(&mut ro, Path::new(sys_path));
    }
    let mut rw = Vec::new();
    add_existing(&mut rw, data);
    for node in shiraz_sandbox::linux_landlock::render_nodes() {
        add_existing(&mut rw, &node);
    }
    for path in ["/dev/null", "/dev/zero"] {
        add_existing(&mut rw, Path::new(path));
    }
    add_existing(&mut rw, cache);
    add_existing(&mut rw, Path::new("/tmp"));
    add_existing(&mut rw, Path::new("/dev/shm"));
    if let Some(rt) = std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        add_existing(&mut rw, Path::new(&rt));
    }
    if snapshot != "-"
        && let Some(parent) = Path::new(snapshot).parent()
    {
        add_existing(&mut rw, parent);
    }

    if let Err(err) = apply_linux_landlock(&ro, &rw) {
        if err.is_enosys() {
            apply_no_new_privs()
                .map_err(|nnp| format!("prctl(PR_SET_NO_NEW_PRIVS) failed: {nnp}"))?;
        } else {
            return Err(format!("Landlock filesystem sandbox failed: {err}"));
        }
    }
    Ok(())
}

// EGL display handles and fence state belong to the EGL dispatcher that
// created them. Even a byte-identical copy under another name creates a
// second dispatcher, preventing the SDL context from importing DMA-BUFs.
fn egl_dispatcher(lib: &Path, in_flatpak: bool) -> Option<PathBuf> {
    let dir = if in_flatpak {
        Path::new("/usr/lib").join(arch::MULTIARCH)
    } else {
        lib.to_path_buf()
    };
    let egl = dir.join("libEGL.so.1");
    (egl.is_absolute() && egl.is_file()).then_some(egl)
}

#[allow(clippy::too_many_arguments)]
fn configure_runtime_env(
    root: &Path,
    native_dir: &Path,
    host_mesa: Option<&host_mesa::HostMesa>,
    usr: &Path,
    share: &Path,
    lib: &Path,
    art: &Path,
    work: &Path,
    cache: &Path,
    boot: &str,
    effective_library_path: &str,
    facts: &LaunchFacts,
    in_flatpak: bool,
    no_internet: bool,
) -> Result<(), String> {
    // SAFETY: Process is single-threaded prior to exec.
    let set_env = |key: &str, val: &str| unsafe { std::env::set_var(key, val) };
    let unset_env = |key: &str| unsafe { std::env::remove_var(key) };
    if std::env::var_os("SHIRAZ_INPUT_CPUS").is_none() {
        let options = ["SHIRAZ_SINGLE_WINDOW", "SHIRAZ_FORM_FACTOR"]
            .into_iter()
            .filter_map(|key| std::env::var(key).ok().map(|value| (key.to_owned(), value)))
            .collect();
        if let Some(cpus) = shiraz_platform::perf_boost::mobile_input_cpus(&options, None) {
            set_env("SHIRAZ_INPUT_CPUS", &cpus);
        }
    }
    // A Flatpak has its own exported application ID. AppImages and extracted
    // AppDirs use the same desktop entry as direct APK and daemon launches.
    if !in_flatpak {
        for (key, value) in shiraz_platform::window_environment(&facts.package) {
            set_env(key, &value);
        }
    }

    if no_internet {
        set_env("SHIRAZ_SANDBOX_NETWORK", "0");
    }
    if std::env::var_os("SHIRAZ_AUDIO_DEVICE").is_none()
        && detect_pipewire_socket().is_some()
        && usr
            .join("lib/alsa-lib/libasound_module_pcm_pipewire.so")
            .is_file()
    {
        set_env("SHIRAZ_AUDIO_DEVICE", "pipewire");
    }
    let alsa_dir = usr.join("share/alsa");
    if alsa_dir.is_dir() {
        set_env("ALSA_CONFIG_DIR", &alsa_dir.to_string_lossy());
        let alsa_conf = alsa_dir.join("alsa.conf");
        if alsa_conf.is_file() {
            set_env("ALSA_CONFIG_PATH", &alsa_conf.to_string_lossy());
        }
    }
    for (key, path) in [
        ("ALSA_PLUGIN_DIR", usr.join("lib/alsa-lib")),
        ("SPA_PLUGIN_DIR", usr.join("lib/spa-0.2")),
        ("PIPEWIRE_MODULE_DIR", usr.join("lib/pipewire-0.3")),
        ("PIPEWIRE_CONFIG_DIR", usr.join("share/pipewire")),
        ("XKB_CONFIG_ROOT", usr.join("share/X11/xkb")),
    ] {
        if path.is_dir() {
            set_env(key, &path.to_string_lossy());
        }
    }
    let mesa_vendor = usr.join("share/glvnd/egl_vendor.d/50_mesa.json");
    let force_sw_gl =
        std::env::var_os("SHIRAZ_FORCE_SOFTWARE_GL").as_deref() == Some(OsStr::new("1"));
    if let Some(host) = host_mesa {
        if std::env::var_os("__EGL_VENDOR_LIBRARY_FILENAMES").is_none() {
            set_env(
                "__EGL_VENDOR_LIBRARY_FILENAMES",
                &host.vendor.to_string_lossy(),
            );
        }
        if std::env::var_os("LIBGL_DRIVERS_PATH").is_none() {
            set_env("LIBGL_DRIVERS_PATH", &host.drivers.to_string_lossy());
        }
    } else if mesa_vendor.is_file() && (!in_flatpak || force_sw_gl) {
        if std::env::var_os("__EGL_VENDOR_LIBRARY_FILENAMES").is_none() {
            set_env(
                "__EGL_VENDOR_LIBRARY_FILENAMES",
                &mesa_vendor.to_string_lossy(),
            );
        }
        if std::env::var_os("LIBGL_DRIVERS_PATH").is_none() {
            set_env("LIBGL_DRIVERS_PATH", &lib.to_string_lossy());
        }
        if std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_none() {
            set_env("LIBGL_ALWAYS_SOFTWARE", "1");
        }
    }
    if std::env::var_os("SHIRAZ_EGL_LIBRARY").is_none_or(|v| v.is_empty())
        && let Some(egl) = egl_dispatcher(lib, in_flatpak)
    {
        set_env("SHIRAZ_EGL_LIBRARY", &egl.to_string_lossy());
    }

    set_env("SHIRAZ_APPDIR", &root.to_string_lossy());
    for (var, fallback) in [
        ("XDG_DATA_HOME", ".local/share"),
        ("XDG_CACHE_HOME", ".cache"),
        ("XDG_STATE_HOME", ".local/state"),
    ] {
        let resolved = resolve_xdg(var, fallback)?;
        set_env(&format!("SHIRAZ_HOST_{var}"), &resolved.to_string_lossy());
    }
    set_env("ANDROID_ROOT", &art.to_string_lossy());
    set_env("ANDROID_DATA", &work.join("android-data").to_string_lossy());
    set_env("BOOTCLASSPATH", boot);
    // AppImages and their browser bases ship the same compiled default SDK as the CLI.
    let sdk = shiraz_types::android::SdkLevel::default();
    set_env(shiraz_types::android::SdkLevel::ENV, &sdk.to_string());
    set_env("SHIRAZ_ANDROID_RELEASE", sdk.release());
    set_env("LD_LIBRARY_PATH", effective_library_path);
    // Share only the graphics cache across launches of this package. In
    // particular, keep HOME and Android runtime scratch files per process.
    if !in_flatpak && std::env::var_os("MESA_SHADER_CACHE_DIR").is_none() {
        let mesa = cache.join("graphics");
        fs::create_dir_all(&mesa).map_err(|err| format!("create shader cache: {err}"))?;
        if !fs::symlink_metadata(&mesa).is_ok_and(|m| m.is_dir()) {
            return Err("Invalid graphics cache directory".to_owned());
        }
        set_env("MESA_SHADER_CACHE_DIR", &mesa.to_string_lossy());
    }
    set_env("XDG_CACHE_HOME", &work.join("cache").to_string_lossy());
    set_env("XDG_DATA_DIRS", &format!("{}:/usr/share", share.display()));
    set_env("SHIRAZ_FONT_DIR", &share.join("fonts").to_string_lossy());
    set_env(
        "FONTCONFIG_FILE",
        &share.join("fonts.conf").to_string_lossy(),
    );

    if facts.digitalis {
        set_env(
            "BERBERIS_GUEST_LD_LIBRARY_PATH",
            &native_dir.to_string_lossy(),
        );
        set_env(
            "SHIRAZ_ANDROID_FONT_DIR",
            &share.join("fonts").to_string_lossy(),
        );
        set_env(
            "SHIRAZ_ANDROID_DISPLAY_ID",
            &format!("Shiraz {}", facts.version),
        );
        set_env("SHIRAZ_MANAGED_ART", "1");
        unset_env("BIONIC_LD_LIBRARY_PATH");
    } else if facts.native {
        set_env("BIONIC_LD_LIBRARY_PATH", &native_dir.to_string_lossy());
        set_env(
            "SHIRAZ_ANDROID_FONT_DIR",
            &share.join("fonts").to_string_lossy(),
        );
        set_env(
            "SHIRAZ_ANDROID_DISPLAY_ID",
            &format!("Shiraz {}", facts.version),
        );
        set_env("SHIRAZ_MANAGED_ART", "1");
        unset_env("BERBERIS_GUEST_LD_LIBRARY_PATH");
        if lib.join("libEGL_shiraz.so.1").is_file() {
            set_env(
                "LD_PRELOAD",
                "libandroid.so:libshiraz-resources.so:libEGL_shiraz.so.1:libjnigraphics.so",
            );
        }
    } else {
        unset_env("BIONIC_LD_LIBRARY_PATH");
        unset_env("BERBERIS_GUEST_LD_LIBRARY_PATH");
        unset_env("SHIRAZ_ANDROID_FONT_DIR");
    }
    Ok(())
}

fn launch_app(root: &Path, payload_root: &Path, opts: &CliOptions) -> Result<(), String> {
    if root.to_string_lossy().contains(':') || payload_root.to_string_lossy().contains(':') {
        return Err("AppDir path cannot contain a colon (Java classpath separator)".to_owned());
    }
    let usr = root.join("usr");
    let share = usr.join("share/shiraz");
    let lib = usr.join("lib");
    let art = usr.join("art");

    let app = payload_root.join("usr/share/shiraz");
    let facts_text = read_limited_text(&app.join("launch.properties"), 16_384)?;
    let facts = parse_launch_properties(&facts_text)?;
    let native_dir = if facts.digitalis && payload_root.join("usr/android-lib-arm64").is_dir() {
        payload_root.join("usr/android-lib-arm64")
    } else {
        payload_root.join("usr/android-lib")
    };
    let version = share.join("VERSION");
    if version.is_file() && read_limited_text(&version, 64)?.trim() != facts.version {
        return Err(
            "Application and runtime versions differ. Rebuild with the matching Shiraz base."
                .to_owned(),
        );
    }
    let in_flatpak = is_in_flatpak();

    if opts.version {
        println!("Shiraz {} ({})", facts.version, facts.package);
        return Ok(());
    }
    if opts.install {
        return install_desktop_from_appdir(root, payload_root, &facts, opts);
    }

    let mut boot_parts = Vec::with_capacity(BOOT_JARS.len());
    for jar in BOOT_JARS {
        let jar_path = art.join("framework").join(jar);
        require_file(&jar_path)?;
        boot_parts.push(jar_path.to_string_lossy().into_owned());
    }
    let boot = boot_parts.join(":");

    let bundled_loader = lib.join(arch::HOST_LOADER).is_file();
    let active_loader = if in_flatpak && !bundled_loader {
        PathBuf::from(arch::SYSTEM_LOADER)
    } else {
        lib.join(arch::HOST_LOADER)
    };
    let library_path = if in_flatpak && !bundled_loader {
        format!(
            "{}:/usr/lib/{}/GL/default/lib:/usr/lib/{}:/lib/{}",
            lib.display(),
            arch::MULTIARCH,
            arch::MULTIARCH,
            arch::MULTIARCH
        )
    } else {
        lib.to_string_lossy().into_owned()
    };

    for required in [
        active_loader.clone(),
        art.join("bin/dalvikvm"),
        usr.join("bin/dex2oat"),
        app.join("original.apk"),
        share.join("shiraz-framework.jar"),
        share.join("framework-res.apk"),
        app.join("application.properties"),
        share.join("fonts.conf"),
        share.join("cacerts.jks"),
        share.join("espeak-ng-data/phondata"),
    ] {
        require_file(&required)?;
    }

    let browser_runtime = opts.no_sandbox
        && std::env::var_os("SHIRAZ_BROWSER_RUNTIME").as_deref() == Some(OsStr::new("1"));
    if !browser_runtime {
        // SAFETY: this launcher runs single-threaded until exec.
        unsafe { std::env::remove_var("SHIRAZ_BROWSER_RUNTIME") };
    }
    let mode = parse_art_mode()?;
    if mode == "jit" {
        require_file(&lib.join("libart-compiler.so"))?;
    }
    if facts.aot {
        for (idx, jar) in BOOT_JARS.iter().enumerate() {
            let stem = if idx == 0 {
                "boot".to_owned()
            } else {
                let base = Path::new(jar)
                    .file_stem()
                    .and_then(OsStr::to_str)
                    .unwrap_or(jar);
                format!("boot-{base}")
            };
            for ext in [".art", ".oat", ".vdex"] {
                require_file(
                    &art.join("framework")
                        .join(arch::ART_ISA)
                        .join(format!("{stem}{ext}")),
                )?;
            }
        }
        for stem in ["shiraz-framework", "original"] {
            for ext in [".odex", ".vdex"] {
                require_file(
                    &share
                        .join("oat")
                        .join(arch::ART_ISA)
                        .join(format!("{stem}{ext}")),
                )?;
            }
        }
    }
    let runtime_base_aot = !facts.aot && check_runtime_base_aot(&art, &share);

    let digitalis_dir = lib.join("digitalis");
    let digitalis_bridge = digitalis_dir.join("libberberis_arm64.so");
    if facts.digitalis && !cfg!(target_arch = "x86_64") {
        return Err("Packaged Digitalis ARM64 translation requires an x86_64 host".to_owned());
    }
    if facts.digitalis {
        let android_lib = &native_dir;
        if !android_lib.is_dir()
            || fs::read_dir(android_lib)
                .map_err(|err| format!("Cannot read android-lib: {err}"))?
                .next()
                .is_none()
        {
            return Err("Missing Android ARM64 native libraries for Digitalis".to_owned());
        }
        for req in [
            digitalis_bridge.clone(),
            digitalis_dir.join("libberberis_proxy_libc.so"),
            digitalis_dir.join("libberberis_proxy_libm.so"),
        ] {
            require_file(&req)?;
        }
    } else if facts.native {
        let android_lib = &native_dir;
        if !android_lib.is_dir()
            || fs::read_dir(android_lib)
                .map_err(|err| format!("Cannot read android-lib: {err}"))?
                .next()
                .is_none()
        {
            return Err("Missing Android native libraries".to_owned());
        }
        for req in [
            lib.join("libshiraz-android-fonts.so"),
            lib.join("libshiraz-android-process.so"),
            lib.join("libjnigraphics.so"),
            share.join("fonts/android-fonts.xml"),
            share.join("bionic_translation/cfg.d/bionic_translation.cfg"),
            share.join("bionic_translation/cfg.d/shiraz-host.cfg"),
        ] {
            require_file(&req)?;
        }
    }

    #[cfg(target_os = "linux")]
    let host_mesa = if !in_flatpak
        && std::env::var_os("SHIRAZ_FORCE_SOFTWARE_GL").as_deref() != Some(OsStr::new("1"))
        && std::env::var_os("LIBGL_ALWAYS_SOFTWARE").as_deref() != Some(OsStr::new("1"))
        && !shiraz_sandbox::linux_landlock::render_nodes().is_empty()
    {
        host_mesa::HostMesa::detect()
    } else {
        None
    };
    #[cfg(not(target_os = "linux"))]
    let host_mesa: Option<host_mesa::HostMesa> = None;
    let library_path = if let Some(host) = &host_mesa {
        let mut paths = host.search.clone();
        paths.push(lib.clone());
        std::env::join_paths(paths)
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .into_owned()
    } else {
        library_path
    };
    let effective_library_path = if facts.digitalis {
        format!("{}:{library_path}", digitalis_dir.display())
    } else {
        library_path
    };
    let (heap_mib, init_heap_mib) = parse_heap_settings()?;

    let data = match &opts.data_dir {
        Some(dir) => absolute_canonical(dir, "data directory")?,
        None => resolve_xdg("XDG_DATA_HOME", ".local/share")?
            .join("shiraz-apps")
            .join(&facts.package),
    };
    let cache = resolve_xdg("XDG_CACHE_HOME", ".cache")?
        .join("shiraz-apps")
        .join(&facts.package);
    let state = resolve_xdg("XDG_STATE_HOME", ".local/state")?
        .join("shiraz-apps")
        .join(&facts.package);
    let data = absolute_canonical(&data, "data directory")?;
    let cache = absolute_canonical(&cache, "cache directory")?;
    let state = absolute_canonical(&state, "state directory")?;
    if [&data, &cache, &state]
        .iter()
        .any(|path| path.starts_with(root) || path.starts_with(payload_root))
    {
        return Err("Writable directories must be outside AppDir".to_owned());
    }

    let snapshot = if opts.snapshot != "-" {
        let req = absolute_canonical(Path::new(&opts.snapshot), "snapshot")?;
        let is_ppm = req.extension() == Some(OsStr::new("ppm"));
        let already_exists = fs::symlink_metadata(&req).is_ok();
        if !is_ppm || req.starts_with(root) || req.starts_with(payload_root) || already_exists {
            return Err("Snapshot must be a new .ppm file outside AppDir".to_owned());
        }
        if !req.parent().is_some_and(Path::is_dir) {
            return Err("Snapshot parent directory does not exist".to_owned());
        }
        req.to_string_lossy().into_owned()
    } else {
        "-".to_owned()
    };

    // Apply optional namespaces BEFORE PR_SET_NO_NEW_PRIVS, seccomp, or Landlock.
    #[cfg(target_os = "linux")]
    if !in_flatpak
        && !opts.no_sandbox
        && std::env::var_os("SHIRAZ_SANDBOX_NAMESPACES").as_deref() == Some(OsStr::new("1"))
    {
        use shiraz_sandbox::linux_namespaces::{LinuxNamespaceConfig, apply_linux_namespaces};
        let ns_cfg = LinuxNamespaceConfig {
            user: true,
            uts: true,
            ipc: true,
            net: opts.no_internet,
        };
        apply_linux_namespaces(&ns_cfg)
            .map_err(|err| format!("Linux namespace sandbox failed: {err}"))?;
    }

    // Close inherited sockets and install seccomp-BPF (fails closed on any error).
    if opts.no_internet {
        offline::restrict_internet()?;
    }

    fs::create_dir_all(&data).map_err(|err| format!("Cannot create data dir: {err}"))?;
    fs::create_dir_all(&cache).map_err(|err| format!("Cannot create cache dir: {err}"))?;
    let _session_lock = open_and_lock_session(&data)?;
    let (first_install, last_update) = update_install_timestamps(&data, &facts.sha256)?;

    let runs = cache.join("runs");
    fs::create_dir_all(&runs).map_err(|err| format!("Cannot create runs dir: {err}"))?;
    if !fs::symlink_metadata(&runs).is_ok_and(|m| m.is_dir()) {
        return Err("Invalid AppImage run directory".to_owned());
    }
    #[cfg(unix)]
    clean_finished_runs(&runs);
    let work_temp = tempfile::Builder::new()
        .prefix("run-")
        .tempdir_in(&runs)
        .map_err(|err| format!("create run directory: {err}"))?;
    #[cfg(unix)]
    let _run_lease = {
        // Publish the marker only after the lease is held. Two data
        // directories for one package may start at the same time.
        let pending = work_temp.path().join(".pending-lease");
        let file = inherit_lock(&pending)?;
        fs::rename(&pending, work_temp.path().join(".shiraz-run-lease"))
            .map_err(|err| format!("publish run lease: {err}"))?;
        file
    };
    let work = work_temp.keep();
    // Open logs before confinement. No access to the state tree is required.
    let log_root = state.join("runs");
    fs::create_dir_all(&log_root).map_err(|err| format!("Cannot create log root: {err}"))?;
    let logs = log_root.join(work.file_name().ok_or("Missing run identifier")?);
    if state != cache {
        fs::create_dir(&logs).map_err(|err| format!("Cannot create log directory: {err}"))?;
    }
    for child in ["tmp", "home", "cache", "android-data/dalvik-cache"] {
        fs::create_dir_all(work.join(child))
            .map_err(|err| format!("Cannot create run subdir {child}: {err}"))?;
    }

    let mut metadata = read_limited_text(&app.join("application.properties"), 4 * 1024 * 1024)?;
    if !metadata.is_empty() && !metadata.ends_with('\n') {
        metadata.push('\n');
    }
    for (k, v) in [
        (
            "sourceDir",
            app.join("original.apk").to_string_lossy().into_owned(),
        ),
        ("dataDir", data.to_string_lossy().into_owned()),
        ("firstInstallTime", first_install.to_string()),
        ("lastUpdateTime", last_update.to_string()),
    ] {
        metadata.push_str(&format!("{k}={}\n", properties_escape(&v)));
    }
    if facts.native {
        metadata.push_str(&format!(
            "nativeLibraryDir={}\n",
            properties_escape(&native_dir.to_string_lossy())
        ));
    }
    let properties = work.join("application.properties");
    atomic_write_private(&properties, metadata.as_bytes())
        .map_err(|err| format!("Cannot write application.properties: {err}"))?;

    configure_runtime_env(
        root,
        &native_dir,
        host_mesa.as_ref(),
        &usr,
        &share,
        &lib,
        &art,
        &work,
        &cache,
        &boot,
        &effective_library_path,
        &facts,
        in_flatpak,
        opts.no_internet,
    )?;

    let mut args = vec![
        active_loader.to_string_lossy().into_owned(),
        "--library-path".to_owned(),
        effective_library_path,
        art.join("bin/dalvikvm").to_string_lossy().into_owned(),
        format!("-Xmx{heap_mib}m"),
        "-Xgc:CMS".to_owned(),
        "-XX:BackgroundGC=CMS".to_owned(),
        "-XX:DisableHSpaceCompactForOOM".to_owned(),
        format!("-Xbootclasspath:{boot}"),
        "-Xnoimage-dex2oat".to_owned(),
        if mode == "jit" {
            "-Xusejit:true".to_owned()
        } else {
            "-Xusejit:false".to_owned()
        },
    ];
    if let Some(init_mb) = init_heap_mib {
        args.insert(4, format!("-Xms{init_mb}m"));
    }
    if mode == "interpreter" {
        args.push("-Xint".to_owned());
    }
    if facts.digitalis {
        args.push(format!("-XX:NativeBridge={}", digitalis_bridge.display()));
    } else if facts.native {
        args.insert(1, "--preload".to_owned());
        args.insert(
            2,
            "libshiraz-android-fonts.so:libshiraz-android-process.so".to_owned(),
        );
    }
    if (facts.aot || runtime_base_aot) && (mode != "interpreter" || browser_runtime) {
        let logical = BOOT_JARS
            .iter()
            .map(|j| format!("/shiraz/boot/{j}"))
            .collect::<Vec<_>>()
            .join(":");
        args.push(format!("-Xbootclasspath-locations:{logical}"));
        args.push(format!(
            "-Ximage:{}",
            art.join("framework/boot.art").display()
        ));
        if facts.aot {
            args.push("-Xno-dex-file-fallback".to_owned());
        }
    }
    if std::env::var_os("SHIRAZ_TRACE_AOT").as_deref() == Some(OsStr::new("1")) {
        args.push("-verbose:oat".to_owned());
    }
    if std::env::var_os("SHIRAZ_CHECK_JNI").as_deref() == Some(OsStr::new("1")) {
        args.push("-Xcheck:jni".to_owned());
    }

    let java_lib_path = if facts.native {
        format!("{}:{}", lib.display(), native_dir.display())
    } else {
        lib.to_string_lossy().into_owned()
    };
    args.extend([
        if browser_runtime {
            "-Xcompiler:none".to_owned()
        } else {
            format!("-Xcompiler:{}", usr.join("bin/dex2oat").display())
        },
        format!("-Djava.library.path={java_lib_path}"),
        format!(
            "-Dshiraz.frameworkResources={}",
            share.join("framework-res.apk").display()
        ),
        format!("-Dshiraz.speechData={}", share.display()),
        format!(
            "-Djavax.net.ssl.trustStore={}",
            share.join("cacerts.jks").display()
        ),
        "-Djavax.net.ssl.trustStoreType=JKS".to_owned(),
        "-Djavax.net.ssl.trustStorePassword=changeit".to_owned(),
        "-Dshiraz.hostTrustStoreFallback=true".to_owned(),
        format!("-Djava.io.tmpdir={}", work.join("tmp").display()),
        format!("-Duser.home={}", work.join("home").display()),
        "-cp".to_owned(),
        format!(
            "{}:{}",
            share.join("shiraz-framework.jar").display(),
            app.join("original.apk").display()
        ),
        "shiraz.runtime.ActivityRunner".to_owned(),
        facts.package.clone(),
        facts.application.clone(),
        facts.activity.clone(),
        opts.width.to_string(),
        opts.height.to_string(),
        opts.frames.to_string(),
        data.to_string_lossy().into_owned(),
        snapshot.clone(),
        properties.to_string_lossy().into_owned(),
    ]);

    eprintln!(
        "Launching {} with Shiraz {}\nApp data: {}\nCache: {}\nLogs: {}",
        facts.package,
        facts.version,
        data.display(),
        cache.display(),
        logs.display()
    );

    #[cfg(unix)]
    if !browser_runtime {
        redirect_stdio_to_logs(&logs)?;
    }

    std::env::set_current_dir(&data).map_err(|err| format!("enter app data directory: {err}"))?;

    #[cfg(target_os = "linux")]
    if !in_flatpak && !opts.no_sandbox {
        apply_appimage_sandbox(root, payload_root, &data, &cache, &snapshot)?;
    }

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = Command::new(&args[0]).args(&args[1..]).exec();
        Err(format!("launch ART: {err}"))
    }
    #[cfg(not(unix))]
    {
        let status = Command::new(&args[0])
            .args(&args[1..])
            .status()
            .map_err(|err| format!("launch ART: {err}"))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("ART exited with status {status}"))
        }
    }
}

fn run() -> Result<(), String> {
    #[cfg(unix)]
    // SAFETY: `umask` sets the calling process file-creation mask and cannot fail.
    unsafe {
        libc::umask(0o077);
    }

    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if raw_args == ["--launcher-version"] {
        // Also lets the base builder reject a stale binary without executing
        // a launcher from the supplied tarball.
        print!(
            "{}",
            concat!(
                "Shiraz Rust AppImage launcher ",
                include_str!("../../../../VERSION")
            )
        );
        return Ok(());
    }
    let opts = parse_args(&raw_args)?;
    if opts.help {
        print!("{HELP_TEXT}");
        return Ok(());
    }

    let (root, packaged_layout) = resolve_appdir(opts.appdir.as_deref())?;
    if opts.diagnose {
        return run_diagnose(&root, packaged_layout, &opts);
    }

    // Keep the mounted runtime and the content-addressed APK payload separate.
    // Landlock follows links to the original files. A temporary symlink farm would
    // grant access to neither source, and exec would leave it behind after exit.
    let payload_root = if let Some(appimage) =
        std::env::var_os("APPIMAGE").filter(|v| !v.is_empty())
        && let Some((footer, payload)) = overlay::read_verified_payload(Path::new(&appimage))
            .map_err(|err| format!("SHIRAZ01 overlay verification failed: {err}"))?
    {
        let cache_base = resolve_xdg("XDG_CACHE_HOME", ".cache")?.join("shiraz-apps/overlays");
        overlay::extract_overlay_atomic(&payload, &cache_base, &footer.sha256)
            .map_err(|err| format!("SHIRAZ01 overlay extraction failed: {err}"))?
    } else {
        root.clone()
    };
    launch_app(&root, &payload_root, &opts)
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("Shiraz launcher: {msg}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appimage_uses_the_same_egl_dispatcher_as_sdl() {
        let bundle = tempfile::tempdir().unwrap();
        let lib = bundle.path();
        fs::write(lib.join("libEGL_mesa_host.so.1"), b"alias").unwrap();
        fs::write(lib.join("libEGL_shiraz.so.1"), b"bridge").unwrap();
        assert_eq!(egl_dispatcher(lib, false), None);
        let egl = lib.join("libEGL.so.1");
        fs::write(&egl, b"dispatcher").unwrap();
        assert_eq!(egl_dispatcher(lib, false), Some(egl));
    }

    #[cfg(unix)]
    #[test]
    fn run_cleanup_preserves_active_sessions_unknown_files_and_link_targets() {
        let parent = tempfile::tempdir().unwrap();
        let runs = parent.path();
        let work = runs.join("run-ABC123");
        fs::create_dir(&work).unwrap();
        let lease = inherit_lock(&work.join(".shiraz-run-lease")).unwrap();
        let unrelated = runs.join("run-other1");
        fs::create_dir(&unrelated).unwrap();
        fs::write(unrelated.join("keep"), b"keep").unwrap();
        std::os::unix::fs::symlink(&unrelated, work.join("tmp")).unwrap();
        fs::write(work.join("application.properties"), b"runtime").unwrap();
        fs::write(work.join("stdout.log"), b"log").unwrap();
        clean_finished_runs(runs);
        assert!(work.join("application.properties").is_file());
        drop(lease);
        clean_finished_runs(runs);
        assert!(!work.join("application.properties").exists());
        assert_eq!(fs::read(unrelated.join("keep")).unwrap(), b"keep");
        assert!(work.join("stdout.log").is_file());
    }

    #[test]
    fn parse_args_handles_help_before_everything() {
        let opts = parse_args(&["--help".to_owned()]).expect("help");
        assert!(opts.help);
        let opts2 = parse_args(&["-h".to_owned()]).expect("short help");
        assert!(opts2.help);
        // Even alongside unknown options, --help wins like app_run.cpp.
        let opts3 = parse_args(&["--bogus".to_owned(), "--help".to_owned()]).expect("help wins");
        assert!(opts3.help);
    }

    #[test]
    fn parse_args_rejects_conflicting_sandbox_and_offline_flags() {
        let err = parse_args(&["--no-sandbox".to_owned(), "--no-internet".to_owned()])
            .expect_err("must reject --no-sandbox + --no-internet");
        assert!(err.contains("--no-sandbox"));
        assert!(err.contains("--no-internet"));

        let err2 = parse_args(&["--sandbox".to_owned(), "--no-sandbox".to_owned()])
            .expect_err("must reject --sandbox + --no-sandbox");
        assert!(err2.contains("--sandbox"));
    }

    #[test]
    fn parse_launch_properties_validates_fields() {
        let valid = "\
package=com.example.demo
application=com.example.demo.App
activity=com.example.demo.MainActivity
sha256=0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef
version=1.2.3
aot=true
";
        let facts = parse_launch_properties(valid).expect("valid props");
        assert_eq!(facts.package, "com.example.demo");
        assert!(facts.aot);
        assert!(!facts.native);
        assert!(!facts.digitalis);

        assert!(parse_launch_properties("package=com.example\n").is_err());
        assert!(parse_launch_properties(&valid.replace("1.2.3", "1.2")).is_err());
        assert!(parse_launch_properties(&valid.replace("true", "maybe")).is_err());
    }

    #[test]
    fn properties_escape_matches_java_format() {
        assert_eq!(
            properties_escape("a b=c:d#e!f\\g\n"),
            "a\\ b\\=c\\:d\\#e\\!f\\\\g\\n"
        );
    }
}
