// SPDX-License-Identifier: GPL-3.0-only
//! Pure-Rust `libshiraz-gpu.so` implementation powered by our vendored fork of
//! `skia-rs` (Copyright (c) 2026 Joseph R. Quinn, MIT OR Apache-2.0 — see
//! `LICENSES/SKIA-RS-NOTICE.txt`), our native OpenGL/GLES 2D GPU executor
//! (`skia_rs_gpu::OpenGL2DRenderer` with GPU color filters, Stencil-Then-Cover,
//! and hardware stencil path clipping), and Linux GBM/DMA-BUF zero-copy window
//! compositing.

#[cfg(target_os = "linux")]
mod dmabuf;
mod gpu_clock;
mod jni_helpers;

use jni_sys::{
    JNIEnv, jboolean, jclass, jfloat, jfloatArray, jint, jintArray, jlong, jobjectArray, jstring,
    jweak,
};
use skia_rs_canvas::{Canvas, ClipOp, PixelBuffer, SaveLayerRec};
use skia_rs_codec::{Image, ImageInfo as CodecImageInfo};
use skia_rs_core::{AlphaType, Color, Color4f, ColorType, IRect, ImageInfo, Matrix, Point, Rect};
use skia_rs_gpu::{
    GlColorFilter, GlPaintFill, GlRenderTarget, GlScissorRect, OpenGL2DRenderer, TessQuality,
};
use skia_rs_paint::{
    BlendMode, ColorFilter, ColorFilterRef, ColorMatrixFilter, ImageShader, LinearGradient,
    LocalMatrixShader, Paint, RadialGradient, SamplingOptions, ShaderRef, StrokeCap, StrokeJoin,
    Style, TileMode,
};
use skia_rs_path::{FillType, Path, PathBuilder, PathElement, PathOp, make_dash, op as path_op};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{c_char, c_int, c_void};
use std::mem::ManuallyDrop;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicI64, Ordering},
};

pub type GetProcFn = unsafe extern "C" fn(*const c_char) -> *mut c_void;

const JNI_FALSE: jboolean = 0;
const JNI_TRUE: jboolean = 1;

static SEQUENCE: AtomicI64 = AtomicI64::new(1);
static RELEASES: Mutex<Vec<jlong>> = Mutex::new(Vec::new());

/// Simple BlendMode color filter implementing `skia_rs_paint::ColorFilter`.
#[derive(Debug, Clone)]
struct BlendColorFilter {
    color: Color4f,
    mode: BlendMode,
}

impl ColorFilter for BlendColorFilter {
    fn filter_color(&self, dst: Color4f) -> Color4f {
        self.mode.apply(self.color, dst)
    }
}

/// Recorded hardware stencil clip entry so `restore()` can cleanly replay
/// outer stencil clips when nested path clips pop.
#[derive(Clone)]
struct StencilClipEntry {
    path: Path,
    matrix: Matrix,
    difference: bool,
}

struct SurfaceState {
    // Primary GPU texture + lazily created FBO & stencil renderbuffer.
    target: GlRenderTarget,
    width: i32,
    height: i32,
    // Lightweight matrix/clip tracker (`Canvas::new_null` = 0 bytes CPU pixel RAM!).
    tracker: Canvas<'static>,
    // Lazily allocated CPU fallback overlay (ONLY allocated if an exotic CPU-only
    // effect like ColorMatrixFilter / saveLayer / ImageShader is actually used!).
    cpu_canvas: Option<ManuallyDrop<Canvas<'static>>>,
    cpu_buf_ptr: *mut PixelBuffer,
    raster_dirty: bool,
    // Current paint & GPU fast-path state.
    paint: Paint,
    gpu_fill: Option<GlPaintFill>,
    gpu_color_filter: GlColorFilter,
    gpu_shadow: Option<(f32, f32, Color4f)>,
    paint_gpu_capable: bool,
    cpu_fb_reason: &'static str,
    bytes: usize,
    simple_paint_valid: bool,
    paint_values: [i32; 12],
    paint_scalars: [f32; 6],
    // Hardware stencil clip stack (replayed on restore if nested).
    stencil_clips: Vec<StencilClipEntry>,
    stencil_clip_active: bool,
    layer_depth: usize,
    // Saved `(stencil_clips.len(), layer_depth)` per `save()`/`layer()`.
    save_stack_markers: Vec<(usize, usize)>,
    backing: jweak,
    written: bool,
    used: u64,
}

impl SurfaceState {
    fn new(
        gl: &OpenGL2DRenderer,
        width: i32,
        height: i32,
        initial_argb: Option<&[i32]>,
        backing: jweak,
    ) -> Result<Self, String> {
        // Read-only bitmaps (initial_argb.is_some()) skip eager FBO/stencil creation!
        let mut target = unsafe { gl.create_target(width, height, initial_argb.is_none())? };
        if let Some(argb) = initial_argb {
            let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];
            argb_unpremul_to_rgba_premul(argb, &mut rgba);
            unsafe { gl.upload_target_rgba(&target, &rgba) };
            target
                .opaque
                .set(argb.iter().all(|&p| (p as u32) >> 24 == 0xff));
        } else if let Ok(fbo) = unsafe { gl.ensure_fbo(&mut target, false) } {
            unsafe { gl.clear(Some(fbo), width, height, 0) };
        }
        let bytes = (width as usize) * (height as usize) * 4;
        Ok(Self {
            target,
            width,
            height,
            tracker: Canvas::new_null(width, height),
            cpu_canvas: None,
            cpu_buf_ptr: std::ptr::null_mut(),
            raster_dirty: false,
            paint: Paint::new(),
            gpu_fill: Some(GlPaintFill::Solid(Color4f::new(0.0, 0.0, 0.0, 1.0))),
            gpu_color_filter: GlColorFilter::None,
            gpu_shadow: None,
            paint_gpu_capable: true,
            cpu_fb_reason: "none",
            bytes,
            simple_paint_valid: false,
            paint_values: [0; 12],
            paint_scalars: [0.0; 6],
            stencil_clips: Vec::new(),
            stencil_clip_active: false,
            layer_depth: 0,
            save_stack_markers: Vec::new(),
            backing,
            written: false,
            used: 0,
        })
    }

    #[inline]
    fn direct_gpu_fill(&self) -> Option<GlPaintFill> {
        if self.paint_gpu_capable && self.layer_depth == 0 {
            self.gpu_fill.clone()
        } else {
            None
        }
    }

    #[inline]
    fn current_scissor(&self) -> Option<GlScissorRect> {
        let clip = self.tracker.clip_bounds();
        let l = clip.left.floor().max(0.0) as i32;
        let t = clip.top.floor().max(0.0) as i32;
        let r = clip.right.ceil().min(self.width as f32) as i32;
        let b = clip.bottom.ceil().min(self.height as f32) as i32;
        if l == 0 && t == 0 && r == self.width && b == self.height {
            None
        } else {
            Some([l, t, r, b])
        }
    }

    fn begin_raster_overlay(&mut self) -> &mut Canvas<'static> {
        let was_dirty = self.raster_dirty;
        let mat = *self.tracker.total_matrix();
        let clip = self.tracker.clip_bounds();
        let width = self.width;
        let height = self.height;
        let buf_ptr = &mut self.cpu_buf_ptr;
        let c = self.cpu_canvas.get_or_insert_with(|| {
            let buf = Box::new(PixelBuffer::new(width, height));
            let ptr = Box::into_raw(buf);
            let mut canvas = Canvas::new_raster(unsafe { &mut *ptr });
            canvas.set_matrix(&mat);
            canvas.clip_rect(&clip, ClipOp::Intersect, true);
            *buf_ptr = ptr;
            ManuallyDrop::new(canvas)
        });
        if !was_dirty {
            if !(*buf_ptr).is_null() {
                let buf = unsafe { &mut **buf_ptr };
                buf.pixels.fill(0);
            }
            self.raster_dirty = true;
            c.restore_to_count(1);
            c.reset_matrix();
            c.save();
            c.clip_rect(&clip, ClipOp::Intersect, true);
            c.set_matrix(&mat);
        } else {
            c.set_matrix(&mat);
        }
        c
    }

    unsafe fn flush_raster_overlay(&mut self, gl: &mut OpenGL2DRenderer) {
        if !self.raster_dirty || self.cpu_buf_ptr.is_null() {
            return;
        }
        let Ok(fbo) = (unsafe { gl.ensure_fbo(&mut self.target, self.stencil_clip_active) }) else {
            self.raster_dirty = false;
            return;
        };
        let pixels = unsafe { &(*self.cpu_buf_ptr).pixels };
        if let Ok(tex) = unsafe { gl.upload_scratch_rgba(self.width, self.height, pixels) } {
            unsafe {
                gl.draw_texture_rect(
                    Some(fbo),
                    self.width,
                    self.height,
                    true,
                    tex,
                    [0.0, 0.0, self.width as f32, self.height as f32],
                    [0.0, 0.0, 1.0, 1.0],
                    &Matrix::IDENTITY,
                    false,
                    false,
                    1.0,
                    GlColorFilter::None,
                    BlendMode::SrcOver,
                    true,
                    None,
                    self.stencil_clip_active,
                );
            }
        }
        self.raster_dirty = false;
    }

    unsafe fn rebuild_stencil_clip(&mut self, gl: &OpenGL2DRenderer) {
        if self.stencil_clips.is_empty() {
            if self.stencil_clip_active {
                unsafe { gl.clear_stencil_clip(&self.target) };
                self.stencil_clip_active = false;
            }
            return;
        }
        unsafe { gl.clear_stencil_clip(&self.target) };
        let mut had = false;
        let clips = self.stencil_clips.clone();
        for entry in &clips {
            if unsafe {
                gl.apply_stencil_clip_path(
                    &mut self.target,
                    &entry.path,
                    &entry.matrix,
                    entry.difference,
                    had,
                )
            } {
                had = true;
            }
        }
        self.stencil_clip_active = had;
    }

    unsafe fn read_rgba(&mut self, gl: &mut OpenGL2DRenderer) -> Vec<u8> {
        unsafe {
            self.flush_raster_overlay(gl);
            gl.read_target_rgba(&mut self.target)
        }
    }
}

