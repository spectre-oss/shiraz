// SPDX-License-Identifier: GPL-3.0-only
//! 8-tier prioritized page-cache warm file collector (`collect_warm_files`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::fingerprint::{BOOT_JARS, BUNDLED_TTF_FONTS, DEFAULT_WARM_MAX_BYTES, art_isa};
use crate::readiness::resolve_cache_root;

pub struct WarmCollectConfig<'a> {
    pub cache_root: &'a Path,
    pub root: &'a Path,
    pub host: &'a Path,
    pub max_bytes: usize,
    pub gl_driver_dir: &'a Path,
    pub software_gl: bool,
    pub isa: Option<&'a str>,
}

/// Returns prioritized runtime, AOT, library, and font files to warm into page cache.
pub fn collect_warm_files(
    cache_root: Option<&Path>,
    root: &Path,
    host: &Path,
    max_bytes: usize,
) -> Vec<PathBuf> {
    let Ok(cache) = resolve_cache_root(cache_root) else {
        return Vec::new();
    };
    let software_gl = std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_some_and(|v| v == "1");
    let isa = art_isa().ok();
    collect_warm_files_with_config(&WarmCollectConfig {
        cache_root: &cache,
        root,
        host,
        max_bytes,
        gl_driver_dir: Path::new("/run/opengl-driver/lib"),
        software_gl,
        isa,
    })
}

pub fn collect_warm_files_with_config(cfg: &WarmCollectConfig<'_>) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    // 1. ART VM binaries and core shared libraries
    for name in ["dalvikvm64", "dalvikvm"] {
        let p = cfg.host.join("bin").join(name);
        if p.is_file() {
            candidates.push(p);
        }
    }
    let host_lib = cfg.host.join("lib64");
    if host_lib.is_dir() {
        candidates.extend(sorted_matching(&host_lib, |p, name| {
            is_so_name(name) && p.is_file() && !is_symlink(p)
        }));
    }

    // 2. Shiraz native JNI + Skia + graphics/audio/notification libraries (includes symlinks)
    let build_dir = cfg.root.join("build");
    if build_dir.is_dir() {
        candidates.extend(sorted_matching(&build_dir, |p, name| {
            is_so_name(name) && p.is_file()
        }));
    }

    // 3. Boot jars, framework jar, warm-pool jar & resources
    for name in BOOT_JARS {
        candidates.push(cfg.host.join("framework").join(name));
    }
    candidates.push(cfg.cache_root.join("stage").join(crate::sdk_overlay_name()));
    candidates.push(cfg.root.join("build").join("shiraz-framework.jar"));
    candidates.push(cfg.root.join("build").join("shiraz-warm-pool.jar"));
    candidates.push(
        cfg.root
            .join("build")
            .join("framework-res")
            .join("framework-res.apk"),
    );

    // 4. Precompiled AOT boot images, framework odex, and installed app odex files
    if let Some(isa) = cfg.isa {
        for directory in [
            cfg.cache_root.join("boot").join(isa),
            cfg.cache_root.join("stage").join("oat").join(isa),
        ] {
            if directory.is_dir() {
                candidates.extend(sorted_matching(&directory, |p, _| {
                    p.is_file()
                        && matches!(
                            p.extension().and_then(|e| e.to_str()),
                            Some("art" | "oat" | "odex" | "vdex")
                        )
                }));
            }
        }
    }

    // 5. Bundled fonts
    let font_dir = cfg.root.join(".local/share/shiraz/fonts");
    for name in BUNDLED_TTF_FONTS {
        candidates.push(font_dir.join(name));
    }

    // 6. Pre-extracted native app libraries (`build/runs/*/processes/*/app_lib/*.so*`)
    let runs_dir = cfg.root.join("build").join("runs");
    if runs_dir.is_dir() {
        for run_dir in sorted_non_hidden_dirs(&runs_dir) {
            let procs_dir = run_dir.join("processes");
            if !procs_dir.is_dir() {
                continue;
            }
            for proc_dir in sorted_non_hidden_dirs(&procs_dir) {
                let app_lib = proc_dir.join("app_lib");
                if app_lib.is_dir() {
                    candidates.extend(sorted_matching(&app_lib, |p, name| {
                        is_so_name(name) && p.is_file() && !is_symlink(p)
                    }));
                }
            }
        }
    }

    // 7. Hardware EGL / Mesa Gallium driver on NixOS/SpectreOS
    if !cfg.software_gl && cfg.gl_driver_dir.is_dir() {
        for rel in ["libEGL_mesa.so.0", "dri/libdril_dri.so"] {
            let p = cfg.gl_driver_dir.join(rel);
            if p.is_file() {
                candidates.push(p);
            }
        }
        candidates.extend(sorted_matching(cfg.gl_driver_dir, |p, name| {
            name.starts_with("libgallium") && is_so_name(name) && p.is_file()
        }));
    }

    // 8. Remaining bundled host runtime shared libraries
    let local_lib = cfg.root.join(".local/lib");
    if local_lib.is_dir() {
        candidates.extend(sorted_matching(&local_lib, |p, name| {
            if !is_so_name(name) || !p.is_file() || is_symlink(p) {
                return false;
            }
            if !cfg.software_gl
                && (name.starts_with("libLLVM")
                    || name.starts_with("swrast_dri")
                    || name.starts_with("llvmpipe")
                    || name.starts_with("libz3"))
            {
                return false;
            }
            true
        }));
    }

    // Deduplicate by resolved path and cap total memory budget (skip & continue, not break).
    let mut seen = HashSet::new();
    let mut selected = Vec::new();
    let mut total: usize = 0;
    for raw in candidates {
        if !raw.is_file() {
            continue;
        }
        let Ok(resolved) = std::fs::canonicalize(&raw) else {
            continue;
        };
        if seen.contains(&resolved) {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&resolved) else {
            continue;
        };
        let Ok(size) = usize::try_from(meta.len()) else {
            continue;
        };
        if size == 0 {
            continue;
        }
        if total.saturating_add(size) > cfg.max_bytes {
            continue;
        }
        seen.insert(resolved.clone());
        selected.push(resolved);
        total += size;
    }
    selected
}

fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

fn is_so_name(name: &str) -> bool {
    !name.starts_with('.') && name.contains(".so")
}

fn sorted_matching<F>(dir: &Path, mut pred: F) -> Vec<PathBuf>
where
    F: FnMut(&Path, &str) -> bool,
{
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut matched: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let p = e.path();
            let name = p.file_name()?.to_str()?;
            if pred(&p, name) { Some(p) } else { None }
        })
        .collect();
    matched.sort();
    matched
}

fn sorted_non_hidden_dirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let p = e.path();
            let name = p.file_name()?.to_str()?;
            if !name.starts_with('.') && p.is_dir() {
                Some(p)
            } else {
                None
            }
        })
        .collect();
    dirs.sort();
    dirs
}

pub fn default_warm_max_bytes() -> usize {
    DEFAULT_WARM_MAX_BYTES
}
