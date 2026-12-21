// SPDX-License-Identifier: GPL-3.0-only
//! The software path of Shiraz's Android surface and hardware-buffer extensions.
//! This is **not** a Vulkan driver. Hardware discovery fails explicitly. Call
//! [Instance::software] to opt into CPU presentation and Rust command submission.
//! Dynamic symbol queries return typed command identifiers, never pointers.
use crate::{
    Error, NativeWindow, Rect,
    buffer::{Descriptor, Format, HardwareBuffer},
};
use std::{
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VkError {
    IncompatibleDriver,
    LayerNotPresent,
    ExtensionNotPresent,
    Invalid,
    OutOfDate,
    SurfaceLost,
    InvalidExternalHandle,
    OutOfMemory,
    NotReady,
    Timeout,
    DeviceLost,
}
pub type VkResult<T> = std::result::Result<T, VkError>;
impl From<Error> for VkError {
    fn from(e: Error) -> Self {
        match e {
            Error::OutOfMemory => Self::OutOfMemory,
            Error::Busy => Self::NotReady,
            Error::StaleFrame => Self::OutOfDate,
            Error::Closed => Self::SurfaceLost,
            _ => Self::Invalid,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Global,
    Instance,
    Device,
}
macro_rules! commands{
    ($($scope:ident: [$($name:ident),+]),+ $(,)?)=>{
        #[derive(Clone, Copy, PartialEq, Eq,Debug)]
        pub enum Command{$($($name,)+)+}
        impl Command{
            pub fn lookup(scope:Scope,name:&str)->Option<Self>{
                let (required,command)=match name {
                    $($(concat!("vk",stringify!($name))=>(Scope::$scope,Self::$name),)+)+
                    _=>return None,
                };
                (scope==Scope::Instance || required==scope).then_some(command)
            }
        }
    }
}
commands! {
    Global:[GetInstanceProcAddr,EnumerateInstanceVersion,EnumerateInstanceExtensionProperties,
            EnumerateInstanceLayerProperties,CreateInstance],
    Instance:[DestroyInstance,EnumeratePhysicalDevices,GetPhysicalDeviceProperties,
            GetPhysicalDeviceFeatures,GetPhysicalDeviceMemoryProperties,GetPhysicalDeviceQueueFamilyProperties,
            EnumerateDeviceExtensionProperties,CreateDevice,CreateAndroidSurfaceKHR,DestroySurfaceKHR,
            GetPhysicalDeviceSurfaceSupportKHR,GetPhysicalDeviceSurfaceCapabilitiesKHR,
            GetPhysicalDeviceSurfaceCapabilities2KHR,GetPhysicalDeviceSurfaceFormatsKHR,
            GetPhysicalDeviceSurfaceFormats2KHR,GetPhysicalDeviceSurfacePresentModesKHR,
            GetPhysicalDevicePresentRectanglesKHR],
    Device:[GetDeviceProcAddr,DestroyDevice,DeviceWaitIdle,GetDeviceQueue,GetDeviceQueue2,QueueSubmit,QueueWaitIdle,
            CreateSwapchainKHR,DestroySwapchainKHR,GetSwapchainImagesKHR,AcquireNextImageKHR,
            AcquireNextImage2KHR,QueuePresentKHR,AllocateMemory,FreeMemory,
            GetAndroidHardwareBufferPropertiesANDROID,GetMemoryAndroidHardwareBufferANDROID]
}

pub const INSTANCE_EXTENSIONS: [&str; 3] = [
    "VK_KHR_surface",
    "VK_KHR_android_surface",
    "VK_KHR_get_surface_capabilities2",
];
pub const DEVICE_EXTENSIONS: [&str; 2] = [
    "VK_KHR_swapchain",
    "VK_ANDROID_external_memory_android_hardware_buffer",
];
pub const API_VERSION: (u32, u32, u32) = (1, 1, 0);

pub struct Instance {
    device: PhysicalDevice,
}
impl Instance {
    pub fn hardware() -> VkResult<Self> {
        Err(VkError::IncompatibleDriver)
    }
    pub fn software(extensions: &[&str], layers: &[&str]) -> VkResult<Self> {
        if !layers.is_empty() {
            return Err(VkError::LayerNotPresent);
        }
        if extensions.iter().any(|e| !INSTANCE_EXTENSIONS.contains(e)) {
            return Err(VkError::ExtensionNotPresent);
        }
        Ok(Self {
            device: PhysicalDevice,
        })
    }
    pub fn layers() -> &'static [&'static str] {
        &[]
    }
    pub fn devices(&self) -> &[PhysicalDevice] {
        std::slice::from_ref(&self.device)
    }
}

pub struct PhysicalDevice;
#[derive(Clone, Copy, Debug)]
pub struct Properties {
    pub name: &'static str,
    pub host_visible: bool,
    pub queue_count: u32,
    pub max_allocation: u64,
    pub hardware_acceleration: bool,
    pub shader_execution: bool,
}
impl PhysicalDevice {
    pub fn properties(&self) -> Properties {
        Properties {
            name: "Shiraz CPU presentation",
            host_visible: true,
            queue_count: 1,
            max_allocation: 64 * 1024 * 1024,
            hardware_acceleration: false,
            shader_execution: false,
        }
    }
    pub fn create_device(&self, extensions: &[&str]) -> VkResult<Device> {
        if extensions.iter().any(|e| !DEVICE_EXTENSIONS.contains(e)) {
            return Err(VkError::ExtensionNotPresent);
        }
        Ok(Device {
            queue: Queue::default(),
        })
    }
}

pub struct Device {
    queue: Queue,
}
impl Device {
    pub fn queue(&self, family: u32, index: u32) -> VkResult<Queue> {
        if family != 0 || index != 0 {
            return Err(VkError::Invalid);
        }
        Ok(self.queue.clone())
    }
    pub fn wait_idle(&self) -> VkResult<()> {
        self.queue.wait_idle()
    }
    pub fn allocate_memory(
        &self,
        size: u64,
        import: Option<&HardwareBuffer>,
    ) -> VkResult<DeviceMemory> {
        if size == 0 || size > 64 * 1024 * 1024 {
            return Err(VkError::OutOfMemory);
        }
        if let Some(buffer) = import {
            if size > buffer.describe().size()? as u64 {
                return Err(VkError::InvalidExternalHandle);
            }
            return Ok(DeviceMemory(buffer.clone()));
        }
        let count = size.div_ceil(4) as u32;
        let width = count.min(8192);
        let height = count.div_ceil(width);
        Ok(DeviceMemory(HardwareBuffer::allocate(Descriptor::rgba(
            width, height, 0x33,
        ))?))
    }
}
pub struct DeviceMemory(HardwareBuffer);
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryProperties {
    pub size: u64,
    pub memory_type_bits: u32,
    pub format: Format,
}
impl DeviceMemory {
    pub fn properties(buffer: &HardwareBuffer) -> VkResult<MemoryProperties> {
        let desc = buffer.describe();
        Ok(MemoryProperties {
            size: desc.size()? as u64,
            memory_type_bits: 1,
            format: desc.format,
        })
    }
    pub fn hardware_buffer(&self) -> HardwareBuffer {
        self.0.clone()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceFormat {
    Rgba,
    RgbaSrgb,
    Bgra,
    BgraSrgb,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentMode {
    Fifo,
    Mailbox,
    Immediate,
}

#[derive(Clone, Debug)]
pub struct Capabilities {
    pub min_images: usize,
    pub max_images: usize,
    pub extent: (u32, u32),
    pub formats: [SurfaceFormat; 4],
    pub modes: [PresentMode; 3],
}
#[derive(Clone)]
pub struct Surface {
    window: NativeWindow,
    lost: Arc<AtomicBool>,
}
impl Surface {
    pub fn new(window: &NativeWindow) -> Self {
        Self {
            window: window.clone(),
            lost: Arc::new(AtomicBool::new(false)),
        }
    }
    pub fn destroy(&self) {
        self.lost.store(true, Ordering::Release);
    }
    pub fn supports(&self, queue_family: u32) -> bool {
        !self.lost.load(Ordering::Acquire) && queue_family == 0
    }
    pub fn capabilities(&self) -> VkResult<Capabilities> {
        if self.lost.load(Ordering::Acquire) {
            return Err(VkError::SurfaceLost);
        }
        Ok(Capabilities {
            min_images: 2,
            max_images: 4,
            extent: self.window.dimensions(),
            formats: [
                SurfaceFormat::Rgba,
                SurfaceFormat::RgbaSrgb,
                SurfaceFormat::Bgra,
                SurfaceFormat::BgraSrgb,
            ],
            modes: [
                PresentMode::Fifo,
                PresentMode::Mailbox,
                PresentMode::Immediate,
            ],
        })
    }
    pub fn present_rectangle(&self) -> VkResult<Rect> {
        let (w, h) = self.capabilities()?.extent;
        Ok(Rect::full(w, h))
    }
    pub fn create_swapchain(
        &self,
        min_images: usize,
        format: SurfaceFormat,
        mode: PresentMode,
        old: Option<&Swapchain>,
    ) -> VkResult<Swapchain> {
        let caps = self.capabilities()?;
        if let Some(old) = old
            && !Arc::ptr_eq(&old.0.surface.lost, &self.lost)
        {
            return Err(VkError::Invalid);
        }
        let count = min_images.clamp(caps.min_images, caps.max_images);
        let (w, h) = caps.extent;
        let images = (0..count)
            .map(|_| HardwareBuffer::allocate(Descriptor::rgba(w, h, 0x333)))
            .collect::<crate::Result<Vec<_>>>()?;
        let chain = Swapchain(Arc::new(Chain {
            surface: self.clone(),
            extent: caps.extent,
            format,
            mode,
            images,
            state: Mutex::new(Slots {
                next: 0,
                in_use: vec![false; count],
                retired: false,
            }),
            available: Condvar::new(),
        }));
        if let Some(previous) = old {
            previous.retire();
        }
        Ok(chain)
    }
}
struct Slots {
    next: usize,
    in_use: Vec<bool>,
    retired: bool,
}
struct Chain {
    surface: Surface,
    extent: (u32, u32),
    format: SurfaceFormat,
    mode: PresentMode,
    images: Vec<HardwareBuffer>,
    state: Mutex<Slots>,
    available: Condvar,
}
#[derive(Clone)]
pub struct Swapchain(Arc<Chain>);
impl Swapchain {
    pub fn images(&self) -> &[HardwareBuffer] {
        &self.0.images
    }
    pub fn mode(&self) -> PresentMode {
        self.0.mode
    }
    pub fn retire(&self) {
        self.0.state.lock().unwrap().retired = true;
        self.0.available.notify_all();
    }
    fn check(&self, state: &Slots) -> VkResult<()> {
        if state.retired || self.0.surface.capabilities()?.extent != self.0.extent {
            return Err(VkError::OutOfDate);
        }
        Ok(())
    }
    pub fn acquire(&self, timeout: Option<Duration>) -> VkResult<AcquiredImage> {
        let started = Instant::now();
        let mut state = self.0.state.lock().unwrap();
        loop {
            self.check(&state)?;
            let n = self.0.images.len();
            for offset in 0..n {
                let idx = (state.next + offset) % n;
                if !state.in_use[idx] {
                    state.in_use[idx] = true;
                    state.next = (idx + 1) % n;
                    return Ok(AcquiredImage {
                        chain: self.clone(),
                        index: idx,
                    });
                }
            }
            if timeout == Some(Duration::ZERO) {
                return Err(VkError::NotReady);
            }
            // The host can resize the window even if every image is acquired.
            let mut wait = Duration::from_millis(16);
            if let Some(limit) = timeout {
                wait = wait.min(
                    limit
                        .checked_sub(started.elapsed())
                        .ok_or(VkError::Timeout)?,
                );
            }
            state = self.0.available.wait_timeout(state, wait).unwrap().0;
        }
    }
}

/// Consuming this lease in present or dropping it releases the slot.
pub struct AcquiredImage {
    chain: Swapchain,
    index: usize,
}
impl AcquiredImage {
    pub fn index(&self) -> usize {
        self.index
    }
    pub fn buffer(&self) -> &HardwareBuffer {
        &self.chain.0.images[self.index]
    }
}
impl Drop for AcquiredImage {
    fn drop(&mut self) {
        self.chain.0.state.lock().unwrap().in_use[self.index] = false;
        self.chain.0.available.notify_one();
    }
}

#[derive(Default)]
struct QueueState {
    owner: Mutex<Option<std::thread::ThreadId>>,
    changed: Condvar,
}
#[derive(Clone, Default)]
pub struct Queue(Arc<QueueState>);
struct Submission<'a>(&'a QueueState);
impl Drop for Submission<'_> {
    fn drop(&mut self) {
        *self.0.owner.lock().unwrap() = None;
        self.0.changed.notify_all();
    }
}
impl Queue {
    /// Serialize synchronous Rust commands, allowing failures and unwinding to
    /// release the queue. Reject recursive submission instead of deadlocking.
    pub fn submit<T>(&self, work: impl FnOnce() -> VkResult<T>) -> VkResult<T> {
        let mut owner = self.0.owner.lock().unwrap();
        let current = std::thread::current().id();
        while let Some(active) = *owner {
            if active == current {
                return Err(VkError::NotReady);
            }
            owner = self.0.changed.wait(owner).unwrap();
        }
        *owner = Some(current);
        drop(owner);
        let _submission = Submission(&self.0);
        work()
    }
    pub fn wait_idle(&self) -> VkResult<()> {
        self.submit(|| Ok(()))
    }
    pub fn present(&self, image: AcquiredImage) -> VkResult<()> {
        self.submit(move || {
            let chain = &image.chain;
            chain.check(&chain.0.state.lock().unwrap())?;
            let (w, h) = chain.0.extent;
            let mut bytes = image.buffer().read(None)?.to_vec();
            if matches!(
                chain.0.format,
                SurfaceFormat::Bgra | SurfaceFormat::BgraSrgb
            ) {
                for px in bytes.as_chunks_mut::<4>().0 {
                    px.swap(0, 2);
                }
            }
            Ok(chain.0.surface.window.post_rgba(w, h, &bytes)?)
        })
    }
}
