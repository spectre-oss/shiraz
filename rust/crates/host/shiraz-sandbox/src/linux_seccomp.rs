// SPDX-License-Identifier: GPL-3.0-only
//! Linux seccomp-BPF network and private filesystem process restrictions.

use crate::error::Result;

const BPF_LD: u16 = 0x00;
const BPF_W: u16 = 0x00;
const BPF_ABS: u16 = 0x20;
const BPF_JMP: u16 = 0x05;
const BPF_JEQ: u16 = 0x10;
const BPF_JGE: u16 = 0x30;
const BPF_K: u16 = 0x00;
const BPF_RET: u16 = 0x06;

const SECCOMP_RET_KILL_PROCESS: u32 = 0x8000_0000;
const SECCOMP_RET_ERRNO: u32 = 0x0005_0000;
const SECCOMP_RET_ALLOW: u32 = 0x7FFF_0000;

const AUDIT_ARCH_X86_64: u32 = 0xC000_003E;
const AUDIT_ARCH_AARCH64: u32 = 0xC000_00B7;

const AF_UNIX_VAL: u32 = 1;
const EPERM_VAL: u32 = 1;
const ENETUNREACH_VAL: u32 = 101;
const X32_SYSCALL_BIT: u32 = 0x4000_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeccompArch {
    X86_64,
    Aarch64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SockFilter {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

#[inline]
const fn bpf_stmt(code: u16, k: u32) -> SockFilter {
    SockFilter {
        code,
        jt: 0,
        jf: 0,
        k,
    }
}

#[inline]
const fn bpf_jump(code: u16, k: u32, jt: u8, jf: u8) -> SockFilter {
    SockFilter { code, jt, jf, k }
}

/// Builds the exact seccomp-BPF program matching `sandbox_exec.py:268-297`.
///
/// Blocks x32 syscalls (on `x86_64`) and `io_uring_{setup,enter,register}` with `EPERM`,
/// allows `socket`/`socketpair` only for `AF_UNIX` (returning `ENETUNREACH` otherwise),
/// and preserves all inherited file descriptors untouched.
pub fn build_no_network_bpf(arch: SeccompArch) -> Vec<SockFilter> {
    let mut insns = build_filter_prefix(arch);
    deny_network(&mut insns, arch);
    insns.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW));
    insns
}

fn build_filter_prefix(arch: SeccompArch) -> Vec<SockFilter> {
    let (audit_arch, reject_x32) = match arch {
        SeccompArch::X86_64 => (AUDIT_ARCH_X86_64, true),
        SeccompArch::Aarch64 => (AUDIT_ARCH_AARCH64, false),
    };
    let nr_io_uring = [425u32, 426u32, 427u32];

    let mut insns = Vec::with_capacity(18);
    // seccomp_data.arch at offset 4
    insns.push(bpf_stmt(BPF_LD | BPF_W | BPF_ABS, 4));
    insns.push(bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, audit_arch, 1, 0));
    insns.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_KILL_PROCESS));
    // seccomp_data.nr at offset 0
    insns.push(bpf_stmt(BPF_LD | BPF_W | BPF_ABS, 0));

    if reject_x32 {
        insns.push(bpf_jump(BPF_JMP | BPF_JGE | BPF_K, X32_SYSCALL_BIT, 0, 1));
        insns.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ERRNO | EPERM_VAL));
    }

    for nr in nr_io_uring {
        insns.push(bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, nr, 0, 1));
        insns.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ERRNO | EPERM_VAL));
    }

    insns
}

