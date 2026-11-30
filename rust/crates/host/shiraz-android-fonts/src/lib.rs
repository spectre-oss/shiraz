// SPDX-License-Identifier: GPL-3.0-only
//! Rust rewrite of `native/android_font_files.c` (`libshiraz-android-fonts.so`).
//!
//! Maps Android's `/system/etc/fonts.xml`, `/system/fonts`, and `/system/fonts/<name>`
//! read-only to `$SHIRAZ_ANDROID_FONT_DIR` across `fopen`/`fopen64`, `open`/`open64`,
//! `opendir`, `stat`/`stat64`, `lstat`/`lstat64`, and `access` so native Android
//! engines (including Firefox/Gecko's `gfxFT2FontList`) discover bundled fonts on
//! Linux desktop and phone without touching host `/system`.

#![allow(clippy::missing_safety_doc)]
#![allow(invalid_runtime_symbol_definitions)]

use std::ffi::{CStr, CString, c_char, c_int, c_void};

unsafe fn dlsym_next(sym: &[u8]) -> *mut c_void {
    unsafe { libc::dlsym(libc::RTLD_NEXT, sym.as_ptr().cast()) }
}

unsafe fn set_errno(val: c_int) {
    #[cfg(target_os = "linux")]
    unsafe {
        *libc::__errno_location() = val;
    }
    #[cfg(target_os = "macos")]
    unsafe {
        *libc::__error() = val;
    }
}

enum FontMap {
    NotFont,
    Mapped(CString),
    Rejected(c_int),
}

unsafe fn map_font_path(path: *const c_char) -> FontMap {
    if path.is_null() {
        return FontMap::NotFont;
    }
    let Ok(p) = unsafe { CStr::from_ptr(path) }.to_str() else {
        return FontMap::NotFont;
    };

    let rel: &str = if p == "/system/etc/fonts.xml" || p == "/system/etc/system_fonts.xml" {
        "android-fonts.xml"
    } else if p == "/system/fonts" || p == "/system/fonts/" {
        ""
    } else if let Some(rest) = p.strip_prefix("/system/fonts/") {
        if rest.is_empty() {
            ""
        } else if rest.contains('/') || rest == "." || rest == ".." {
            return FontMap::Rejected(libc::ENOENT);
        } else {
            rest
        }
    } else {
        return FontMap::NotFont;
    };

    let dir_ptr = unsafe { libc::getenv(b"SHIRAZ_ANDROID_FONT_DIR\0".as_ptr().cast()) };
    if dir_ptr.is_null() {
        return FontMap::NotFont;
    }
    let Ok(dir) = unsafe { CStr::from_ptr(dir_ptr) }.to_str() else {
        return FontMap::NotFont;
    };
    if !dir.starts_with('/') {
        return FontMap::Rejected(libc::EINVAL);
    }

    let full = if rel.is_empty() {
        dir.to_string()
    } else {
        format!("{}/{rel}", dir.trim_end_matches('/'))
    };
    match CString::new(full) {
        Ok(cs) => FontMap::Mapped(cs),
        Err(_) => FontMap::Rejected(libc::EINVAL),
    }
}

fn is_readonly_fopen_mode(mode: *const c_char) -> bool {
    if mode.is_null() {
        return false;
    }
    let Ok(m) = unsafe { CStr::from_ptr(mode) }.to_str() else {
        return false;
    };
    matches!(m, "r" | "rb" | "re" | "rbe" | "rc" | "rbc")
}

