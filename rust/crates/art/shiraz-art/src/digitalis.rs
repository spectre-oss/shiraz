// SPDX-License-Identifier: GPL-3.0-only
//! Select the optional ARM64 bridge only after validating configuration APKs.
//! Guest Bionic must never be on the host dynamic linker's search path.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use shiraz_platform::abi::{Abi, native_abi, supports_native_abis};

use crate::{ArtError, Result};

pub(crate) struct Digitalis {
    pub library: PathBuf,
    pub system: PathBuf,
    pub read_only: Vec<String>,
    pub vulkan: bool,
}

const BRIDGE: &str = "libberberis_arm64.so";
const REQUIRED_PROXIES: [&str; 2] = ["libberberis_proxy_libc.so", "libberberis_proxy_libm.so"];
const GUEST_FILES: [&str; 3] = [
    "bin/arm64/app_process64",
    "bin/arm64/linker64",
    "etc/ld.config.arm64.txt",
];

fn required_file(path: &Path) -> Result<String> {
    if !path.is_file() || path.canonicalize()? != path {
        return Err(ArtError::Format(format!(
            "Missing or aliased Digitalis file {}",
            path.display()
        )));
    }
    path.to_str()
        .map(String::from)
        .ok_or_else(|| ArtError::Format("Digitalis paths must be valid UTF-8".into()))
}

fn libraries(dir: &Path, prefix: &str, required: &[&str]) -> Result<Vec<String>> {
    let mut files = Vec::new();
    for entry in dir.read_dir()? {
        let path = entry?.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !name.starts_with(prefix) || !name.ends_with(".so") {
            continue;
        }
        if files.len() == 128 {
            return Err(ArtError::Format(
                "Too many Digitalis support libraries".into(),
            ));
        }
        files.push(required_file(&path)?);
    }
    for name in required {
        if !files.iter().any(|file| Path::new(file).ends_with(name)) {
            return Err(ArtError::Format(format!(
                "Incomplete Digitalis runtime, missing {name}"
            )));
        }
    }
    files.sort_unstable();
    Ok(files)
}