impl Drop for SurfaceState {
    fn drop(&mut self) {
        unsafe {
            if let Some(ref mut c) = self.cpu_canvas {
                ManuallyDrop::drop(c);
            }
            if !self.cpu_buf_ptr.is_null() {
                drop(Box::from_raw(self.cpu_buf_ptr));
                self.cpu_buf_ptr = std::ptr::null_mut();
            }
        }
    }
}

struct PerfStats {
    window_start: std::time::Instant,
    presents: u32,
    present_us_total: u64,
    gpu_rects: u32,
    gpu_paths: u32,
    gpu_images: u32,
    gpu_windows: u32,
    cpu_fallbacks: u32,
    raster_flushes: u32,
    read_rgbas: u32,
    layers: u32,
    creates: u32,
    clips: u32,
    last_fb_reason: &'static str,
}

impl Default for PerfStats {
    fn default() -> Self {
        Self {
            window_start: std::time::Instant::now(),
            presents: 0,
            present_us_total: 0,
            gpu_rects: 0,
            gpu_paths: 0,
            gpu_images: 0,
            gpu_windows: 0,
            cpu_fallbacks: 0,
            raster_flushes: 0,
            read_rgbas: 0,
            layers: 0,
            creates: 0,
            clips: 0,
            last_fb_reason: "none",
        }
    }
}

struct Engine {
    gl: Option<OpenGL2DRenderer>,
    surfaces: HashMap<jlong, SurfaceState>,
    displayed: jlong,
    revision: u64,
    bytes: usize,
    serial: u64,
    owner_env: *mut JNIEnv,
    perf: PerfStats,
    clock: gpu_clock::ClockBoost,
    #[cfg(target_os = "linux")]
    dmabuf: dmabuf::DmaBufConsumer,
}

impl Default for Engine {
    fn default() -> Self {
        Self {
            gl: None,
            surfaces: HashMap::new(),
            displayed: 0,
            revision: 0,
            bytes: 0,
            serial: 0,
            owner_env: std::ptr::null_mut(),
            perf: PerfStats::default(),
            clock: gpu_clock::ClockBoost::new(),
            #[cfg(target_os = "linux")]
            dmabuf: dmabuf::DmaBufConsumer::default(),
        }
    }
}

thread_local! {
    static ENGINE: RefCell<Engine> = RefCell::new(Engine::default());
    static JNI_NS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    static JNI_CALLS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static PERF_ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

fn perf_on() -> bool {
    PERF_ON.with(|c| {
        if let Some(v) = c.get() {
            return v;
        }
        let v = std::env::var_os("SHIRAZ_GPU_PERF").is_some()
            || std::path::Path::new("/tmp/shiraz-gpu-perf").exists();
        c.set(Some(v));
        v
    })
}

impl Engine {
    fn collect(&mut self) {
        let pending: Vec<jlong> = {
            let mut guard = RELEASES.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *guard)
        };
        let env = self.owner_env;
        for h in pending {
            if let Some(mut s) = self.surfaces.remove(&h) {
                self.bytes = self.bytes.saturating_sub(s.bytes);
                if !s.backing.is_null() && !env.is_null() {
                    unsafe { jni_helpers::delete_weak_global_ref(env, s.backing) };
                    s.backing = std::ptr::null_mut();
                }
                if let Some(gl) = self.gl.as_ref() {
                    let target = unsafe { std::ptr::read(&s.target) };
                    unsafe { gl.destroy_target(target) };
                }
                if self.displayed == h {
                    self.displayed = 0;
                }
            }
        }
    }

    fn surface_mut(&mut self, h: jlong) -> Result<&mut SurfaceState, String> {
        self.serial += 1;
        let serial = self.serial;
        let s = self
            .surfaces
            .get_mut(&h)
            .ok_or_else(|| "GPU surface is stale or used from another thread".to_string())?;
        s.used = serial;
        Ok(s)
    }

    fn allocate(
        &mut self,
        w: i32,
        h: i32,
        initial_argb: Option<&[i32]>,
        backing: jweak,
    ) -> Result<jlong, String> {
        self.collect();
        if self.gl.is_none()
            || w <= 0
            || h <= 0
            || w > 8192
            || h > 8192
            || (w as i64) * (h as i64) > 32 * 1024 * 1024
        {
            return Err("GPU surface dimensions/context".into());
        }
        let bytes = (w as usize) * (h as usize) * 4;
        while self.bytes + bytes > 256 * 1024 * 1024 || self.surfaces.len() >= 4096 {
            let oldest_id = self
                .surfaces
                .iter()
                .filter(|&(&id, s)| !s.written && id != self.displayed)
                .min_by_key(|(_, s)| s.used)
                .map(|(&id, _)| id);
            let Some(id) = oldest_id else {
                return Err("GPU render-target budget exceeded".into());
            };
            if let Some(mut old) = self.surfaces.remove(&id) {
                self.bytes = self.bytes.saturating_sub(old.bytes);
                if !old.backing.is_null() && !self.owner_env.is_null() {
                    unsafe { jni_helpers::delete_weak_global_ref(self.owner_env, old.backing) };
                    old.backing = std::ptr::null_mut();
                }
                if let Some(gl) = self.gl.as_ref() {
                    let target = unsafe { std::ptr::read(&old.target) };
                    unsafe { gl.destroy_target(target) };
                }
            }
        }
        let gl = self.gl.as_ref().ok_or("No GL context")?;
        let state = SurfaceState::new(gl, w, h, initial_argb, backing)?;
        let id = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        self.surfaces.insert(id, state);
        self.bytes += bytes;
        Ok(id)
    }
}

#[inline]
fn argb_to_color(c: i32) -> Color {
    Color(c as u32)
}

#[inline]
fn argb_unpremul_to_rgba_premul(src: &[i32], dst: &mut [u8]) {
    for (&px, chunk) in src.iter().zip(dst.as_chunks_mut::<4>().0.iter_mut()) {
        let u = px as u32;
        let a = (u >> 24) & 0xff;
        let r = (u >> 16) & 0xff;
        let g = (u >> 8) & 0xff;
        let b = u & 0xff;
        if a == 255 {
            chunk[0] = r as u8;
            chunk[1] = g as u8;
            chunk[2] = b as u8;
            chunk[3] = 255;
        } else if a == 0 {
            chunk[0] = 0;
            chunk[1] = 0;
            chunk[2] = 0;
            chunk[3] = 0;
        } else {
            chunk[0] = ((r * a + 127) / 255) as u8;
            chunk[1] = ((g * a + 127) / 255) as u8;
            chunk[2] = ((b * a + 127) / 255) as u8;
            chunk[3] = a as u8;
        }
    }
}

#[inline]
fn rgba_premul_to_argb_unpremul(src: &[u8], dst: &mut [i32]) {
    for (chunk, out) in src.as_chunks::<4>().0.iter().zip(dst.iter_mut()) {
        let r = chunk[0] as u32;
        let g = chunk[1] as u32;
        let b = chunk[2] as u32;
        let a = chunk[3] as u32;
        if a == 0 {
            *out = 0;
        } else if a == 255 {
            *out = ((255u32 << 24) | (r << 16) | (g << 8) | b) as i32;
        } else {
            let ur = ((r * 255 + a / 2) / a).min(255);
            let ug = ((g * 255 + a / 2) / a).min(255);
            let ub = ((b * 255 + a / 2) / a).min(255);
            *out = ((a << 24) | (ur << 16) | (ug << 8) | ub) as i32;
        }
    }
}

fn make_matrix(v: &[f32; 9]) -> Matrix {
    Matrix { values: *v }
}

fn make_blend(mode: i32) -> Result<BlendMode, String> {
    match mode {
        0 => Ok(BlendMode::Clear),
        1 => Ok(BlendMode::Src),
        2 => Ok(BlendMode::Dst),
        3 => Ok(BlendMode::SrcOver),
        4 => Ok(BlendMode::DstOver),
        5 => Ok(BlendMode::SrcIn),
        6 => Ok(BlendMode::DstIn),
        7 => Ok(BlendMode::SrcOut),
        8 => Ok(BlendMode::DstOut),
        9 => Ok(BlendMode::SrcATop),
        10 => Ok(BlendMode::DstATop),
        11 => Ok(BlendMode::Xor),
        12 => Ok(BlendMode::Darken),
        13 => Ok(BlendMode::Lighten),
        14 => Ok(BlendMode::Modulate),
        15 => Ok(BlendMode::Screen),
        16 => Ok(BlendMode::Plus),
        17 => Ok(BlendMode::Overlay),
        18 => Ok(BlendMode::Multiply),
        _ => Err("GPU blend mode".into()),
    }
}

fn blend_gpu_supported(mode: BlendMode) -> bool {
    matches!(
        mode,
        BlendMode::Clear
            | BlendMode::Src
            | BlendMode::Dst
            | BlendMode::SrcOver
            | BlendMode::DstOver
            | BlendMode::SrcIn
            | BlendMode::DstIn
            | BlendMode::SrcOut
            | BlendMode::DstOut
            | BlendMode::SrcATop
            | BlendMode::DstATop
            | BlendMode::Xor
            | BlendMode::Plus
            | BlendMode::Modulate
            | BlendMode::Screen
    )
}

fn make_tile_mode(mode: i32) -> Result<TileMode, String> {
    match mode {
        0 => Ok(TileMode::Clamp),
        1 => Ok(TileMode::Repeat),
        2 => Ok(TileMode::Mirror),
        _ => Err("GPU tile mode".into()),
    }
}

