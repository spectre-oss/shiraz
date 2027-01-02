//! Native OpenGL / OpenGL ES 2D GPU renderer for `skia-rs-gpu`.
//!
//! Executes 2D vector primitives directly on an existing OpenGL 3.3+ or
//! OpenGL ES 2.0/3.x context via [`glow`]:
//! - Solid, linear gradient, and radial gradient fills
//! - GPU color filters (`SrcIn`, `SrcATop`, `Modulate`, `SrcOver`) on both
//!   geometry and textured images (eliminating CPU readback for tinted icons)
//! - GPU **Stencil-Then-Cover** for arbitrary concave, multi-contour, and
//!   holed paths under both `Winding` and `EvenOdd` fill rules
//! - Hardware **Stencil Path Clipping** (bit 7 = `0x80` of `GL_STENCIL_INDEX8`,
//!   leaving bits `0..6` = `0x7F` free for Stencil-Then-Cover winding counts)
//! - Textured image / DMABUF blits with Skia [`BlendMode`] hardware blending.

use crate::tessellation::{
    PathTessellator, StrokeCap as TessCap, StrokeJoin as TessJoin, StrokeStyle, TessMesh,
    TessQuality, TessVertex,
};
use glow::HasContext;
use skia_rs_core::{Color4f, Matrix, Point, Rect};
use skia_rs_paint::{BlendMode, Paint, StrokeCap, StrokeJoin, Style, TileMode};
use skia_rs_path::{FillType, Path, PathElement};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::{CString, c_char, c_void};
use std::rc::Rc;

/// Maximum gradient color stops supported directly in GPU shader uniforms.
pub const MAX_GRADIENT_STOPS: usize = 16;

/// Stencil bit reserved for hardware path clipping (`bit 7`).
const CLIP_STENCIL_BIT: u32 = 0x80;
/// Stencil bits reserved for Stencil-Then-Cover winding/even-odd (`bits 0..6`).
const WINDING_STENCIL_MASK: u32 = 0x7F;

/// An offscreen OpenGL/GLES render target (RGBA color texture + lazily created FBO & stencil).
pub struct GlRenderTarget {
    /// Backing RGBA color texture.
    pub tex: glow::NativeTexture,
    /// Lazily created OpenGL framebuffer handle (None for read-only bitmap textures).
    pub fbo: Option<glow::NativeFramebuffer>,
    /// Lazily created `GL_STENCIL_INDEX8` renderbuffer for path fill & path clip.
    pub stencil_rbo: Option<glow::NativeRenderbuffer>,
    /// Target width in pixels.
    pub width: i32,
    /// Target height in pixels.
    pub height: i32,
    /// Device bounds `[l, t, r, b]` where stencil-clip bits may be set (None = clean).
    pub stencil_dirty: Cell<Option<[i32; 4]>>,
    /// True when every texel is known to have alpha == 255 (lets blits skip blending).
    pub opaque: Cell<bool>,
}

/// Hardware GPU color filter applied in fragment shaders.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GlColorFilter {
    /// No color filter.
    None,
    /// `PorterDuff::SrcIn`: `color * src.a`.
    SrcIn(Color4f),
    /// `PorterDuff::SrcATop`: `color * src.a + src * (1 - color.a)`.
    SrcATop(Color4f),
    /// `PorterDuff::Modulate` / `Multiply`: `src * color`.
    Modulate(Color4f),
    /// `PorterDuff::SrcOver`: `color + src * (1 - color.a)`.
    SrcOver(Color4f),
}

impl GlColorFilter {
    fn encode(self) -> (i32, [f32; 4]) {
        match self {
            Self::None => (0, [0.0; 4]),
            Self::SrcIn(c) => (1, [c.r, c.g, c.b, c.a]),
            Self::SrcATop(c) => (2, [c.r, c.g, c.b, c.a]),
            Self::Modulate(c) => (3, [c.r, c.g, c.b, c.a]),
            Self::SrcOver(c) => (4, [c.r, c.g, c.b, c.a]),
        }
    }
}

/// GPU paint fill specification for [`OpenGL2DRenderer`].
#[derive(Debug, Clone)]
pub enum GlPaintFill {
    /// Unpremultiplied RGBA solid color (premultiplied in shader upload).
    Solid(Color4f),
    /// Linear gradient from `start` to `end` in local coordinates.
    LinearGradient {
        /// Gradient start point `(x0, y0)`.
        start: [f32; 2],
        /// Gradient end point `(x1, y1)`.
        end: [f32; 2],
        /// Color stops (unpremultiplied RGBA4f).
        colors: Vec<Color4f>,
        /// Normalized stop positions in `[0.0, 1.0]`.
        positions: Vec<f32>,
        /// Tile mode.
        tile_mode: TileMode,
        /// Inverse local gradient matrix (3x3 row-major).
        inv_local_matrix: Matrix,
    },
    /// Radial gradient centered at `center` with `radius` in local coordinates.
    RadialGradient {
        /// Center `(cx, cy)`.
        center: [f32; 2],
        /// Radius (> 0).
        radius: f32,
        /// Color stops (unpremultiplied RGBA4f).
        colors: Vec<Color4f>,
        /// Normalized stop positions in `[0.0, 1.0]`.
        positions: Vec<f32>,
        /// Tile mode.
        tile_mode: TileMode,
        /// Inverse local gradient matrix (3x3 row-major).
        inv_local_matrix: Matrix,
    },
}

/// Scissor rectangle in top-left target pixel coordinates `[left, top, right, bottom]`.
pub type GlScissorRect = [i32; 4];

const GEOM_VERT_GLES: &str = r#"#version 100
attribute vec2 a_pos;
uniform mat3 u_matrix;
uniform vec2 u_viewport;
uniform float u_top_down;
varying vec2 v_local_pos;
void main() {
    v_local_pos = a_pos;
    vec3 dev = u_matrix * vec3(a_pos, 1.0);
    vec2 px = dev.xy / dev.z;
    float nx = (px.x / u_viewport.x) * 2.0 - 1.0;
    float ny = u_top_down > 0.5
        ? (px.y / u_viewport.y) * 2.0 - 1.0
        : 1.0 - (px.y / u_viewport.y) * 2.0;
    gl_Position = vec4(nx, ny, 0.0, 1.0);
}
"#;

const GEOM_FRAG_GLES: &str = r#"#version 100
precision mediump float;
varying vec2 v_local_pos;
uniform int u_paint_kind;
uniform vec4 u_color;
uniform vec4 u_grad_params;
uniform mat3 u_grad_inv_mat;
uniform int u_grad_tile;
uniform int u_grad_count;
uniform vec4 u_grad_colors[16];
uniform float u_grad_positions[16];
uniform int u_cf_mode;
uniform vec4 u_cf_color;

float apply_tile(float t, int mode) {
    if (mode == 1) {
        return fract(t);
    } else if (mode == 2) {
        float m = mod(t, 2.0);
        return m > 1.0 ? 2.0 - m : m;
    }
    return clamp(t, 0.0, 1.0);
}

vec4 eval_gradient(float t) {
    vec4 c = u_grad_colors[0];
    if (t <= u_grad_positions[0]) {
        return vec4(c.rgb * c.a, c.a);
    }
    for (int i = 1; i < 16; i++) {
        if (i >= u_grad_count) {
            break;
        }
        float p0 = u_grad_positions[i - 1];
        float p1 = u_grad_positions[i];
        if (t <= p1 || i == u_grad_count - 1) {
            float span = max(p1 - p0, 0.00001);
            float f = clamp((t - p0) / span, 0.0, 1.0);
            vec4 c0 = u_grad_colors[i - 1];
            vec4 c1 = u_grad_colors[i];
            vec4 pm0 = vec4(c0.rgb * c0.a, c0.a);
            vec4 pm1 = vec4(c1.rgb * c1.a, c1.a);
            return mix(pm0, pm1, f);
        }
    }
    return vec4(c.rgb * c.a, c.a);
}

vec4 apply_cf(vec4 src) {
    if (u_cf_mode == 0) return src;
    vec4 cf = vec4(u_cf_color.rgb * u_cf_color.a, u_cf_color.a);
    if (u_cf_mode == 1) return cf * src.a;
    if (u_cf_mode == 2) return cf * src.a + src * (1.0 - cf.a);
    if (u_cf_mode == 3) return src * cf;
    if (u_cf_mode == 4) return cf + src * (1.0 - cf.a);
    return src;
}

void main() {
    vec4 out_c;
    if (u_paint_kind == 0) {
        out_c = u_color;
    } else {
        vec3 gp3 = u_grad_inv_mat * vec3(v_local_pos, 1.0);
        vec2 gp = gp3.xy / gp3.z;
        float t = 0.0;
        if (u_paint_kind == 1) {
            vec2 d = u_grad_params.zw - u_grad_params.xy;
            float len2 = max(dot(d, d), 0.00001);
            t = dot(gp - u_grad_params.xy, d) / len2;
        } else {
            t = length(gp - u_grad_params.xy) / max(u_grad_params.z, 0.00001);
        }
        t = apply_tile(t, u_grad_tile);
        out_c = eval_gradient(t);
    }
    gl_FragColor = apply_cf(out_c);
}
"#;

const GEOM_VERT_GL33: &str = r#"#version 330 core
layout(location = 0) in vec2 a_pos;
uniform mat3 u_matrix;
uniform vec2 u_viewport;
uniform float u_top_down;
out vec2 v_local_pos;
void main() {
    v_local_pos = a_pos;
    vec3 dev = u_matrix * vec3(a_pos, 1.0);
    vec2 px = dev.xy / dev.z;
    float nx = (px.x / u_viewport.x) * 2.0 - 1.0;
    float ny = u_top_down > 0.5
        ? (px.y / u_viewport.y) * 2.0 - 1.0
        : 1.0 - (px.y / u_viewport.y) * 2.0;
    gl_Position = vec4(nx, ny, 0.0, 1.0);
}
"#;

const GEOM_FRAG_GL33: &str = r#"#version 330 core
in vec2 v_local_pos;
uniform int u_paint_kind;
uniform vec4 u_color;
uniform vec4 u_grad_params;
uniform mat3 u_grad_inv_mat;
uniform int u_grad_tile;
uniform int u_grad_count;
uniform vec4 u_grad_colors[16];
uniform float u_grad_positions[16];
uniform int u_cf_mode;
uniform vec4 u_cf_color;
out vec4 frag_color;

float apply_tile(float t, int mode) {
    if (mode == 1) {
        return fract(t);
    } else if (mode == 2) {
        float m = mod(t, 2.0);
        return m > 1.0 ? 2.0 - m : m;
    }
    return clamp(t, 0.0, 1.0);
}

vec4 eval_gradient(float t) {
    vec4 c = u_grad_colors[0];
    if (t <= u_grad_positions[0]) {
        return vec4(c.rgb * c.a, c.a);
    }
    for (int i = 1; i < 16; i++) {
        if (i >= u_grad_count) {
            break;
        }
        float p0 = u_grad_positions[i - 1];
        float p1 = u_grad_positions[i];
        if (t <= p1 || i == u_grad_count - 1) {
            float span = max(p1 - p0, 0.00001);
            float f = clamp((t - p0) / span, 0.0, 1.0);
            vec4 c0 = u_grad_colors[i - 1];
            vec4 c1 = u_grad_colors[i];
            vec4 pm0 = vec4(c0.rgb * c0.a, c0.a);
            vec4 pm1 = vec4(c1.rgb * c1.a, c1.a);
            return mix(pm0, pm1, f);
        }
    }
    return vec4(c.rgb * c.a, c.a);
}

vec4 apply_cf(vec4 src) {
    if (u_cf_mode == 0) return src;
    vec4 cf = vec4(u_cf_color.rgb * u_cf_color.a, u_cf_color.a);
    if (u_cf_mode == 1) return cf * src.a;
    if (u_cf_mode == 2) return cf * src.a + src * (1.0 - cf.a);
    if (u_cf_mode == 3) return src * cf;
    if (u_cf_mode == 4) return cf + src * (1.0 - cf.a);
    return src;
}

void main() {
    vec4 out_c;
    if (u_paint_kind == 0) {
        out_c = u_color;
    } else {
        vec3 gp3 = u_grad_inv_mat * vec3(v_local_pos, 1.0);
        vec2 gp = gp3.xy / gp3.z;
        float t = 0.0;
        if (u_paint_kind == 1) {
            vec2 d = u_grad_params.zw - u_grad_params.xy;
            float len2 = max(dot(d, d), 0.00001);
            t = dot(gp - u_grad_params.xy, d) / len2;
        } else {
            t = length(gp - u_grad_params.xy) / max(u_grad_params.z, 0.00001);
        }
        t = apply_tile(t, u_grad_tile);
        out_c = eval_gradient(t);
    }
    frag_color = apply_cf(out_c);
}
"#;

// A mediump UV can skip whole rows on a tall display. Match precision in
// both stages while retaining support for GLES2 without fragment highp.
const TEX_VERT_GLES: &str = r#"#version 100
attribute vec2 a_pos;
uniform mat3 u_matrix;
uniform vec2 u_viewport;
uniform float u_top_down;
uniform vec4 u_dst_rect;
uniform vec4 u_uv_rect;
#ifdef GL_FRAGMENT_PRECISION_HIGH
varying highp vec2 v_uv;
#else
varying mediump vec2 v_uv;
#endif
void main() {
    vec2 local = mix(u_dst_rect.xy, u_dst_rect.zw, a_pos);
    vec3 dev = u_matrix * vec3(local, 1.0);
    vec2 px = dev.xy / dev.z;
    float nx = (px.x / u_viewport.x) * 2.0 - 1.0;
    float ny = u_top_down > 0.5
        ? (px.y / u_viewport.y) * 2.0 - 1.0
        : 1.0 - (px.y / u_viewport.y) * 2.0;
    v_uv = mix(u_uv_rect.xy, u_uv_rect.zw, a_pos);
    gl_Position = vec4(nx, ny, 0.0, 1.0);
}
"#;

// A plain sample allows drivers to use their texture-copy fast path for
// scrolling pages and the final full-screen draw.
const COPY_FRAG_GLES: &str = r#"#version 100
precision mediump float;
#ifdef GL_FRAGMENT_PRECISION_HIGH
varying highp vec2 v_uv;
#else
varying mediump vec2 v_uv;
#endif
uniform sampler2D u_tex;
void main() {
    gl_FragColor = texture2D(u_tex, v_uv);
}
"#;

const COPY_FRAG_GL33: &str = r#"#version 330 core
in vec2 v_uv;
uniform sampler2D u_tex;
out vec4 frag_color;
void main() {
    frag_color = texture(u_tex, v_uv);
}
"#;

// Pages, popup snapshots and the final screen copy use premultiplied RGBA.
// Imported RGBX pages may have arbitrary alpha. Override it before fading
// without sending the entire browser surface through the color filter shader.
const BLIT_FRAG_GLES: &str = r#"#version 100
precision mediump float;
#ifdef GL_FRAGMENT_PRECISION_HIGH
varying highp vec2 v_uv;
#else
varying mediump vec2 v_uv;
#endif
uniform sampler2D u_tex;
uniform float u_alpha;
uniform float u_force_opaque;
void main() {
    vec4 c = texture2D(u_tex, v_uv);
    c.a = max(c.a, u_force_opaque);
    gl_FragColor = c * u_alpha;
}
"#;

const BLIT_FRAG_GL33: &str = r#"#version 330 core
in vec2 v_uv;
uniform sampler2D u_tex;
uniform float u_alpha;
uniform float u_force_opaque;
out vec4 frag_color;
void main() {
    vec4 c = texture(u_tex, v_uv);
    c.a = max(c.a, u_force_opaque);
    frag_color = c * u_alpha;
}
"#;

const TEX_FRAG_GLES: &str = r#"#version 100
precision mediump float;
#ifdef GL_FRAGMENT_PRECISION_HIGH
varying highp vec2 v_uv;
#else
varying mediump vec2 v_uv;
#endif
uniform sampler2D u_tex;
uniform float u_force_opaque;
uniform float u_swap_rb;
uniform float u_alpha;
uniform int u_cf_mode;
uniform vec4 u_cf_color;
void main() {
    vec4 c = texture2D(u_tex, v_uv);
    if (u_swap_rb > 0.5) {
        c = vec4(c.b, c.g, c.r, c.a);
    }
    if (u_force_opaque > 0.5) {
        c.a = 1.0;
    }
    c = c * u_alpha;
    if (u_cf_mode != 0) {
        vec4 cf = vec4(u_cf_color.rgb * u_cf_color.a, u_cf_color.a);
        if (u_cf_mode == 1) c = cf * c.a;
        else if (u_cf_mode == 2) c = cf * c.a + c * (1.0 - cf.a);
        else if (u_cf_mode == 3) c = c * cf;
        else if (u_cf_mode == 4) c = cf + c * (1.0 - cf.a);
    }
    gl_FragColor = c;
}
"#;

