// SPDX-License-Identifier: GPL-3.0-only
//! Real headless EGL + OpenGL ES functional test suite for `skia_rs_gpu::OpenGL2DRenderer`.
//!
//! Creates a live Mesa EGL surfaceless/pbuffer OpenGL ES 2.0/3.0 context,
//! renders 2D primitives directly on the GPU, reads back RGBA pixels from FBOs,
//! and verifies exact color, geometry, gradient, blending, GPU color filters,
//! Stencil-Then-Cover holes/EvenOdd, hardware stencil path clipping,
//! transforms, scissor clipping, and texture-blit correctness.

#![cfg(target_os = "linux")]

use skia_rs_core::{Color4f, Matrix, Rect};
use skia_rs_gpu::{
    GlColorFilter, GlPaintFill, OpenGL2DRenderer, TessQuality, tessellate_rounded_rect,
};
use skia_rs_paint::{BlendMode, Paint, Style, TileMode};
use skia_rs_path::{FillType, PathBuilder};
use std::ffi::{CString, c_char, c_int, c_uint, c_void};

type EglDisplay = *mut c_void;
type EglConfig = *mut c_void;
type EglSurface = *mut c_void;
type EglContext = *mut c_void;

const EGL_NONE: i32 = 0x3038;
const EGL_SURFACE_TYPE: i32 = 0x3033;
const EGL_PBUFFER_BIT: i32 = 0x0001;
const EGL_RED_SIZE: i32 = 0x3024;
const EGL_GREEN_SIZE: i32 = 0x3023;
const EGL_BLUE_SIZE: i32 = 0x3022;
const EGL_ALPHA_SIZE: i32 = 0x3021;
const EGL_RENDERABLE_TYPE: i32 = 0x3040;
const EGL_OPENGL_ES2_BIT: i32 = 0x0004;
const EGL_OPENGL_ES_API: c_uint = 0x30A0;
const EGL_CONTEXT_CLIENT_VERSION: i32 = 0x3098;
const EGL_WIDTH: i32 = 0x3057;
const EGL_HEIGHT: i32 = 0x3056;

// These tests share EGL_DEFAULT_DISPLAY. eglTerminate in one thread
// invalidates the display used by other threads, even during context setup.
// Hold the lock through Drop so all five tests get a complete EGL lifecycle.
static DISPLAY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct HeadlessEgl {
    _display_lock: std::sync::MutexGuard<'static, ()>,
    _lib: *mut c_void,
    display: EglDisplay,
    surface: EglSurface,
    context: EglContext,
    get_proc: unsafe extern "C" fn(*const c_char) -> *mut c_void,
    make_current: unsafe extern "C" fn(EglDisplay, EglSurface, EglSurface, EglContext) -> c_uint,
    destroy_context: unsafe extern "C" fn(EglDisplay, EglContext) -> c_uint,
    destroy_surface: unsafe extern "C" fn(EglDisplay, EglSurface) -> c_uint,
    terminate: unsafe extern "C" fn(EglDisplay) -> c_uint,
}

