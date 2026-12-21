// SPDX-License-Identifier: GPL-3.0-only
//! A synchronous CPU subset of the GLES operations used by Shiraz.
//!
//! Use [crate::egl::Current::gl] to access the bound context. State fields
//! replace scalar setters and getters. Pixels are RGBA8. GL coordinates and
//! transfer rows start at the bottom, window snapshots at the top. Methods
//! report errors directly through [Result].
use crate::{
    Error, Result,
    buffer::HardwareBuffer,
    egl::{Client, Surface},
};
pub(crate) use framebuffer::Target;
use framebuffer::{color_mask, pack_depth, rgba8, stride};

mod fixed;
mod framebuffer;
mod raster;
mod texture;
mod vertex;
pub use fixed::{Fixed, Matrix};
pub use raster::Primitive;
pub use texture::{Filter, MipmapHint, Texture, Wrap};
pub use vertex::{Buffer, Component, Layout, VertexArray};
mod shader;
mod state;
pub use framebuffer::{Binding, Clear, Framebuffer, Region, Renderbuffer};
pub use shader::{Active, Diagnostic, Program, Shader, Stage, Type};
pub use state::*;

pub struct Gl {
    client: Client,
    draw: Option<Surface>,
    read: Option<Surface>,
    draw_buffer: Option<Framebuffer>,
    read_buffer: Option<Framebuffer>,
    first_use: bool,
    pub state: State,
    pub vertices: VertexArray,
    pub fixed: Fixed,
    program: Option<Program>,
    textures: [Option<Texture>; 8],
}

impl Gl {
    pub(crate) fn new(client: Client) -> Self {
        Self {
            client,
            draw: None,
            read: None,
            draw_buffer: None,
            read_buffer: None,
            first_use: true,
            state: State::default(),
            vertices: VertexArray::default(),
            fixed: Fixed::default(),
            program: None,
            textures: std::array::from_fn(|_| None),
        }
    }
    pub(crate) fn attach(&mut self, draw: Surface, read: Surface, width: u32, height: u32) {
        self.draw = Some(draw);
        self.read = Some(read);
        if self.first_use {
            self.first_use = false;
            self.state.viewport = Region::new(0, 0, width, height);
        }
    }
    pub(crate) fn detach(&mut self) {
        self.draw = None;
        self.read = None;
    }
    pub fn use_program(&mut self, program: Option<Program>) -> Result<()> {
        if program.is_some() && self.client == Client::Es1 {
            return Err(Error::Unsupported);
        }
        self.program = program;
        Ok(())
    }
    pub fn program_mut(&mut self) -> Option<&mut Program> {
        self.program.as_mut()
    }
    pub fn client(&self) -> Client {
        self.client
    }
    pub fn renderer(&self) -> &'static str {
        "Shiraz CPU renderer"
    }
    pub fn version(&self) -> &'static str {
        match self.client {
            Client::Es1 => "OpenGL ES 1.x software subset",
            Client::Es2 => "OpenGL ES 2.x software subset",
            Client::Es3 => "OpenGL ES 3.x software subset",
        }
    }
    /// Commands are synchronous. Finishing also checks that the current
    /// drawing target is available.
    pub fn finish(&self) -> Result<()> {
        self.target(false).map(|_| ())
    }
    /// Use None to bind the current surface, including after a window resize.
    pub fn bind_framebuffer(
        &mut self,
        binding: Binding,
        buffer: Option<&Framebuffer>,
    ) -> Result<()> {
        if binding != Binding::Both && self.client != Client::Es3 {
            return Err(Error::Unsupported);
        }
        if binding != Binding::Read {
            self.draw_buffer = buffer.cloned();
        }
        if binding != Binding::Draw {
            self.read_buffer = buffer.cloned();
        }
        Ok(())
    }
    fn target(&self, read: bool) -> Result<Target> {
        let (surface, buffer) = if read {
            (&self.read, &self.read_buffer)
        } else {
            (&self.draw, &self.draw_buffer)
        };
        match buffer {
            Some(buffer) => buffer.target(),
            None => surface
                .as_ref()
                .ok_or(Error::Invalid)?
                .target()
                .map_err(|e| match e {
                    crate::egl::Error::BadAlloc => Error::OutOfMemory,
                    _ => Error::Invalid,
                }),
        }
    }
    pub fn framebuffer_complete(&self, binding: Binding) -> bool {
        (binding == Binding::Read || self.target(false).is_ok())
            && (binding == Binding::Draw || self.target(true).is_ok())
    }
    /// Upload the latest producer frame and bind it to a sampler unit.
    /// As in Shiraz's SurfaceTexture upload, the first source row corresponds
    /// to v=0. The binding is a snapshot and survives resize or detachment.
    /// A failed upload preserves both the binding and the consumer timestamp.
    pub fn bind_surface_texture(
        &mut self,
        unit: usize,
        source: &mut crate::surface::SurfaceTexture,
    ) -> Result<()> {
        let binding = self.textures.get_mut(unit).ok_or(Error::Invalid)?;
        source.update_with(|frame| {
            let mut image = Texture::rgba(frame.width(), frame.height(), frame.rgba(), 4)?;
            image.filter = Filter::Linear;
            image.wrap = [Wrap::Clamp; 2];
            *binding = Some(image);
            Ok(())
        })
    }
    pub fn clear(&mut self, mask: Clear) -> Result<()> {
        let target = self.target(false)?;
        let (w, h) = target.dimensions();
        let state = &self.state;
        let (cols, rows) = state
            .scissor
            .unwrap_or(Region::new(0, 0, w, h))
            .clipped(w, h);
        let color = rgba8(state.clear_color);
        let depth = pack_depth(state.clear_depth);
        let depth_mask = if mask.depth && state.depth_mask {
            0xffffff00
        } else {
            0
        };
        let stencil_mask = if mask.stencil {
            state.stencil_mask as u32
        } else {
            0
        };
        let bits = depth_mask | stencil_mask;
        let value = (depth | state.clear_stencil as u32) & bits;
        let mut pixels = target.color.write(None)?;
        let mut aux = target.auxiliary.lock().unwrap();
        if bits != 0 {
            target.allocate_auxiliary(&mut aux)?;
        }
        for y in rows {
            let row = (h - 1 - y) * w;
            for x in cols.clone() {
                let i = (row + x) as usize;
                if mask.color {
                    color_mask(&mut pixels[4 * i..], color, state.color_mask);
                }
                if bits != 0 {
                    aux[i] = (aux[i] & !bits) | value;
                }
            }
        }
        Ok(())
    }
    /// Copy the specified rectangle into a caller-provided slice. Row
    /// padding and bytes outside the slice are never overwritten.
    pub fn read_pixels(&self, region: Region, dest: &mut [u8]) -> Result<()> {
        let target = self.target(true)?;
        let (w, h) = target.dimensions();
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
        let stride = stride(width, height, self.state.pack_alignment, dest.len())?;
        let source = target.color.read(None)?;
        for row in 0..height {
            let from = ((h - 1 - y as u32 - row) * w + x as u32) as usize * 4;
            let to = row as usize * stride;
            let len = width as usize * 4;
            dest[to..to + len].copy_from_slice(&source[from..from + len]);
        }
        Ok(())
    }
}