const TEX_VERT_GL33: &str = r#"#version 330 core
layout(location = 0) in vec2 a_pos;
uniform mat3 u_matrix;
uniform vec2 u_viewport;
uniform float u_top_down;
uniform vec4 u_dst_rect;
uniform vec4 u_uv_rect;
out vec2 v_uv;
void main() {
    vec2 local = mix(u_dst_rect.xy, u_dst_rect.zw, a_pos);
    vec3 dev = u_matrix * vec3(local, 1.0);
    vec2 px = dev.xy / dev.z;
    float nx = (px.x / u_viewport.x) * 2.0 - 1.0;
    float ny = u_top_down > 0.5
        ? (px.y / u_viewport.y) * 2.0 - 1.0
        : 1.0 - (px.y / u_viewport.y) * 2.0;
    v_uv = mix(u_uv_rect.xy, u_uv_rect.zw, a_pos);
    gl_Position = vec4(nx, ny, 0.0, 1.0);
}
"#;

const TEX_FRAG_GL33: &str = r#"#version 330 core
in vec2 v_uv;
uniform sampler2D u_tex;
uniform float u_force_opaque;
uniform float u_swap_rb;
uniform float u_alpha;
uniform int u_cf_mode;
uniform vec4 u_cf_color;
out vec4 frag_color;
void main() {
    vec4 c = texture(u_tex, v_uv);
    if (u_swap_rb > 0.5) {
        c = vec4(c.b, c.g, c.r, c.a);
    }
    if (u_force_opaque > 0.5) {
        c.a = 1.0;
    }
    c = c * u_alpha;
    if (u_cf_mode != 0) {
        vec4 cf = vec4(u_cf_color.rgb * u_cf_color.a, u_cf_color.a);
        if (u_cf_mode == 1) c = cf * c.a;
        else if (u_cf_mode == 2) c = cf * c.a + c * (1.0 - cf.a);
        else if (u_cf_mode == 3) c = c * cf;
        else if (u_cf_mode == 4) c = cf + c * (1.0 - cf.a);
    }
    frag_color = c;
}
"#;

