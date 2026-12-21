// SPDX-License-Identifier: GPL-3.0-only
//! A small, bounded GLSL ES expression compiler. It accepts a single straight-line
//! main function, typed inputs and uniforms, vector constructors and swizzles,
//! arithmetic, matrix-vector products, texture lookups and selected built-ins.
//! Unsupported syntax is a compile error. No native compiler or code generation
//! is used. Each stage has at most 128 four-component registers.
use super::{
    Error, Result,
    raster::{Pipeline, Samplers, VARYINGS, Varyings, Vertex},
    vertex::{ATTRIBUTES, Input},
};
mod compiler;
mod execute;
use execute::Op;

const SLOTS: usize = 128;
type Vector = [f32; 4];
type Registers = [Vector; SLOTS];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Vertex,
    Fragment,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Type {
    Float,
    Vec2,
    Vec3,
    Vec4,
    Int,
    IVec2,
    IVec3,
    IVec4,
    Sampler2D,
    Mat2,
    Mat3,
    Mat4,
}
impl Type {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "float" => Self::Float,
            "int" => Self::Int,
            "vec2" => Self::Vec2,
            "vec3" => Self::Vec3,
            "vec4" => Self::Vec4,
            "ivec2" => Self::IVec2,
            "ivec3" => Self::IVec3,
            "ivec4" => Self::IVec4,
            "sampler2D" => Self::Sampler2D,
            "mat2" => Self::Mat2,
            "mat3" => Self::Mat3,
            "mat4" => Self::Mat4,
            _ => return None,
        })
    }
    fn integer(self) -> bool {
        matches!(
            self,
            Self::Int | Self::IVec2 | Self::IVec3 | Self::IVec4 | Self::Sampler2D
        )
    }
    fn columns(self) -> usize {
        match self {
            Self::Mat2 => 2,
            Self::Mat3 => 3,
            Self::Mat4 => 4,
            _ => 1,
        }
    }
    fn width(self) -> usize {
        match self {
            Self::Float | Self::Int | Self::Sampler2D => 1,
            Self::Vec2 | Self::IVec2 | Self::Mat2 => 2,
            Self::Vec3 | Self::IVec3 | Self::Mat3 => 3,
            Self::Vec4 | Self::IVec4 | Self::Mat4 => 4,
        }
    }
    fn vector(n: usize, int: bool) -> Self {
        if int {
            [Self::Int, Self::IVec2, Self::IVec3, Self::IVec4][n - 1]
        } else {
            [Self::Float, Self::Vec2, Self::Vec3, Self::Vec4][n - 1]
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub token: usize,
    pub message: &'static str,
}
impl std::fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} at token {}", self.message, self.token)
    }
}
impl std::error::Error for Diagnostic {}
type Compiled<T> = std::result::Result<T, Diagnostic>;
fn invalid(message: &'static str) -> Diagnostic {
    Diagnostic { token: 0, message }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Attribute,
    Uniform,
    Input,
    Output,
    Result,
    Local,
    Coord,
}
#[derive(Clone, Copy, Debug)]
struct Expr {
    index: usize,
    kind: Type,
}
#[derive(Clone, Debug)]
struct Variable {
    name: String,
    role: Role,
    expr: Expr,
    count: usize,
    location: Option<usize>,
    initialized: bool,
}
#[derive(Clone, Debug)]
pub struct Shader {
    stage: Stage,
    vars: Vec<Variable>,
    code: Vec<(usize, Op)>,
    result: usize,
}
impl Shader {
    pub fn compile(stage: Stage, source: &str) -> Compiled<Self> {
        compiler::compile(stage, source)
    }
    pub fn stage(&self) -> Stage {
        self.stage
    }
    fn vars(&self, role: Role) -> impl Iterator<Item = &Variable> {
        self.vars.iter().filter(move |v| v.role == role)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Active {
    pub name: String,
    pub kind: Type,
    pub size: usize,
    pub location: usize,
}

#[derive(Clone, Debug)]
pub struct Program {
    vertex: Shader,
    fragment: Shader,
    attributes: Vec<Active>,
    uniforms: Vec<Active>,
    varyings: Vec<(usize, usize)>,
    vertex_regs: Registers,
    fragment_regs: Registers,
}
impl Program {
    /// Link two compiled stages. Explicit source locations take precedence
    /// over bindings, followed by automatic allocation of remaining slots.
    pub fn link(vertex: &Shader, fragment: &Shader, bindings: &[(&str, usize)]) -> Compiled<Self> {
        if vertex.stage != Stage::Vertex || fragment.stage != Stage::Fragment {
            return Err(invalid("wrong shader stage"));
        }
        let mut attributes = Vec::new();
        let mut used = [false; ATTRIBUTES];
        for a in vertex.vars(Role::Attribute) {
            let location = a.location.or_else(|| {
                bindings
                    .iter()
                    .rev()
                    .find(|(name, _)| *name == a.name)
                    .map(|p| p.1)
            });
            if let Some(i) = location {
                if i >= ATTRIBUTES || used[i] {
                    return Err(invalid("invalid or duplicate attribute binding"));
                }
                used[i] = true;
            }
            attributes.push(Active {
                name: a.name.clone(),
                kind: a.expr.kind,
                size: 1,
                location: location.unwrap_or(usize::MAX),
            });
        }
        for attr in &mut attributes {
            if attr.location == usize::MAX {
                let i = used
                    .iter()
                    .position(|v| !*v)
                    .ok_or_else(|| invalid("too many attributes"))?;
                used[i] = true;
                attr.location = i;
            }
        }
        let mut varyings = Vec::new();
        for input in fragment.vars(Role::Input) {
            let out = vertex
                .vars(Role::Output)
                .find(|v| v.name == input.name)
                .ok_or_else(|| invalid("missing vertex output"))?;
            if !out.initialized || out.expr.kind != input.expr.kind {
                return Err(invalid("mismatched varying"));
            }
            if varyings.len() == VARYINGS {
                return Err(invalid("too many varyings"));
            }
            varyings.push((out.expr.index, input.expr.index));
        }
        let mut uniforms: Vec<Active> = Vec::new();
        let mut location = 0;
        for v in vertex
            .vars(Role::Uniform)
            .chain(fragment.vars(Role::Uniform))
        {
            if let Some(known) = uniforms.iter().find(|u| u.name == v.name) {
                if known.kind != v.expr.kind || known.size != v.count {
                    return Err(invalid("mismatched uniform"));
                }
                continue;
            }
            uniforms.push(Active {
                name: v.name.clone(),
                kind: v.expr.kind,
                size: v.count,
                location,
            });
            location += v.count;
        }
        Ok(Self {
            vertex: vertex.clone(),
            fragment: fragment.clone(),
            attributes,
            uniforms,
            varyings,
            vertex_regs: [[0.; 4]; SLOTS],
            fragment_regs: [[0.; 4]; SLOTS],
        })
    }
    pub(super) fn texture_units(&self) -> u8 {
        self.fragment.code.iter().fold(0, |mask, (_, op)| match op {
            Op::Sample(slot, _) => mask | (1 << self.fragment_regs[*slot][0] as u8),
            _ => mask,
        })
    }
    pub fn attributes(&self) -> &[Active] {
        &self.attributes
    }
    pub fn uniforms(&self) -> &[Active] {
        &self.uniforms
    }
    pub fn attribute_location(&self, name: &str) -> Option<usize> {
        self.attributes
            .iter()
            .find(|v| v.name == name)
            .map(|v| v.location)
    }
    pub fn uniform_location(&self, name: &str) -> Option<usize> {
        let (name, index) = if let Some((base, end)) = name.split_once('[') {
            (base, end.strip_suffix(']')?.parse::<usize>().ok()?)
        } else {
            (name, 0)
        };
        let v = self.uniforms.iter().find(|v| v.name == name)?;
        (index < v.size).then(|| v.location + index)
    }
    /// Upload scalar, vector or column-major matrix values, including arrays.
    pub fn set_floats(&mut self, location: usize, data: &[f32]) -> Result<()> {
        self.set(location, data, false)
    }
    /// Integers are stored in the renderer's exactly representable f32 range.
    pub fn set_integers(&mut self, location: usize, data: &[i32]) -> Result<()> {
        if data.len() > SLOTS * 4 || data.iter().any(|v| v.unsigned_abs() > 1 << 24) {
            return Err(Error::Invalid);
        }
        self.set(
            location,
            &data.iter().map(|&v| v as f32).collect::<Vec<_>>(),
            true,
        )
    }
    fn set(&mut self, location: usize, data: &[f32], integer: bool) -> Result<()> {
        let v = self
            .uniforms
            .iter()
            .find(|v| (v.location..v.location + v.size).contains(&location))
            .ok_or(Error::Invalid)?;
        let offset = location - v.location;
        let width = v.kind.width();
        let cols = v.kind.columns();
        if v.kind.integer() != integer
            || data.is_empty()
            || !data.len().is_multiple_of(width * cols)
            || data.len() > width * cols * (v.size - offset)
        {
            return Err(Error::Invalid);
        }
        if v.kind == Type::Sampler2D && data.iter().any(|n| !(0.0..8.0).contains(n)) {
            return Err(Error::Invalid);
        }
        for (stage, regs) in [
            (&self.vertex, &mut self.vertex_regs),
            (&self.fragment, &mut self.fragment_regs),
        ] {
            if let Some(uniform) = stage.vars(Role::Uniform).find(|u| u.name == v.name) {
                let first = uniform.expr.index + cols * offset;
                for (i, column) in data.chunks_exact(width).enumerate() {
                    regs[first + i][..width].copy_from_slice(column);
                }
            }
        }
        Ok(())
    }
}
impl Pipeline for Program {
    fn varying_count(&self) -> usize {
        self.varyings.len()
    }
    fn vertex(&self, input: &Input, index: usize) -> Vertex {
        let mut regs = self.vertex_regs;
        for (a, info) in self.vertex.vars(Role::Attribute).zip(&self.attributes) {
            regs[a.expr.index] = input.attribute(info.location, index);
        }
        self.vertex.run(&mut regs, None);
        let mut out = Vertex {
            position: regs[self.vertex.result],
            ..Vertex::default()
        };
        for (i, &(src, _)) in self.varyings.iter().enumerate() {
            out.attributes[i] = regs[src];
        }
        out
    }
    fn fragment(&self, v: &Varyings, coord: Vector, textures: &Samplers<'_>) -> Vector {
        let mut regs = self.fragment_regs;
        regs[0] = coord;
        for (i, &(_, dst)) in self.varyings.iter().enumerate() {
            regs[dst] = v[i];
        }
        self.fragment.run(&mut regs, Some(textures));
        regs[self.fragment.result]
    }
}
