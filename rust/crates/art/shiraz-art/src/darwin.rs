// SPDX-License-Identifier: GPL-3.0-only
//! Darwin (macOS) ART constants, fontconfig validation, ANGLE GLES environment, and guest bridge
//! selection (`runtime.py:185-248, 997-1038, 1371-1410`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use shiraz_platform::abi::{Abi, current_machine, native_abi};

use crate::error::{ArtError, Result};

pub const DARWIN_JARS: [&str; 5] = [
    "core-oj-hostdex.jar",
    "core-libart-hostdex.jar",
    "okhttp-hostdex.jar",
    "bouncycastle-hostdex.jar",
    "wolfssljni-hostdex.jar",
];
pub const DARWIN_LIBRARIES: &str = "build/macos";
pub const DARWIN_GL_RENDERER: &str = "opengles2";
pub const DARWIN_FONTCONFIG_FILE: &str = ".local/etc/fonts/fonts.conf";

pub const DARWIN_FRAME_CRITICAL: [&str; 10] = [
    "libshiraz-power.so",
    "libandroid.so",
    "libshiraz-jni.so",
    "libshiraz-gpu.so",
    "libshiraz-host.so",
    "libshiraz-thread-identity.so",
    "libshiraz-bitmap.so",
    "libshiraz-resources.so",
    "libshiraz-text.so",
    "libEGL_shim.so",
];

pub const DARWIN_ANGLE: [&str; 3] = ["libEGL.dylib", "libGLESv2.dylib", "libGLESv1_CM.dylib"];

pub const DARWIN_GLES: [&str; 5] = [
    "libEGL.dylib",
    "libGLESv2.dylib",
    "libGLESv1_CM.dylib",
    "libshiraz-gles1.so",
    "libshiraz-gles2.so",
];

pub const DARWIN_PREFERRED_FONTS: [&str; 2] =
    ["NotoNaskhArabic-Regular.ttf", "NotoNaskhArabic-Bold.ttf"];

pub const DARWIN_SYSTEM_FONT_DIRS: [&str; 2] = ["/System/Library/Fonts", "/Library/Fonts"];

pub const DARWIN_OPTIONAL: [&str; 9] = [
    "libshiraz-sqlite.so",
    "libshiraz-image.so",
    "libshiraz-path.so",
    "libshiraz-audio.so",
    "libshiraz-playback.so",
    "libshiraz-capture.so",
    "libshiraz-speech.so",
    "libshiraz-notifications.so",
    "libshiraz-video.so",
];

pub const DARWIN_STRIPPED_ENV: [&str; 5] = ["LD_", "DYLD_", "BIONIC_", "BERBERIS_", "FONTCONFIG_"];

/// Selects the explicit M5 Darwin arm64 guest bridge when requested (`runtime.py:1371-1383`).
pub fn darwin_guest_bridge(
    root: &Path,
    native_abis: &[String],
    environ: &BTreeMap<String, String>,
    machine_override: Option<&str>,
) -> Result<Option<PathBuf>> {
    let mode = environ
        .get("SHIRAZ_GUEST_LOADER")
        .map(String::as_str)
        .unwrap_or("0");
    if mode != "0" && mode != "1" {
        return Err(ArtError::Format(
            "SHIRAZ_GUEST_LOADER must be 0 or 1".to_owned(),
        ));
    }
    if native_abis.is_empty() || mode == "0" {
        return Ok(None);
    }
    let machine = machine_override
        .map(str::to_owned)
        .unwrap_or_else(current_machine);
    let host_abi = native_abi(Some(&machine));
    if !native_abis.iter().any(|a| a == "arm64-v8a") || host_abi != Some(Abi::Arm64V8a) {
        return Err(ArtError::Format(
            "The macOS M5 loader requires arm64-v8a libraries on Apple Silicon".to_owned(),
        ));
    }
    let library = root.join(DARWIN_LIBRARIES).join("libshiraz-guest.so");
    if !library.is_file() {
        return Err(ArtError::Format(
            "The M5 guest loader is not built; run make macos-runtime-libs".to_owned(),
        ));
    }
    Ok(Some(std::fs::canonicalize(library)?))
}

