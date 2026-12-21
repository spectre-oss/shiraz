// SPDX-License-Identifier: GPL-3.0-only
use shiraz_window::{
    NativeWindow, Rect,
    buffer::{Descriptor, HardwareBuffer},
    vulkan::*,
};
use std::time::Duration;

#[test]
fn discovery_and_command_scope() -> VkResult<()> {
    assert_eq!(
        Command::lookup(Scope::Global, "vkGetInstanceProcAddr"),
        Some(Command::GetInstanceProcAddr)
    );
    assert_eq!(Command::lookup(Scope::Global, "vkDestroyInstance"), None);
    assert_eq!(
        Command::lookup(Scope::Instance, "vkCreateAndroidSurfaceKHR"),
        Some(Command::CreateAndroidSurfaceKHR)
    );
    assert_eq!(
        Command::lookup(Scope::Device, "vkQueuePresentKHR"),
        Some(Command::QueuePresentKHR)
    );
    assert_eq!(Command::lookup(Scope::Device, "vkUnknown"), None);
    assert_eq!(
        Command::lookup(Scope::Device, "vkGetDeviceProcAddr"),
        Some(Command::GetDeviceProcAddr)
    );
    assert_eq!(Command::lookup(Scope::Device, "vkCreateDevice"), None);
    assert!(matches!(
        Instance::hardware(),
        Err(VkError::IncompatibleDriver)
    ));
    assert!(matches!(
        Instance::software(&[], &["invalid"]),
        Err(VkError::LayerNotPresent)
    ));
    assert!(matches!(
        Instance::software(&["invalid"], &[]),
        Err(VkError::ExtensionNotPresent)
    ));
    let instance = Instance::software(&INSTANCE_EXTENSIONS, &[])?;
    assert!(Instance::layers().is_empty());
    let p = &instance.devices()[0];
    assert!(!p.properties().hardware_acceleration);
    let device = p.create_device(&DEVICE_EXTENSIONS)?;
    assert!(device.queue(0, 1).is_err());
    let queue = device.queue(0, 0)?;
    assert_eq!(queue.submit(|| queue.wait_idle()), Err(VkError::NotReady));
    device.wait_idle()
}

#[test]
fn present_and_recreate_after_resize() -> VkResult<()> {
    let instance = Instance::software(&[], &[])?;
    let device = instance.devices()[0].create_device(&DEVICE_EXTENSIONS)?;
    let queue = device.queue(0, 0)?;
    let win = NativeWindow::new(640, 360)?;
    let surface = Surface::new(&win);
    assert_eq!(surface.capabilities()?.extent, (640, 360));
    win.resize(800, 480)?;
    assert_eq!(surface.present_rectangle()?, Rect::full(800, 480));
    let chain = surface.create_swapchain(3, SurfaceFormat::Rgba, PresentMode::Fifo, None)?;
    assert_eq!(chain.images().len(), 3);
    let a = chain.acquire(None)?;
    assert_eq!(a.index(), 0);
    a.buffer().write(None)?[..4].copy_from_slice(&[0x11, 0x22, 0x33, 0xff]);
    queue.present(a)?;
    let mut out = vec![0; 800 * 480];
    win.snapshot().copy_argb(&mut out)?;
    assert_eq!(out[0], 0xff112233);
    let b = chain.acquire(None)?;
    assert_eq!(b.index(), 1);
    let next =
        surface.create_swapchain(1, SurfaceFormat::Bgra, PresentMode::Mailbox, Some(&chain))?;
    assert_eq!(next.images().len(), 2);
    assert!(matches!(chain.acquire(None), Err(VkError::OutOfDate)));
    assert_eq!(queue.present(b), Err(VkError::OutOfDate));
    let b = next.acquire(None)?;
    let other = next.acquire(None)?;
    assert!(matches!(
        next.acquire(Some(Duration::ZERO)),
        Err(VkError::NotReady)
    ));
    assert!(matches!(
        next.acquire(Some(Duration::from_millis(1))),
        Err(VkError::Timeout)
    ));
    b.buffer().write(None)?[..4].copy_from_slice(&[0xaa, 0xbb, 0xcc, 0xff]);
    queue.present(b)?;
    win.snapshot().copy_argb(&mut out)?;
    assert_eq!(out[0], 0xffccbbaa);
    drop(other);
    win.resize(320, 240)?;
    assert!(matches!(next.acquire(None), Err(VkError::OutOfDate)));
    surface.destroy();
    assert!(matches!(surface.capabilities(), Err(VkError::SurfaceLost)));
    Ok(())
}

