// SPDX-License-Identifier: GPL-3.0-only
//! Rust rewrite of `native/android_font_files.c` (`libshiraz-android-fonts.so`).
//!
//! Maps Android's `/system/etc/fonts.xml`, `/system/fonts`, and `/system/fonts/<name>`
//! read-only to `$SHIRAZ_ANDROID_FONT_DIR` across `fopen`/`fopen64`, `open`/`open64`,
//! `opendir`, `stat`/`stat64`, `lstat`/`lstat64`, and `access` so native Android
//! engines (including Firefox/Gecko's `gfxFT2FontList`) discover bundled fonts on
//! Linux desktop and phone without touching host `/system`.
//!
//! Variadic `open` and `open64` C entry points live in `src/variadic_open.c`
//! (`shiraz_c_open` / `shiraz_c_open64`) so optional `mode_t` arguments are
//! extracted via `va_arg` only when `O_CREAT` or `O_TMPFILE` is set, then
//! forwarded to `shiraz_rust_open` / `shiraz_rust_open64`. Zero-overhead naked
//! tail-call trampolines export the `open` and `open64` symbols through rustc's
//! `cdylib` version script on both `lld` and GNU `ld`.

#![allow(clippy::missing_safety_doc)]

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::mem::MaybeUninit;
use std::sync::OnceLock;

/// Maximum permitted font or XML file size (64 MiB), matching `native/android_font_files.c`.
const MAX_FONT_BYTES: u64 = 64 * 1024 * 1024;

/// Bundled Android font names shared with `native/android_font_files.c`.
const STANDARD_ANDROID_FONTS: &[&str] = &[
    "Roboto-Regular.ttf",
    "DroidSansMono.ttf",
    "NotoSerif-Regular.ttf",
    "NotoSerif-Bold.ttf",
    "NotoSerif-Italic.ttf",
    "NotoSerif-BoldItalic.ttf",
    "NotoNaskhArabic-Regular.ttf",
    "NotoNaskhArabic-Bold.ttf",
    "NotoSans-Regular.ttf",
    "NotoSans-Bold.ttf",
    "NotoSansArabic-Regular.ttf",
    "NotoSansArabic-Bold.ttf",
    "NotoSansHebrew-Regular.ttf",
    "NotoSansHebrew-Bold.ttf",
    "NotoSansLao-Regular.ttf",
    "NotoSansLao-Bold.ttf",
    "NotoSansSymbols-Regular.ttf",
    "NotoSansSymbols2-Regular.ttf",
    "NotoColorEmoji.ttf",
    "NotoEmoji[wght].ttf",
];

static NEXT_FOPEN: OnceLock<usize> = OnceLock::new();
#[cfg(target_os = "linux")]
static NEXT_FOPEN64: OnceLock<usize> = OnceLock::new();
static NEXT_OPENDIR: OnceLock<usize> = OnceLock::new();
static NEXT_OPEN: OnceLock<usize> = OnceLock::new();
#[cfg(target_os = "linux")]
static NEXT_OPEN64: OnceLock<usize> = OnceLock::new();
static NEXT_ACCESS: OnceLock<usize> = OnceLock::new();
static NEXT_STAT: OnceLock<usize> = OnceLock::new();
#[cfg(target_os = "linux")]
static NEXT_STAT64: OnceLock<usize> = OnceLock::new();
static NEXT_LSTAT: OnceLock<usize> = OnceLock::new();
#[cfg(target_os = "linux")]
static NEXT_LSTAT64: OnceLock<usize> = OnceLock::new();

unsafe fn cached_dlsym(cell: &OnceLock<usize>, sym: &[u8]) -> *mut c_void {
    let addr =
        *cell.get_or_init(|| unsafe { libc::dlsym(libc::RTLD_NEXT, sym.as_ptr().cast()) } as usize);
    addr as *mut c_void
}

unsafe fn errno_ptr() -> *mut c_int {
    #[cfg(target_os = "linux")]
    unsafe {
        libc::__errno_location()
    }
    #[cfg(target_os = "macos")]
    unsafe {
        libc::__error()
    }
}

unsafe fn get_errno() -> c_int {
    unsafe { *errno_ptr() }
}

unsafe fn set_errno(val: c_int) {
    unsafe {
        *errno_ptr() = val;
    }
}

fn has_allowed_font_extension(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    for ext in [".ttf", ".otf", ".ttc"] {
        if let Some(stem) = lower.strip_suffix(ext) {
            return !stem.is_empty();
        }
    }
    false
}