fn decode_path(commands: &[f32], fill: i32) -> Result<Path, String> {
    let fill_type = match fill {
        0 => FillType::Winding,
        1 => FillType::EvenOdd,
        2 => FillType::InverseWinding,
        3 => FillType::InverseEvenOdd,
        _ => return Err("GPU fill type".into()),
    };
    let mut b = PathBuilder::new();
    b.fill_type(fill_type);
    let mut i = 0usize;
    while i < commands.len() {
        let op = commands[i] as i32;
        i += 1;
        let n = match op {
            1 | 2 => 2,
            3 => 6,
            4 => 0,
            _ => return Err("GPU path encoding".into()),
        };
        if i + n > commands.len() {
            return Err("GPU path encoding".into());
        }
        match op {
            1 => {
                b.move_to(commands[i], commands[i + 1]);
            }
            2 => {
                b.line_to(commands[i], commands[i + 1]);
            }
            3 => {
                b.cubic_to(
                    commands[i],
                    commands[i + 1],
                    commands[i + 2],
                    commands[i + 3],
                    commands[i + 4],
                    commands[i + 5],
                );
            }
            4 => {
                b.close();
            }
            _ => unreachable!(),
        }
        i += n;
    }
    Ok(b.build())
}

fn decode_gpu_shadow(radius: f32, dx: f32, dy: f32, argb: i32) -> Option<(f32, f32, Color4f)> {
    if !radius.is_finite() || radius <= 0.0 || !dx.is_finite() || !dy.is_finite() {
        return None;
    }
    let color = Color4f::from(argb_to_color(argb));
    if color.a <= 0.0 {
        return None;
    }
    Some((dx, dy, color))
}

fn shadow_pass_params(
    shadow: Option<(f32, f32, Color4f)>,
    base_mat: &Matrix,
    base_paint: &Paint,
) -> Option<(Matrix, Paint, GlPaintFill)> {
    let (dx, dy, color) = shadow?;
    if color.a <= 0.0 || !dx.is_finite() || !dy.is_finite() {
        return None;
    }
    let shadow_mat = base_mat.concat(&Matrix::translate(dx, dy));
    let mut shadow_paint = base_paint.clone();
    shadow_paint.set_color(color);
    shadow_paint.set_blend_mode(BlendMode::SrcOver);
    shadow_paint.set_shader(None);
    shadow_paint.set_color_filter(None);
    Some((shadow_mat, shadow_paint, GlPaintFill::Solid(color)))
}

#[allow(clippy::too_many_arguments)]
unsafe fn draw_gl_shape(
    gl_ref: &mut OpenGL2DRenderer,
    target: &mut GlRenderTarget,
    kind: jint,
    rect: Rect,
    rx: f32,
    ry: f32,
    mat: &Matrix,
    paint: &Paint,
    fill: &GlPaintFill,
    cf: GlColorFilter,
    scissor: Option<GlScissorRect>,
    stencil: bool,
) -> Result<(), String> {
    match kind {
        0 => unsafe { gl_ref.draw_rect(target, rect, mat, paint, fill, cf, scissor, stencil) },
        1 => unsafe {
            gl_ref.draw_rrect(target, rect, rx, ry, mat, paint, fill, cf, scissor, stencil)
        },
        2 => unsafe { gl_ref.draw_oval(target, rect, mat, paint, fill, cf, scissor, stencil) },
        _ => return Err("GPU shape kind".into()),
    }
    Ok(())
}

fn fit_viewport(app_w: i32, app_h: i32, win_w: i32, win_h: i32) -> [f32; 4] {
    if app_w <= 0 || app_h <= 0 || win_w <= 0 || win_h <= 0 {
        return [0.0, 0.0, win_w as f32, win_h as f32];
    }
    let scale = (win_w as f64 / app_w as f64).min(win_h as f64 / app_h as f64);
    let w = (app_w as f64 * scale) as f32;
    let h = (app_h as f64 * scale) as f32;
    let x = ((win_w as f64 - w as f64) / 2.0).floor() as f32;
    let y = ((win_h as f64 - h as f64) / 2.0).floor() as f32;
    [x, y, x + w.floor(), y + h.floor()]
}

// =============================================================================
// C++ ABI symbols called by `libshiraz-jni.so` (`presentation.cpp`)
// =============================================================================

/// # Safety
/// Must be called on the render thread with a current OpenGL/GLES context and a valid
/// `get_proc` symbol loader (or `None`).
#[unsafe(export_name = "_ZN6shiraz14gpu_initializeEPFPvPKcE")]
pub unsafe extern "C" fn gpu_initialize(get_proc: Option<GetProcFn>) -> bool {
    if let Ok(mode) = std::env::var("SHIRAZ_CANVAS") {
        if mode == "software" {
            return false;
        }
        if mode != "auto" && mode != "gpu" {
            eprintln!("SHIRAZ_CANVAS must be auto, gpu, or software");
            return false;
        }
    }
    let Some(gp) = get_proc else {
        eprintln!("SHIRAZ_CANVAS_FALLBACK reason=missing-get-proc");
        return false;
    };
    ENGINE.with(|cell| {
        let mut eng = cell.borrow_mut();
        match unsafe { OpenGL2DRenderer::from_c_get_proc(gp) } {
            Ok(gl) => {
                let is_es = gl.is_es();
                match unsafe { gl.create_target(8, 8, true) } {
                    Ok(probe) => unsafe { gl.destroy_target(probe) },
                    Err(err) => {
                        eprintln!("SHIRAZ_CANVAS_FALLBACK reason=render-target err={err}");
                        return false;
                    }
                }
                eng.gl = Some(gl);
                eprintln!(
                    "SHIRAZ_CANVAS backend=skia-rs-opengl2d gpu=1 gles={} antialias=coverage",
                    if is_es { 1 } else { 0 }
                );
                #[cfg(target_os = "linux")]
                unsafe {
                    eng.dmabuf.initialize(Some(gp));
                }
                true
            }
            Err(err) => {
                eprintln!("SHIRAZ_CANVAS_FALLBACK reason=skia-rs-opengl-init err={err}");
                false
            }
        }
    })
}

/// # Safety
/// Must be called on the render thread while the initialized GL context is still current.
#[unsafe(export_name = "_ZN6shiraz12gpu_shutdownEv")]
pub unsafe extern "C" fn gpu_shutdown() {
    ENGINE.with(|cell| {
        let mut eng = cell.borrow_mut();
        eng.clock.restore();
        #[cfg(target_os = "linux")]
        unsafe {
            eng.dmabuf.shutdown();
        }
        eng.collect();
        let env = eng.owner_env;
        let pending = if !env.is_null() {
            let p = unsafe { jni_helpers::exception_occurred(env) };
            if !p.is_null() {
                unsafe { jni_helpers::exception_clear(env) };
            }
            p
        } else {
            std::ptr::null_mut()
        };

        let mut gl = eng.gl.take();
        let mut surfaces = std::mem::take(&mut eng.surfaces);
        for (_, mut s) in surfaces.drain() {
            if !s.backing.is_null() && !env.is_null() {
                let arr = unsafe { jni_helpers::new_local_ref(env, s.backing) } as jintArray;
                if !arr.is_null() && s.written {
                    let count = (s.width as usize) * (s.height as usize);
                    let mut data = vec![0i32; count];
                    #[cfg(target_os = "linux")]
                    unsafe {
                        dmabuf::DmaBufConsumer::count_read("gpu-read", (count * 4) as u64);
                    }
                    if let Some(gl_ref) = gl.as_mut() {
                        let rgba = unsafe { s.read_rgba(gl_ref) };
                        rgba_premul_to_argb_unpremul(&rgba, &mut data);
                    }
                    unsafe { jni_helpers::set_int_array_region(env, arr, &data) };
                }
                if !arr.is_null() {
                    unsafe { jni_helpers::delete_local_ref(env, arr as _) };
                }
                unsafe { jni_helpers::delete_weak_global_ref(env, s.backing) };
                s.backing = std::ptr::null_mut();
            }
            if let Some(gl_ref) = gl.as_ref() {
                let target = unsafe { std::ptr::read(&s.target) };
                unsafe { gl_ref.destroy_target(target) };
            }
        }
        eng.bytes = 0;
        eng.displayed = 0;
        if let Some(mut gl_ref) = gl {
            unsafe { gl_ref.shutdown() };
        }
        if !pending.is_null() && !env.is_null() {
            unsafe {
                jni_helpers::throw_obj(env, pending);
                jni_helpers::delete_local_ref(env, pending as _);
            }
        }
    });
}

/// # Safety
/// Must be called on the render thread with the initialized GL context current.
#[unsafe(export_name = "_ZN6shiraz11gpu_prepareEv")]
pub unsafe extern "C" fn gpu_prepare() {
    ENGINE.with(|cell| {
        let mut eng = cell.borrow_mut();
        if let Some(gl) = eng.gl.as_ref() {
            // Submit queued batches so DMABUF release fences cover every sampled draw.
            unsafe { gl.flush_batch() };
        }
        #[cfg(target_os = "linux")]
        unsafe {
            eng.dmabuf.prepare();
        }
    });
}

/// # Safety
/// Safe to call from any thread via the C++ ABI symbol.
#[unsafe(export_name = "_ZN6shiraz12gpu_revisionEv")]
pub unsafe extern "C" fn gpu_revision() -> u64 {
    ENGINE.with(|cell| cell.borrow().revision)
}

/// # Safety
/// Must be called on the render thread.
#[unsafe(export_name = "_ZN6shiraz18gpu_software_frameEv")]
pub unsafe extern "C" fn gpu_software_frame() {
    ENGINE.with(|cell| {
        let mut eng = cell.borrow_mut();
        eng.displayed = 0;
        eng.revision += 1;
    });
}

