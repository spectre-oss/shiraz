// SPDX-License-Identifier: GPL-3.0-only
//! Rust rewrite of `native/android_process_compat.c` (`libshiraz-android-process.so`).
//!
//! Exports Android build properties (`__system_property_get`), `bionic_getprogname`,
//! and Linux opt-in virtual SELinux metadata interposition (`stat64`, `lstat64`,
//! `access`, `open64`).
//!
//! Variadic `open64` C entry point lives in `src/variadic_open.c`
//! (`shiraz_c_open64`) so optional `mode_t` arguments are extracted via `va_arg`
//! only when `O_CREAT` or `O_TMPFILE` is set, then forwarded to
//! `shiraz_rust_open64`. A zero-overhead naked tail-call trampoline exports the
//! `open64` symbol through rustc's `cdylib` version script on both `lld` and GNU `ld`.
//!
//! Deliberately does NOT export `bionic_malloc` / `bionic_calloc` / `bionic_realloc` /
//! `bionic_free`: exporting `bionic_free` in an `LD_PRELOAD` library causes
//! `bionic_translation`'s linker to bind `free@plt` inside libraries that ship their
//! own allocator (such as Firefox/Gecko's `libmozglue.so` jemalloc) to host glibc
//! `free()`, crashing immediately with `free(): invalid size`.

#![allow(clippy::missing_safety_doc)]

use shiraz_types::android::{ART_FRAMEWORK_API, SdkLevel};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr;
use std::sync::OnceLock;

const PROFILE_PROPERTIES: &[(&[u8], &[u8])] = &[
    (b"ro.product.model\0", b"SHIRAZ_ANDROID_MODEL\0"),
    (
        b"ro.product.manufacturer\0",
        b"SHIRAZ_ANDROID_MANUFACTURER\0",
    ),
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
    (
        b"ro.build.version.incremental\0",
        b"SHIRAZ_ANDROID_INCREMENTAL\0",
    ),
    (
        b"ro.build.version.security_patch\0",
        b"SHIRAZ_ANDROID_SECURITY_PATCH\0",
    ),
];

static NEXT_SYSTEM_PROPERTY_GET: OnceLock<usize> = OnceLock::new();

unsafe fn getenv_c(name: &[u8]) -> *const c_char {
    unsafe { libc::getenv(name.as_ptr().cast()) }
}

unsafe fn cached_dlsym(cell: &OnceLock<usize>, sym: &[u8]) -> *mut c_void {
    let addr =
        *cell.get_or_init(|| unsafe { libc::dlsym(libc::RTLD_NEXT, sym.as_ptr().cast()) } as usize);
    addr as *mut c_void
}

fn lookup_profile_property_env(prop_with_nul: &[u8]) -> Option<&'static [u8]> {
    for &(prop, env_key) in PROFILE_PROPERTIES {
        if prop_with_nul == prop {
            return Some(env_key);
        }
    }
    None
}

/// Native services use the Rust profile. The ART launcher explicitly selects
/// the level of its managed framework for libraries loaded into that process.
#[unsafe(no_mangle)]
pub extern "C" fn android_get_device_api_level() -> c_int {
    let managed = unsafe { getenv_c(b"SHIRAZ_MANAGED_ART\0") };
    if !managed.is_null() && unsafe { CStr::from_ptr(managed) } == c"1" {
        ART_FRAMEWORK_API.into()
    } else {
        let selected = unsafe { getenv_c(b"SHIRAZ_USE_SDK\0") };
        if selected.is_null() {
            return SdkLevel::default().level().into();
        }
        unsafe { CStr::from_ptr(selected) }
            .to_str()
            .ok()
            .and_then(|value| value.parse::<SdkLevel>().ok())
            .unwrap_or_default()
            .level()
            .into()
    }
}

