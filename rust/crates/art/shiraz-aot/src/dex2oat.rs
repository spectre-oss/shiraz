// SPDX-License-Identifier: GPL-3.0-only
//! `dex2oat` invocation builders, NixOS loader wrapping, and subprocess timeout execution.

use std::collections::BTreeMap;
use std::fs::File;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use shiraz_platform::nix_env::ensure_nix_runtime_env;
use shiraz_platform::paths::current_env;

use crate::error::{AotError, Result};
use crate::fingerprint::BOOT_JARS;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dex2OatInvocation {
    pub cmd: Vec<String>,
    pub env: BTreeMap<String, String>,
}

pub trait Dex2OatRunner {
    fn run(
        &self,
        inv: &Dex2OatInvocation,
        log_path: &Path,
        timeout: Duration,
    ) -> Result<Option<i32>>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemDex2OatRunner;

impl Dex2OatRunner for SystemDex2OatRunner {
    fn run(
        &self,
        inv: &Dex2OatInvocation,
        log_path: &Path,
        timeout: Duration,
    ) -> Result<Option<i32>> {
        let (prog, args) = inv
            .cmd
            .split_first()
            .ok_or_else(|| AotError::MissingArtifact {
                kind: "dex2oat command",
                path: log_path.to_path_buf(),
            })?;

        if let Some(parent) = log_path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| AotError::io(parent, err))?;
        }
        let stdout_file = File::create(log_path).map_err(|err| AotError::io(log_path, err))?;
        let stderr_file = stdout_file
            .try_clone()
            .map_err(|err| AotError::io(log_path, err))?;

        let mut child = Command::new(prog)
            .args(args)
            .env_clear()
            .envs(&inv.env)
            .stdout(Stdio::from(stdout_file))
            .stderr(Stdio::from(stderr_file))
            .spawn()
            .map_err(|err| AotError::io(Path::new(prog), err))?;

        let deadline = Instant::now() + timeout;
        loop {
            match child
                .try_wait()
                .map_err(|err| AotError::io(Path::new(prog), err))?
            {
                Some(status) => return Ok(status.code()),
                None => {
                    if Instant::now() >= deadline {
                        let _ = child.kill();
                        let _ = child.wait();
                        return Err(AotError::Dex2OatTimedOut {
                            stage: "dex2oat",
                            timeout_secs: timeout.as_secs(),
                            log_path: log_path.to_path_buf(),
                        });
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
            }
        }
    }
}

/// Computes `physical_boot` (`host/framework/<jar>` joined by `:`).
pub fn physical_boot_classpath(host: &Path) -> String {
    BOOT_JARS
        .iter()
        .map(|name| {
            host.join("framework")
                .join(name)
                .to_string_lossy()
                .into_owned()
        })
        .collect::<Vec<_>>()
        .join(":")
}

/// Computes logical boot locations (`/shiraz/boot/<jar>`).
pub fn boot_locations() -> Vec<String> {
    BOOT_JARS
        .iter()
        .map(|name| format!("/shiraz/boot/{name}"))
        .collect()
}

/// Prepares child environment and work directories for `dex2oat`.
pub fn dex2oat_env(
    work: &Path,
    host: &Path,
    root: &Path,
    physical_boot: &str,
    base_env: Option<&BTreeMap<String, String>>,
) -> Result<BTreeMap<String, String>> {
    for rel in ["android-data/dalvik-cache", "cache", "tmp"] {
        let dir = work.join(rel);
        std::fs::create_dir_all(&dir).map_err(|err| AotError::io(&dir, err))?;
    }
    let mut env = match base_env {
        Some(e) => e.clone(),
        None => current_env(),
    };
    ensure_nix_runtime_env(&mut env, Some(root));

    let local_lib_dir = env
        .get("SHIRAZ_LOCAL_LIB_DIR")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| root.join(".local/lib").to_string_lossy().into_owned());

    let mut lib_dirs = vec![
        host.join("lib64").to_string_lossy().into_owned(),
        local_lib_dir,
        root.join("build").to_string_lossy().into_owned(),
    ];
    if let Some(existing) = env.get("LD_LIBRARY_PATH").filter(|s| !s.is_empty()) {
        lib_dirs.push(existing.clone());
    }