const BATCH_SOLID_VERT_GLES: &str = r#"#version 100
attribute vec2 a_pos;
attribute vec2 a_p;
attribute vec4 a_geo;
attribute vec4 a_color;
attribute float a_sw;
varying vec2 v_p;
varying vec4 v_geo;
varying vec4 v_color;
varying float v_sw;
void main() {
    v_p = a_p;
    v_geo = a_geo;
    v_color = a_color;
    v_sw = a_sw;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

// Analytic signed-distance rounded-rect coverage: one quad per rect/rrect/circle, after Skia's
// FillRRectOp idea and libbhoo's SDF shaders. v_geo = (half_w, half_h, radius, aa) where aa is
// local units per device pixel.
const BATCH_SOLID_FRAG_GLES: &str = r#"#version 100
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif
varying vec2 v_p;
varying vec4 v_geo;
varying vec4 v_color;
varying float v_sw;
void main() {
    vec2 q = abs(v_p) - (v_geo.xy - vec2(v_geo.z));
    float d = (v_geo.z <= 0.0)
        ? max(q.x, q.y)
        : length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - v_geo.z;
    if (v_sw > 0.0) d = abs(d) - v_sw;
    float cov = clamp(0.5 - d / v_geo.w, 0.0, 1.0);
    gl_FragColor = v_color * cov;
}
"#;

const BATCH_SOLID_VERT_GL33: &str = r#"#version 330 core
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_p;
layout(location = 2) in vec4 a_geo;
layout(location = 3) in vec4 a_color;
layout(location = 4) in float a_sw;
out vec2 v_p;
out vec4 v_geo;
out vec4 v_color;
out float v_sw;
void main() {
    v_p = a_p;
    v_geo = a_geo;
    v_color = a_color;
    v_sw = a_sw;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

const BATCH_SOLID_FRAG_GL33: &str = r#"#version 330 core
in vec2 v_p;
in vec4 v_geo;
in vec4 v_color;
in float v_sw;
out vec4 frag_color;
void main() {
    vec2 q = abs(v_p) - (v_geo.xy - vec2(v_geo.z));
    float d = (v_geo.z <= 0.0)
        ? max(q.x, q.y)
        : length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - v_geo.z;
    if (v_sw > 0.0) d = abs(d) - v_sw;
    float cov = clamp(0.5 - d / v_geo.w, 0.0, 1.0);
    frag_color = v_color * cov;
}
"#;

const BATCH_FLAT_VERT_GLES: &str = r#"#version 100
attribute vec2 a_pos;
attribute vec4 a_color;
varying vec4 v_color;
void main() {
    v_color = a_color;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

const BATCH_FLAT_FRAG_GLES: &str = r#"#version 100
precision mediump float;
varying vec4 v_color;
void main() {
    gl_FragColor = v_color;
}
"#;

const BATCH_FLAT_VERT_GL33: &str = r#"#version 330 core
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec4 a_color;
out vec4 v_color;
void main() {
    v_color = a_color;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

const BATCH_FLAT_FRAG_GL33: &str = r#"#version 330 core
in vec4 v_color;
out vec4 frag_color;
void main() {
    frag_color = v_color;
}
"#;

const BATCH_TEX_VERT_GLES: &str = r#"#version 100
attribute vec2 a_pos;
attribute vec2 a_uv;
attribute vec4 a_color;
attribute float a_tex;
#ifdef GL_FRAGMENT_PRECISION_HIGH
varying highp vec2 v_uv;
#else
varying mediump vec2 v_uv;
#endif
varying vec4 v_color;
varying float v_tex;
void main() {
    v_uv = a_uv;
    v_color = a_color;
    v_tex = a_tex;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

// Up to 8 textures per batch (Skia batches draws across textures through its texture proxies;
// here a per-vertex slot index selects the sampler).
const BATCH_TEX_FRAG_GLES: &str = r#"#version 100
precision mediump float;
#ifdef GL_FRAGMENT_PRECISION_HIGH
varying highp vec2 v_uv;
#else
varying mediump vec2 v_uv;
#endif
varying vec4 v_color;
varying float v_tex;
uniform sampler2D u_tex0;
uniform sampler2D u_tex1;
uniform sampler2D u_tex2;
uniform sampler2D u_tex3;
uniform sampler2D u_tex4;
uniform sampler2D u_tex5;
uniform sampler2D u_tex6;
uniform sampler2D u_tex7;
uniform int u_mode;
vec4 fetch(float i, vec2 uv) {
    if (i < 0.5) return texture2D(u_tex0, uv);
    if (i < 1.5) return texture2D(u_tex1, uv);
    if (i < 2.5) return texture2D(u_tex2, uv);
    if (i < 3.5) return texture2D(u_tex3, uv);
    if (i < 4.5) return texture2D(u_tex4, uv);
    if (i < 5.5) return texture2D(u_tex5, uv);
    if (i < 6.5) return texture2D(u_tex6, uv);
    return texture2D(u_tex7, uv);
}
void main() {
    vec4 c = fetch(v_tex, v_uv);
    if (u_mode == 1) {
        gl_FragColor = v_color * c.a;
    } else {
        gl_FragColor = c * v_color;
    }
}
"#;

const BATCH_TEX_VERT_GL33: &str = r#"#version 330 core
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_uv;
layout(location = 2) in vec4 a_color;
layout(location = 3) in float a_tex;
out vec2 v_uv;
out vec4 v_color;
flat out int v_tex;
void main() {
    v_uv = a_uv;
    v_color = a_color;
    v_tex = int(a_tex + 0.5);
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

const BATCH_TEX_FRAG_GL33: &str = r#"#version 330 core
in vec2 v_uv;
in vec4 v_color;
flat in int v_tex;
uniform sampler2D u_tex0;
uniform sampler2D u_tex1;
uniform sampler2D u_tex2;
uniform sampler2D u_tex3;
uniform sampler2D u_tex4;
uniform sampler2D u_tex5;
uniform sampler2D u_tex6;
uniform sampler2D u_tex7;
uniform int u_mode;
out vec4 frag_color;
vec4 fetch(int i, vec2 uv) {
    if (i == 0) return texture(u_tex0, uv);
    if (i == 1) return texture(u_tex1, uv);
    if (i == 2) return texture(u_tex2, uv);
    if (i == 3) return texture(u_tex3, uv);
    if (i == 4) return texture(u_tex4, uv);
    if (i == 5) return texture(u_tex5, uv);
    if (i == 6) return texture(u_tex6, uv);
    return texture(u_tex7, uv);
}
void main() {
    vec4 c = fetch(v_tex, v_uv);
    if (u_mode == 1) {
        frag_color = v_color * c.a;
    } else {
        frag_color = c * v_color;
    }
}
"#;

/// Maximum quads accumulated before an automatic flush (fits 16-bit indices).
const BATCH_MAX_QUADS: usize = 4096;

#[derive(Clone, Copy, PartialEq)]
struct BatchKey {
    textured: bool,
    flat: bool,
    mesh: bool,
    fbo: Option<glow::NativeFramebuffer>,
    w: i32,
    h: i32,
    scissor: Option<GlScissorRect>,
    stencil: bool,
    blend: BlendMode,
    tex: Option<glow::NativeTexture>,
    nearest: bool,
    tex_mode: i32,
}

struct Batch {
    key: Option<BatchKey>,
    verts: Vec<f32>,
    quads: usize,
    /// Triangle indices for `mesh` batches (flat-colour tessellated paths / strokes).
    indices: Vec<u16>,
    /// Texture slots (<= 8) for textured batches.
    textures: Vec<glow::NativeTexture>,
    /// Device-space union bounds `[l, t, r, b]` of all quads (for overlap-safe reordering).
    bbox: [f32; 4],
}

/// Up to two pending batches. The newer one may always be appended to; the older one only when
/// the new quad does not overlap the newer batch's bounds (Skia-style op reordering).
struct Batches {
    q: Vec<Batch>,
}

/// Coverage atlas for small complex paths (Skia's AtlasPathRenderer idea). Paths are rendered
/// once at 2x supersampling via stencil-then-cover; draws become batched textured quads whose
/// bilinear sampling resolves the 2x2 supersamples (anti-aliasing for free).
struct PathAtlas {
    target: GlRenderTarget,
    x: i32,
    y: i32,
    row_h: i32,
    entries: HashMap<u64, [i32; 4]>,
}

const ATLAS_SIZE: i32 = 1024;
const ATLAS_MAX_ENTRY: i32 = 100;

fn bbox_overlap(a: &[f32; 4], b: &[f32; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

struct GeomUniforms {
    matrix: Option<glow::UniformLocation>,
    viewport: Option<glow::UniformLocation>,
    top_down: Option<glow::UniformLocation>,
    paint_kind: Option<glow::UniformLocation>,
    color: Option<glow::UniformLocation>,
    grad_params: Option<glow::UniformLocation>,
    grad_inv_mat: Option<glow::UniformLocation>,
    grad_tile: Option<glow::UniformLocation>,
    grad_count: Option<glow::UniformLocation>,
    grad_colors: Option<glow::UniformLocation>,
    grad_positions: Option<glow::UniformLocation>,
    cf_mode: Option<glow::UniformLocation>,
    cf_color: Option<glow::UniformLocation>,
}

struct TexUniforms {
    matrix: Option<glow::UniformLocation>,
    viewport: Option<glow::UniformLocation>,
    top_down: Option<glow::UniformLocation>,
    dst_rect: Option<glow::UniformLocation>,
    uv_rect: Option<glow::UniformLocation>,
    tex: Option<glow::UniformLocation>,
    force_opaque: Option<glow::UniformLocation>,
    swap_rb: Option<glow::UniformLocation>,
    alpha: Option<glow::UniformLocation>,
    cf_mode: Option<glow::UniformLocation>,
    cf_color: Option<glow::UniformLocation>,
}

/// Native OpenGL / OpenGL ES 2D renderer powered by `glow`, Stencil-Then-Cover,
/// and [`PathTessellator`].
pub struct OpenGL2DRenderer {
    gl: glow::Context,
    is_es: bool,
    geom_prog: glow::NativeProgram,
    geom_u: GeomUniforms,
    tex_prog: glow::NativeProgram,
    tex_u: TexUniforms,
    blit_prog: glow::NativeProgram,
    blit_u: TexUniforms,
    copy_prog: glow::NativeProgram,
    copy_u: TexUniforms,
    vao: Option<glow::NativeVertexArray>,
    quad_vbo: glow::NativeBuffer,
    mesh_vbo: glow::NativeBuffer,
    mesh_ibo: glow::NativeBuffer,
    scratch_tex: Option<glow::NativeTexture>,
    scratch_w: i32,
    scratch_h: i32,
    tessellator: PathTessellator,
    solid_prog: glow::NativeProgram,
    flat_prog: glow::NativeProgram,
    btex_prog: glow::NativeProgram,
    btex_u_tex: Option<glow::UniformLocation>,
    btex_u_mode: Option<glow::UniformLocation>,
    batch_vbo: glow::NativeBuffer,
    batch_ibo: glow::NativeBuffer,
    batch: RefCell<Batches>,
    batching: bool,
    cpu_masks: bool,
    /// Tessellation cache (Skia caches path geometry in its resource cache): key = path hash +
    /// style + quantised scale. `None` records "path is not convex" so it isn't re-classified.
    mesh_cache: RefCell<HashMap<u64, Option<Rc<TessMesh>>>>,
    /// Flattened triangle-fan cache for stencil-then-cover paths and path clips.
    fan_cache: RefCell<HashMap<u64, Rc<Vec<f32>>>>,
    atlas: RefCell<Option<PathAtlas>>,
}

impl OpenGL2DRenderer {
    /// Create a native OpenGL / GLES 2D renderer from a C symbol loader function.
    ///
    /// # Safety
    /// A valid OpenGL 3.3+ or OpenGL ES 2.0+ context must be current on this thread.
    pub unsafe fn from_loader_fn<F>(loader: F) -> Result<Self, String>
    where
        F: FnMut(&str) -> *const c_void,
    {
        let gl = unsafe { glow::Context::from_loader_function(loader) };
        unsafe { Self::from_glow_context(gl) }
    }

    /// Create a native OpenGL / GLES 2D renderer from a C `getProc(const char*)` pointer.
    ///
    /// # Safety
    /// A valid OpenGL / GLES context must be current on this thread.
    pub unsafe fn from_c_get_proc(
        get_proc: unsafe extern "C" fn(*const c_char) -> *mut c_void,
    ) -> Result<Self, String> {
        unsafe {
            Self::from_loader_fn(|name| {
                let Ok(cname) = CString::new(name) else {
                    return std::ptr::null();
                };
                get_proc(cname.as_ptr()) as *const c_void
            })
        }
    }

    /// Wrap an existing `glow::Context`.
    ///
    /// # Safety
    /// The `glow::Context` must be current on this thread.
    pub unsafe fn from_glow_context(gl: glow::Context) -> Result<Self, String> {
        let version = unsafe { gl.get_parameter_string(glow::VERSION) };
        let is_es = version.contains("OpenGL ES");
        let (gv, gf, tv, tf) = if is_es {
            (GEOM_VERT_GLES, GEOM_FRAG_GLES, TEX_VERT_GLES, TEX_FRAG_GLES)
        } else {
            (GEOM_VERT_GL33, GEOM_FRAG_GL33, TEX_VERT_GL33, TEX_FRAG_GL33)
        };

        let geom_prog = unsafe { compile_program(&gl, gv, gf, is_es, &["a_pos"])? };
        let tex_prog = unsafe { compile_program(&gl, tv, tf, is_es, &["a_pos"])? };
        let (sv, sf, bv, bf) = if is_es {
            (
                BATCH_SOLID_VERT_GLES,
                BATCH_SOLID_FRAG_GLES,
                BATCH_TEX_VERT_GLES,
                BATCH_TEX_FRAG_GLES,
            )
        } else {
            (
                BATCH_SOLID_VERT_GL33,
                BATCH_SOLID_FRAG_GL33,
                BATCH_TEX_VERT_GL33,
                BATCH_TEX_FRAG_GL33,
            )
        };
        let solid_prog = unsafe {
            compile_program(
                &gl,
                sv,
                sf,
                is_es,
                &["a_pos", "a_p", "a_geo", "a_color", "a_sw"],
            )?
        };
        let flat_prog = if is_es {
            unsafe {
                compile_program(
                    &gl,
                    BATCH_FLAT_VERT_GLES,
                    BATCH_FLAT_FRAG_GLES,
                    true,
                    &["a_pos", "a_color"],
                )?
            }
        } else {
            unsafe {
                compile_program(
                    &gl,
                    BATCH_FLAT_VERT_GL33,
                    BATCH_FLAT_FRAG_GL33,
                    false,
                    &["a_pos", "a_color"],
                )?
            }
        };
        let btex_prog =
            unsafe { compile_program(&gl, bv, bf, is_es, &["a_pos", "a_uv", "a_color", "a_tex"])? };
        let btex_u_tex = unsafe { gl.get_uniform_location(btex_prog, "u_tex0") };
        unsafe {
            gl.use_program(Some(btex_prog));
            for i in 0..8 {
                let loc = gl.get_uniform_location(btex_prog, &format!("u_tex{i}"));
                gl.uniform_1_i32(loc.as_ref(), i);
            }
            gl.use_program(None);
        }
        let btex_u_mode = unsafe { gl.get_uniform_location(btex_prog, "u_mode") };
        let batch_vbo = unsafe {
            gl.create_buffer()
                .map_err(|e| format!("create batch_vbo: {e}"))?
        };

        let geom_u = unsafe {
            GeomUniforms {
                matrix: gl.get_uniform_location(geom_prog, "u_matrix"),
                viewport: gl.get_uniform_location(geom_prog, "u_viewport"),
                top_down: gl.get_uniform_location(geom_prog, "u_top_down"),
                paint_kind: gl.get_uniform_location(geom_prog, "u_paint_kind"),
                color: gl.get_uniform_location(geom_prog, "u_color"),
                grad_params: gl.get_uniform_location(geom_prog, "u_grad_params"),
                grad_inv_mat: gl.get_uniform_location(geom_prog, "u_grad_inv_mat"),
                grad_tile: gl.get_uniform_location(geom_prog, "u_grad_tile"),
                grad_count: gl.get_uniform_location(geom_prog, "u_grad_count"),
                grad_colors: gl.get_uniform_location(geom_prog, "u_grad_colors"),
                grad_positions: gl.get_uniform_location(geom_prog, "u_grad_positions"),
                cf_mode: gl.get_uniform_location(geom_prog, "u_cf_mode"),
                cf_color: gl.get_uniform_location(geom_prog, "u_cf_color"),
            }
        };

        let copy_frag = if is_es {
            COPY_FRAG_GLES
        } else {
            COPY_FRAG_GL33
        };
        let copy_prog = unsafe { compile_program(&gl, tv, copy_frag, is_es, &["a_pos"])? };
        let blit_frag = if is_es {
            BLIT_FRAG_GLES
        } else {
            BLIT_FRAG_GL33
        };
        let blit_prog = unsafe { compile_program(&gl, tv, blit_frag, is_es, &["a_pos"])? };
        let uniforms = |tex_prog| unsafe {
            TexUniforms {
                matrix: gl.get_uniform_location(tex_prog, "u_matrix"),
                viewport: gl.get_uniform_location(tex_prog, "u_viewport"),
                top_down: gl.get_uniform_location(tex_prog, "u_top_down"),
                dst_rect: gl.get_uniform_location(tex_prog, "u_dst_rect"),
                uv_rect: gl.get_uniform_location(tex_prog, "u_uv_rect"),
                tex: gl.get_uniform_location(tex_prog, "u_tex"),
                force_opaque: gl.get_uniform_location(tex_prog, "u_force_opaque"),
                swap_rb: gl.get_uniform_location(tex_prog, "u_swap_rb"),
                alpha: gl.get_uniform_location(tex_prog, "u_alpha"),
                cf_mode: gl.get_uniform_location(tex_prog, "u_cf_mode"),
                cf_color: gl.get_uniform_location(tex_prog, "u_cf_color"),
            }
        };

        let tex_u = uniforms(tex_prog);
        let blit_u = uniforms(blit_prog);
        let copy_u = uniforms(copy_prog);
        let vao = if !is_es {
            unsafe { gl.create_vertex_array().ok() }
        } else {
            None
        };

        let quad_vbo = unsafe {
            let b = gl
                .create_buffer()
                .map_err(|e| format!("create quad_vbo: {e}"))?;
            if let Some(v) = vao {
                gl.bind_vertex_array(Some(v));
            }
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(b));
            let quad: [f32; 8] = [0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0];
            let bytes = std::slice::from_raw_parts(quad.as_ptr().cast::<u8>(), quad.len() * 4);
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            if vao.is_some() {
                gl.bind_vertex_array(None);
            }
            b
        };
        let mesh_vbo = unsafe {
            gl.create_buffer()
                .map_err(|e| format!("create mesh_vbo: {e}"))?
        };
        let mesh_ibo = unsafe {
            gl.create_buffer()
                .map_err(|e| format!("create mesh_ibo: {e}"))?
        };
        let batch_ibo = unsafe {
            let b = gl
                .create_buffer()
                .map_err(|e| format!("create batch_ibo: {e}"))?;
            let mut idx: Vec<u16> = Vec::with_capacity(BATCH_MAX_QUADS * 6);
            for q in 0..BATCH_MAX_QUADS as u16 {
                let o = q * 4;
                idx.extend_from_slice(&[o, o + 1, o + 2, o, o + 2, o + 3]);
            }
            if let Some(v) = vao {
                gl.bind_vertex_array(Some(v));
            }
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(b));
            let bytes = std::slice::from_raw_parts(idx.as_ptr().cast::<u8>(), idx.len() * 2);
            gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, None);
            if vao.is_some() {
                gl.bind_vertex_array(None);
            }
            b
        };
        let batching = std::env::var_os("SHIRAZ_GPU_NOBATCH").is_none();
        let cpu_masks = std::env::var("SHIRAZ_GPU_CPUMASK").map_or(true, |v| v != "0");

        Ok(Self {
            gl,
            is_es,
            geom_prog,
            geom_u,
            tex_prog,
            tex_u,
            blit_prog,
            blit_u,
            copy_prog,
            copy_u,
            vao,
            quad_vbo,
            mesh_vbo,
            mesh_ibo,
            scratch_tex: None,
            scratch_w: 0,
            scratch_h: 0,
            tessellator: PathTessellator::with_quality(TessQuality::HIGH),
            solid_prog,
            flat_prog,
            btex_prog,
            btex_u_tex,
            btex_u_mode,
            batch_vbo,
            batch_ibo,
            batch: RefCell::new(Batches { q: Vec::new() }),
            batching,
            cpu_masks,
            mesh_cache: RefCell::new(HashMap::new()),
            fan_cache: RefCell::new(HashMap::new()),
            atlas: RefCell::new(None),
        })
    }

    /// Whether the bound context is OpenGL ES.
    #[inline]
    #[must_use]
    pub const fn is_es(&self) -> bool {
        self.is_es
    }

    /// Access the underlying `glow::Context`.
    #[inline]
    #[must_use]
    pub const fn gl(&self) -> &glow::Context {
        &self.gl
    }

    /// Create a texture-backed render target. When `eager_fbo` is false, FBO and
    /// stencil attachments are deferred until the first draw onto this target.
    pub unsafe fn create_target(
        &self,
        width: i32,
        height: i32,
        eager_fbo: bool,
    ) -> Result<GlRenderTarget, String> {
        if width <= 0 || height <= 0 {
            return Err("Invalid GL render target dimensions".into());
        }
        let tex = unsafe {
            let t = self
                .gl
                .create_texture()
                .map_err(|e| format!("glCreateTexture: {e}"))?;
            self.gl.bind_texture(glow::TEXTURE_2D, Some(t));
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR as i32,
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR as i32,
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            self.gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            self.prepare_unpack();
            self.gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA as i32,
                width,
                height,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            self.gl.bind_texture(glow::TEXTURE_2D, None);
            t
        };
        let mut target = GlRenderTarget {
            tex,
            fbo: None,
            stencil_rbo: None,
            width,
            height,
            stencil_dirty: Cell::new(None),
            opaque: Cell::new(false),
        };
        if eager_fbo {
            unsafe { self.ensure_fbo(&mut target, true)? };
        }
        Ok(target)
    }

    /// Ensure `target` has an FBO (and optional `GL_STENCIL_INDEX8` renderbuffer).
    pub unsafe fn ensure_fbo(
        &self,
        target: &mut GlRenderTarget,
        need_stencil: bool,
    ) -> Result<glow::NativeFramebuffer, String> {
        unsafe {
            let fbo = match target.fbo {
                Some(f) => f,
                None => {
                    let f = self
                        .gl
                        .create_framebuffer()
                        .map_err(|e| format!("glCreateFramebuffer: {e}"))?;
                    self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(f));
                    self.gl.framebuffer_texture_2d(
                        glow::FRAMEBUFFER,
                        glow::COLOR_ATTACHMENT0,
                        glow::TEXTURE_2D,
                        Some(target.tex),
                        0,
                    );
                    let status = self.gl.check_framebuffer_status(glow::FRAMEBUFFER);
                    self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                    if status != glow::FRAMEBUFFER_COMPLETE {
                        self.gl.delete_framebuffer(f);
                        return Err(format!("Incomplete GL FBO: 0x{status:x}"));
                    }
                    target.fbo = Some(f);
                    f
                }
            };
            if need_stencil && target.stencil_rbo.is_none() {
                if let Ok(rbo) = self.gl.create_renderbuffer() {
                    self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                    self.gl.bind_renderbuffer(glow::RENDERBUFFER, Some(rbo));
                    self.gl.renderbuffer_storage(
                        glow::RENDERBUFFER,
                        glow::STENCIL_INDEX8,
                        target.width,
                        target.height,
                    );
                    self.gl.framebuffer_renderbuffer(
                        glow::FRAMEBUFFER,
                        glow::STENCIL_ATTACHMENT,
                        glow::RENDERBUFFER,
                        Some(rbo),
                    );
                    let status = self.gl.check_framebuffer_status(glow::FRAMEBUFFER);
                    self.gl.bind_renderbuffer(glow::RENDERBUFFER, None);
                    if status == glow::FRAMEBUFFER_COMPLETE {
                        self.gl.disable(glow::SCISSOR_TEST);
                        self.gl.stencil_mask(0xFF);
                        self.gl.clear_stencil(0);
                        self.gl.clear(glow::STENCIL_BUFFER_BIT);
                        target.stencil_rbo = Some(rbo);
                    } else {
                        self.gl.framebuffer_renderbuffer(
                            glow::FRAMEBUFFER,
                            glow::STENCIL_ATTACHMENT,
                            glow::RENDERBUFFER,
                            None,
                        );
                        self.gl.delete_renderbuffer(rbo);
                    }
                    self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                }
            }
            Ok(fbo)
        }
    }

    /// Destroy an offscreen render target.
    pub unsafe fn destroy_target(&self, target: GlRenderTarget) {
        unsafe { self.flush_batch() };
        unsafe {
            if let Some(rbo) = target.stencil_rbo {
                self.gl.delete_renderbuffer(rbo);
            }
            if let Some(fbo) = target.fbo {
                self.gl.delete_framebuffer(fbo);
            }
            self.gl.delete_texture(target.tex);
        }
    }

    /// Clear a framebuffer (`None` = default FBO 0) to an ARGB8888 color (premultiplied).
    pub unsafe fn clear(
        &self,
        fbo: Option<glow::NativeFramebuffer>,
        width: i32,
        height: i32,
        color_argb: u32,
    ) {
        unsafe { self.flush_batch() };
        let a = ((color_argb >> 24) & 0xff) as f32 / 255.0;
        let r = ((color_argb >> 16) & 0xff) as f32 / 255.0 * a;
        let g = ((color_argb >> 8) & 0xff) as f32 / 255.0 * a;
        let b = (color_argb & 0xff) as f32 / 255.0 * a;
        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
            self.gl.disable(glow::SCISSOR_TEST);
            self.gl.disable(glow::STENCIL_TEST);
            self.gl.viewport(0, 0, width, height);
            self.gl.clear_color(r, g, b, a);
            self.gl.stencil_mask(0xFF);
            self.gl.clear_stencil(0);
            self.gl
                .clear(glow::COLOR_BUFFER_BIT | glow::STENCIL_BUFFER_BIT);
        }
    }

    /// Clear the hardware path-clip stencil bit (`0x80`) on `target`.
    pub unsafe fn clear_stencil_clip(&self, target: &GlRenderTarget) {
        unsafe { self.flush_batch() };
        if let (Some(fbo), Some(_), Some([l, t, r, b])) =
            (target.fbo, target.stencil_rbo, target.stencil_dirty.get())
        {
            unsafe {
                self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                self.gl.enable(glow::SCISSOR_TEST);
                self.gl.scissor(l, t, (r - l).max(0), (b - t).max(0));
                self.gl.stencil_mask(0xFF);
                self.gl.clear_stencil(0);
                self.gl.clear(glow::STENCIL_BUFFER_BIT);
                self.gl.disable(glow::SCISSOR_TEST);
            }
            target.stencil_dirty.set(None);
        }
    }

    /// Write a hardware path clip into bit 7 (`0x80`) of `target`'s stencil buffer.
    ///
    /// Uses Stencil-Then-Cover in bits `0..6`, then resolves bit 7 (`0x80`) with
    /// either `Intersect` or `Difference` relative to any existing clip.
    pub unsafe fn apply_stencil_clip_path(
        &self,
        target: &mut GlRenderTarget,
        path: &Path,
        matrix: &Matrix,
        difference: bool,
        had_existing_clip: bool,
    ) -> bool {
        unsafe { self.flush_batch() };
        let Ok(fbo) = (unsafe { self.ensure_fbo(target, true) }) else {
            return false;
        };
        if target.stencil_rbo.is_none() {
            return false;
        }
        let fan = self.fan_for(path);
        if fan.is_empty() {
            return true;
        }
        let w = target.width;
        let h = target.height;
        let col_major = matrix_to_gl_col_major(matrix);
        let even_odd = matches!(
            path.fill_type(),
            FillType::EvenOdd | FillType::InverseEvenOdd
        );

        // Compute tight device-space bounding box of this clip path so we only touch
        // the affected tiles on tiled mobile GPUs (Adreno/Mali) instead of the whole screen!
        let dev_bounds = matrix.map_rect(&path.bounds());
        let sl = (dev_bounds.left.floor() as i32 - 2).clamp(0, w);
        let st = (dev_bounds.top.floor() as i32 - 2).clamp(0, h);
        let sr = (dev_bounds.right.ceil() as i32 + 2).clamp(0, w);
        let sb = (dev_bounds.bottom.ceil() as i32 + 2).clamp(0, h);

        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            self.gl.viewport(0, 0, w, h);
            self.gl.disable(glow::DEPTH_TEST);
            self.gl.disable(glow::CULL_FACE);
            self.gl.disable(glow::BLEND);
            self.gl.enable(glow::STENCIL_TEST);

            // Clear clip bit 7 globally only when starting a fresh clip;
            // always scissor winding-bit clears to the path's tight bounds.
            if !had_existing_clip {
                // Invariant: with no active clip the stencil buffer is all-zero, so a fresh
                // intersect clip needs no pre-clear (saves a full-surface clear per clip).
                if difference {
                    self.gl.disable(glow::SCISSOR_TEST);
                    self.gl.stencil_mask(0xFF);
                    self.gl.clear_stencil(CLIP_STENCIL_BIT as i32);
                    self.gl.clear(glow::STENCIL_BUFFER_BIT);
                    target.stencil_dirty.set(Some([0, 0, w, h]));
                } else {
                    target.stencil_dirty.set(Some([sl, st, sr, sb]));
                }
            } else {
                self.gl.enable(glow::SCISSOR_TEST);
                self.gl.scissor(sl, st, (sr - sl).max(0), (sb - st).max(0));
                self.gl.stencil_mask(WINDING_STENCIL_MASK);
                self.gl.clear_stencil(0);
                self.gl.clear(glow::STENCIL_BUFFER_BIT);
            }

            // Pass 1: Stencil path winding into bits 0..6 (scissored to tight path bounds!).
            self.gl.enable(glow::SCISSOR_TEST);
            self.gl.scissor(sl, st, (sr - sl).max(0), (sb - st).max(0));
            self.gl.color_mask(false, false, false, false);
            self.gl.stencil_mask(WINDING_STENCIL_MASK);
            self.gl.stencil_func(glow::ALWAYS, 0, WINDING_STENCIL_MASK);
            if even_odd {
                self.gl.stencil_op(glow::KEEP, glow::KEEP, glow::INVERT);
            } else {
                self.gl
                    .stencil_op_separate(glow::FRONT, glow::KEEP, glow::KEEP, glow::INCR_WRAP);
                self.gl
                    .stencil_op_separate(glow::BACK, glow::KEEP, glow::KEEP, glow::DECR_WRAP);
            }
            self.draw_raw_triangles(&fan[..], &col_major, w, h, true);

            // Pass 2: Combine bits 0..6 into clip bit 7 (0x80).
            let id_col = matrix_to_gl_col_major(&Matrix::IDENTITY);
            let tight_quad: [f32; 12] = [
                sl as f32, st as f32, sr as f32, st as f32, sr as f32, sb as f32, sl as f32,
                st as f32, sr as f32, sb as f32, sl as f32, sb as f32,
            ];
            let mut winding_already_clear = false;
            if !had_existing_clip && !difference {
                // Single resolve pass: where winding != 0 write 0x80 (sets clip bit and zeroes
                // the winding bits in one go): test (ref & 0x7F)=0 != (s & 0x7F).
                self.gl.stencil_mask(0xFF);
                self.gl.stencil_func(
                    glow::NOTEQUAL,
                    CLIP_STENCIL_BIT as i32,
                    WINDING_STENCIL_MASK,
                );
                self.gl.stencil_op(glow::KEEP, glow::KEEP, glow::REPLACE);
                self.draw_raw_triangles(&tight_quad, &id_col, w, h, true);
                winding_already_clear = true;
            } else if difference {
                // Clear bit 7 where winding != 0 inside tight bounds.
                self.gl.stencil_mask(CLIP_STENCIL_BIT);
                self.gl
                    .stencil_func(glow::NOTEQUAL, 0, WINDING_STENCIL_MASK);
                self.gl.stencil_op(glow::KEEP, glow::KEEP, glow::ZERO);
                self.draw_raw_triangles(&tight_quad, &id_col, w, h, true);
            } else {
                // Intersect with existing bit 7: clear it outside the path, but only inside
                // the region where the clip bit can be set (tracked dirty rect), not full screen.
                let [dl, dt, dr, db] = target.stencil_dirty.get().unwrap_or([0, 0, w, h]);
                self.gl.enable(glow::SCISSOR_TEST);
                self.gl.scissor(dl, dt, (dr - dl).max(0), (db - dt).max(0));
                let full_quad: [f32; 12] = [
                    dl as f32, dt as f32, dr as f32, dt as f32, dr as f32, db as f32, dl as f32,
                    dt as f32, dr as f32, db as f32, dl as f32, db as f32,
                ];
                self.gl.stencil_mask(CLIP_STENCIL_BIT);
                self.gl.stencil_func(glow::EQUAL, 0, WINDING_STENCIL_MASK);
                self.gl.stencil_op(glow::KEEP, glow::KEEP, glow::ZERO);
                self.draw_raw_triangles(&full_quad, &id_col, w, h, true);
            }

            // Clear winding bits 0..6 back to 0 (scissored to tight bounds!).
            if !winding_already_clear {
                self.gl.enable(glow::SCISSOR_TEST);
                self.gl.scissor(sl, st, (sr - sl).max(0), (sb - st).max(0));
                self.gl.stencil_mask(WINDING_STENCIL_MASK);
                self.gl.clear_stencil(0);
                self.gl.clear(glow::STENCIL_BUFFER_BIT);
            }

            self.gl.disable(glow::SCISSOR_TEST);
            self.gl.stencil_mask(0xFF);
            self.gl.color_mask(true, true, true, true);
            self.gl.disable(glow::STENCIL_TEST);
        }
        true
    }

    // SDL and the canvas share a context. A previous texture update can leave
    // a nonzero row stride, so even a correctly sized Rust slice would be too
    // short for GL. These transfers always use tightly packed client memory.
    unsafe fn prepare_unpack(&self) {
        unsafe {
            self.gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
            if !self.is_es || self.gl.version().major >= 3 {
                self.gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
            }
            if !self.is_es
                || self.gl.version().major >= 3
                || self
                    .gl
                    .supported_extensions()
                    .contains("GL_EXT_unpack_subimage")
            {
                self.gl.pixel_store_i32(glow::UNPACK_ROW_LENGTH, 0);
                self.gl.pixel_store_i32(glow::UNPACK_SKIP_ROWS, 0);
                self.gl.pixel_store_i32(glow::UNPACK_SKIP_PIXELS, 0);
            }
        }
    }

    /// Upload premultiplied RGBA8888 pixels directly into a `GlRenderTarget`'s backing texture.
    pub unsafe fn upload_target_rgba(&self, target: &GlRenderTarget, pixels: &[u8]) {
        unsafe { self.flush_batch() };
        unsafe {
            self.gl.active_texture(glow::TEXTURE0);
            self.gl.bind_texture(glow::TEXTURE_2D, Some(target.tex));
            self.prepare_unpack();
            self.gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                0,
                0,
                target.width,
                target.height,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(pixels)),
            );
            self.gl.bind_texture(glow::TEXTURE_2D, None);
        }
    }

    /// Upload RGBA8888 bytes into the reusable scratch texture and return it.
    pub unsafe fn upload_scratch_rgba(
        &mut self,
        width: i32,
        height: i32,
        pixels: &[u8],
    ) -> Result<glow::NativeTexture, String> {
        unsafe { self.flush_batch() };
        unsafe {
            let tex = match self.scratch_tex {
                Some(t) => t,
                None => {
                    let t = self
                        .gl
                        .create_texture()
                        .map_err(|e| format!("glCreateTexture: {e}"))?;
                    self.scratch_tex = Some(t);
                    self.scratch_w = 0;
                    self.scratch_h = 0;
                    t
                }
            };
            self.gl.active_texture(glow::TEXTURE0);
            self.gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            self.prepare_unpack();
            if self.scratch_w != width || self.scratch_h != height {
                self.gl.tex_parameter_i32(
                    glow::TEXTURE_2D,
                    glow::TEXTURE_MIN_FILTER,
                    glow::LINEAR as i32,
                );
                self.gl.tex_parameter_i32(
                    glow::TEXTURE_2D,
                    glow::TEXTURE_MAG_FILTER,
                    glow::LINEAR as i32,
                );
                self.gl.tex_parameter_i32(
                    glow::TEXTURE_2D,
                    glow::TEXTURE_WRAP_S,
                    glow::CLAMP_TO_EDGE as i32,
                );
                self.gl.tex_parameter_i32(
                    glow::TEXTURE_2D,
                    glow::TEXTURE_WRAP_T,
                    glow::CLAMP_TO_EDGE as i32,
                );
                self.gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA as i32,
                    width,
                    height,
                    0,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(pixels)),
                );
                self.scratch_w = width;
                self.scratch_h = height;
            } else {
                self.gl.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    0,
                    0,
                    width,
                    height,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(pixels)),
                );
            }
            Ok(tex)
        }
    }

    /// Read RGBA8888 premultiplied pixels from a render target.
    pub unsafe fn read_target_rgba(&self, target: &mut GlRenderTarget) -> Vec<u8> {
        unsafe { self.flush_batch() };
        let Ok(fbo) = (unsafe { self.ensure_fbo(target, false) }) else {
            return vec![0u8; (target.width as usize) * (target.height as usize) * 4];
        };
        let mut out = vec![0u8; (target.width as usize) * (target.height as usize) * 4];
        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            self.gl.pixel_store_i32(glow::PACK_ALIGNMENT, 4);
            if !self.is_es || self.gl.version().major >= 3 {
                self.gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            }
            if !self.is_es
                || self.gl.version().major >= 3
                || self
                    .gl
                    .supported_extensions()
                    .contains("GL_NV_pack_subimage")
            {
                self.gl.pixel_store_i32(glow::PACK_ROW_LENGTH, 0);
                self.gl.pixel_store_i32(glow::PACK_SKIP_ROWS, 0);
                self.gl.pixel_store_i32(glow::PACK_SKIP_PIXELS, 0);
            }
            self.gl.read_pixels(
                0,
                0,
                target.width,
                target.height,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut out)),
            );
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }
        out
    }

    /// Draw a tessellated 2D triangle mesh directly on the OpenGL / GLES GPU.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw_mesh(
        &self,
        fbo: Option<glow::NativeFramebuffer>,
        target_w: i32,
        target_h: i32,
        target_is_top_down: bool,
        mesh: &TessMesh,
        matrix: &Matrix,
        fill: &GlPaintFill,
        color_filter: GlColorFilter,
        blend_mode: BlendMode,
        scissor: Option<GlScissorRect>,
        stencil_clip_active: bool,
    ) {
        unsafe { self.flush_batch() };
        if mesh.vertices.is_empty() || mesh.indices.is_empty() || target_w <= 0 || target_h <= 0 {
            return;
        }
        let col_major = matrix_to_gl_col_major(matrix);
        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
            self.gl.viewport(0, 0, target_w, target_h);
            self.gl.disable(glow::DEPTH_TEST);
            self.gl.disable(glow::CULL_FACE);
            apply_scissor(&self.gl, scissor, target_h, target_is_top_down);
            apply_clip_stencil(&self.gl, stencil_clip_active);
            apply_blend_mode(&self.gl, blend_mode);

            self.bind_geom_uniforms(
                &col_major,
                target_w,
                target_h,
                target_is_top_down,
                fill,
                color_filter,
            );

            if let Some(v) = self.vao {
                self.gl.bind_vertex_array(Some(v));
            }
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.mesh_vbo));
            let vbytes = std::slice::from_raw_parts(
                mesh.vertices.as_ptr().cast::<u8>(),
                mesh.vertices.len() * std::mem::size_of::<TessVertex>(),
            );
            self.gl
                .buffer_data_u8_slice(glow::ARRAY_BUFFER, vbytes, glow::STREAM_DRAW);
            self.gl.enable_vertex_attrib_array(0);
            self.gl.vertex_attrib_pointer_f32(
                0,
                2,
                glow::FLOAT,
                false,
                std::mem::size_of::<TessVertex>() as i32,
                0,
            );

            self.gl
                .bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(self.mesh_ibo));
            if mesh.vertices.len() <= u16::MAX as usize {
                let idx16: Vec<u16> = mesh.indices.iter().map(|&i| i as u16).collect();
                let ibytes =
                    std::slice::from_raw_parts(idx16.as_ptr().cast::<u8>(), idx16.len() * 2);
                self.gl
                    .buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, ibytes, glow::STREAM_DRAW);
                self.gl
                    .draw_elements(glow::TRIANGLES, idx16.len() as i32, glow::UNSIGNED_SHORT, 0);
            } else {
                let ibytes = std::slice::from_raw_parts(
                    mesh.indices.as_ptr().cast::<u8>(),
                    mesh.indices.len() * 4,
                );
                self.gl
                    .buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, ibytes, glow::STREAM_DRAW);
                self.gl.draw_elements(
                    glow::TRIANGLES,
                    mesh.indices.len() as i32,
                    glow::UNSIGNED_INT,
                    0,
                );
            }

            self.gl.disable_vertex_attrib_array(0);
            self.gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, None);
            self.gl.bind_buffer(glow::ARRAY_BUFFER, None);
            if self.vao.is_some() {
                self.gl.bind_vertex_array(None);
            }
            self.gl.disable(glow::SCISSOR_TEST);
            self.gl.disable(glow::STENCIL_TEST);
            self.gl.disable(glow::BLEND);
            self.gl.use_program(None);
        }
    }

    /// Fill an arbitrary concave / multi-contour / holed [`Path`] on the GPU via
    /// **Stencil-Then-Cover** (supporting both `Winding` and `EvenOdd` fill rules,
    /// AND preserving any active hardware stencil path clip in bit 7!).
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw_path_stencil_cover(
        &self,
        target: &mut GlRenderTarget,
        path: &Path,
        matrix: &Matrix,
        fill: &GlPaintFill,
        color_filter: GlColorFilter,
        blend_mode: BlendMode,
        scissor: Option<GlScissorRect>,
        stencil_clip_active: bool,
    ) {
        unsafe { self.flush_batch() };
        let Ok(fbo) = (unsafe { self.ensure_fbo(target, true) }) else {
            return;
        };
        if target.stencil_rbo.is_none() {
            return;
        }
        let fan = self.fan_for(path);
        if fan.is_empty() {
            return;
        }
        let bounds = path.bounds();
        if bounds.is_empty() {
            return;
        }
        let w = target.width;
        let h = target.height;
        let col_major = matrix_to_gl_col_major(matrix);
        let even_odd = matches!(
            path.fill_type(),
            FillType::EvenOdd | FillType::InverseEvenOdd
        );

        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            self.gl.viewport(0, 0, w, h);
            self.gl.disable(glow::DEPTH_TEST);
            self.gl.disable(glow::CULL_FACE);
            apply_scissor(&self.gl, scissor, h, true);
            self.gl.enable(glow::STENCIL_TEST);

            // Pass 1: Stencil winding / even-odd into bits 0..6 (leaving clip bit 7 untouched!).
            self.gl.color_mask(false, false, false, false);
            self.gl.disable(glow::BLEND);
            self.gl.stencil_mask(WINDING_STENCIL_MASK);
            self.gl.stencil_func(glow::ALWAYS, 0, WINDING_STENCIL_MASK);
            if even_odd {
                self.gl.stencil_op(glow::KEEP, glow::KEEP, glow::INVERT);
            } else {
                self.gl
                    .stencil_op_separate(glow::FRONT, glow::KEEP, glow::KEEP, glow::INCR_WRAP);
                self.gl
                    .stencil_op_separate(glow::BACK, glow::KEEP, glow::KEEP, glow::DECR_WRAP);
            }
            self.draw_raw_triangles(&fan[..], &col_major, w, h, true);

            // Pass 2: Cover bounding box where winding != 0 (and clip bit 7 == 1 if active),
            // clearing winding bits 0..6 back to 0 as we cover!
            self.gl.color_mask(true, true, true, true);
            apply_blend_mode(&self.gl, blend_mode);
            self.gl.stencil_mask(WINDING_STENCIL_MASK);
            if stencil_clip_active {
                // Must have bit 7 set AND bits 0..6 != 0 -> value > 0x80 (i.e. 0x80 < s).
                self.gl
                    .stencil_func(glow::LESS, CLIP_STENCIL_BIT as i32, 0xFF);
            } else {
                self.gl
                    .stencil_func(glow::NOTEQUAL, 0, WINDING_STENCIL_MASK);
            }
            self.gl.stencil_op(glow::ZERO, glow::ZERO, glow::ZERO);

            self.bind_geom_uniforms(&col_major, w, h, true, fill, color_filter);
            let pad = 1.0;
            let cover: [f32; 12] = [
                bounds.left - pad,
                bounds.top - pad,
                bounds.right + pad,
                bounds.top - pad,
                bounds.right + pad,
                bounds.bottom + pad,
                bounds.left - pad,
                bounds.top - pad,
                bounds.right + pad,
                bounds.bottom + pad,
                bounds.left - pad,
                bounds.bottom + pad,
            ];
            self.draw_bound_raw_triangles(&cover);

            // If clip was active, fragments outside clip didn't pass cover's stencil test,
            // so ensure winding bits 0..6 are clean everywhere.
            if stencil_clip_active {
                self.gl.stencil_mask(WINDING_STENCIL_MASK);
                self.gl.clear_stencil(0);
                self.gl.clear(glow::STENCIL_BUFFER_BIT);
            }

            self.gl.stencil_mask(0xFF);
            self.gl.disable(glow::SCISSOR_TEST);
            self.gl.disable(glow::STENCIL_TEST);
            self.gl.disable(glow::BLEND);
            self.gl.use_program(None);
        }
    }

    /// Draw a [`Path`] (fill via Stencil-Then-Cover, stroke via `PathTessellator`) on the GPU.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw_path(
        &mut self,
        target: &mut GlRenderTarget,
        path: &Path,
        matrix: &Matrix,
        paint: &Paint,
        fill: &GlPaintFill,
        color_filter: GlColorFilter,
        scissor: Option<GlScissorRect>,
        stencil_clip_active: bool,
    ) {
        let style = paint.style();
        let blend = paint.blend_mode();
        if matches!(style, Style::Fill | Style::StrokeAndFill) {
            // Convex paths need no stencil: tessellate once and batch with other flat geometry
            // (Skia's AAConvexPathRenderer / TessellatingPathRenderer idea).
            let mut done = false;
            if self.batching && matches!(fill, GlPaintFill::Solid(_)) {
                if let Ok(fbo) = unsafe { self.ensure_fbo(target, stencil_clip_active) } {
                    let scale = batch_affine(matrix).map_or(1.0, |(_, sc)| sc);
                    let key = path_hash(path) ^ 0x1111 ^ u64::from((scale * 16.0) as u32) << 40;
                    let cached = match self.mesh_cache_get(key) {
                        Some(c) => c,
                        None => {
                            self.tessellator.set_view_matrix(matrix);
                            let m = self.tessellator.tessellate_fill_convex(path).map(Rc::new);
                            self.mesh_cache_put(key, m.clone());
                            m
                        }
                    };
                    if let Some(mesh) = cached {
                        done = unsafe {
                            self.try_batch_mesh(
                                fbo,
                                target.width,
                                target.height,
                                &mesh,
                                matrix,
                                blend,
                                fill,
                                color_filter,
                                scissor,
                                stencil_clip_active,
                            )
                        };
                    }
                }
            }
            if !done && matches!(style, Style::Fill) {
                done = unsafe {
                    self.try_atlas_path(
                        target,
                        path,
                        matrix,
                        paint,
                        fill,
                        color_filter,
                        scissor,
                        stencil_clip_active,
                        None,
                    )
                };
            }
            if !done {
                unsafe {
                    self.draw_path_stencil_cover(
                        target,
                        path,
                        matrix,
                        fill,
                        color_filter,
                        blend,
                        scissor,
                        stencil_clip_active,
                    );
                }
            }
        }
        if matches!(style, Style::Stroke | Style::StrokeAndFill) {
            let Ok(fbo) = (unsafe { self.ensure_fbo(target, stencil_clip_active) }) else {
                return;
            };
            let stroke_style = StrokeStyle {
                width: paint.stroke_width().max(1.0),
                miter_limit: paint.stroke_miter(),
                cap: match paint.stroke_cap() {
                    StrokeCap::Butt => TessCap::Butt,
                    StrokeCap::Round => TessCap::Round,
                    StrokeCap::Square => TessCap::Square,
                },
                join: match paint.stroke_join() {
                    StrokeJoin::Miter => TessJoin::Miter,
                    StrokeJoin::Round => TessJoin::Round,
                    StrokeJoin::Bevel => TessJoin::Bevel,
                },
            };
            let scale = batch_affine(matrix).map_or(1.0, |(_, sc)| sc);
            let mut key = path_hash(path) ^ 0x2222 ^ u64::from((scale * 16.0) as u32) << 40;
            fnv(&mut key, stroke_style.width.to_bits());
            fnv(&mut key, stroke_style.miter_limit.to_bits());
            fnv(&mut key, paint.stroke_cap() as u32);
            fnv(&mut key, paint.stroke_join() as u32);
            let mesh = match self.mesh_cache_get(key) {
                Some(Some(m)) => m,
                _ => {
                    self.tessellator.set_view_matrix(matrix);
                    let m = Rc::new(
                        self.tessellator
                            .tessellate_stroke_styled(path, &stroke_style),
                    );
                    self.mesh_cache_put(key, Some(m.clone()));
                    m
                }
            };
            if matches!(style, Style::Stroke)
                && unsafe {
                    self.try_atlas_path(
                        target,
                        path,
                        matrix,
                        paint,
                        fill,
                        color_filter,
                        scissor,
                        stencil_clip_active,
                        Some((
                            &mesh,
                            {
                                let hw = stroke_style.width * 0.5;
                                let m = if matches!(paint.stroke_join(), StrokeJoin::Miter) {
                                    paint.stroke_miter().clamp(1.5, 4.0)
                                } else {
                                    1.5
                                };
                                hw * m + 1.0
                            },
                            {
                                let mut sh = 0xabcdu64;
                                fnv(&mut sh, stroke_style.width.to_bits());
                                fnv(&mut sh, paint.stroke_miter().to_bits());
                                fnv(&mut sh, paint.stroke_cap() as u32);
                                fnv(&mut sh, paint.stroke_join() as u32);
                                sh
                            },
                        )),
                    )
                }
            {
                return;
            }
            if unsafe {
                self.try_batch_mesh(
                    fbo,
                    target.width,
                    target.height,
                    &mesh,
                    matrix,
                    blend,
                    fill,
                    color_filter,
                    scissor,
                    stencil_clip_active,
                )
            } {
                return;
            }
            unsafe {
                self.draw_mesh(
                    Some(fbo),
                    target.width,
                    target.height,
                    true,
                    &mesh,
                    matrix,
                    fill,
                    color_filter,
                    blend,
                    scissor,
                    stencil_clip_active,
                );
            }
        }
    }

    /// Draw a rectangle directly on the GPU.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw_rect(
        &mut self,
        target: &mut GlRenderTarget,
        rect: Rect,
        matrix: &Matrix,
        paint: &Paint,
        fill: &GlPaintFill,
        color_filter: GlColorFilter,
        scissor: Option<GlScissorRect>,
        stencil_clip_active: bool,
    ) {
        if paint.style() == Style::Fill {
            let Ok(fbo) = (unsafe { self.ensure_fbo(target, stencil_clip_active) }) else {
                return;
            };
            if unsafe {
                self.try_batch_solid(
                    fbo,
                    target.width,
                    target.height,
                    rect,
                    0.0,
                    matrix,
                    paint,
                    fill,
                    color_filter,
                    scissor,
                    stencil_clip_active,
                )
            } {
                return;
            }
            if unsafe {
                self.try_batch_lingrad_rect(
                    fbo,
                    target.width,
                    target.height,
                    rect,
                    matrix,
                    paint,
                    fill,
                    color_filter,
                    scissor,
                    stencil_clip_active,
                )
            } {
                return;
            }
            unsafe { self.flush_batch() };
            // Fast path: draw filled rect directly with 6 floats (no TessMesh/Vec/IBO allocation).
            let rect_tris: [f32; 12] = [
                rect.left,
                rect.top,
                rect.right,
                rect.top,
                rect.right,
                rect.bottom,
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
                rect.left,
                rect.bottom,
            ];
            let col_major = matrix_to_gl_col_major(matrix);
            unsafe {
                self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                self.gl.viewport(0, 0, target.width, target.height);
                self.gl.disable(glow::DEPTH_TEST);
                self.gl.disable(glow::CULL_FACE);
                apply_scissor(&self.gl, scissor, target.height, true);
                apply_clip_stencil(&self.gl, stencil_clip_active);
                apply_blend_mode(&self.gl, paint.blend_mode());
                self.bind_geom_uniforms(
                    &col_major,
                    target.width,
                    target.height,
                    true,
                    fill,
                    color_filter,
                );
                self.draw_bound_raw_triangles(&rect_tris);
                self.gl.disable(glow::SCISSOR_TEST);
                self.gl.disable(glow::STENCIL_TEST);
                self.gl.disable(glow::BLEND);
                self.gl.use_program(None);
            }
        } else {
            let mut pb = skia_rs_path::PathBuilder::new();
            pb.add_rect(&rect);
            let path = pb.build();
            unsafe {
                self.draw_path(
                    target,
                    &path,
                    matrix,
                    paint,
                    fill,
                    color_filter,
                    scissor,
                    stencil_clip_active,
                );
            }
        }
    }

    /// Draw a textured quad (image blit, tinted icon, DMABUF window, or presentation blit) on GPU.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw_texture_rect(
        &self,
        fbo: Option<glow::NativeFramebuffer>,
        target_w: i32,
        target_h: i32,
        target_is_top_down: bool,
        tex: glow::NativeTexture,
        dst_rect: [f32; 4],
        uv_rect: [f32; 4],
        matrix: &Matrix,
        force_opaque: bool,
        swap_rb: bool,
        alpha: f32,
        color_filter: GlColorFilter,
        blend_mode: BlendMode,
        nearest: bool,
        scissor: Option<GlScissorRect>,
        stencil_clip_active: bool,
    ) {
        if target_w <= 0 || target_h <= 0 {
            return;
        }
        if unsafe {
            self.try_batch_tex(
                fbo,
                target_w,
                target_h,
                target_is_top_down,
                tex,
                dst_rect,
                uv_rect,
                matrix,
                force_opaque,
                swap_rb,
                alpha,
                color_filter,
                blend_mode,
                nearest,
                scissor,
                stencil_clip_active,
            )
        } {
            return;
        }
        unsafe { self.flush_batch() };
        let col_major = matrix_to_gl_col_major(matrix);
        let (cf_mode, cf_c) = color_filter.encode();
        unsafe {
            self.gl.bind_framebuffer(glow::FRAMEBUFFER, fbo);
            self.gl.viewport(0, 0, target_w, target_h);
            self.gl.disable(glow::DEPTH_TEST);
            self.gl.disable(glow::CULL_FACE);
            apply_scissor(&self.gl, scissor, target_h, target_is_top_down);
            apply_clip_stencil(&self.gl, stencil_clip_active);
            apply_blend_mode(&self.gl, blend_mode);

            let (program, u) = if !swap_rb && color_filter == GlColorFilter::None {
                if alpha == 1.0 && !force_opaque {
                    (self.copy_prog, &self.copy_u)
                } else {
                    (self.blit_prog, &self.blit_u)
                }
            } else {
                (self.tex_prog, &self.tex_u)
            };
            self.gl.use_program(Some(program));
            self.gl.active_texture(glow::TEXTURE0);
            self.gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            let filter = if nearest {
                glow::NEAREST as i32
            } else {
                glow::LINEAR as i32
            };
            self.gl
                .tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, filter);
            self.gl
                .tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, filter);

            self.gl
                .uniform_matrix_3_f32_slice(u.matrix.as_ref(), false, &col_major);
            self.gl
                .uniform_2_f32(u.viewport.as_ref(), target_w as f32, target_h as f32);
            self.gl.uniform_1_f32(
                u.top_down.as_ref(),
                if target_is_top_down { 1.0 } else { 0.0 },
            );
            self.gl.uniform_4_f32(
                u.dst_rect.as_ref(),
                dst_rect[0],
                dst_rect[1],
                dst_rect[2],
                dst_rect[3],
            );
            self.gl.uniform_4_f32(
                u.uv_rect.as_ref(),
                uv_rect[0],
                uv_rect[1],
                uv_rect[2],
                uv_rect[3],
            );
            self.gl.uniform_1_i32(u.tex.as_ref(), 0);
            self.gl.uniform_1_f32(
                u.force_opaque.as_ref(),
                if force_opaque { 1.0 } else { 0.0 },
            );
            self.gl
                .uniform_1_f32(u.swap_rb.as_ref(), if swap_rb { 1.0 } else { 0.0 });
            self.gl.uniform_1_f32(u.alpha.as_ref(), alpha);
            self.gl.uniform_1_i32(u.cf_mode.as_ref(), cf_mode);
            self.gl
                .uniform_4_f32(u.cf_color.as_ref(), cf_c[0], cf_c[1], cf_c[2], cf_c[3]);

            if let Some(v) = self.vao {
                self.gl.bind_vertex_array(Some(v));
            }
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.quad_vbo));
            self.gl.enable_vertex_attrib_array(0);
            self.gl
                .vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 8, 0);
            self.gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);

            self.gl.disable_vertex_attrib_array(0);
            self.gl.bind_buffer(glow::ARRAY_BUFFER, None);
            if self.vao.is_some() {
                self.gl.bind_vertex_array(None);
            }
            self.gl.disable(glow::SCISSOR_TEST);
            self.gl.disable(glow::STENCIL_TEST);
            self.gl.disable(glow::BLEND);
            self.gl.bind_texture(glow::TEXTURE_2D, None);
            self.gl.use_program(None);
        }
    }

    /// Flush queued GPU commands.
    pub unsafe fn flush(&self) {
        unsafe { self.flush_batch() };
        unsafe {
            self.gl.flush();
        }
    }

    /// Destroy all GL resources owned by this renderer.
    pub unsafe fn shutdown(&mut self) {
        unsafe { self.flush_batch() };
        unsafe {
            if let Some(t) = self.scratch_tex.take() {
                self.gl.delete_texture(t);
            }
            self.gl.delete_buffer(self.quad_vbo);
            self.gl.delete_buffer(self.mesh_vbo);
            self.gl.delete_buffer(self.mesh_ibo);
            if let Some(v) = self.vao.take() {
                self.gl.delete_vertex_array(v);
            }
            self.gl.delete_program(self.geom_prog);
            self.gl.delete_program(self.tex_prog);
            self.gl.delete_program(self.blit_prog);
            self.gl.delete_program(self.copy_prog);
        }
    }

    unsafe fn bind_geom_uniforms(
        &self,
        col_major: &[f32; 9],
        target_w: i32,
        target_h: i32,
        target_is_top_down: bool,
        fill: &GlPaintFill,
        color_filter: GlColorFilter,
    ) {
        let (cf_mode, cf_c) = color_filter.encode();
        unsafe {
            self.gl.use_program(Some(self.geom_prog));
            self.gl
                .uniform_matrix_3_f32_slice(self.geom_u.matrix.as_ref(), false, col_major);
            self.gl.uniform_2_f32(
                self.geom_u.viewport.as_ref(),
                target_w as f32,
                target_h as f32,
            );
            self.gl.uniform_1_f32(
                self.geom_u.top_down.as_ref(),
                if target_is_top_down { 1.0 } else { 0.0 },
            );
            self.gl.uniform_1_i32(self.geom_u.cf_mode.as_ref(), cf_mode);
            self.gl.uniform_4_f32(
                self.geom_u.cf_color.as_ref(),
                cf_c[0],
                cf_c[1],
                cf_c[2],
                cf_c[3],
            );

            match fill {
                GlPaintFill::Solid(c) => {
                    self.gl.uniform_1_i32(self.geom_u.paint_kind.as_ref(), 0);
                    self.gl.uniform_4_f32(
                        self.geom_u.color.as_ref(),
                        c.r * c.a,
                        c.g * c.a,
                        c.b * c.a,
                        c.a,
                    );
                }
                GlPaintFill::LinearGradient {
                    start,
                    end,
                    colors,
                    positions,
                    tile_mode,
                    inv_local_matrix,
                } => {
                    self.gl.uniform_1_i32(self.geom_u.paint_kind.as_ref(), 1);
                    self.gl.uniform_4_f32(
                        self.geom_u.grad_params.as_ref(),
                        start[0],
                        start[1],
                        end[0],
                        end[1],
                    );
                    upload_gradient_uniforms(
                        &self.gl,
                        &self.geom_u,
                        colors,
                        positions,
                        *tile_mode,
                        inv_local_matrix,
                    );
                }
                GlPaintFill::RadialGradient {
                    center,
                    radius,
                    colors,
                    positions,
                    tile_mode,
                    inv_local_matrix,
                } => {
                    self.gl.uniform_1_i32(self.geom_u.paint_kind.as_ref(), 2);
                    self.gl.uniform_4_f32(
                        self.geom_u.grad_params.as_ref(),
                        center[0],
                        center[1],
                        *radius,
                        0.0,
                    );
                    upload_gradient_uniforms(
                        &self.gl,
                        &self.geom_u,
                        colors,
                        positions,
                        *tile_mode,
                        inv_local_matrix,
                    );
                }
            }
        }
    }

    unsafe fn draw_raw_triangles(
        &self,
        xy_verts: &[f32],
        col_major: &[f32; 9],
        w: i32,
        h: i32,
        top_down: bool,
    ) {
        unsafe {
            self.gl.use_program(Some(self.geom_prog));
            self.gl
                .uniform_matrix_3_f32_slice(self.geom_u.matrix.as_ref(), false, col_major);
            self.gl
                .uniform_2_f32(self.geom_u.viewport.as_ref(), w as f32, h as f32);
            self.gl.uniform_1_f32(
                self.geom_u.top_down.as_ref(),
                if top_down { 1.0 } else { 0.0 },
            );
            self.gl.uniform_1_i32(self.geom_u.paint_kind.as_ref(), 0);
            self.gl.uniform_1_i32(self.geom_u.cf_mode.as_ref(), 0);
            self.draw_bound_raw_triangles(xy_verts);
        }
    }

    unsafe fn draw_bound_raw_triangles(&self, xy_verts: &[f32]) {
        if xy_verts.len() < 6 {
            return;
        }
        unsafe {
            if let Some(v) = self.vao {
                self.gl.bind_vertex_array(Some(v));
            }
            self.gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.mesh_vbo));
            let bytes =
                std::slice::from_raw_parts(xy_verts.as_ptr().cast::<u8>(), xy_verts.len() * 4);
            self.gl
                .buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STREAM_DRAW);
            self.gl.enable_vertex_attrib_array(0);
            self.gl
                .vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 8, 0);
            self.gl
                .draw_arrays(glow::TRIANGLES, 0, (xy_verts.len() / 2) as i32);
            self.gl.disable_vertex_attrib_array(0);
            self.gl.bind_buffer(glow::ARRAY_BUFFER, None);
            if self.vao.is_some() {
                self.gl.bind_vertex_array(None);
            }
        }
    }
}

