// SPDX-License-Identifier: GPL-3.0-only
//! ART runtime input resolution, command/env builders, and direct activity preparation
//! (`src/shiraz/runtime.py`).

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::fd::RawFd;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_aot::art_isa_for_machine;
use shiraz_apk::{ApkReport, Manifest, application_metadata_for_apk};
use shiraz_platform::abi::{Abi, current_machine, native_abi, supports_native_abis};
use shiraz_platform::lock::atomic_write_file;
use shiraz_platform::nix_env::ensure_nix_runtime_env;
use shiraz_platform::paths::{darwin_socket_directory, resolve_non_strict};
use shiraz_play_services::POLICY_VAR;
use shiraz_types::{HostOs, LogLevel, is_valid_java_name};
use shiraz_wire::properties::properties_text;

use crate::darwin::{
    DARWIN_FONTCONFIG_FILE, DARWIN_FRAME_CRITICAL, DARWIN_JARS, DARWIN_LIBRARIES, DARWIN_OPTIONAL,
    DARWIN_PREFERRED_FONTS, DARWIN_STRIPPED_ENV, darwin_gles_environment,
};
use crate::error::{ArtError, Result};
use crate::native_payload::extract_native;
use crate::profile::{
    native_build_environment_for_sdk, read_version, selected_device_profile_for_abi,
    validate_device_profile_for_abi,
};
use crate::session_locks::{PackageSessionGuard, package_session};

pub const JARS: [&str; 5] = [
    "core-oj-hostdex.jar",
    "core-libart-hostdex.jar",
    "okhttp-hostdex.jar",
    "bouncycastle-hostdex.jar",
    "wolfssljni-hostdex.jar",
];

pub const BUNDLED_FONTS: [&str; 12] = [
    "NotoSansArabic-Regular.ttf",
    "NotoSansArabic-Bold.ttf",
    "NotoSansHebrew-Regular.ttf",
    "NotoSansHebrew-Bold.ttf",
    "NotoSans-Regular.ttf",
    "NotoSans-Bold.ttf",
    "NotoSansSymbols-Regular.ttf",
    "NotoSansSymbols2-Regular.ttf",
    "NotoColorEmoji.ttf",
    "LICENSE",
    "NotoColorEmoji-LICENSE.txt",
    "NotoEmoji-OFL.txt",
];

pub const SENSITIVE_HOST_ENV: [&str; 11] = [
    "SHIRAZ_CAMERA_FD",
    "SHIRAZ_MICROPHONE_FD",
    "SHIRAZ_CAMERA_DEVICE_ONLY",
    "SHIRAZ_PICKER_FD",
    "SHIRAZ_BROKER_FD",
    "SHIRAZ_PACKAGE_UID",
    "SHIRAZ_SERVICE_CALLER_UID",
    "SHIRAZ_ACTIVITY_FD",
    "SHIRAZ_ACTIVITY_CALLER_UID",
    "SHIRAZ_PROCESS_CONTROL_FD",
    "SHIRAZ_GUEST_CACHE_CATALOG_FD",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeInputs {
    pub vm: PathBuf,
    pub framework: PathBuf,
    pub framework_resources: PathBuf,
    pub required: Vec<PathBuf>,
    pub optional: Vec<PathBuf>,
}

/// Validates and maps `SHIRAZ_ART_MODE` (`"interpreter"` | `"jit"`) to ART flags.
pub fn art_execution_options(mode: &str) -> Result<Vec<String>> {
    match mode {
        "interpreter" => Ok(vec!["-Xint".to_owned(), "-Xusejit:false".to_owned()]),
        "jit" => Ok(vec!["-Xusejit:true".to_owned()]),
        _ => Err(ArtError::Format(
            "SHIRAZ_ART_MODE must be interpreter or jit".to_owned(),
        )),
    }
}

// Source checkouts can build both runtimes in the same directory. Keep the
// legacy library intact for other launchers. Packaged trees already install
// their chosen implementation under the stable hyphenated name.
fn process_library(root: &Path) -> &'static str {
    let rust = "libshiraz_android_process.so";
    if root.join("build").join(rust).is_file() {
        rust
    } else {
        "libshiraz-android-process.so"
    }
}

/// Resolves ART VM, framework JAR/resources, required libs, and optional libs (`runtime.py:935-994`).
pub fn runtime_inputs(
    system: HostOs,
    root: &Path,
    host: &Path,
    execution_mode: &str,
) -> Result<RuntimeInputs> {
    let framework = root.join("build/shiraz-framework.jar");
    let framework_resources = root.join("build/framework-res/framework-res.apk");

    if system == HostOs::Darwin {
        let vm = host.join("bin/dalvikvm");
        let mut required = Vec::with_capacity(40);
        required.push(vm.clone());
        for jar in DARWIN_JARS {
            required.push(host.join("framework").join(jar));
        }
        required.push(framework.clone());
        required.push(framework_resources.clone());
        for name in DARWIN_FRAME_CRITICAL {
            required.push(root.join(DARWIN_LIBRARIES).join(name));
        }
        required.push(host.join("lib64/libandroidfw.so"));
        for name in BUNDLED_FONTS.iter().chain(DARWIN_PREFERRED_FONTS.iter()) {
            required.push(root.join(".local/share/shiraz/fonts").join(name));
        }
        required.push(root.join(DARWIN_FONTCONFIG_FILE));
        required.push(root.join(DARWIN_LIBRARIES).join("libshiraz-trust.so"));
        required.push(root.join(DARWIN_LIBRARIES).join("libshiraz-network.so"));
        required.push(host.join("lib64/libwolfssljni.so"));

        let optional = DARWIN_OPTIONAL
            .iter()
            .map(|name| root.join(DARWIN_LIBRARIES).join(name))
            .collect();
        return Ok(RuntimeInputs {
            vm,
            framework,
            framework_resources,
            required,
            optional,
        });
    }

    let vm64 = host.join("bin/dalvikvm64");
    let vm = if vm64.is_file() {
        vm64
    } else {
        host.join("bin/dalvikvm")
    };
    let mut required = vec![
        root.join("build/libshiraz-capture.so"),
        root.join("build/libshiraz-speech.so"),
        root.join(".local/share/espeak-ng-data/phondata"),
        vm.clone(),
        framework.clone(),
        framework_resources.clone(),
        host.join("lib64/libwolfssljni.so"),
        root.join(".local/lib/libwolfssl.so"),
        root.join("build/libshiraz-bitmap.so"),
        root.join("build/libshiraz-notifications.so"),
        root.join("build/libshiraz-sqlite.so"),
        root.join("build/libshiraz-audio.so"),
        root.join("build/libshiraz-text.so"),
        root.join("build/libshiraz-resources.so"),
        root.join("build").join(process_library(root)),
        host.join("lib64/libandroidfw.so"),
        root.join("build/libshiraz-host.so"),
        root.join("build/libshiraz-jni.so"),
        root.join("build/libandroid.so"),
        root.join("build/libandroid.so.0"),
        root.join("build/libEGL.so.1"),
    ];
    for jar in JARS {
        required.push(host.join("framework").join(jar));
    }
    required.push(root.join("build/libshiraz-power.so"));
    required.push(root.join("build/libshiraz-location.so"));
    required.push(root.join("build/libshiraz-trust.so"));
    required.push(root.join("build/libshiraz-gles1.so"));
    required.push(root.join("build/libshiraz-gles2.so"));
    for name in BUNDLED_FONTS {
        required.push(root.join(".local/share/shiraz/fonts").join(name));
    }
    if execution_mode == "jit" {
        required.push(host.join("lib64/libart-compiler.so"));
    }
    let mut optional = Vec::new();
    for name in [
        "libmediandk.so",
        "libsync.so",
        "liblog.so",
        "libjnigraphics.so",
        "libnativewindow.so",
    ] {
        let p = root.join("build").join(name);
        if p.exists() {
            optional.push(p);
        }
    }
    Ok(RuntimeInputs {
        vm,
        framework,
        framework_resources,
        required,
        optional,
    })
}