/// # Safety
/// Must be called on the render thread with the initialized GL context current.
/// When non-null, `pixels` must point to at least `app_w * app_h` readable `u32` pixels.
#[unsafe(export_name = "_ZN6shiraz11gpu_presentEiiPKjii")]
pub unsafe extern "C" fn gpu_present(
    w: c_int,
    h: c_int,
    pixels: *const u32,
    sw: c_int,
    sh: c_int,
) -> bool {
    ENGINE.with(|cell| {
        let mut eng = cell.borrow_mut();
        if eng.gl.is_none() || w <= 0 || h <= 0 {
            return false;
        }
        let t0 = std::time::Instant::now();
        let displayed = eng.displayed;
        let Some(mut gl) = eng.gl.take() else {
            return false;
        };
        unsafe { gl.clear(None, w, h, 0xff00_0000) };

        let mut did_flush = false;
        let ok = if displayed != 0 {
            if let Some(s) = eng.surfaces.get_mut(&displayed) {
                did_flush = s.raster_dirty;
                unsafe { s.flush_raster_overlay(&mut gl) };
                let dst = fit_viewport(s.width, s.height, w, h);
                let nearest = (dst[2] - dst[0]) as i32 == s.width
                    && (dst[3] - dst[1]) as i32 == s.height;
                unsafe {
                    gl.draw_texture_rect(
                        None,
                        w,
                        h,
                        false,
                        s.target.tex,
                        dst,
                        [0.0, 0.0, 1.0, 1.0],
                        &Matrix::IDENTITY,
                        false,
                        false,
                        1.0,
                        GlColorFilter::None,
                        BlendMode::Src,
                        nearest,
                        None,
                        false,
                    );
                }
                true
            } else {
                false
            }
        } else if !pixels.is_null() && sw > 0 && sh > 0 {
            let bytes = unsafe {
                std::slice::from_raw_parts(pixels.cast::<u8>(), (sw as usize) * (sh as usize) * 4)
            };
            let dst = fit_viewport(sw, sh, w, h);
            let nearest = (dst[2] - dst[0]) as i32 == sw && (dst[3] - dst[1]) as i32 == sh;
            if let Ok(tex) = unsafe { gl.upload_scratch_rgba(sw, sh, bytes) } {
                unsafe {
                    gl.draw_texture_rect(
                        None,
                        w,
                        h,
                        false,
                        tex,
                        dst,
                        [0.0, 0.0, 1.0, 1.0],
                        &Matrix::IDENTITY,
                        true,
                        true,
                        1.0,
                        GlColorFilter::None,
                        BlendMode::Src,
                        nearest,
                        None,
                        false,
                    );
                }
                true
            } else {
                false
            }
        } else {
            true
        };

        unsafe { gl.flush() };
        eng.gl = Some(gl);
        #[cfg(target_os = "linux")]
        unsafe {
            eng.dmabuf.present();
        }
        if did_flush {
            eng.perf.raster_flushes += 1;
        }
        eng.perf.presents += 1;
        eng.clock.on_present();
        eng.perf.present_us_total += t0.elapsed().as_micros() as u64;
        let elapsed_s = eng.perf.window_start.elapsed().as_secs_f64();
        if elapsed_s >= 2.0 {
            if perf_on() {
                let p = &mut eng.perf;
                let fps = p.presents as f64 / elapsed_s;
                let avg_present_ms = if p.presents > 0 {
                    (p.present_us_total as f64 / p.presents as f64) / 1000.0
                } else {
                    0.0
                };
                let jni_ms = JNI_NS.with(|c| c.replace(0)) as f64 / 1e6;
                let jni_calls = JNI_CALLS.with(|c| c.replace(0));
                eprintln!(
                    "SHIRAZ_GPU_PERF jni_ms={jni_ms:.1} jni_calls={jni_calls} fps={fps:.1} presents={} avg_present_ms={avg_present_ms:.2} rect={} path={} img={} win={} clip={} layer={} cpu_fb={}({}) flush={} read={} create={}",
                    p.presents,
                    p.gpu_rects,
                    p.gpu_paths,
                    p.gpu_images,
                    p.gpu_windows,
                    p.clips,
                    p.layers,
                    p.cpu_fallbacks,
                    p.last_fb_reason,
                    p.raster_flushes,
                    p.read_rgbas,
                    p.creates
                );
            }
            eng.perf = PerfStats::default();
        }
        ok
    })
}

// =============================================================================
// JNI exports (`Java_shiraz_runtime_NativeGpu_*`)
// =============================================================================

