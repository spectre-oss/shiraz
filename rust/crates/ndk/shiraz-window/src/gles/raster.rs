// SPDX-License-Identifier: GPL-3.0-only
//! Clip in homogeneous coordinates, then rasterize at pixel centers. Depth
//! interpolates in window space. Other varyings use perspective correction.
use super::{
    Error, Face, Gl, Region, Result, State, Texture, Winding,
    framebuffer::{color_mask, pack_depth, rgba8},
    texture::Sampler,
    vertex::Input,
};
use std::ops::Range;

pub(super) const VARYINGS: usize = 8;
const UNITS: usize = 8;
const MAX_VERTICES: usize = 1 << 20;
pub(super) type Varyings = [[f32; 4]; VARYINGS];

#[derive(Default, Clone, Copy)]
pub(super) struct Vertex {
    pub position: [f32; 4],
    pub attributes: Varyings,
}
impl Vertex {
    fn interpolate(a: &Self, b: &Self, t: f32, n: usize) -> Self {
        let mut v = Self::default();
        for i in 0..4 {
            v.position[i] = a.position[i] * (1. - t) + b.position[i] * t;
        }
        for j in 0..n {
            for i in 0..4 {
                v.attributes[j][i] = a.attributes[j][i] * (1. - t) + b.attributes[j][i] * t;
            }
        }
        v
    }
    fn distance(&self, plane: usize) -> f32 {
        self.clip_distance(plane, 1.)
    }
    fn clip_distance(&self, plane: usize, guard: f32) -> f32 {
        let p = self.position;
        let w = if plane < 4 { guard * p[3] } else { p[3] };
        if plane.is_multiple_of(2) {
            w + p[plane / 2]
        } else {
            w - p[plane / 2]
        }
    }
    fn project(&mut self, state: &State) -> bool {
        let [x, y, z, w] = self.position;
        if w <= 0.
            || !w.is_finite()
            || !w.recip().is_finite()
            || (x / w).abs() > 2.001
            || (y / w).abs() > 2.001
        {
            return false;
        }
        let vp = state.viewport;
        let [near, far] = state.depth_range.map(|v| v.clamp(0., 1.));
        self.position = [
            vp.x as f32 + (x / w + 1.) * vp.width as f32 * 0.5,
            vp.y as f32 + (y / w + 1.) * vp.height as f32 * 0.5,
            near + (z / w + 1.) * (far - near) * 0.5,
            w.recip(),
        ];
        self.position.into_iter().all(f32::is_finite)
    }
}

