// SPDX-License-Identifier: GPL-3.0-only
//! Linux GBM/DMA-BUF zero-copy consumer for `NativeGpu.window`.
//!
//! Ported from `native/linux/gpu_dmabuf.inc` to pure Rust.
//! Resolves `libandroid.so`'s window queue symbols and SDL's EGL/GL extensions
//! dynamically via `dlsym` / `getProc` so `libshiraz-gpu.so` has no link
//! dependency on `libandroid.so`.

#![cfg(target_os = "linux")]

use crate::GetProcFn;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicU64, Ordering};

type EglDisplay = *mut c_void;
type EglSurface = *mut c_void;
type EglContext = *mut c_void;
type EglImageKhr = *mut c_void;
type EglSyncKhr = *mut c_void;
type EglInt = i32;
type EglEnum = c_uint;
type EglBoolean = c_uint;

const EGL_NONE: EglInt = 0x3038;
const EGL_DRAW: EglInt = 0x3059;
const EGL_READ: EglInt = 0x305A;
const EGL_EXTENSIONS: EglInt = 0x3055;
const EGL_WIDTH: EglInt = 0x3057;
const EGL_HEIGHT: EglInt = 0x3056;
const EGL_LINUX_DMA_BUF_EXT: EglEnum = 0x3270;
const EGL_LINUX_DRM_FOURCC_EXT: EglInt = 0x3271;
const EGL_DMA_BUF_PLANE0_FD_EXT: EglInt = 0x3272;
const EGL_DMA_BUF_PLANE0_OFFSET_EXT: EglInt = 0x3273;
const EGL_DMA_BUF_PLANE0_PITCH_EXT: EglInt = 0x3274;
const EGL_SYNC_NATIVE_FENCE_ANDROID: EglEnum = 0x3144;
const EGL_SYNC_NATIVE_FENCE_FD_ANDROID: EglInt = 0x3145;

const GL_TEXTURE_2D: c_uint = 0x0DE1;
const GL_TEXTURE_MIN_FILTER: c_uint = 0x2801;
const GL_TEXTURE_MAG_FILTER: c_uint = 0x2800;
const GL_TEXTURE_WRAP_S: c_uint = 0x2802;
const GL_TEXTURE_WRAP_T: c_uint = 0x2803;
const GL_NEAREST: c_int = 0x2600;
const GL_CLAMP_TO_EDGE: c_int = 0x812F;

pub const SHIRAZ_SLOT_BOTTOM_UP: u32 = 1;

#[repr(C)]
#[derive(Default)]
struct ShirazWindowSlot {
    index: u32,
    generation: u64,
    buffer: *mut c_void,
    width: i32,
    height: i32,
    stride_bytes: u32,
    drm_fourcc: u32,
    fence_fd: i32,
    revision: u64,
    flags: u32,
}

#[derive(Default)]
struct Api {
    acquire: Option<unsafe extern "C" fn(*mut c_void, u64, u64, *mut ShirazWindowSlot) -> i32>,
    nodata_reason: Option<unsafe extern "C" fn(*mut c_void) -> *const c_char>,
    mark: Option<unsafe extern "C" fn(*mut c_void, u64, u32, u64, i32) -> i32>,
    detach: Option<unsafe extern "C" fn(*mut c_void, u64) -> i32>,
    abandoned: Option<unsafe extern "C" fn(*mut c_void) -> i32>,
    export_buffer: Option<unsafe extern "C" fn(*mut c_void, *mut u32, *mut u32) -> c_int>,
    reads: Option<unsafe extern "C" fn(*const c_char, u64)>,
    count: Option<unsafe extern "C" fn(*const c_char, u64)>,
    event: Option<unsafe extern "C" fn(*const c_char, *mut c_void)>,
    mode: Option<unsafe extern "C" fn() -> i32>,
    fatal: Option<unsafe extern "C" fn(*const c_char)>,
    acquire_window: Option<unsafe extern "C" fn(*mut c_void)>,
    release_window: Option<unsafe extern "C" fn(*mut c_void)>,