    env.insert(
        "ANDROID_ROOT".to_owned(),
        host.to_string_lossy().into_owned(),
    );
    env.insert(
        "ANDROID_DATA".to_owned(),
        work.join("android-data").to_string_lossy().into_owned(),
    );
    env.insert(
        "XDG_CACHE_HOME".to_owned(),
        work.join("cache").to_string_lossy().into_owned(),
    );
    env.insert("BOOTCLASSPATH".to_owned(), physical_boot.to_owned());
    env.insert("LD_LIBRARY_PATH".to_owned(), lib_dirs.join(":"));
    Ok(env)
}

/// Builds common `dex2oat` CLI flags including arm64 baseline instruction-set features.
pub fn common_dex2oat_flags(host: &Path, isa: &str) -> Vec<String> {
    let mut flags = vec![
        host.join("bin")
            .join("dex2oat")
            .to_string_lossy()
            .into_owned(),
        "--runtime-arg".to_owned(),
        "-Xms64m".to_owned(),
        "--runtime-arg".to_owned(),
        "-Xmx512m".to_owned(),
        format!("--instruction-set={isa}"),
        "--avoid-storing-invocation".to_owned(),
        "--no-generate-debug-info".to_owned(),
        "--generate-mini-debug-info".to_owned(),
    ];
    if isa == "arm64" {
        flags.push("--instruction-set-features=-a53,-crc,-lse,-fp16,-dotprod".to_owned());
    }
    flags
}

/// Wraps `cmd` with `SHIRAZ_RUNTIME_LOADER` when configured (matching `aot_cache._wrap_dex2oat`).
pub fn wrap_dex2oat(cmd: Vec<String>, mut env: BTreeMap<String, String>) -> Dex2OatInvocation {
    let loader = env
        .get("SHIRAZ_RUNTIME_LOADER")
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let Some(loader) = loader else {
        return Dex2OatInvocation { cmd, env };
    };
    if cmd
        .first()
        .is_some_and(|tool| shiraz_platform::nix_env::is_script(Path::new(tool)))
    {
        env.remove("LD_PRELOAD");
        return Dex2OatInvocation { cmd, env };
    }

    let mut lib_path = env.remove("LD_LIBRARY_PATH").unwrap_or_default();
    let loader_dir = match Path::new(&loader).parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_string_lossy().into_owned(),
        _ => ".".to_owned(),
    };
    if lib_path.is_empty() {
        lib_path = loader_dir;
    } else {
        lib_path = format!("{lib_path}:{loader_dir}");
    }
    if let Some(prepend) = env
        .get("SHIRAZ_PREPEND_LIBRARY_PATH")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        lib_path = format!("{prepend}:{lib_path}");
    }
    env.remove("LD_PRELOAD");

    let mut wrapped = Vec::with_capacity(cmd.len() + 3);
    wrapped.push(loader);
    wrapped.push("--library-path".to_owned());
    wrapped.push(lib_path);
    wrapped.extend(cmd);
    Dex2OatInvocation { cmd: wrapped, env }
}

/// Builds wrapped `dex2oat` invocation for compiling the shared ART boot image.
pub fn build_boot_invocation(
    host: &Path,
    images_dir: &Path,
    isa: &str,
    env: BTreeMap<String, String>,
) -> Dex2OatInvocation {
    let mut cmd = common_dex2oat_flags(host, isa);
    cmd.push("--compiler-filter=speed".to_owned());
    cmd.push("--base=0x70000000".to_owned());
    cmd.push(format!(
        "--image={}",
        images_dir.join("boot.art").to_string_lossy()
    ));
    cmd.push(format!(
        "--oat-file={}",
        images_dir.join("boot.oat").to_string_lossy()
    ));
    for name in BOOT_JARS {
        cmd.push(format!(
            "--dex-file={}",
            host.join("framework").join(name).to_string_lossy()
        ));
    }
    for loc in boot_locations() {
        cmd.push(format!("--dex-location={loc}"));
    }
    wrap_dex2oat(cmd, env)
}