pub(super) struct Samplers<'a>([Option<Sampler<'a>>; UNITS]);
impl Samplers<'_> {
    pub fn sample(&self, unit: usize, uv: [f32; 2]) -> [f32; 4] {
        self.0
            .get(unit)
            .and_then(Option::as_ref)
            .map_or([0., 0., 0., 1.], |s| s.sample(uv))
    }
}
pub(super) trait Pipeline {
    fn vertex(&self, input: &Input, i: usize) -> Vertex;
    fn fragment(&self, v: &Varyings, coord: [f32; 4], textures: &Samplers<'_>) -> [f32; 4];
    fn varying_count(&self) -> usize;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primitive {
    Triangles,
    TriangleStrip,
    TriangleFan,
    Points,
    Lines,
    LineStrip,
    LineLoop,
}

impl Gl {
    fn units(&self) -> u8 {
        self.program
            .as_ref()
            .map_or_else(|| u8::from(self.fixed.textured), |p| p.texture_units())
    }
    /// Check the current draw target and sampler bindings. Sampling the
    /// drawing attachment would introduce framebuffer feedback.
    pub fn validate_program(&self) -> Result<()> {
        let target = self.target(false)?;
        let units = self.units();
        for (i, t) in self.textures.iter().enumerate() {
            if units & (1 << i) != 0 {
                let texture = t.as_ref().ok_or(Error::Invalid)?;
                if target
                    .color
                    .same_allocation(&texture.level(0).ok_or(Error::Invalid)?.color())
                {
                    return Err(Error::Invalid);
                }
            }
        }
        Ok(())
    }
    /// Select a texture unit and bind a retained handle. None unbinds the unit.
    pub fn bind_texture(&mut self, unit: usize, texture: Option<&Texture>) -> Result<()> {
        *self.textures.get_mut(unit).ok_or(Error::Invalid)? = texture.cloned();
        Ok(())
    }
    pub fn texture_mut(&mut self, unit: usize) -> Result<&mut Texture> {
        self.textures
            .get_mut(unit)
            .and_then(Option::as_mut)
            .ok_or(Error::Invalid)
    }
    pub fn draw_arrays(&self, mode: Primitive, first: usize, count: usize) -> Result<()> {
        if count == 0 {
            return Ok(());
        }
        let highest = first.checked_add(count - 1).ok_or(Error::Invalid)?;
        self.draw(mode, count, highest, |i| first + i)
    }
    pub fn draw_elements<T: Copy + Into<u32>>(&self, mode: Primitive, indices: &[T]) -> Result<()> {
        if indices.len() > MAX_VERTICES {
            return Err(Error::Invalid);
        }
        let Some(highest) = indices.iter().copied().map(Into::into).max() else {
            return Ok(());
        };
        self.draw(mode, indices.len(), highest as usize, |i| {
            indices[i].into() as usize
        })
    }
    fn draw(
        &self,
        mode: Primitive,
        count: usize,
        highest: usize,
        index: impl Fn(usize) -> usize,
    ) -> Result<()> {
        if count > MAX_VERTICES || !self.state.line_width.is_finite() || self.state.line_width <= 0.
        {
            return Err(Error::Invalid);
        }
        let source = self.vertices.snapshot(highest)?;
        let target = self.target(false)?;
        let (w, h) = target.dimensions();
        let state = &self.state;
        let (cols, rows) = state
            .scissor
            .unwrap_or(Region::new(0, 0, w, h))
            .clipped(w, h);
        let mut samplers = Samplers(std::array::from_fn(|_| None));
        for (unit, (s, t)) in samplers.0.iter_mut().zip(&self.textures).enumerate() {
            if self.units() & (1 << unit) != 0 {
                *s = Some(t.as_ref().ok_or(Error::Invalid)?.sampler(0)?);
            }
        }
        let pipeline: &dyn Pipeline = match self.program.as_ref() {
            Some(p) => p,
            None => &self.fixed,
        };
        let mut pixels = target.color.write(None)?;
        let mut aux = target.auxiliary.lock().unwrap();
        if state.depth_test.is_some() || state.stencil.is_some() {
            target.allocate_auxiliary(&mut aux)?;
        }
        let mut out = Raster {
            state,
            pixels: &mut pixels,
            aux: &mut aux,
            w,
            h,
            cols,
            rows,
            pipeline,
            samplers,
            samples_left: 128 * 1024 * 1024,
        };
        let v = |i| pipeline.vertex(&source, index(i));
        match mode {
            Primitive::Triangles => {
                for i in (0..count.saturating_sub(2)).step_by(3) {
                    out.triangle([v(i), v(i + 1), v(i + 2)])?;
                }
            }
            Primitive::TriangleStrip => {
                for i in 2..count {
                    if i % 2 == 0 {
                        out.triangle([v(i - 2), v(i - 1), v(i)])?;
                    } else {
                        out.triangle([v(i - 1), v(i - 2), v(i)])?;
                    }
                }
            }
            Primitive::TriangleFan => {
                for i in 2..count {
                    out.triangle([v(0), v(i - 1), v(i)])?;
                }
            }
            Primitive::Points => {
                for i in 0..count {
                    out.point(v(i))?;
                }
            }
            Primitive::Lines => {
                for i in (1..count).step_by(2) {
                    out.line(v(i - 1), v(i))?;
                }
            }
            Primitive::LineStrip | Primitive::LineLoop => {
                for i in 1..count {
                    out.line(v(i - 1), v(i))?;
                }
                if mode == Primitive::LineLoop && count >= 2 {
                    out.line(v(count - 1), v(0))?;
                }
            }
        }
        Ok(())
    }
}

struct Raster<'a> {
    state: &'a State,
    pixels: &'a mut [u8],
    aux: &'a mut [u32],
    w: u32,
    h: u32,
    cols: Range<u32>,
    rows: Range<u32>,
    pipeline: &'a dyn Pipeline,
    samplers: Samplers<'a>,
    samples_left: u64,
}

fn edge(a: [f32; 4], b: [f32; 4], x: f32, y: f32) -> f32 {
    (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0])
}
// Match the reference software rasterizer's eight subpixel bits for
// coverage. Interpolation still uses the original floating-point positions.
// Wide coefficients also cover the full range of signed viewport origins.
fn coverage(a: [f32; 4], b: [f32; 4]) -> [i128; 3] {
    let snap = |v: f32| (v * 256.).round_ties_even() as i128;
    let (x, y) = (snap(a[0]), snap(a[1]));
    let (dx, dy) = (snap(b[0]) - x, snap(b[1]) - y);
    let exclude = i128::from(dy > 0 || (dy == 0 && dx <= 0));
    [-dy, dx, x * dy - y * dx - exclude]
}