    current_display: Option<unsafe extern "C" fn() -> EglDisplay>,
    current_surface: Option<unsafe extern "C" fn(EglInt) -> EglSurface>,
    current_context: Option<unsafe extern "C" fn() -> EglContext>,
    make_current:
        Option<unsafe extern "C" fn(EglDisplay, EglSurface, EglSurface, EglContext) -> EglBoolean>,
    query_string: Option<unsafe extern "C" fn(EglDisplay, EglInt) -> *const c_char>,
    create_image: Option<
        unsafe extern "C" fn(
            EglDisplay,
            EglContext,
            EglEnum,
            *mut c_void,
            *const EglInt,
        ) -> EglImageKhr,
    >,
    destroy_image: Option<unsafe extern "C" fn(EglDisplay, EglImageKhr) -> EglBoolean>,
    create_sync: Option<unsafe extern "C" fn(EglDisplay, EglEnum, *const EglInt) -> EglSyncKhr>,
    destroy_sync: Option<unsafe extern "C" fn(EglDisplay, EglSyncKhr) -> EglBoolean>,
    wait_sync: Option<unsafe extern "C" fn(EglDisplay, EglSyncKhr, EglInt) -> EglInt>,
    dup_fence_fd: Option<unsafe extern "C" fn(EglDisplay, EglSyncKhr) -> EglInt>,
    gen_textures: Option<unsafe extern "C" fn(c_int, *mut c_uint)>,
    delete_textures: Option<unsafe extern "C" fn(c_int, *const c_uint)>,
    bind_texture: Option<unsafe extern "C" fn(c_uint, c_uint)>,
    tex_parameteri: Option<unsafe extern "C" fn(c_uint, c_uint, c_int)>,
    image_target_texture: Option<unsafe extern "C" fn(c_uint, *mut c_void)>,
    get_error: Option<unsafe extern "C" fn() -> c_uint>,
    flush: Option<unsafe extern "C" fn()>,
    finish: Option<unsafe extern "C" fn()>,
}

struct Entry {
    generation: u64,
    image: EglImageKhr,
    texture: c_uint,
}

struct Sampled {
    window: usize,
    index: u32,
    generation: u64,
}

pub struct ImportedWindow {
    pub texture: glow::NativeTexture,
    pub bottom_up: bool,
}

pub struct DmaBufConsumer {
    api: Api,
    ready: bool,
    pending: bool,
    has_native_fence: bool,
    reason: &'static str,
    display: EglDisplay,
    draw: EglSurface,
    read: EglSurface,
    context: EglContext,
    token: u64,
    frame_serial: u64,
    cache: BTreeMap<(usize, u32), Entry>,
    retire_after_flush: Vec<Entry>,
    sampled_this_frame: Vec<Sampled>,
    windows: BTreeSet<usize>,
    logged: BTreeSet<(usize, String)>,
    logged_restore: bool,
}

static TOKENS: AtomicU64 = AtomicU64::new(0);

impl Default for DmaBufConsumer {
    fn default() -> Self {
        Self {
            api: Api::default(),
            ready: false,
            pending: false,
            has_native_fence: false,
            reason: "not-initialized",
            display: std::ptr::null_mut(),
            draw: std::ptr::null_mut(),
            read: std::ptr::null_mut(),
            context: std::ptr::null_mut(),
            token: 0,
            frame_serial: 0,
            cache: BTreeMap::new(),
            retire_after_flush: Vec::new(),
            sampled_this_frame: Vec::new(),
            windows: BTreeSet::new(),
            logged: BTreeSet::new(),
            logged_restore: false,
        }
    }
}

fn has_ext(list: *const c_char, name: &str) -> bool {
    if list.is_null() {
        return false;
    }
    let Ok(s) = (unsafe { CStr::from_ptr(list) }).to_str() else {
        return false;
    };
    s.split_whitespace().any(|tok| tok == name)
}

unsafe fn resolve_proc_raw(get_proc: Option<GetProcFn>, name: &str) -> *mut c_void {
    let Ok(cname) = CString::new(name) else {
        return std::ptr::null_mut();
    };
    let mut sym = if let Some(gp) = get_proc {
        unsafe { gp(cname.as_ptr()) }
    } else {
        std::ptr::null_mut()
    };
    if sym.is_null() {
        sym = unsafe { libc::dlsym(libc::RTLD_DEFAULT, cname.as_ptr()) };
    }
    sym
}

unsafe fn find_libandroid_handle() -> *mut c_void {
    static ANDROID_HANDLE: AtomicU64 = AtomicU64::new(u64::MAX);
    let cached = ANDROID_HANDLE.load(Ordering::Relaxed);
    if cached != u64::MAX {
        return cached as usize as *mut c_void;
    }
    let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
    let handle = if unsafe {
        libc::dladdr(find_libandroid_handle as *const c_void, &mut info) != 0
            && !info.dli_fname.is_null()
    } {
        let fname = unsafe { CStr::from_ptr(info.dli_fname) }.to_string_lossy();
        let dir = match fname.rfind('/') {
            Some(pos) => &fname[..=pos],
            None => "",
        };
        let candidate = format!("{dir}libandroid.so");
        if let Ok(cpath) = CString::new(candidate) {
            unsafe { libc::dlopen(cpath.as_ptr(), libc::RTLD_NOW | libc::RTLD_NOLOAD) }
        } else {
            std::ptr::null_mut()
        }
    } else {
        std::ptr::null_mut()
    };
    ANDROID_HANDLE.store(handle as usize as u64, Ordering::Relaxed);
    handle
}