/// Validates a font or font-config basename strictly.
///
/// Allows the bundled Android fonts, `android-fonts.xml`, and safe
/// `.ttf`/`.otf`/`.ttc` basenames without path separators, NULs, control
/// characters, leading dots, or `..` traversal segments.
pub(crate) fn is_allowed_font_basename(name: &str) -> bool {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.starts_with('.')
        || name.contains("..")
        || name.contains('/')
        || name.contains('\\')
        || name.contains('\0')
        || name.chars().any(|c| c.is_control())
    {
        return false;
    }
    if name == "android-fonts.xml" || STANDARD_ANDROID_FONTS.contains(&name) {
        return true;
    }
    has_allowed_font_extension(name)
}

#[derive(Debug, PartialEq, Eq)]
enum FontTarget<'a> {
    NotFont,
    Dir,
    File(&'a str),
    Rejected(c_int),
}

fn classify_font_path(path: &str) -> FontTarget<'_> {
    if path == "/system/etc/fonts.xml" || path == "/system/etc/system_fonts.xml" {
        FontTarget::File("android-fonts.xml")
    } else if path == "/system/fonts" || path == "/system/fonts/" {
        FontTarget::Dir
    } else if let Some(rest) = path.strip_prefix("/system/fonts/") {
        if rest.is_empty() {
            FontTarget::Dir
        } else if is_allowed_font_basename(rest) {
            FontTarget::File(rest)
        } else {
            FontTarget::Rejected(libc::ENOENT)
        }
    } else {
        FontTarget::NotFont
    }
}

enum FontMap {
    NotFont,
    Dir(CString),
    File { dir: CString, name: CString },
    Rejected(c_int),
}

unsafe fn map_font_path(path: *const c_char) -> FontMap {
    if path.is_null() {
        return FontMap::NotFont;
    }
    let Ok(p) = unsafe { CStr::from_ptr(path) }.to_str() else {
        return FontMap::NotFont;
    };

    let target = classify_font_path(p);
    let (is_dir, rel) = match target {
        FontTarget::NotFont => return FontMap::NotFont,
        FontTarget::Rejected(e) => return FontMap::Rejected(e),
        FontTarget::Dir => (true, ""),
        FontTarget::File(name) => (false, name),
    };

    let dir_ptr = unsafe { libc::getenv(c"SHIRAZ_ANDROID_FONT_DIR".as_ptr()) };
    if dir_ptr.is_null() {
        return FontMap::NotFont;
    }
    let Ok(dir) = unsafe { CStr::from_ptr(dir_ptr) }.to_str() else {
        return FontMap::NotFont;
    };
    if dir.is_empty() {
        return FontMap::NotFont;
    }
    if !dir.starts_with('/') {
        return FontMap::Rejected(libc::EINVAL);
    }

    let trimmed = dir.trim_end_matches('/');
    let normalized_dir = if trimmed.is_empty() { "/" } else { trimmed };
    let Ok(dir_cs) = CString::new(normalized_dir) else {
        return FontMap::Rejected(libc::EINVAL);
    };

    if is_dir {
        FontMap::Dir(dir_cs)
    } else {
        let Ok(name_cs) = CString::new(rel) else {
            return FontMap::Rejected(libc::ENOENT);
        };
        FontMap::File {
            dir: dir_cs,
            name: name_cs,
        }
    }
}

fn open_needs_mode(flags: c_int) -> bool {
    #[cfg(target_os = "linux")]
    let tmpfile = (flags & libc::O_TMPFILE) == libc::O_TMPFILE;
    #[cfg(not(target_os = "linux"))]
    let tmpfile = false;
    (flags & libc::O_CREAT) != 0 || tmpfile
}

fn is_readonly_fopen_mode_str(m: &str) -> bool {
    matches!(m, "r" | "rb" | "re" | "rbe" | "rc" | "rbc")
}

fn is_readonly_fopen_mode(mode: *const c_char) -> bool {
    if mode.is_null() {
        return false;
    }
    let Ok(m) = unsafe { CStr::from_ptr(mode) }.to_str() else {
        return false;
    };
    is_readonly_fopen_mode_str(m)
}

fn is_write_open_flags(flags: c_int) -> bool {
    (flags & libc::O_ACCMODE) != libc::O_RDONLY
        || (flags & (libc::O_CREAT | libc::O_TRUNC | libc::O_APPEND)) != 0
        || {
            #[cfg(target_os = "linux")]
            {
                (flags & libc::O_TMPFILE) == libc::O_TMPFILE
            }
            #[cfg(not(target_os = "linux"))]
            {
                false
            }
        }
}

