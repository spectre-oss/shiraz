// SPDX-License-Identifier: GPL-3.0-only
use shiraz_window::{buffer::*, fence::Fence, reader::*, surface::*, *};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

#[test]
fn resize_preserves_overlap_and_updates_default() -> Result<()> {
    assert!(NativeWindow::new(0, 5).is_err());
    assert!(NativeWindow::new(8192, 8192).is_err());
    let w = NativeWindow::new(2, 3)?;
    assert_eq!(w.format(), 1);
    let initial = w.snapshot();
    let mut back = w.lock()?;
    assert_eq!(back.dirty(), Rect::full(2, 3));
    assert_eq!(back.stride(), 2);
    back.rgba_mut()[..4].copy_from_slice(&[255, 64, 32, 128]);
    assert!(matches!(w.lock(), Err(Error::Busy)));
    assert_eq!(w.resize(5, 7), Err(Error::Busy));
    assert_eq!(w.revision(), initial.revision());
    assert_eq!(w.snapshot().rgba()[0], 0);
    back.unlock_and_post()?;
    let frame = w.snapshot();
    let mut out = [0; 6];
    frame.copy_argb(&mut out)?;
    assert_eq!(out[0], 0x80ff4020);
    assert_eq!(frame.copy_argb(&mut out[..5]), Err(Error::Invalid));
    assert_eq!(initial.rgba()[0], 0);
    w.lock()?.rgba_mut()[0] = 8; // cancelled, no publication
    assert_eq!(w.revision(), frame.revision());
    w.resize(2, 3)?;
    assert_eq!(w.revision(), frame.revision());
    w.set_buffers_geometry(5, 7, 1)?;
    assert_eq!(w.snapshot().rgba()[0], 255);
    assert_eq!(w.post_argb(2, 3, &[1; 6]), Err(Error::StaleFrame));
    w.resize(5, 7)?;
    w.set_buffers_geometry(2, 2, 1)?;
    w.set_buffers_geometry(0, 0, 0)?;
    assert_eq!(w.dimensions(), (5, 7));
    assert_eq!(w.resize(0, 0), Err(Error::Invalid));
    assert_eq!(w.set_buffers_geometry(1, 1, 4), Err(Error::Invalid));
    w.post_argb(5, 7, &[0xdeadbeef; 35])?;
    assert_eq!(&w.snapshot().rgba()[..4], &[0xad, 0xbe, 0xef, 0xde]);
    Ok(())
}

#[test]
fn hardware_buffers_share_locks_and_honor_access() -> Result<()> {
    for usage in [1, 4, 0x10, 0x40, 0x400, u64::MAX] {
        assert!(!Descriptor::rgba(8, 8, usage).is_supported());
    }
    let mut desc = Descriptor::rgba(8, 8, CPU_READ | CPU_WRITE);
    desc.layers = 2;
    assert!(!desc.is_supported());
    desc.layers = 1;
    desc.format = Format::Rgb565;
    let h = HardwareBuffer::allocate(desc)?;
    assert_eq!(h.describe().stride(), 8);
    assert_eq!(h.read(None)?.len(), 128);
    let (tx, rx) = mpsc::channel();
    h.send_handle(&tx)?;
    let copy = HardwareBuffer::receive_handle(&rx)?;
    assert!(h.same_allocation(&copy));
    {
        let mut writer = copy.write(Some(Rect::full(8, 8)))?;
        writer[0] = 42;
        assert!(matches!(h.read(None), Err(Error::Busy)));
    }
    let r = h.read(None)?;
    assert_eq!(copy.read(None)?[0], 42);
    assert!(matches!(copy.write(None), Err(Error::Busy)));
    drop(r);
    assert!(matches!(
        copy.read(Some(Rect::full(9, 8))),
        Err(Error::Invalid)
    ));
    let locked = HardwareBuffer::allocate(Descriptor::rgba(8, 8, GPU_SAMPLED_IMAGE))?;
    assert!(matches!(locked.read(None), Err(Error::PermissionDenied)));
    Ok(())
}