fn deny_network(insns: &mut Vec<SockFilter>, arch: SeccompArch) {
    let (nr_socket, nr_socketpair) = match arch {
        SeccompArch::X86_64 => (41u32, 53u32),
        SeccompArch::Aarch64 => (198u32, 199u32),
    };
    insns.push(bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, nr_socket, 1, 0));
    insns.push(bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, nr_socketpair, 0, 3));
    // seccomp_data.args[0] (domain, little-endian low 32-bit word) at offset 16
    insns.push(bpf_stmt(BPF_LD | BPF_W | BPF_ABS, 16));
    insns.push(bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, AF_UNIX_VAL, 1, 0));
    insns.push(bpf_stmt(
        BPF_RET | BPF_K,
        SECCOMP_RET_ERRNO | ENETUNREACH_VAL,
    ));
}
/// Installs the `--no-network` seccomp-BPF filter on the current Linux thread/process.
pub fn apply_linux_seccomp_no_network() -> Result<()> {
    #[cfg(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    {
        linux_impl::apply()
    }
    #[cfg(not(all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )))]
    {
        #[cfg(unix)]
        let errno = libc::ENOSYS;
        #[cfg(not(unix))]
        let errno = 38;
        Err(crate::error::SandboxError::Seccomp {
            errno,
            message: "seccomp network filter is unsupported on this architecture/OS".to_owned(),
        })
    }
}