/// Opens `$SHIRAZ_ANDROID_FONT_DIR` safely with `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC`.
///
/// Uses `libc::openat(AT_FDCWD, ...)` rather than `open` so it never recurses
/// into our own interposed `open` symbol.
unsafe fn open_font_dir_fd(dir: &CStr) -> Result<c_int, c_int> {
    if !dir.to_bytes().starts_with(b"/") {
        return Err(libc::EINVAL);
    }
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let fd = unsafe { libc::openat(libc::AT_FDCWD, dir.as_ptr(), flags) };
    if fd < 0 {
        return Err(unsafe { get_errno() });
    }
    Ok(fd)
}

/// Opens a validated font/XML file inside `$SHIRAZ_ANDROID_FONT_DIR` with
/// `O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC` on the directory fd,
/// `O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC` on the file, and `fstat`
/// enforcing `S_ISREG` and `0 < st_size <= 64 MiB`.
unsafe fn open_font_file_fd(dir: &CStr, name: &CStr) -> Result<c_int, c_int> {
    let dir_fd = unsafe { open_font_dir_fd(dir) }?;
    let file_flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
    let fd = unsafe { libc::openat(dir_fd, name.as_ptr(), file_flags) };
    let saved = unsafe { get_errno() };
    unsafe {
        libc::close(dir_fd);
    }
    if fd < 0 {
        return Err(saved);
    }

    let mut info = MaybeUninit::<libc::stat>::uninit();
    if unsafe { libc::fstat(fd, info.as_mut_ptr()) } != 0 {
        let saved = unsafe { get_errno() };
        unsafe {
            libc::close(fd);
        }
        return Err(saved);
    }
    let info = unsafe { info.assume_init() };
    let is_reg = (info.st_mode & libc::S_IFMT) == libc::S_IFREG;
    if !is_reg || info.st_size <= 0 || (info.st_size as u64) > MAX_FONT_BYTES {
        unsafe {
            libc::close(fd);
        }
        return Err(libc::EINVAL);
    }
    Ok(fd)
}

unsafe fn fdopen_readonly(fd: c_int) -> *mut libc::FILE {
    let stream = unsafe { libc::fdopen(fd, c"rb".as_ptr()) };
    if stream.is_null() {
        let saved = unsafe { get_errno() };
        unsafe {
            libc::close(fd);
            set_errno(saved);
        }
    }
    stream
}

unsafe fn fopen_impl(
    cell: &OnceLock<usize>,
    sym: &[u8],
    path: *const c_char,
    mode: *const c_char,
) -> *mut libc::FILE {
    match unsafe { map_font_path(path) } {
        FontMap::NotFont => {
            let next = unsafe { cached_dlsym(cell, sym) };
            if next.is_null() {
                unsafe { set_errno(libc::ENOSYS) };
                return std::ptr::null_mut();
            }
            let f: unsafe extern "C" fn(*const c_char, *const c_char) -> *mut libc::FILE =
                unsafe { std::mem::transmute(next) };
            unsafe { f(path, mode) }
        }
        FontMap::Rejected(e) => {
            unsafe { set_errno(e) };
            std::ptr::null_mut()
        }
        FontMap::Dir(dir) => {
            if !is_readonly_fopen_mode(mode) {
                unsafe { set_errno(libc::EROFS) };
                return std::ptr::null_mut();
            }
            match unsafe { open_font_dir_fd(&dir) } {
                Ok(fd) => unsafe { fdopen_readonly(fd) },
                Err(e) => {
                    unsafe { set_errno(e) };
                    std::ptr::null_mut()
                }
            }
        }
        FontMap::File { dir, name } => {
            if !is_readonly_fopen_mode(mode) {
                unsafe { set_errno(libc::EROFS) };
                return std::ptr::null_mut();
            }
            match unsafe { open_font_file_fd(&dir, &name) } {
                Ok(fd) => unsafe { fdopen_readonly(fd) },
                Err(e) => {
                    unsafe { set_errno(e) };
                    std::ptr::null_mut()
                }
            }
        }
    }
}

