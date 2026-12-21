// SPDX-License-Identifier: GPL-3.0-only
//! CPU implementation of the Android window adapter in native/egl_shim.cpp.
//!
//! Create a [Display], initialize it, and bind a [Context] with
//! [Context::make_current]. The returned [Current] lease owns thread affinity
//! until it is dropped. Use scoped leases to change contexts. Rust handles
//! keep their resources alive and replace the destroy operations.
//!
//! Rendering is synchronous. Native displays, sharing OS handles, native
//! extensions and hardware acceleration are outside this backend.
use crate::{
    NativeWindow, Rect,
    buffer::{CPU_READ, CPU_WRITE, Descriptor, Format, HardwareBuffer},
    fence::Fence,
    gles::{Gl, Target},
};
use std::{
    cell::{Cell, RefCell},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
};

mod commands;
pub use commands::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    NotInitialized,
    BadContext,
    BadSurface,
    BadMatch,
    BadParameter,
    BadAccess,
    BadAttribute,
    BadAlloc,
    Unsupported,
}

pub type Result<T> = std::result::Result<T, Error>;

thread_local! {
    static ERROR: Cell<Option<Error>> = const { Cell::new(None) };
    static CURRENT: RefCell<Option<Binding>> = const { RefCell::new(None) };
}

impl Error {
    fn record(self) -> Self {
        ERROR.set(Some(self));
        self
    }
}
impl From<crate::Error> for Error {
    fn from(error: crate::Error) -> Self {
        match error {
            crate::Error::OutOfMemory => Self::BadAlloc,
            crate::Error::Busy | crate::Error::PermissionDenied => Self::BadAccess,
            crate::Error::Closed => Self::BadSurface,
            _ => Self::BadParameter,
        }
        .record()
    }
}
/// Return and clear the last error on this thread. Methods also return errors directly.
pub fn take_error() -> Option<Error> {
    ERROR.take()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Api {
    #[default]
    OpenGlEs,
    OpenGl,
    OpenVg,
}
pub fn bind_api(api: Api) -> Result<()> {
    if api != Api::OpenGlEs {
        return Err(Error::Unsupported.record());
    }
    Ok(())
}
pub fn query_api() -> Api {
    Api::OpenGlEs
}

/// Select the client interface. This is a software subset of each interface,
/// not a claim of driver conformance.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Client {
    Es1,
    #[default]
    Es2,
    Es3,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceKind {
    Window,
    Pbuffer,
    Pixmap,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Config {
    pub rgba_bits: [u8; 4],
    pub depth_bits: u8,
    pub stencil_bits: u8,
    pub samples: u8,
    pub surfaces: [SurfaceKind; 3],
    pub clients: [Client; 3],
}
const CONFIG: Config = Config {
    rgba_bits: [8; 4],
    depth_bits: 24,
    stencil_bits: 8,
    samples: 1,
    surfaces: [
        SurfaceKind::Window,
        SurfaceKind::Pbuffer,
        SurfaceKind::Pixmap,
    ],
    clients: [Client::Es1, Client::Es2, Client::Es3],
};
#[derive(Clone, Copy, Debug, Default)]
pub struct Requirements {
    pub rgba_bits: [u8; 4],
    pub depth_bits: u8,
    pub stencil_bits: u8,
    pub samples: u8,
    pub surface: Option<SurfaceKind>,
    pub client: Option<Client>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Query {
    Vendor,
    Version,
    ClientApis,
    Extensions,
}

#[derive(Default)]
struct Lifetime {
    generation: u64,
    initialized: bool,
    bindings: usize,
}
/// An independent software display. Clones refer to the same display.
#[derive(Clone, Default)]
pub struct Display(Arc<Mutex<Lifetime>>);
impl Display {
    pub fn software() -> Self {
        Self::default()
    }
    pub fn same_display(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub fn initialize(&self) -> Result<()> {
        let mut state = self.0.lock().unwrap();
        if !state.initialized {
            state.generation = state
                .generation
                .checked_add(1)
                .ok_or_else(|| Error::BadAlloc.record())?;
            state.initialized = true;
        }
        Ok(())
    }
    /// Release all display resources once every current context is unbound.
    /// Old contexts and surfaces stay invalid if the display is reinitialized.
    pub fn terminate(&self) -> Result<()> {
        let mut state = self.0.lock().unwrap();
        if state.bindings != 0 {
            return Err(Error::BadAccess.record());
        }
        state.initialized = false;
        Ok(())
    }
    fn generation(&self) -> Result<u64> {
        let state = self.0.lock().unwrap();
        if !state.initialized {
            return Err(Error::NotInitialized.record());
        }
        Ok(state.generation)
    }
    pub fn current() -> Option<Self> {
        CURRENT.with_borrow(|b| b.as_ref().map(|b| b.context.0.display.clone()))
    }
    pub fn query(&self, query: Query) -> Result<&'static str> {
        self.generation()?;
        Ok(match query {
            Query::Vendor => "Shiraz",
            Query::Version => "Shiraz CPU window adapter",
            Query::ClientApis => "OpenGL_ES (software subset)",
            Query::Extensions => {
                "EGL_EXT_buffer_age EGL_KHR_partial_update EGL_KHR_swap_buffers_with_damage EGL_EXT_swap_buffers_with_damage"
            }
        })
    }
    pub fn configs(&self) -> Result<&'static [Config]> {
        self.generation()?;
        Ok(&[CONFIG])
    }
    pub fn choose_config(&self, request: Requirements) -> Result<Option<Config>> {
        self.generation()?;
        Ok((request
            .rgba_bits
            .into_iter()
            .zip(CONFIG.rgba_bits)
            .all(|(want, have)| want <= have)
            && request.samples <= CONFIG.samples
            && request.depth_bits <= CONFIG.depth_bits
            && request.stencil_bits <= CONFIG.stencil_bits
            && request.surface.is_none_or(|s| CONFIG.surfaces.contains(&s))
            && request.client.is_none_or(|c| CONFIG.clients.contains(&c)))
        .then_some(CONFIG))
    }
    pub fn create_context(&self, client: Client) -> Result<Context> {
        Ok(Context(Arc::new(ContextInner {
            display: self.clone(),
            generation: self.generation()?,
            client,
            gl: Mutex::new(Gl::new(client)),
        })))
    }
    pub fn create_window_surface(&self, window: &NativeWindow) -> Result<Surface> {
        let (w, h) = window.dimensions();
        self.surface(
            SurfaceKind::Window,
            Some(window.clone()),
            self.allocate(w, h)?,
        )
    }
    pub fn create_pbuffer(&self, width: u32, height: u32) -> Result<Surface> {
        self.surface(SurfaceKind::Pbuffer, None, self.allocate(width, height)?)
    }
    fn allocate(&self, width: u32, height: u32) -> Result<HardwareBuffer> {
        self.generation()?;
        Ok(HardwareBuffer::allocate(Descriptor::rgba(
            width,
            height,
            CPU_READ | CPU_WRITE,
        ))?)
    }
    pub fn create_pixmap(&self, buffer: &HardwareBuffer) -> Result<Surface> {
        self.surface(SurfaceKind::Pixmap, None, buffer.clone())
    }
    pub fn pbuffer_from_client_buffer(&self, buffer: &HardwareBuffer) -> Result<Surface> {
        self.surface(SurfaceKind::Pbuffer, None, buffer.clone())
    }
    fn surface(
        &self,
        kind: SurfaceKind,
        window: Option<NativeWindow>,
        buffer: HardwareBuffer,
    ) -> Result<Surface> {
        let generation = self.generation()?;
        validate(&buffer)?;
        Ok(Surface(Arc::new(SurfaceInner {
            display: self.clone(),
            generation,
            kind,
            window,
            target: Mutex::new(Target::new(buffer)),
            busy: AtomicBool::new(false),
        })))
    }
    pub fn create_image(&self, buffer: &HardwareBuffer) -> Result<Image> {
        self.generation()?;
        validate(buffer)?;
        Ok(Image(buffer.clone()))
    }
}

fn validate(buffer: &HardwareBuffer) -> Result<()> {
    let desc = buffer.describe();
    if desc.format != Format::Rgba8888 || desc.usage & 0xf == 0 || desc.usage & 0xf0 == 0 {
        return Err(Error::BadMatch.record());
    }
    Ok(())
}

/// A retained handle to the same CPU allocation, without an address or descriptor.
#[derive(Clone)]
pub struct Image(HardwareBuffer);
impl Image {
    pub fn client_buffer(&self) -> HardwareBuffer {
        self.0.clone()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwapBehavior {
    Destroyed,
    Preserved,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Attribute {
    Swap(SwapBehavior),
    DefaultResolve,
    BoxResolve,
    Width,
    Height,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfaceInfo {
    pub width: u32,
    pub height: u32,
    pub kind: SurfaceKind,
    pub age: u32,
    pub swap: SwapBehavior,
}
struct SurfaceInner {
    display: Display,
    generation: u64,
    kind: SurfaceKind,
    window: Option<NativeWindow>,
    target: Mutex<Target>,
    busy: AtomicBool,
}
#[derive(Clone)]
pub struct Surface(Arc<SurfaceInner>);
struct Lease(Surface);
impl Drop for Lease {
    fn drop(&mut self) {
        self.0.0.busy.store(false, Ordering::Release);
    }
}
impl Surface {
    pub fn same_surface(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub fn current_draw() -> Option<Self> {
        CURRENT.with_borrow(|b| b.as_ref().map(|b| b.draw.clone()))
    }
    pub fn current_read() -> Option<Self> {
        CURRENT.with_borrow(|b| b.as_ref().map(|b| b.read.clone()))
    }
    fn lease(&self) -> Result<Lease> {
        self.0
            .busy
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| Error::BadAccess.record())?;
        Ok(Lease(self.clone()))
    }
    fn check(&self) -> Result<()> {
        if self.0.generation != self.0.display.generation()? {
            return Err(Error::BadSurface.record());
        }
        Ok(())
    }
    pub fn query(&self) -> Result<SurfaceInfo> {
        self.check()?;
        let (width, height) = match &self.0.window {
            Some(w) => w.dimensions(),
            None => self.0.target.lock().unwrap().dimensions(),
        };
        Ok(SurfaceInfo {
            width,
            height,
            kind: self.0.kind,
            age: 0,
            swap: SwapBehavior::Destroyed,
        })
    }
    pub fn set_attribute(&self, attribute: Attribute) -> Result<()> {
        self.check()?;
        match attribute {
            Attribute::Swap(SwapBehavior::Destroyed) | Attribute::DefaultResolve => Ok(()),
            Attribute::Width | Attribute::Height => Err(Error::BadAttribute.record()),
            _ => Err(Error::BadMatch.record()),
        }
    }
    // A cached default framebuffer follows producer geometry changes. Offscreen
    // framebuffer bindings do not affect the target used by swap_buffers.
    pub(crate) fn target(&self) -> Result<Target> {
        let mut target = self.0.target.lock().unwrap();
        if let Some(window) = &self.0.window {
            let (w, h) = window.dimensions();
            if (w, h) != target.dimensions() {
                *target = Target::new(self.0.display.allocate(w, h)?);
            }
        }
        Ok(target.clone())
    }
    pub fn copy_buffers(&self, dest: &HardwareBuffer) -> Result<()> {
        self.check()?;
        validate(dest)?;
        let src = self.target()?.color;
        if src.same_allocation(dest) {
            return Ok(());
        }
        let (a, b) = (src.describe(), dest.describe());
        if (a.width, a.height) != (b.width, b.height) {
            return Err(Error::BadMatch.record());
        }
        let pixels = src.read(None)?;
        dest.write(None)?.copy_from_slice(&pixels);
        Ok(())
    }
    pub fn bind_tex_image(&self) -> Result<TextureImage> {
        self.check()?;
        if self.0.kind != SurfaceKind::Pbuffer {
            return Err(Error::BadMatch.record());
        }
        Ok(TextureImage {
            _lease: self.lease()?,
            image: Image(self.target()?.color),
        })
    }
}
/// Keeps an offscreen surface out of the draw queue while in use as a texture.
pub struct TextureImage {
    _lease: Lease,
    image: Image,
}
impl TextureImage {
    pub fn image(&self) -> &Image {
        &self.image
    }
}

struct ContextInner {
    display: Display,
    generation: u64,
    client: Client,
    gl: Mutex<Gl>,
}
#[derive(Clone)]
pub struct Context(Arc<ContextInner>);
#[derive(Clone)]
struct Binding {
    context: Context,
    draw: Surface,
    read: Surface,
}

impl Context {
    pub fn same_context(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
    pub fn current() -> Option<Self> {
        CURRENT.with_borrow(|b| b.as_ref().map(|b| b.context.clone()))
    }
    pub fn client(&self) -> Client {
        self.0.client
    }
    /// Bind on the calling thread. A native window must be both the draw and
    /// read surface, matching the window adapter. Pbuffers can be distinct.
    pub fn make_current(&self, draw: &Surface, read: &Surface) -> Result<Current<'_>> {
        if CURRENT.with_borrow(Option::is_some) {
            return Err(Error::BadAccess.record());
        }
        let mut gl = self
            .0
            .gl
            .try_lock()
            .map_err(|_| Error::BadAccess.record())?;
        let display = &self.0.display;
        if !draw.0.display.same_display(display)
            || !read.0.display.same_display(display)
            || ((draw.0.window.is_some() || read.0.window.is_some()) && !draw.same_surface(read))
        {
            return Err(Error::BadMatch.record());
        }
        let draw_lease = draw.lease()?;
        let read_lease = if draw.same_surface(read) {
            None
        } else {
            Some(read.lease()?)
        };
        let dimensions = draw.query()?;
        read.check()?;
        {
            let mut state = display.0.lock().unwrap();
            if !state.initialized || state.generation != self.0.generation {
                return Err(Error::BadContext.record());
            }
            if draw.0.generation != state.generation || read.0.generation != state.generation {
                return Err(Error::BadSurface.record());
            }
            state.bindings += 1;
        }
        gl.attach(
            draw.clone(),
            read.clone(),
            dimensions.width,
            dimensions.height,
        );
        CURRENT.with_borrow_mut(|b| {
            *b = Some(Binding {
                context: self.clone(),
                draw: draw.clone(),
                read: read.clone(),
            })
        });
        Ok(Current {
            gl,
            draw: draw_lease,
            _read: read_lease,
            interval: 1,
        })
    }
}
/// An exclusive, thread-bound rendering context. A Rust panic during use
/// still releases its surfaces. The affected context cannot be reused.
pub struct Current<'a> {
    gl: MutexGuard<'a, Gl>,
    draw: Lease,
    _read: Option<Lease>,
    interval: u32,
}
impl Drop for Current<'_> {
    fn drop(&mut self) {
        self.gl.detach();
        CURRENT.with_borrow_mut(|b| *b = None);
        self.draw.0.0.display.0.lock().unwrap().bindings -= 1;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presentation {
    Posted,
    /// Window geometry changed during rendering. Redraw at the new size.
    Resized,
    Offscreen,
}

impl Current<'_> {
    pub fn gl(&mut self) -> &mut Gl {
        &mut self.gl
    }
    /// Commands finish synchronously. A swap interval is only a scheduling
    /// hint for the caller's presentation loop, with no native refresh clock.
    pub fn set_swap_interval(&mut self, interval: u32) {
        self.interval = interval.min(1);
    }
    pub fn swap_interval(&self) -> u32 {
        self.interval
    }
    /// The retained buffer is posted in full. Damage rectangles are hints.
    pub fn set_damage_region(&self, rects: &[Rect]) -> Result<()> {
        if rects.iter().any(|r| r.right < r.left || r.bottom < r.top) {
            return Err(Error::BadParameter.record());
        }
        Ok(())
    }
    pub fn swap_with_damage(&mut self, rects: &[Rect]) -> Result<Presentation> {
        self.set_damage_region(rects)?;
        self.swap_buffers()
    }
    pub fn swap_buffers(&mut self) -> Result<Presentation> {
        let surface = &self.draw.0.0;
        let Some(window) = &surface.window else {
            return Ok(Presentation::Offscreen);
        };
        let target = surface.target.lock().unwrap().clone();
        let (w, h) = target.dimensions();
        // Copy before invoking the sink. Listeners may inspect the image.
        let mut back = window.lock()?;
        if back.dimensions() != (w, h) {
            return Ok(Presentation::Resized);
        }
        back.rgba_mut().copy_from_slice(&target.color.read(None)?);
        back.unlock_and_post()?;
        Ok(Presentation::Posted)
    }
    /// Commands issued by this context are complete before the call returns.
    pub fn completion_fence(&self) -> Fence {
        Fence::default()
    }
    pub fn wait_client(&self) -> Result<()> {
        self.completion_fence().wait(None)?;
        Ok(())
    }
    pub fn release(self) {
        drop(self);
    }
}