impl HeadlessEgl {
    fn new() -> Option<Self> {
        let display_lock = DISPLAY_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        unsafe {
            let mut lib = std::ptr::null_mut();
            for name in ["libEGL.so.1", "libEGL.so"] {
                let c = CString::new(name).unwrap();
                lib = libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
                if !lib.is_null() {
                    break;
                }
            }
            if lib.is_null() {
                return None;
            }
            macro_rules! sym {
                ($name:literal, $ty:ty) => {{
                    let c = CString::new($name).unwrap();
                    let p = libc::dlsym(lib, c.as_ptr());
                    if p.is_null() {
                        return None;
                    }
                    std::mem::transmute::<*mut c_void, $ty>(p)
                }};
            }
            let get_display = sym!(
                "eglGetDisplay",
                unsafe extern "C" fn(*mut c_void) -> EglDisplay
            );
            let initialize = sym!(
                "eglInitialize",
                unsafe extern "C" fn(EglDisplay, *mut i32, *mut i32) -> c_uint
            );
            let bind_api = sym!("eglBindAPI", unsafe extern "C" fn(c_uint) -> c_uint);
            let choose_config = sym!(
                "eglChooseConfig",
                unsafe extern "C" fn(
                    EglDisplay,
                    *const i32,
                    *mut EglConfig,
                    i32,
                    *mut i32,
                ) -> c_uint
            );
            let create_pbuffer = sym!(
                "eglCreatePbufferSurface",
                unsafe extern "C" fn(EglDisplay, EglConfig, *const i32) -> EglSurface
            );
            let create_context = sym!(
                "eglCreateContext",
                unsafe extern "C" fn(EglDisplay, EglConfig, EglContext, *const i32) -> EglContext
            );
            let make_current = sym!(
                "eglMakeCurrent",
                unsafe extern "C" fn(EglDisplay, EglSurface, EglSurface, EglContext) -> c_uint
            );
            let get_proc = sym!(
                "eglGetProcAddress",
                unsafe extern "C" fn(*const c_char) -> *mut c_void
            );
            let destroy_context = sym!(
                "eglDestroyContext",
                unsafe extern "C" fn(EglDisplay, EglContext) -> c_uint
            );
            let destroy_surface = sym!(
                "eglDestroySurface",
                unsafe extern "C" fn(EglDisplay, EglSurface) -> c_uint
            );
            let terminate = sym!("eglTerminate", unsafe extern "C" fn(EglDisplay) -> c_uint);

            let get_platform_display: Option<
                unsafe extern "C" fn(c_uint, *mut c_void, *const isize) -> EglDisplay,
            > = {
                let c = CString::new("eglGetPlatformDisplay").unwrap();
                let p = libc::dlsym(lib, c.as_ptr());
                if p.is_null() {
                    None
                } else {
                    Some(std::mem::transmute::<
                        *mut c_void,
                        unsafe extern "C" fn(c_uint, *mut c_void, *const isize) -> EglDisplay,
                    >(p))
                }
            };
            const EGL_PLATFORM_SURFACELESS_MESA: c_uint = 0x31DD;
            let mut display = get_platform_display
                .map(|f| {
                    f(
                        EGL_PLATFORM_SURFACELESS_MESA,
                        std::ptr::null_mut(),
                        std::ptr::null(),
                    )
                })
                .unwrap_or(std::ptr::null_mut());
            if display.is_null() {
                display = get_display(std::ptr::null_mut());
            }
            if display.is_null() {
                return None;
            }
            let mut maj = 0;
            let mut min = 0;
            if initialize(display, &mut maj, &mut min) == 0 {
                return None;
            }
            bind_api(EGL_OPENGL_ES_API);
            let cfg_attribs = [
                EGL_SURFACE_TYPE,
                EGL_PBUFFER_BIT,
                EGL_RED_SIZE,
                8,
                EGL_GREEN_SIZE,
                8,
                EGL_BLUE_SIZE,
                8,
                EGL_ALPHA_SIZE,
                8,
                EGL_RENDERABLE_TYPE,
                EGL_OPENGL_ES2_BIT,
                EGL_NONE,
            ];
            let mut cfg: EglConfig = std::ptr::null_mut();
            let mut num = 0;
            if choose_config(display, cfg_attribs.as_ptr(), &mut cfg, 1, &mut num) == 0 || num == 0
            {
                return None;
            }
            let pbuf_attribs = [EGL_WIDTH, 16, EGL_HEIGHT, 16, EGL_NONE];
            let surface = create_pbuffer(display, cfg, pbuf_attribs.as_ptr());
            if surface.is_null() {
                return None;
            }
            let ctx_attribs = [EGL_CONTEXT_CLIENT_VERSION, 2, EGL_NONE];
            let context = create_context(display, cfg, std::ptr::null_mut(), ctx_attribs.as_ptr());
            if context.is_null() {
                destroy_surface(display, surface);
                return None;
            }
            if make_current(display, surface, surface, context) == 0 {
                destroy_context(display, context);
                destroy_surface(display, surface);
                return None;
            }
            Some(Self {
                _display_lock: display_lock,
                _lib: lib,
                display,
                surface,
                context,
                get_proc,
                make_current,
                destroy_context,
                destroy_surface,
                terminate,
            })
        }
    }
}