/// Ensures generated output `path` stays under `<root>/<directory>/` (`runtime.py:415-420`).
pub fn local_path(root: &Path, path: &Path, directory: &str) -> Result<PathBuf> {
    let resolved_root = resolve_non_strict(root)?;
    let target_dir = resolve_non_strict(&resolved_root.join(directory))?;
    let resolved_path = resolve_non_strict(path)?;
    if !target_dir.starts_with(&resolved_root) || !resolved_path.starts_with(&target_dir) {
        return Err(ArtError::Format(format!(
            "Generated output must stay under {directory}/"
        )));
    }
    Ok(resolved_path)
}

/// Resolve the default launch profile, including mandatory isolation. A
/// standalone runtime can be replaced or its cache cleared between launches.
pub fn app_data_path(
    root: &Path,
    package: &str,
    env: &BTreeMap<String, String>,
) -> Result<PathBuf> {
    profile_data_path(root, package, env, false)
}

pub(crate) fn profile_data_path(
    root: &Path,
    package: &str,
    env: &BTreeMap<String, String>,
    isolated: bool,
) -> Result<PathBuf> {
    if !is_valid_java_name(package) {
        return Err(ArtError::Format("Invalid package name".to_owned()));
    }
    let base = env
        .get("SHIRAZ_DATA_ROOT")
        .filter(|value| !value.is_empty())
        .map(Path::new)
        .unwrap_or(root);
    let scope = if isolated || crate::art_runner::requires_isolation(package) {
        "data/isolated/apps"
    } else {
        "data/apps"
    };
    let expected = resolve_non_strict(base)?.join(scope).join(package);
    if local_path(base, &expected, "data")? != expected || expected.is_symlink() {
        return Err(ArtError::Format(
            "App data must not alias another profile".into(),
        ));
    }
    Ok(expected)
}

pub(crate) fn create_app_data(path: &Path) -> Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)?;
    Ok(())
}

pub(crate) fn add_android_preloads(root: &Path, env: &mut BTreeMap<String, String>) {
    let names = [
        process_library(root),
        "libandroid.so",
        "libshiraz-resources.so",
        "libshiraz-android-fonts.so",
    ];
    // ld.so splits --preload at both colons and spaces. The standalone loader
    // already searches the private library and build directories before APK code.
    let mut preload = if env.contains_key("SHIRAZ_STANDALONE_EXE") {
        names.join(":")
    } else {
        names
            .map(|name| root.join("build").join(name).display().to_string())
            .join(":")
    };
    if let Some(existing) = env.get("LD_PRELOAD").filter(|s| !s.is_empty()) {
        preload.push(':');
        preload.push_str(existing);
    }
    env.insert("LD_PRELOAD".to_owned(), preload);
}

/// Normalizes a declared Android process name without accepting paths/argv (`runtime.py:1510-1518`).
pub fn normalize_process_name(package: &str, process: &str) -> Result<String> {
    if process.is_empty() || process.len() > 1024 {
        return Err(ArtError::Format(
            "Invalid component process name".to_owned(),
        ));
    }
    let normalized = if process.starts_with(':') {
        format!("{package}{process}")
    } else {
        process.to_owned()
    };
    let colon_prefix = format!("{package}:");
    let suffix = normalized
        .strip_prefix(&colon_prefix)
        .unwrap_or(&normalized);
    if !is_valid_java_name(suffix) {
        return Err(ArtError::Format(
            "Invalid component process name".to_owned(),
        ));
    }
    Ok(normalized)
}

/// Resolves the normalized process name for an activity or activity-alias (`runtime.py:1521-1533`).
pub fn activity_process_name(manifest: &Manifest, component: &str) -> Result<String> {
    let aliases: Vec<_> = manifest
        .activity_aliases
        .iter()
        .filter(|a| a.name == component)
        .collect();
    if aliases.len() > 1 {
        return Err(ArtError::Format(
            "Ambiguous activity process identity".to_owned(),
        ));
    }
    let implementation = aliases
        .first()
        .map(|a| a.target.as_str())
        .unwrap_or(component);
    let activities: Vec<_> = manifest
        .activities
        .iter()
        .filter(|a| a.name == implementation)
        .collect();
    if activities.len() > 1 || (!manifest.activities.is_empty() && activities.is_empty()) {
        return Err(ArtError::Format(
            "Activity process target unavailable".to_owned(),
        ));
    }
    let declared = activities
        .first()
        .map(|a| a.process.as_str())
        .filter(|s| !s.is_empty());
    let app_proc = manifest
        .application_info
        .app
        .as_ref()
        .map(|a| a.process_name.as_str())
        .filter(|s| !s.is_empty());
    let raw = declared.or(app_proc).unwrap_or(manifest.package.as_str());
    normalize_process_name(&manifest.package, raw)
}

pub(crate) fn manifest_bool(raw: Option<&str>, default: bool) -> bool {
    match raw {
        Some(v) => v.eq_ignore_ascii_case("true"),
        None => default,
    }
}

/// Validates and selects an explicit activity or activity-alias (`runtime.py:1536-1556`).
pub fn explicit_activity(manifest: &Manifest, component: &str) -> Result<String> {
    if component.len() > 1024 || !is_valid_java_name(component) {
        return Err(ArtError::Format(
            "Invalid explicit activity component".to_owned(),
        ));
    }
    let direct: Vec<_> = manifest
        .activities
        .iter()
        .filter(|a| a.name == component)
        .collect();
    let aliases: Vec<_> = manifest
        .activity_aliases
        .iter()
        .filter(|a| a.name == component)
        .collect();
    if direct.len() + aliases.len() != 1 {
        return Err(ArtError::Format("Explicit activity unavailable".to_owned()));
    }
    let enabled = if let Some(act) = direct.first() {
        manifest_bool(act.enabled.as_deref(), true)
    } else if let Some(alias) = aliases.first() {
        manifest_bool(alias.enabled.as_deref(), true)
    } else {
        false
    };
    if !enabled {
        return Err(ArtError::Format("Explicit activity unavailable".to_owned()));
    }
    if let Some(alias) = aliases.first() {
        let targets = manifest
            .activities
            .iter()
            .filter(|a| a.name == alias.target)
            .count();
        if targets != 1 {
            return Err(ArtError::Format(
                "Explicit activity alias target unavailable".to_owned(),
            ));
        }
    }
    let _ = activity_process_name(manifest, component)?;
    Ok(component.to_owned())
}

pub(crate) fn detect_pipewire_alsa(
    env: &BTreeMap<String, String>,
    root: &Path,
) -> Option<&'static str> {
    shiraz_platform::paths::pipewire_socket(env)?;
    let local_alsa = root.join(".local/lib/alsa-lib");
    [
        local_alsa.as_path(),
        Path::new("/usr/lib/x86_64-linux-gnu/alsa-lib"),
        Path::new("/usr/lib/aarch64-linux-gnu/alsa-lib"),
        Path::new("/usr/lib64/alsa-lib"),
        Path::new("/usr/lib/alsa-lib"),
    ]
    .iter()
    .any(|dir| dir.join("libasound_module_pcm_pipewire.so").is_file())
    .then_some("pipewire")
}

