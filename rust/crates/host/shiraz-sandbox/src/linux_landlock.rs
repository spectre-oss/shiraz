// SPDX-License-Identifier: GPL-3.0-only
//! Linux Landlock filesystem rules and optional process and socket scoping (ABI 6+).

use crate::error::Result;

/// Render nodes allow 3D without granting mode setting or access to input devices.
/// A bind mount can have a regular-file directory entry while the mounted node
/// itself is a device. Inspect the latter without following symbolic links.
#[cfg(target_os = "linux")]
pub fn render_nodes() -> Vec<std::path::PathBuf> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let Ok(devices) = std::fs::read_dir("/dev/dri") else {
        return Vec::new();
    };
    devices
        .flatten()
        .filter_map(|device| {
            let name = device.file_name();
            let suffix = name.to_str()?.strip_prefix("renderD")?;
            if suffix.is_empty() || !suffix.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let path = device.path();
            let meta = path.symlink_metadata().ok()?;
            (meta.file_type().is_char_device()
                && libc::major(meta.rdev()) == 226
                && libc::minor(meta.rdev()).to_string() == suffix)
                .then_some(path)
        })
        .collect()
}

/// Returns the active Linux kernel Landlock ABI version (`> 0`), or `0` if unsupported.
pub fn landlock_abi_version() -> i32 {
    #[cfg(target_os = "linux")]
    {
        linux_impl::abi_version()
    }
    #[cfg(not(target_os = "linux"))]
    {
        0
    }
}

/// Applies `PR_SET_NO_NEW_PRIVS = 1` on Linux.
pub fn apply_no_new_privs() -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        linux_impl::set_no_new_privs()
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(crate::error::SandboxError::Landlock {
            errno: 38,
            message: "PR_SET_NO_NEW_PRIVS is only supported on Linux".to_owned(),
        })
    }
}

/// Enforces Landlock filesystem access rules on the current process (`read_only_paths`, `read_write_paths`).
pub fn apply_linux_landlock(read_only_paths: &[String], read_write_paths: &[String]) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        linux_impl::apply(read_only_paths, read_write_paths)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (read_only_paths, read_write_paths);
        Err(crate::error::SandboxError::Landlock {
            errno: 38,
            message: "Landlock is only supported on Linux".to_owned(),
        })
    }
}

#[cfg(target_os = "linux")]
mod linux_impl {
    use std::ffi::CString;
    use std::path::Path;

    use crate::error::{Result, SandboxError};

    // Identical on x86_64 and aarch64 Linux kernels.
    const SYS_LANDLOCK_CREATE_RULESET: libc::c_long = 444;
    const SYS_LANDLOCK_ADD_RULE: libc::c_long = 445;
    const SYS_LANDLOCK_RESTRICT_SELF: libc::c_long = 446;

    const LANDLOCK_CREATE_RULESET_VERSION: libc::c_uint = 1 << 0;
    const LANDLOCK_RULE_PATH_BENEATH: libc::c_uint = 1;

    const ACCESS_FS_EXECUTE: u64 = 1 << 0;
    const ACCESS_FS_WRITE_FILE: u64 = 1 << 1;
    const ACCESS_FS_READ_FILE: u64 = 1 << 2;
    const ACCESS_FS_READ_DIR: u64 = 1 << 3;
    const ACCESS_FS_REMOVE_DIR: u64 = 1 << 4;
    const ACCESS_FS_REMOVE_FILE: u64 = 1 << 5;
    const ACCESS_FS_MAKE_CHAR: u64 = 1 << 6;
    const ACCESS_FS_MAKE_DIR: u64 = 1 << 7;
    const ACCESS_FS_MAKE_REG: u64 = 1 << 8;
    const ACCESS_FS_MAKE_SOCK: u64 = 1 << 9;
    const ACCESS_FS_MAKE_FIFO: u64 = 1 << 10;
    const ACCESS_FS_MAKE_BLOCK: u64 = 1 << 11;
    const ACCESS_FS_MAKE_SYM: u64 = 1 << 12;
    const ACCESS_FS_REFER: u64 = 1 << 13;
    const ACCESS_FS_TRUNCATE: u64 = 1 << 14;

