// SPDX-License-Identifier: GPL-3.0-only
//! Rust rewrite of `native/android_process_compat.c` (`libshiraz-android-process.so`).
//!
//! Exports Android build properties (`__system_property_get`), `bionic_getprogname`,
//! and Linux opt-in virtual SELinux metadata interposition (`stat64`, `lstat64`,
//! `access`, `open64`).
//!
//! Deliberately does NOT export `bionic_malloc` / `bionic_calloc` / `bionic_realloc` /
//! `bionic_free`: exporting `bionic_free` in an `LD_PRELOAD` library causes
//! `bionic_translation`'s linker to bind `free@plt` inside libraries that ship their
//! own allocator (such as Firefox/Gecko's `libmozglue.so` jemalloc) to host glibc
//! `free()`, crashing immediately with `free(): invalid size`.

#![allow(clippy::missing_safety_doc)]

use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr;

const PROFILE_PROPERTIES: &[(&[u8], &[u8])] = &[
    (b"ro.product.model\0", b"SHIRAZ_ANDROID_MODEL\0"),
    (b"ro.product.manufacturer\0", b"SHIRAZ_ANDROID_MANUFACTURER\0"),
    (b"ro.product.brand\0", b"SHIRAZ_ANDROID_BRAND\0"),
    (b"ro.product.device\0", b"SHIRAZ_ANDROID_DEVICE\0"),
    (b"ro.product.name\0", b"SHIRAZ_ANDROID_PRODUCT\0"),
    (b"ro.product.board\0", b"SHIRAZ_ANDROID_BOARD\0"),
    (b"ro.hardware\0", b"SHIRAZ_ANDROID_HARDWARE\0"),
    (b"ro.bootloader\0", b"SHIRAZ_ANDROID_BOOTLOADER\0"),
    (b"ro.serialno\0", b"SHIRAZ_ANDROID_SERIAL\0"),
    (b"ro.build.host\0", b"SHIRAZ_ANDROID_HOST\0"),
    (b"ro.build.user\0", b"SHIRAZ_ANDROID_USER\0"),
    (b"ro.build.id\0", b"SHIRAZ_ANDROID_ID\0"),
    (b"ro.build.type\0", b"SHIRAZ_ANDROID_TYPE\0"),
    (b"ro.build.tags\0", b"SHIRAZ_ANDROID_TAGS\0"),
    (b"ro.build.fingerprint\0", b"SHIRAZ_ANDROID_FINGERPRINT\0"),
    (b"ro.build.version.incremental\0", b"SHIRAZ_ANDROID_INCREMENTAL\0"),
    (b"ro.build.version.security_patch\0", b"SHIRAZ_ANDROID_SECURITY_PATCH\0"),
];

unsafe fn getenv_c(name: &[u8]) -> *const c_char {
    unsafe { libc::getenv(name.as_ptr().cast()) }
}

unsafe fn dlsym_next(sym: &[u8]) -> *mut c_void {
    unsafe { libc::dlsym(libc::RTLD_NEXT, sym.as_ptr().cast()) }
}

/// Android `__system_property_get` bridge for guest/host code.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __system_property_get(name: *const c_char, value: *mut c_char) -> c_int {
    if !name.is_null() && !value.is_null() {
        let cname = unsafe { CStr::from_ptr(name) }.to_bytes_with_nul();
        let configured: *const c_char = if cname == b"ro.build.display.id\0" {
            unsafe { getenv_c(b"SHIRAZ_ANDROID_DISPLAY_ID\0") }
        } else if cname == b"ro.build.version.release\0" {
            unsafe { getenv_c(b"SHIRAZ_ANDROID_RELEASE\0") }
        } else if cname == b"ro.build.version.sdk\0" {
            b"27\0".as_ptr().cast()
        } else {
            let mut found = ptr::null();
            for &(prop, env_key) in PROFILE_PROPERTIES {
                if cname == prop {
                    found = unsafe { getenv_c(env_key) };
                    break;
                }
            }
            found
        };

        if !configured.is_null() {
            let len = unsafe { libc::strlen(configured) };
            if len > 0 && len < 92 {
                unsafe {
                    ptr::copy_nonoverlapping(configured, value, len + 1);
                }
                return len as c_int;
            }
        }
    }

    let next = unsafe { dlsym_next(b"__system_property_get\0") };
    if !next.is_null() {
        let f: unsafe extern "C" fn(*const c_char, *mut c_char) -> c_int =
            unsafe { std::mem::transmute(next) };
        return unsafe { f(name, value) };
    }
    if !value.is_null() {
        unsafe { *value = 0 };
    }
    0
}