// ART 10 does not resolve a relative dependency such as
// framework.jar!classes2.dex against a runtime path with the same suffix.
// Keep absolute locations for the managed multi-DEX class path. Otherwise
// ART silently rejects the app OAT on a class loader context mismatch.
fn add_class_loader_context(cmd: &mut Vec<String>, stage: &Path, include_framework: bool) {
    let name = crate::fingerprint::framework_name(stage);
    if include_framework && name == crate::sdk_overlay_name() {
        cmd.push(format!(
            "--class-loader-context=PCL[{}]",
            stage.join(name).display()
        ));
    } else {
        let prefix = if include_framework { name.as_str() } else { "" };
        cmd.push(format!("--class-loader-context=PCL[{prefix}]"));
        cmd.push(format!("--classpath-dir={}", stage.display()));
    }
}

/// Builds the wrapped dex2oat invocation for the selected framework.
pub fn build_framework_invocation(
    host: &Path,
    boot_dir: &Path,
    stage_dir: &Path,
    fw_link: &Path,
    oat_file: &Path,
    isa: &str,
    env: BTreeMap<String, String>,
) -> Dex2OatInvocation {
    let physical = physical_boot_classpath(host);
    let locations = boot_locations().join(":");
    let mut cmd = common_dex2oat_flags(host, isa);
    cmd.extend([
        "--runtime-arg".to_owned(),
        format!("-Xbootclasspath:{physical}"),
        "--runtime-arg".to_owned(),
        format!("-Xbootclasspath-locations:{locations}"),
        format!(
            "--boot-image={}",
            boot_dir.join("boot.art").to_string_lossy()
        ),
        format!("--dex-file={}", fw_link.to_string_lossy()),
        format!(
            "--dex-location={}",
            crate::fingerprint::framework_name(stage_dir)
        ),
        format!("--oat-file={}", oat_file.to_string_lossy()),
        "--compiler-filter=speed".to_owned(),
        "--host".to_owned(),
    ]);
    add_class_loader_context(&mut cmd, stage_dir, false);
    wrap_dex2oat(cmd, env)
}

/// Builds the wrapped `dex2oat` invocation for `shiraz-warm-pool.odex`.
pub fn build_warm_pool_invocation(
    host: &Path,
    boot_dir: &Path,
    stage_dir: &Path,
    wp_link: &Path,
    oat_file: &Path,
    isa: &str,
    env: BTreeMap<String, String>,
) -> Dex2OatInvocation {
    let physical = physical_boot_classpath(host);
    let locations = boot_locations().join(":");
    let mut cmd = common_dex2oat_flags(host, isa);
    cmd.extend([
        "--runtime-arg".to_owned(),
        format!("-Xbootclasspath:{physical}"),
        "--runtime-arg".to_owned(),
        format!("-Xbootclasspath-locations:{locations}"),
        format!(
            "--boot-image={}",
            boot_dir.join("boot.art").to_string_lossy()
        ),
        format!("--dex-file={}", wp_link.to_string_lossy()),
        "--dex-location=shiraz-warm-pool.jar".to_owned(),
        format!("--oat-file={}", oat_file.to_string_lossy()),
        "--compiler-filter=speed".to_owned(),
        "--host".to_owned(),
    ]);
    add_class_loader_context(&mut cmd, stage_dir, true);
    wrap_dex2oat(cmd, env)
}

/// Builds the wrapped `dex2oat` invocation for an APK.
#[allow(clippy::too_many_arguments)]
pub fn build_app_invocation(
    host: &Path,
    boot_dir: &Path,
    stage_dir: &Path,
    apk_link: &Path,
    oat_file: &Path,
    isa: &str,
    compiler_filter: &str,
    env: BTreeMap<String, String>,
) -> Dex2OatInvocation {
    let physical = physical_boot_classpath(host);
    let locations = boot_locations().join(":");
    let dex_loc = apk_link
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "app.apk".to_owned());
    let mut cmd = common_dex2oat_flags(host, isa);
    cmd.extend([
        "--runtime-arg".to_owned(),
        format!("-Xbootclasspath:{physical}"),
        "--runtime-arg".to_owned(),
        format!("-Xbootclasspath-locations:{locations}"),
        format!(
            "--boot-image={}",
            boot_dir.join("boot.art").to_string_lossy()
        ),
        format!("--dex-file={}", apk_link.to_string_lossy()),
        format!("--dex-location={dex_loc}"),
        format!("--oat-file={}", oat_file.to_string_lossy()),
        format!("--compiler-filter={compiler_filter}"),
        "--host".to_owned(),
    ]);
    add_class_loader_context(&mut cmd, stage_dir, true);
    wrap_dex2oat(cmd, env)
}