/// Flatten a [`Path`] into triangle-fan vertices `(anchor, p0, p1)` for
/// GPU Stencil-Then-Cover. Runs in O(N) with zero ear-clipping failures and
/// handles arbitrary concave polygons, holes, and multi-contour paths.
fn flatten_path_to_fan_verts(path: &Path) -> Vec<f32> {
    let mut out = Vec::new();
    let mut contour_start = Point::new(0.0, 0.0);
    let mut cur = Point::new(0.0, 0.0);
    let mut has_contour = false;

    let mut push_edge = |anchor: Point, a: Point, b: Point, dst: &mut Vec<f32>| {
        if (a.x - b.x).abs() < 1e-5 && (a.y - b.y).abs() < 1e-5 {
            return;
        }
        dst.extend_from_slice(&[anchor.x, anchor.y, a.x, a.y, b.x, b.y]);
    };

    for elem in path.iter() {
        match elem {
            PathElement::Move(p) => {
                if has_contour {
                    push_edge(contour_start, cur, contour_start, &mut out);
                }
                contour_start = p;
                cur = p;
                has_contour = true;
            }
            PathElement::Line(p) => {
                if has_contour {
                    push_edge(contour_start, cur, p, &mut out);
                    cur = p;
                }
            }
            PathElement::Quad(c, p) => {
                if has_contour {
                    let steps = curve_steps(cur, c, p);
                    let mut prev = cur;
                    for s in 1..=steps {
                        let t = s as f32 / steps as f32;
                        let u = 1.0 - t;
                        let pt = Point::new(
                            u * u * cur.x + 2.0 * u * t * c.x + t * t * p.x,
                            u * u * cur.y + 2.0 * u * t * c.y + t * t * p.y,
                        );
                        push_edge(contour_start, prev, pt, &mut out);
                        prev = pt;
                    }
                    cur = p;
                }
            }
            PathElement::Cubic(c1, c2, p) => {
                if has_contour {
                    let d1 = ((c1.x - cur.x).hypot(c1.y - cur.y))
                        + ((c2.x - c1.x).hypot(c2.y - c1.y))
                        + ((p.x - c2.x).hypot(p.y - c2.y));
                    let steps = (d1 / 4.0).ceil().clamp(4.0, 32.0) as usize;
                    let mut prev = cur;
                    for s in 1..=steps {
                        let t = s as f32 / steps as f32;
                        let u = 1.0 - t;
                        let pt = Point::new(
                            u * u * u * cur.x
                                + 3.0 * u * u * t * c1.x
                                + 3.0 * u * t * t * c2.x
                                + t * t * t * p.x,
                            u * u * u * cur.y
                                + 3.0 * u * u * t * c1.y
                                + 3.0 * u * t * t * c2.y
                                + t * t * t * p.y,
                        );
                        push_edge(contour_start, prev, pt, &mut out);
                        prev = pt;
                    }
                    cur = p;
                }
            }
            PathElement::Conic(c, p, w) => {
                if has_contour {
                    let steps = curve_steps(cur, c, p);
                    let mut prev = cur;
                    for s in 1..=steps {
                        let t = s as f32 / steps as f32;
                        let u = 1.0 - t;
                        let denom = u * u + 2.0 * u * t * w + t * t;
                        let pt = Point::new(
                            (u * u * cur.x + 2.0 * u * t * w * c.x + t * t * p.x) / denom,
                            (u * u * cur.y + 2.0 * u * t * w * c.y + t * t * p.y) / denom,
                        );
                        push_edge(contour_start, prev, pt, &mut out);
                        prev = pt;
                    }
                    cur = p;
                }
            }
            PathElement::Close => {
                if has_contour {
                    push_edge(contour_start, cur, contour_start, &mut out);
                    cur = contour_start;
                    has_contour = false;
                }
            }
        }
    }
    if has_contour {
        push_edge(contour_start, cur, contour_start, &mut out);
    }
    out
}