fn run_jni<R>(env: *mut JNIEnv, default: R, f: impl FnOnce() -> Result<R, String>) -> R {
    let t0 = if perf_on() {
        Some(std::time::Instant::now())
    } else {
        None
    };
    let out = f();
    if let Some(t0) = t0 {
        JNI_NS.with(|c| c.set(c.get() + t0.elapsed().as_nanos() as u64));
        JNI_CALLS.with(|c| c.set(c.get() + 1));
    }
    match out {
        Ok(v) => v,
        Err(msg) => {
            unsafe { jni_helpers::fail(env, &msg) };
            default
        }
    }
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_available(
    _env: *mut JNIEnv,
    _cls: jclass,
) -> jboolean {
    ENGINE.with(|cell| {
        if cell.borrow().gl.is_some() {
            JNI_TRUE
        } else {
            JNI_FALSE
        }
    })
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_valid(
    _env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
) -> jboolean {
    ENGINE.with(|cell| {
        if cell.borrow().surfaces.contains_key(&h) {
            JNI_TRUE
        } else {
            JNI_FALSE
        }
    })
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_create(
    env: *mut JNIEnv,
    _cls: jclass,
    w: jint,
    h: jint,
    pixels: jintArray,
) -> jlong {
    run_jni(env, 0, || {
        if w <= 0 || h <= 0 || w > 8192 || h > 8192 || (w as i64) * (h as i64) > 32 * 1024 * 1024 {
            return Err("GPU dimensions".into());
        }
        let data = if !pixels.is_null() {
            Some(unsafe { jni_helpers::ints(env, pixels, Some((w as usize) * (h as usize)))? })
        } else {
            None
        };
        let backing = if !pixels.is_null() {
            unsafe { jni_helpers::new_weak_global_ref(env, pixels as _) }
        } else {
            std::ptr::null_mut()
        };
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            eng.owner_env = env;
            eng.perf.creates += 1;
            match eng.allocate(w, h, data.as_deref(), backing) {
                Ok(id) => Ok(id),
                Err(err) => {
                    if !backing.is_null() {
                        unsafe { jni_helpers::delete_weak_global_ref(env, backing) };
                    }
                    Err(err)
                }
            }
        })
    })
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_release(
    _env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
) {
    RELEASES.lock().unwrap_or_else(|e| e.into_inner()).push(h);
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_begin(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
) {
    run_jni(env, (), || {
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let gl = eng.gl.take();
            let res = (|| -> Result<(), String> {
                let s = eng.surface_mut(h)?;
                s.written = true;
                s.tracker.restore_to_count(1);
                s.tracker.reset_matrix();
                s.tracker.save();
                if s.stencil_clip_active {
                    if let Some(gl_ref) = gl.as_ref() {
                        unsafe { gl_ref.clear_stencil_clip(&s.target) };
                    }
                    s.stencil_clip_active = false;
                }
                s.stencil_clips.clear();
                s.layer_depth = 0;
                s.save_stack_markers.clear();
                s.save_stack_markers.push((0, 0));
                Ok(())
            })();
            eng.gl = gl;
            res
        })
    });
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_read(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
    array: jintArray,
) {
    run_jni(env, (), || {
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let mut gl = eng.gl.take();
            let result = (|| -> Result<(), String> {
                let s = eng.surface_mut(h)?;
                let count = (s.width as usize) * (s.height as usize);
                if array.is_null() || unsafe { jni_helpers::array_len(env, array as _)? } != count {
                    return Err("GPU read size".into());
                }
                #[cfg(target_os = "linux")]
                unsafe {
                    dmabuf::DmaBufConsumer::count_read("gpu-read", (count * 4) as u64);
                }
                let gl_ref = gl.as_mut().ok_or("No GL context")?;
                let rgba = unsafe { s.read_rgba(gl_ref) };
                eng.perf.read_rgbas += 1;
                let mut data = vec![0i32; count];
                rgba_premul_to_argb_unpremul(&rgba, &mut data);
                unsafe { jni_helpers::set_int_array_region(env, array, &data) };
                Ok(())
            })();
            eng.gl = gl;
            result
        })
    });
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_clear(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
    color: jint,
) {
    run_jni(env, (), || {
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let gl = eng.gl.take();
            let res = (|| -> Result<(), String> {
                let s = eng.surface_mut(h)?;
                s.written = true;
                s.tracker.restore_to_count(1);
                s.tracker.reset_matrix();
                s.stencil_clips.clear();
                s.stencil_clip_active = false;
                s.layer_depth = 0;
                s.save_stack_markers.clear();
                s.raster_dirty = false;
                if let Some(gl_ref) = gl.as_ref() {
                    let fbo = unsafe { gl_ref.ensure_fbo(&mut s.target, false)? };
                    unsafe { gl_ref.clear(Some(fbo), s.width, s.height, color as u32) };
                }
                Ok(())
            })();
            eng.gl = gl;
            res
        })
    });
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_copyInto(
    env: *mut JNIEnv,
    _cls: jclass,
    src: jlong,
    dst: jlong,
) {
    run_jni(env, (), || {
        if src == dst {
            return Ok(());
        }
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let mut gl = eng.gl.take();
            let res = (|| -> Result<(), String> {
                let gl_ref = gl.as_mut().ok_or("No GL context")?;
                let (src_tex, sw, sh) = {
                    let s = eng.surface_mut(src)?;
                    unsafe { s.flush_raster_overlay(gl_ref) };
                    (s.target.tex, s.width, s.height)
                };
                let d = eng.surface_mut(dst)?;
                d.written = true;
                d.raster_dirty = false;
                d.tracker.restore_to_count(1);
                d.tracker.reset_matrix();
                d.stencil_clips.clear();
                d.stencil_clip_active = false;
                let dst_fbo = unsafe { gl_ref.ensure_fbo(&mut d.target, false)? };
                unsafe {
                    gl_ref.draw_texture_rect(
                        Some(dst_fbo),
                        d.width,
                        d.height,
                        true,
                        src_tex,
                        [0.0, 0.0, sw as f32, sh as f32],
                        [0.0, 0.0, 1.0, 1.0],
                        &Matrix::IDENTITY,
                        false,
                        false,
                        1.0,
                        GlColorFilter::None,
                        BlendMode::Src,
                        true,
                        None,
                        false,
                    );
                }
                Ok(())
            })();
            eng.gl = gl;
            res
        })
    });
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_post(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
) {
    run_jni(env, (), || {
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let _ = eng.surface_mut(h)?;
            eng.displayed = h;
            eng.revision += 1;
            Ok(())
        })
    });
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_save(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
) {
    run_jni(env, (), || {
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let s = eng.surface_mut(h)?;
            s.save_stack_markers
                .push((s.stencil_clips.len(), s.layer_depth));
            s.tracker.save();
            if s.layer_depth > 0
                && let Some(c) = s.cpu_canvas.as_mut()
            {
                c.save();
            }
            Ok(())
        })
    });
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_restore(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
) {
    run_jni(env, (), || {
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let mut gl = eng.gl.take();
            let res = (|| -> Result<(), String> {
                let s = eng.surface_mut(h)?;
                let was_in_layer = s.layer_depth > 0;
                let prev_clip_len = s.stencil_clips.len();
                s.tracker.restore();
                if was_in_layer && let Some(c) = s.cpu_canvas.as_mut() {
                    c.restore();
                }
                if let Some((clip_len, ld)) = s.save_stack_markers.pop() {
                    s.stencil_clips.truncate(clip_len);
                    s.layer_depth = ld;
                }
                if was_in_layer
                    && s.layer_depth == 0
                    && let Some(gl_ref) = gl.as_mut()
                {
                    unsafe { s.flush_raster_overlay(gl_ref) };
                }
                if s.stencil_clips.len() != prev_clip_len
                    && let Some(gl_ref) = gl.as_ref()
                {
                    unsafe { s.rebuild_stencil_clip(gl_ref) };
                }
                Ok(())
            })();
            eng.gl = gl;
            res
        })
    });
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_matrix(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
    m: jfloatArray,
) {
    run_jni(env, (), || {
        let vals = unsafe { jni_helpers::fixed_floats::<9>(env, m)? };
        let next = make_matrix(&vals);
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let s = eng.surface_mut(h)?;
            if *s.tracker.total_matrix() != next {
                s.tracker.set_matrix(&next);
                if s.layer_depth > 0
                    && let Some(c) = s.cpu_canvas.as_mut()
                {
                    c.set_matrix(&next);
                }
            }
            Ok(())
        })
    });
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_layer(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
    b: jfloatArray,
) {
    run_jni(env, (), || {
        let bounds = if !b.is_null() {
            let v = unsafe { jni_helpers::floats(env, b, Some(4))? };
            Some(Rect::new(v[0], v[1], v[2], v[3]))
        } else {
            None
        };
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let s = eng.surface_mut(h)?;
            s.save_stack_markers
                .push((s.stencil_clips.len(), s.layer_depth));
            s.tracker.save();
            s.layer_depth += 1;
            let paint = s.paint.clone();
            let c = s.begin_raster_overlay();
            let rec = SaveLayerRec {
                bounds: bounds.as_ref(),
                paint: Some(&paint),
                ..SaveLayerRec::default()
            };
            c.save_layer(&rec);
            Ok(())
        })
    });
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_pathOp(
    env: *mut JNIEnv,
    _cls: jclass,
    first: jfloatArray,
    first_fill: jint,
    second: jfloatArray,
    second_fill: jint,
    operation: jint,
) -> jfloatArray {
    run_jni(env, std::ptr::null_mut(), || {
        let op = match operation {
            0 => PathOp::Difference,
            1 => PathOp::Intersect,
            2 => PathOp::Union,
            3 => PathOp::Xor,
            4 => PathOp::ReverseDifference,
            _ => return Err("Path operation".into()),
        };
        let a = unsafe { jni_helpers::floats(env, first, None)? };
        let b = unsafe { jni_helpers::floats(env, second, None)? };
        if a.len() > 65536 || b.len() > 65536 {
            return Err("Path operation input limit".into());
        }
        let pa = decode_path(&a, first_fill)?;
        let pb = decode_path(&b, second_fill)?;
        let Some(out) = path_op(&pa, &pb, op) else {
            return Ok(std::ptr::null_mut());
        };
        let mut result = Vec::new();
        result.push(out.fill_type() as u8 as f32);
        let mut last = Point::new(0.0, 0.0);
        for elem in out.iter() {
            match elem {
                PathElement::Move(p) => {
                    result.extend_from_slice(&[1.0, p.x, p.y]);
                    last = p;
                }
                PathElement::Line(p) => {
                    result.extend_from_slice(&[2.0, p.x, p.y]);
                    last = p;
                }
                PathElement::Quad(c, p) => {
                    let c1x = last.x + (2.0 / 3.0) * (c.x - last.x);
                    let c1y = last.y + (2.0 / 3.0) * (c.y - last.y);
                    let c2x = p.x + (2.0 / 3.0) * (c.x - p.x);
                    let c2y = p.y + (2.0 / 3.0) * (c.y - p.y);
                    result.extend_from_slice(&[3.0, c1x, c1y, c2x, c2y, p.x, p.y]);
                    last = p;
                }
                PathElement::Cubic(c1, c2, p) => {
                    result.extend_from_slice(&[3.0, c1.x, c1.y, c2.x, c2.y, p.x, p.y]);
                    last = p;
                }
                PathElement::Close => {
                    result.push(4.0);
                }
                PathElement::Conic(_, _, _) => {
                    return Ok(std::ptr::null_mut());
                }
            }
            if result.len() > 65537 {
                return Ok(std::ptr::null_mut());
            }
        }
        Ok(unsafe { jni_helpers::new_float_array(env, &result) })
    })
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_shape(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
    kind: jint,
    l: jfloat,
    t: jfloat,
    r: jfloat,
    b: jfloat,
    rx: jfloat,
    ry: jfloat,
) {
    run_jni(env, (), || {
        for v in [l, t, r, b, rx, ry] {
            if !v.is_finite() {
                return Ok(());
            }
            if v.abs() > 10_000_000.0 {
                return Err("Path coordinate range".into());
            }
        }
        if l >= r || t >= b || (kind == 1 && (rx < 0.0 || ry < 0.0)) {
            return Ok(());
        }
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let mut gl = eng.gl.take();
            let res = (|| -> Result<(), String> {
                let s = eng.surface_mut(h)?;
                let rect = Rect::new(l, t, r, b);
                if let Some(fill) = s.direct_gpu_fill()
                    && let Some(gl_ref) = gl.as_mut()
                {
                    unsafe { s.flush_raster_overlay(gl_ref) };
                    let mat = *s.tracker.total_matrix();
                    let scissor = s.current_scissor();
                    let cf = s.gpu_color_filter;
                    let paint = s.paint.clone();
                    let stencil = s.stencil_clip_active;
                    if let Some((smat, spaint, sfill)) =
                        shadow_pass_params(s.gpu_shadow, &mat, &paint)
                    {
                        unsafe {
                            draw_gl_shape(
                                gl_ref,
                                &mut s.target,
                                kind,
                                rect,
                                rx,
                                ry,
                                &smat,
                                &spaint,
                                &sfill,
                                GlColorFilter::None,
                                scissor,
                                stencil,
                            )?;
                        }
                    }
                    unsafe {
                        draw_gl_shape(
                            gl_ref,
                            &mut s.target,
                            kind,
                            rect,
                            rx,
                            ry,
                            &mat,
                            &paint,
                            &fill,
                            cf,
                            scissor,
                            stencil,
                        )?;
                    }
                    s.written = true;
                    eng.perf.gpu_rects += 1;
                    return Ok(());
                }
                let paint = s.paint.clone();
                let shadow = s.gpu_shadow;
                let c = s.begin_raster_overlay();
                if let Some((dx, dy, scol)) = shadow
                    && scol.a > 0.0
                    && dx.is_finite()
                    && dy.is_finite()
                {
                    let mut spaint = paint.clone();
                    spaint.set_color(scol);
                    spaint.set_blend_mode(BlendMode::SrcOver);
                    spaint.set_shader(None);
                    spaint.set_color_filter(None);
                    c.save();
                    c.translate(dx, dy);
                    match kind {
                        0 => c.draw_rect(&rect, &spaint),
                        1 => c.draw_round_rect(&rect, rx.max(0.0), ry.max(0.0), &spaint),
                        2 => c.draw_oval(&rect, &spaint),
                        _ => {
                            c.restore();
                            return Err("GPU shape kind".into());
                        }
                    }
                    c.restore();
                }
                match kind {
                    0 => c.draw_rect(&rect, &paint),
                    1 => c.draw_round_rect(&rect, rx.max(0.0), ry.max(0.0), &paint),
                    2 => c.draw_oval(&rect, &paint),
                    _ => return Err("GPU shape kind".into()),
                }
                s.written = true;
                let reason = s.cpu_fb_reason;
                eng.perf.cpu_fallbacks += 1;
                eng.perf.last_fb_reason = reason;
                Ok(())
            })();
            eng.gl = gl;
            res
        })
    });
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_clipRect(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
    l: jfloat,
    t: jfloat,
    r: jfloat,
    b: jfloat,
    difference: jboolean,
) -> jboolean {
    run_jni(env, JNI_FALSE, || {
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let gl = eng.gl.take();
            let res = (|| -> Result<jboolean, String> {
                let s = eng.surface_mut(h)?;
                let mut rect = Rect::new(l, t, r, b);
                if l.is_finite()
                    && t.is_finite()
                    && r.is_finite()
                    && b.is_finite()
                    && !(l < r && t < b)
                {
                    rect = Rect::EMPTY;
                }
                let op = if difference != 0 {
                    ClipOp::Difference
                } else {
                    ClipOp::Intersect
                };
                if difference == 0 {
                    s.tracker.clip_rect(&rect, ClipOp::Intersect, false);
                }
                if s.layer_depth > 0 {
                    if let Some(c) = s.cpu_canvas.as_mut() {
                        c.clip_rect(&rect, op, true);
                    }
                } else if difference != 0 {
                    // Difference rect clip handled directly in hardware stencil!
                    let mut pb = PathBuilder::new();
                    pb.add_rect(&rect);
                    let path = pb.build();
                    let mat = *s.tracker.total_matrix();
                    if let Some(gl_ref) = gl.as_ref() {
                        let had = s.stencil_clip_active;
                        if unsafe {
                            gl_ref.apply_stencil_clip_path(&mut s.target, &path, &mat, true, had)
                        } {
                            s.stencil_clips.push(StencilClipEntry {
                                path,
                                matrix: mat,
                                difference: true,
                            });
                            s.stencil_clip_active = true;
                        }
                    }
                }
                let empty = s.tracker.clip_bounds().is_empty();
                Ok(if empty { JNI_FALSE } else { JNI_TRUE })
            })();
            eng.gl = gl;
            res
        })
    })
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_path(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
    a: jfloatArray,
    fill: jint,
) {
    run_jni(env, (), || {
        let cmds = unsafe { jni_helpers::floats(env, a, None)? };
        let path = decode_path(&cmds, fill)?;
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let mut gl = eng.gl.take();
            let res = (|| -> Result<(), String> {
                let s = eng.surface_mut(h)?;
                if fill <= 1
                    && let Some(gpu_fill) = s.direct_gpu_fill()
                    && let Some(gl_ref) = gl.as_mut()
                {
                    unsafe { s.flush_raster_overlay(gl_ref) };
                    let mat = *s.tracker.total_matrix();
                    let scissor = s.current_scissor();
                    let cf = s.gpu_color_filter;
                    let paint = s.paint.clone();
                    let stencil = s.stencil_clip_active;
                    if let Some((smat, spaint, sfill)) =
                        shadow_pass_params(s.gpu_shadow, &mat, &paint)
                    {
                        unsafe {
                            gl_ref.draw_path(
                                &mut s.target,
                                &path,
                                &smat,
                                &spaint,
                                &sfill,
                                GlColorFilter::None,
                                scissor,
                                stencil,
                            );
                        }
                    }
                    unsafe {
                        gl_ref.draw_path(
                            &mut s.target,
                            &path,
                            &mat,
                            &paint,
                            &gpu_fill,
                            cf,
                            scissor,
                            stencil,
                        );
                    }
                    s.written = true;
                    eng.perf.gpu_paths += 1;
                    return Ok(());
                }
                let paint = s.paint.clone();
                let shadow = s.gpu_shadow;
                let c = s.begin_raster_overlay();
                if let Some((dx, dy, scol)) = shadow
                    && scol.a > 0.0
                    && dx.is_finite()
                    && dy.is_finite()
                {
                    let mut spaint = paint.clone();
                    spaint.set_color(scol);
                    spaint.set_blend_mode(BlendMode::SrcOver);
                    spaint.set_shader(None);
                    spaint.set_color_filter(None);
                    c.save();
                    c.translate(dx, dy);
                    c.draw_path(&path, &spaint);
                    c.restore();
                }
                c.draw_path(&path, &paint);
                s.written = true;
                let reason = s.cpu_fb_reason;
                eng.perf.cpu_fallbacks += 1;
                eng.perf.last_fb_reason = reason;
                Ok(())
            })();
            eng.gl = gl;
            res
        })
    });
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_clip(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
    a: jfloatArray,
    fill: jint,
    difference: jboolean,
) {
    run_jni(env, (), || {
        let cmds = unsafe { jni_helpers::floats(env, a, None)? };
        let path = decode_path(&cmds, fill)?;
        let op = if difference != 0 {
            ClipOp::Difference
        } else {
            ClipOp::Intersect
        };
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let gl = eng.gl.take();
            let res = (|| -> Result<(), String> {
                let s = eng.surface_mut(h)?;
                // Track only the fast axis-aligned bounds in `s.tracker` (O(1), 0 CPU raster!)
                // while the actual curved/rounded path clip runs in hardware GPU stencil.
                if difference == 0 {
                    let b = path.bounds();
                    s.tracker.clip_rect(&b, ClipOp::Intersect, false);
                }
                if s.layer_depth > 0 {
                    if let Some(c) = s.cpu_canvas.as_mut() {
                        c.clip_path(&path, op, true);
                    }
                } else if let Some(gl_ref) = gl.as_ref() {
                    // Hardware GPU stencil path clip — zero CPU fallback!
                    let mat = *s.tracker.total_matrix();
                    let had = s.stencil_clip_active;
                    if unsafe {
                        gl_ref.apply_stencil_clip_path(
                            &mut s.target,
                            &path,
                            &mat,
                            difference != 0,
                            had,
                        )
                    } {
                        s.stencil_clips.push(StencilClipEntry {
                            path,
                            matrix: mat,
                            difference: difference != 0,
                        });
                        s.stencil_clip_active = true;
                        eng.perf.clips += 1;
                    }
                }
                Ok(())
            })();
            eng.gl = gl;
            res
        })
    });
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_clipBounds(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
) -> jintArray {
    run_jni(env, std::ptr::null_mut(), || {
        let vals = ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let s = eng.surface_mut(h)?;
            let dev = s.tracker.clip_bounds();
            let local = if let Some(inv) = s.tracker.total_matrix().invert() {
                inv.map_rect(&dev)
            } else {
                dev
            };
            Ok::<[i32; 4], String>([
                local.left.floor() as i32,
                local.top.floor() as i32,
                local.right.ceil() as i32,
                local.bottom.ceil() as i32,
            ])
        })?;
        Ok(unsafe { jni_helpers::new_int_array(env, &vals) })
    })
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_image(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
    src: jlong,
    from: jfloatArray,
    to: jfloatArray,
    filter: jboolean,
) {
    run_jni(env, (), || {
        let a = unsafe { jni_helpers::fixed_floats::<4>(env, from)? };
        let b = unsafe { jni_helpers::fixed_floats::<4>(env, to)? };
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let mut gl = eng.gl.take();
            let res = (|| -> Result<(), String> {
                let gl_ref = gl.as_mut().ok_or("No GL context")?;
                let (src_tex, sw, sh, src_opaque) = {
                    let s = eng.surface_mut(src)?;
                    unsafe { s.flush_raster_overlay(gl_ref) };
                    (s.target.tex, s.width, s.height, s.target.opaque.get())
                };
                let can_direct = {
                    let dst = eng.surface_mut(h)?;
                    dst.paint_gpu_capable && dst.layer_depth == 0
                };
                if can_direct {
                    let dst = eng.surface_mut(h)?;
                    unsafe { dst.flush_raster_overlay(gl_ref) };
                    let stencil = dst.stencil_clip_active;
                    let dst_fbo = unsafe { gl_ref.ensure_fbo(&mut dst.target, stencil)? };
                    let mat = *dst.tracker.total_matrix();
                    let scissor = dst.current_scissor();
                    let alpha = dst.paint.color().a;
                    let cf = dst.gpu_color_filter;
                    let mut blend = dst.paint.blend_mode();
                    // Opaque bitmap at full alpha: replace instead of blend (no destination read).
                    if src_opaque
                        && alpha >= 0.999
                        && cf == GlColorFilter::None
                        && blend == BlendMode::SrcOver
                    {
                        blend = BlendMode::Src;
                    }
                    let uv = [
                        a[0] / sw as f32,
                        a[1] / sh as f32,
                        a[2] / sw as f32,
                        a[3] / sh as f32,
                    ];
                    if let Some((dx, dy, scol)) = dst.gpu_shadow
                        && scol.a > 0.0
                        && dx.is_finite()
                        && dy.is_finite()
                    {
                        let smat = mat.concat(&Matrix::translate(dx, dy));
                        unsafe {
                            gl_ref.draw_texture_rect(
                                Some(dst_fbo),
                                dst.width,
                                dst.height,
                                true,
                                src_tex,
                                b,
                                uv,
                                &smat,
                                false,
                                false,
                                scol.a,
                                GlColorFilter::SrcIn(scol),
                                BlendMode::SrcOver,
                                filter == 0,
                                scissor,
                                stencil,
                            );
                        }
                    }
                    unsafe {
                        gl_ref.draw_texture_rect(
                            Some(dst_fbo),
                            dst.width,
                            dst.height,
                            true,
                            src_tex,
                            b,
                            uv,
                            &mat,
                            false,
                            false,
                            alpha,
                            cf,
                            blend,
                            filter == 0,
                            scissor,
                            stencil,
                        );
                    }
                    dst.written = true;
                    eng.perf.gpu_images += 1;
                    return Ok(());
                }
                let src_pixels = {
                    let s = eng.surface_mut(src)?;
                    unsafe { s.read_rgba(gl_ref) }
                };
                eng.perf.read_rgbas += 1;
                eng.perf.cpu_fallbacks += 1;
                let info = CodecImageInfo::new(sw, sh, ColorType::Rgba8888, AlphaType::Premul);
                let img = Image::from_raster_data(&info, &src_pixels, (sw as usize) * 4)
                    .ok_or_else(|| "Image::from_raster_data failed".to_string())?;
                let dst = eng.surface_mut(h)?;
                let paint = dst.paint.clone();
                let c = dst.begin_raster_overlay();
                let src_rect = IRect::new(
                    a[0].floor() as i32,
                    a[1].floor() as i32,
                    a[2].ceil() as i32,
                    a[3].ceil() as i32,
                );
                let dst_rect = Rect::new(b[0], b[1], b[2], b[3]);
                c.draw_image_rect(&img, Some(&src_rect), &dst_rect, Some(&paint));
                dst.written = true;
                Ok(())
            })();
            eng.gl = gl;
            res
        })
    });
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_color(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
    color: jint,
) {
    run_jni(env, (), || {
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let mut gl = eng.gl.take();
            let res = (|| -> Result<(), String> {
                let s = eng.surface_mut(h)?;
                if s.layer_depth == 0
                    && let Some(gl_ref) = gl.as_mut()
                {
                    unsafe { s.flush_raster_overlay(gl_ref) };
                    let scissor = s.current_scissor();
                    let fill = GlPaintFill::Solid(Color4f::from(argb_to_color(color)));
                    let rect = Rect::new(0.0, 0.0, s.width as f32, s.height as f32);
                    let p = Paint::new();
                    let stencil = s.stencil_clip_active;
                    unsafe {
                        gl_ref.draw_rect(
                            &mut s.target,
                            rect,
                            &Matrix::IDENTITY,
                            &p,
                            &fill,
                            GlColorFilter::None,
                            scissor,
                            stencil,
                        );
                    }
                    s.written = true;
                    return Ok(());
                }
                let c = s.begin_raster_overlay();
                c.draw_color(argb_to_color(color), BlendMode::SrcOver);
                s.written = true;
                Ok(())
            })();
            eng.gl = gl;
            res
        })
    });
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_paint(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
    transform: jfloatArray,
    iv: jintArray,
    fv: jfloatArray,
    cm: jfloatArray,
    image: jlong,
    sm: jfloatArray,
    colors: jintArray,
    positions: jfloatArray,
    points: jfloatArray,
    dash: jfloatArray,
) {
    run_jni(env, (), || {
        let i = unsafe { jni_helpers::fixed_ints::<12>(env, iv)? };
        let f = unsafe { jni_helpers::fixed_floats::<6>(env, fv)? };
        let next_matrix = make_matrix(&unsafe { jni_helpers::fixed_floats::<9>(env, transform)? });

        let simple = cm.is_null() && image == 0 && colors.is_null() && dash.is_null();

        let hit = ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let state = eng.surface_mut(h)?;
            if *state.tracker.total_matrix() != next_matrix {
                state.tracker.set_matrix(&next_matrix);
                if state.layer_depth > 0
                    && let Some(c) = state.cpu_canvas.as_mut()
                {
                    c.set_matrix(&next_matrix);
                }
            }
            Ok::<bool, String>(
                simple
                    && state.simple_paint_valid
                    && state.paint_values == i
                    && state.paint_scalars == f,
            )
        })?;
        if hit {
            return Ok(());
        }

        let mut p = Paint::new();
        let base_color = Color4f::from(argb_to_color(i[0]));
        p.set_color(base_color);
        p.set_style(match i[1] {
            0 => Style::Fill,
            1 => Style::Stroke,
            2 => Style::StrokeAndFill,
            _ => return Err("GPU paint enum".into()),
        });
        p.set_stroke_cap(match i[2] {
            0 => StrokeCap::Butt,
            1 => StrokeCap::Round,
            2 => StrokeCap::Square,
            _ => return Err("GPU paint enum".into()),
        });
        p.set_stroke_join(match i[3] {
            0 => StrokeJoin::Miter,
            1 => StrokeJoin::Round,
            2 => StrokeJoin::Bevel,
            _ => return Err("GPU paint enum".into()),
        });
        p.set_anti_alias(i[4] != 0);
        let blend = make_blend(i[5])?;
        p.set_blend_mode(blend);
        p.set_stroke_width(f[0]);
        p.set_stroke_miter(f[1]);

        let mut gpu_capable = blend_gpu_supported(blend);
        let mut fb_reason: &'static str = if gpu_capable { "none" } else { "blend" };
        let mut gpu_fill: Option<GlPaintFill> = Some(GlPaintFill::Solid(base_color));
        let mut gpu_cf = GlColorFilter::None;

        if i[7] >= 0 {
            let cf_mode = make_blend(i[7])?;
            let cf_col = Color4f::from(argb_to_color(i[6]));
            let cf: ColorFilterRef = Arc::new(BlendColorFilter {
                color: cf_col,
                mode: cf_mode,
            });
            p.set_color_filter(Some(cf));
            // Execute common Material icon tint filters directly on the GPU!
            match cf_mode {
                BlendMode::SrcIn => gpu_cf = GlColorFilter::SrcIn(cf_col),
                BlendMode::SrcATop => gpu_cf = GlColorFilter::SrcATop(cf_col),
                BlendMode::Modulate => gpu_cf = GlColorFilter::Modulate(cf_col),
                BlendMode::SrcOver => gpu_cf = GlColorFilter::SrcOver(cf_col),
                _ => {
                    gpu_capable = false;
                    fb_reason = "cf-blend";
                }
            }
        } else if i[7] == -2 {
            let mut v = unsafe { jni_helpers::floats(env, cm, Some(20))? };
            for idx in [4, 9, 14, 19] {
                v[idx] /= 255.0;
            }
            let mut mat = [0.0f32; 20];
            mat.copy_from_slice(&v);
            p.set_color_filter(Some(Arc::new(ColorMatrixFilter::new(mat))));
            gpu_capable = false;
            fb_reason = "cf-matrix";
        }

        if !dash.is_null() {
            let v = unsafe { jni_helpers::floats(env, dash, None)? };
            if let Some(effect) = make_dash(v, f[2]) {
                p.set_path_effect(Some(effect));
            }
            gpu_capable = false;
            fb_reason = "dash";
        }

        if image != 0 || !colors.is_null() {
            let m = make_matrix(&unsafe { jni_helpers::fixed_floats::<9>(env, sm)? });
            let tx = make_tile_mode(i[8])?;
            let ty = make_tile_mode(i[9])?;
            if image != 0 {
                let (sw, sh, pixels) = ENGINE.with(|cell| {
                    let mut eng = cell.borrow_mut();
                    let mut gl = eng.gl.take();
                    let out = (|| -> Result<(i32, i32, Vec<u8>), String> {
                        let gl_ref = gl.as_mut().ok_or("No GL context")?;
                        let s = eng.surface_mut(image)?;
                        let px = unsafe { s.read_rgba(gl_ref) };
                        Ok((s.width, s.height, px))
                    })();
                    eng.gl = gl;
                    out
                })?;
                let info = ImageInfo::new(sw, sh, ColorType::Rgba8888, AlphaType::Premul)
                    .map_err(|e| format!("ImageInfo: {e:?}"))?;
                let sampling = if i[10] != 0 {
                    SamplingOptions::LINEAR
                } else {
                    SamplingOptions::NEAREST
                };
                let shader = ImageShader::with_pixels(Arc::new(pixels), info, tx, ty, sampling);
                let wrapped = LocalMatrixShader::new(Arc::new(shader) as ShaderRef, m);
                p.set_shader(Some(Arc::new(wrapped) as ShaderRef));
                gpu_capable = false;
                fb_reason = "img-shader";
                gpu_fill = None;
            } else {
                let c = unsafe { jni_helpers::ints(env, colors, None)? };
                let stops = unsafe { jni_helpers::floats(env, positions, Some(c.len()))? };
                let v = unsafe { jni_helpers::floats(env, points, None)? };
                let color4s: Vec<Color4f> = c
                    .iter()
                    .map(|&col| Color4f::from(argb_to_color(col)))
                    .collect();
                let inv_m = m.invert().unwrap_or(Matrix::IDENTITY);
                if v.len() == 3 {
                    if v[2] <= 0.0 {
                        return Err("GPU gradient radius".into());
                    }
                    if color4s.len() <= skia_rs_gpu::MAX_GRADIENT_STOPS {
                        gpu_fill = Some(GlPaintFill::RadialGradient {
                            center: [v[0], v[1]],
                            radius: v[2],
                            colors: color4s.clone(),
                            positions: stops.clone(),
                            tile_mode: tx,
                            inv_local_matrix: inv_m,
                        });
                    } else {
                        gpu_capable = false;
                        fb_reason = "grad-stops";
                        gpu_fill = None;
                    }
                    let grad =
                        RadialGradient::new(Point::new(v[0], v[1]), v[2], color4s, Some(stops), tx);
                    let wrapped = LocalMatrixShader::new(Arc::new(grad) as ShaderRef, m);
                    p.set_shader(Some(Arc::new(wrapped) as ShaderRef));
                } else if v.len() == 4 {
                    if color4s.len() <= skia_rs_gpu::MAX_GRADIENT_STOPS {
                        gpu_fill = Some(GlPaintFill::LinearGradient {
                            start: [v[0], v[1]],
                            end: [v[2], v[3]],
                            colors: color4s.clone(),
                            positions: stops.clone(),
                            tile_mode: tx,
                            inv_local_matrix: inv_m,
                        });
                    } else {
                        gpu_capable = false;
                        fb_reason = "grad-stops";
                        gpu_fill = None;
                    }
                    let grad = LinearGradient::new(
                        Point::new(v[0], v[1]),
                        Point::new(v[2], v[3]),
                        color4s,
                        Some(stops),
                        tx,
                    );
                    let wrapped = LocalMatrixShader::new(Arc::new(grad) as ShaderRef, m);
                    p.set_shader(Some(Arc::new(wrapped) as ShaderRef));
                } else {
                    return Err("GPU gradient geometry".into());
                }
            }
        }

        // Execute Paint.setShadowLayer directly on GPU (offset shadow pass)
        // instead of falling back to a 1080x2192 CPU Gaussian blur!
        let gpu_shadow = decode_gpu_shadow(f[3], f[4], f[5], i[11]);

        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let state = eng.surface_mut(h)?;
            state.paint = p;
            state.gpu_fill = gpu_fill;
            state.gpu_color_filter = gpu_cf;
            state.gpu_shadow = gpu_shadow;
            state.paint_gpu_capable = gpu_capable;
            state.cpu_fb_reason = fb_reason;
            state.simple_paint_valid = simple;
            if simple {
                state.paint_values = i;
                state.paint_scalars = f;
            }
            Ok(())
        })
    });
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_runtimeShader(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
    sksl: jstring,
    _sm: jfloatArray,
    _float_names: jobjectArray,
    _float_counts: jintArray,
    _float_values: jfloatArray,
    _int_names: jobjectArray,
    _int_counts: jintArray,
    _int_values: jintArray,
    _color_names: jobjectArray,
    _color_values: jintArray,
) {
    run_jni(env, (), || {
        if sksl.is_null() {
            return Ok(());
        }
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            if let Ok(state) = eng.surface_mut(h) {
                state.gpu_fill = None;
                state.paint_gpu_capable = false;
                state.cpu_fb_reason = "runtime-shader";
                state.simple_paint_valid = false;
            }
            Ok(())
        })
    });
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_shadow(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
    commands: jfloatArray,
    z: jfloat,
    opacity: jfloat,
) {
    run_jni(env, (), || {
        if !z.is_finite() || !opacity.is_finite() || z <= 0.0 || opacity <= 0.0 {
            return Ok(());
        }
        let cmds = unsafe { jni_helpers::floats(env, commands, None)? };
        let path = decode_path(&cmds, 0)?;
        if path.is_empty() {
            return Ok(());
        }
        let clamped_z = z.min(64.0);
        let clamped_opacity = opacity.clamp(0.0, 1.0);
        let dy = (clamped_z * 0.35).clamp(1.0, 12.0);
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let mut gl = eng.gl.take();
            let res = (|| -> Result<(), String> {
                let s = eng.surface_mut(h)?;
                if s.layer_depth == 0
                    && let Some(gl_ref) = gl.as_mut()
                {
                    unsafe { s.flush_raster_overlay(gl_ref) };
                    let base_mat = *s.tracker.total_matrix();
                    let scissor = s.current_scissor();
                    let stencil = s.stencil_clip_active;
                    // Fast 2-pass soft GPU shadow (ambient + offset key) — 0 CPU blur!
                    for (offset_y, a) in [
                        (0.0f32, 0.08 * clamped_opacity),
                        (dy, 0.14 * clamped_opacity),
                    ] {
                        let m = base_mat.concat(&Matrix::translate(0.0, offset_y));
                        let fill = GlPaintFill::Solid(Color4f::new(0.0, 0.0, 0.0, a));
                        unsafe {
                            gl_ref.draw_path_stencil_cover(
                                &mut s.target,
                                &path,
                                &m,
                                &fill,
                                GlColorFilter::None,
                                BlendMode::SrcOver,
                                scissor,
                                stencil,
                            );
                        }
                    }
                    s.written = true;
                    return Ok(());
                }
                Ok(())
            })();
            eng.gl = gl;
            res
        })
    });
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_ripple(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
    geometry: jfloatArray,
    color: jint,
    _sparkle: jint,
) {
    run_jni(env, (), || {
        let v = unsafe { jni_helpers::floats(env, geometry, Some(12))? };
        let cx = v[0];
        let cy = v[1];
        let radius = v[2].max(0.0);
        let progress = v[3].clamp(0.0, 1.0);
        if radius <= 0.0 || progress <= 0.0 {
            return Ok(());
        }
        let mut c = Color4f::from(argb_to_color(color));
        c.a *= progress;
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            let mut gl = eng.gl.take();
            let res = (|| -> Result<(), String> {
                let s = eng.surface_mut(h)?;
                if s.layer_depth == 0
                    && let Some(gl_ref) = gl.as_mut()
                {
                    unsafe { s.flush_raster_overlay(gl_ref) };
                    let stencil = s.stencil_clip_active;
                    let fbo = unsafe { gl_ref.ensure_fbo(&mut s.target, stencil)? };
                    let mesh = skia_rs_gpu::tessellate_circle(
                        Point::new(cx, cy),
                        radius,
                        TessQuality::HIGH,
                    );
                    let mat = *s.tracker.total_matrix();
                    let scissor = s.current_scissor();
                    let fill = GlPaintFill::Solid(c);
                    unsafe {
                        gl_ref.draw_mesh(
                            Some(fbo),
                            s.width,
                            s.height,
                            true,
                            &mesh,
                            &mat,
                            &fill,
                            GlColorFilter::None,
                            BlendMode::SrcOver,
                            scissor,
                            stencil,
                        );
                    }
                    s.written = true;
                    return Ok(());
                }
                let mut p = s.paint.clone();
                p.set_style(Style::Fill);
                p.set_anti_alias(true);
                p.set_color(c);
                let canvas = s.begin_raster_overlay();
                canvas.draw_circle(Point::new(cx, cy), radius, &p);
                s.written = true;
                Ok(())
            })();
            eng.gl = gl;
            res
        })
    });
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_windowSupported(
    _env: *mut JNIEnv,
    _cls: jclass,
) -> jboolean {
    #[cfg(target_os = "linux")]
    {
        ENGINE.with(|cell| {
            let mut eng = cell.borrow_mut();
            if eng.gl.is_none() || !unsafe { eng.dmabuf.ensure() } {
                if eng.gl.is_some() {
                    unsafe { eng.dmabuf.notify_unsupported_if_fatal() };
                }
                return JNI_FALSE;
            }
            JNI_TRUE
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        JNI_FALSE
    }
}

/// # Safety
/// JNI entry point invoked by the JVM with valid JNI references for this signature.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn Java_shiraz_runtime_NativeGpu_window(
    env: *mut JNIEnv,
    _cls: jclass,
    h: jlong,
    value: jlong,
    to: jfloatArray,
    opaque: jboolean,
) -> jboolean {
    #[cfg(target_os = "linux")]
    {
        run_jni(env, JNI_FALSE, || {
            let window = value as usize as *mut c_void;
            if window.is_null() {
                return Ok(JNI_FALSE);
            }
            let b = unsafe { jni_helpers::fixed_floats::<4>(env, to)? };
            ENGINE.with(|cell| {
                let mut eng = cell.borrow_mut();
                if eng.gl.is_none() {
                    return Ok(JNI_FALSE);
                }
                let Some((imported, saved)) = (unsafe { eng.dmabuf.acquire_and_import(window) })
                else {
                    return Ok(JNI_FALSE);
                };

                let Some(mut gl) = eng.gl.take() else {
                    unsafe { eng.dmabuf.finish_import(saved) };
                    return Ok(JNI_FALSE);
                };
                let draw_res = (|| -> Result<(), String> {
                    let s = eng.surface_mut(h)?;
                    unsafe { s.flush_raster_overlay(&mut gl) };
                    let stencil = s.stencil_clip_active;
                    let fbo = unsafe { gl.ensure_fbo(&mut s.target, stencil)? };
                    let mat = *s.tracker.total_matrix();
                    let scissor = s.current_scissor();
                    let uv = if imported.bottom_up {
                        [0.0, 1.0, 1.0, 0.0]
                    } else {
                        [0.0, 0.0, 1.0, 1.0]
                    };
                    unsafe {
                        gl.draw_texture_rect(
                            Some(fbo),
                            s.width,
                            s.height,
                            true,
                            imported.texture,
                            b,
                            uv,
                            &mat,
                            opaque != 0,
                            false,
                            1.0,
                            GlColorFilter::None,
                            if opaque != 0 {
                                BlendMode::Src
                            } else {
                                BlendMode::SrcOver
                            },
                            true,
                            scissor,
                            stencil,
                        );
                    }
                    s.written = true;
                    eng.perf.gpu_windows += 1;
                    Ok(())
                })();
                eng.gl = Some(gl);
                unsafe { eng.dmabuf.finish_import(saved) };
                draw_res?;
                Ok(JNI_TRUE)
            })
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (env, h, value, to, opaque);
        JNI_FALSE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiply_is_distinct_from_legacy_modulation() {
        assert_eq!(make_blend(14).unwrap(), BlendMode::Modulate);
        assert_eq!(make_blend(18).unwrap(), BlendMode::Multiply);
        assert!(make_blend(19).is_err());
    }

    #[test]
    fn decode_gpu_shadow_filters_invalid_and_invisible() {
        assert!(decode_gpu_shadow(0.0, 2.0, 3.0, 0x8000_0000u32 as i32).is_none());
        assert!(decode_gpu_shadow(-1.0, 2.0, 3.0, 0x8000_0000u32 as i32).is_none());
        assert!(decode_gpu_shadow(f32::NAN, 2.0, 3.0, 0x8000_0000u32 as i32).is_none());
        assert!(decode_gpu_shadow(4.0, f32::INFINITY, 3.0, 0x8000_0000u32 as i32).is_none());
        assert!(decode_gpu_shadow(4.0, 2.0, f32::NAN, 0x8000_0000u32 as i32).is_none());
        assert!(decode_gpu_shadow(4.0, 2.0, 3.0, 0x0000_0000).is_none());
    }

    #[test]
    fn decode_gpu_shadow_preserves_offset_and_color() {
        let shadow = decode_gpu_shadow(6.0, 3.5, -2.0, 0x8010_2030u32 as i32)
            .expect("valid shadow should decode");
        assert_eq!(shadow.0, 3.5);
        assert_eq!(shadow.1, -2.0);
        let expected = Color4f::from(argb_to_color(0x8010_2030u32 as i32));
        assert!((shadow.2.r - expected.r).abs() < 1e-6);
        assert!((shadow.2.g - expected.g).abs() < 1e-6);
        assert!((shadow.2.b - expected.b).abs() < 1e-6);
        assert!((shadow.2.a - expected.a).abs() < 1e-6);
    }

    #[test]
    fn shadow_pass_params_translates_matrix_and_overrides_paint() {
        let mut paint = Paint::new();
        paint.set_color(Color4f::new(1.0, 0.0, 0.0, 1.0));
        paint.set_blend_mode(BlendMode::Modulate);
        paint.set_style(Style::Stroke);
        paint.set_stroke_width(5.0);
        paint.set_color_filter(Some(Arc::new(BlendColorFilter {
            color: Color4f::new(0.0, 1.0, 0.0, 1.0),
            mode: BlendMode::SrcIn,
        })));
        let base_mat = Matrix::translate(10.0, 20.0);

        assert!(shadow_pass_params(None, &base_mat, &paint).is_none());
        assert!(
            shadow_pass_params(
                Some((4.0, 5.0, Color4f::new(0.0, 0.0, 0.0, 0.0))),
                &base_mat,
                &paint
            )
            .is_none()
        );

        let scol = Color4f::new(0.0, 0.0, 0.0, 0.5);
        let (smat, spaint, sfill) = shadow_pass_params(Some((4.0, 5.0, scol)), &base_mat, &paint)
            .expect("shadow pass params should be produced");
        let mapped = smat.map_point(Point::new(0.0, 0.0));
        assert!((mapped.x - 14.0).abs() < 1e-5);
        assert!((mapped.y - 25.0).abs() < 1e-5);
        assert_eq!(spaint.blend_mode(), BlendMode::SrcOver);
        assert_eq!(spaint.style(), Style::Stroke);
        assert_eq!(spaint.stroke_width(), 5.0);
        assert!(spaint.color_filter().is_none());
        assert!(spaint.shader().is_none());
        assert!((spaint.color().a - 0.5).abs() < 1e-6);
        assert!(matches!(sfill, GlPaintFill::Solid(c) if (c.a - 0.5).abs() < 1e-6));
    }

    #[test]
    fn runtime_shader_handles_null_pointers_without_panicking() {
        unsafe {
            Java_shiraz_runtime_NativeGpu_runtimeShader(
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            Java_shiraz_runtime_NativeGpu_runtimeShader(
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                999_999,
                std::ptr::dangling_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
        }
    }
}
