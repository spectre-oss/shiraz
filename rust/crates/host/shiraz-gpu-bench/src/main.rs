// SPDX-License-Identifier: GPL-3.0-only
//! `shiraz-gpu-bench` — nanobench-style GPU 2D benchmark for the Shiraz renderer.
//!
//! Renders deterministic UI-like scenes into an offscreen 1080x2192 FBO on a headless EGL/GLES
//! context, forcing completion with `glFinish`, and reports min/median/mean/p95 per scene.
//! Output: human table on stderr + nanobench-compatible JSON (`--json <path>`), so results can
//! be diffed between builds/devices (methodology after Google Skia `bench/nanobench.cpp`).
//!
//! Usage: shiraz-gpu-bench [--json out.json] [--samples N] [--filter substr] [--size WxH]

use glow::HasContext;
use skia_rs_core::{Color4f, Matrix, Rect};
use skia_rs_gpu::{GlColorFilter, GlPaintFill, GlRenderTarget, GlScissorRect, OpenGL2DRenderer};
use skia_rs_paint::{BlendMode, Paint, Style, TileMode};
use skia_rs_path::{Path, PathBuilder};
use std::ffi::{CString, c_char, c_uint, c_void};
use std::time::Instant;

type P = *mut c_void;

struct Egl {
    display: P,
    get_proc: unsafe extern "C" fn(*const c_char) -> P,
}

fn init_egl() -> Result<Egl, String> {
    unsafe {
        let mut lib = std::ptr::null_mut();
        let mut names: Vec<String> = Vec::new();
        if let Ok(p) = std::env::var("SHIRAZ_EGL_LIBRARY") {
            names.push(p);
        }
        names.push("libEGL.so.1".into());
        names.push("libEGL.so".into());
        for n in names {
            let c = CString::new(n).unwrap();
            lib = libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
            if !lib.is_null() {
                break;
            }
        }
        if lib.is_null() {
            return Err("cannot dlopen libEGL".into());
        }
        macro_rules! sym {
            ($n:literal, $t:ty) => {{
                let c = CString::new($n).unwrap();
                let p = libc::dlsym(lib, c.as_ptr());
                if p.is_null() {
                    return Err(format!("missing {}", $n));
                }
                std::mem::transmute::<P, $t>(p)
            }};
        }
        let get_display = sym!("eglGetDisplay", unsafe extern "C" fn(P) -> P);
        let init = sym!(
            "eglInitialize",
            unsafe extern "C" fn(P, *mut i32, *mut i32) -> c_uint
        );
        let bind = sym!("eglBindAPI", unsafe extern "C" fn(c_uint) -> c_uint);
        let choose = sym!(
            "eglChooseConfig",
            unsafe extern "C" fn(P, *const i32, *mut P, i32, *mut i32) -> c_uint
        );
        let pbuf = sym!(
            "eglCreatePbufferSurface",
            unsafe extern "C" fn(P, P, *const i32) -> P
        );
        let ctxf = sym!(
            "eglCreateContext",
            unsafe extern "C" fn(P, P, P, *const i32) -> P
        );
        let make = sym!("eglMakeCurrent", unsafe extern "C" fn(P, P, P, P) -> c_uint);
        let get_proc = sym!(
            "eglGetProcAddress",
            unsafe extern "C" fn(*const c_char) -> P
        );
        let plat_c = CString::new("eglGetPlatformDisplay").unwrap();
        let plat = libc::dlsym(lib, plat_c.as_ptr());
        let mut display = std::ptr::null_mut();
        if !plat.is_null() {
            let f: unsafe extern "C" fn(c_uint, P, *const isize) -> P = std::mem::transmute(plat);
            display = f(0x31DD, std::ptr::null_mut(), std::ptr::null());
        }
        if display.is_null() {
            display = get_display(std::ptr::null_mut());
        }
        let (mut a, mut b) = (0, 0);
        if display.is_null() || init(display, &mut a, &mut b) == 0 {
            return Err("eglInitialize failed".into());
        }
        bind(0x30A0);
        let cfg_attr = [
            0x3033, 1, 0x3024, 8, 0x3023, 8, 0x3022, 8, 0x3021, 8, 0x3040, 4, 0x3038,
        ];
        let mut cfg: P = std::ptr::null_mut();
        let mut n = 0;
        if choose(display, cfg_attr.as_ptr(), &mut cfg, 1, &mut n) == 0 || n == 0 {
            return Err("eglChooseConfig failed".into());
        }
        let surf = pbuf(display, cfg, [0x3057, 16, 0x3056, 16, 0x3038].as_ptr());
        let ctx = ctxf(
            display,
            cfg,
            std::ptr::null_mut(),
            [0x3098, 2, 0x3038].as_ptr(),
        );
        if surf.is_null() || ctx.is_null() || make(display, surf, surf, ctx) == 0 {
            return Err("EGL context creation failed".into());
        }
        Ok(Egl { display, get_proc })
    }
}

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as f32) / (1u64 << 31) as f32
    }
    fn color(&mut self, a: f32) -> Color4f {
        Color4f::new(self.next(), self.next(), self.next(), a)
    }
}