fn curve_steps(p0: Point, p1: Point, p2: Point) -> usize {
    let d = (p1.x - p0.x).hypot(p1.y - p0.y) + (p2.x - p1.x).hypot(p2.y - p1.y);
    (d / 4.0).ceil().clamp(4.0, 24.0) as usize
}

fn matrix_to_gl_col_major(m: &Matrix) -> [f32; 9] {
    let v = &m.values;
    [v[0], v[3], v[6], v[1], v[4], v[7], v[2], v[5], v[8]]
}

unsafe fn apply_scissor(
    gl: &glow::Context,
    scissor: Option<GlScissorRect>,
    target_h: i32,
    target_is_top_down: bool,
) {
    unsafe {
        if let Some([sl, st, sr, sb]) = scissor {
            let sw = (sr - sl).max(0);
            let sh = (sb - st).max(0);
            let sy = if target_is_top_down {
                st
            } else {
                target_h - sb
            };
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(sl, sy, sw, sh);
        } else {
            gl.disable(glow::SCISSOR_TEST);
        }
    }
}

unsafe fn apply_clip_stencil(gl: &glow::Context, active: bool) {
    unsafe {
        if active {
            gl.enable(glow::STENCIL_TEST);
            gl.stencil_mask(0x00);
            gl.stencil_func(glow::EQUAL, CLIP_STENCIL_BIT as i32, CLIP_STENCIL_BIT);
            gl.stencil_op(glow::KEEP, glow::KEEP, glow::KEEP);
        } else {
            gl.disable(glow::STENCIL_TEST);
        }
    }
}