#[cfg(target_os = "linux")]
unsafe extern "C" {
    static program_invocation_short_name: *const c_char;
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn bionic_getprogname() -> *const c_char {
    let pkg = unsafe { getenv_c(b"SHIRAZ_PACKAGE\0") };
    if !pkg.is_null() && unsafe { *pkg } != 0 {
        return pkg;
    }
    #[cfg(target_os = "linux")]
    {
        let short = unsafe { program_invocation_short_name };
        if !short.is_null() && unsafe { *short } != 0 {
            return short;
        }
    }
    b"shiraz\0".as_ptr().cast()
}

#[cfg(target_os = "linux")]
mod linux_interpose {
    use super::*;

    unsafe fn virtual_android_path(path: *const c_char) -> *const c_char {
        if path.is_null() {
            return path;
        }
        let cpath = unsafe { CStr::from_ptr(path) }.to_bytes_with_nul();
        let var: Option<&[u8]> = if cpath == b"/sys/fs/selinux/enforce\0" {
            Some(b"SHIRAZ_GUEST_SELINUX_ENFORCE_FILE\0")
        } else if cpath == b"/proc/self/attr/current\0" {
            Some(b"SHIRAZ_GUEST_SELINUX_CONTEXT_FILE\0")
        } else {
            None
        };
        if let Some(env_key) = var {
            let file = unsafe { getenv_c(env_key) };
            if !file.is_null() && unsafe { *file } == b'/' as c_char {
                return file;
            }
        }
        path
    }

    unsafe fn virtual_file_time(path: *const c_char) -> Option<libc::timespec> {
        let epoch = unsafe { getenv_c(b"SHIRAZ_GUEST_METADATA_EPOCH\0") };
        if path.is_null() || epoch.is_null() || unsafe { *epoch } == 0 {
            return None;
        }
        let cpath = unsafe { CStr::from_ptr(path) }.to_bytes();
        let enforce = unsafe { getenv_c(b"SHIRAZ_GUEST_SELINUX_ENFORCE_FILE\0") };
        let context = unsafe { getenv_c(b"SHIRAZ_GUEST_SELINUX_CONTEXT_FILE\0") };
        let matches = |cand: *const c_char| -> bool {
            !cand.is_null()
                && unsafe { *cand } == b'/' as c_char
                && unsafe { CStr::from_ptr(cand) }.to_bytes() == cpath
        };
        if !matches(enforce) && !matches(context) {
            return None;
        }
        let secs = unsafe { CStr::from_ptr(epoch) }
            .to_str()
            .ok()?
            .parse::<i64>()
            .ok()?;
        if secs <= 0 {
            return None;
        }
        Some(libc::timespec {
            tv_sec: secs as libc::time_t,
            tv_nsec: 0,
        })
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn stat64(path: *const c_char, info: *mut libc::stat64) -> c_int {
        let next = unsafe { dlsym_next(b"stat64\0") };
        if next.is_null() {
            unsafe { *libc::__errno_location() = libc::ENOSYS };
            return -1;
        }
        let f: unsafe extern "C" fn(*const c_char, *mut libc::stat64) -> c_int =
            unsafe { std::mem::transmute(next) };
        let mapped = unsafe { virtual_android_path(path) };
        let res = unsafe { f(mapped, info) };
        if res == 0
            && !info.is_null()
            && let Some(ts) = unsafe { virtual_file_time(mapped) }
        {
            unsafe {
                (*info).st_atime = ts.tv_sec;
                (*info).st_atime_nsec = ts.tv_nsec;
                (*info).st_mtime = ts.tv_sec;
                (*info).st_mtime_nsec = ts.tv_nsec;
                (*info).st_ctime = ts.tv_sec;
                (*info).st_ctime_nsec = ts.tv_nsec;
            }
        }
        res
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn lstat64(path: *const c_char, info: *mut libc::stat64) -> c_int {
        let next = unsafe { dlsym_next(b"lstat64\0") };
        if next.is_null() {
            unsafe { *libc::__errno_location() = libc::ENOSYS };
            return -1;
        }
        let f: unsafe extern "C" fn(*const c_char, *mut libc::stat64) -> c_int =
            unsafe { std::mem::transmute(next) };
        let mapped = unsafe { virtual_android_path(path) };
        let res = unsafe { f(mapped, info) };
        if res == 0
            && !info.is_null()
            && let Some(ts) = unsafe { virtual_file_time(mapped) }
        {
            unsafe {
                (*info).st_atime = ts.tv_sec;
                (*info).st_atime_nsec = ts.tv_nsec;
                (*info).st_mtime = ts.tv_sec;
                (*info).st_mtime_nsec = ts.tv_nsec;
                (*info).st_ctime = ts.tv_sec;
                (*info).st_ctime_nsec = ts.tv_nsec;
            }
        }
        res
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn access(path: *const c_char, mode: c_int) -> c_int {
        let mapped = unsafe { virtual_android_path(path) };
        if mapped != path && (mode & libc::W_OK) != 0 {
            unsafe { *libc::__errno_location() = libc::EROFS };
            return -1;
        }
        let next = unsafe { dlsym_next(b"access\0") };
        if next.is_null() {
            unsafe { *libc::__errno_location() = libc::ENOSYS };
            return -1;
        }
        let f: unsafe extern "C" fn(*const c_char, c_int) -> c_int =
            unsafe { std::mem::transmute(next) };
        unsafe { f(mapped, mode) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn open64(path: *const c_char, flags: c_int, mode: libc::mode_t) -> c_int {
        let mapped = unsafe { virtual_android_path(path) };
        let write_or_create = (flags & libc::O_ACCMODE) != libc::O_RDONLY
            || (flags & (libc::O_CREAT | libc::O_TRUNC | libc::O_APPEND)) != 0;
        if mapped != path && write_or_create {
            unsafe { *libc::__errno_location() = libc::EROFS };
            return -1;
        }
        let next = unsafe { dlsym_next(b"open64\0") };
        if next.is_null() {
            unsafe { *libc::__errno_location() = libc::ENOSYS };
            return -1;
        }
        let f: unsafe extern "C" fn(*const c_char, c_int, libc::mode_t) -> c_int =
            unsafe { std::mem::transmute(next) };
        unsafe { f(mapped, flags, mode) }
    }
}