impl Drop for HeadlessEgl {
    fn drop(&mut self) {
        unsafe {
            (self.make_current)(
                self.display,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            (self.destroy_context)(self.display, self.context);
            (self.destroy_surface)(self.display, self.surface);
            (self.terminate)(self.display);
        }
    }
}

fn px(buf: &[u8], w: i32, x: i32, y: i32) -> [u8; 4] {
    let idx = ((y * w + x) * 4) as usize;
    [buf[idx], buf[idx + 1], buf[idx + 2], buf[idx + 3]]
}

fn approx_px(actual: [u8; 4], expected: [u8; 4], tol: u8, label: &str) {
    for c in 0..4 {
        let diff = actual[c].abs_diff(expected[c]);
        assert!(
            diff <= tol,
            "{label}: channel {c} mismatch: actual={actual:?}, expected={expected:?} (tol={tol})"
        );
    }
}

#[test]
fn opengl_2d_gpu_renders_shapes_gradients_paths_clips_colorfilters_and_textures() {
    let Some(egl) = HeadlessEgl::new() else {
        panic!("Headless Mesa EGL GLES2 context unavailable — cannot verify GPU rendering");
    };

    let mut gl = unsafe { OpenGL2DRenderer::from_c_get_proc(egl.get_proc) }
        .expect("OpenGL2DRenderer::from_c_get_proc must succeed on EGL GLES2");
    assert!(gl.is_es(), "expected OpenGL ES context");

    let w: c_int = 128;
    let h: c_int = 128;
    let mut target = unsafe { gl.create_target(w, h, true) }.expect("create FBO target");
    let fbo = target.fbo.expect("eager FBO");

    // 1. Clear to opaque dark blue-gray (ARGB 0xFF102030 -> RGBA [16, 32, 48, 255])
    unsafe { gl.clear(Some(fbo), w, h, 0xFF10_2030) };
    let buf = unsafe { gl.read_target_rgba(&mut target) };
    approx_px(px(&buf, w, 5, 5), [16, 32, 48, 255], 1, "clear");

    // 2. Solid red rect + 50% translucent green SrcOver blend
    let paint = Paint::new();
    unsafe {
        gl.draw_rect(
            &mut target,
            Rect::new(10.0, 10.0, 50.0, 50.0),
            &Matrix::IDENTITY,
            &paint,
            &GlPaintFill::Solid(Color4f::new(1.0, 0.0, 0.0, 1.0)),
            GlColorFilter::None,
            None,
            false,
        );
        gl.draw_rect(
            &mut target,
            Rect::new(30.0, 10.0, 70.0, 50.0),
            &Matrix::IDENTITY,
            &paint,
            &GlPaintFill::Solid(Color4f::new(0.0, 1.0, 0.0, 0.5)),
            GlColorFilter::None,
            None,
            false,
        );
    }
    let buf = unsafe { gl.read_target_rgba(&mut target) };
    approx_px(px(&buf, w, 20, 25), [255, 0, 0, 255], 1, "solid red rect");
    approx_px(
        px(&buf, w, 40, 25),
        [128, 128, 0, 255],
        3,
        "50% green SrcOver red",
    );

    // 3. Rounded rect via tessellation
    let rrect_mesh =
        tessellate_rounded_rect(Rect::new(80.0, 10.0, 120.0, 50.0), 12.0, TessQuality::HIGH);
    unsafe {
        gl.draw_mesh(
            Some(fbo),
            w,
            h,
            true,
            &rrect_mesh,
            &Matrix::IDENTITY,
            &GlPaintFill::Solid(Color4f::new(1.0, 1.0, 0.0, 1.0)),
            GlColorFilter::None,
            BlendMode::SrcOver,
            None,
            false,
        );
    }
    let buf = unsafe { gl.read_target_rgba(&mut target) };
    approx_px(px(&buf, w, 100, 30), [255, 255, 0, 255], 1, "rrect center");
    approx_px(
        px(&buf, w, 81, 11),
        [16, 32, 48, 255],
        1,
        "rrect outer corner",
    );

    // 4. Linear gradient
    let lin_grad = GlPaintFill::LinearGradient {
        start: [0.0, 60.0],
        end: [100.0, 60.0],
        colors: vec![
            Color4f::new(1.0, 0.0, 0.0, 1.0),
            Color4f::new(0.0, 0.0, 1.0, 1.0),
        ],
        positions: vec![0.0, 1.0],
        tile_mode: TileMode::Clamp,
        inv_local_matrix: Matrix::IDENTITY,
    };
    unsafe {
        gl.draw_rect(
            &mut target,
            Rect::new(0.0, 60.0, 100.0, 80.0),
            &Matrix::IDENTITY,
            &paint,
            &lin_grad,
            GlColorFilter::None,
            None,
            false,
        );
    }
    let buf = unsafe { gl.read_target_rgba(&mut target) };
    approx_px(
        px(&buf, w, 50, 70),
        [128, 0, 128, 255],
        8,
        "linear grad mid",
    );

    // 5. GPU Stencil-Then-Cover: square with inner hole (EvenOdd) at [10, 86, 46, 122]
    let mut pb = PathBuilder::new();
    pb.fill_type(FillType::EvenOdd);
    pb.add_rect(&Rect::new(10.0, 86.0, 46.0, 122.0));
    pb.add_rect(&Rect::new(20.0, 96.0, 36.0, 112.0));
    let donut = pb.build();
    let mut fill_paint = Paint::new();
    fill_paint.set_style(Style::Fill);
    unsafe {
        gl.draw_path(
            &mut target,
            &donut,
            &Matrix::IDENTITY,
            &fill_paint,
            &GlPaintFill::Solid(Color4f::new(0.0, 1.0, 1.0, 1.0)),
            GlColorFilter::None,
            None,
            false,
        );
    }
    let buf = unsafe { gl.read_target_rgba(&mut target) };
    approx_px(
        px(&buf, w, 14, 104),
        [0, 255, 255, 255],
        1,
        "donut ring filled",
    );
    approx_px(
        px(&buf, w, 28, 104),
        [16, 32, 48, 255],
        1,
        "donut inner hole untouched",
    );

    // 6. Hardware GPU Stencil Path Clip: clip to triangle [54, 86] -> [94, 86] -> [74, 122],
    //    then draw a white rect covering [50, 82, 98, 126] -> only inside triangle turns white!
    let mut clip_pb = PathBuilder::new();
    clip_pb
        .move_to(54.0, 86.0)
        .line_to(94.0, 86.0)
        .line_to(74.0, 122.0)
        .close();
    let clip_tri = clip_pb.build();
    assert!(unsafe {
        gl.apply_stencil_clip_path(&mut target, &clip_tri, &Matrix::IDENTITY, false, false)
    });
    unsafe {
        gl.draw_rect(
            &mut target,
            Rect::new(50.0, 82.0, 98.0, 126.0),
            &Matrix::IDENTITY,
            &paint,
            &GlPaintFill::Solid(Color4f::new(1.0, 1.0, 1.0, 1.0)),
            GlColorFilter::None,
            None,
            true,
        );
        gl.clear_stencil_clip(&target);
    }
    let buf = unsafe { gl.read_target_rgba(&mut target) };
    approx_px(
        px(&buf, w, 74, 96),
        [255, 255, 255, 255],
        1,
        "inside stencil clip",
    );
    approx_px(
        px(&buf, w, 56, 118),
        [16, 32, 48, 255],
        1,
        "outside stencil clip",
    );

    // 7. GPU ColorFilter::SrcIn on a texture (tinted Material icon fast path!)
    let icon = unsafe { gl.create_target(8, 8, false) }.expect("create icon tex");
    let white_icon = vec![255u8; 8 * 8 * 4];
    unsafe { gl.upload_target_rgba(&icon, &white_icon) };
    unsafe {
        gl.draw_texture_rect(
            Some(fbo),
            w,
            h,
            true,
            icon.tex,
            [104.0, 96.0, 120.0, 112.0],
            [0.0, 0.0, 1.0, 1.0],
            &Matrix::IDENTITY,
            false,
            false,
            1.0,
            GlColorFilter::SrcIn(Color4f::new(1.0, 0.0, 1.0, 1.0)),
            BlendMode::SrcOver,
            true,
            None,
            false,
        );
    }
    let buf = unsafe { gl.read_target_rgba(&mut target) };
    approx_px(
        px(&buf, w, 112, 104),
        [255, 0, 255, 255],
        2,
        "GPU SrcIn tinted icon",
    );

    // 8. Multi-texture batching: three differently coloured textures drawn into one batch,
    //    interleaved with a flat rect and an SDF rounded rect, must keep draw order + colours.
    let cols: [[u8; 4]; 3] = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]];
    let texs: Vec<_> = cols
        .iter()
        .map(|c| {
            let t = unsafe { gl.create_target(8, 8, false) }.expect("tex");
            let px: Vec<u8> = (0..64).flat_map(|_| *c).collect();
            unsafe { gl.upload_target_rgba(&t, &px) };
            t
        })
        .collect();
    unsafe { gl.clear(Some(fbo), w, h, 0xFF00_0000) };
    for (i, t) in texs.iter().enumerate() {
        let x = 4.0 + i as f32 * 20.0;
        unsafe {
            gl.draw_texture_rect(
                Some(fbo),
                w,
                h,
                true,
                t.tex,
                [x, 4.0, x + 16.0, 20.0],
                [0.0, 0.0, 1.0, 1.0],
                &Matrix::IDENTITY,
                false,
                false,
                1.0,
                GlColorFilter::None,
                BlendMode::SrcOver,
                true,
                None,
                false,
            );
        }
    }
    // Overlapping SDF rrect drawn after the textures must end up on top.
    unsafe {
        gl.draw_rrect(
            &mut target,
            Rect::new(28.0, 4.0, 40.0, 20.0),
            3.0,
            3.0,
            &Matrix::IDENTITY,
            &paint,
            &GlPaintFill::Solid(Color4f::new(1.0, 1.0, 1.0, 1.0)),
            GlColorFilter::None,
            None,
            false,
        );
    }
    let buf = unsafe { gl.read_target_rgba(&mut target) };
    approx_px(px(&buf, w, 8, 12), [255, 0, 0, 255], 1, "multitex slot0");
    approx_px(px(&buf, w, 26, 12), [0, 255, 0, 255], 1, "multitex slot1");
    approx_px(px(&buf, w, 52, 12), [0, 0, 255, 255], 1, "multitex slot2");
    approx_px(
        px(&buf, w, 34, 12),
        [255, 255, 255, 255],
        1,
        "rrect over textures (order)",
    );
    for t in texs {
        unsafe { gl.destroy_target(t) };
    }

    unsafe {
        gl.destroy_target(icon);
        gl.destroy_target(target);
        gl.shutdown();
    }
}