pub(crate) fn staged_aot_substitution(
    aot_dir: &str,
    isa: &str,
    framework: &Path,
    apk: Option<&Path>,
    apk_sha256: Option<&str>,
) -> (PathBuf, Option<PathBuf>) {
    let stage = Path::new(aot_dir).join("stage");
    let mut cp_framework = framework.to_path_buf();
    let staged_fw = stage.join("shiraz-framework.jar");
    let fw_odex = stage.join("oat").join(isa).join("shiraz-framework.odex");
    if staged_fw.exists()
        && fw_odex.is_file()
        && let (Ok(sf), Ok(f)) = (
            std::fs::canonicalize(&staged_fw),
            std::fs::canonicalize(framework),
        )
        && sf == f
    {
        cp_framework = staged_fw;
    }

    let cp_apk = match (apk, apk_sha256) {
        (Some(apk_path), Some(sha)) => {
            let mut chosen = apk_path.to_path_buf();
            let staged_apk = stage.join(format!("{sha}.apk"));
            let apk_odex = stage.join("oat").join(isa).join(format!("{sha}.odex"));
            if staged_apk.exists()
                && apk_odex.is_file()
                && let (Ok(sa), Ok(a)) = (
                    std::fs::canonicalize(&staged_apk),
                    std::fs::canonicalize(apk_path),
                )
                && sa == a
            {
                chosen = staged_apk;
            }
            Some(chosen)
        }
        _ => None,
    };

    (cp_framework, cp_apk)
}

pub(crate) fn compute_gc_and_boot_aot_args(
    environ: &BTreeMap<String, String>,
    execution_options: &[String],
    machine: &str,
    fast_gc_default: &str,
    check_jni_default: &str,
) -> (Vec<String>, Vec<String>, Vec<String>, Vec<String>) {
    let mut aot_args = Vec::new();
    let aot_dir_raw = environ
        .get("SHIRAZ_AOT_DIR")
        .map(|s| s.trim())
        .unwrap_or("");
    let has_xint = execution_options.iter().any(|o| o == "-Xint");
    if !aot_dir_raw.is_empty()
        && !has_xint
        && let Ok(isa) = art_isa_for_machine(machine)
    {
        let boot_art_dir = Path::new(aot_dir_raw).join("boot");
        if boot_art_dir.join(isa).join("boot.art").is_file() {
            let logical_boot = JARS
                .iter()
                .map(|j| format!("/shiraz/boot/{j}"))
                .collect::<Vec<_>>()
                .join(":");
            aot_args.push(format!("-Xbootclasspath-locations:{logical_boot}"));
            aot_args.push(format!(
                "-Ximage:{}",
                boot_art_dir.join("boot.art").display()
            ));
        }
    }

    let mut gc_args = Vec::new();
    let fast_gc = environ
        .get("SHIRAZ_FAST_GC")
        .map(String::as_str)
        .unwrap_or(fast_gc_default);
    if fast_gc == "1" {
        let heap_mb = environ
            .get("SHIRAZ_ART_HEAP_MB")
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|&v| (128..=1024).contains(&v))
            .unwrap_or(512);
        let init_mb_raw = environ
            .get("SHIRAZ_ART_INIT_HEAP_MB")
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .map_or(96, |s| s.parse::<u32>().unwrap_or(heap_mb));
        let init_mb = init_mb_raw.clamp(16, heap_mb);
        let min_free_mb = environ
            .get("SHIRAZ_ART_HEAP_MIN_FREE_MB")
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(16)
            .clamp(4, heap_mb);
        let max_free_mb = environ
            .get("SHIRAZ_ART_HEAP_MAX_FREE_MB")
            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(64)
            .clamp(min_free_mb, heap_mb);
        gc_args.extend([
            format!("-Xms{init_mb}m"),
            format!("-Xmx{heap_mb}m"),
            format!("-XX:HeapMinFree={min_free_mb}m"),
            format!("-XX:HeapMaxFree={max_free_mb}m"),
            "-Xgc:CMS".to_owned(),
            "-XX:BackgroundGC=CMS".to_owned(),
            "-XX:DisableHSpaceCompactForOOM".to_owned(),
        ]);
    }

    let check_jni = environ
        .get("SHIRAZ_CHECK_JNI")
        .map(String::as_str)
        .unwrap_or(check_jni_default);
    let check_jni_args = if check_jni == "0" {
        Vec::new()
    } else {
        vec!["-Xcheck:jni".to_owned()]
    };

    let trace_aot_args = if environ.get("SHIRAZ_TRACE_AOT").map(String::as_str) == Some("1") {
        vec!["-verbose:oat".to_owned()]
    } else {
        Vec::new()
    };

    (aot_args, gc_args, check_jni_args, trace_aot_args)
}

#[derive(Debug, Clone)]
pub struct LaunchCommandSpec {
    pub system: HostOs,
    pub root: PathBuf,
    pub host: PathBuf,
    pub environ: BTreeMap<String, String>,
    pub vm: PathBuf,
    pub classpath: String,
    pub framework_resources: PathBuf,
    pub work: PathBuf,
    pub data: PathBuf,
    pub app_lib: PathBuf,
    pub metadata: PathBuf,
    pub package: String,
    pub app: String,
    pub activity: String,
    pub width: u32,
    pub height: u32,
    pub frames: Option<u32>,
    pub snapshot: Option<PathBuf>,
    pub log_level: LogLevel,
    pub execution_options: Vec<String>,
    pub device_profile: Option<PathBuf>,
    pub profile_values: BTreeMap<String, String>,
    pub digitalis: Option<PathBuf>,
    pub version: String,
    pub gles: bool,
    pub guest_bridge: Option<PathBuf>,
    pub service_process: Option<String>,
    pub service_fd: Option<RawFd>,
    pub service_density: u32,
    pub service_shared: bool,
    pub receiver: bool,
    pub job: bool,
    pub activity_process: Option<String>,
    pub machine: Option<String>,
}

impl Default for LaunchCommandSpec {
    fn default() -> Self {
        Self {
            system: HostOs::current().unwrap_or(HostOs::Linux),
            root: PathBuf::new(),
            host: PathBuf::new(),
            environ: BTreeMap::new(),
            vm: PathBuf::new(),
            classpath: String::new(),
            framework_resources: PathBuf::new(),
            work: PathBuf::new(),
            data: PathBuf::new(),
            app_lib: PathBuf::new(),
            metadata: PathBuf::new(),
            package: String::new(),
            app: "android.app.Application".to_owned(),
            activity: String::new(),
            width: 360,
            height: 640,
            frames: None,
            snapshot: None,
            log_level: LogLevel::Info,
            execution_options: vec!["-Xint".to_owned(), "-Xusejit:false".to_owned()],
            device_profile: None,
            profile_values: BTreeMap::new(),
            digitalis: None,
            version: "0.0.0".to_owned(),
            gles: false,
            guest_bridge: None,
            service_process: None,
            service_fd: None,
            service_density: 160,
            service_shared: false,
            receiver: false,
            job: false,
            activity_process: None,
            machine: None,
        }
    }
}