#[test]
fn image_backpressure_next_latest_and_fences() -> Result<()> {
    let reader = ImageReader::new(2, 1, 2)?;
    let w = reader.window();
    let (tx, rx) = mpsc::channel();
    reader.set_listener(Some(Arc::new(move |source| {
        tx.send(source.window().revision()).unwrap();
    })));
    assert!(matches!(reader.acquire_next(), Err(Error::NoBuffer)));
    w.post_argb(2, 1, &[0xff112233; 2])?;
    assert_eq!(rx.recv().unwrap(), w.revision());
    w.post_argb(2, 1, &[0xff445566; 2])?;
    let rev = w.revision();
    assert_eq!(w.post_argb(2, 1, &[1; 2]), Err(Error::Busy));
    assert_eq!(w.revision(), rev);
    let a = reader.acquire_latest()?;
    assert_eq!(a.plane_count(), 1);
    assert_eq!(a.crop_rect(), Rect::full(2, 1));
    let p = a.plane(0)?;
    assert_eq!((p.pixel_stride, p.row_stride), (4, 8));
    assert_eq!(&p.data[..4], &[0x44, 0x55, 0x66, 0xff]);
    drop(p);
    assert!(matches!(reader.acquire_next(), Err(Error::NoBuffer)));
    w.post_argb(2, 1, &[0x01020304; 2])?;
    w.post_argb(2, 1, &[0x05060708; 2])?;
    let (b, ready) = reader.acquire_async(true)?;
    assert!(ready.signaled());
    // With only one acquire slot left, acquireLatest must not drop an image.
    assert_eq!(b.plane(0)?.data[0], 2);
    assert!(b.timestamp() > a.timestamp());
    assert!(matches!(
        reader.acquire_next(),
        Err(Error::MaxImagesAcquired)
    ));
    let (f, signal) = Fence::pending();
    a.release_async(f);
    assert!(matches!(
        reader.acquire_next(),
        Err(Error::MaxImagesAcquired)
    ));
    signal.signal();
    let c = reader.acquire_next()?;
    assert_eq!(c.plane(0)?.data[0], 6);
    drop(reader);
    assert_eq!(w.post_argb(2, 1, &[1; 2]), Err(Error::Closed));
    assert_eq!(c.plane(0)?.data[0], 6);
    Ok(())
}

#[test]
fn private_images_and_fence_merge() -> Result<()> {
    assert!(ImageReader::with_usage(1, 1, ImageFormat::Private, CPU_READ, 1).is_err());
    let reader = ImageReader::with_usage(1, 1, ImageFormat::Private, GPU_SAMPLED_IMAGE, 1)?;
    reader.window().post_argb(1, 1, &[123])?;
    let img = reader.acquire_next()?;
    assert_eq!(img.plane_count(), 0);
    assert!(img.plane(0).is_err());
    assert!(img.hardware_buffer().read(None).is_err());
    let (a, sa) = Fence::pending();
    let (b, sb) = Fence::pending();
    let f = a.merge(&b).merge(&a);
    assert_eq!(f.points(), 2);
    sa.signal();
    assert_eq!(f.wait(Some(Duration::ZERO)), Err(Error::Timeout));
    let worker = std::thread::spawn(move || sb.signal());
    f.wait(Some(Duration::from_secs(2)))?;
    worker.join().unwrap();
    Ok(())
}

#[test]
fn atomic_commit_rollback_and_reentrant_hooks() -> Result<()> {
    let root = SurfaceControl::new(None, "root");
    let child = SurfaceControl::new(Some(&root), "child");
    let mut t = Transaction::default();
    let (f, signal) = Fence::pending();
    let update = t.edit(&child);
    update.z_order = Some(5);
    update.set_buffer(
        Some(HardwareBuffer::allocate(Descriptor::rgba(4, 4, 0x33))?),
        f,
    );
    update.position = Some([10, 20]);
    update.scale = Some([2., 2.]);
    update.alpha = Some(0.75);
    update.set_frame_rate(60., 1, 0);
    t.edit(&root).visible = Some(false);
    let hooks = Arc::new(Mutex::new(Vec::new()));
    let record = hooks.clone();
    let c = child.clone();
    t.on_commit(move |stats| {
        assert_eq!(c.state().position, [10, 20]);
        assert_eq!(stats.acquire_time(&c), Some(stats.latch_time));
        assert!(stats.latch_time > 0);
        record.lock().unwrap().push(1);
    });
    let record = hooks.clone();
    t.on_complete(move |stats| {
        assert_eq!(stats.controls().len(), 2);
        record.lock().unwrap().push(2);
    });
    assert!(matches!(t.apply(), Err(Error::Busy)));
    assert!(root.state().visible);
    signal.signal();
    t.edit(&root).reparent(Some(&child));
    assert!(matches!(t.apply(), Err(Error::Invalid)));
    assert!(root.state().visible);
    assert_eq!(child.state().z_order, 0);
    t.edit(&root).reparent(None);
    t.apply()?;
    assert_eq!(*hooks.lock().unwrap(), [1, 2]);
    assert!(!root.state().visible);
    assert_eq!(child.state().frame_rate.hz, 60.);
    t.edit(&child).clear_frame_rate();
    t.apply()?;
    assert_eq!(child.state().frame_rate.hz, 0.);
    assert_eq!(child.state().alpha, 0.75);
    Ok(())
}