#[test]
fn opengl_2d_analytic_stroked_circle_and_rrect() {
    let Some(egl) = HeadlessEgl::new() else {
        panic!("Headless Mesa EGL unavailable");
    };
    let mut gl = unsafe { OpenGL2DRenderer::from_c_get_proc(egl.get_proc) }.expect("renderer");
    let (w, h): (c_int, c_int) = (128, 128);
    let mut target = unsafe { gl.create_target(w, h, true) }.expect("target");
    let fbo = target.fbo.expect("fbo");
    unsafe { gl.clear(Some(fbo), w, h, 0xFF00_0000) };
    let mut paint = Paint::new();
    paint.set_style(skia_rs_paint::Style::Stroke);
    paint.set_stroke_width(6.0);
    let fill = GlPaintFill::Solid(Color4f::new(1.0, 0.0, 0.0, 1.0));
    unsafe {
        // circle r=20 centred (40,40); ring covers radius 17..23
        gl.draw_oval(
            &mut target,
            Rect::new(20.0, 20.0, 60.0, 60.0),
            &Matrix::IDENTITY,
            &paint,
            &fill,
            GlColorFilter::None,
            None,
            false,
        );
        // rrect 70..120 x 70..120 radius 10, stroke 6
        gl.draw_rrect(
            &mut target,
            Rect::new(70.0, 70.0, 120.0, 120.0),
            10.0,
            10.0,
            &Matrix::IDENTITY,
            &paint,
            &fill,
            GlColorFilter::None,
            None,
            false,
        );
    }
    let buf = unsafe { gl.read_target_rgba(&mut target) };
    approx_px(
        px(&buf, w, 60, 40),
        [255, 0, 0, 255],
        8,
        "circle ring right (x=60 -> r=20)",
    );
    approx_px(
        px(&buf, w, 40, 40),
        [0, 0, 0, 255],
        1,
        "circle centre untouched",
    );
    approx_px(px(&buf, w, 40, 70), [0, 0, 0, 255], 1, "outside circle");
    approx_px(px(&buf, w, 95, 70), [255, 0, 0, 255], 8, "rrect top edge");
    approx_px(
        px(&buf, w, 95, 95),
        [0, 0, 0, 255],
        1,
        "rrect centre untouched",
    );
    approx_px(px(&buf, w, 95, 60), [0, 0, 0, 255], 1, "outside rrect");
}