impl Raster<'_> {
    fn bounds(
        &mut self,
        left: f32,
        bottom: f32,
        right: f32,
        top: f32,
    ) -> Result<(Range<u32>, Range<u32>)> {
        let cols = self.cols.start.max(left.floor() as u32)..self.cols.end.min(right.ceil() as u32);
        let rows = self.rows.start.max(bottom.floor() as u32)..self.rows.end.min(top.ceil() as u32);
        let n = cols.len() as u64 * rows.len() as u64;
        self.samples_left = self.samples_left.checked_sub(n).ok_or(Error::Invalid)?;
        Ok((cols, rows))
    }
    fn point(&mut self, mut a: Vertex) -> Result<()> {
        if (0..6).any(|p| a.distance(p) < 0.) || !a.project(self.state) {
            return Ok(());
        }
        let [x, y, z, w] = a.position;
        let (cols, rows) = self.bounds(x.floor(), y.floor(), x.floor() + 1., y.floor() + 1.)?;
        for j in rows {
            for i in cols.clone() {
                self.pixel(i, j, z, w, &a.attributes);
            }
        }
        Ok(())
    }
    fn line(&mut self, mut a: Vertex, mut b: Vertex) -> Result<()> {
        let n = self.pipeline.varying_count();
        for plane in 0..6 {
            let (da, db) = (a.distance(plane), b.distance(plane));
            if da < 0. && db < 0. {
                return Ok(());
            }
            if (da < 0.) != (db < 0.) {
                let v = Vertex::interpolate(&a, &b, da / (da - db), n);
                if da < 0. {
                    a = v;
                } else {
                    b = v;
                }
            }
        }
        if !a.project(self.state) || !b.project(self.state) {
            return Ok(());
        }
        let [x, y, z, w] = a.position;
        let [tx, ty, tz, tw] = b.position;
        let (dx, dy) = (tx - x, ty - y);
        let len = dx * dx + dy * dy;
        if len == 0. {
            return Ok(());
        }
        let r = self.state.line_width * 0.5;
        let (cols, rows) =
            self.bounds(x.min(tx) - r, y.min(ty) - r, x.max(tx) + r, y.max(ty) + r)?;
        for j in rows {
            for i in cols.clone() {
                let (u, v) = (i as f32 + 0.5 - x, j as f32 + 0.5 - y);
                let t = (u * dx + v * dy) / len;
                if !(0.0..1.0).contains(&t) {
                    continue;
                }
                let dist = u * dy - v * dx;
                let limit = r * len.sqrt();
                if dist < -limit || dist >= limit {
                    continue;
                }
                let inv_w = w * (1. - t) + tw * t;
                let va = Vertex::interpolate(&a, &b, tw * t / inv_w, n);
                self.pixel(i, j, z + (tz - z) * t, inv_w, &va.attributes);
            }
        }
        Ok(())
    }

    fn triangle(&mut self, vertices: [Vertex; 3]) -> Result<()> {
        // A triangle clipped against six half-spaces has at most nine
        // corners. Consecutive duplicates on clipping planes are excluded.
        let mut polygon = [Vertex::default(); 10];
        polygon[..3].copy_from_slice(&vertices);
        let mut len = 3;
        let n = self.pipeline.varying_count();
        // A two-viewport guard band avoids making new subpixel vertices
        // along edges which already fit the rasterizer. Clip depth as usual.
        for plane in 0..6 {
            if polygon[..len]
                .iter()
                .all(|v| v.clip_distance(plane, 2.) >= 0.)
            {
                continue;
            }
            let mut next = [Vertex::default(); 10];
            let mut count = 0;
            let mut prev = &polygon[len - 1];
            for v in &polygon[..len] {
                let (a, b) = (prev.clip_distance(plane, 2.), v.clip_distance(plane, 2.));
                if !a.is_finite() || !b.is_finite() {
                    return Ok(());
                }
                if (a < 0. && b > 0.) || (a > 0. && b < 0.) {
                    *next.get_mut(count).ok_or(Error::Invalid)? =
                        Vertex::interpolate(prev, v, a / (a - b), n);
                    count += 1;
                }
                if b >= 0. {
                    *next.get_mut(count).ok_or(Error::Invalid)? = *v;
                    count += 1;
                }
                prev = v;
            }
            if count < 3 {
                return Ok(());
            }
            polygon = next;
            len = count;
        }
        for v in &mut polygon[..len] {
            if !v.project(self.state) {
                return Ok(());
            }
        }
        for i in 2..len {
            self.fill(&polygon[0], &polygon[i - 1], &polygon[i])?;
        }
        Ok(())
    }
    fn fill(&mut self, a: &Vertex, b: &Vertex, c: &Vertex) -> Result<()> {
        let pa = a.position;
        let sign = edge(pa, b.position, c.position[0], c.position[1]);
        if sign == 0. || !sign.is_finite() {
            return Ok(());
        }
        let front = (sign > 0.) == (self.state.front_face == Winding::CounterClockwise);
        if matches!(
            (self.state.cull, front),
            (Some(Face::Both), _) | (Some(Face::Front), true) | (Some(Face::Back), false)
        ) {
            return Ok(());
        }
        let (b, c) = if sign < 0. { (c, b) } else { (b, c) };
        let (pb, pc) = (b.position, c.position);
        let inverse_area = sign.abs().recip();
        let lower = |i: usize| pa[i].min(pb[i]).min(pc[i]);
        let upper = |i: usize| pa[i].max(pb[i]).max(pc[i]);
        let (cols, rows) = self.bounds(lower(0), lower(1), upper(0), upper(1))?;
        let offset = self.state.polygon_offset.map_or(0., |[factor, units]| {
            let slope = |i: usize| {
                ((pb[i] - pa[i]) * (pc[2] - pa[2]) - (pc[i] - pa[i]) * (pb[2] - pa[2])).abs()
                    * inverse_area
            };
            factor * slope(0).max(slope(1)) + units / 16_777_215.
        });
        let edges = [(pb, pc), (pc, pa), (pa, pb)];
        let tests = edges.map(|(l, r)| coverage(l, r));
        let (xc, yc) = self.state.viewport.clipped(self.w, self.h);
        let cols = cols.start.max(xc.start)..cols.end.min(xc.end);
        let rows = rows.start.max(yc.start)..rows.end.min(yc.end);
        for j in rows {
            for i in cols.clone() {
                let (x, y) = (i128::from(i) * 256 + 128, i128::from(j) * 256 + 128);
                if tests.iter().any(|&[a, b, c]| a * x + b * y + c < 0) {
                    continue;
                }
                let weights = edges.map(|(l, r)| edge(l, r, i as f32 + 0.5, j as f32 + 0.5));
                let [u, v, w] = weights.map(|n| n * inverse_area);
                let z = u * pa[2] + v * pb[2] + w * pc[2] + offset;
                let (u, v, w) = (u * pa[3], v * pb[3], w * pc[3]);
                let inv_w = u + v + w;
                let mut values = Varyings::default();
                for (k, dest) in values
                    .iter_mut()
                    .enumerate()
                    .take(self.pipeline.varying_count())
                {
                    for (ch, component) in dest.iter_mut().enumerate() {
                        *component = (u * a.attributes[k][ch]
                            + v * b.attributes[k][ch]
                            + w * c.attributes[k][ch])
                            / inv_w;
                    }
                }
                self.pixel(i, j, z, inv_w, &values);
            }
        }
        Ok(())
    }
    fn pixel(&mut self, x: u32, y: u32, z: f32, inv_w: f32, values: &Varyings) {
        let s = self.state;
        if s.sample_coverage
            .is_some_and(|(coverage, invert)| (coverage >= 0.5) == invert)
        {
            return;
        }
        let idx = ((self.h - 1 - y) * self.w + x) as usize;
        let z = z.clamp(0., 1.);
        if s.depth_test.is_some() || s.stencil.is_some() {
            let stored = &mut self.aux[idx];
            let depth = pack_depth(z);
            let visible = s
                .depth_test
                .is_none_or(|cmp| cmp.test(depth, *stored & 0xffffff00));
            if let Some(test) = s.stencil {
                let old = *stored as u8;
                let pass = test.function.test(
                    (test.reference & test.mask) as u32,
                    (old & test.mask) as u32,
                );
                let op = if !pass {
                    test.fail
                } else if !visible {
                    test.depth_fail
                } else {
                    test.pass
                };
                let updated = op.apply(old, test.reference);
                let masked = (old & !s.stencil_mask) | (updated & s.stencil_mask);
                *stored = (*stored & 0xffffff00) | u32::from(masked);
                if !pass {
                    return;
                }
            }
            if !visible {
                return;
            }
            if s.depth_test.is_some() && s.depth_mask {
                *stored = depth | (*stored & 0xff);
            }
        }
        let color = self.pipeline.fragment(
            values,
            [x as f32 + 0.5, y as f32 + 0.5, z, inv_w],
            &self.samplers,
        );
        let dst = &mut self.pixels[idx * 4..idx * 4 + 4];
        let result = if let Some([rgb, alpha]) = s.blend {
            let src = color.map(|v| v.clamp(0., 1.));
            let original = std::array::from_fn(|i| dst[i] as f32 / 255.);
            std::array::from_fn(|i| {
                let blend = if i == 3 { alpha } else { rgb };
                blend.channel(i, src, original, s.blend_color.map(|v| v.clamp(0., 1.)))
            })
        } else {
            color
        };
        color_mask(dst, rgba8(result), s.color_mask);
    }
}