struct Env<'a> {
    gl: &'a mut OpenGL2DRenderer,
    target: &'a mut GlRenderTarget,
    icon: &'a GlRenderTarget,
    icons: &'a [GlRenderTarget],
    w: f32,
    h: f32,
}

type Scene = fn(&mut Env);

fn paint_fill() -> Paint {
    Paint::new()
}

fn star_path(cx: f32, cy: f32, r: f32) -> Path {
    let mut pb = PathBuilder::new();
    for i in 0..10 {
        let a = i as f32 * std::f32::consts::PI / 5.0 - std::f32::consts::FRAC_PI_2;
        let rr = if i % 2 == 0 { r } else { r * 0.45 };
        let (x, y) = (cx + rr * a.cos(), cy + rr * a.sin());
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    pb.close();
    pb.build()
}

unsafe fn rect(e: &mut Env, r: Rect, c: Color4f) {
    unsafe {
        e.gl.draw_rect(
            e.target,
            r,
            &Matrix::IDENTITY,
            &paint_fill(),
            &GlPaintFill::Solid(c),
            GlColorFilter::None,
            None,
            false,
        );
    }
}

fn s_fill_rect_1000(e: &mut Env) {
    let mut r = Lcg(1);
    for _ in 0..1000 {
        let (x, y) = (r.next() * (e.w - 40.0), r.next() * (e.h - 40.0));
        let c = r.color(1.0);
        unsafe { rect(e, Rect::new(x, y, x + 40.0, y + 40.0), c) };
    }
}
fn s_fill_rect_alpha_200_large(e: &mut Env) {
    let mut r = Lcg(2);
    for _ in 0..200 {
        let (x, y) = (r.next() * (e.w - 400.0), r.next() * (e.h - 400.0));
        let c = r.color(0.3);
        unsafe { rect(e, Rect::new(x, y, x + 400.0, y + 400.0), c) };
    }
}
fn s_rrect_500(e: &mut Env) {
    let mut r = Lcg(3);
    for _ in 0..500 {
        let (x, y) = (r.next() * (e.w - 120.0), r.next() * (e.h - 60.0));
        let c = r.color(1.0);
        unsafe {
            e.gl.draw_rrect(
                e.target,
                Rect::new(x, y, x + 120.0, y + 60.0),
                16.0,
                16.0,
                &Matrix::IDENTITY,
                &paint_fill(),
                &GlPaintFill::Solid(c),
                GlColorFilter::None,
                None,
                false,
            );
        }
    }
}
fn s_oval_300(e: &mut Env) {
    let mut r = Lcg(4);
    for _ in 0..300 {
        let (x, y) = (r.next() * (e.w - 80.0), r.next() * (e.h - 80.0));
        let c = r.color(1.0);
        unsafe {
            e.gl.draw_oval(
                e.target,
                Rect::new(x, y, x + 80.0, y + 80.0),
                &Matrix::IDENTITY,
                &paint_fill(),
                &GlPaintFill::Solid(c),
                GlColorFilter::None,
                None,
                false,
            );
        }
    }
}
fn s_path_star_100(e: &mut Env) {
    let mut r = Lcg(5);
    for _ in 0..100 {
        let (x, y) = (
            r.next() * (e.w - 120.0) + 60.0,
            r.next() * (e.h - 120.0) + 60.0,
        );
        let c = r.color(1.0);
        let path = star_path(x, y, 50.0);
        unsafe {
            e.gl.draw_path(
                e.target,
                &path,
                &Matrix::IDENTITY,
                &paint_fill(),
                &GlPaintFill::Solid(c),
                GlColorFilter::None,
                None,
                false,
            );
        }
    }
}
fn s_path_unique_100(e: &mut Env) {
    // Every call draws brand-new shapes (atlas/cache misses): animated or one-shot icons.
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let base = N.fetch_add(100, std::sync::atomic::Ordering::Relaxed);
    let mut r = Lcg(18);
    for i in 0..100u32 {
        let (x, y) = (
            r.next() * (e.w - 120.0) + 60.0,
            r.next() * (e.h - 120.0) + 60.0,
        );
        let c = r.color(1.0);
        let path = star_path(x, y, 30.0 + ((base + i) % 5000) as f32 * 0.011);
        unsafe {
            e.gl.draw_path(
                e.target,
                &path,
                &Matrix::IDENTITY,
                &paint_fill(),
                &GlPaintFill::Solid(c),
                GlColorFilter::None,
                None,
                false,
            );
        }
    }
}
fn s_stroke_circle_200(e: &mut Env) {
    let mut r = Lcg(6);
    let mut p = Paint::new();
    p.set_style(Style::Stroke);
    p.set_stroke_width(3.0);
    for _ in 0..200 {
        let (x, y) = (r.next() * (e.w - 80.0), r.next() * (e.h - 80.0));
        let c = r.color(1.0);
        let mut pb = PathBuilder::new();
        pb.add_oval(&Rect::new(x, y, x + 70.0, y + 70.0));
        let path = pb.build();
        unsafe {
            e.gl.draw_path(
                e.target,
                &path,
                &Matrix::IDENTITY,
                &p,
                &GlPaintFill::Solid(c),
                GlColorFilter::None,
                None,
                false,
            );
        }
    }
}
fn s_stroke_oval_sdf_200(e: &mut Env) {
    let mut r = Lcg(16);
    let mut p = Paint::new();
    p.set_style(Style::Stroke);
    p.set_stroke_width(3.0);
    for _ in 0..200 {
        let (x, y) = (r.next() * (e.w - 80.0), r.next() * (e.h - 80.0));
        let c = r.color(1.0);
        unsafe {
            e.gl.draw_oval(
                e.target,
                Rect::new(x, y, x + 70.0, y + 70.0),
                &Matrix::IDENTITY,
                &p,
                &GlPaintFill::Solid(c),
                GlColorFilter::None,
                None,
                false,
            );
        }
    }
}
fn s_stroke_rrect_200(e: &mut Env) {
    let mut r = Lcg(17);
    let mut p = Paint::new();
    p.set_style(Style::Stroke);
    p.set_stroke_width(2.0);
    for _ in 0..200 {
        let (x, y) = (r.next() * (e.w - 160.0), r.next() * (e.h - 70.0));
        let c = r.color(1.0);
        unsafe {
            e.gl.draw_rrect(
                e.target,
                Rect::new(x, y, x + 150.0, y + 60.0),
                12.0,
                12.0,
                &Matrix::IDENTITY,
                &p,
                &GlPaintFill::Solid(c),
                GlColorFilter::None,
                None,
                false,
            );
        }
    }
}
fn s_lingrad_100(e: &mut Env) {
    let mut r = Lcg(7);
    for _ in 0..100 {
        let (x, y) = (r.next() * (e.w - 300.0), r.next() * (e.h - 100.0));
        let fill = GlPaintFill::LinearGradient {
            start: [x, y],
            end: [x + 300.0, y],
            colors: vec![r.color(1.0), r.color(1.0)],
            positions: vec![0.0, 1.0],
            tile_mode: TileMode::Clamp,
            inv_local_matrix: Matrix::IDENTITY,
        };
        unsafe {
            e.gl.draw_rect(
                e.target,
                Rect::new(x, y, x + 300.0, y + 100.0),
                &Matrix::IDENTITY,
                &paint_fill(),
                &fill,
                GlColorFilter::None,
                None,
                false,
            );
        }
    }
}
fn s_icons_tinted_300(e: &mut Env) {
    let mut r = Lcg(8);
    let fbo = e.target.fbo;
    for _ in 0..300 {
        let (x, y) = (r.next() * (e.w - 48.0), r.next() * (e.h - 48.0));
        let c = r.color(1.0);
        unsafe {
            e.gl.draw_texture_rect(
                fbo,
                e.target.width,
                e.target.height,
                true,
                e.icon.tex,
                [x, y, x + 48.0, y + 48.0],
                [0.0, 0.0, 1.0, 1.0],
                &Matrix::IDENTITY,
                false,
                false,
                1.0,
                GlColorFilter::SrcIn(c),
                BlendMode::SrcOver,
                false,
                None,
                false,
            );
        }
    }
}
fn s_icons_multitex_300(e: &mut Env) {
    let mut r = Lcg(14);
    let fbo = e.target.fbo;
    for i in 0..300usize {
        let (x, y) = (r.next() * (e.w - 48.0), r.next() * (e.h - 48.0));
        let c = r.color(1.0);
        unsafe {
            e.gl.draw_texture_rect(
                fbo,
                e.target.width,
                e.target.height,
                true,
                e.icons[i % 8].tex,
                [x, y, x + 48.0, y + 48.0],
                [0.0, 0.0, 1.0, 1.0],
                &Matrix::IDENTITY,
                false,
                false,
                1.0,
                GlColorFilter::SrcIn(c),
                BlendMode::SrcOver,
                false,
                None,
                false,
            );
        }
    }
}
fn s_fullscreen_opaque_blit_10(e: &mut Env) {
    // Same as fullscreen_blit_10 but with BlendMode::Src: what opaque bitmaps/windows now use.
    let fbo = e.target.fbo;
    let tex = e.icon.tex;
    for _ in 0..10 {
        unsafe {
            e.gl.draw_texture_rect(
                fbo,
                e.target.width,
                e.target.height,
                true,
                tex,
                [0.0, 0.0, e.w, e.h],
                [0.0, 0.0, 1.0, 1.0],
                &Matrix::IDENTITY,
                false,
                false,
                1.0,
                GlColorFilter::None,
                BlendMode::Src,
                false,
                None,
                false,
            );
        }
    }
}
fn s_fullscreen_blit_10(e: &mut Env) {
    let fbo = e.target.fbo;
    let tex = e.icon.tex;
    for _ in 0..10 {
        unsafe {
            e.gl.draw_texture_rect(
                fbo,
                e.target.width,
                e.target.height,
                true,
                tex,
                [0.0, 0.0, e.w, e.h],
                [0.0, 0.0, 1.0, 1.0],
                &Matrix::IDENTITY,
                false,
                false,
                1.0,
                GlColorFilter::None,
                BlendMode::SrcOver,
                false,
                None,
                false,
            );
        }
    }
}
fn s_clip_rrect_50(e: &mut Env) {
    let mut r = Lcg(9);
    for _ in 0..50 {
        let (x, y) = (r.next() * (e.w - 300.0), r.next() * (e.h - 200.0));
        let mut pb = PathBuilder::new();
        pb.add_round_rect(&Rect::new(x, y, x + 300.0, y + 200.0), 24.0, 24.0);
        let clip = pb.build();
        let ok = unsafe {
            e.gl.apply_stencil_clip_path(e.target, &clip, &Matrix::IDENTITY, false, false)
        };
        let c = r.color(1.0);
        unsafe {
            e.gl.draw_rect(
                e.target,
                Rect::new(x - 10.0, y - 10.0, x + 310.0, y + 210.0),
                &Matrix::IDENTITY,
                &paint_fill(),
                &GlPaintFill::Solid(c),
                GlColorFilter::None,
                None,
                ok,
            );
            e.gl.clear_stencil_clip(e.target);
        }
    }
}
/// Realistic app frame: background, cards, icons, list rows ("text-like" small rects).
fn s_ui_frame_mix(e: &mut Env) {
    let mut r = Lcg(10);
    unsafe {
        rect(
            e,
            Rect::new(0.0, 0.0, e.w, e.h),
            Color4f::new(0.95, 0.95, 0.97, 1.0),
        )
    };
    for i in 0..14 {
        let y = 60.0 + i as f32 * 150.0;
        unsafe {
            e.gl.draw_rrect(
                e.target,
                Rect::new(24.0, y, e.w - 24.0, y + 130.0),
                20.0,
                20.0,
                &Matrix::IDENTITY,
                &paint_fill(),
                &GlPaintFill::Solid(Color4f::new(1.0, 1.0, 1.0, 1.0)),
                GlColorFilter::None,
                None,
                false,
            );
        }
        let fbo = e.target.fbo;
        unsafe {
            e.gl.draw_texture_rect(
                fbo,
                e.target.width,
                e.target.height,
                true,
                e.icons[i % 8].tex,
                [48.0, y + 41.0, 96.0, y + 89.0],
                [0.0, 0.0, 1.0, 1.0],
                &Matrix::IDENTITY,
                false,
                false,
                1.0,
                GlColorFilter::SrcIn(r.color(1.0)),
                BlendMode::SrcOver,
                false,
                None,
                false,
            );
        }
        for l in 0..3 {
            let ly = y + 30.0 + l as f32 * 28.0;
            let lw = 300.0 + r.next() * 400.0;
            unsafe {
                rect(
                    e,
                    Rect::new(130.0, ly, 130.0 + lw, ly + 14.0),
                    Color4f::new(0.2, 0.2, 0.25, 1.0),
                )
            };
        }
    }
}

fn s_stroke_icon_matrix_200(e: &mut Env) {
    // Same path drawn at many positions (typical of icon/shape reuse): exercises the mesh cache.
    let mut r = Lcg(11);
    let mut p = Paint::new();
    p.set_style(Style::Stroke);
    p.set_stroke_width(3.0);
    let mut pb = PathBuilder::new();
    pb.add_oval(&Rect::new(0.0, 0.0, 70.0, 70.0));
    let path = pb.build();
    for _ in 0..200 {
        let (x, y) = (r.next() * (e.w - 80.0), r.next() * (e.h - 80.0));
        let c = r.color(1.0);
        unsafe {
            e.gl.draw_path(
                e.target,
                &path,
                &Matrix::translate(x, y),
                &p,
                &GlPaintFill::Solid(c),
                GlColorFilter::None,
                None,
                false,
            );
        }
    }
}
fn s_convex_poly_300(e: &mut Env) {
    let mut r = Lcg(12);
    let mut pb = PathBuilder::new();
    for i in 0..6 {
        let a = i as f32 * std::f32::consts::PI / 3.0;
        let (x, y) = (30.0 + 28.0 * a.cos(), 30.0 + 28.0 * a.sin());
        if i == 0 {
            pb.move_to(x, y);
        } else {
            pb.line_to(x, y);
        }
    }
    pb.close();
    let path = pb.build();
    for _ in 0..300 {
        let (x, y) = (r.next() * (e.w - 70.0), r.next() * (e.h - 70.0));
        let c = r.color(1.0);
        unsafe {
            e.gl.draw_path(
                e.target,
                &path,
                &Matrix::translate(x, y),
                &paint_fill(),
                &GlPaintFill::Solid(c),
                GlColorFilter::None,
                None,
                false,
            );
        }
    }
}
fn s_concave_star_matrix_100(e: &mut Env) {
    let mut r = Lcg(13);
    let path = star_path(30.0, 30.0, 28.0);
    for _ in 0..100 {
        let (x, y) = (r.next() * (e.w - 70.0), r.next() * (e.h - 70.0));
        let c = r.color(1.0);
        unsafe {
            e.gl.draw_path(
                e.target,
                &path,
                &Matrix::translate(x, y),
                &paint_fill(),
                &GlPaintFill::Solid(c),
                GlColorFilter::None,
                None,
                false,
            );
        }
    }
}

const SCENES: &[(&str, Scene)] = &[
    ("fill_rect_1000", s_fill_rect_1000),
    ("fill_rect_alpha_200_large", s_fill_rect_alpha_200_large),
    ("rrect_500", s_rrect_500),
    ("oval_300", s_oval_300),
    ("path_star_100", s_path_star_100),
    ("path_unique_100", s_path_unique_100),
    ("stroke_circle_200", s_stroke_circle_200),
    ("stroke_oval_sdf_200", s_stroke_oval_sdf_200),
    ("stroke_rrect_200", s_stroke_rrect_200),
    ("lingrad_100", s_lingrad_100),
    ("icons_tinted_300", s_icons_tinted_300),
    ("icons_multitex_300", s_icons_multitex_300),
    ("fullscreen_blit_10", s_fullscreen_blit_10),
    ("fullscreen_opaque_blit_10", s_fullscreen_opaque_blit_10),
    ("clip_rrect_50", s_clip_rrect_50),
    ("stroke_icon_matrix_200", s_stroke_icon_matrix_200),
    ("convex_poly_300", s_convex_poly_300),
    ("concave_star_matrix_100", s_concave_star_matrix_100),
    ("ui_frame_mix", s_ui_frame_mix),
];

fn arg(name: &str) -> Option<String> {
    let a: Vec<String> = std::env::args().collect();
    a.iter()
        .position(|x| x == name)
        .and_then(|i| a.get(i + 1).cloned())
}

fn main() {
    if std::env::args().any(|a| a == "--diag") {
        let mut pb = PathBuilder::new();
        pb.add_oval(&Rect::new(0.0, 0.0, 70.0, 70.0));
        let path = pb.build();
        let mut t = skia_rs_gpu::PathTessellator::new();
        t.set_view_matrix(&Matrix::IDENTITY);
        let st = skia_rs_gpu::StrokeStyle {
            width: 3.0,
            miter_limit: 4.0,
            cap: skia_rs_gpu::StrokeCap::Butt,
            join: skia_rs_gpu::StrokeJoin::Miter,
        };
        let t0 = Instant::now();
        let mut n = 0;
        for _ in 0..200 {
            let m = t.tessellate_stroke_styled(&path, &st);
            n = m.vertices.len();
        }
        eprintln!(
            "stroke circle mesh: {} verts; tessellate x200 = {:.2} ms",
            n,
            t0.elapsed().as_secs_f64() * 1000.0
        );
        let t0 = Instant::now();
        for _ in 0..200 {
            let m = t.tessellate_fill(&path);
            n = m.vertices.len();
        }
        eprintln!(
            "fill circle mesh: {} verts; tessellate x200 = {:.2} ms",
            n,
            t0.elapsed().as_secs_f64() * 1000.0
        );
        return;
    }
    let samples: usize = arg("--samples").and_then(|s| s.parse().ok()).unwrap_or(30);
    let filter = arg("--filter");
    let warmup_ms: u128 = arg("--warmup-ms")
        .and_then(|s| s.parse().ok())
        .unwrap_or(400);
    let (w, h): (i32, i32) = arg("--size")
        .and_then(|s| {
            let (a, b) = s.split_once('x')?;
            Some((a.parse().ok()?, b.parse().ok()?))
        })
        .unwrap_or((1080, 2192));
    let gpu_lock = arg("--lock-gpu").is_some() || std::env::args().any(|a| a == "--lock-gpu");
    let mut restore: Option<(std::path::PathBuf, u64)> = None;
    if gpu_lock {
        // Pin the GPU clock floor to max for stable, comparable numbers.
        for e in std::fs::read_dir("/sys/class/devfreq")
            .into_iter()
            .flatten()
            .flatten()
        {
            let n = e.file_name().to_string_lossy().to_lowercase();
            if n.contains("gpu") {
                let max = std::fs::read_to_string(e.path().join("max_freq")).unwrap_or_default();
                let min = std::fs::read_to_string(e.path().join("min_freq")).unwrap_or_default();
                if let (Ok(max), Ok(min)) = (max.trim().parse::<u64>(), min.trim().parse::<u64>())
                    && std::fs::write(e.path().join("min_freq"), max.to_string()).is_ok()
                {
                    eprintln!("gpu clock locked to {} MHz", max / 1_000_000);
                    restore = Some((e.path(), min));
                }
            }
        }
    }
    let egl = match init_egl() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("shiraz-gpu-bench: {e}");
            std::process::exit(2);
        }
    };
    let _ = egl.display;
    let mut gl = unsafe { OpenGL2DRenderer::from_c_get_proc(egl.get_proc) }.expect("renderer");
    let (renderer, vendor) = unsafe {
        (
            gl.gl().get_parameter_string(glow::RENDERER),
            gl.gl().get_parameter_string(glow::VENDOR),
        )
    };
    let mut target = unsafe { gl.create_target(w, h, true) }.expect("target");
    let icon = unsafe { gl.create_target(48, 48, false) }.expect("icon");
    unsafe { gl.upload_target_rgba(&icon, &vec![255u8; 48 * 48 * 4]) };
    // Eight distinct icon textures (apps draw many different bitmaps per frame).
    let icons: Vec<GlRenderTarget> = (0..8)
        .map(|i| {
            let t = unsafe { gl.create_target(48, 48, false) }.expect("icon");
            unsafe { gl.upload_target_rgba(&t, &vec![(200 + i * 7) as u8; 48 * 48 * 4]) };
            t
        })
        .collect();
    let freq = |p: &str| {
        std::fs::read_to_string(p)
            .map(|v| v.trim().to_owned())
            .unwrap_or_default()
    };
    let gpu_freq_start = freq("/sys/class/devfreq/5000000.gpu/cur_freq");
    eprintln!(
        "shiraz-gpu-bench  {vendor} / {renderer}  target={w}x{h}  samples={samples}  gpu_freq_start={gpu_freq_start}"
    );
    eprintln!(
        "{:<28} {:>9} {:>9} {:>9} {:>9}",
        "bench", "min_ms", "median_ms", "mean_ms", "p95_ms"
    );
    let mut json = String::new();
    for (name, scene) in SCENES {
        if filter.as_deref().is_some_and(|f| !name.contains(f)) {
            continue;
        }
        let mut times = Vec::with_capacity(samples);
        // Time-based warmup so DVFS (e.g. Adreno devfreq ondemand) ramps clocks before sampling.
        let warm = Instant::now();
        while warm.elapsed().as_millis() < warmup_ms {
            let fbo = target.fbo.unwrap();
            unsafe { gl.clear(Some(fbo), w, h, 0xFF202020) };
            {
                let mut env = Env {
                    gl: &mut gl,
                    target: &mut target,
                    icon: &icon,
                    icons: &icons,
                    w: w as f32,
                    h: h as f32,
                };
                scene(&mut env);
            }
            unsafe {
                gl.flush_batch();
                gl.gl().finish();
            }
        }
        for i in 0..(samples + 5) {
            let fbo = target.fbo.unwrap();
            unsafe { gl.clear(Some(fbo), w, h, 0xFF202020) };
            let t0 = Instant::now();
            {
                let mut env = Env {
                    gl: &mut gl,
                    target: &mut target,
                    icon: &icon,
                    icons: &icons,
                    w: w as f32,
                    h: h as f32,
                };
                scene(&mut env);
            }
            unsafe {
                gl.flush_batch();
                gl.gl().finish();
            }
            if i >= 5 {
                times.push(t0.elapsed().as_secs_f64() * 1000.0);
            }
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let min = times[0];
        let med = times[times.len() / 2];
        let mean = times.iter().sum::<f64>() / times.len() as f64;
        let p95 = times[((times.len() as f64) * 0.95) as usize % times.len()];
        eprintln!("{name:<28} {min:>9.3} {med:>9.3} {mean:>9.3} {p95:>9.3}");
        if !json.is_empty() {
            json.push(',');
        }
        json.push_str(&format!(
            "\"{name}\":{{\"gles\":{{\"min_ms\":{min:.4},\"median_ms\":{med:.4},\"mean_ms\":{mean:.4},\"p95_ms\":{p95:.4},\"samples\":{}}}}}",
            times.len()
        ));
    }
    if let Some(path) = arg("--json") {
        let doc = format!(
            "{{\"key\":{{\"os\":\"{}\",\"arch\":\"{}\",\"gpu\":\"{}\",\"renderer\":\"shiraz-skia-rs-opengl2d\"}},\"options\":{{\"width\":{w},\"height\":{h},\"vendor\":\"{vendor}\",\"gpu_freq_end\":\"{}\"}},\"results\":{{{json}}}}}\n",
            std::env::consts::OS,
            std::env::consts::ARCH,
            renderer.replace('"', "'"),
            freq("/sys/class/devfreq/5000000.gpu/cur_freq")
        );
        std::fs::write(&path, doc).expect("write json");
        eprintln!("wrote {path}");
    }
    if let Some((dir, min)) = restore {
        let _ = std::fs::write(dir.join("min_freq"), min.to_string());
    }
    let _ = (None::<GlScissorRect>,);
}