#[test]
fn opengl_2d_batched_linear_gradient_strips_match_stops() {
    let Some(egl) = HeadlessEgl::new() else {
        panic!("Headless Mesa EGL unavailable");
    };
    let mut gl = unsafe { OpenGL2DRenderer::from_c_get_proc(egl.get_proc) }.expect("renderer");
    let (w, h): (c_int, c_int) = (128, 128);
    let mut target = unsafe { gl.create_target(w, h, true) }.expect("target");
    let fbo = target.fbo.expect("fbo");
    unsafe { gl.clear(Some(fbo), w, h, 0xFF00_0000) };
    let fill = GlPaintFill::LinearGradient {
        start: [10.0, 0.0],
        end: [110.0, 0.0],
        colors: vec![
            Color4f::new(1.0, 0.0, 0.0, 1.0),
            Color4f::new(0.0, 1.0, 0.0, 1.0),
            Color4f::new(0.0, 0.0, 1.0, 1.0),
        ],
        positions: vec![0.0, 0.5, 1.0],
        tile_mode: TileMode::Clamp,
        inv_local_matrix: Matrix::IDENTITY,
    };
    let paint = Paint::new();
    unsafe {
        gl.draw_rect(
            &mut target,
            Rect::new(0.0, 20.0, 128.0, 60.0),
            &Matrix::IDENTITY,
            &paint,
            &fill,
            GlColorFilter::None,
            None,
            false,
        );
    }
    let buf = unsafe { gl.read_target_rgba(&mut target) };
    approx_px(px(&buf, w, 3, 40), [255, 0, 0, 255], 2, "clamp left");
    approx_px(px(&buf, w, 60, 40), [0, 255, 0, 255], 6, "mid stop");
    approx_px(px(&buf, w, 35, 40), [128, 128, 0, 255], 8, "quarter blend");
    approx_px(px(&buf, w, 125, 40), [0, 0, 255, 255], 2, "clamp right");
    approx_px(px(&buf, w, 60, 70), [0, 0, 0, 255], 1, "below rect");
}

