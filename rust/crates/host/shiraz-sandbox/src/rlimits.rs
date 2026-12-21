// SPDX-License-Identifier: GPL-3.0-only
//! Linux resource limit (`RLIMIT_AS`, `RLIMIT_NPROC`) enforcement prior to `execvp`.

use crate::error::{Result, SandboxError};

/// Enforces optional `RLIMIT_AS` (bytes) and `RLIMIT_NPROC` limits on Linux.
///
/// Rejects `Some(0)` as `InvalidArgument`. Clamps requested values to the existing
/// hard `rlim_max` when `rlim_max != RLIM_INFINITY` so unprivileged processes do not
/// fail with `EPERM` when tightening limits below an existing finite cap.
pub fn apply_linux_rlimits(rlimit_as_bytes: Option<u64>, rlimit_nproc: Option<u32>) -> Result<()> {
    if rlimit_as_bytes == Some(0) {
        return Err(SandboxError::InvalidArgument(
            "rlimit_as_bytes must be positive".to_owned(),
        ));
    }
    if rlimit_nproc == Some(0) {
        return Err(SandboxError::InvalidArgument(
            "rlimit_nproc must be positive".to_owned(),
        ));
    }

    #[cfg(target_os = "linux")]
    {
        if let Some(bytes) = rlimit_as_bytes {
            apply_single_rlimit(libc::RLIMIT_AS, "RLIMIT_AS", bytes)?;
        }
        if let Some(nproc) = rlimit_nproc {
            apply_single_rlimit(libc::RLIMIT_NPROC, "RLIMIT_NPROC", u64::from(nproc))?;
        }
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
fn apply_single_rlimit(
    #[cfg(target_env = "musl")] resource: libc::c_int,
    #[cfg(not(target_env = "musl"))] resource: libc::__rlimit_resource_t,
    name: &'static str,
    requested: u64,
) -> Result<()> {
    let mut cur = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `cur` is a properly aligned, mutable `libc::rlimit` struct valid for
    // the duration of `getrlimit(2)`.
    let get_rc = unsafe { libc::getrlimit(resource, &mut cur) };
    if get_rc != 0 {
        let errno = std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EINVAL);
        return Err(SandboxError::Rlimit {
            resource: name,
            errno,
            message: format!("getrlimit({name}) failed: errno {errno}"),
        });
    }

    let req_rlim = requested as libc::rlim_t;
    let effective = if cur.rlim_max == libc::RLIM_INFINITY {
        req_rlim
    } else {
        req_rlim.min(cur.rlim_max)
    };
    let next = libc::rlimit {
        rlim_cur: effective,
        rlim_max: effective,
    };
    // SAFETY: `next` is an initialized `libc::rlimit` struct with `rlim_cur <= rlim_max`
    // and `rlim_max <= cur.rlim_max`, valid for the duration of `setrlimit(2)`.
    let set_rc = unsafe { libc::setrlimit(resource, &next) };
    if set_rc != 0 {
        let errno = std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EPERM);
        return Err(SandboxError::Rlimit {
            resource: name,
            errno,
            message: format!("setrlimit({name}, {effective}) failed: errno {errno}"),
        });
    }
    Ok(())
}