unsafe fn open_impl(
    cell: &OnceLock<usize>,
    sym: &[u8],
    path: *const c_char,
    flags: c_int,
    mode: libc::mode_t,
) -> c_int {
    match unsafe { map_font_path(path) } {
        FontMap::NotFont => {
            let next = unsafe { cached_dlsym(cell, sym) };
            if next.is_null() {
                unsafe { set_errno(libc::ENOSYS) };
                return -1;
            }
            let f: unsafe extern "C" fn(*const c_char, c_int, ...) -> c_int =
                unsafe { std::mem::transmute(next) };
            if open_needs_mode(flags) {
                unsafe { f(path, flags, mode as c_int) }
            } else {
                unsafe { f(path, flags) }
            }
        }
        FontMap::Rejected(e) => {
            unsafe { set_errno(e) };
            -1
        }
        FontMap::Dir(dir) => {
            if is_write_open_flags(flags) {
                unsafe { set_errno(libc::EROFS) };
                return -1;
            }
            match unsafe { open_font_dir_fd(&dir) } {
                Ok(fd) => fd,
                Err(e) => {
                    unsafe { set_errno(e) };
                    -1
                }
            }
        }
        FontMap::File { dir, name } => {
            if is_write_open_flags(flags) {
                unsafe { set_errno(libc::EROFS) };
                return -1;
            }
            match unsafe { open_font_file_fd(&dir, &name) } {
                Ok(fd) => fd,
                Err(e) => {
                    unsafe { set_errno(e) };
                    -1
                }
            }
        }
    }
}

unsafe fn stat_impl(
    cell: &OnceLock<usize>,
    sym: &[u8],
    path: *const c_char,
    info: *mut libc::stat,
) -> c_int {
    match unsafe { map_font_path(path) } {
        FontMap::NotFont => {
            let next = unsafe { cached_dlsym(cell, sym) };
            if next.is_null() {
                unsafe { set_errno(libc::ENOSYS) };
                return -1;
            }
            let f: unsafe extern "C" fn(*const c_char, *mut libc::stat) -> c_int =
                unsafe { std::mem::transmute(next) };
            unsafe { f(path, info) }
        }
        FontMap::Rejected(e) => {
            unsafe { set_errno(e) };
            -1
        }
        FontMap::Dir(dir) => {
            let fd = match unsafe { open_font_dir_fd(&dir) } {
                Ok(fd) => fd,
                Err(e) => {
                    unsafe { set_errno(e) };
                    return -1;
                }
            };
            let res = unsafe { libc::fstat(fd, info) };
            let saved = unsafe { get_errno() };
            unsafe {
                libc::close(fd);
            }
            if res != 0 {
                unsafe { set_errno(saved) };
            }
            res
        }
        FontMap::File { dir, name } => {
            let fd = match unsafe { open_font_file_fd(&dir, &name) } {
                Ok(fd) => fd,
                Err(e) => {
                    unsafe { set_errno(e) };
                    return -1;
                }
            };
            let res = unsafe { libc::fstat(fd, info) };
            let saved = unsafe { get_errno() };
            unsafe {
                libc::close(fd);
            }
            if res != 0 {
                unsafe { set_errno(saved) };
            }
            res
        }
    }
}