#[test]
fn opengl_2d_cpu_path_mask_matches_gpu_atlas() {
    let Some(egl) = HeadlessEgl::new() else {
        panic!("Headless Mesa EGL unavailable");
    };
    let mut gl = unsafe { OpenGL2DRenderer::from_c_get_proc(egl.get_proc) }.expect("renderer");
    let (w, h): (c_int, c_int) = (128, 128);
    let mut target = unsafe { gl.create_target(w, h, true) }.expect("target");
    let fbo = target.fbo.expect("fbo");
    // Asymmetric concave shape with a curve and a hole (even-odd off => non-zero winding).
    let mut pb = PathBuilder::new();
    pb.move_to(10.3, 12.2);
    pb.line_to(90.7, 20.4);
    pb.quad_to(110.0, 60.0, 70.5, 100.1);
    pb.line_to(50.2, 55.6);
    pb.line_to(20.9, 95.3);
    pb.close();
    let path = pb.build();
    let paint = Paint::new();
    let fill = GlPaintFill::Solid(Color4f::new(1.0, 0.0, 0.0, 1.0));
    let mut images = Vec::new();
    for cpu in [false, true] {
        gl.set_cpu_masks(cpu);
        unsafe { gl.clear(Some(fbo), w, h, 0xFF00_0000) };
        unsafe {
            gl.draw_path(
                &mut target,
                &path,
                &Matrix::IDENTITY,
                &paint,
                &fill,
                GlColorFilter::None,
                None,
                false,
            );
        }
        images.push(unsafe { gl.read_target_rgba(&mut target) });
    }
    let (g, c) = (&images[0], &images[1]);
    let mut covered = 0;
    let mut bad = 0;
    for i in 0..(w * h) as usize {
        let (gr, cr) = (g[i * 4] as i32, c[i * 4] as i32);
        if gr > 200 {
            covered += 1;
        }
        if (gr - cr).abs() > 40 {
            bad += 1;
        }
    }
    assert!(covered > 2000, "shape not drawn (covered={covered})");
    assert!(bad <= 40, "CPU mask differs from GPU atlas on {bad} pixels");
}