fn window_defaults(env: &mut BTreeMap<String, String>, package: &str, width: u32, height: u32) {
    for (key, value) in shiraz_platform::window_environment(package) {
        env.insert(key.to_owned(), value);
    }
    if let Some(cpus) = shiraz_platform::perf_boost::mobile_input_cpus(env, None) {
        env.insert("SHIRAZ_INPUT_CPUS".to_owned(), cpus);
    }
    map_buffer_defaults(env, package, width, height);
}

// Mesa Iris can spend hundreds of milliseconds reclaiming cached buffer
// objects during large OsmAnd map redraws. Small views benefit from reuse.
fn map_buffer_defaults(env: &mut BTreeMap<String, String>, package: &str, width: u32, height: u32) {
    if !matches!(package, "net.osmand" | "net.osmand.plus" | "net.osmand.dev")
        || u64::from(width) * u64::from(height) < 1_000_000
        || env.contains_key("bo_reuse")
        || env.contains_key("LIBGL_ALWAYS_SOFTWARE")
    {
        return;
    }
    let intel = match env.get("MESA_LOADER_DRIVER_OVERRIDE") {
        Some(driver) => driver == "iris",
        None => std::fs::read_to_string("/sys/class/drm/renderD128/device/vendor")
            .is_ok_and(|vendor| vendor.trim() == "0x8086"),
    };
    if intel {
        env.insert("bo_reuse".to_owned(), "0".to_owned());
    }
}

/// Builds the ART command argv and environment without mutating the filesystem (`runtime.py:1086-1368`).
pub fn launch_command(spec: &LaunchCommandSpec) -> Result<(Vec<String>, BTreeMap<String, String>)> {
    launch_command_with_boot(spec, None)
}