unsafe fn resolve_android_raw(name: &str) -> *mut c_void {
    let Ok(cname) = CString::new(name) else {
        return std::ptr::null_mut();
    };
    let sym = unsafe { libc::dlsym(libc::RTLD_DEFAULT, cname.as_ptr()) };
    if !sym.is_null() {
        return sym;
    }
    let handle = unsafe { find_libandroid_handle() };
    if !handle.is_null() {
        return unsafe { libc::dlsym(handle, cname.as_ptr()) };
    }
    std::ptr::null_mut()
}

macro_rules! load_proc {
    ($get_proc:expr, $field:expr, $name:expr, $ty:ty, $missing:expr) => {{
        let sym = unsafe { resolve_proc_raw($get_proc, $name) };
        if sym.is_null() {
            $missing = true;
        } else {
            $field = Some(unsafe { std::mem::transmute::<*mut c_void, $ty>(sym) });
        }
    }};
}

macro_rules! load_opt_proc {
    ($get_proc:expr, $field:expr, $name:expr, $ty:ty) => {{
        let sym = unsafe { resolve_proc_raw($get_proc, $name) };
        if !sym.is_null() {
            $field = Some(unsafe { std::mem::transmute::<*mut c_void, $ty>(sym) });
        }
    }};
}

macro_rules! load_android {
    ($field:expr, $name:expr, $ty:ty, $missing:expr) => {{
        let sym = unsafe { resolve_android_raw($name) };
        if sym.is_null() {
            $missing = true;
        } else {
            $field = Some(unsafe { std::mem::transmute::<*mut c_void, $ty>(sym) });
        }
    }};
}

pub struct SavedEglContext {
    switched: bool,
    display: EglDisplay,
    draw: EglSurface,
    read: EglSurface,
    context: EglContext,
    pub ok: bool,
}