fn is_write_open_flags(flags: c_int) -> bool {
    (flags & libc::O_ACCMODE) != libc::O_RDONLY
        || (flags & (libc::O_CREAT | libc::O_TRUNC | libc::O_APPEND)) != 0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fopen(path: *const c_char, mode: *const c_char) -> *mut libc::FILE {
    let next = unsafe { dlsym_next(b"fopen\0") };
    if next.is_null() {
        unsafe { set_errno(libc::ENOSYS) };
        return std::ptr::null_mut();
    }
    let f: unsafe extern "C" fn(*const c_char, *const c_char) -> *mut libc::FILE =
        unsafe { std::mem::transmute(next) };
    match unsafe { map_font_path(path) } {
        FontMap::NotFont => unsafe { f(path, mode) },
        FontMap::Rejected(e) => {
            unsafe { set_errno(e) };
            std::ptr::null_mut()
        }
        FontMap::Mapped(mapped) => {
            if !is_readonly_fopen_mode(mode) {
                unsafe { set_errno(libc::EROFS) };
                return std::ptr::null_mut();
            }
            unsafe { f(mapped.as_ptr(), mode) }
        }
    }
}

#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fopen64(path: *const c_char, mode: *const c_char) -> *mut libc::FILE {
    let next = unsafe { dlsym_next(b"fopen64\0") };
    if next.is_null() {
        unsafe { set_errno(libc::ENOSYS) };
        return std::ptr::null_mut();
    }
    let f: unsafe extern "C" fn(*const c_char, *const c_char) -> *mut libc::FILE =
        unsafe { std::mem::transmute(next) };
    match unsafe { map_font_path(path) } {
        FontMap::NotFont => unsafe { f(path, mode) },
        FontMap::Rejected(e) => {
            unsafe { set_errno(e) };
            std::ptr::null_mut()
        }
        FontMap::Mapped(mapped) => {
            if !is_readonly_fopen_mode(mode) {
                unsafe { set_errno(libc::EROFS) };
                return std::ptr::null_mut();
            }
            unsafe { f(mapped.as_ptr(), mode) }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn opendir(path: *const c_char) -> *mut libc::DIR {
    let next = unsafe { dlsym_next(b"opendir\0") };
    if next.is_null() {
        unsafe { set_errno(libc::ENOSYS) };
        return std::ptr::null_mut();
    }
    let f: unsafe extern "C" fn(*const c_char) -> *mut libc::DIR =
        unsafe { std::mem::transmute(next) };
    match unsafe { map_font_path(path) } {
        FontMap::NotFont => unsafe { f(path) },
        FontMap::Rejected(e) => {
            unsafe { set_errno(e) };
            std::ptr::null_mut()
        }
        FontMap::Mapped(mapped) => unsafe { f(mapped.as_ptr()) },
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn open(path: *const c_char, flags: c_int, mode: libc::mode_t) -> c_int {
    let next = unsafe { dlsym_next(b"open\0") };
    if next.is_null() {
        unsafe { set_errno(libc::ENOSYS) };
        return -1;
    }
    let f: unsafe extern "C" fn(*const c_char, c_int, libc::mode_t) -> c_int =
        unsafe { std::mem::transmute(next) };
    match unsafe { map_font_path(path) } {
        FontMap::NotFont => unsafe { f(path, flags, mode) },
        FontMap::Rejected(e) => {
            unsafe { set_errno(e) };
            -1
        }
        FontMap::Mapped(mapped) => {
            if is_write_open_flags(flags) {
                unsafe { set_errno(libc::EROFS) };
                return -1;
            }
            unsafe { f(mapped.as_ptr(), flags, mode) }
        }
    }
}

#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn open64(path: *const c_char, flags: c_int, mode: libc::mode_t) -> c_int {
    let next = unsafe { dlsym_next(b"open64\0") };
    if next.is_null() {
        unsafe { set_errno(libc::ENOSYS) };
        return -1;
    }
    let f: unsafe extern "C" fn(*const c_char, c_int, libc::mode_t) -> c_int =
        unsafe { std::mem::transmute(next) };
    match unsafe { map_font_path(path) } {
        FontMap::NotFont => unsafe { f(path, flags, mode) },
        FontMap::Rejected(e) => {
            unsafe { set_errno(e) };
            -1
        }
        FontMap::Mapped(mapped) => {
            if is_write_open_flags(flags) {
                unsafe { set_errno(libc::EROFS) };
                return -1;
            }
            unsafe { f(mapped.as_ptr(), flags, mode) }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn access(path: *const c_char, mode: c_int) -> c_int {
    let next = unsafe { dlsym_next(b"access\0") };
    if next.is_null() {
        unsafe { set_errno(libc::ENOSYS) };
        return -1;
    }
    let f: unsafe extern "C" fn(*const c_char, c_int) -> c_int =
        unsafe { std::mem::transmute(next) };
    match unsafe { map_font_path(path) } {
        FontMap::NotFont => unsafe { f(path, mode) },
        FontMap::Rejected(e) => {
            unsafe { set_errno(e) };
            -1
        }
        FontMap::Mapped(mapped) => {
            if (mode & libc::W_OK) != 0 {
                unsafe { set_errno(libc::EROFS) };
                return -1;
            }
            unsafe { f(mapped.as_ptr(), mode) }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn stat(path: *const c_char, info: *mut libc::stat) -> c_int {
    let next = unsafe { dlsym_next(b"stat\0") };
    if next.is_null() {
        unsafe { set_errno(libc::ENOSYS) };
        return -1;
    }
    let f: unsafe extern "C" fn(*const c_char, *mut libc::stat) -> c_int =
        unsafe { std::mem::transmute(next) };
    match unsafe { map_font_path(path) } {
        FontMap::NotFont => unsafe { f(path, info) },
        FontMap::Rejected(e) => {
            unsafe { set_errno(e) };
            -1
        }
        FontMap::Mapped(mapped) => unsafe { f(mapped.as_ptr(), info) },
    }
}

#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stat64(path: *const c_char, info: *mut libc::stat64) -> c_int {
    let next = unsafe { dlsym_next(b"stat64\0") };
    if next.is_null() {
        unsafe { set_errno(libc::ENOSYS) };
        return -1;
    }
    let f: unsafe extern "C" fn(*const c_char, *mut libc::stat64) -> c_int =
        unsafe { std::mem::transmute(next) };
    match unsafe { map_font_path(path) } {
        FontMap::NotFont => unsafe { f(path, info) },
        FontMap::Rejected(e) => {
            unsafe { set_errno(e) };
            -1
        }
        FontMap::Mapped(mapped) => unsafe { f(mapped.as_ptr(), info) },
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lstat(path: *const c_char, info: *mut libc::stat) -> c_int {
    let next = unsafe { dlsym_next(b"lstat\0") };
    if next.is_null() {
        unsafe { set_errno(libc::ENOSYS) };
        return -1;
    }
    let f: unsafe extern "C" fn(*const c_char, *mut libc::stat) -> c_int =
        unsafe { std::mem::transmute(next) };
    match unsafe { map_font_path(path) } {
        FontMap::NotFont => unsafe { f(path, info) },
        FontMap::Rejected(e) => {
            unsafe { set_errno(e) };
            -1
        }
        FontMap::Mapped(mapped) => unsafe { f(mapped.as_ptr(), info) },
    }
}

#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn lstat64(path: *const c_char, info: *mut libc::stat64) -> c_int {
    let next = unsafe { dlsym_next(b"lstat64\0") };
    if next.is_null() {
        unsafe { set_errno(libc::ENOSYS) };
        return -1;
    }
    let f: unsafe extern "C" fn(*const c_char, *mut libc::stat64) -> c_int =
        unsafe { std::mem::transmute(next) };
    match unsafe { map_font_path(path) } {
        FontMap::NotFont => unsafe { f(path, info) },
        FontMap::Rejected(e) => {
            unsafe { set_errno(e) };
            -1
        }
        FontMap::Mapped(mapped) => unsafe { f(mapped.as_ptr(), info) },
    }
}