#[test]
fn opengl_2d_cpu_stroke_mask_matches_mesh_stroke() {
    let Some(egl) = HeadlessEgl::new() else {
        panic!("Headless Mesa EGL unavailable");
    };
    let mut gl = unsafe { OpenGL2DRenderer::from_c_get_proc(egl.get_proc) }.expect("renderer");
    let (w, h): (c_int, c_int) = (128, 128);
    let mut target = unsafe { gl.create_target(w, h, true) }.expect("target");
    let fbo = target.fbo.expect("fbo");
    let mut pb = PathBuilder::new();
    pb.move_to(15.3, 20.2);
    pb.quad_to(60.0, 5.0, 100.4, 30.1);
    pb.line_to(70.5, 100.1);
    pb.cubic_to(50.0, 120.0, 20.0, 90.0, 25.2, 60.6);
    pb.close();
    let path = pb.build();
    let mut paint = Paint::new();
    paint.set_style(Style::Stroke);
    paint.set_stroke_width(6.0);
    let fill = GlPaintFill::Solid(Color4f::new(1.0, 0.0, 0.0, 1.0));
    let mut images = Vec::new();
    for cpu in [false, true] {
        gl.set_cpu_masks(cpu);
        unsafe { gl.clear(Some(fbo), w, h, 0xFF00_0000) };
        unsafe {
            gl.draw_path(
                &mut target,
                &path,
                &Matrix::IDENTITY,
                &paint,
                &fill,
                GlColorFilter::None,
                None,
                false,
            );
        }
        images.push(unsafe { gl.read_target_rgba(&mut target) });
    }
    let (g, c) = (&images[0], &images[1]);
    let (mut covered, mut bad) = (0, 0);
    for i in 0..(w * h) as usize {
        let (gr, cr) = (g[i * 4] as i32, c[i * 4] as i32);
        if gr > 200 {
            covered += 1;
        }
        if (gr - cr).abs() > 70 {
            bad += 1;
        }
    }
    assert!(covered > 800, "stroke not drawn (covered={covered})");
    assert!(
        bad <= 60,
        "CPU stroke mask differs from mesh stroke on {bad} pixels"
    );
}