impl DmaBufConsumer {
    pub unsafe fn initialize(&mut self, get_proc: Option<GetProcFn>) {
        let mut missing = false;
        load_proc!(
            get_proc,
            self.api.current_display,
            "eglGetCurrentDisplay",
            unsafe extern "C" fn() -> EglDisplay,
            missing
        );
        load_proc!(
            get_proc,
            self.api.current_surface,
            "eglGetCurrentSurface",
            unsafe extern "C" fn(EglInt) -> EglSurface,
            missing
        );
        load_proc!(
            get_proc,
            self.api.current_context,
            "eglGetCurrentContext",
            unsafe extern "C" fn() -> EglContext,
            missing
        );
        load_proc!(
            get_proc,
            self.api.make_current,
            "eglMakeCurrent",
            unsafe extern "C" fn(EglDisplay, EglSurface, EglSurface, EglContext) -> EglBoolean,
            missing
        );
        load_proc!(
            get_proc,
            self.api.query_string,
            "eglQueryString",
            unsafe extern "C" fn(EglDisplay, EglInt) -> *const c_char,
            missing
        );
        load_proc!(
            get_proc,
            self.api.create_image,
            "eglCreateImageKHR",
            unsafe extern "C" fn(
                EglDisplay,
                EglContext,
                EglEnum,
                *mut c_void,
                *const EglInt,
            ) -> EglImageKhr,
            missing
        );
        load_proc!(
            get_proc,
            self.api.destroy_image,
            "eglDestroyImageKHR",
            unsafe extern "C" fn(EglDisplay, EglImageKhr) -> EglBoolean,
            missing
        );
        load_proc!(
            get_proc,
            self.api.gen_textures,
            "glGenTextures",
            unsafe extern "C" fn(c_int, *mut c_uint),
            missing
        );
        load_proc!(
            get_proc,
            self.api.delete_textures,
            "glDeleteTextures",
            unsafe extern "C" fn(c_int, *const c_uint),
            missing
        );
        load_proc!(
            get_proc,
            self.api.bind_texture,
            "glBindTexture",
            unsafe extern "C" fn(c_uint, c_uint),
            missing
        );
        load_proc!(
            get_proc,
            self.api.tex_parameteri,
            "glTexParameteri",
            unsafe extern "C" fn(c_uint, c_uint, c_int),
            missing
        );
        load_proc!(
            get_proc,
            self.api.image_target_texture,
            "glEGLImageTargetTexture2DOES",
            unsafe extern "C" fn(c_uint, *mut c_void),
            missing
        );
        load_proc!(
            get_proc,
            self.api.get_error,
            "glGetError",
            unsafe extern "C" fn() -> c_uint,
            missing
        );
        load_proc!(
            get_proc,
            self.api.flush,
            "glFlush",
            unsafe extern "C" fn(),
            missing
        );
        load_proc!(
            get_proc,
            self.api.finish,
            "glFinish",
            unsafe extern "C" fn(),
            missing
        );
        load_opt_proc!(
            get_proc,
            self.api.create_sync,
            "eglCreateSyncKHR",
            unsafe extern "C" fn(EglDisplay, EglEnum, *const EglInt) -> EglSyncKhr
        );
        load_opt_proc!(
            get_proc,
            self.api.destroy_sync,
            "eglDestroySyncKHR",
            unsafe extern "C" fn(EglDisplay, EglSyncKhr) -> EglBoolean
        );
        load_opt_proc!(
            get_proc,
            self.api.wait_sync,
            "eglWaitSyncKHR",
            unsafe extern "C" fn(EglDisplay, EglSyncKhr, EglInt) -> EglInt
        );
        load_opt_proc!(
            get_proc,
            self.api.dup_fence_fd,
            "eglDupNativeFenceFDANDROID",
            unsafe extern "C" fn(EglDisplay, EglSyncKhr) -> EglInt
        );

        if missing {
            self.reason = "missing-procs";
            self.pending = false;
            return;
        }
        let (
            Some(current_display),
            Some(current_surface),
            Some(current_context),
            Some(query_string),
        ) = (
            self.api.current_display,
            self.api.current_surface,
            self.api.current_context,
            self.api.query_string,
        )
        else {
            self.reason = "missing-procs";
            self.pending = false;
            return;
        };
        unsafe {
            self.display = current_display();
            self.draw = current_surface(EGL_DRAW);
            self.read = current_surface(EGL_READ);
            self.context = current_context();
        }
        if self.display.is_null() || self.context.is_null() {
            self.reason = "no-egl-context";
            self.pending = false;
            return;
        }
        let exts = unsafe { query_string(self.display, EGL_EXTENSIONS) };
        if !has_ext(exts, "EGL_EXT_image_dma_buf_import") {
            self.reason = "missing-egl-dmabuf";
            self.pending = false;
            return;
        }
        self.has_native_fence = self.api.create_sync.is_some()
            && self.api.destroy_sync.is_some()
            && self.api.wait_sync.is_some()
            && self.api.dup_fence_fd.is_some()
            && has_ext(exts, "EGL_ANDROID_native_fence_sync")
            && has_ext(exts, "EGL_KHR_wait_sync");
        self.reason = "natives-missing";
        self.pending = true;
    }

    pub unsafe fn ensure(&mut self) -> bool {
        if self.ready {
            return true;
        }
        if !self.pending {
            return false;
        }
        let mut missing = false;
        load_android!(
            self.api.acquire,
            "shiraz_window_acquire_slot",
            unsafe extern "C" fn(*mut c_void, u64, u64, *mut ShirazWindowSlot) -> i32,
            missing
        );
        load_android!(
            self.api.nodata_reason,
            "shiraz_window_nodata_reason",
            unsafe extern "C" fn(*mut c_void) -> *const c_char,
            missing
        );
        load_android!(
            self.api.mark,
            "shiraz_window_mark_sampled",
            unsafe extern "C" fn(*mut c_void, u64, u32, u64, i32) -> i32,
            missing
        );
        load_android!(
            self.api.detach,
            "shiraz_window_consumer_detach",
            unsafe extern "C" fn(*mut c_void, u64) -> i32,
            missing
        );
        load_android!(
            self.api.abandoned,
            "shiraz_window_abandoned",
            unsafe extern "C" fn(*mut c_void) -> i32,
            missing
        );
        load_android!(
            self.api.export_buffer,
            "shiraz_hardware_buffer_export",
            unsafe extern "C" fn(*mut c_void, *mut u32, *mut u32) -> c_int,
            missing
        );
        load_android!(
            self.api.reads,
            "shiraz_cpu_pixel_reads_add",
            unsafe extern "C" fn(*const c_char, u64),
            missing
        );
        load_android!(
            self.api.count,
            "shiraz_zero_copy_count",
            unsafe extern "C" fn(*const c_char, u64),
            missing
        );
        load_android!(
            self.api.event,
            "shiraz_zero_copy_event",
            unsafe extern "C" fn(*const c_char, *mut c_void),
            missing
        );
        load_android!(
            self.api.mode,
            "shiraz_zero_copy_mode",
            unsafe extern "C" fn() -> i32,
            missing
        );
        load_android!(
            self.api.fatal,
            "shiraz_zero_copy_fatal",
            unsafe extern "C" fn(*const c_char),
            missing
        );
        load_android!(
            self.api.acquire_window,
            "ANativeWindow_acquire",
            unsafe extern "C" fn(*mut c_void),
            missing
        );
        load_android!(
            self.api.release_window,
            "ANativeWindow_release",
            unsafe extern "C" fn(*mut c_void),
            missing
        );
        if missing {
            return false;
        }
        self.pending = false;
        let Some(mode_fn) = self.api.mode else {
            self.reason = "natives-missing";
            return false;
        };
        if unsafe { mode_fn() } == 0 {
            self.reason = "env";
            return false;
        }
        let tok = TOKENS.fetch_add(1, Ordering::Relaxed) + 1;
        self.token = 0x5348_4952_4C00_0000u64 + tok;
        self.ready = true;
        self.reason = "ok";
        if std::env::var("SHIRAZ_TRACE_ZERO_COPY").as_deref() == Ok("1") {
            eprintln!(
                "SHIRAZ_EGL_ZERO_COPY consumer=ready display={:p} context={:p} fence={}",
                self.display,
                self.context,
                if self.has_native_fence { 1 } else { 0 }
            );
        }
        true
    }

