// SPDX-License-Identifier: GPL-3.0-only
//! Linux user/UTS/IPC/network namespace isolation for unprivileged app sandboxing.

use serde::{Deserialize, Serialize};

use crate::error::Result;

/// Configuration selecting which Linux namespaces to unshare prior to exec.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinuxNamespaceConfig {
    pub user: bool,
    pub uts: bool,
    pub ipc: bool,
    pub net: bool,
}

impl LinuxNamespaceConfig {
    /// Returns `true` if at least one namespace flag is enabled.
    pub fn any_enabled(&self) -> bool {
        self.user || self.uts || self.ipc || self.net
    }
}

/// Probes whether unprivileged Linux user namespaces can be created and mapped
/// without mutating the calling process.
pub fn probe_user_namespaces() -> bool {
    #[cfg(target_os = "linux")]
    {
        linux_impl::probe_user_namespaces()
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

/// Applies the configured Linux namespaces (`CLONE_NEWUSER`, `CLONE_NEWUTS`,
/// `CLONE_NEWIPC`, `CLONE_NEWNET`) to the current process.
///
/// Must be called **before** `PR_SET_NO_NEW_PRIVS`, Landlock, or seccomp.
pub fn apply_linux_namespaces(cfg: &LinuxNamespaceConfig) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        linux_impl::apply(cfg, false)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = cfg;
        Err(crate::error::SandboxError::Namespace {
            errno: 38,
            message: "Linux namespaces are only supported on Linux".to_owned(),
        })
    }
}

/// Enter the app's own user and mount namespaces together. This must run in
/// the child helper before any other threads or mounts have been created.
#[cfg(target_os = "linux")]
pub fn enter_app_namespaces(offline: bool) -> Result<()> {
    linux_impl::apply(
        &LinuxNamespaceConfig {
            user: true,
            uts: true,
            ipc: true,
            net: offline,
        },
        true,
    )
}

#[cfg(target_os = "linux")]
mod linux_impl {
    use std::fs::OpenOptions;
    use std::io::Write;
    use std::path::Path;

    use super::LinuxNamespaceConfig;
    use crate::error::{Result, SandboxError};

    const SANDBOX_HOSTNAME: &[u8] = b"shiraz-app";

    fn last_errno(fallback: i32) -> i32 {
        std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(fallback)
    }

    fn format_id_map(id: u32, buf: &mut [u8; 32]) -> usize {
        // Formats "0 <id> 1\n" with zero allocations (async-signal-safe).
        let mut idx = 0usize;
        buf[idx] = b'0';
        idx += 1;
        buf[idx] = b' ';
        idx += 1;

        let mut digits = [0u8; 10];
        let mut dlen = 0usize;
        let mut v = id;
        if v == 0 {
            digits[0] = b'0';
            dlen = 1;
        } else {
            while v > 0 {
                digits[dlen] = b'0' + (v % 10) as u8;
                v /= 10;
                dlen += 1;
            }
        }
        while dlen > 0 {
            dlen -= 1;
            buf[idx] = digits[dlen];
            idx += 1;
        }

        buf[idx] = b' ';
        idx += 1;
        buf[idx] = b'1';
        idx += 1;
        buf[idx] = b'\n';
        idx += 1;
        idx
    }

    unsafe fn write_raw_proc_file(
        path: *const libc::c_char,
        data: &[u8],
        ignore_enoent: bool,
    ) -> bool {
        // SAFETY: Caller supplies a valid NUL-terminated static path and readable slice.
        let fd = unsafe { libc::open(path, libc::O_WRONLY | libc::O_CLOEXEC) };
        if fd < 0 {
            return ignore_enoent && last_errno(libc::EPERM) == libc::ENOENT;
        }
        // SAFETY: `fd` is a valid open descriptor and `data` stays valid for `write`.
        let written = unsafe { libc::write(fd, data.as_ptr().cast::<libc::c_void>(), data.len()) };
        // SAFETY: `fd` is owned here and closed exactly once.
        unsafe {
            libc::close(fd);
        }
        written >= 0 && (written as usize) == data.len()
    }