pub(crate) fn launch_command_with_boot(
    spec: &LaunchCommandSpec,
    boot_extension: Option<&Path>,
) -> Result<(Vec<String>, BTreeMap<String, String>)> {
    let service = spec.service_process.is_some();
    let activity_process = if let Some(ref ap) = spec.activity_process {
        if service {
            return Err(ArtError::Format(
                "Activity and service process identities conflict".to_owned(),
            ));
        }
        Some(normalize_process_name(&spec.package, ap)?)
    } else {
        None
    };

    if spec.receiver && (!service || spec.service_shared) {
        return Err(ArtError::Format(
            "Receiver requires a dedicated headless process".to_owned(),
        ));
    }
    if spec.job && (!service || spec.service_shared || spec.receiver) {
        return Err(ArtError::Format(
            "Job requires a dedicated headless process".to_owned(),
        ));
    }
    if let Some(ref sp) = spec.service_process {
        let proc_check = sp.strip_prefix(':').unwrap_or(sp.as_str());
        if !is_valid_java_name(proc_check)
            || !is_valid_java_name(&spec.package)
            || !is_valid_java_name(&spec.app)
            || !is_valid_java_name(&spec.activity)
        {
            return Err(ArtError::Format(
                "Invalid service process or component name".to_owned(),
            ));
        }
        if spec.service_fd.is_none_or(|fd| fd < 3) {
            return Err(ArtError::Format(
                "Service launch requires a private inherited descriptor".to_owned(),
            ));
        }
        if !(1..=4096).contains(&spec.service_density) {
            return Err(ArtError::Format(
                "Invalid service display density".to_owned(),
            ));
        }
        if spec.frames.is_some() || spec.snapshot.is_some() {
            return Err(ArtError::Format(
                "Service launches do not support activity frames or snapshots".to_owned(),
            ));
        }
    } else if spec.service_fd.is_some() || spec.service_shared {
        return Err(ArtError::Format(
            "Service descriptor requires a service process".to_owned(),
        ));
    }

    let darwin = spec.system == HostOs::Darwin;
    let mut environ = spec.environ.clone();
    // The host decision travels in launch metadata. Never pass the internal
    // launcher/worker switch into the application's mutable environment.
    environ.remove(POLICY_VAR);
    if !darwin {
        ensure_nix_runtime_env(&mut environ, Some(&spec.root));
    }

    let jar_list = if darwin { &DARWIN_JARS } else { &JARS };
    let mut jars = jar_list
        .iter()
        .map(|name| {
            spec.host
                .join("framework")
                .join(name)
                .to_string_lossy()
                .into_owned()
        })
        .collect::<Vec<_>>();
    if let Some(overlay) = boot_extension {
        jars.insert(1, overlay.display().to_string());
        // A precompiled boot image is keyed to the unextended JAR list.
        environ.remove("SHIRAZ_AOT_DIR");
    }
    let boot = jars.join(":");

    let mut env: BTreeMap<String, String>;
    if darwin {
        env = environ
            .iter()
            .filter(|(k, _)| !DARWIN_STRIPPED_ENV.iter().any(|p| k.starts_with(p)))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        env.insert(
            "ANDROID_ROOT".to_owned(),
            spec.host.to_string_lossy().into_owned(),
        );
        env.insert(
            "ANDROID_DATA".to_owned(),
            spec.work
                .join("android-data")
                .to_string_lossy()
                .into_owned(),
        );
        env.insert(
            "XDG_CACHE_HOME".to_owned(),
            spec.work.join("cache").to_string_lossy().into_owned(),
        );
        env.insert("BOOTCLASSPATH".to_owned(), boot.clone());
        env.insert(
            "SHIRAZ_FONT_DIR".to_owned(),
            spec.root
                .join(".local/share/shiraz/fonts")
                .to_string_lossy()
                .into_owned(),
        );
        let sock_dir = darwin_socket_directory(&spec.root)?;
        env.insert(
            "SHIRAZ_LOCAL_SOCKET_DIR".to_owned(),
            sock_dir.to_string_lossy().into_owned(),
        );
        let fc_path = spec.root.join(DARWIN_FONTCONFIG_FILE);
        env.insert(
            "FONTCONFIG_FILE".to_owned(),
            fc_path.to_string_lossy().into_owned(),
        );
        if let Some(fc_parent) = fc_path.parent() {
            env.insert(
                "FONTCONFIG_PATH".to_owned(),
                fc_parent.to_string_lossy().into_owned(),
            );
        }
        env.insert(
            "XDG_DATA_DIRS".to_owned(),
            format!("{}:/usr/share", spec.root.join(".local/share").display()),
        );
    } else {
        let local_lib_dir = environ
            .get("SHIRAZ_LOCAL_LIB_DIR")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| spec.root.join(".local/lib"));
        env = environ.clone();
        env.insert(
            "ANDROID_ROOT".to_owned(),
            spec.host.to_string_lossy().into_owned(),
        );
        env.insert(
            "ANDROID_DATA".to_owned(),
            spec.work
                .join("android-data")
                .to_string_lossy()
                .into_owned(),
        );
        env.insert(
            "XDG_CACHE_HOME".to_owned(),
            spec.work.join("cache").to_string_lossy().into_owned(),
        );
        env.insert("BOOTCLASSPATH".to_owned(), boot.clone());
        env.insert(
            "LD_LIBRARY_PATH".to_owned(),
            format!(
                "{}:{}:{}:{}",
                spec.host.join("lib64").display(),
                local_lib_dir.display(),
                spec.root.join("build").display(),
                spec.app_lib.display()
            ),
        );
        env.insert(
            "BIONIC_LD_LIBRARY_PATH".to_owned(),
            spec.app_lib.to_string_lossy().into_owned(),
        );
        env.insert(
            "SHIRAZ_FONT_DIR".to_owned(),
            spec.root
                .join(".local/share/shiraz/fonts")
                .to_string_lossy()
                .into_owned(),
        );
        env.insert(
            "XDG_DATA_DIRS".to_owned(),
            format!("{}:/usr/share", spec.root.join(".local/share").display()),
        );
    }

    for key in ["SDL_VIDEODRIVER", "SDL_RENDER_DRIVER"] {
        if let Some(val) = env.remove(key) {
            env.entry(format!("SHIRAZ_HOST_{key}")).or_insert(val);
        }
    }

    if darwin {
        darwin_gles_environment(&mut env, &spec.root, spec.gles)?;
        env.remove("SHIRAZ_GUEST_EGL_SHIM");
        env.remove("SHIRAZ_GUEST_ANDROID_LIB_DIR");
        if spec.guest_bridge.is_some() {
            env.insert(
                "SHIRAZ_ANDROID_FONT_DIR".to_owned(),
                spec.root
                    .join(".local/share/shiraz/fonts")
                    .to_string_lossy()
                    .into_owned(),
            );
            env.insert(
                "SHIRAZ_GUEST_ANDROID_LIB_DIR".to_owned(),
                spec.root
                    .join(DARWIN_LIBRARIES)
                    .to_string_lossy()
                    .into_owned(),
            );
            if spec.gles {
                env.insert(
                    "SHIRAZ_GUEST_EGL_SHIM".to_owned(),
                    spec.root
                        .join(DARWIN_LIBRARIES)
                        .join("libEGL_shim.so")
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }

    env.remove("BERBERIS_GUEST_LD_LIBRARY_PATH");
    env.remove("SHIRAZ_DIGITALIS_BASE_LIBC");
    if let Some(ref digitalis) = spec.digitalis {
        if let Some(parent) = digitalis.parent() {
            let extensions = parent.join("rust");
            let mut paths = Vec::new();
            if extensions.is_dir() {
                paths.push(extensions);
                env.insert(
                    "SHIRAZ_DIGITALIS_BASE_LIBC".into(),
                    parent
                        .join("libberberis_proxy_libc.so")
                        .display()
                        .to_string(),
                );
            }
            paths.push(parent.to_path_buf());
            if let Some(ld) = env.get("LD_LIBRARY_PATH") {
                // Guest libraries are for Bionic, never the host ELF loader.
                paths.extend(std::env::split_paths(ld).filter(|dir| dir != &spec.app_lib));
            }
            let search = std::env::join_paths(paths)
                .map_err(|e| ArtError::Format(format!("Invalid Digitalis search path: {e}")))?;
            env.insert(
                "LD_LIBRARY_PATH".into(),
                search.to_string_lossy().into_owned(),
            );
        }
        env.insert(
            "BERBERIS_GUEST_LD_LIBRARY_PATH".to_owned(),
            spec.app_lib.to_string_lossy().into_owned(),
        );
    }

    if spec.system == HostOs::Linux && !service {
        window_defaults(&mut env, &spec.package, spec.width, spec.height);
    }
    let machine = spec.machine.clone().unwrap_or_else(current_machine);
    env.extend(native_build_environment_for_sdk(
        &spec.profile_values,
        &spec.version,
        if spec.digitalis.is_some() {
            "aarch64"
        } else {
            &machine
        },
        crate::managed_sdk::selected(&spec.environ)?,
    ));

    let trust_store: Vec<String> = environ
        .get("SHIRAZ_JAVA_TRUST_STORE")
        .filter(|s| !s.is_empty())
        .map(|s| vec![format!("-Djavax.net.ssl.trustStore={s}")])
        .unwrap_or_default();

    let runner_class = if spec.job {
        "shiraz.runtime.JobRunner"
    } else if spec.receiver {
        "shiraz.runtime.ReceiverRunner"
    } else if service {
        "shiraz.runtime.ServiceRunner"
    } else {
        "shiraz.runtime.ActivityRunner"
    };

    let mut tail = vec![format!(
        "-Dshiraz.frameworkResources={}",
        spec.framework_resources.display()
    )];
    if let Some(ref ap) = activity_process
        && ap != &spec.package
    {
        tail.push(format!("-Dshiraz.activityProcess={ap}"));
    }
    if let Some(ref dp) = spec.device_profile {
        tail.push(format!("-Dshiraz.deviceProfile={}", dp.display()));
    }
    tail.push(format!(
        "-Dshiraz.speechData={}",
        spec.root.join(".local/share").display()
    ));
    tail.push(format!(
        "-Djava.io.tmpdir={}",
        spec.work.join("tmp").display()
    ));
    tail.push(format!("-Duser.home={}", spec.work.join("home").display()));
    tail.push("-cp".to_owned());
    tail.push(spec.classpath.clone());
    tail.push(runner_class.to_owned());
    tail.push(spec.package.clone());
    tail.push(spec.app.clone());
    tail.push(spec.activity.clone());
    tail.push(spec.width.to_string());
    tail.push(spec.height.to_string());
    let dim_or_frames = if service {
        spec.service_density.to_string()
    } else if let Some(f) = spec.frames {
        f.to_string()
    } else {
        "-1".to_owned()
    };
    tail.push(dim_or_frames);
    tail.push(spec.data.to_string_lossy().into_owned());
    let proc_or_snap = if let Some(ref sp) = spec.service_process {
        sp.clone()
    } else if let Some(ref snap) = spec.snapshot {
        snap.to_string_lossy().into_owned()
    } else {
        "-".to_owned()
    };
    tail.push(proc_or_snap);
    tail.push(spec.metadata.to_string_lossy().into_owned());
    if service && let Some(fd) = spec.service_fd {
        tail.push(fd.to_string());
    }
    if spec.service_shared {
        tail.push("shared".to_owned());
    }

    if darwin {
        let mut command = vec![
            spec.vm.to_string_lossy().into_owned(),
            format!("-Xbootclasspath:{boot}"),
            "-Xnoimage-dex2oat".to_owned(),
        ];
        command.extend(spec.execution_options.iter().cloned());
        command.push("-Xcheck:jni".to_owned());
        if let Some(ref gb) = spec.guest_bridge {
            command.push(format!("-XX:NativeBridge={}", gb.display()));
            command.push("-Xforce-nb-testing".to_owned());
            command.push("-Dshiraz.guestAbi=arm64-v8a".to_owned());
        }
        command.push(format!("-Dlog.tag={}", spec.log_level));
        command.extend(trust_store);
        let mut jlib = vec![
            spec.root
                .join(DARWIN_LIBRARIES)
                .to_string_lossy()
                .into_owned(),
            spec.host.join("lib64").to_string_lossy().into_owned(),
        ];
        if spec.guest_bridge.is_some() {
            jlib.push(spec.app_lib.to_string_lossy().into_owned());
        }
        command.push(format!("-Djava.library.path={}", jlib.join(":")));
        command.extend(tail);
        return Ok((command, env));
    }

    env.entry("SHIRAZ_ANDROID_FONT_DIR".to_owned())
        .or_insert_with(|| {
            spec.root
                .join(".local/share/shiraz/fonts")
                .to_string_lossy()
                .into_owned()
        });
    if env.get("SHIRAZ_AUDIO_DEVICE").is_none_or(String::is_empty)
        && let Some(detected) = detect_pipewire_alsa(&env, &spec.root)
    {
        env.insert("SHIRAZ_AUDIO_DEVICE".to_owned(), detected.to_owned());
    }

    add_android_preloads(&spec.root, &mut env);

    let (aot_args, gc_args, check_jni_args, trace_aot_args) =
        compute_gc_and_boot_aot_args(&environ, &spec.execution_options, &machine, "0", "1");

    let mut command = vec![spec.vm.to_string_lossy().into_owned()];
    command.extend(gc_args);
    command.push(format!("-Xbootclasspath:{boot}"));
    command.push("-Xnoimage-dex2oat".to_owned());
    command.extend(aot_args);
    command.extend(spec.execution_options.iter().cloned());
    command.extend(check_jni_args);
    command.extend(trace_aot_args);
    if let Some(ref digitalis) = spec.digitalis {
        let resolved_dig = std::fs::canonicalize(digitalis).unwrap_or_else(|_| digitalis.clone());
        command.push(format!("-XX:NativeBridge={}", resolved_dig.display()));
        command.push("-Xforce-nb-testing".to_owned());
        command.push("-Dshiraz.guestAbi=arm64-v8a".to_owned());
    }
    command.push(format!(
        "-Xcompiler:{}",
        spec.host.join("bin/dex2oat").display()
    ));
    command.push(format!("-Dlog.tag={}", spec.log_level));
    command.extend(trust_store);
    command.push(format!(
        "-Djava.library.path={}:{}:{}",
        spec.host.join("lib64").display(),
        spec.root.join("build").display(),
        spec.app_lib.display()
    ));
    command.extend(tail);

    if let Some(loader) = environ
        .get("SHIRAZ_RUNTIME_LOADER")
        .filter(|s| !s.is_empty())
        && !shiraz_platform::nix_env::is_script(&spec.vm)
    {
        let ld_lib = env.remove("LD_LIBRARY_PATH").unwrap_or_default();
        let loader_parent = Path::new(loader)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut library_path = format!("{ld_lib}:{loader_parent}");
        if let Some(prepend) = environ
            .get("SHIRAZ_PREPEND_LIBRARY_PATH")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            library_path = format!("{prepend}:{library_path}");
        }
        let preload = env.remove("LD_PRELOAD").unwrap_or_default();
        let mut wrapped = vec![loader.clone(), "--library-path".to_owned(), library_path];
        if !preload.is_empty() {
            wrapped.push("--preload".to_owned());
            wrapped.push(preload);
        }
        wrapped.extend(command);
        command = wrapped;
    }

    Ok((command, env))
}

#[derive(Debug, Clone)]
pub struct DirectActivityOptions {
    pub root: PathBuf,
    pub host: PathBuf,
    pub apk: PathBuf,
    pub report: ApkReport,
    pub broker_fd: RawFd,
    pub package_uid: u32,
    pub width: u32,
    pub height: u32,
    pub frames: Option<u32>,
    pub snapshot: Option<PathBuf>,
    pub log_level: LogLevel,
    pub device_profile: Option<PathBuf>,
    pub environ: BTreeMap<String, String>,
    pub system: Option<HostOs>,
    pub machine: Option<String>,
}

/// Borrowed counterpart of `DirectActivityOptions` that avoids cloning `ApkReport` on the
/// hot launch path and can skip constructing an unused cold `dalvikvm` command when a
/// pre-warmed standby will handle execution.
#[derive(Debug, Clone)]
pub struct DirectActivityRefOptions<'a> {
    pub root: &'a Path,
    pub host: &'a Path,
    pub apk: &'a Path,
    pub report: &'a ApkReport,
    pub broker_fd: RawFd,
    pub package_uid: u32,
    pub width: u32,
    pub height: u32,
    pub frames: Option<u32>,
    pub snapshot: Option<&'a Path>,
    pub log_level: LogLevel,
    pub device_profile: Option<&'a Path>,
    pub environ: &'a BTreeMap<String, String>,
    pub system: Option<HostOs>,
    pub machine: Option<&'a str>,
    pub skip_cold_command: bool,
}