/// In a private mount namespace, a normal offline app may still use the
/// desktop's media sockets. An isolated app always loses new Unix sockets
/// and may only open IP sockets with explicit network access.
/// The parent can pass a single already-connected window socket.
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrivateSockets {
    Online,
    Offline,
    PairsOnly,
    IpOnly,
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
mod linux_impl {
    use super::{SeccompArch, SockFilter, build_no_network_bpf};
    use crate::error::{Result, SandboxError};
    use crate::linux_landlock::apply_no_new_privs;

    #[repr(C)]
    struct SockFprog {
        len: libc::c_ushort,
        filter: *const SockFilter,
    }

    pub(super) fn apply() -> Result<()> {
        install(None)
    }

    pub(super) fn install(private: Option<super::PrivateSockets>) -> Result<()> {
        #[cfg(target_arch = "x86_64")]
        let arch = SeccompArch::X86_64;
        #[cfg(target_arch = "aarch64")]
        let arch = SeccompArch::Aarch64;

        let filters = if let Some(sockets) = private {
            super::private_filter(arch, sockets)
        } else {
            build_no_network_bpf(arch)
        };
        let len = u16::try_from(filters.len()).map_err(|_| SandboxError::Seccomp {
            errno: libc::EINVAL,
            message: "BPF filter exceeds u16 length".to_owned(),
        })?;
        let prog = SockFprog {
            len,
            filter: filters.as_ptr(),
        };

        apply_no_new_privs()?;

        // SAFETY: `filters` stays alive and unmodified across the `prctl` call,
        // `prog.len` equals `filters.len()`, and `PR_SET_NO_NEW_PRIVS` was just set.
        let rc = unsafe {
            libc::prctl(
                libc::PR_SET_SECCOMP,
                libc::SECCOMP_MODE_FILTER as libc::c_ulong,
                &prog as *const SockFprog as libc::c_ulong,
                0 as libc::c_ulong,
                0 as libc::c_ulong,
            )
        };
        if rc != 0 {
            let errno = std::io::Error::last_os_error()
                .raw_os_error()
                .unwrap_or(libc::EPERM);
            return Err(SandboxError::Seccomp {
                errno,
                message: format!("prctl(PR_SET_SECCOMP) failed: errno {errno}"),
            });
        }
        Ok(())
    }
}

/// Install this even for online apps. The filesystem is already fixed at
/// this point. Only regular process/thread creation is needed by ART.
#[cfg(target_os = "linux")]
pub fn apply_private_seccomp(sockets: PrivateSockets) -> Result<()> {
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    {
        linux_impl::install(Some(sockets))
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        let _ = sockets;
        Err(crate::error::SandboxError::Seccomp {
            errno: libc::ENOSYS,
            message: "Unsupported private sandbox architecture".into(),
        })
    }
}

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
fn private_filter(arch: SeccompArch, sockets: PrivateSockets) -> Vec<SockFilter> {
    let mut rules = build_filter_prefix(arch);
    // Keep host file descriptors, mounts and other processes out of reach.
    for nr in [
        libc::SYS_ptrace,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_pidfd_getfd,
        libc::SYS_process_madvise,
        libc::SYS_kcmp,
        libc::SYS_bpf,
        libc::SYS_perf_event_open,
        libc::SYS_userfaultfd,
        libc::SYS_mount,
        libc::SYS_umount2,
        libc::SYS_pivot_root,
        libc::SYS_chroot,
        libc::SYS_open_tree,
        libc::SYS_move_mount,
        libc::SYS_mount_setattr,
        libc::SYS_fsopen,
        libc::SYS_fsconfig,
        libc::SYS_fsmount,
        libc::SYS_fspick,
        libc::SYS_open_by_handle_at,
        libc::SYS_name_to_handle_at,
        libc::SYS_setns,
        libc::SYS_unshare,
        libc::SYS_keyctl,
        libc::SYS_add_key,
        libc::SYS_request_key,
        libc::SYS_fanotify_init,
    ] {
        rules.push(bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, nr as u32, 0, 1));
        rules.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ERRNO | EPERM_VAL));
    }
    // clone3 takes an opaque struct pointer. Ask libc to fall back to
    // clone so the kernel filter can distinguish threads from namespaces.
    rules.push(bpf_jump(
        BPF_JMP | BPF_JEQ | BPF_K,
        libc::SYS_clone3 as u32,
        0,
        1,
    ));
    rules.push(bpf_stmt(
        BPF_RET | BPF_K,
        SECCOMP_RET_ERRNO | libc::ENOSYS as u32,
    ));
    let ns_flags = libc::CLONE_NEWUSER
        | libc::CLONE_NEWNS
        | libc::CLONE_NEWIPC
        | libc::CLONE_NEWNET
        | libc::CLONE_NEWPID
        | libc::CLONE_NEWUTS
        | libc::CLONE_NEWCGROUP;
    const BPF_JSET: u16 = 0x40;
    rules.push(bpf_jump(
        BPF_JMP | BPF_JEQ | BPF_K,
        libc::SYS_clone as u32,
        0,
        4,
    ));
    rules.push(bpf_stmt(BPF_LD | BPF_W | BPF_ABS, 16));
    rules.push(bpf_jump(BPF_JMP | BPF_JSET | BPF_K, ns_flags as u32, 0, 1));
    rules.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ERRNO | EPERM_VAL));
    rules.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW));
    if matches!(sockets, PrivateSockets::IpOnly | PrivateSockets::PairsOnly) {
        // Isolated helpers belong to the same lifetime as the activity.
        // Keep native children in their supervisor's process group.
        for nr in [libc::SYS_setsid, libc::SYS_setpgid] {
            rules.push(bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, nr as u32, 0, 1));
            rules.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ERRNO | EPERM_VAL));
        }
    }
    if sockets == PrivateSockets::PairsOnly {
        // Leave AF_UNIX socketpair for in-process communication. Neither
        // new connections nor a listener are needed for a pre-opened display.
        for nr in [
            libc::SYS_socket,
            libc::SYS_connect,
            libc::SYS_bind,
            libc::SYS_listen,
        ] {
            rules.push(bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, nr as u32, 0, 1));
            rules.push(bpf_stmt(
                BPF_RET | BPF_K,
                SECCOMP_RET_ERRNO | ENETUNREACH_VAL,
            ));
        }
    }
    if sockets == PrivateSockets::IpOnly {
        // Allow app-initiated IPv4 and IPv6 sockets. Restrict socketpair to
        // internal Unix pairs. This also excludes abstract Unix connections,
        // which are not covered by the private filesystem or Landlock.
        let deny = bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ERRNO | ENETUNREACH_VAL);
        let allow = bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW);
        let eq = BPF_JMP | BPF_JEQ | BPF_K;
        rules.extend([
            bpf_jump(eq, libc::SYS_listen as u32, 0, 1),
            deny,
            bpf_jump(eq, libc::SYS_socket as u32, 0, 5),
            bpf_stmt(BPF_LD | BPF_W | BPF_ABS, 16),
            bpf_jump(eq, libc::AF_INET as u32, 2, 0),
            bpf_jump(eq, libc::AF_INET6 as u32, 1, 0),
            deny,
            allow,
            bpf_jump(eq, libc::SYS_socketpair as u32, 0, 3),
            bpf_stmt(BPF_LD | BPF_W | BPF_ABS, 16),
            bpf_jump(eq, AF_UNIX_VAL, 1, 0),
            deny,
        ]);
    } else if sockets != PrivateSockets::Online {
        deny_network(&mut rules, arch);
    }
    rules.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW));
    rules
}