#[test]
fn owned_import_export_and_size_checks() -> VkResult<()> {
    let i = Instance::software(&[], &[])?;
    let device = i.devices()[0].create_device(&[])?;
    let h = HardwareBuffer::allocate(Descriptor::rgba(64, 32, 0x33))?;
    let p = DeviceMemory::properties(&h)?;
    assert_eq!(p.size, 8192);
    assert_eq!(p.memory_type_bits, 1);
    let memory = device.allocate_memory(p.size, Some(&h))?;
    let exported = memory.hardware_buffer();
    assert!(exported.same_allocation(&h));
    assert!(matches!(
        device.allocate_memory(p.size + 1, Some(&h)),
        Err(VkError::InvalidExternalHandle)
    ));
    drop(memory);
    exported.write(None)?[0] = 91;
    assert_eq!(h.read(None)?[0], 91);
    let memory = device.allocate_memory(4097, None)?;
    assert!(memory.hardware_buffer().describe().size()? >= 4097);
    assert!(device.allocate_memory(u64::MAX, None).is_err());
    Ok(())
}

#[test]
fn locked_image_and_destroyed_surface_release_acquired_slots() -> VkResult<()> {
    let instance = Instance::software(&[], &[])?;
    assert!(matches!(
        instance.devices()[0].create_device(&["X"]),
        Err(VkError::ExtensionNotPresent)
    ));
    let surface = Surface::new(&NativeWindow::new(2, 2)?);
    assert!(surface.supports(0));
    assert!(!surface.supports(1));
    let other = Surface::new(&NativeWindow::new(2, 2)?);
    let chain = surface.create_swapchain(2, SurfaceFormat::Bgra, PresentMode::Immediate, None)?;
    assert_eq!(chain.mode(), PresentMode::Immediate);
    assert!(matches!(
        other.create_swapchain(2, SurfaceFormat::Rgba, PresentMode::Fifo, Some(&chain)),
        Err(VkError::Invalid)
    ));
    let a = chain.acquire(None)?;
    let b = chain.acquire(None)?;
    let guard = chain.images()[a.index()].write(None)?;
    let queue = Queue::default();
    assert_eq!(queue.present(a), Err(VkError::NotReady));
    drop(guard);
    let a = chain.acquire(Some(Duration::ZERO))?;
    assert!(matches!(
        chain.acquire(Some(Duration::from_millis(1))),
        Err(VkError::Timeout)
    ));
    let pending = chain.clone();
    let waiter = std::thread::spawn(move || pending.acquire(Some(Duration::from_secs(2))).err());
    surface.destroy();
    assert!(!surface.supports(0));
    assert_eq!(waiter.join().unwrap(), Some(VkError::SurfaceLost));
    assert_eq!(queue.present(a), Err(VkError::SurfaceLost));
    drop(b);
    for (e, v) in [
        (shiraz_window::Error::OutOfMemory, VkError::OutOfMemory),
        (shiraz_window::Error::StaleFrame, VkError::OutOfDate),
        (shiraz_window::Error::Closed, VkError::SurfaceLost),
        (shiraz_window::Error::Invalid, VkError::Invalid),
    ] {
        assert_eq!(VkError::from(e), v);
    }
    Ok(())
}

#[test]
fn queue_serializes_commands_and_recovers_from_unwinding() -> VkResult<()> {
    use std::sync::mpsc::channel;
    let queue = Queue::default();
    let (begin, started) = channel();
    let (end, done) = channel();
    let first = queue.clone();
    let worker = std::thread::spawn(move || {
        first.submit(|| {
            begin.send(()).unwrap();
            done.recv_timeout(Duration::from_secs(5)).unwrap();
            Err::<(), _>(VkError::DeviceLost)
        })
    });
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let second = queue.clone();
    let (sent, received) = channel();
    let next = std::thread::spawn(move || {
        second.submit(|| {
            sent.send(()).unwrap();
            Ok(())
        })
    });
    assert!(received.recv_timeout(Duration::from_millis(15)).is_err());
    end.send(()).unwrap();
    assert_eq!(worker.join().unwrap(), Err(VkError::DeviceLost));
    received.recv_timeout(Duration::from_secs(5)).unwrap();
    next.join().unwrap()?;
    assert!(
        std::panic::catch_unwind(|| queue.submit::<()>(|| panic!("cancel rendering"))).is_err()
    );
    queue.wait_idle()
}