#[derive(Debug)]
pub struct PreparedDirectActivity {
    pub session: PackageSessionGuard,
    pub command: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub data_dir: PathBuf,
    pub work_dir: PathBuf,
    pub cp_apk: PathBuf,
    pub app_lib: PathBuf,
    pub app_aot_ready: bool,
    pub prop_pairs: Vec<(String, String)>,
    pub activity_args: Vec<String>,
}

pub(crate) fn validate_common_launch_bounds(
    width: u32,
    height: u32,
    frames: Option<u32>,
    manifest: &Manifest,
    sdk: shiraz_types::android::SdkLevel,
) -> Result<()> {
    if !(1..=8192).contains(&width)
        || !(1..=8192).contains(&height)
        || (width as u64) * (height as u64) > 16 * 1024 * 1024
    {
        return Err(ArtError::Format(
            "Activity dimensions exceed supported limits".to_owned(),
        ));
    }
    if let Some(f) = frames
        && !(1..=600).contains(&f)
    {
        return Err(ArtError::Format(
            "frames must be between 1 and 600".to_owned(),
        ));
    }
    if !sdk.supports(manifest.min_sdk.as_deref()) {
        return Err(ArtError::Format(format!(
            "APK requires minSdkVersion {}, selected SDK is {sdk}",
            manifest.min_sdk.as_deref().unwrap_or_default()
        )));
    }
    if manifest.application_enabled.as_deref() == Some("false") {
        return Err(ArtError::Format(
            "The application is disabled in its manifest".to_owned(),
        ));
    }
    Ok(())
}