impl Digitalis {
    pub fn select(
        root: &Path,
        abis: &[String],
        machine: &str,
        env: &BTreeMap<String, String>,
    ) -> Result<Option<Self>> {
        let candidates: Vec<_> = abis.iter().map(String::as_str).collect();
        if supports_native_abis(&candidates, Some(machine)) {
            return Ok(None);
        }
        if native_abi(Some(machine)) != Some(Abi::X86_64) || !candidates.contains(&"arm64-v8a") {
            return Err(ArtError::Format(format!(
                "APK has no native ABI candidate for this host ({machine})"
            )));
        }
        let configured = |key| env.get(key).filter(|s| !s.is_empty()).map(PathBuf::from);
        let system = configured("SHIRAZ_DIGITALIS_GUEST_SYSTEM")
            .or_else(|| configured("DIGITALIS_GUEST_SYSTEM"))
            .or_else(|| Path::new("/system/bin/arm64/app_process64").is_file().then(|| PathBuf::from("/system")))
            .ok_or_else(|| ArtError::Format(
                "ARM64 on x86_64 requires Digitalis guest libraries. Set --digitalis-system to the guest system directory".into(),
            ))?.canonicalize()?;
        let library = configured("SHIRAZ_DIGITALIS_LIBRARY")
            .unwrap_or_else(|| root.join("build/digitalis-host").join(BRIDGE))
            .canonicalize()
            .map_err(|_| ArtError::Format(
                "Missing Digitalis host bridge. Run make runtime-digitalis or set SHIRAZ_DIGITALIS_LIBRARY".into()
            ))?;
        let Some(host) = library.parent().filter(|_| library.is_file()) else {
            return Err(ArtError::Format("Expected a Digitalis bridge file".into()));
        };
        let mut read_only = vec![required_file(&library)?];
        read_only.extend(libraries(host, "libberberis_proxy_", &REQUIRED_PROXIES)?);
        let extensions = host.join("rust");
        if extensions.is_dir() {
            read_only.extend(libraries(&extensions, "libberberis_proxy_", &[])?);
        }
        for guest in GUEST_FILES {
            read_only.push(required_file(&system.join(guest))?);
        }
        // The guest Vulkan loader consists of forwarding stubs. Without a
        // matching proxy, resolving its first symbol aborts the guest instead
        // of letting an optional Vulkan probe fall back to GLES.
        let vulkan = read_only
            .iter()
            .any(|file| Path::new(file).ends_with("libberberis_proxy_libvulkan.so"))
            && system.join("lib64/arm64/libvulkan.so").is_file();
        let mut guest = libraries(
            &system.join("lib64/arm64"),
            "",
            &["libc.so", "libm.so", "libdl.so", "libnative_bridge_vdso.so"],
        )?;
        if !vulkan {
            guest.retain(|file| !Path::new(file).ends_with("libvulkan.so"));
        }
        read_only.extend(guest);
        Ok(Some(Self {
            library,
            system,
            read_only,
            vulkan,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn native_and_pure_dex_do_not_probe_bridge() {
        let env = BTreeMap::from([("SHIRAZ_DIGITALIS_LIBRARY".into(), "/missing".into())]);
        for (machine, abis) in [
            ("x86_64", vec![]),
            ("x86_64", vec!["x86_64".into(), "arm64-v8a".into()]),
            ("aarch64", vec!["arm64-v8a".into()]),
        ] {
            assert!(
                Digitalis::select(Path::new("/"), &abis, machine, &env)
                    .unwrap()
                    .is_none()
            );
        }
        assert!(
            Digitalis::select(Path::new("/"), &["armeabi-v7a".into()], "x86_64", &env).is_err()
        );
    }

    #[test]
    fn arm64_requires_guest_and_host_files_and_excludes_siblings() {
        let root = tempfile::tempdir().unwrap();
        let host = root.path().join("build/digitalis-host");
        let guest = root.path().join("system");
        let env = BTreeMap::from([(
            "SHIRAZ_DIGITALIS_GUEST_SYSTEM".into(),
            guest.display().to_string(),
        )]);
        let select = || Digitalis::select(root.path(), &["arm64-v8a".into()], "x86_64", &env);
        fs::create_dir_all(&host).unwrap();
        for name in [BRIDGE, "unrelated.so", "libberberis_proxy_libc.so"] {
            fs::write(host.join(name), []).unwrap();
        }
        for name in GUEST_FILES {
            let path = guest.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, []).unwrap();
        }
        assert!(select().is_err());
        fs::write(host.join("libberberis_proxy_libm.so"), []).unwrap();
        assert!(select().is_err());
        let libs = guest.join("lib64/arm64");
        fs::create_dir_all(&libs).unwrap();
        for name in [
            "libc.so",
            "libm.so",
            "libdl.so",
            "libnative_bridge_vdso.so",
            "libvulkan.so",
            "private.txt",
        ] {
            fs::write(libs.join(name), []).unwrap();
        }
        let resolved = select().unwrap().unwrap();
        assert_eq!(resolved.read_only.len(), 10);
        assert!(!resolved.vulkan);
        assert!(
            !resolved
                .read_only
                .iter()
                .any(|p| p.ends_with("/libvulkan.so"))
        );
        fs::write(host.join("libberberis_proxy_libvulkan.so"), []).unwrap();
        let with_proxy = select().unwrap().unwrap();
        assert!(with_proxy.vulkan);
        assert!(
            with_proxy
                .read_only
                .iter()
                .any(|p| p.ends_with("/libvulkan.so"))
        );
        assert!(
            resolved
                .read_only
                .iter()
                .all(|p| !p.ends_with("private.txt") && !p.ends_with("unrelated.so"))
        );
        std::os::unix::fs::symlink(libs.join("private.txt"), libs.join("libalias.so")).unwrap();
        assert!(select().is_err());
    }
}
