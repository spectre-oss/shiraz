// SPDX-License-Identifier: GPL-3.0-only
//! ES 1.x fixed-function operations used by GL10.
use super::{
    Error, Result,
    raster::{Pipeline, Samplers, Varyings, Vertex},
    vertex::Input,
};

/// Column-major projection or model-view matrix.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Matrix(pub [f32; 16]);
impl Default for Matrix {
    fn default() -> Self {
        Self::IDENTITY
    }
}
impl Matrix {
    pub const IDENTITY: Self = Self([
        1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
    ]);
    pub fn ortho(
        left: f32,
        right: f32,
        bottom: f32,
        top: f32,
        near: f32,
        far: f32,
    ) -> Result<Self> {
        if left == right
            || top == bottom
            || near == far
            || ![left, right, bottom, top, near, far]
                .into_iter()
                .all(f32::is_finite)
        {
            return Err(Error::Invalid);
        }
        let (w, h, d) = (right - left, top - bottom, far - near);
        Ok(Self([
            2. / w,
            0.,
            0.,
            0.,
            0.,
            2. / h,
            0.,
            0.,
            0.,
            0.,
            -2. / d,
            0.,
            -(right + left) / w,
            -(top + bottom) / h,
            -(far + near) / d,
            1.,
        ]))
    }
    pub fn transform(&self, v: [f32; 4]) -> [f32; 4] {
        std::array::from_fn(|r| {
            self.0[r] * v[0] + self.0[4 + r] * v[1] + self.0[8 + r] * v[2] + self.0[12 + r] * v[3]
        })
    }
}
impl std::ops::Mul for Matrix {
    type Output = Self;
    fn mul(self, other: Self) -> Self {
        let mut out = [0.; 16];
        for (c, v) in other.0.as_chunks::<4>().0.iter().enumerate() {
            out[4 * c..4 * c + 4].copy_from_slice(&self.transform(*v));
        }
        Self(out)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Fixed {
    pub projection: Matrix,
    pub model_view: Matrix,
    pub color: [f32; 4],
    pub textured: bool,
}
impl Default for Fixed {
    fn default() -> Self {
        Self {
            projection: Matrix::IDENTITY,
            model_view: Matrix::IDENTITY,
            color: [1.; 4],
            textured: false,
        }
    }
}
impl Pipeline for Fixed {
    fn vertex(&self, input: &Input, i: usize) -> Vertex {
        let mut v = Vertex {
            position: self
                .projection
                .transform(self.model_view.transform(input.attribute(0, i))),
            ..Vertex::default()
        };
        v.attributes[0] = input.attribute(1, i);
        v
    }
    fn fragment(&self, v: &Varyings, _coord: [f32; 4], textures: &Samplers<'_>) -> [f32; 4] {
        if !self.textured {
            return self.color;
        }
        let texel = textures.sample(0, [v[0][0], v[0][1]]);
        std::array::from_fn(|i| self.color[i] * texel[i])
    }
    fn varying_count(&self) -> usize {
        usize::from(self.textured)
    }
}
