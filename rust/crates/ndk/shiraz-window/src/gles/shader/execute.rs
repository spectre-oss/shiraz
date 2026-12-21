// SPDX-License-Identifier: GPL-3.0-only
use super::{Registers, Samplers, Shader, Vector};

#[derive(Clone, Copy, Debug)]
pub(super) enum Op {
    Constant(Vector),
    Copy(usize),
    Construct([(usize, usize); 4], bool),
    Neg(usize),
    Binary(char, usize, usize),
    Multiply(usize, usize, usize),
    Sample(usize, usize),
    Dot(usize, usize, usize),
    Normalize(usize, usize),
    Abs(usize),
    Mix(usize, usize, usize),
    Clamp(usize, usize, usize),
}
impl Shader {
    pub(super) fn run(&self, r: &mut Registers, textures: Option<&Samplers<'_>>) {
        for &(to, op) in &self.code {
            r[to] = match op {
                Op::Constant(v) => v,
                Op::Copy(from) => r[from],
                Op::Construct(lanes, integer) => {
                    lanes.map(|(i, c)| if integer { r[i][c].trunc() } else { r[i][c] })
                }
                Op::Neg(a) => r[a].map(|v| -v),
                Op::Abs(a) => r[a].map(f32::abs),
                Op::Binary(op, a, b) => std::array::from_fn(|i| {
                    let (l, r) = (r[a][i], r[b][i]);
                    match op {
                        '+' => l + r,
                        '-' => l - r,
                        '*' => l * r,
                        '/' => l / r,
                        '<' => l.min(r),
                        '>' => l.max(r),
                        _ => unreachable!(),
                    }
                }),
                Op::Multiply(a, b, n) => {
                    std::array::from_fn(|i| (0..n).map(|j| r[a + j][i] * r[b][j]).sum())
                }
                Op::Sample(unit, uv) => textures.map_or([0.; 4], |s| {
                    s.sample(r[unit][0] as usize, [r[uv][0], r[uv][1]])
                }),
                Op::Dot(a, b, n) => [(0..n).map(|i| r[a][i] * r[b][i]).sum(); 4],
                Op::Normalize(a, n) => {
                    let length = (0..n).map(|i| r[a][i] * r[a][i]).sum::<f32>().sqrt();
                    r[a].map(|v| v / length)
                }
                Op::Mix(a, b, t) => {
                    std::array::from_fn(|i| r[a][i] * (1. - r[t][i]) + r[b][i] * r[t][i])
                }
                Op::Clamp(a, l, h) => std::array::from_fn(|i| r[a][i].max(r[l][i]).min(r[h][i])),
            }
        }
    }
}
