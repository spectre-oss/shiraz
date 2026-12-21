// SPDX-License-Identifier: GPL-3.0-only
use super::{BadData, Kind, OpFailed, Operand, Result, Tensor, elements};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    Add = 0,
    Concat = 2,
    FullyConnected = 9,
    Logistic = 14,
    Mul = 18,
    Relu = 19,
    Relu1 = 20,
    Relu6 = 21,
    Reshape = 22,
    Softmax = 25,
    Tanh = 28,
    Sub = 36,
    Transpose = 37,
    ArgMax = 39,
    ArgMin = 40,
    Cast = 41,
    Div = 42,
    Mean = 48,
}

fn activation(value: f32, act: i32) -> Result<f32> {
    Ok(match act {
        0 => value,
        1 => value.max(0.0),
        2 => value.clamp(-1.0, 1.0),
        3 => value.clamp(0.0, 6.0),
        _ => return Err(BadData),
    })
}
fn scalar(t: &Tensor) -> Result<i32> {
    match t.as_ints()?.as_slice() {
        [v] => Ok(*v),
        _ => Err(BadData),
    }
}
fn axis(n: i32, rank: usize) -> Result<usize> {
    let index = if n < 0 {
        rank as i64 + n as i64
    } else {
        n as i64
    };
    if index < 0 || index >= rank as i64 {
        Err(BadData)
    } else {
        Ok(index as usize)
    }
}
fn coordinates(mut i: usize, dims: &[usize], mut apply: impl FnMut(usize, usize)) {
    for (d, &n) in dims.iter().enumerate().rev() {
        apply(d, i % n);
        i /= n;
    }
}
fn strides(dims: &[usize]) -> Vec<usize> {
    let mut result = vec![1; dims.len()];
    let mut stride = 1;
    for (s, &n) in result.iter_mut().zip(dims).rev() {
        *s = stride;
        stride *= n;
    }
    result
}

impl Op {
    pub(super) fn supports(self, inputs: &[usize], operands: &[Operand], dst: Kind) -> bool {
        use Kind::{F32, I32};
        use Op::*;
        let kind = |i: usize| operands[inputs[i]].kind;
        let src = kind(0);
        let n = inputs.len();
        match self {
            Transpose | Reshape => src == dst && (n == 1 || (n == 2 && kind(1) == I32)),
            Concat => n >= 2 && kind(n - 1) == I32 && (0..n - 1).all(|i| kind(i) == dst),
            ArgMax | ArgMin => src == F32 && dst == I32 && (n == 1 || (n == 2 && kind(1) == I32)),
            Cast => n == 1 && (src == dst || matches!((src, dst), (I32, F32) | (F32, I32))),
            _ if src != F32 || dst != F32 => false,
            FullyConnected => n == 4 && kind(1) == F32 && kind(2) == F32 && kind(3) == I32,
            Add | Mul | Sub | Div => {
                (2..=3).contains(&n) && kind(1) == F32 && (n == 2 || kind(2) == I32)
            }
            Softmax => n <= 3 && (n < 2 || kind(1) == F32) && (n < 3 || kind(2) == I32),
            Mean => n <= 3 && (1..n).all(|i| kind(i) == I32),
            Logistic | Tanh | Relu | Relu1 | Relu6 => n == 1,
        }
    }