    pub(super) fn probe_user_namespaces() -> bool {
        if let Ok(raw) = std::fs::read_to_string("/proc/sys/kernel/unprivileged_userns_clone")
            && raw.trim() == "0"
        {
            return false;
        }
        if let Ok(raw) = std::fs::read_to_string("/proc/sys/user/max_user_namespaces")
            && raw.trim().parse::<u64>().ok() == Some(0)
        {
            return false;
        }

        // Capture IDs and format buffers before fork so the child only executes
        // async-signal-safe syscalls.
        // SAFETY: `geteuid`/`getegid` take no arguments and cannot fail.
        let (euid, egid) = unsafe { (libc::geteuid(), libc::getegid()) };
        let mut uid_buf = [0u8; 32];
        let uid_len = format_id_map(euid, &mut uid_buf);
        let mut gid_buf = [0u8; 32];
        let gid_len = format_id_map(egid, &mut gid_buf);

        // SAFETY: The child branch performs only raw async-signal-safe syscalls
        // (`unshare`, `open`, `write`, `close`, `_exit`) and never touches Rust locks or stdio.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return false;
        }
        if pid == 0 {
            // SAFETY: Unsharing CLONE_NEWUSER only affects the short-lived child process.
            if unsafe { libc::unshare(libc::CLONE_NEWUSER) } != 0 {
                // SAFETY: `_exit` terminates the child immediately without running destructors.
                unsafe { libc::_exit(1) };
            }
            // SAFETY: Static NUL-terminated procfs paths and initialized stack slices.
            unsafe {
                if !write_raw_proc_file(c"/proc/self/setgroups".as_ptr(), b"deny", true) {
                    libc::_exit(2);
                }
                if !write_raw_proc_file(c"/proc/self/uid_map".as_ptr(), &uid_buf[..uid_len], false)
                {
                    libc::_exit(3);
                }
                if !write_raw_proc_file(c"/proc/self/gid_map".as_ptr(), &gid_buf[..gid_len], false)
                {
                    libc::_exit(4);
                }
                libc::_exit(0);
            }
        }

        let mut status: libc::c_int = 0;
        loop {
            // SAFETY: `pid > 0` is our forked child and `&mut status` is valid writable storage.
            let waited = unsafe { libc::waitpid(pid, &mut status, 0) };
            if waited < 0 {
                if last_errno(libc::ECHILD) == libc::EINTR {
                    continue;
                }
                return false;
            }
            return waited == pid && libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0;
        }
    }

    fn write_proc_file(path: &Path, content: &[u8], ignore_enoent: bool) -> Result<()> {
        let mut file = match OpenOptions::new().write(true).open(path) {
            Ok(f) => f,
            Err(err) => {
                if ignore_enoent && err.raw_os_error() == Some(libc::ENOENT) {
                    return Ok(());
                }
                let errno = err.raw_os_error().unwrap_or(libc::EPERM);
                return Err(SandboxError::Namespace {
                    errno,
                    message: format!("open({}) failed: {err}", path.display()),
                });
            }
        };
        let written = file.write(content).map_err(|err| {
            let errno = err.raw_os_error().unwrap_or(libc::EPERM);
            SandboxError::Namespace {
                errno,
                message: format!("write({}) failed: {err}", path.display()),
            }
        })?;
        if written != content.len() {
            return Err(SandboxError::Namespace {
                errno: libc::EIO,
                message: format!(
                    "short write to {}: wrote {written} of {} bytes",
                    path.display(),
                    content.len()
                ),
            });
        }
        Ok(())
    }

    pub(super) fn apply(cfg: &LinuxNamespaceConfig, private_root: bool) -> Result<()> {
        let mut flags: libc::c_int = if private_root { libc::CLONE_NEWNS } else { 0 };
        if cfg.user {
            flags |= libc::CLONE_NEWUSER;
        }
        if cfg.uts {
            flags |= libc::CLONE_NEWUTS;
        }
        if cfg.ipc {
            flags |= libc::CLONE_NEWIPC;
        }
        if cfg.net {
            flags |= libc::CLONE_NEWNET;
        }
        if flags == 0 {
            return Ok(());
        }

        // Capture real/effective IDs before entering the new user namespace.
        // SAFETY: `geteuid`/`getegid` take no arguments and cannot fail.
        let (euid, egid) = unsafe { (libc::geteuid(), libc::getegid()) };

        // SAFETY: `unshare(2)` takes a bitmask of `CLONE_NEW*` flags.
        let rc = unsafe { libc::unshare(flags) };
        if rc != 0 {
            let errno = last_errno(libc::EPERM);
            return Err(SandboxError::Namespace {
                errno,
                message: format!("unshare(0x{flags:x}) failed: errno {errno}"),
            });
        }

        if cfg.user {
            write_proc_file(Path::new("/proc/self/setgroups"), b"deny", true)?;
            // Avoid giving the guest uid 0 inside its namespace, even if a
            // launcher happens to be running with elevated privileges.
            let uid = if private_root { euid.max(1) } else { 0 };
            let gid = if private_root { egid.max(1) } else { 0 };
            let uid_map = format!("{uid} {euid} 1\n");
            let gid_map = format!("{gid} {egid} 1\n");
            write_proc_file(Path::new("/proc/self/uid_map"), uid_map.as_bytes(), false)?;
            write_proc_file(Path::new("/proc/self/gid_map"), gid_map.as_bytes(), false)?;
        }

        if cfg.uts {
            // Best-effort hostname assignment inside the isolated UTS namespace.
            // SAFETY: `SANDBOX_HOSTNAME` points to 10 valid bytes for the syscall duration.
            let _ = unsafe {
                libc::sethostname(
                    SANDBOX_HOSTNAME.as_ptr().cast::<libc::c_char>(),
                    SANDBOX_HOSTNAME.len(),
                )
            };
        }

        Ok(())
    }
}