pub(crate) fn format_sha256_str(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut hasher = Sha256Hasher::new();
    hasher.update(input.as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Prepares a direct or warm-pool ART activity launch without spawning `app_worker`
/// (`runtime.py:1559-1800`).
pub fn prepare_direct_activity(opts: &DirectActivityOptions) -> Result<PreparedDirectActivity> {
    prepare_direct_activity_ref(&DirectActivityRefOptions {
        root: &opts.root,
        host: &opts.host,
        apk: &opts.apk,
        report: &opts.report,
        broker_fd: opts.broker_fd,
        package_uid: opts.package_uid,
        width: opts.width,
        height: opts.height,
        frames: opts.frames,
        snapshot: opts.snapshot.as_deref(),
        log_level: opts.log_level,
        device_profile: opts.device_profile.as_deref(),
        environ: &opts.environ,
        system: opts.system,
        machine: opts.machine.as_deref(),
        skip_cold_command: false,
    })
}

/// Zero-copy borrowed variant of `prepare_direct_activity` that avoids cloning `ApkReport`
/// and optionally skips constructing an unused cold `dalvikvm` command when dispatching
/// into a ready `WarmArtPool`.
pub fn prepare_direct_activity_ref(
    opts: &DirectActivityRefOptions<'_>,
) -> Result<PreparedDirectActivity> {
    if crate::art_runner::requires_isolation(&opts.report.manifest.package) {
        return Err(ArtError::Permission(
            "Isolated apps require a direct sandboxed run without the session broker".into(),
        ));
    }
    let mut env_in = opts.environ.clone();
    ensure_nix_runtime_env(&mut env_in, Some(opts.root));

    let system = opts
        .system
        .unwrap_or_else(|| HostOs::current().unwrap_or(HostOs::Linux));
    let darwin = system == HostOs::Darwin;
    let machine = opts
        .machine
        .map(str::to_owned)
        .unwrap_or_else(current_machine);
    let execution_mode = env_in
        .get("SHIRAZ_ART_MODE")
        .map(String::as_str)
        .unwrap_or("interpreter");
    let mut execution_options = art_execution_options(execution_mode)?;

    let manifest =
        shiraz_apk::normalize_manifest_flags_with_env(opts.apk, &opts.report.manifest, &env_in)?;
    let sdk = crate::managed_sdk::selected(&env_in)?;
    validate_common_launch_bounds(opts.width, opts.height, opts.frames, &manifest, sdk)?;

    let package = manifest.package.clone();
    let app = manifest
        .application_class
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "android.app.Application".to_owned());
    let launcher = manifest
        .launcher_activities
        .first()
        .and_then(|l| l.target.as_deref())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ArtError::Format("APK has no supported MAIN/LAUNCHER activity".to_owned())
        })?;
    let activity = launcher.to_owned();
    let activity_process = activity_process_name(&manifest, &activity)?;
    if !is_valid_java_name(&package) || !is_valid_java_name(&app) || !is_valid_java_name(&activity)
    {
        return Err(ArtError::Format(
            "Invalid package or component class name".to_owned(),
        ));
    }

    let abi_refs: Vec<&str> = opts.report.native_abis.iter().map(String::as_str).collect();
    if !supports_native_abis(&abi_refs, Some(&machine)) {
        let host_abi_str = native_abi(Some(&machine))
            .map(|a| a.as_str().to_owned())
            .unwrap_or_else(|| "None".to_owned());
        return Err(ArtError::Format(format!(
            "APK has no native ABI candidate for this host ({host_abi_str})"
        )));
    }

    let legacy_http = opts.root.join("build/shiraz-legacy-http.jar");
    let apk = std::fs::canonicalize(opts.apk)?;
    let skip_cold = opts.skip_cold_command && !darwin;

    let aot_dir_raw = env_in.get("SHIRAZ_AOT_DIR").map(|s| s.trim()).unwrap_or("");
    let aot_isa = if !aot_dir_raw.is_empty() && execution_mode != "interpreter" {
        art_isa_for_machine(&machine).ok()
    } else {
        None
    };

    let mut bundled = false;
    let (inputs_opt, cp_framework, cp_apk, app_aot_ready) = if skip_cold {
        let mut chosen_apk = apk.clone();
        let mut aot_hit = false;
        if let Some(isa) = aot_isa {
            let stage = Path::new(aot_dir_raw).join("stage");
            let staged_apk = stage.join(format!("{}.apk", opts.report.apk_sha256));
            let apk_odex = stage
                .join("oat")
                .join(isa)
                .join(format!("{}.odex", opts.report.apk_sha256));
            if staged_apk.exists()
                && apk_odex.is_file()
                && let Ok(sa) = std::fs::canonicalize(&staged_apk)
                && sa == apk
            {
                chosen_apk = staged_apk;
                aot_hit = true;
            }
        }
        (None, PathBuf::new(), chosen_apk, aot_hit)
    } else {
        let inputs = runtime_inputs(system, opts.root, opts.host, execution_mode)?;
        let mut cp_framework = inputs.framework.clone();
        let mut cp_apk = apk.clone();
        let mut aot_hit = false;
        if let Some(isa) = aot_isa {
            let (sfw, sapk) = staged_aot_substitution(
                aot_dir_raw,
                isa,
                &inputs.framework,
                Some(&apk),
                Some(&opts.report.apk_sha256),
            );
            let sdk_jar = crate::managed_sdk::compiled_framework(
                Path::new(aot_dir_raw),
                isa,
                opts.root,
                opts.host,
                sdk,
            );
            bundled = sdk_jar.is_some();
            cp_framework = sdk_jar.unwrap_or(sfw);
            if let Some(chosen_apk) = sapk {
                aot_hit = chosen_apk != apk;
                cp_apk = chosen_apk;
            }
            if !darwin
                && env_in.get("SHIRAZ_ART_USE_JIT").map(String::as_str) == Some("0")
                && aot_hit
                && cp_framework != inputs.framework
                && Path::new(aot_dir_raw)
                    .join("boot")
                    .join(isa)
                    .join("boot.art")
                    .is_file()
            {
                execution_options = vec!["-Xusejit:false".to_owned()];
            }
        }
        (Some(inputs), cp_framework, cp_apk, aot_hit)
    };

    let has_legacy_http = legacy_http.is_file();

    let host_abi = native_abi(Some(&machine));
    let template_owned = opts.device_profile.map(Path::to_path_buf).or_else(|| {
        env_in
            .get("SHIRAZ_DEVICE_PROFILE_TEMPLATE")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    });
    let device_profile = selected_device_profile_for_abi(
        &package,
        template_owned.as_deref(),
        opts.root,
        &env_in,
        host_abi,
    )?;

    let snapshot = if let Some(snap) = opts.snapshot {
        let resolved_snap = local_path(opts.root, snap, "build")?;
        if resolved_snap
            .extension()
            .and_then(|e| e.to_str())
            .is_none_or(|e| !e.eq_ignore_ascii_case("ppm"))
        {
            return Err(ArtError::Format(
                "Startup screenshots must use the .ppm format".to_owned(),
            ));
        }
        if let Some(parent) = resolved_snap.parent() {
            std::fs::create_dir_all(parent)?;
        }
        Some(resolved_snap)
    } else {
        None
    };

    let base_work = local_path(
        opts.root,
        &opts.root.join("build/runs").join(&opts.report.apk_sha256),
        "build",
    )?;
    let data = app_data_path(opts.root, &package, &env_in)?;
    let process_identity = if activity_process.starts_with(':') {
        format!("{package}{activity_process}")
    } else {
        activity_process.clone()
    };
    let work = base_work
        .join("processes")
        .join(format_sha256_str(&process_identity));
    std::fs::create_dir_all(&work)?;
    create_app_data(&data)?;

    let session = package_session(&data, &opts.report.apk_sha256, Some(&process_identity))?;
    let timestamps = session.timestamps();
    let _ = std::fs::remove_file(work.join("result.json"));
    for child in ["cache", "tmp", "home", "android-data/dalvik-cache"] {
        std::fs::create_dir_all(work.join(child))?;
    }

    let app_lib = work.join("app_lib");
    let target_arch = if host_abi == Some(Abi::X86_64) {
        "x86_64"
    } else {
        "aarch64"
    };
    let cache_marker = work.join(".app_lib.stamp");
    let expected_stamp = format!("{}:{target_arch}", opts.report.apk_sha256);
    let reuse_native = env_in.get("SHIRAZ_CACHE_NATIVE_LIBS").map(String::as_str) == Some("1")
        && !opts.report.native_abis.is_empty()
        && app_lib.is_dir()
        && cache_marker.is_file()
        && std::fs::read_to_string(&cache_marker)
            .ok()
            .is_some_and(|s| s.trim() == expected_stamp)
        && std::fs::read_dir(&app_lib)
            .ok()
            .is_some_and(|mut it| it.next().is_some());

    if !reuse_native {
        if app_lib.exists() {
            std::fs::remove_dir_all(&app_lib)?;
        }
        let _ = std::fs::remove_file(&cache_marker);
        if !opts.report.native_abis.is_empty() {
            extract_native(&apk, &app_lib, target_arch, None).map_err(|err| {
                ArtError::Format(format!("Cannot prepare APK native libraries: {err}"))
            })?;
            if env_in.get("SHIRAZ_CACHE_NATIVE_LIBS").map(String::as_str) == Some("1") {
                std::fs::write(&cache_marker, format!("{expected_stamp}\n"))?;
            }
        }
    }
    std::fs::create_dir_all(&app_lib)?;

    let version = read_version(opts.root)?;
    let metadata = work.join("application.properties");
    let meta_stamp = work.join(".application.properties.stamp");
    let play = env_in.remove(POLICY_VAR).as_deref() == Some("1");
    let expected_meta_stamp = format!(
        "{version}:{}:{}:{}:{}:{}:{}:{}:{}",
        opts.report.apk_sha256,
        apk.display(),
        data.display(),
        app_lib.display(),
        usize::from(has_legacy_http),
        timestamps.first_install_time,
        timestamps.last_update_time,
        usize::from(play)
    );
    let reuse_meta = std::fs::symlink_metadata(&metadata)
        .ok()
        .is_some_and(|m| !m.file_type().is_symlink() && m.is_file())
        && meta_stamp.is_file()
        && std::fs::read_to_string(&meta_stamp)
            .ok()
            .is_some_and(|s| s.trim() == expected_meta_stamp);

    if !reuse_meta {
        let mut facts = application_metadata_for_apk(&apk, &manifest, &data)?;
        facts.insert("runtime.googleServices".to_owned(), Some(play.to_string()));
        facts.insert(
            "nativeLibraryDir".to_owned(),
            Some(app_lib.to_string_lossy().into_owned()),
        );
        facts.insert(
            "runtime.library.apacheHttpLegacy".to_owned(),
            Some(if has_legacy_http { "true" } else { "false" }.to_owned()),
        );
        facts.insert(
            "firstInstallTime".to_owned(),
            Some(timestamps.first_install_time.to_string()),
        );
        facts.insert(
            "lastUpdateTime".to_owned(),
            Some(timestamps.last_update_time.to_string()),
        );
        let text = properties_text(&facts);
        atomic_write_file(&metadata, text.as_bytes(), 0o600, false)?;
        std::fs::write(&meta_stamp, format!("{expected_meta_stamp}\n"))?;
    }

    let profile_values = match device_profile {
        Some(ref p) => validate_device_profile_for_abi(p, host_abi)?
            .values()
            .clone(),
        None => BTreeMap::new(),
    };

    let (command, mut env) = if let Some(inputs) = inputs_opt {
        let mut classpath = format!("{}:{}", cp_framework.display(), cp_apk.display());
        if !bundled {
            let sdk_dex = crate::managed_sdk::stage(&work, sdk, &inputs.framework)?;
            classpath = format!("{}:{classpath}", sdk_dex.display());
        }
        if has_legacy_http {
            classpath.push(':');
            classpath.push_str(&legacy_http.to_string_lossy());
        }
        let boot = crate::managed_sdk::stage_boot(&work, sdk, opts.host, system)?;
        launch_command_with_boot(
            &LaunchCommandSpec {
                system,
                root: opts.root.to_path_buf(),
                host: opts.host.to_path_buf(),
                environ: env_in,
                vm: inputs.vm,
                classpath,
                framework_resources: inputs.framework_resources,
                work: work.clone(),
                data: data.clone(),
                app_lib: app_lib.clone(),
                metadata: metadata.clone(),
                package: package.clone(),
                app: app.clone(),
                activity: activity.clone(),
                width: opts.width,
                height: opts.height,
                frames: opts.frames,
                snapshot: snapshot.clone(),
                log_level: opts.log_level,
                execution_options,
                device_profile: device_profile.clone(),
                profile_values,
                digitalis: None,
                version,
                gles: false,
                guest_bridge: None,
                service_process: None,
                service_fd: None,
                service_density: 160,
                service_shared: false,
                receiver: false,
                job: false,
                activity_process: Some(activity_process.clone()),
                machine: Some(machine),
            },
            boot.as_deref(),
        )?
    } else {
        // Warm-pool fast path: construct only the per-launch environment expected by
        // `WarmPoolRunner` without assembling an unused cold `dalvikvm` command line.
        let mut env = env_in;
        if system == HostOs::Linux {
            window_defaults(&mut env, &package, opts.width, opts.height);
        }
        env.insert(
            "ANDROID_ROOT".to_owned(),
            opts.host.to_string_lossy().into_owned(),
        );
        env.insert(
            "ANDROID_DATA".to_owned(),
            work.join("android-data").to_string_lossy().into_owned(),
        );
        env.insert(
            "XDG_CACHE_HOME".to_owned(),
            work.join("cache").to_string_lossy().into_owned(),
        );
        env.insert(
            "BIONIC_LD_LIBRARY_PATH".to_owned(),
            app_lib.to_string_lossy().into_owned(),
        );
        let font_dir = opts
            .root
            .join(".local/share/shiraz/fonts")
            .to_string_lossy()
            .into_owned();
        env.insert("SHIRAZ_FONT_DIR".to_owned(), font_dir.clone());
        env.entry("SHIRAZ_ANDROID_FONT_DIR".to_owned())
            .or_insert(font_dir);
        env.insert(
            "XDG_DATA_DIRS".to_owned(),
            format!("{}:/usr/share", opts.root.join(".local/share").display()),
        );
        for key in ["SDL_VIDEODRIVER", "SDL_RENDER_DRIVER"] {
            if let Some(val) = env.remove(key) {
                env.entry(format!("SHIRAZ_HOST_{key}")).or_insert(val);
            }
        }
        env.extend(native_build_environment_for_sdk(
            &profile_values,
            &version,
            &machine,
            sdk,
        ));
        if env.get("SHIRAZ_AUDIO_DEVICE").is_none_or(String::is_empty)
            && let Some(detected) = detect_pipewire_alsa(&env, opts.root)
        {
            env.insert("SHIRAZ_AUDIO_DEVICE".to_owned(), detected.to_owned());
        }
        (Vec::new(), env)
    };

    for key in SENSITIVE_HOST_ENV {
        env.remove(key);
    }
    env.insert("SHIRAZ_BROKER_FD".to_owned(), opts.broker_fd.to_string());
    env.insert(
        "SHIRAZ_PACKAGE_UID".to_owned(),
        opts.package_uid.to_string(),
    );

    let mut prop_pairs = vec![
        (
            "java.io.tmpdir".to_owned(),
            work.join("tmp").to_string_lossy().into_owned(),
        ),
        (
            "user.home".to_owned(),
            work.join("home").to_string_lossy().into_owned(),
        ),
        ("log.tag".to_owned(), opts.log_level.as_str().to_owned()),
    ];
    if activity_process != package {
        prop_pairs.push(("shiraz.activityProcess".to_owned(), activity_process));
    }
    if let Some(ref dp) = device_profile {
        prop_pairs.push((
            "shiraz.deviceProfile".to_owned(),
            dp.to_string_lossy().into_owned(),
        ));
    }

    let activity_args = vec![
        package,
        app,
        activity,
        opts.width.to_string(),
        opts.height.to_string(),
        opts.frames
            .map(|f| f.to_string())
            .unwrap_or_else(|| "-1".to_owned()),
        data.to_string_lossy().into_owned(),
        snapshot
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| "-".to_owned()),
        metadata.to_string_lossy().into_owned(),
    ];

    Ok(PreparedDirectActivity {
        session,
        command,
        env,
        data_dir: data,
        work_dir: work,
        cp_apk,
        app_lib,
        app_aot_ready,
        prop_pairs,
        activity_args,
    })
}

#[allow(dead_code)]
fn _touch_file_ops(_f: &File, _o: &OpenOptions, _w: &mut dyn Write) {}
