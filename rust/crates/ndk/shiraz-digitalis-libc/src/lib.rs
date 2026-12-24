// SPDX-License-Identifier: GPL-3.0-only
//! Extend the pinned Digitalis libc proxy through its public registration
//! hook. Leave existing pthread, file, signal and allocator adapters in place.
#![cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]

mod cleanup;
mod network;
mod properties;
mod thread;

use shiraz_digitalis::{Entry, Library, Marshal, Pointer, guest_call, overrides};
use std::ffi::{CStr, CString};
use std::os::unix::ffi::OsStrExt;

// The guest's __cxa_thread_atexit_impl already pins its own DSO. Register a
// host thunk with glibc so it runs before pthread-key destructors tear down
// the Digitalis thread. Only the translator can invoke the guest address.
unsafe extern "C" {
    fn __cxa_thread_atexit_impl(
        destructor: unsafe extern "C" fn(Pointer),
        value: Pointer,
        host_dso: Pointer,
    ) -> i32;
}

struct Destructor {
    function: u64,
    argument: u64,
}

unsafe extern "C" fn destroy(opaque: Pointer) {
    // SAFETY: Exactly one Box is handed to glibc per successful registration.
    let dtor = unsafe { Box::from_raw(opaque.cast::<Destructor>()) };
    unsafe {
        guest_call(dtor.function, &[dtor.argument], false);
    }
}

unsafe extern "C" fn register_destructor(_: Pointer, state: *mut u64) {
    // SAFETY: x0 is the Bionic wrapper and x1 is its opaque argument.
    let [function, argument] = unsafe { state.cast::<[u64; 2]>().read() };
    let raw = Box::into_raw(Box::new(Destructor { function, argument }));
    // glibc uses the last argument to find the DSO containing our callback.
    let result = unsafe { __cxa_thread_atexit_impl(destroy, raw.cast(), destroy as Pointer) };
    if result != 0 {
        unsafe { drop(Box::from_raw(raw)) };
    }
    unsafe { state.write(result as u64) };
}

unsafe extern "C" fn mallinfo(_: Pointer, state: *mut u64) {
    // Bionic LP64 mallinfo and glibc mallinfo2 have the same ten size_t
    // fields. AAPCS64 passes an indirect result of this size in x8.
    const {
        assert!(std::mem::size_of::<libc::mallinfo2>() == 80);
    }
    let output = unsafe { state.add(8).read() } as *mut libc::mallinfo2;
    if !output.is_null() {
        unsafe {
            output.write_unaligned(libc::mallinfo2());
        }
    }
}

fn entry(name: &'static CStr, marshal: Marshal) -> Entry {
    Entry {
        name: name.as_ptr(),
        marshal,
        target: std::ptr::null_mut(),
    }
}

/// Install the base proxy followed by the Rust extensions.
///
/// # Safety
/// Called only by the pinned translator during serialized proxy setup, with
/// a live ProxyLibraryBuilder and the ARM64 ThreadState ABI.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn InitProxyLibrary(builder: Pointer) {
    let path = std::env::var_os("SHIRAZ_DIGITALIS_BASE_LIBC")
        .filter(|s| std::path::Path::new(s).is_absolute())
        .expect("Digitalis base libc proxy path");
    let path = CString::new(path.as_bytes()).expect("environment paths never contain NUL");
    // SAFETY: Shiraz resolves and grants the original host adapter before
    // exec. Guest Bionic libraries are absent from this host loader path.
    let proxy = unsafe { Library::open(&path, libc::RTLD_LOCAL) };
    type Init = unsafe extern "C" fn(Pointer);
    let init = unsafe { std::mem::transmute::<Pointer, Init>(proxy.symbol(c"InitProxyLibrary")) };
    if std::ptr::fn_addr_eq(init, InitProxyLibrary as Init) {
        eprintln!("Recursive Digitalis libc configuration");
        std::process::abort();
    }
    let mut entries = vec![
        entry(
            c"native_bridge___cxa_thread_atexit_impl",
            register_destructor,
        ),
        entry(c"native_bridge_mallinfo", mallinfo),
        entry(c"pthread_gettid_np", thread::gettid),
    ];
    properties::register(&mut entries);
    cleanup::register(&mut entries);
    network::register(&mut entries);
    // SAFETY: The original proxy's InitProxyLibrary builds its table under
    // the host soname. Interception starts only after this function returns.
    unsafe {
        init(builder);
        overrides(c"libc.so.6", entries);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn allocation_stats_use_the_indirect_result_register() {
        let mut state = [0x1234_u64; 9];
        let mut stats = [usize::MAX; 10];
        state[8] = stats.as_mut_ptr() as u64;
        unsafe { mallinfo(std::ptr::null_mut(), state.as_mut_ptr()) };
        assert_eq!(state[0], 0x1234);
        assert!(stats.iter().all(|v| *v != usize::MAX));
    }
}