unsafe fn apply_blend_mode(gl: &glow::Context, mode: BlendMode) {
    unsafe {
        if mode == BlendMode::Src {
            gl.disable(glow::BLEND);
            return;
        }
        gl.enable(glow::BLEND);
        gl.blend_equation(glow::FUNC_ADD);
        let (src, dst) = match mode {
            BlendMode::Clear => (glow::ZERO, glow::ZERO),
            BlendMode::Dst => (glow::ZERO, glow::ONE),
            BlendMode::SrcOver => (glow::ONE, glow::ONE_MINUS_SRC_ALPHA),
            BlendMode::DstOver => (glow::ONE_MINUS_DST_ALPHA, glow::ONE),
            BlendMode::SrcIn => (glow::DST_ALPHA, glow::ZERO),
            BlendMode::DstIn => (glow::ZERO, glow::SRC_ALPHA),
            BlendMode::SrcOut => (glow::ONE_MINUS_DST_ALPHA, glow::ZERO),
            BlendMode::DstOut => (glow::ZERO, glow::ONE_MINUS_SRC_ALPHA),
            BlendMode::SrcATop => (glow::DST_ALPHA, glow::ONE_MINUS_SRC_ALPHA),
            BlendMode::DstATop => (glow::ONE_MINUS_DST_ALPHA, glow::SRC_ALPHA),
            BlendMode::Xor => (glow::ONE_MINUS_DST_ALPHA, glow::ONE_MINUS_SRC_ALPHA),
            BlendMode::Plus => (glow::ONE, glow::ONE),
            BlendMode::Modulate => (glow::DST_COLOR, glow::ZERO),
            BlendMode::Screen => (glow::ONE, glow::ONE_MINUS_SRC_COLOR),
            _ => (glow::ONE, glow::ONE_MINUS_SRC_ALPHA),
        };
        gl.blend_func(src, dst);
    }
}

unsafe fn upload_gradient_uniforms(
    gl: &glow::Context,
    u: &GeomUniforms,
    colors: &[Color4f],
    positions: &[f32],
    tile_mode: TileMode,
    inv_local_matrix: &Matrix,
) {
    let count = colors.len().min(positions.len()).min(MAX_GRADIENT_STOPS);
    let mut flat_colors = [0.0f32; MAX_GRADIENT_STOPS * 4];
    let mut flat_pos = [0.0f32; MAX_GRADIENT_STOPS];
    for i in 0..count {
        flat_colors[i * 4] = colors[i].r;
        flat_colors[i * 4 + 1] = colors[i].g;
        flat_colors[i * 4 + 2] = colors[i].b;
        flat_colors[i * 4 + 3] = colors[i].a;
        flat_pos[i] = positions[i];
    }
    let tile_i = match tile_mode {
        TileMode::Clamp => 0,
        TileMode::Repeat => 1,
        TileMode::Mirror => 2,
        TileMode::Decal => 0,
    };
    let inv_col = matrix_to_gl_col_major(inv_local_matrix);
    unsafe {
        gl.uniform_matrix_3_f32_slice(u.grad_inv_mat.as_ref(), false, &inv_col);
        gl.uniform_1_i32(u.grad_tile.as_ref(), tile_i);
        gl.uniform_1_i32(u.grad_count.as_ref(), count as i32);
        gl.uniform_4_f32_slice(u.grad_colors.as_ref(), &flat_colors);
        gl.uniform_1_f32_slice(u.grad_positions.as_ref(), &flat_pos);
    }
}

unsafe fn compile_program(
    gl: &glow::Context,
    vert_src: &str,
    frag_src: &str,
    is_es: bool,
    attrs: &[&str],
) -> Result<glow::NativeProgram, String> {
    unsafe {
        let vs = gl
            .create_shader(glow::VERTEX_SHADER)
            .map_err(|e| format!("create vs: {e}"))?;
        gl.shader_source(vs, vert_src);
        gl.compile_shader(vs);
        if !gl.get_shader_compile_status(vs) {
            let log = gl.get_shader_info_log(vs);
            gl.delete_shader(vs);
            return Err(format!("vertex shader compile failed: {log}"));
        }
        let fs = gl
            .create_shader(glow::FRAGMENT_SHADER)
            .map_err(|e| format!("create fs: {e}"))?;
        gl.shader_source(fs, frag_src);
        gl.compile_shader(fs);
        if !gl.get_shader_compile_status(fs) {
            let log = gl.get_shader_info_log(fs);
            gl.delete_shader(vs);
            gl.delete_shader(fs);
            return Err(format!("fragment shader compile failed: {log}"));
        }
        let prog = gl
            .create_program()
            .map_err(|e| format!("create program: {e}"))?;
        gl.attach_shader(prog, vs);
        gl.attach_shader(prog, fs);
        if is_es {
            for (i, name) in attrs.iter().enumerate() {
                gl.bind_attrib_location(prog, i as u32, name);
            }
        }
        gl.link_program(prog);
        gl.delete_shader(vs);
        gl.delete_shader(fs);
        if !gl.get_program_link_status(prog) {
            let log = gl.get_program_info_log(prog);
            gl.delete_program(prog);
            return Err(format!("program link failed: {log}"));
        }
        Ok(prog)
    }
}

/// Affine decomposition used by the batcher; `None` for perspective/degenerate matrices.
fn batch_affine(m: &Matrix) -> Option<([f32; 6], f32)> {
    let v = &m.values;
    if v[6] != 0.0 || v[7] != 0.0 || (v[8] - 1.0).abs() > 1e-6 {
        return None;
    }
    let det = v[0] * v[4] - v[1] * v[3];
    if det.abs() < 1e-12 || !det.is_finite() {
        return None;
    }
    Some(([v[0], v[1], v[2], v[3], v[4], v[5]], det.abs().sqrt()))
}

/// Exact-area (signed-area accumulation) coverage rasteriser for the CPU path-mask atlas.
/// `fan` is the cached triangle-fan list (anchor, a, b); only the (a, b) edges are used.
/// Returns premultiplied white RGBA (all four channels = coverage).
fn cpu_coverage_mask(
    geom: &[f32],
    tri_mode: bool,
    lin: [f32; 4],
    origin: (f32, f32),
    off: (f32, f32),
    w: i32,
    h: i32,
    even_odd: bool,
) -> Vec<u8> {
    let (wu, hu) = (w as usize, h as usize);
    let stride = wu + 2;
    let mut acc = vec![0.0f32; stride * hu + 4];
    let map = |x: f32, y: f32| -> (f32, f32) {
        let (rx, ry) = (x - origin.0, y - origin.1);
        (
            lin[0] * rx + lin[1] * ry - off.0,
            lin[2] * rx + lin[3] * ry - off.1,
        )
    };
    let hf = h as f32;
    let mut line = |ax: f32, ay: f32, bx: f32, by: f32| {
        if ay == by {
            return;
        }
        let (dir, (x0, y0), (x1, y1)) = if ay < by {
            (1.0f32, (ax, ay), (bx, by))
        } else {
            (-1.0, (bx, by), (ax, ay))
        };
        if y1 <= 0.0 || y0 >= hf {
            return;
        }
        let dxdy = (x1 - x0) / (y1 - y0);
        let mut x = x0;
        if y0 < 0.0 {
            x -= y0 * dxdy;
        }
        let ystart = y0.max(0.0) as usize;
        let yend = (y1.ceil() as usize).min(hu);
        for y in ystart..yend {
            let row = y * stride;
            let dy = ((y + 1) as f32).min(y1) - (y as f32).max(y0);
            let xnext = x + dxdy * dy;
            let d = dy * dir;
            let (xa, xb) = if x < xnext { (x, xnext) } else { (xnext, x) };
            let xa = xa.clamp(0.0, (w - 1) as f32);
            let xb = xb.clamp(0.0, (w - 1) as f32);
            let x0f = xa.floor();
            let x0i = x0f as usize;
            let x1c = xb.ceil();
            let x1i = x1c as usize;
            if x1i <= x0i + 1 {
                let xmf = 0.5 * (xa + xb) - x0f;
                acc[row + x0i] += d - d * xmf;
                acc[row + x0i + 1] += d * xmf;
            } else {
                let s = 1.0 / (xb - xa);
                let x0fr = xa - x0f;
                let a0 = 0.5 * s * (1.0 - x0fr) * (1.0 - x0fr);
                let x1fr = xb - x1c + 1.0;
                let am = 0.5 * s * x1fr * x1fr;
                acc[row + x0i] += d * a0;
                if x1i == x0i + 2 {
                    acc[row + x0i + 1] += d * (1.0 - a0 - am);
                } else {
                    let a1 = s * (1.5 - x0fr);
                    acc[row + x0i + 1] += d * (a1 - a0);
                    for xi in (x0i + 2)..(x1i - 1) {
                        acc[row + xi] += d * s;
                    }
                    let a2 = a1 + (x1i - x0i - 3) as f32 * s;
                    acc[row + x1i - 1] += d * (1.0 - a2 - am);
                }
                acc[row + x1i] += d * am;
            }
            x = xnext;
        }
    };
    if tri_mode {
        // Triangle soup (stroke meshes): normalise winding so shared interior edges cancel and
        // overlaps saturate (coverage is clamped to 1).
        for t in geom.chunks_exact(6) {
            let (p0, p1, p2) = (map(t[0], t[1]), map(t[2], t[3]), map(t[4], t[5]));
            let area = (p1.0 - p0.0) * (p2.1 - p0.1) - (p2.0 - p0.0) * (p1.1 - p0.1);
            let (p1, p2) = if area < 0.0 { (p2, p1) } else { (p1, p2) };
            line(p0.0, p0.1, p1.0, p1.1);
            line(p1.0, p1.1, p2.0, p2.1);
            line(p2.0, p2.1, p0.0, p0.1);
        }
    } else {
        for t in geom.chunks_exact(6) {
            let (a, b) = (map(t[2], t[3]), map(t[4], t[5]));
            line(a.0, a.1, b.0, b.1);
        }
    }
    let mut out = vec![0u8; wu * hu * 4];
    for y in 0..hu {
        let mut sum = 0.0f32;
        for x in 0..wu {
            sum += acc[y * stride + x];
            let v = sum.abs();
            let cov = if even_odd {
                let m = v % 2.0;
                if m > 1.0 { 2.0 - m } else { m }
            } else {
                v.min(1.0)
            };
            let b = (cov * 255.0 + 0.5) as u8;
            let o = (y * wu + x) * 4;
            out[o] = b;
            out[o + 1] = b;
            out[o + 2] = b;
            out[o + 3] = b;
        }
    }
    out
}

fn fnv(h: &mut u64, v: u32) {
    *h = (*h ^ u64::from(v)).wrapping_mul(0x100_0000_01b3);
}

/// Stable hash of a path's geometry + fill type (positions by exact bit pattern).
fn path_hash(path: &Path) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    fnv(&mut h, path.fill_type() as u32);
    let pt = |h: &mut u64, p: Point| {
        fnv(h, p.x.to_bits());
        fnv(h, p.y.to_bits());
    };
    for e in path.iter() {
        match e {
            PathElement::Move(p) => {
                fnv(&mut h, 1);
                pt(&mut h, p);
            }
            PathElement::Line(p) => {
                fnv(&mut h, 2);
                pt(&mut h, p);
            }
            PathElement::Quad(c, p) => {
                fnv(&mut h, 3);
                pt(&mut h, c);
                pt(&mut h, p);
            }
            PathElement::Conic(c, p, w) => {
                fnv(&mut h, 4);
                pt(&mut h, c);
                pt(&mut h, p);
                fnv(&mut h, w.to_bits());
            }
            PathElement::Cubic(c1, c2, p) => {
                fnv(&mut h, 5);
                pt(&mut h, c1);
                pt(&mut h, c2);
                pt(&mut h, p);
            }
            PathElement::Close => fnv(&mut h, 6),
        }
    }
    h
}

impl OpenGL2DRenderer {
    fn mesh_cache_get(&self, key: u64) -> Option<Option<Rc<TessMesh>>> {
        self.mesh_cache.borrow().get(&key).cloned()
    }

    fn fan_for(&self, path: &Path) -> Rc<Vec<f32>> {
        let key = path_hash(path);
        if let Some(f) = self.fan_cache.borrow().get(&key) {
            return f.clone();
        }
        let f = Rc::new(flatten_path_to_fan_verts(path));
        let mut c = self.fan_cache.borrow_mut();
        if c.len() >= 512 {
            c.clear();
        }
        c.insert(key, f.clone());
        f
    }