#[cfg(target_os = "linux")]
unsafe fn stat64_impl(
    cell: &OnceLock<usize>,
    sym: &[u8],
    path: *const c_char,
    info: *mut libc::stat64,
) -> c_int {
    match unsafe { map_font_path(path) } {
        FontMap::NotFont => {
            let next = unsafe { cached_dlsym(cell, sym) };
            if next.is_null() {
                unsafe { set_errno(libc::ENOSYS) };
                return -1;
            }
            let f: unsafe extern "C" fn(*const c_char, *mut libc::stat64) -> c_int =
                unsafe { std::mem::transmute(next) };
            unsafe { f(path, info) }
        }
        FontMap::Rejected(e) => {
            unsafe { set_errno(e) };
            -1
        }
        FontMap::Dir(dir) => {
            let fd = match unsafe { open_font_dir_fd(&dir) } {
                Ok(fd) => fd,
                Err(e) => {
                    unsafe { set_errno(e) };
                    return -1;
                }
            };
            let res = unsafe { libc::fstat64(fd, info) };
            let saved = unsafe { get_errno() };
            unsafe {
                libc::close(fd);
            }
            if res != 0 {
                unsafe { set_errno(saved) };
            }
            res
        }
        FontMap::File { dir, name } => {
            let fd = match unsafe { open_font_file_fd(&dir, &name) } {
                Ok(fd) => fd,
                Err(e) => {
                    unsafe { set_errno(e) };
                    return -1;
                }
            };
            let res = unsafe { libc::fstat64(fd, info) };
            let saved = unsafe { get_errno() };
            unsafe {
                libc::close(fd);
            }
            if res != 0 {
                unsafe { set_errno(saved) };
            }
            res
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn fopen(path: *const c_char, mode: *const c_char) -> *mut libc::FILE {
    unsafe { fopen_impl(&NEXT_FOPEN, b"fopen\0", path, mode) }
}

#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fopen64(path: *const c_char, mode: *const c_char) -> *mut libc::FILE {
    unsafe { fopen_impl(&NEXT_FOPEN64, b"fopen64\0", path, mode) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn opendir(path: *const c_char) -> *mut libc::DIR {
    match unsafe { map_font_path(path) } {
        FontMap::NotFont => {
            let next = unsafe { cached_dlsym(&NEXT_OPENDIR, b"opendir\0") };
            if next.is_null() {
                unsafe { set_errno(libc::ENOSYS) };
                return std::ptr::null_mut();
            }
            let f: unsafe extern "C" fn(*const c_char) -> *mut libc::DIR =
                unsafe { std::mem::transmute(next) };
            unsafe { f(path) }
        }
        FontMap::Rejected(e) => {
            unsafe { set_errno(e) };
            std::ptr::null_mut()
        }
        FontMap::File { .. } => {
            unsafe { set_errno(libc::ENOTDIR) };
            std::ptr::null_mut()
        }
        FontMap::Dir(dir) => {
            let fd = match unsafe { open_font_dir_fd(&dir) } {
                Ok(fd) => fd,
                Err(e) => {
                    unsafe { set_errno(e) };
                    return std::ptr::null_mut();
                }
            };
            let dp = unsafe { libc::fdopendir(fd) };
            if dp.is_null() {
                let saved = unsafe { get_errno() };
                unsafe {
                    libc::close(fd);
                    set_errno(saved);
                }
            }
            dp
        }
    }
}

unsafe extern "C" {
    fn shiraz_c_open(path: *const c_char, flags: c_int, ...) -> c_int;
    #[cfg(target_os = "linux")]
    fn shiraz_c_open64(path: *const c_char, flags: c_int, ...) -> c_int;
}

/// Dynamic symbol export trampoline forwarding transparently to variadic `shiraz_c_open`.
// Stable Rust cannot define `extern "C" fn(..., ...)`, so this naked 1-instruction
// tail-call preserves the full variadic C ABI while keeping `open` in rustc's
// cdylib version script across both `lld` and GNU `ld`.
#[cfg(target_arch = "x86_64")]
#[allow(invalid_runtime_symbol_definitions)]
#[unsafe(naked)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn open() {
    std::arch::naked_asm!("jmp {}", sym shiraz_c_open);
}

/// Dynamic symbol export trampoline forwarding transparently to variadic `shiraz_c_open`.
#[cfg(target_arch = "aarch64")]
#[allow(invalid_runtime_symbol_definitions)]
#[unsafe(naked)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn open() {
    std::arch::naked_asm!("b {}", sym shiraz_c_open);
}

/// Dynamic symbol export trampoline forwarding transparently to variadic `shiraz_c_open64`.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[unsafe(naked)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn open64() {
    std::arch::naked_asm!("jmp {}", sym shiraz_c_open64);
}

/// Dynamic symbol export trampoline forwarding transparently to variadic `shiraz_c_open64`.
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
#[unsafe(naked)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn open64() {
    std::arch::naked_asm!("b {}", sym shiraz_c_open64);
}

/// Target invoked by the variadic C wrapper `shiraz_c_open()` in `src/variadic_open.c`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shiraz_rust_open(
    path: *const c_char,
    flags: c_int,
    mode: libc::mode_t,
) -> c_int {
    unsafe { open_impl(&NEXT_OPEN, b"open\0", path, flags, mode) }
}

