// SPDX-License-Identifier: GPL-3.0-only
//! pthread_gettid_np uses a Bionic handle, which is not a glibc pthread_t.
//! Only the pinned translator knows which guest records are live.
use super::{Library, Pointer};
use std::sync::OnceLock;

type CheckThread = unsafe extern "C" fn(libc::pthread_t, i32) -> i32;

fn registry() -> CheckThread {
    static CHECK: OnceLock<CheckThread> = OnceLock::new();
    *CHECK.get_or_init(|| {
        // SAFETY: Look up ShirazGuestKillThread(pthread_t, int) in the
        // already loaded translator. Signal zero tests for a live handle.
        unsafe {
            let bridge = Library::open(c"libberberis_arm64.so", libc::RTLD_NOLOAD);
            std::mem::transmute::<Pointer, CheckThread>(
                bridge.symbol(c"_ZN8berberis21ShirazGuestKillThreadEmi"),
            )
        }
    })
}

// GuestBionicThreadStorage in native/digitalis_guest_tls.cpp publishes this
// Bionic LP64 prefix during initialization and refreshes it after fork.
#[repr(C)]
#[derive(Clone, Copy)]
struct Identity {
    tid: libc::pid_t,
    pid: libc::pid_t,
}

/// # Safety
/// Caller supplies a live guest pthread_t, as required by the Bionic ABI.
unsafe fn thread_id(handle: libc::pthread_t, check: CheckThread) -> libc::pid_t {
    if handle == 0 {
        return -1;
    }
    if handle == unsafe { libc::pthread_self() } {
        return unsafe { libc::gettid() };
    }
    if unsafe { check(handle, 0) } != 0 {
        return -1;
    }
    // SAFETY: For a valid ARM64 pthread_t the translator owns this record
    // for the thread's lifetime. Do not retain it across calls.
    let identity = unsafe {
        (handle as *const u8)
            .add(16)
            .cast::<Identity>()
            .read_unaligned()
    };
    if identity.pid == unsafe { libc::getpid() } && identity.tid > 0 {
        identity.tid
    } else {
        -1
    }
}

pub(super) unsafe extern "C" fn gettid(_: Pointer, state: *mut u64) {
    // SAFETY: guest x0 is the pthread_t and w0 carries the resulting pid_t.
    let tid = unsafe { thread_id(state.read(), registry()) };
    unsafe { state.write(tid as u64) };
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unknown_records_before_access() {
        unsafe extern "C" fn missing(_: libc::pthread_t, _: i32) -> i32 {
            libc::ESRCH
        }
        unsafe {
            assert_eq!(thread_id(0, missing), -1);
            assert_eq!(thread_id(1, missing), -1);
            assert_eq!(thread_id(libc::pthread_self(), missing), libc::gettid());
        }
    }
}