    /// Try to draw a complex filled path through the coverage atlas. False if ineligible.
    #[allow(clippy::too_many_arguments)]
    unsafe fn try_atlas_path(
        &self,
        target: &mut GlRenderTarget,
        path: &Path,
        matrix: &Matrix,
        paint: &Paint,
        fill: &GlPaintFill,
        color_filter: GlColorFilter,
        scissor: Option<GlScissorRect>,
        stencil: bool,
        stroke: Option<(&TessMesh, f32, u64)>,
    ) -> bool {
        if !self.batching
            || color_filter != GlColorFilter::None
            || paint.blend_mode() != BlendMode::SrcOver
            || matches!(
                path.fill_type(),
                FillType::InverseWinding | FillType::InverseEvenOdd
            )
            || (stroke.is_some() && !self.cpu_masks)
        {
            return false;
        }
        let GlPaintFill::Solid(color) = fill else {
            return false;
        };
        let Some((m, _)) = batch_affine(matrix) else {
            return false;
        };
        let mut b = path.bounds();
        if let Some((mesh, pad, _)) = stroke {
            if mesh.vertices.is_empty() || mesh.vertices.len() > 6000 {
                return false;
            }
            b = Rect::new(b.left - pad, b.top - pad, b.right + pad, b.bottom + pad);
        }
        if b.is_empty() || !(b.right > b.left && b.bottom > b.top) {
            return false;
        }
        let (bw, bh) = (b.right - b.left, b.bottom - b.top);
        let (a, bq, c, d) = (m[0], m[1], m[3], m[4]);
        let mut bd = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for (x, y) in [(0.0, 0.0), (bw, 0.0), (bw, bh), (0.0, bh)] {
            let (px, py) = (a * x + bq * y, c * x + d * y);
            bd = [bd[0].min(px), bd[1].min(py), bd[2].max(px), bd[3].max(py)];
        }
        let (ew, eh) = (
            (bd[2] - bd[0]).ceil() as i32 + 3,
            (bd[3] - bd[1]).ceil() as i32 + 3,
        );
        if ew < 1 || eh < 1 || ew > ATLAS_MAX_ENTRY || eh > ATLAS_MAX_ENTRY {
            return false;
        }
        // Translation-invariant key: geometry relative to its bounds origin + linear part.
        let mut key = 0x9e37_79b9_7f4a_7c15u64;
        fnv(&mut key, path.fill_type() as u32);
        let q = |v: f32| (v * 64.0).round() as i32 as u32;
        for v in [a, bq, c, d] {
            fnv(&mut key, q(v));
        }
        let (ox, oy) = (b.left, b.top);
        let rel = |p: Point| Point::new(p.x - ox, p.y - oy);
        let mut h = key;
        if let Some((_, _, sh)) = stroke {
            fnv(&mut h, 0x57_0f_e5);
            fnv(&mut h, sh as u32);
            fnv(&mut h, (sh >> 32) as u32);
        }
        for e in path.iter() {
            let (tag, pts): (u32, [Option<Point>; 3]) = match e {
                PathElement::Move(p) => (1, [Some(rel(p)), None, None]),
                PathElement::Line(p) => (2, [Some(rel(p)), None, None]),
                PathElement::Quad(c1, p) => (3, [Some(rel(c1)), Some(rel(p)), None]),
                PathElement::Conic(c1, p, _) => (4, [Some(rel(c1)), Some(rel(p)), None]),
                PathElement::Cubic(c1, c2, p) => (5, [Some(rel(c1)), Some(rel(c2)), Some(rel(p))]),
                PathElement::Close => (6, [None, None, None]),
            };
            fnv(&mut h, tag);
            for p in pts.into_iter().flatten() {
                // Quantise to 1/16 px so float noise from different absolute positions still hits.
                fnv(&mut h, (p.x * 16.0).round() as i32 as u32);
                fnv(&mut h, (p.y * 16.0).round() as i32 as u32);
            }
        }
        let key = h ^ if self.cpu_masks {
            0x5bd1_e995_c0ff_ee11
        } else {
            0
        };
        let Ok(dst_fbo) = (unsafe { self.ensure_fbo(target, stencil) }) else {
            return false;
        };

        let mut atlas = match self.atlas.take() {
            Some(a) => a,
            None => {
                let Ok(t) = (unsafe { self.create_target(ATLAS_SIZE, ATLAS_SIZE, true) }) else {
                    return false;
                };
                if let Some(f) = t.fbo {
                    unsafe { self.clear(Some(f), ATLAS_SIZE, ATLAS_SIZE, 0) };
                }
                PathAtlas {
                    target: t,
                    x: 0,
                    y: 0,
                    row_h: 0,
                    entries: HashMap::new(),
                }
            }
        };
        let rect = if let Some(r) = atlas.entries.get(&key) {
            Some(*r)
        } else {
            let cpu = self.cpu_masks;
            let (tw, th) = if cpu { (ew, eh) } else { (ew * 2, eh * 2) };
            if atlas.x + tw > ATLAS_SIZE {
                atlas.x = 0;
                atlas.y += atlas.row_h;
                atlas.row_h = 0;
            }
            if atlas.y + th > ATLAS_SIZE {
                // Atlas full: evict everything (pending quads sampling it are flushed first).
                unsafe { self.flush_batch() };
                if let Some(f) = atlas.target.fbo {
                    unsafe { self.clear(Some(f), ATLAS_SIZE, ATLAS_SIZE, 0) };
                }
                atlas.entries.clear();
                atlas.x = 0;
                atlas.y = 0;
                atlas.row_h = 0;
            }
            let (rx, ry) = (atlas.x, atlas.y);
            atlas.x += tw;
            atlas.row_h = atlas.row_h.max(th);
            let r = [rx, ry, rx + tw, ry + th];
            if cpu {
                // CPU-assisted (Skia SoftwarePathRenderer-style): exact-area coverage computed on
                // the CPU and uploaded; no GPU render-pass break / stencil passes on a miss.
                let even_odd = matches!(
                    path.fill_type(),
                    FillType::EvenOdd | FillType::InverseEvenOdd
                );
                let mask = if let Some((mesh, _, _)) = stroke {
                    let mut tris: Vec<f32> = Vec::with_capacity(mesh.indices.len() * 2);
                    for t in mesh.indices.chunks_exact(3) {
                        for &i in t {
                            let p = mesh.vertices[i as usize].position;
                            tris.extend_from_slice(&[p[0], p[1]]);
                        }
                    }
                    cpu_coverage_mask(
                        &tris,
                        true,
                        [a, bq, c, d],
                        (ox, oy),
                        (bd[0] - 1.0, bd[1] - 1.0),
                        ew,
                        eh,
                        false,
                    )
                } else {
                    let fan = self.fan_for(path);
                    cpu_coverage_mask(
                        &fan,
                        false,
                        [a, bq, c, d],
                        (ox, oy),
                        (bd[0] - 1.0, bd[1] - 1.0),
                        ew,
                        eh,
                        even_odd,
                    )
                };
                unsafe {
                    self.gl.active_texture(glow::TEXTURE0);
                    self.gl
                        .bind_texture(glow::TEXTURE_2D, Some(atlas.target.tex));
                    self.prepare_unpack();
                    self.gl.tex_sub_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        rx,
                        ry,
                        ew,
                        eh,
                        glow::RGBA,
                        glow::UNSIGNED_BYTE,
                        glow::PixelUnpackData::Slice(Some(&mask)),
                    );
                    self.gl.bind_texture(glow::TEXTURE_2D, None);
                }
                atlas.entries.insert(key, r);
                Some(r)
            } else {
                if let Some(f) = atlas.target.fbo {
                    unsafe {
                        self.flush_batch();
                        self.clear_rect(f, r);
                    }
                }
                let tx = rx as f32 - 2.0 * (bd[0] - 1.0) - 2.0 * (a * ox + bq * oy);
                let ty = ry as f32 - 2.0 * (bd[1] - 1.0) - 2.0 * (c * ox + d * oy);
                let ma = Matrix {
                    values: [2.0 * a, 2.0 * bq, tx, 2.0 * c, 2.0 * d, ty, 0.0, 0.0, 1.0],
                };
                unsafe {
                    self.draw_path_stencil_cover(
                        &mut atlas.target,
                        path,
                        &ma,
                        &GlPaintFill::Solid(Color4f::new(1.0, 1.0, 1.0, 1.0)),
                        GlColorFilter::None,
                        BlendMode::SrcOver,
                        Some(r),
                        false,
                    );
                }
                atlas.entries.insert(key, r);
                Some(r)
            }
        };
        let tex = atlas.target.tex;
        self.atlas.replace(Some(atlas));
        let Some(r) = rect else {
            return false;
        };
        let p0x = m[0] * ox + m[1] * oy + m[2];
        let p0y = m[3] * ox + m[4] * oy + m[5];
        let dx = (p0x + bd[0] - 1.0).round();
        let dy = (p0y + bd[1] - 1.0).round();
        let s = ATLAS_SIZE as f32;
        unsafe {
            self.try_batch_tex(
                Some(dst_fbo),
                target.width,
                target.height,
                true,
                tex,
                [dx, dy, dx + ew as f32, dy + eh as f32],
                [
                    r[0] as f32 / s,
                    r[1] as f32 / s,
                    r[2] as f32 / s,
                    r[3] as f32 / s,
                ],
                &Matrix::IDENTITY,
                false,
                false,
                1.0,
                GlColorFilter::SrcIn(*color),
                BlendMode::SrcOver,
                false,
                scissor,
                stencil,
            )
        }
    }

    unsafe fn clear_rect(&self, fbo: glow::NativeFramebuffer, r: [i32; 4]) {
        let gl = &self.gl;
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(r[0], r[1], r[2] - r[0], r[3] - r[1]);
            gl.clear_color(0.0, 0.0, 0.0, 0.0);
            gl.clear(glow::COLOR_BUFFER_BIT);
            gl.disable(glow::SCISSOR_TEST);
        }
    }

    fn mesh_cache_put(&self, key: u64, mesh: Option<Rc<TessMesh>>) {
        let mut c = self.mesh_cache.borrow_mut();
        if c.len() >= 512 {
            c.clear();
        }
        c.insert(key, mesh);
    }
}

impl OpenGL2DRenderer {
    /// Enable/disable CPU-rasterised path masks (default on; `SHIRAZ_GPU_CPUMASK=0` disables).
    pub fn set_cpu_masks(&mut self, on: bool) {
        self.cpu_masks = on;
    }

    /// Flush all batched quads to the GL driver. Cheap no-op when nothing is pending.
    pub unsafe fn flush_batch(&self) {
        let queues = {
            let mut bs = self.batch.borrow_mut();
            if bs.q.is_empty() {
                return;
            }
            std::mem::take(&mut bs.q)
        };
        for b in queues {
            let Some(key) = b.key else { continue };
            if b.quads == 0 {
                continue;
            }
            unsafe { self.draw_batch(key, &b.verts, &b.indices, &b.textures, b.quads) };
        }
    }