/// Target invoked by the variadic C wrapper `shiraz_c_open64()` in `src/variadic_open.c`.
#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shiraz_rust_open64(
    path: *const c_char,
    flags: c_int,
    mode: libc::mode_t,
) -> c_int {
    unsafe { open_impl(&NEXT_OPEN64, b"open64\0", path, flags, mode) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn access(path: *const c_char, mode: c_int) -> c_int {
    match unsafe { map_font_path(path) } {
        FontMap::NotFont => {
            let next = unsafe { cached_dlsym(&NEXT_ACCESS, b"access\0") };
            if next.is_null() {
                unsafe { set_errno(libc::ENOSYS) };
                return -1;
            }
            let f: unsafe extern "C" fn(*const c_char, c_int) -> c_int =
                unsafe { std::mem::transmute(next) };
            unsafe { f(path, mode) }
        }
        FontMap::Rejected(e) => {
            unsafe { set_errno(e) };
            -1
        }
        FontMap::Dir(dir) => {
            if (mode & libc::W_OK) != 0 {
                unsafe { set_errno(libc::EROFS) };
                return -1;
            }
            let fd = match unsafe { open_font_dir_fd(&dir) } {
                Ok(fd) => fd,
                Err(e) => {
                    unsafe { set_errno(e) };
                    return -1;
                }
            };
            unsafe {
                libc::close(fd);
            }
            let next = unsafe { cached_dlsym(&NEXT_ACCESS, b"access\0") };
            if next.is_null() {
                unsafe { set_errno(libc::ENOSYS) };
                return -1;
            }
            let f: unsafe extern "C" fn(*const c_char, c_int) -> c_int =
                unsafe { std::mem::transmute(next) };
            unsafe { f(dir.as_ptr(), mode) }
        }
        FontMap::File { dir, name } => {
            if (mode & libc::W_OK) != 0 {
                unsafe { set_errno(libc::EROFS) };
                return -1;
            }
            let fd = match unsafe { open_font_file_fd(&dir, &name) } {
                Ok(fd) => fd,
                Err(e) => {
                    unsafe { set_errno(e) };
                    return -1;
                }
            };
            if (mode & libc::X_OK) != 0 {
                let mut info = MaybeUninit::<libc::stat>::uninit();
                let ok = unsafe { libc::fstat(fd, info.as_mut_ptr()) } == 0
                    && (unsafe { info.assume_init() }.st_mode & 0o111) != 0;
                unsafe {
                    libc::close(fd);
                }
                if !ok {
                    unsafe { set_errno(libc::EACCES) };
                    return -1;
                }
                return 0;
            }
            unsafe {
                libc::close(fd);
            }
            0
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn stat(path: *const c_char, info: *mut libc::stat) -> c_int {
    unsafe { stat_impl(&NEXT_STAT, b"stat\0", path, info) }
}

#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn stat64(path: *const c_char, info: *mut libc::stat64) -> c_int {
    unsafe { stat64_impl(&NEXT_STAT64, b"stat64\0", path, info) }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn lstat(path: *const c_char, info: *mut libc::stat) -> c_int {
    unsafe { stat_impl(&NEXT_LSTAT, b"lstat\0", path, info) }
}

#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn lstat64(path: *const c_char, info: *mut libc::stat64) -> c_int {
    unsafe { stat64_impl(&NEXT_LSTAT64, b"lstat64\0", path, info) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    static ENV_LOCK: Mutex<()> = Mutex::new(());
    static NEXT_TMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = NEXT_TMP_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "shiraz-fonts-test-{}-{}-{label}",
                std::process::id(),
                id
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn cstr(&self) -> CString {
            CString::new(self.path.to_str().unwrap()).unwrap()
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    struct EnvGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
        prev: Option<std::ffi::OsString>,
    }

    impl EnvGuard {
        fn set_font_dir(val: Option<&str>) -> Self {
            let lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let prev = std::env::var_os("SHIRAZ_ANDROID_FONT_DIR");
            match val {
                Some(v) => unsafe { std::env::set_var("SHIRAZ_ANDROID_FONT_DIR", v) },
                None => unsafe { std::env::remove_var("SHIRAZ_ANDROID_FONT_DIR") },
            }
            Self { _lock: lock, prev }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.prev {
                Some(v) => unsafe { std::env::set_var("SHIRAZ_ANDROID_FONT_DIR", v) },
                None => unsafe { std::env::remove_var("SHIRAZ_ANDROID_FONT_DIR") },
            }
        }
    }

    #[test]
    fn allows_all_standard_android_fonts_and_xml() {
        assert_eq!(STANDARD_ANDROID_FONTS.len(), 20);
        for name in STANDARD_ANDROID_FONTS {
            assert!(
                is_allowed_font_basename(name),
                "expected standard font to be allowed: {name}"
            );
            let full = format!("/system/fonts/{name}");
            assert_eq!(classify_font_path(&full), FontTarget::File(name));
        }
        assert!(is_allowed_font_basename("android-fonts.xml"));
        assert_eq!(
            classify_font_path("/system/etc/fonts.xml"),
            FontTarget::File("android-fonts.xml")
        );
        assert_eq!(
            classify_font_path("/system/etc/system_fonts.xml"),
            FontTarget::File("android-fonts.xml")
        );
    }

    #[test]
    fn allows_safe_ttf_otf_ttc_basenames() {
        for name in [
            "CustomFont.ttf",
            "CustomFont-Bold.OTF",
            "NotoSansCJK-Regular.ttc",
            "RobotoFlex[GRAD,wght].ttf",
            "OpenSans SemiBold.ttf",
            "LiberationSans-Regular.TTF",
            "MyFont.Ttc",
        ] {
            assert!(
                is_allowed_font_basename(name),
                "expected safe font basename to be allowed: {name}"
            );
            let full = format!("/system/fonts/{name}");
            assert_eq!(classify_font_path(&full), FontTarget::File(name));
        }
    }

    #[test]
    fn rejects_non_font_files_and_empty_stems() {
        for name in [
            "",
            "passwd",
            "secret.txt",
            "fonts.xml",
            "Roboto-Regular.ttf.bak",
            "font.so",
            ".ttf",
            ".otf",
            ".ttc",
            ".hidden.ttf",
        ] {
            assert!(
                !is_allowed_font_basename(name),
                "expected filename to be rejected: {name:?}"
            );
            if !name.is_empty() {
                let full = format!("/system/fonts/{name}");
                assert_eq!(
                    classify_font_path(&full),
                    FontTarget::Rejected(libc::ENOENT)
                );
            }
        }
        assert_eq!(classify_font_path("/etc/passwd"), FontTarget::NotFont);
    }

    #[test]
    fn rejects_path_traversal_and_bad_characters() {
        for name in [
            ".",
            "..",
            "../Roboto-Regular.ttf",
            "sub/Roboto-Regular.ttf",
            "sub\\Roboto-Regular.ttf",
            "Roboto..ttf",
            "Roboto-Regular.ttf\0.txt",
            "Roboto\nRegular.ttf",
        ] {
            assert!(
                !is_allowed_font_basename(name),
                "expected traversal/bad name to be rejected: {name:?}"
            );
            let full = format!("/system/fonts/{name}");
            assert_eq!(
                classify_font_path(&full),
                FontTarget::Rejected(libc::ENOENT)
            );
        }
        assert_eq!(classify_font_path("/system/fonts"), FontTarget::Dir);
        assert_eq!(classify_font_path("/system/fonts/"), FontTarget::Dir);
    }

    #[test]
    fn enforces_readonly_modes_and_flags() {
        for ok in ["r", "rb", "re", "rbe", "rc", "rbc"] {
            assert!(is_readonly_fopen_mode_str(ok), "expected {ok} allowed");
        }
        for bad in ["w", "wb", "a", "ab", "r+", "rb+", "w+", "a+", "x", ""] {
            assert!(!is_readonly_fopen_mode_str(bad), "expected {bad} rejected");
        }

        assert!(!is_write_open_flags(libc::O_RDONLY));
        assert!(!is_write_open_flags(libc::O_RDONLY | libc::O_CLOEXEC));
        assert!(is_write_open_flags(libc::O_WRONLY));
        assert!(is_write_open_flags(libc::O_RDWR));
        assert!(is_write_open_flags(libc::O_RDONLY | libc::O_CREAT));
        assert!(is_write_open_flags(libc::O_RDONLY | libc::O_TRUNC));
        assert!(is_write_open_flags(libc::O_RDONLY | libc::O_APPEND));
        #[cfg(target_os = "linux")]
        {
            assert!(!is_write_open_flags(libc::O_RDONLY | libc::O_DIRECTORY));
            assert!(is_write_open_flags(libc::O_RDONLY | libc::O_TMPFILE));
            assert!(!open_needs_mode(libc::O_RDONLY | libc::O_DIRECTORY));
            assert!(open_needs_mode(libc::O_RDONLY | libc::O_CREAT));
            assert!(open_needs_mode(libc::O_RDWR | libc::O_TMPFILE));
        }

        let tmp = TempDir::new("readonly");
        fs::write(tmp.path.join("Roboto-Regular.ttf"), b"fakefont").unwrap();
        let _env = EnvGuard::set_font_dir(Some(tmp.path.to_str().unwrap()));

        let path = CString::new("/system/fonts/Roboto-Regular.ttf").unwrap();
        unsafe {
            set_errno(0);
            let fp = fopen(path.as_ptr(), c"w".as_ptr());
            assert!(fp.is_null());
            assert_eq!(get_errno(), libc::EROFS);

            set_errno(0);
            let fd = shiraz_rust_open(path.as_ptr(), libc::O_WRONLY, 0);
            assert_eq!(fd, -1);
            assert_eq!(get_errno(), libc::EROFS);

            set_errno(0);
            let fd = shiraz_rust_open(path.as_ptr(), libc::O_RDONLY | libc::O_CREAT, 0o644);
            assert_eq!(fd, -1);
            assert_eq!(get_errno(), libc::EROFS);

            set_errno(0);
            assert_eq!(access(path.as_ptr(), libc::W_OK), -1);
            assert_eq!(get_errno(), libc::EROFS);
        }
    }

    #[test]
    fn openat_hardening_rejects_symlinks_empty_and_non_regular_files() {
        let tmp = TempDir::new("hardening");
        let outside = TempDir::new("outside");
        let target_file = outside.path.join("real.ttf");
        fs::write(&target_file, b"real-font-bytes").unwrap();

        let dir_cs = tmp.cstr();
        // Valid regular file.
        fs::write(tmp.path.join("Roboto-Regular.ttf"), b"valid-font").unwrap();
        let ok_fd = unsafe { open_font_file_fd(&dir_cs, c"Roboto-Regular.ttf") }.unwrap();
        unsafe {
            libc::close(ok_fd);
        }

        // Symlink to font file must be rejected with ELOOP.
        symlink(&target_file, tmp.path.join("LinkFont.ttf")).unwrap();
        let err = unsafe { open_font_file_fd(&dir_cs, c"LinkFont.ttf") }.unwrap_err();
        assert_eq!(err, libc::ELOOP);

        // Symlink as font directory must be rejected (Linux returns ENOTDIR or ELOOP
        // when both O_DIRECTORY and O_NOFOLLOW are set).
        let sym_dir = outside.path.join("sym-fonts");
        symlink(&tmp.path, &sym_dir).unwrap();
        let sym_dir_cs = CString::new(sym_dir.to_str().unwrap()).unwrap();
        let err = unsafe { open_font_dir_fd(&sym_dir_cs) }.unwrap_err();
        assert!(
            err == libc::ELOOP || err == libc::ENOTDIR,
            "expected ELOOP or ENOTDIR for symlink dir, got {err}"
        );

        // Empty file must be rejected with EINVAL.
        fs::write(tmp.path.join("Empty.ttf"), b"").unwrap();
        let err = unsafe { open_font_file_fd(&dir_cs, c"Empty.ttf") }.unwrap_err();
        assert_eq!(err, libc::EINVAL);

        // Non-regular directory disguised with .ttf extension must be rejected with EINVAL.
        fs::create_dir(tmp.path.join("DirFont.ttf")).unwrap();
        let err = unsafe { open_font_file_fd(&dir_cs, c"DirFont.ttf") }.unwrap_err();
        assert_eq!(err, libc::EINVAL);
    }

    #[test]
    fn open_and_fopen_end_to_end_via_env() {
        let tmp = TempDir::new("e2e");
        let payload = b"TTF-DATA-1234";
        fs::write(tmp.path.join("Roboto-Regular.ttf"), payload).unwrap();
        fs::write(tmp.path.join("android-fonts.xml"), b"<familyset/>").unwrap();
        fs::write(tmp.path.join("passwd"), b"nope").unwrap();

        let _env = EnvGuard::set_font_dir(Some(tmp.path.to_str().unwrap()));

        unsafe {
            // Mapped font opens cleanly through both fopen and variadic open.
            let fd = shiraz_rust_open(
                c"/system/fonts/Roboto-Regular.ttf".as_ptr(),
                libc::O_RDONLY,
                0,
            );
            assert!(fd >= 0);
            let mut buf = [0u8; 32];
            let n = libc::read(fd, buf.as_mut_ptr().cast(), buf.len());
            libc::close(fd);
            assert_eq!(n as usize, payload.len());
            assert_eq!(&buf[..payload.len()], payload);

            let fp = fopen(c"/system/etc/fonts.xml".as_ptr(), c"rb".as_ptr());
            assert!(!fp.is_null());
            let mut xbuf = [0u8; 32];
            let xn = libc::fread(xbuf.as_mut_ptr().cast(), 1, xbuf.len(), fp);
            libc::fclose(fp);
            assert_eq!(&xbuf[..xn], b"<familyset/>");

            // Arbitrary non-font file inside font dir is rejected with ENOENT.
            set_errno(0);
            let bad_fd = shiraz_rust_open(c"/system/fonts/passwd".as_ptr(), libc::O_RDONLY, 0);
            assert_eq!(bad_fd, -1);
            assert_eq!(get_errno(), libc::ENOENT);

            // Relative SHIRAZ_ANDROID_FONT_DIR is rejected with EINVAL.
            drop(_env);
            let _rel = EnvGuard::set_font_dir(Some("relative/fonts"));
            set_errno(0);
            let rel_fd = shiraz_rust_open(
                c"/system/fonts/Roboto-Regular.ttf".as_ptr(),
                libc::O_RDONLY,
                0,
            );
            assert_eq!(rel_fd, -1);
            assert_eq!(get_errno(), libc::EINVAL);
        }
    }
}