    const DIR_ONLY_ACCESS: u64 = ACCESS_FS_READ_DIR
        | ACCESS_FS_REMOVE_DIR
        | ACCESS_FS_REMOVE_FILE
        | ACCESS_FS_MAKE_CHAR
        | ACCESS_FS_MAKE_DIR
        | ACCESS_FS_MAKE_REG
        | ACCESS_FS_MAKE_SOCK
        | ACCESS_FS_MAKE_FIFO
        | ACCESS_FS_MAKE_BLOCK
        | ACCESS_FS_MAKE_SYM
        | ACCESS_FS_REFER;

    const SCOPE_ABSTRACT_UNIX_SOCKET: u64 = 1 << 0;
    const SCOPE_SIGNAL: u64 = 1 << 1;

    #[repr(C)]
    struct LandlockRulesetAttr {
        handled_access_fs: u64,
        handled_access_net: u64,
        scoped: u64,
    }
    #[repr(C, packed)]
    struct LandlockPathBeneathAttr {
        allowed_access: u64,
        parent_fd: i32,
    }

    struct OwnedFd(libc::c_int);

    impl Drop for OwnedFd {
        fn drop(&mut self) {
            if self.0 >= 0 {
                // SAFETY: `self.0` is an owned file descriptor returned by `open` or
                // `landlock_create_ruleset` and is closed exactly once on drop.
                unsafe {
                    libc::close(self.0);
                }
            }
        }
    }

    fn last_errno(fallback: i32) -> i32 {
        std::io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(fallback)
    }

    pub(super) fn abi_version() -> i32 {
        // SAFETY: Querying Landlock ABI version passes NULL attr and size 0 as
        // documented by landlock_create_ruleset(2) with LANDLOCK_CREATE_RULESET_VERSION.
        let abi = unsafe {
            libc::syscall(
                SYS_LANDLOCK_CREATE_RULESET,
                std::ptr::null::<libc::c_void>(),
                0usize as libc::size_t,
                LANDLOCK_CREATE_RULESET_VERSION,
            )
        };
        if abi > 0 { abi as i32 } else { 0 }
    }

    pub(super) fn set_no_new_privs() -> Result<()> {
        // SAFETY: `prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0)` takes no pointers and
        // passes five `c_ulong`/`c_int` arguments matching Linux prctl(2).
        let rc = unsafe {
            libc::prctl(
                libc::PR_SET_NO_NEW_PRIVS,
                1 as libc::c_ulong,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
            )
        };
        if rc != 0 {
            let errno = last_errno(libc::EPERM);
            return Err(SandboxError::Landlock {
                errno,
                message: format!("prctl(PR_SET_NO_NEW_PRIVS) failed: errno {errno}"),
            });
        }
        Ok(())
    }