/// Configures ANGLE EGL and SDL GLES2 driver env vars on Darwin (`runtime.py:1386-1409`).
pub fn darwin_gles_environment(
    env: &mut BTreeMap<String, String>,
    root: &Path,
    gles: bool,
) -> Result<()> {
    if !gles {
        env.remove("SHIRAZ_EGL_LIBRARY");
        return Ok(());
    }
    let libs_dir = root.join(DARWIN_LIBRARIES);
    let libraries = std::fs::canonicalize(&libs_dir).unwrap_or(libs_dir);
    env.insert(
        "SHIRAZ_EGL_LIBRARY".to_owned(),
        libraries
            .join("libEGL.dylib")
            .to_string_lossy()
            .into_owned(),
    );
    if !env.contains_key("SHIRAZ_HOST_SDL_RENDER_DRIVER")
        && env
            .get("SHIRAZ_HOST_SDL_VIDEODRIVER")
            .is_none_or(|v| v == "cocoa")
    {
        env.insert(
            "SHIRAZ_HOST_SDL_RENDER_DRIVER".to_owned(),
            DARWIN_GL_RENDERER.to_owned(),
        );
    }
    if env.get("SHIRAZ_HOST_SDL_RENDER_DRIVER").map(String::as_str) == Some(DARWIN_GL_RENDERER) {
        env.insert(
            "SDL_VIDEO_EGL_DRIVER".to_owned(),
            libraries
                .join("libEGL.dylib")
                .to_string_lossy()
                .into_owned(),
        );
        env.insert(
            "SDL_VIDEO_GL_DRIVER".to_owned(),
            libraries
                .join("libGLESv2.dylib")
                .to_string_lossy()
                .into_owned(),
        );
    }
    Ok(())
}