#[test]
fn texture_attachment_fetches_owned_frame() -> Result<()> {
    let w = NativeWindow::new(1, 1)?;
    let mut st = SurfaceTexture::new(w.clone());
    assert!(st.update_tex_image().is_err());
    st.attach(3)?;
    w.post_rgba(1, 1, &[3, 4, 5, 6])?;
    let frame = st.update_tex_image()?;
    assert_eq!(frame.rgba(), [3, 4, 5, 6]);
    assert_eq!(st.timestamp(), frame.timestamp());
    assert_eq!(st.transform_matrix()[15], 1.);
    st.detach();
    assert!(st.update_tex_image().is_err());
    Ok(())
}

#[test]
fn merged_fence_info_preserves_first_signal_time() {
    let (a, sa) = Fence::pending();
    let (b, sb) = Fence::pending();
    let merged = a.merge(&b).merge(&a);
    assert_eq!(merged.info().signal_times, [None, None]);
    sa.signal();
    let snapshot = merged.info();
    assert!(snapshot.signal_times[0].is_some());
    assert!(!snapshot.signaled());
    sa.signal();
    sb.signal();
    let complete = merged.info();
    assert!(complete.signaled());
    assert_eq!(complete.signal_times[0], snapshot.signal_times[0]);
    assert!(complete.signal_times[1] >= complete.signal_times[0]);
}

#[test]
fn reader_resize_rejects_mismatched_frames_and_recovers() -> Result<()> {
    let reader = ImageReader::new(4, 3, 2)?;
    assert_eq!(
        (reader.width(), reader.height(), reader.max_images()),
        (4, 3, 2)
    );
    let producer = reader.window();
    let mut texture = SurfaceTexture::new(producer.clone());
    assert_eq!(texture.attach(0), Err(Error::Invalid));
    texture.attach(1)?;
    assert_eq!(texture.attach(2), Err(Error::Busy));
    assert_eq!(texture.update_tex_image()?.timestamp(), 0);
    assert_ne!(texture.timestamp(), 0);
    let w = texture.window();
    assert_eq!(w.post_argb(4, 3, &[1; 11]), Err(Error::Invalid));
    assert_eq!(w.post_rgba(4, 3, &[0; 47]), Err(Error::Invalid));
    assert_eq!(
        NativeWindow::post_rgba_to_all(&[], 4, 3, &[0; 48]),
        Err(Error::Invalid)
    );
    w.resize(3, 4)?;
    assert_eq!(producer.post_rgba(4, 3, &[0; 48]), Err(Error::StaleFrame));
    assert_eq!(producer.post_rgba(3, 4, &[0; 48]), Err(Error::StaleFrame));
    assert!(matches!(reader.acquire_next(), Err(Error::NoBuffer)));
    w.resize(4, 3)?;
    w.post_rgba(4, 3, &[1; 48])?;
    assert_eq!(reader.acquire_next()?.format(), reader.format());
    Ok(())
}

#[test]
fn invalid_properties_leave_the_whole_transaction_pending() -> Result<()> {
    let child = SurfaceControl::new(None, "text");
    let parent = SurfaceControl::new(None, "list");
    let other = SurfaceControl::new(None, "other");
    assert_eq!(child.name(), "text");
    let mut t = Transaction::default();
    t.edit(&child).reparent(Some(&parent));
    t.edit(&parent).scale = Some([1.5, 1.5]);
    for invalid in [f64::NAN, -0.1, 1.1] {
        t.edit(&child).alpha = Some(invalid);
        assert!(matches!(t.apply(), Err(Error::Invalid)));
        assert!(child.state().parent.is_none());
        assert_eq!(parent.state().scale, [1., 1.]);
    }
    t.edit(&child).alpha = Some(0.25);
    t.desired_present_time = Some(105);
    let stats = t.apply()?;
    assert_eq!(stats.desired_present_time, Some(105));
    assert_eq!(child.state().parent.unwrap().name(), "list");
    assert_eq!(parent.state().scale, [1.5, 1.5]);
    assert!(stats.previous_release_fence(&parent).unwrap().signaled());
    assert!(stats.previous_release_fence(&other).is_none());
    Ok(())
}