    pub(super) fn eval(self, args: &[&Tensor], out: Kind, declared: &[usize]) -> Result<Tensor> {
        use Op::*;
        let a = *args.first().ok_or(BadData)?;
        let shape = a.shape();
        match self {
            Add | Sub | Mul | Div if (2..=3).contains(&args.len()) => self.binary(
                a,
                args[1],
                args.get(2).map(|t| scalar(t)).transpose()?.unwrap_or(0),
            ),
            FullyConnected if args.len() == 4 => {
                let [units, width] = *args[1].shape() else {
                    return Err(BadData);
                };
                let (x, w, bias) = (a.as_floats()?, args[1].as_floats()?, args[2].as_floats()?);
                if !x.len().is_multiple_of(width) || bias.len() != units {
                    return Err(BadData);
                }
                let act = scalar(args[3])?;
                let dims = [x.len() / width, units];
                let mut values = Vec::with_capacity(elements(&dims)?);
                for input in x.chunks_exact(width) {
                    for (row, &b) in w.chunks_exact(width).zip(&bias) {
                        let sum = input.iter().zip(row).fold(b, |acc, (v, k)| acc + v * k);
                        values.push(activation(sum, act)?);
                    }
                }
                Tensor::floats(&dims, &values)
            }
            Relu | Relu1 | Relu6 | Logistic | Tanh if args.len() == 1 => {
                let mut values = a.as_floats()?;
                for v in &mut values {
                    *v = match self {
                        Relu => v.max(0.0),
                        Relu1 => v.clamp(-1.0, 1.0),
                        Relu6 => v.clamp(0.0, 6.0),
                        Logistic => 1.0 / (1.0 + (-*v).exp()),
                        _ => v.tanh(),
                    }
                }
                Tensor::floats(shape, &values)
            }
            Softmax if args.len() <= 3 => {
                let mut values = a.as_floats()?;
                let beta = if args.len() > 1 {
                    let [b] = *args[1].as_floats()?.as_slice() else {
                        return Err(BadData);
                    };
                    b
                } else {
                    1.0
                };
                if !beta.is_finite() || beta <= 0.0 {
                    return Err(BadData);
                }
                if shape.is_empty() {
                    return Tensor::floats(&[], &[1.0]);
                }
                let d = axis(
                    if args.len() == 3 {
                        scalar(args[2])?
                    } else {
                        -1
                    },
                    shape.len(),
                )?;
                let width = shape[d];
                let step = elements(&shape[d + 1..])?;
                for batch in values.chunks_exact_mut(width * step) {
                    for column in 0..step {
                        let max = batch[column..]
                            .iter()
                            .step_by(step)
                            .copied()
                            .fold(f32::NEG_INFINITY, f32::max);
                        let mut total = 0.0;
                        for v in batch[column..].iter_mut().step_by(step) {
                            *v = ((*v - max) * beta).exp();
                            total += *v;
                        }
                        for v in batch[column..].iter_mut().step_by(step) {
                            *v /= total;
                        }
                    }
                }
                Tensor::floats(shape, &values)
            }
            Reshape if args.len() <= 2 => {
                let mut dims = declared.to_vec();
                if let Some(t) = args.get(1) {
                    let requested = t.as_ints()?;
                    if requested.len() > super::MAX_RANK {
                        return Err(BadData);
                    }
                    let mut wildcard = None;
                    dims.clear();
                    for (i, n) in requested.into_iter().enumerate() {
                        dims.push(match n {
                            -1 if wildcard.is_none() => {
                                wildcard = Some(i);
                                1
                            }
                            1.. => n as usize,
                            _ => return Err(BadData),
                        });
                    }
                    if let Some(i) = wildcard {
                        dims[i] = elements(shape)? / elements(&dims)?;
                    }
                }
                if elements(&dims)? != elements(shape)? {
                    return Err(BadData);
                }
                Ok(Tensor {
                    shape: dims,
                    ..a.clone()
                })
            }
            Concat if args.len() >= 2 => {
                let (last, values) = args.split_last().ok_or(BadData)?;
                let d = axis(scalar(last)?, shape.len())?;
                let mut dims = shape.to_vec();
                dims[d] = 0;
                for t in values {
                    if t.kind != a.kind
                        || t.shape.len() != shape.len()
                        || shape
                            .iter()
                            .zip(&t.shape)
                            .enumerate()
                            .any(|(i, (l, r))| i != d && l != r)
                    {
                        return Err(BadData);
                    }
                    dims[d] = dims[d].checked_add(t.shape[d]).ok_or(BadData)?;
                }
                let mut bytes = Vec::with_capacity(elements(&dims)? * a.kind.width());
                let outer = elements(&dims[..d])?;
                for row in 0..outer {
                    for t in values {
                        let size = t.data.len() / outer;
                        bytes.extend_from_slice(&t.data[row * size..(row + 1) * size]);
                    }
                }
                Ok(Tensor {
                    kind: a.kind,
                    shape: dims,
                    data: bytes.into(),
                })
            }
            Mean | ArgMax | ArgMin if args.len() <= if self == Mean { 3 } else { 2 } => {
                self.reduce(args)
            }
            Transpose if args.len() <= 2 => {
                let rank = shape.len();
                let perm = if let Some(t) = args.get(1) {
                    t.as_ints()?
                        .into_iter()
                        .map(|n| axis(n, rank))
                        .collect::<Result<Vec<_>>>()?
                } else {
                    (0..rank).rev().collect()
                };
                let mut sorted = perm.clone();
                sorted.sort_unstable();
                if sorted.iter().copied().ne(0..rank) {
                    return Err(BadData);
                }
                let dims: Vec<_> = perm.iter().map(|&i| shape[i]).collect();
                let strides = strides(shape);
                let width = a.kind.width();
                let mut bytes = vec![0; a.data.len()];
                for (i, chunk) in bytes.chunks_exact_mut(width).enumerate() {
                    let mut from = 0;
                    coordinates(i, &dims, |d, x| from += strides[perm[d]] * x);
                    chunk.copy_from_slice(&a.data[from * width..(from + 1) * width]);
                }
                Ok(Tensor {
                    kind: a.kind,
                    shape: dims,
                    data: bytes.into(),
                })
            }
            Cast if args.len() == 1 => match (a.kind, out) {
                (x, y) if x == y => Ok(a.clone()),
                (Kind::I32, Kind::F32) => Tensor::floats(
                    shape,
                    &a.as_ints()?.iter().map(|&n| n as f32).collect::<Vec<_>>(),
                ),
                (Kind::F32, Kind::I32) => Tensor::ints(
                    shape,
                    &a.as_floats()?.iter().map(|&n| n as i32).collect::<Vec<_>>(),
                ),
                _ => Err(OpFailed),
            },
            _ => Err(BadData),
        }
    }