    pub unsafe fn notify_unsupported_if_fatal(&self) {
        if self.reason == "env" || self.reason == "shutdown" || self.reason == "no-egl-context" {
            return;
        }
        let sym = unsafe { resolve_android_raw("shiraz_zero_copy_fatal") };
        if !sym.is_null() {
            let fatal: unsafe extern "C" fn(*const c_char) = unsafe { std::mem::transmute(sym) };
            if let Ok(cmsg) = CString::new(format!("consumer-{}", self.reason)) {
                unsafe { fatal(cmsg.as_ptr()) };
            }
        }
    }

    pub unsafe fn count_read(site: &str, bytes: u64) {
        let sym = unsafe { resolve_android_raw("shiraz_cpu_pixel_reads_add") };
        if !sym.is_null() {
            let reads: unsafe extern "C" fn(*const c_char, u64) =
                unsafe { std::mem::transmute(sym) };
            if let Ok(csite) = CString::new(site) {
                unsafe { reads(csite.as_ptr(), bytes) };
            }
        }
    }

    unsafe fn enter_context(&mut self) -> SavedEglContext {
        if !self.ready {
            return SavedEglContext {
                switched: false,
                display: std::ptr::null_mut(),
                draw: std::ptr::null_mut(),
                read: std::ptr::null_mut(),
                context: std::ptr::null_mut(),
                ok: true,
            };
        }
        let (
            Some(current_context),
            Some(current_display),
            Some(current_surface),
            Some(make_current),
        ) = (
            self.api.current_context,
            self.api.current_display,
            self.api.current_surface,
            self.api.make_current,
        )
        else {
            return SavedEglContext {
                switched: false,
                display: std::ptr::null_mut(),
                draw: std::ptr::null_mut(),
                read: std::ptr::null_mut(),
                context: std::ptr::null_mut(),
                ok: false,
            };
        };
        let current = unsafe { current_context() };
        if current == self.context {
            return SavedEglContext {
                switched: false,
                display: std::ptr::null_mut(),
                draw: std::ptr::null_mut(),
                read: std::ptr::null_mut(),
                context: std::ptr::null_mut(),
                ok: true,
            };
        }
        let prev_display = unsafe { current_display() };
        let prev_draw = unsafe { current_surface(EGL_DRAW) };
        let prev_read = unsafe { current_surface(EGL_READ) };
        let ok = unsafe { make_current(self.display, self.draw, self.read, self.context) != 0 };
        if ok && !self.logged_restore {
            self.logged_restore = true;
            if std::env::var("SHIRAZ_TRACE_ZERO_COPY").as_deref() == Ok("1") {
                eprintln!("SHIRAZ_EGL_ZERO_COPY consumer-context-restored");
            }
        }
        SavedEglContext {
            switched: ok,
            display: prev_display,
            draw: prev_draw,
            read: prev_read,
            context: current,
            ok,
        }
    }

    unsafe fn leave_context(&self, saved: SavedEglContext) {
        if !saved.switched {
            return;
        }
        let Some(make_current) = self.api.make_current else {
            return;
        };
        unsafe {
            if !saved.display.is_null() {
                make_current(saved.display, saved.draw, saved.read, saved.context);
            } else {
                make_current(
                    self.display,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                );
            }
        }
    }