    fn add_path_rule(ruleset_fd: libc::c_int, path: &str, mut access: u64) -> Result<bool> {
        if path.is_empty() || !path.starts_with('/') || path.contains('\0') {
            return Err(SandboxError::Landlock {
                errno: libc::EINVAL,
                message: format!("Invalid Landlock path: {path:?}"),
            });
        }
        let p = Path::new(path);
        if !p.exists() {
            return Ok(false);
        }
        if !p.is_dir() {
            access &= !DIR_ONLY_ACCESS;
            if access == 0 {
                return Ok(false);
            }
        }
        let c_path = CString::new(path).map_err(|_| SandboxError::Landlock {
            errno: libc::EINVAL,
            message: format!("Path contains interior NUL byte: {path:?}"),
        })?;

        // SAFETY: `c_path` is a valid NUL-terminated C string; `O_PATH | O_CLOEXEC`
        // requires no mode argument and yields a kernel path descriptor for Landlock.
        let raw_fd = unsafe { libc::open(c_path.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        if raw_fd < 0 {
            let errno = last_errno(libc::ENOENT);
            if errno == libc::ENOENT {
                return Ok(false);
            }
            return Err(SandboxError::Landlock {
                errno,
                message: format!("open({path:?}, O_PATH) failed: errno {errno}"),
            });
        }
        let fd = OwnedFd(raw_fd);
        let attr = LandlockPathBeneathAttr {
            allowed_access: access,
            parent_fd: fd.0,
        };

        // SAFETY: `ruleset_fd` and `fd.0` are valid open FDs and `&attr` points to a
        // 12-byte packed `landlock_path_beneath_attr` struct valid for the syscall duration.
        let rc = unsafe {
            libc::syscall(
                SYS_LANDLOCK_ADD_RULE,
                ruleset_fd,
                LANDLOCK_RULE_PATH_BENEATH,
                &attr as *const LandlockPathBeneathAttr,
                0 as libc::c_uint,
            )
        };
        if rc != 0 {
            let errno = last_errno(libc::EINVAL);
            return Err(SandboxError::Landlock {
                errno,
                message: format!("landlock_add_rule({path:?}) failed: errno {errno}"),
            });
        }
        Ok(true)
    }

    pub(super) fn apply(read_only_paths: &[String], read_write_paths: &[String]) -> Result<()> {
        let abi = abi_version();
        if abi <= 0 {
            return Err(SandboxError::Landlock {
                errno: libc::ENOSYS,
                message: "Landlock LSM is unavailable on this kernel".to_owned(),
            });
        }

        let read_rights = ACCESS_FS_EXECUTE | ACCESS_FS_READ_FILE | ACCESS_FS_READ_DIR;
        let mut write_rights = ACCESS_FS_WRITE_FILE
            | ACCESS_FS_REMOVE_DIR
            | ACCESS_FS_REMOVE_FILE
            | ACCESS_FS_MAKE_DIR
            | ACCESS_FS_MAKE_REG
            | ACCESS_FS_MAKE_SYM
            | ACCESS_FS_MAKE_SOCK
            | ACCESS_FS_MAKE_FIFO;
        let mut handled = read_rights | write_rights | ACCESS_FS_MAKE_CHAR | ACCESS_FS_MAKE_BLOCK;
        if abi >= 2 {
            handled |= ACCESS_FS_REFER;
            write_rights |= ACCESS_FS_REFER;
        }
        if abi >= 3 {
            handled |= ACCESS_FS_TRUNCATE;
            write_rights |= ACCESS_FS_TRUNCATE;
        }

        // Scope signals to processes in this domain and prevent abstract
        // UNIX socket connections to unrelated host services. Inherited
        // broker sockets and explicitly mounted pathname sockets still work.
        let attr = LandlockRulesetAttr {
            handled_access_fs: handled,
            handled_access_net: 0,
            scoped: if abi >= 6 {
                SCOPE_ABSTRACT_UNIX_SOCKET | SCOPE_SIGNAL
            } else {
                0
            },
        };
        let size = if abi >= 6 {
            std::mem::size_of::<LandlockRulesetAttr>()
        } else {
            std::mem::size_of::<u64>()
        };
        // SAFETY: pass the C layout supported by the running kernel. Older
        // kernels receive only the filesystem rights field at offset zero.
        let raw_ruleset_fd = unsafe {
            libc::syscall(
                SYS_LANDLOCK_CREATE_RULESET,
                &attr as *const LandlockRulesetAttr,
                size as libc::size_t,
                0 as libc::c_uint,
            )
        };
        if raw_ruleset_fd < 0 {
            let errno = last_errno(libc::ENOSYS);
            return Err(SandboxError::Landlock {
                errno,
                message: format!("landlock_create_ruleset failed: errno {errno}"),
            });
        }
        let ruleset_fd = OwnedFd(raw_ruleset_fd as libc::c_int);

        let mut added = 0usize;
        for path in read_only_paths {
            if add_path_rule(ruleset_fd.0, path, read_rights)? {
                added += 1;
            }
        }
        for path in read_write_paths {
            if add_path_rule(ruleset_fd.0, path, read_rights | write_rights)? {
                added += 1;
            }
        }
        if added == 0 {
            return Err(SandboxError::Landlock {
                errno: libc::ENOENT,
                message: "No existing paths matched Landlock ruleset".to_owned(),
            });
        }

        set_no_new_privs()?;
        // SAFETY: `ruleset_fd.0` is an open Landlock ruleset FD, `PR_SET_NO_NEW_PRIVS`
        // has just succeeded, and flags = 0 as required by landlock_restrict_self(2).
        let rc =
            unsafe { libc::syscall(SYS_LANDLOCK_RESTRICT_SELF, ruleset_fd.0, 0 as libc::c_uint) };
        if rc != 0 {
            let errno = last_errno(libc::EPERM);
            return Err(SandboxError::Landlock {
                errno,
                message: format!("landlock_restrict_self failed: errno {errno}"),
            });
        }
        Ok(())
    }
}
