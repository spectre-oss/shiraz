// SPDX-License-Identifier: GPL-3.0-only
//! Select the graphics driver belonging to the active NixOS generation.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

pub struct HostMesa {
    pub vendor: PathBuf,
    pub drivers: PathBuf,
    pub search: Vec<PathBuf>,
}

fn store_file(path: &Path) -> Option<PathBuf> {
    let path = path.canonicalize().ok()?;
    path.starts_with("/nix/store").then_some(path)
}

fn read_bounded(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let file = File::open(path).ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > limit {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

impl HostMesa {
    pub fn detect() -> Option<Self> {
        let driver = Path::new("/run/opengl-driver");
        let vendor = store_file(&driver.join("share/glvnd/egl_vendor.d/50_mesa.json"))?;
        let drivers = store_file(&driver.join("lib/dri"))?;
        let mesa = store_file(&driver.join("lib/libEGL_mesa.so.0"))?;
        let icd: serde_json::Value = serde_json::from_slice(&read_bounded(&vendor, 65536)?).ok()?;
        if store_file(Path::new(icd["ICD"]["library_path"].as_str()?))? != mesa {
            return None;
        }

        // The bundled Wayland client can lack symbols required by newer Mesa.
        // Use the driver's own dependencies. Never choose an arbitrary package
        // from the store or put a second glibc ahead of the bundled loader.
        let paths = shiraz_apk::elf::dynamic_search_path(&read_bounded(&mesa, 8 << 20)?).ok()??;
        let mut search = Vec::new();
        for dir in std::env::split_paths(&paths).filter(|p| p.starts_with("/nix/store")) {
            let Some(dir) = store_file(&dir) else {
                continue;
            };
            if !dir.join("libc.so.6").exists()
                && ["libwayland-client.so.0", "libdrm.so.2", "libgbm.so.1"]
                    .iter()
                    .any(|name| dir.join(name).is_file())
                && !search.contains(&dir)
            {
                search.push(dir);
            }
        }
        Some(Self {
            vendor,
            drivers,
            search,
        })
    }
}
