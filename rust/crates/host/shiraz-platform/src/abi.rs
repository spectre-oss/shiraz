// SPDX-License-Identifier: GPL-3.0-only
//! Host CPU architecture, page size, and AOSP prebuilt host layout helpers.

use std::path::{Path, PathBuf};

pub use shiraz_types::abi::{
    Abi, HostOs, default_host_page_size, elf_needs_copy_load, native_abi, supports_native_abis,
};

use crate::error::Result;

/// Returns the active host CPU architecture string (`uname().machine` on Unix).
pub fn current_machine() -> String {
    #[cfg(unix)]
    {
        let info = rustix::system::uname();
        let machine = info.machine().to_string_lossy();
        if !machine.is_empty() {
            return machine.into_owned();
        }
    }
    std::env::consts::ARCH.to_owned()
}

/// Returns the host virtual memory page size in bytes.
///
/// When both `os` and `abi` are `None` on Unix, queries the live kernel page size
/// via `rustix::param::page_size()`. Otherwise delegates to `default_host_page_size`.
pub fn host_page_size(os: Option<HostOs>, abi: Option<Abi>) -> usize {
    if os.is_none() && abi.is_none() {
        #[cfg(unix)]
        {
            let size = rustix::param::page_size();
            if size > 0 {
                return size;
            }
        }
        let detected_os = HostOs::current().unwrap_or(HostOs::Linux);
        let machine = current_machine();
        let detected_abi = native_abi(Some(&machine));
        return default_host_page_size(detected_os, detected_abi);
    }
    let resolved_os = os.unwrap_or_else(|| HostOs::current().unwrap_or(HostOs::Linux));
    default_host_page_size(resolved_os, abi)
}

/// Returns `true` if an ELF `PT_LOAD` alignment requires copy-loading on the host.
pub fn host_elf_needs_copy_load(p_align: Option<u64>, page_size: Option<usize>) -> Result<bool> {
    let resolved_page_size = page_size.unwrap_or_else(|| host_page_size(None, None));
    Ok(elf_needs_copy_load(p_align, resolved_page_size)?)
}

/// Returns the AOSP `HOST_PREBUILT_TAG` (`linux-x86`, `darwin-x86`, `windows-x86`).
pub fn host_tag(os: HostOs) -> &'static str {
    os.host_tag()
}

/// Returns `out/host/<tag>` relative or rooted under `tree`.
pub fn host_out_dir(tree: Option<&Path>, os: HostOs) -> PathBuf {
    let rel = Path::new("out").join("host").join(host_tag(os));
    match tree {
        Some(root) => root.join(rel),
        None => rel,
    }
}
