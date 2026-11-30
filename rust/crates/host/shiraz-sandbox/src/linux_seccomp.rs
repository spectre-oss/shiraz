// SPDX-License-Identifier: GPL-3.0-only
//! Linux seccomp-BPF `--no-network` filter blocking non-`AF_UNIX` sockets and `io_uring_*`.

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
    let (audit_arch, nr_socket, nr_socketpair, reject_x32) = match arch {
        SeccompArch::X86_64 => (AUDIT_ARCH_X86_64, 41u32, 53u32, true),
        SeccompArch::Aarch64 => (AUDIT_ARCH_AARCH64, 198u32, 199u32, false),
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

    insns.push(bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, nr_socket, 1, 0));
    insns.push(bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, nr_socketpair, 0, 3));
    // seccomp_data.args[0] (domain, little-endian low 32-bit word) at offset 16
    insns.push(bpf_stmt(BPF_LD | BPF_W | BPF_ABS, 16));
    insns.push(bpf_jump(BPF_JMP | BPF_JEQ | BPF_K, AF_UNIX_VAL, 1, 0));
    insns.push(bpf_stmt(
        BPF_RET | BPF_K,
        SECCOMP_RET_ERRNO | ENETUNREACH_VAL,
    ));
    insns.push(bpf_stmt(BPF_RET | BPF_K, SECCOMP_RET_ALLOW));
    insns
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
        #[cfg(target_arch = "x86_64")]
        let arch = SeccompArch::X86_64;
        #[cfg(target_arch = "aarch64")]
        let arch = SeccompArch::Aarch64;

        let filters = build_no_network_bpf(arch);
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
