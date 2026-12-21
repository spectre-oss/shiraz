// SPDX-License-Identifier: GPL-3.0-only
//! RGBA8 textures with OpenGL-style normalized coordinates.
use super::{Error, HardwareBuffer, Region, Renderbuffer, Result, framebuffer::stride};
use crate::buffer::ReadLock;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wrap {
    #[default]
    Repeat,
    Clamp,
    Mirror,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    Nearest,
    Linear,
}
/// Mipmap quality hint. Fastest uses one texel per footprint. The default
/// averages all texels in each footprint.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MipmapHint {
    Fastest,
    #[default]
    Average,
}
#[derive(Clone)]
pub struct Texture {
    pub mipmap_hint: MipmapHint,
    levels: Vec<Renderbuffer>,
    pub wrap: [Wrap; 2],
    pub filter: Filter,
}
impl Texture {
    pub fn from_buffer(buffer: &HardwareBuffer) -> Result<Self> {
        Ok(Self {
            levels: vec![Renderbuffer::from_buffer(buffer)?],
            wrap: [Wrap::Repeat; 2],
            filter: Filter::Nearest,
            mipmap_hint: MipmapHint::default(),
        })
    }
    /// Upload RGBA rows from bottom to top.
    pub fn rgba(width: u32, height: u32, bytes: &[u8], alignment: usize) -> Result<Self> {
        let mut texture = Self {
            levels: vec![Renderbuffer::new(width, height)?],
            wrap: [Wrap::Repeat; 2],
            filter: Filter::Nearest,
            mipmap_hint: MipmapHint::default(),
        };
        texture.sub_image(Region::new(0, 0, width, height), bytes, alignment)?;
        Ok(texture)
    }
    pub fn sub_image(&mut self, region: Region, bytes: &[u8], alignment: usize) -> Result<()> {
        let color = &self.levels[0].0.color;
        let (w, h) = self.levels[0].dimensions();
        let Region {
            x,
            y,
            width,
            height,
        } = region;
        if x < 0
            || y < 0
            || x as u32 > w
            || y as u32 > h
            || width > w - x as u32
            || height > h - y as u32
        {
            return Err(Error::Invalid);
        }
        let pitch = stride(width, height, alignment, bytes.len())?;
        let mut dest = color.write(None)?;
        for row in 0..height {
            let from = row as usize * pitch;
            let to = ((h - 1 - y as u32 - row) * w + x as u32) as usize * 4;
            let len = width as usize * 4;
            dest[to..to + len].copy_from_slice(&bytes[from..from + len]);
        }
        drop(dest);
        self.levels.truncate(1);
        Ok(())
    }
    pub fn level(&self, index: usize) -> Option<&Renderbuffer> {
        self.levels.get(index)
    }
    pub fn generate_mipmap(&mut self) -> Result<()> {
        let mut levels = vec![self.levels[0].clone()];
        loop {
            let prev = levels.last().unwrap();
            let (w, h) = prev.dimensions();
            if w == 1 && h == 1 {
                break;
            }
            let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
            let next = Renderbuffer::new(nw, nh)?;
            {
                let src = prev.0.color.read(None)?;
                let mut dst = next.0.color.write(None)?;
                for y in 0..nh {
                    for x in 0..nw {
                        if self.mipmap_hint == MipmapHint::Fastest {
                            let from = ((y * h / nh * w + x * w / nw) * 4) as usize;
                            let to = ((y * nw + x) * 4) as usize;
                            dst[to..to + 4].copy_from_slice(&src[from..from + 4]);
                            continue;
                        }
                        let mut sum = [0u32; 4];
                        let mut count = 0;
                        for sy in y * h / nh..(y + 1) * h / nh {
                            for sx in x * w / nw..(x + 1) * w / nw {
                                let i = ((sy * w + sx) * 4) as usize;
                                for c in 0..4 {
                                    sum[c] += u32::from(src[i + c]);
                                }
                                count += 1;
                            }
                        }
                        let i = ((y * nw + x) * 4) as usize;
                        for c in 0..4 {
                            dst[i + c] = ((sum[c] + count / 2) / count) as u8;
                        }
                    }
                }
            }
            levels.push(next);
        }
        self.levels = levels;
        Ok(())
    }
    pub fn sample(&self, uv: [f32; 2], level: usize) -> Result<[f32; 4]> {
        Ok(self.sampler(level)?.sample(uv))
    }
    pub(super) fn sampler(&self, level: usize) -> Result<Sampler<'_>> {
        let target = self.level(level).ok_or(Error::Invalid)?;
        let (width, height) = target.dimensions();
        Ok(Sampler {
            pixels: target.0.color.read(None)?,
            width,
            height,
            filter: self.filter,
            wrap: self.wrap,
        })
    }
}

pub(super) struct Sampler<'a> {
    pixels: ReadLock<'a>,
    width: u32,
    height: u32,
    filter: Filter,
    wrap: [Wrap; 2],
}
impl Sampler<'_> {
    fn texel(&self, x: i32, y: i32) -> [f32; 4] {
        let index = |v: i32, len: u32, mode: Wrap| {
            let n = len as i32;
            (match mode {
                Wrap::Clamp => v.clamp(0, n - 1),
                Wrap::Repeat => v.rem_euclid(n),
                Wrap::Mirror => {
                    let pos = v.rem_euclid(n * 2);
                    if pos >= n { n * 2 - 1 - pos } else { pos }
                }
            }) as u32
        };
        let col = index(x, self.width, self.wrap[0]);
        let row = self.height - 1 - index(y, self.height, self.wrap[1]);
        let i = ((row * self.width + col) * 4) as usize;
        std::array::from_fn(|c| self.pixels[i + c] as f32 / 255.)
    }
    pub(super) fn sample(&self, [u, v]: [f32; 2]) -> [f32; 4] {
        let (x, y) = (u * self.width as f32, v * self.height as f32);
        if !x.is_finite() || !y.is_finite() {
            return [0.; 4];
        }
        if self.filter == Filter::Nearest {
            return self.texel(x.floor() as i32, y.floor() as i32);
        }
        let (x, y) = (x - 0.5, y - 0.5);
        let (i, j) = (x.floor() as i32, y.floor() as i32);
        let (dx, dy) = (x - x.floor(), y - y.floor());
        let (nx, ny) = (i.saturating_add(1), j.saturating_add(1));
        let a = self.texel(i, j);
        let b = self.texel(nx, j);
        let c = self.texel(i, ny);
        let d = self.texel(nx, ny);
        std::array::from_fn(|k| {
            (1. - dy) * ((1. - dx) * a[k] + dx * b[k]) + dy * ((1. - dx) * c[k] + dx * d[k])
        })
    }
}