    unsafe fn destroy_entry(&self, entry: &mut Entry) {
        if entry.texture != 0 {
            if let Some(del) = self.api.delete_textures {
                unsafe { del(1, &entry.texture) };
            }
            entry.texture = 0;
        }
        if !entry.image.is_null() {
            if let Some(destroy) = self.api.destroy_image {
                unsafe { destroy(self.display, entry.image) };
            }
            entry.image = std::ptr::null_mut();
        }
    }

    pub unsafe fn drain_releases(&mut self) {
        if !self.ready {
            return;
        }
        if self.sampled_this_frame.is_empty() && self.retire_after_flush.is_empty() {
            return;
        }
        let saved = unsafe { self.enter_context() };
        if !self.sampled_this_frame.is_empty() {
            let mut base_fence_fd: i32 = -1;
            if self.has_native_fence
                && let (Some(create_sync), Some(flush), Some(dup_fence_fd), Some(destroy_sync)) = (
                    self.api.create_sync,
                    self.api.flush,
                    self.api.dup_fence_fd,
                    self.api.destroy_sync,
                )
            {
                let sync = unsafe {
                    create_sync(
                        self.display,
                        EGL_SYNC_NATIVE_FENCE_ANDROID,
                        std::ptr::null(),
                    )
                };
                if !sync.is_null() {
                    unsafe { flush() };
                    base_fence_fd = unsafe { dup_fence_fd(self.display, sync) };
                    unsafe { destroy_sync(self.display, sync) };
                }
            }
            if base_fence_fd < 0
                && let Some(finish) = self.api.finish
            {
                unsafe { finish() };
            }
            if let Some(mark) = self.api.mark {
                let token = self.token;
                for s in self.sampled_this_frame.drain(..) {
                    let slot_fence = if base_fence_fd >= 0 {
                        unsafe { libc::fcntl(base_fence_fd, libc::F_DUPFD_CLOEXEC, 0) }
                    } else {
                        -1
                    };
                    unsafe {
                        mark(
                            s.window as *mut c_void,
                            token,
                            s.index,
                            s.generation,
                            slot_fence,
                        )
                    };
                }
            } else {
                self.sampled_this_frame.clear();
            }
            if base_fence_fd >= 0 {
                unsafe { libc::close(base_fence_fd) };
            }
        }
        let mut to_destroy = std::mem::take(&mut self.retire_after_flush);
        for entry in &mut to_destroy {
            unsafe { self.destroy_entry(entry) };
        }
        unsafe { self.leave_context(saved) };
    }

    unsafe fn retire_abandoned(&mut self) {
        if !self.ready || self.windows.is_empty() {
            return;
        }
        let Some(abandoned_fn) = self.api.abandoned else {
            return;
        };
        let gone: Vec<usize> = self
            .windows
            .iter()
            .copied()
            .filter(|&w| unsafe { abandoned_fn(w as *mut c_void) != 0 })
            .collect();
        if gone.is_empty() {
            return;
        }
        for w in &gone {
            let keys: Vec<(usize, u32)> = self
                .cache
                .keys()
                .copied()
                .filter(|&(cw, _)| cw == *w)
                .collect();
            for k in keys {
                if let Some(entry) = self.cache.remove(&k) {
                    self.retire_after_flush.push(entry);
                }
            }
        }
        unsafe { self.drain_releases() };
        for w in gone {
            let still_used = self.cache.keys().any(|&(cw, _)| cw == w);
            if !still_used
                && self.windows.remove(&w)
                && let Some(rel) = self.api.release_window
            {
                unsafe { rel(w as *mut c_void) };
            }
        }
    }

    pub unsafe fn prepare(&mut self) {
        if !self.ready {
            return;
        }
        if !self.sampled_this_frame.is_empty() {
            unsafe { self.drain_releases() };
        }
        unsafe { self.retire_abandoned() };
        self.frame_serial += 1;
    }

    pub unsafe fn present(&mut self) {
        unsafe { self.drain_releases() };
    }

    pub unsafe fn shutdown(&mut self) {
        if !self.ready {
            return;
        }
        unsafe { self.drain_releases() };
        let saved = unsafe { self.enter_context() };
        if let Some(finish) = self.api.finish {
            unsafe { finish() };
        }
        if let Some(detach) = self.api.detach {
            for &w in &self.windows {
                unsafe { detach(w as *mut c_void, self.token) };
            }
        }
        let mut cache = std::mem::take(&mut self.cache);
        for entry in cache.values_mut() {
            unsafe { self.destroy_entry(entry) };
        }
        unsafe { self.leave_context(saved) };
        if let Some(rel) = self.api.release_window {
            for w in std::mem::take(&mut self.windows) {
                unsafe { rel(w as *mut c_void) };
            }
        }
        self.ready = false;
        self.reason = "shutdown";
    }