    fn binary(self, a: &Tensor, b: &Tensor, act: i32) -> Result<Tensor> {
        let rank = a.shape.len().max(b.shape.len());
        let pad = |t: &Tensor| {
            let mut dims = vec![1; rank - t.shape.len()];
            dims.extend_from_slice(&t.shape);
            dims
        };
        let (ad, bd) = (pad(a), pad(b));
        let mut dims = Vec::with_capacity(rank);
        for (&x, &y) in ad.iter().zip(&bd) {
            if x != y && x != 1 && y != 1 {
                return Err(BadData);
            }
            dims.push(x.max(y));
        }
        let (as_, bs) = (strides(&ad), strides(&bd));
        let (av, bv) = (a.as_floats()?, b.as_floats()?);
        let len = elements(&dims)?;
        let mut values = Vec::with_capacity(len);
        for i in 0..len {
            let (mut l, mut r) = (0, 0);
            coordinates(i, &dims, |d, x| {
                if ad[d] != 1 {
                    l += as_[d] * x;
                }
                if bd[d] != 1 {
                    r += bs[d] * x;
                }
            });
            let (x, y) = (av[l], bv[r]);
            let v = match self {
                Op::Add => x + y,
                Op::Sub => x - y,
                Op::Mul => x * y,
                Op::Div => x / y,
                _ => return Err(BadData),
            };
            values.push(activation(v, act)?);
        }
        Tensor::floats(&dims, &values)
    }

    fn reduce(self, args: &[&Tensor]) -> Result<Tensor> {
        let a = args[0];
        let values = a.as_floats()?;
        let mut axes = vec![args.len() == 1; a.shape.len()];
        if let Some(t) = args.get(1) {
            let reduce = t.as_ints()?;
            if reduce.is_empty() || (self != Self::Mean && reduce.len() != 1) {
                return Err(BadData);
            }
            for d in reduce {
                axes[axis(d, a.shape.len())?] = true;
            }
        }
        let keep = if args.len() == 3 {
            scalar(args[2])? != 0
        } else {
            false
        };
        let dims: Vec<_> = axes
            .iter()
            .zip(&a.shape)
            .filter_map(|(&reduce, &size)| {
                if reduce {
                    keep.then_some(1)
                } else {
                    Some(size)
                }
            })
            .collect();
        let size = elements(&dims)?;
        let mut result = vec![0.0; size];
        let mut positions = vec![-1; size];
        for (i, v) in values.iter().copied().enumerate() {
            let (mut dest, mut stride, mut pos) = (0, 1, i);
            coordinates(i, &a.shape, |d, x| {
                if !axes[d] {
                    dest += stride * x;
                    stride *= a.shape[d];
                } else if args.len() > 1 {
                    pos = x;
                }
            });
            if self == Self::Mean {
                result[dest] += v;
            } else if positions[dest] < 0
                || (self == Self::ArgMax && v > result[dest])
                || (self == Self::ArgMin && v < result[dest])
            {
                positions[dest] = pos as i32;
                result[dest] = v;
            }
        }
        if self == Self::Mean {
            for sum in &mut result {
                *sum /= (values.len() / size) as f32;
            }
            Tensor::floats(&dims, &result)
        } else {
            Tensor::ints(&dims, &positions)
        }
    }
}