    unsafe fn draw_batch(
        &self,
        key: BatchKey,
        verts: &[f32],
        indices: &[u16],
        textures: &[glow::NativeTexture],
        quads: usize,
    ) {
        let gl = &self.gl;
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, key.fbo);
            gl.viewport(0, 0, key.w, key.h);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::CULL_FACE);
            apply_scissor(gl, key.scissor, key.h, true);
            apply_clip_stencil(gl, key.stencil);
            apply_blend_mode(gl, key.blend);
            if let Some(v) = self.vao {
                gl.bind_vertex_array(Some(v));
            }
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.batch_vbo));
            let bytes = std::slice::from_raw_parts(verts.as_ptr().cast::<u8>(), verts.len() * 4);
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STREAM_DRAW);
            if key.textured {
                gl.use_program(Some(self.btex_prog));
                let f = if key.nearest {
                    glow::NEAREST
                } else {
                    glow::LINEAR
                } as i32;
                for (i, t) in textures.iter().enumerate() {
                    gl.active_texture(glow::TEXTURE0 + i as u32);
                    gl.bind_texture(glow::TEXTURE_2D, Some(*t));
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, f);
                    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, f);
                }
                gl.uniform_1_i32(self.btex_u_mode.as_ref(), key.tex_mode);
                for i in 0..4 {
                    gl.enable_vertex_attrib_array(i);
                }
                gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 36, 0);
                gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, 36, 8);
                gl.vertex_attrib_pointer_f32(2, 4, glow::FLOAT, false, 36, 16);
                gl.vertex_attrib_pointer_f32(3, 1, glow::FLOAT, false, 36, 32);
            } else if key.flat {
                gl.use_program(Some(self.flat_prog));
                for i in 0..2 {
                    gl.enable_vertex_attrib_array(i);
                }
                gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 24, 0);
                gl.vertex_attrib_pointer_f32(1, 4, glow::FLOAT, false, 24, 8);
            } else {
                gl.use_program(Some(self.solid_prog));
                for i in 0..5 {
                    gl.enable_vertex_attrib_array(i);
                }
                gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 52, 0);
                gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, 52, 8);
                gl.vertex_attrib_pointer_f32(2, 4, glow::FLOAT, false, 52, 16);
                gl.vertex_attrib_pointer_f32(3, 4, glow::FLOAT, false, 52, 32);
                gl.vertex_attrib_pointer_f32(4, 1, glow::FLOAT, false, 52, 48);
            }
            if key.mesh {
                gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(self.mesh_ibo));
                let ib =
                    std::slice::from_raw_parts(indices.as_ptr().cast::<u8>(), indices.len() * 2);
                gl.buffer_data_u8_slice(glow::ELEMENT_ARRAY_BUFFER, ib, glow::STREAM_DRAW);
                gl.draw_elements(
                    glow::TRIANGLES,
                    indices.len() as i32,
                    glow::UNSIGNED_SHORT,
                    0,
                );
            } else {
                gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(self.batch_ibo));
                gl.draw_elements(glow::TRIANGLES, (quads * 6) as i32, glow::UNSIGNED_SHORT, 0);
            }
            for i in 0..5 {
                gl.disable_vertex_attrib_array(i);
            }
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            if self.vao.is_some() {
                gl.bind_vertex_array(None);
            }
            if key.textured {
                for i in 0..textures.len() {
                    gl.active_texture(glow::TEXTURE0 + i as u32);
                    gl.bind_texture(glow::TEXTURE_2D, None);
                }
                gl.active_texture(glow::TEXTURE0);
            }
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::STENCIL_TEST);
            gl.disable(glow::BLEND);
            gl.use_program(None);
        }
    }

    /// Pick (or create) the pending batch for `key`, flushing when reordering would be unsafe.
    unsafe fn batch_prepare(&self, key: BatchKey, bbox: [f32; 4]) -> usize {
        {
            let mut bs = self.batch.borrow_mut();
            let n = bs.q.len();
            let found = (0..n)
                .rev()
                .find(|&i| bs.q[i].key == Some(key) && bs.q[i].quads < BATCH_MAX_QUADS);
            if let Some(i) = found {
                if (i + 1..n).all(|j| !bbox_overlap(&bs.q[j].bbox, &bbox)) {
                    let b = &mut bs.q[i].bbox;
                    *b = [
                        b[0].min(bbox[0]),
                        b[1].min(bbox[1]),
                        b[2].max(bbox[2]),
                        b[3].max(bbox[3]),
                    ];
                    return i;
                }
            } else if n < 2 {
                bs.q.push(Batch {
                    key: Some(key),
                    verts: Vec::new(),
                    quads: 0,
                    indices: Vec::new(),
                    textures: Vec::new(),
                    bbox,
                });
                return n;
            }
        }
        unsafe { self.flush_batch() };
        let mut bs = self.batch.borrow_mut();
        bs.q.push(Batch {
            key: Some(key),
            verts: Vec::new(),
            quads: 0,
            indices: Vec::new(),
            textures: Vec::new(),
            bbox,
        });
        0
    }

    /// Queue a solid (rounded) rect quad. Returns false if the draw is not batchable.
    #[allow(clippy::too_many_arguments)]
    unsafe fn try_batch_solid(
        &self,
        fbo: glow::NativeFramebuffer,
        w: i32,
        h: i32,
        rect: Rect,
        radius: f32,
        matrix: &Matrix,
        paint: &Paint,
        fill: &GlPaintFill,
        color_filter: GlColorFilter,
        scissor: Option<GlScissorRect>,
        stencil: bool,
    ) -> bool {
        let stroke = paint.style() == Style::Stroke;
        if !self.batching
            || !matches!(paint.style(), Style::Fill | Style::Stroke)
            || color_filter != GlColorFilter::None
        {
            return false;
        }
        let GlPaintFill::Solid(c) = fill else {
            return false;
        };
        let Some((m, scale)) = batch_affine(matrix) else {
            return false;
        };
        if !(rect.right > rect.left && rect.bottom > rect.top) {
            return false;
        }
        // Analytic stroked rrect/circle ring (Skia strokes rrects analytically too): needs a
        // similarity transform so the ring width stays uniform, and rounded geometry.
        let mut sw = 0.0f32;
        if stroke {
            let sim = (m[0] * m[0] + m[3] * m[3] - m[1] * m[1] - m[4] * m[4]).abs()
                < 1e-3 * scale * scale
                && (m[0] * m[1] + m[3] * m[4]).abs() < 1e-3 * scale * scale;
            if radius <= 0.0 || !sim {
                return false;
            }
            sw = paint.stroke_width().max(1.0 / scale) * 0.5;
        }
        let flat = !stroke && radius <= 0.0 && m[1] == 0.0 && m[3] == 0.0;
        let key = BatchKey {
            textured: false,
            flat,
            mesh: false,
            fbo: Some(fbo),
            w,
            h,
            scissor,
            stencil,
            blend: paint.blend_mode(),
            tex: None,
            nearest: false,
            tex_mode: 0,
        };
        let aa = 1.0 / scale;
        let (hw, hh) = (
            (rect.right - rect.left) * 0.5,
            (rect.bottom - rect.top) * 0.5,
        );
        let (cx, cy) = (rect.left + hw, rect.top + hh);
        let r = radius.clamp(0.0, hw.min(hh));
        let col = [c.r * c.a, c.g * c.a, c.b * c.a, c.a];
        let (ex, ey) = if flat {
            (hw, hh)
        } else {
            (hw + sw + aa, hh + sw + aa)
        };
        let (iw, ih) = (2.0 / w as f32, 2.0 / h as f32);
        let corners = [(-ex, -ey), (ex, -ey), (ex, ey), (-ex, ey)];
        let mut bb = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for (lx, ly) in corners {
            let (x, y) = (cx + lx, cy + ly);
            let dx = m[0] * x + m[1] * y + m[2];
            let dy = m[3] * x + m[4] * y + m[5];
            bb = [bb[0].min(dx), bb[1].min(dy), bb[2].max(dx), bb[3].max(dy)];
        }
        let qi = unsafe { self.batch_prepare(key, bb) };
        let mut bs = self.batch.borrow_mut();
        let b = &mut bs.q[qi];
        for (lx, ly) in corners {
            let (x, y) = (cx + lx, cy + ly);
            let dx = m[0] * x + m[1] * y + m[2];
            let dy = m[3] * x + m[4] * y + m[5];
            if flat {
                b.verts.extend_from_slice(&[
                    dx * iw - 1.0,
                    dy * ih - 1.0,
                    col[0],
                    col[1],
                    col[2],
                    col[3],
                ]);
                continue;
            }
            b.verts.extend_from_slice(&[
                dx * iw - 1.0,
                dy * ih - 1.0,
                lx,
                ly,
                hw,
                hh,
                r,
                aa,
                col[0],
                col[1],
                col[2],
                col[3],
                sw,
            ]);
        }
        b.quads += 1;
        true
    }

    /// Queue a flat-colour tessellated triangle mesh (strokes, convex fills). False if unbatchable.
    #[allow(clippy::too_many_arguments)]
    unsafe fn try_batch_mesh(
        &self,
        fbo: glow::NativeFramebuffer,
        w: i32,
        h: i32,
        mesh: &TessMesh,
        matrix: &Matrix,
        blend: BlendMode,
        fill: &GlPaintFill,
        color_filter: GlColorFilter,
        scissor: Option<GlScissorRect>,
        stencil: bool,
    ) -> bool {
        if !self.batching || color_filter != GlColorFilter::None {
            return false;
        }
        let GlPaintFill::Solid(c) = fill else {
            return false;
        };
        let Some((m, _)) = batch_affine(matrix) else {
            return false;
        };
        let nv = mesh.vertices.len();
        if nv == 0 || mesh.indices.is_empty() || nv > 20000 || mesh.indices.len() > 60000 {
            return false;
        }
        let key = BatchKey {
            textured: false,
            flat: true,
            mesh: true,
            fbo: Some(fbo),
            w,
            h,
            scissor,
            stencil,
            blend,
            tex: None,
            nearest: false,
            tex_mode: 0,
        };
        let (iw, ih) = (2.0 / w as f32, 2.0 / h as f32);
        let col = [c.r * c.a, c.g * c.a, c.b * c.a, c.a];
        let mut bb = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        let mut dev: Vec<[f32; 2]> = Vec::with_capacity(nv);
        for v in &mesh.vertices {
            let (x, y) = (v.position[0], v.position[1]);
            let dx = m[0] * x + m[1] * y + m[2];
            let dy = m[3] * x + m[4] * y + m[5];
            bb = [bb[0].min(dx), bb[1].min(dy), bb[2].max(dx), bb[3].max(dy)];
            dev.push([dx, dy]);
        }
        let mut qi = unsafe { self.batch_prepare(key, bb) };
        {
            let bs = self.batch.borrow();
            if bs.q[qi].verts.len() / 6 + nv > 60000 {
                drop(bs);
                unsafe { self.flush_batch() };
                qi = unsafe { self.batch_prepare(key, bb) };
            }
        }
        let mut bs = self.batch.borrow_mut();
        let b = &mut bs.q[qi];
        let base = (b.verts.len() / 6) as u32;
        for d in &dev {
            b.verts.extend_from_slice(&[
                d[0] * iw - 1.0,
                d[1] * ih - 1.0,
                col[0],
                col[1],
                col[2],
                col[3],
            ]);
        }
        for &i in &mesh.indices {
            b.indices.push((base + i) as u16);
        }
        b.quads += 1;
        true
    }

    /// Axis-aligned linear gradient rect as a batched strip mesh with per-vertex
    /// premultiplied colours (piecewise-linear == the shader's stop interpolation).
    #[allow(clippy::too_many_arguments)]
    unsafe fn try_batch_lingrad_rect(
        &self,
        fbo: glow::NativeFramebuffer,
        w: i32,
        h: i32,
        rect: Rect,
        matrix: &Matrix,
        paint: &Paint,
        fill: &GlPaintFill,
        color_filter: GlColorFilter,
        scissor: Option<GlScissorRect>,
        stencil: bool,
    ) -> bool {
        if !self.batching || color_filter != GlColorFilter::None {
            return false;
        }
        let GlPaintFill::LinearGradient {
            start,
            end,
            colors,
            positions,
            tile_mode,
            inv_local_matrix,
        } = fill
        else {
            return false;
        };
        if *tile_mode != TileMode::Clamp
            || colors.is_empty()
            || colors.len() != positions.len()
            || colors.len() > 16
        {
            return false;
        }
        let iv = &inv_local_matrix.values;
        let ident = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        if iv
            .iter()
            .zip(ident.iter())
            .any(|(a, b)| (a - b).abs() > 1e-6)
        {
            return false;
        }
        let Some((m, _)) = batch_affine(matrix) else {
            return false;
        };
        if m[1] != 0.0 || m[3] != 0.0 || !matches!(paint.blend_mode(), BlendMode::SrcOver) {
            return false;
        }
        if positions.windows(2).any(|p| p[1] < p[0]) {
            return false;
        }
        let horiz = start[1] == end[1] && start[0] != end[0];
        let vert = start[0] == end[0] && start[1] != end[1];
        if !horiz && !vert {
            return false;
        }
        let (a0, a1, lo, hi) = if horiz {
            (start[0], end[0], rect.left, rect.right)
        } else {
            (start[1], end[1], rect.top, rect.bottom)
        };
        let t_of = |v: f32| (v - a0) / (a1 - a0);
        let col_at = |t: f32| -> [f32; 4] {
            let pm = |c: &Color4f| [c.r * c.a, c.g * c.a, c.b * c.a, c.a];
            let n = colors.len();
            if t <= positions[0] {
                return pm(&colors[0]);
            }
            for i in 1..n {
                if t <= positions[i] || i == n - 1 {
                    let span = (positions[i] - positions[i - 1]).max(0.00001);
                    let f = ((t - positions[i - 1]) / span).clamp(0.0, 1.0);
                    let (c0, c1) = (pm(&colors[i - 1]), pm(&colors[i]));
                    return [
                        c0[0] + (c1[0] - c0[0]) * f,
                        c0[1] + (c1[1] - c0[1]) * f,
                        c0[2] + (c1[2] - c0[2]) * f,
                        c0[3] + (c1[3] - c0[3]) * f,
                    ];
                }
            }
            pm(&colors[0])
        };
        // Breakpoints along the gradient axis (local coords), clipped to the rect.
        let mut cuts: Vec<f32> = vec![lo];
        let mut stops: Vec<f32> = positions.iter().map(|p| a0 + p * (a1 - a0)).collect();
        stops.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        for v in stops {
            if v > lo && v < hi {
                cuts.push(v);
            }
        }
        cuts.push(hi);
        let nv = cuts.len() * 2;
        let (iw, ih) = (2.0 / w as f32, 2.0 / h as f32);
        let mut vs: Vec<[f32; 6]> = Vec::with_capacity(nv);
        let mut bb = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for &c in &cuts {
            let col = col_at(t_of(c));
            let (p0, p1) = if horiz {
                ((c, rect.top), (c, rect.bottom))
            } else {
                ((rect.left, c), (rect.right, c))
            };
            for (x, y) in [p0, p1] {
                let dx = m[0] * x + m[2];
                let dy = m[4] * y + m[5];
                bb = [bb[0].min(dx), bb[1].min(dy), bb[2].max(dx), bb[3].max(dy)];
                vs.push([dx * iw - 1.0, dy * ih - 1.0, col[0], col[1], col[2], col[3]]);
            }
        }
        let key = BatchKey {
            textured: false,
            flat: true,
            mesh: true,
            fbo: Some(fbo),
            w,
            h,
            scissor,
            stencil,
            blend: paint.blend_mode(),
            tex: None,
            nearest: false,
            tex_mode: 0,
        };
        let mut qi = unsafe { self.batch_prepare(key, bb) };
        {
            let bs = self.batch.borrow();
            if bs.q[qi].verts.len() / 6 + nv > 60000 {
                drop(bs);
                unsafe { self.flush_batch() };
                qi = unsafe { self.batch_prepare(key, bb) };
            }
        }
        let mut bs = self.batch.borrow_mut();
        let b = &mut bs.q[qi];
        let base = (b.verts.len() / 6) as u32;
        for v in &vs {
            b.verts.extend_from_slice(v);
        }
        for i in 0..(cuts.len() as u32 - 1) {
            let k = base + i * 2;
            for idx in [k, k + 1, k + 3, k, k + 3, k + 2] {
                b.indices.push(idx as u16);
            }
        }
        b.quads += 1;
        true
    }

    /// Queue a textured quad (None / SrcIn tint). Returns false if not batchable.
    #[allow(clippy::too_many_arguments)]
    unsafe fn try_batch_tex(
        &self,
        fbo: Option<glow::NativeFramebuffer>,
        w: i32,
        h: i32,
        top_down: bool,
        tex: glow::NativeTexture,
        dst: [f32; 4],
        uv: [f32; 4],
        matrix: &Matrix,
        force_opaque: bool,
        swap_rb: bool,
        alpha: f32,
        cf: GlColorFilter,
        blend: BlendMode,
        nearest: bool,
        scissor: Option<GlScissorRect>,
        stencil: bool,
    ) -> bool {
        if !self.batching || fbo.is_none() || !top_down || force_opaque || swap_rb {
            return false;
        }
        let (mode, col) = match cf {
            GlColorFilter::None => (0, [alpha; 4]),
            GlColorFilter::SrcIn(c) => (
                1,
                [
                    c.r * c.a * alpha,
                    c.g * c.a * alpha,
                    c.b * c.a * alpha,
                    c.a * alpha,
                ],
            ),
            _ => return false,
        };
        let Some((m, _)) = batch_affine(matrix) else {
            return false;
        };
        let key = BatchKey {
            textured: true,
            flat: false,
            mesh: false,
            fbo,
            w,
            h,
            scissor,
            stencil,
            blend,
            tex: None,
            nearest,
            tex_mode: mode,
        };
        let (iw, ih) = (2.0 / w as f32, 2.0 / h as f32);
        let corners = [
            (dst[0], dst[1], uv[0], uv[1]),
            (dst[2], dst[1], uv[2], uv[1]),
            (dst[2], dst[3], uv[2], uv[3]),
            (dst[0], dst[3], uv[0], uv[3]),
        ];
        let mut bb = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for (px, py, _, _) in corners {
            let dx = m[0] * px + m[1] * py + m[2];
            let dy = m[3] * px + m[4] * py + m[5];
            bb = [bb[0].min(dx), bb[1].min(dy), bb[2].max(dx), bb[3].max(dy)];
        }
        // Large quads are fill-rate/bandwidth bound: the plain single-texture shader is cheaper
        // than the 8-way sampler-select batch shader, and there is nothing to batch anyway.
        // Include large overlays on compact displays, where even a full
        // screen may be smaller than the fixed bandwidth threshold.
        let area = (bb[2] - bb[0]) * (bb[3] - bb[1]);
        let overlay = (w as f32 * h as f32 * 0.125).max(16_384.0);
        if area > 262_144.0 || (mode == 0 && area >= overlay) {
            return false;
        }
        let mut qi = unsafe { self.batch_prepare(key, bb) };
        let mut slot = self.batch.borrow().q[qi]
            .textures
            .iter()
            .position(|t| *t == tex);
        if slot.is_none() && self.batch.borrow().q[qi].textures.len() >= 8 {
            unsafe { self.flush_batch() };
            qi = unsafe { self.batch_prepare(key, bb) };
            slot = None;
        }
        let mut bs = self.batch.borrow_mut();
        let b = &mut bs.q[qi];
        let slot = match slot {
            Some(s) => s,
            None => {
                b.textures.push(tex);
                b.textures.len() - 1
            }
        } as f32;
        for (px, py, u, v) in corners {
            let dx = m[0] * px + m[1] * py + m[2];
            let dy = m[3] * px + m[4] * py + m[5];
            b.verts.extend_from_slice(&[
                dx * iw - 1.0,
                dy * ih - 1.0,
                u,
                v,
                col[0],
                col[1],
                col[2],
                col[3],
                slot,
            ]);
        }
        b.quads += 1;
        true
    }

    /// Draw a rounded rectangle.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw_rrect(
        &mut self,
        target: &mut GlRenderTarget,
        rect: Rect,
        rx: f32,
        ry: f32,
        matrix: &Matrix,
        paint: &Paint,
        fill: &GlPaintFill,
        color_filter: GlColorFilter,
        scissor: Option<GlScissorRect>,
        stencil_clip_active: bool,
    ) {
        if matches!(paint.style(), Style::Fill | Style::Stroke) && (rx - ry).abs() < 0.5 {
            let stroke = paint.style() == Style::Stroke;
            let Ok(fbo) = (unsafe { self.ensure_fbo(target, stencil_clip_active) }) else {
                return;
            };
            if unsafe {
                self.try_batch_solid(
                    fbo,
                    target.width,
                    target.height,
                    rect,
                    rx.max(0.0).min(ry.max(0.0)),
                    matrix,
                    paint,
                    fill,
                    color_filter,
                    scissor,
                    stencil_clip_active,
                )
            } {
                return;
            }
            if stroke {
                let mut pb = skia_rs_path::PathBuilder::new();
                pb.add_round_rect(&rect, rx.max(0.0), ry.max(0.0));
                let path = pb.build();
                unsafe {
                    self.draw_path(
                        target,
                        &path,
                        matrix,
                        paint,
                        fill,
                        color_filter,
                        scissor,
                        stencil_clip_active,
                    );
                }
                return;
            }
            let mesh = crate::tessellation::tessellate_rounded_rect(
                rect,
                rx.max(0.0).min(ry.max(0.0)),
                TessQuality::HIGH,
            );
            unsafe {
                self.draw_mesh(
                    Some(fbo),
                    target.width,
                    target.height,
                    true,
                    &mesh,
                    matrix,
                    fill,
                    color_filter,
                    paint.blend_mode(),
                    scissor,
                    stencil_clip_active,
                );
            }
        } else {
            let mut pb = skia_rs_path::PathBuilder::new();
            pb.add_round_rect(&rect, rx.max(0.0), ry.max(0.0));
            let path = pb.build();
            unsafe {
                self.draw_path(
                    target,
                    &path,
                    matrix,
                    paint,
                    fill,
                    color_filter,
                    scissor,
                    stencil_clip_active,
                );
            }
        }
    }

    /// Draw an oval (circles are batched analytically, ellipses use stencil-then-cover).
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw_oval(
        &mut self,
        target: &mut GlRenderTarget,
        rect: Rect,
        matrix: &Matrix,
        paint: &Paint,
        fill: &GlPaintFill,
        color_filter: GlColorFilter,
        scissor: Option<GlScissorRect>,
        stencil_clip_active: bool,
    ) {
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        if matches!(paint.style(), Style::Fill | Style::Stroke) && (w - h).abs() < 0.5 {
            if let Ok(fbo) = unsafe { self.ensure_fbo(target, stencil_clip_active) } {
                if unsafe {
                    self.try_batch_solid(
                        fbo,
                        target.width,
                        target.height,
                        rect,
                        w * 0.5,
                        matrix,
                        paint,
                        fill,
                        color_filter,
                        scissor,
                        stencil_clip_active,
                    )
                } {
                    return;
                }
            }
        }
        let mut pb = skia_rs_path::PathBuilder::new();
        pb.add_oval(&rect);
        let path = pb.build();
        unsafe {
            self.draw_path(
                target,
                &path,
                matrix,
                paint,
                fill,
                color_filter,
                scissor,
                stencil_clip_active,
            );
        }
    }
}