    unsafe fn log_fallback(&mut self, window: *mut c_void, reason: &str) {
        if let Some(count) = self.api.count
            && let Ok(cname) = CString::new("consumer_fallbacks")
        {
            unsafe { count(cname.as_ptr(), 1) };
        }
        if let Some(ev) = self.api.event
            && let Ok(cname) = CString::new("consumer_fallback")
        {
            unsafe { ev(cname.as_ptr(), window) };
        }
        if self.logged.insert((window as usize, reason.to_string())) {
            eprintln!("SHIRAZ_EGL_ZERO_COPY consumer-fallback window={window:p} reason={reason}");
        }
        if !reason.starts_with("nodata-")
            && let Some(fatal) = self.api.fatal
            && let Ok(cmsg) = CString::new(format!("consumer-{reason}"))
        {
            unsafe { fatal(cmsg.as_ptr()) };
        }
    }

    /// Acquire the newest DMABUF slot of `window`, import it as a cached
    /// `EGLImageKHR` -> `GL_TEXTURE_2D`, GPU-wait on its sync_file fence,
    /// and return the GL texture ready for sampling on SDL's GL context.
    pub unsafe fn acquire_and_import(
        &mut self,
        window: *mut c_void,
    ) -> Option<(ImportedWindow, SavedEglContext)> {
        if window.is_null() || !unsafe { self.ensure() } {
            return None;
        }
        let saved = unsafe { self.enter_context() };
        if !saved.ok {
            unsafe { self.log_fallback(window, "context-switch-failed") };
            return None;
        }
        let (
            Some(acquire),
            Some(nodata_reason),
            Some(export_buffer),
            Some(create_image),
            Some(destroy_image),
            Some(gen_textures),
            Some(delete_textures),
            Some(bind_texture),
            Some(tex_parameteri),
            Some(image_target_texture),
            Some(get_error),
        ) = (
            self.api.acquire,
            self.api.nodata_reason,
            self.api.export_buffer,
            self.api.create_image,
            self.api.destroy_image,
            self.api.gen_textures,
            self.api.delete_textures,
            self.api.bind_texture,
            self.api.tex_parameteri,
            self.api.image_target_texture,
            self.api.get_error,
        )
        else {
            unsafe {
                self.log_fallback(window, "missing-procs");
                self.leave_context(saved);
            }
            return None;
        };
        let mut slot = ShirazWindowSlot {
            fence_fd: -1,
            ..Default::default()
        };
        let res = unsafe { acquire(window, self.token, self.frame_serial, &mut slot) };
        if res != 0 {
            let reason = if res == -libc::ENODATA {
                let p = unsafe { nodata_reason(window) };
                if p.is_null() {
                    "nodata-unknown"
                } else {
                    unsafe { CStr::from_ptr(p) }
                        .to_str()
                        .unwrap_or("nodata-unknown")
                }
            } else if res == -libc::EBUSY {
                "busy"
            } else if res == -libc::EPIPE {
                "abandoned"
            } else if res == -libc::EINPROGRESS {
                "inprogress"
            } else {
                "acquire-failed"
            };
            unsafe {
                self.log_fallback(window, reason);
                self.leave_context(saved);
            }
            return None;
        }

        let mut fence_fd = slot.fence_fd;
        slot.fence_fd = -1;
        let win_key = window as usize;
        self.sampled_this_frame.push(Sampled {
            window: win_key,
            index: slot.index,
            generation: slot.generation,
        });
        if self.windows.insert(win_key)
            && let Some(acq) = self.api.acquire_window
        {
            unsafe { acq(window) };
        }

        let key = (win_key, slot.index);
        if let Some(existing) = self.cache.get(&key)
            && existing.generation != slot.generation
            && let Some(old) = self.cache.remove(&key)
        {
            self.retire_after_flush.push(old);
        }

        if !self.cache.contains_key(&key) {
            let mut fourcc: u32 = 0;
            let mut pitch: u32 = 0;
            let dma_fd = unsafe { export_buffer(slot.buffer, &mut fourcc, &mut pitch) };
            if dma_fd < 0 {
                if fence_fd >= 0 {
                    unsafe { libc::close(fence_fd) };
                }
                unsafe {
                    self.log_fallback(window, "export-failed");
                    self.leave_context(saved);
                }
                return None;
            }
            let attribs = [
                EGL_WIDTH,
                slot.width,
                EGL_HEIGHT,
                slot.height,
                EGL_LINUX_DRM_FOURCC_EXT,
                fourcc as EglInt,
                EGL_DMA_BUF_PLANE0_FD_EXT,
                dma_fd,
                EGL_DMA_BUF_PLANE0_OFFSET_EXT,
                0,
                EGL_DMA_BUF_PLANE0_PITCH_EXT,
                pitch as EglInt,
                EGL_NONE,
            ];
            let image = unsafe {
                create_image(
                    self.display,
                    std::ptr::null_mut(),
                    EGL_LINUX_DMA_BUF_EXT,
                    std::ptr::null_mut(),
                    attribs.as_ptr(),
                )
            };
            unsafe { libc::close(dma_fd) };
            if image.is_null() {
                if fence_fd >= 0 {
                    unsafe { libc::close(fence_fd) };
                }
                unsafe {
                    self.log_fallback(window, "image-failed");
                    self.leave_context(saved);
                }
                return None;
            }
            let mut tex: c_uint = 0;
            unsafe {
                gen_textures(1, &mut tex);
                bind_texture(GL_TEXTURE_2D, tex);
            }
            let mut cleared = false;
            for _ in 0..16 {
                if unsafe { get_error() } == 0 {
                    cleared = true;
                    break;
                }
            }
            if cleared {
                unsafe { image_target_texture(GL_TEXTURE_2D, image) };
            }
            if !cleared || unsafe { get_error() } != 0 || tex == 0 {
                unsafe {
                    bind_texture(GL_TEXTURE_2D, 0);
                    delete_textures(1, &tex);
                    destroy_image(self.display, image);
                    if fence_fd >= 0 {
                        libc::close(fence_fd);
                    }
                    self.log_fallback(window, "target-failed");
                    self.leave_context(saved);
                }
                return None;
            }
            unsafe {
                tex_parameteri(GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
                tex_parameteri(GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
                tex_parameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_S, GL_CLAMP_TO_EDGE);
                tex_parameteri(GL_TEXTURE_2D, GL_TEXTURE_WRAP_T, GL_CLAMP_TO_EDGE);
                bind_texture(GL_TEXTURE_2D, 0);
            }
            self.cache.insert(
                key,
                Entry {
                    generation: slot.generation,
                    image,
                    texture: tex,
                },
            );
        }

        if fence_fd >= 0 {
            let mut waited_gpu = false;
            if self.has_native_fence
                && let (Some(create_sync), Some(wait_sync), Some(destroy_sync)) = (
                    self.api.create_sync,
                    self.api.wait_sync,
                    self.api.destroy_sync,
                )
            {
                let attribs = [EGL_SYNC_NATIVE_FENCE_FD_ANDROID, fence_fd, EGL_NONE];
                let sync = unsafe {
                    create_sync(
                        self.display,
                        EGL_SYNC_NATIVE_FENCE_ANDROID,
                        attribs.as_ptr(),
                    )
                };
                if !sync.is_null() {
                    fence_fd = -1; // EGL owns fence_fd on success.
                    unsafe {
                        wait_sync(self.display, sync, 0);
                        destroy_sync(self.display, sync);
                    }
                    if let Some(count) = self.api.count
                        && let Ok(cname) = CString::new("consumer_waits_gpu")
                    {
                        unsafe { count(cname.as_ptr(), 1) };
                    }
                    waited_gpu = true;
                }
            }
            if !waited_gpu && fence_fd >= 0 {
                let mut pf = libc::pollfd {
                    fd: fence_fd,
                    events: libc::POLLIN,
                    revents: 0,
                };
                loop {
                    let rc = unsafe { libc::poll(&mut pf, 1, 1000) };
                    if rc >= 0
                        || std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR)
                    {
                        break;
                    }
                }
                unsafe { libc::close(fence_fd) };
                if let Some(count) = self.api.count
                    && let Ok(cname) = CString::new("consumer_waits_cpu")
                {
                    unsafe { count(cname.as_ptr(), 1) };
                }
            }
        }

        if let Some(count) = self.api.count
            && let Ok(cname) = CString::new("gpu_draws")
        {
            unsafe { count(cname.as_ptr(), 1) };
        }

        let entry = self.cache.get(&key)?;
        let nz = NonZeroU32::new(entry.texture)?;
        Some((
            ImportedWindow {
                texture: glow::NativeTexture(nz),
                bottom_up: (slot.flags & SHIRAZ_SLOT_BOTTOM_UP) != 0,
            },
            saved,
        ))
    }

    pub unsafe fn finish_import(&self, saved: SavedEglContext) {
        unsafe { self.leave_context(saved) };
    }
}
