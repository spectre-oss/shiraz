// SPDX-License-Identifier: GPL-3.0-only
//! Typed pixel and raster state. All regions use bottom-left coordinates.
use super::Region;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Compare {
    Never,
    #[default]
    Less,
    Equal,
    LessEqual,
    Greater,
    NotEqual,
    GreaterEqual,
    Always,
}
impl Compare {
    pub(super) fn test(self, src: u32, dst: u32) -> bool {
        match self {
            Self::Never => false,
            Self::Less => src < dst,
            Self::Equal => src == dst,
            Self::LessEqual => src <= dst,
            Self::Greater => src > dst,
            Self::NotEqual => src != dst,
            Self::GreaterEqual => src >= dst,
            Self::Always => true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Face {
    Front,
    #[default]
    Back,
    Both,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Winding {
    #[default]
    CounterClockwise,
    Clockwise,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StencilOp {
    #[default]
    Keep,
    Zero,
    Replace,
    Increment,
    Decrement,
    Invert,
    IncrementWrap,
    DecrementWrap,
}
impl StencilOp {
    pub(super) fn apply(self, old: u8, reference: u8) -> u8 {
        match self {
            Self::Keep => old,
            Self::Zero => 0,
            Self::Replace => reference,
            Self::Increment => old.saturating_add(1),
            Self::Decrement => old.saturating_sub(1),
            Self::Invert => !old,
            Self::IncrementWrap => old.wrapping_add(1),
            Self::DecrementWrap => old.wrapping_sub(1),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stencil {
    pub function: Compare,
    pub reference: u8,
    pub mask: u8,
    pub fail: StencilOp,
    pub depth_fail: StencilOp,
    pub pass: StencilOp,
}
impl Default for Stencil {
    fn default() -> Self {
        Self {
            function: Compare::Always,
            reference: 0,
            mask: 255,
            fail: StencilOp::Keep,
            depth_fail: StencilOp::Keep,
            pass: StencilOp::Keep,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Factor {
    Zero,
    #[default]
    One,
    SourceColor,
    SourceAlpha,
    DestinationColor,
    DestinationAlpha,
    ConstantColor,
    ConstantAlpha,
    OneMinusSourceColor,
    OneMinusSourceAlpha,
    OneMinusDestinationColor,
    OneMinusDestinationAlpha,
    OneMinusConstantColor,
    OneMinusConstantAlpha,
    SourceAlphaSaturate,
}
impl Factor {
    fn weight(self, i: usize, src: [f32; 4], dst: [f32; 4], c: [f32; 4]) -> f32 {
        match self {
            Self::One => 1.,
            Self::Zero => 0.,
            Self::SourceColor => src[i],
            Self::SourceAlpha => src[3],
            Self::DestinationColor => dst[i],
            Self::DestinationAlpha => dst[3],
            Self::ConstantColor => c[i],
            Self::ConstantAlpha => c[3],
            Self::OneMinusSourceColor => 1. - src[i],
            Self::OneMinusSourceAlpha => 1. - src[3],
            Self::OneMinusDestinationColor => 1. - dst[i],
            Self::OneMinusDestinationAlpha => 1. - dst[3],
            Self::OneMinusConstantColor => 1. - c[i],
            Self::OneMinusConstantAlpha => 1. - c[3],
            Self::SourceAlphaSaturate if i == 3 => 1.,
            Self::SourceAlphaSaturate => src[3].min(1. - dst[3]),
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Equation {
    #[default]
    Add,
    Subtract,
    ReverseSubtract,
    Min,
    Max,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Blend {
    pub equation: Equation,
    pub source: Factor,
    pub destination: Factor,
}
impl Default for Blend {
    fn default() -> Self {
        Self {
            equation: Equation::Add,
            source: Factor::One,
            destination: Factor::Zero,
        }
    }
}
impl Blend {
    pub(super) fn channel(self, i: usize, src: [f32; 4], dst: [f32; 4], c: [f32; 4]) -> f32 {
        let s = src[i] * self.source.weight(i, src, dst, c);
        let d = dst[i] * self.destination.weight(i, src, dst, c);
        match self.equation {
            Equation::Add => s + d,
            Equation::Subtract => s - d,
            Equation::ReverseSubtract => d - s,
            Equation::Min => src[i].min(dst[i]),
            Equation::Max => src[i].max(dst[i]),
        }
    }
}

/// A disabled optional test uses None. Blending uses separate RGB and alpha factors.
#[derive(Clone, Debug)]
pub struct State {
    pub viewport: Region,
    pub scissor: Option<Region>,
    pub clear_color: [f32; 4],
    pub clear_depth: f32,
    pub clear_stencil: u8,
    pub color_mask: [bool; 4],
    pub depth_mask: bool,
    pub stencil_mask: u8,
    pub pack_alignment: usize,
    pub unpack_alignment: usize,
    pub depth_test: Option<Compare>,
    pub depth_range: [f32; 2],
    pub stencil: Option<Stencil>,
    pub front_face: Winding,
    pub cull: Option<Face>,
    pub blend: Option<[Blend; 2]>,
    pub blend_color: [f32; 4],
    pub polygon_offset: Option<[f32; 2]>,
    pub sample_coverage: Option<(f32, bool)>,
    pub line_width: f32,
}
impl Default for State {
    fn default() -> Self {
        Self {
            viewport: Region::default(),
            scissor: None,
            clear_color: [0.; 4],
            clear_depth: 1.,
            clear_stencil: 0,
            color_mask: [true; 4],
            depth_mask: true,
            stencil_mask: 255,
            pack_alignment: 4,
            unpack_alignment: 4,
            depth_test: None,
            depth_range: [0., 1.],
            stencil: None,
            front_face: Winding::CounterClockwise,
            cull: None,
            blend: None,
            blend_color: [0.; 4],
            polygon_offset: None,
            sample_coverage: None,
            line_width: 1.,
        }
    }
}