/// Android `__system_property_get` bridge for guest/host code.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn __system_property_get(name: *const c_char, value: *mut c_char) -> c_int {
    if !name.is_null() && !value.is_null() {
        let cname = unsafe { CStr::from_ptr(name) }.to_bytes_with_nul();
        let configured: *const c_char = if cname == b"ro.build.display.id\0" {
            unsafe { getenv_c(b"SHIRAZ_ANDROID_DISPLAY_ID\0") }
        } else if cname == b"ro.build.version.release\0" {
            let release = unsafe { getenv_c(b"SHIRAZ_ANDROID_RELEASE\0") };
            if release.is_null() {
                match android_get_device_api_level() {
                    27 => c"8.1.0",
                    28 => c"9",
                    29 => c"10",
                    30 => c"11",
                    33 => c"13",
                    _ => c"12",
                }
                .as_ptr()
            } else {
                release
            }
        } else if cname == b"ro.build.version.sdk\0" {
            // Avoid allocations inside the preloaded property bridge.
            let sdk = android_get_device_api_level() as u8;
            let digits = [b'0' + sdk / 10, b'0' + sdk % 10, 0];
            unsafe { ptr::copy_nonoverlapping(digits.as_ptr().cast(), value, digits.len()) };
            return 2;
        } else if cname == b"ro.build.version.codename\0" {
            c"REL".as_ptr()
        } else if cname == b"ro.build.version.preview_sdk\0" {
            c"0".as_ptr()
        } else if let Some(env_key) = lookup_profile_property_env(cname) {
            unsafe { getenv_c(env_key) }
        } else {
            ptr::null()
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

    let next = unsafe { cached_dlsym(&NEXT_SYSTEM_PROPERTY_GET, b"__system_property_get\0") };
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
    #[cfg(target_os = "macos")]
    {
        let prog = unsafe { libc::getprogname() };
        if !prog.is_null() && unsafe { *prog } != 0 {
            return prog;
        }
    }
    #[cfg(target_os = "linux")]
    {
        let short = unsafe { program_invocation_short_name };
        if !short.is_null() && unsafe { *short } != 0 {
            return short;
        }
    }
    c"shiraz".as_ptr()
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn virtual_env_var_for_path(cpath_with_nul: &[u8]) -> Option<&'static [u8]> {
    if cpath_with_nul == b"/sys/fs/selinux/enforce\0" {
        Some(b"SHIRAZ_GUEST_SELINUX_ENFORCE_FILE\0")
    } else if cpath_with_nul == b"/proc/self/attr/current\0" {
        Some(b"SHIRAZ_GUEST_SELINUX_CONTEXT_FILE\0")
    } else {
        None
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn matches_virtual_backing_path(
    path: &[u8],
    enforce: Option<&[u8]>,
    context: Option<&[u8]>,
) -> bool {
    let matches = |cand: Option<&[u8]>| -> bool {
        matches!(cand, Some(c) if c.starts_with(b"/") && c == path)
    };
    matches(enforce) || matches(context)
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_virtual_epoch(epoch: &str) -> Option<libc::time_t> {
    if epoch.is_empty() || !epoch.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let secs = epoch.parse::<i64>().ok()?;
    if secs <= 0 {
        return None;
    }
    let t = secs as libc::time_t;
    if (t as i64) != secs {
        return None;
    }
    Some(t)
}

#[cfg(target_os = "linux")]
mod linux_interpose {
    use super::*;

    static NEXT_STAT64: OnceLock<usize> = OnceLock::new();
    static NEXT_LSTAT64: OnceLock<usize> = OnceLock::new();
    static NEXT_ACCESS: OnceLock<usize> = OnceLock::new();
    static NEXT_OPEN64: OnceLock<usize> = OnceLock::new();

    unsafe fn virtual_android_path(path: *const c_char) -> *const c_char {
        if path.is_null() {
            return path;
        }
        let cpath = unsafe { CStr::from_ptr(path) }.to_bytes_with_nul();
        if let Some(env_key) = virtual_env_var_for_path(cpath) {
            let file = unsafe { getenv_c(env_key) };
            if !file.is_null() && unsafe { *file } == b'/' as c_char {
                return file;
            }
        }
        path
    }

    unsafe fn opt_cstr_bytes<'a>(ptr: *const c_char) -> Option<&'a [u8]> {
        if ptr.is_null() {
            None
        } else {
            Some(unsafe { CStr::from_ptr(ptr) }.to_bytes())
        }
    }

    unsafe fn virtual_file_time(path: *const c_char) -> Option<libc::timespec> {
        let epoch = unsafe { getenv_c(b"SHIRAZ_GUEST_METADATA_EPOCH\0") };
        if path.is_null() || epoch.is_null() || unsafe { *epoch } == 0 {
            return None;
        }
        let cpath = unsafe { CStr::from_ptr(path) }.to_bytes();
        let enforce = unsafe { opt_cstr_bytes(getenv_c(b"SHIRAZ_GUEST_SELINUX_ENFORCE_FILE\0")) };
        let context = unsafe { opt_cstr_bytes(getenv_c(b"SHIRAZ_GUEST_SELINUX_CONTEXT_FILE\0")) };
        if !matches_virtual_backing_path(cpath, enforce, context) {
            return None;
        }
        let epoch_str = unsafe { CStr::from_ptr(epoch) }.to_str().ok()?;
        let secs = parse_virtual_epoch(epoch_str)?;
        Some(libc::timespec {
            tv_sec: secs,
            tv_nsec: 0,
        })
    }

    fn open_needs_mode(flags: c_int) -> bool {
        (flags & libc::O_CREAT) != 0 || (flags & libc::O_TMPFILE) == libc::O_TMPFILE
    }

    unsafe fn stat64_impl(
        cell: &OnceLock<usize>,
        sym: &[u8],
        path: *const c_char,
        info: *mut libc::stat64,
    ) -> c_int {
        let next = unsafe { cached_dlsym(cell, sym) };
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
    pub unsafe extern "C" fn stat64(path: *const c_char, info: *mut libc::stat64) -> c_int {
        unsafe { stat64_impl(&NEXT_STAT64, b"stat64\0", path, info) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn lstat64(path: *const c_char, info: *mut libc::stat64) -> c_int {
        unsafe { stat64_impl(&NEXT_LSTAT64, b"lstat64\0", path, info) }
    }

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn access(path: *const c_char, mode: c_int) -> c_int {
        let mapped = unsafe { virtual_android_path(path) };
        if mapped != path && (mode & libc::W_OK) != 0 {
            unsafe { *libc::__errno_location() = libc::EROFS };
            return -1;
        }
        let next = unsafe { cached_dlsym(&NEXT_ACCESS, b"access\0") };
        if next.is_null() {
            unsafe { *libc::__errno_location() = libc::ENOSYS };
            return -1;
        }
        let f: unsafe extern "C" fn(*const c_char, c_int) -> c_int =
            unsafe { std::mem::transmute(next) };
        unsafe { f(mapped, mode) }
    }

    unsafe extern "C" {
        fn shiraz_c_open64(path: *const c_char, flags: c_int, ...) -> c_int;
    }

    /// Dynamic symbol export trampoline forwarding transparently to variadic `shiraz_c_open64`.
    #[cfg(target_arch = "x86_64")]
    #[unsafe(naked)]
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn open64() {
        std::arch::naked_asm!("jmp {}", sym shiraz_c_open64);
    }

    /// Dynamic symbol export trampoline forwarding transparently to variadic `shiraz_c_open64`.
    #[cfg(target_arch = "aarch64")]
    #[unsafe(naked)]
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn open64() {
        std::arch::naked_asm!("b {}", sym shiraz_c_open64);
    }

    /// Target invoked by the variadic C wrapper `shiraz_c_open64()` in `src/variadic_open.c`.
    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn shiraz_rust_open64(
        path: *const c_char,
        flags: c_int,
        mode: libc::mode_t,
    ) -> c_int {
        let mapped = unsafe { virtual_android_path(path) };
        let write_or_create = (flags & libc::O_ACCMODE) != libc::O_RDONLY
            || (flags & (libc::O_CREAT | libc::O_TRUNC | libc::O_APPEND)) != 0
            || (flags & libc::O_TMPFILE) == libc::O_TMPFILE;
        if mapped != path && write_or_create {
            unsafe { *libc::__errno_location() = libc::EROFS };
            return -1;
        }
        let next = unsafe { cached_dlsym(&NEXT_OPEN64, b"open64\0") };
        if next.is_null() {
            unsafe { *libc::__errno_location() = libc::ENOSYS };
            return -1;
        }
        let f: unsafe extern "C" fn(*const c_char, c_int, ...) -> c_int =
            unsafe { std::mem::transmute(next) };
        if open_needs_mode(flags) {
            unsafe { f(mapped, flags, mode as c_int) }
        } else {
            unsafe { f(mapped, flags) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn profile_properties_match_c_header_table() {
        let expected: &[(&[u8], &[u8])] = &[
            (b"ro.product.model\0", b"SHIRAZ_ANDROID_MODEL\0"),
            (
                b"ro.product.manufacturer\0",
                b"SHIRAZ_ANDROID_MANUFACTURER\0",
            ),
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
            (
                b"ro.build.version.incremental\0",
                b"SHIRAZ_ANDROID_INCREMENTAL\0",
            ),
            (
                b"ro.build.version.security_patch\0",
                b"SHIRAZ_ANDROID_SECURITY_PATCH\0",
            ),
        ];
        assert_eq!(PROFILE_PROPERTIES, expected);
        assert_eq!(PROFILE_PROPERTIES.len(), 17);
        for &(prop, env_key) in PROFILE_PROPERTIES {
            assert_eq!(lookup_profile_property_env(prop), Some(env_key));
        }
        assert_eq!(lookup_profile_property_env(b"ro.unknown\0"), None);
    }

    #[test]
    fn system_property_get_returns_sdk_and_env_override() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev = std::env::var_os("SHIRAZ_ANDROID_MODEL");
        unsafe { std::env::set_var("SHIRAZ_ANDROID_MODEL", "Pixel Test") };

        let mut buf = [0u8; 92];
        let previous_sdk = std::env::var_os(SdkLevel::ENV);
        let previous_runtime = std::env::var_os("SHIRAZ_MANAGED_ART");
        unsafe { std::env::remove_var("SHIRAZ_MANAGED_ART") };
        for level in [27, 32, 33] {
            unsafe { std::env::set_var(SdkLevel::ENV, level.to_string()) };
            assert_eq!(android_get_device_api_level(), level);
            unsafe {
                __system_property_get(c"ro.build.version.sdk".as_ptr(), buf.as_mut_ptr().cast())
            };
            assert_eq!(&buf[..2], level.to_string().as_bytes());
        }
        unsafe { std::env::remove_var(SdkLevel::ENV) };
        assert_eq!(android_get_device_api_level(), 32);
        let sdk_len = unsafe {
            __system_property_get(c"ro.build.version.sdk".as_ptr(), buf.as_mut_ptr().cast())
        };
        assert_eq!(sdk_len, 2);
        assert_eq!(&buf[..3], b"32\0");
        unsafe { std::env::set_var("SHIRAZ_MANAGED_ART", "1") };
        assert_eq!(android_get_device_api_level(), 28);
        unsafe { __system_property_get(c"ro.build.version.sdk".as_ptr(), buf.as_mut_ptr().cast()) };
        assert_eq!(&buf[..3], b"28\0");
        if let Some(value) = previous_sdk {
            unsafe { std::env::set_var(SdkLevel::ENV, value) };
        }
        match previous_runtime {
            Some(v) => unsafe { std::env::set_var("SHIRAZ_MANAGED_ART", v) },
            None => unsafe { std::env::remove_var("SHIRAZ_MANAGED_ART") },
        }

        let model_len =
            unsafe { __system_property_get(c"ro.product.model".as_ptr(), buf.as_mut_ptr().cast()) };
        assert_eq!(model_len, 10);
        assert_eq!(&buf[..11], b"Pixel Test\0");

        match prev {
            Some(v) => unsafe { std::env::set_var("SHIRAZ_ANDROID_MODEL", v) },
            None => unsafe { std::env::remove_var("SHIRAZ_ANDROID_MODEL") },
        }
    }

    #[test]
    fn virtual_path_matching_and_backing_file_checks() {
        assert_eq!(
            virtual_env_var_for_path(b"/sys/fs/selinux/enforce\0"),
            Some(b"SHIRAZ_GUEST_SELINUX_ENFORCE_FILE\0".as_slice())
        );
        assert_eq!(
            virtual_env_var_for_path(b"/proc/self/attr/current\0"),
            Some(b"SHIRAZ_GUEST_SELINUX_CONTEXT_FILE\0".as_slice())
        );
        assert_eq!(virtual_env_var_for_path(b"/etc/passwd\0"), None);
        assert_eq!(virtual_env_var_for_path(b"/sys/fs/selinux/policy\0"), None);

        let enforce = b"/tmp/shiraz/enforce".as_slice();
        let context = b"/tmp/shiraz/context".as_slice();
        assert!(matches_virtual_backing_path(
            enforce,
            Some(enforce),
            Some(context)
        ));
        assert!(matches_virtual_backing_path(
            context,
            Some(enforce),
            Some(context)
        ));
        assert!(!matches_virtual_backing_path(
            b"/tmp/shiraz/other",
            Some(enforce),
            Some(context)
        ));
        assert!(!matches_virtual_backing_path(
            b"relative/enforce",
            Some(b"relative/enforce"),
            None
        ));
        assert!(!matches_virtual_backing_path(enforce, None, None));
    }

    #[test]
    fn virtual_epoch_parsing_enforces_positive_decimal() {
        assert_eq!(
            parse_virtual_epoch("1700000000"),
            Some(1_700_000_000 as libc::time_t)
        );
        assert_eq!(parse_virtual_epoch("1"), Some(1 as libc::time_t));
        assert_eq!(parse_virtual_epoch("0"), None);
        assert_eq!(parse_virtual_epoch("-5"), None);
        assert_eq!(parse_virtual_epoch("+123"), None);
        assert_eq!(parse_virtual_epoch("123abc"), None);
        assert_eq!(parse_virtual_epoch(" 123"), None);
        assert_eq!(parse_virtual_epoch(""), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn virtual_metadata_read_only_enforcement_on_linux() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev_enf = std::env::var_os("SHIRAZ_GUEST_SELINUX_ENFORCE_FILE");
        let prev_ep = std::env::var_os("SHIRAZ_GUEST_METADATA_EPOCH");

        let backing = CString::new("/dev/null").unwrap();
        unsafe {
            std::env::set_var(
                "SHIRAZ_GUEST_SELINUX_ENFORCE_FILE",
                backing.to_str().unwrap(),
            );
            std::env::set_var("SHIRAZ_GUEST_METADATA_EPOCH", "1700000000");

            *libc::__errno_location() = 0;
            assert_eq!(
                linux_interpose::access(c"/sys/fs/selinux/enforce".as_ptr(), libc::W_OK),
                -1
            );
            assert_eq!(*libc::__errno_location(), libc::EROFS);

            *libc::__errno_location() = 0;
            assert_eq!(
                linux_interpose::shiraz_rust_open64(
                    c"/sys/fs/selinux/enforce".as_ptr(),
                    libc::O_WRONLY,
                    0
                ),
                -1
            );
            assert_eq!(*libc::__errno_location(), libc::EROFS);

            *libc::__errno_location() = 0;
            assert_eq!(
                linux_interpose::shiraz_rust_open64(
                    c"/sys/fs/selinux/enforce".as_ptr(),
                    libc::O_RDONLY | libc::O_CREAT,
                    0o644
                ),
                -1
            );
            assert_eq!(*libc::__errno_location(), libc::EROFS);

            let mut info = std::mem::MaybeUninit::<libc::stat64>::zeroed();
            assert_eq!(
                linux_interpose::stat64(c"/sys/fs/selinux/enforce".as_ptr(), info.as_mut_ptr()),
                0
            );
            let info = info.assume_init();
            assert_eq!(info.st_mtime, 1_700_000_000);
            assert_eq!(info.st_atime, 1_700_000_000);
            assert_eq!(info.st_ctime, 1_700_000_000);
            assert_eq!(info.st_mtime_nsec, 0);
        }

        match prev_enf {
            Some(v) => unsafe { std::env::set_var("SHIRAZ_GUEST_SELINUX_ENFORCE_FILE", v) },
            None => unsafe { std::env::remove_var("SHIRAZ_GUEST_SELINUX_ENFORCE_FILE") },
        }
        match prev_ep {
            Some(v) => unsafe { std::env::set_var("SHIRAZ_GUEST_METADATA_EPOCH", v) },
            None => unsafe { std::env::remove_var("SHIRAZ_GUEST_METADATA_EPOCH") },
        }
    }
}