/// Validates `<root>/.local/etc/fonts/fonts.conf` matches `runtime.py:997-1038`.
pub fn darwin_fontconfig_failure(root: &Path) -> Option<String> {
    let path = root.join(DARWIN_FONTCONFIG_FILE);
    let rerun = "; rerun make macos-graphics-deps";
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(err) => {
            return Some(format!(
                "{DARWIN_FONTCONFIG_FILE} cannot be read as fontconfig XML ({err}){rerun}"
            ));
        }
    };

    // Strip XML declarations / comments / DOCTYPE minimally for structural inspection.
    let mut stripped = text.as_str();
    let mut root_tag: Option<String> = None;
    let mut caches: Vec<String> = Vec::new();
    let mut dir_entries: Vec<String> = Vec::new();
    let mut include_entries: Vec<String> = Vec::new();

    let mut pos = 0usize;
    let bytes = stripped.as_bytes();
    while let Some(rel_lt) = stripped[pos..].find('<') {
        let lt = pos + rel_lt;
        if stripped[lt..].starts_with("<!--") {
            let Some(end) = stripped[lt + 4..].find("-->") else {
                return Some(format!(
                    "{DARWIN_FONTCONFIG_FILE} cannot be read as fontconfig XML (unclosed comment){rerun}"
                ));
            };
            pos = lt + 4 + end + 3;
            continue;
        }
        if stripped[lt..].starts_with("<?") {
            let Some(end) = stripped[lt + 2..].find("?>") else {
                return Some(format!(
                    "{DARWIN_FONTCONFIG_FILE} cannot be read as fontconfig XML (unclosed PI){rerun}"
                ));
            };
            pos = lt + 2 + end + 2;
            continue;
        }
        if stripped[lt..].starts_with("<!") {
            let Some(end) = stripped[lt + 2..].find('>') else {
                return Some(format!(
                    "{DARWIN_FONTCONFIG_FILE} cannot be read as fontconfig XML (unclosed DOCTYPE){rerun}"
                ));
            };
            pos = lt + 2 + end + 1;
            continue;
        }
        let Some(rel_gt) = stripped[lt + 1..].find('>') else {
            return Some(format!(
                "{DARWIN_FONTCONFIG_FILE} cannot be read as fontconfig XML (unclosed tag){rerun}"
            ));
        };
        let gt = lt + 1 + rel_gt;
        let inner = stripped[lt + 1..gt].trim();
        pos = gt + 1;
        if inner.starts_with('/') {
            continue;
        }
        let self_closing = inner.ends_with('/');
        let tag_body = inner.trim_end_matches('/').trim();
        let tag_name = tag_body
            .split(|c: char| c.is_whitespace())
            .next()
            .unwrap_or("");
        if root_tag.is_none() && !tag_name.is_empty() {
            root_tag = Some(tag_name.to_owned());
        }
        if let Some(prefix_val) = extract_attr(tag_body, "prefix")
            && matches!(prefix_val, "xdg" | "cwd" | "default" | "relative")
        {
            return Some(format!(
                "{DARWIN_FONTCONFIG_FILE} <{tag_name}> reads per-user or relative host state{rerun}"
            ));
        }

        if !self_closing && matches!(tag_name, "cachedir" | "dir" | "include") {
            let close_pat = format!("</{tag_name}>");
            if let Some(rel_close) = stripped[pos..].find(&close_pat) {
                let text_val = stripped[pos..pos + rel_close].trim().to_owned();
                if text_val.starts_with('~') {
                    return Some(format!(
                        "{DARWIN_FONTCONFIG_FILE} <{tag_name}> reads per-user or relative host state{rerun}"
                    ));
                }
                match tag_name {
                    "cachedir" => caches.push(text_val),
                    "dir" => dir_entries.push(text_val),
                    "include" => include_entries.push(text_val),
                    _ => {}
                }
                pos += rel_close + close_pat.len();
            } else {
                return Some(format!(
                    "{DARWIN_FONTCONFIG_FILE} cannot be read as fontconfig XML (missing </{tag_name}>){rerun}"
                ));
            }
        } else if !self_closing && pos < bytes.len() {
            let next_text_end = stripped[pos..].find('<').unwrap_or(stripped.len() - pos);
            if stripped[pos..pos + next_text_end].trim().starts_with('~') {
                return Some(format!(
                    "{DARWIN_FONTCONFIG_FILE} <{tag_name}> reads per-user or relative host state{rerun}"
                ));
            }
        }
    }
    let _ = &mut stripped;

    let Some(rtag) = root_tag else {
        return Some(format!(
            "{DARWIN_FONTCONFIG_FILE} cannot be read as fontconfig XML (empty){rerun}"
        ));
    };
    if rtag != "fontconfig" {
        return Some(format!(
            "{DARWIN_FONTCONFIG_FILE} has root <{rtag}>, not <fontconfig>{rerun}"
        ));
    }

    let cache = root.join(".local/var/cache/fontconfig");
    let cache_str = cache.to_string_lossy().into_owned();
    if caches != [cache_str.as_str()] {
        return Some(format!(
            "{DARWIN_FONTCONFIG_FILE} cache directories {caches:?} are not exactly {cache_str}{rerun}"
        ));
    }
    if !cache.is_dir() || !is_writable_dir(&cache) {
        return Some(format!(
            "fontconfig cache directory {cache_str} is missing or not writable{rerun}"
        ));
    }

    let fonts = root.join(".local/share/shiraz/fonts");
    let fonts_str = fonts.to_string_lossy().into_owned();
    for (tag, raw_val) in dir_entries
        .iter()
        .map(|v| ("dir", v))
        .chain(include_entries.iter().map(|v| ("include", v)))
    {
        let value = Path::new(raw_val);
        let allowed = value.is_absolute()
            && (value.starts_with(root)
                || (tag == "dir" && DARWIN_SYSTEM_FONT_DIRS.contains(&raw_val.as_str())));
        if !allowed {
            return Some(format!(
                "{DARWIN_FONTCONFIG_FILE} <{tag}> {raw_val} is neither inside this checkout ({}) nor a read-only system font directory{rerun}",
                root.display()
            ));
        }
    }
    if !dir_entries.iter().any(|d| d == &fonts_str) {
        return Some(format!(
            "{DARWIN_FONTCONFIG_FILE} does not list the bundled font directory {fonts_str}{rerun}"
        ));
    }
    None
}

fn extract_attr<'a>(tag_body: &'a str, attr: &str) -> Option<&'a str> {
    let needle_dq = format!("{attr}=\"");
    if let Some(pos) = tag_body.find(&needle_dq) {
        let rest = &tag_body[pos + needle_dq.len()..];
        if let Some(end) = rest.find('"') {
            return Some(&rest[..end]);
        }
    }
    let needle_sq = format!("{attr}='");
    if let Some(pos) = tag_body.find(&needle_sq) {
        let rest = &tag_body[pos + needle_sq.len()..];
        if let Some(end) = rest.find('\'') {
            return Some(&rest[..end]);
        }
    }
    None
}

fn is_writable_dir(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use rustix::fs::{Access, access};
        access(path, Access::WRITE_OK | Access::EXEC_OK).is_ok()
    }
    #[cfg(not(unix))]
    {
        path.is_dir()
    }
}
