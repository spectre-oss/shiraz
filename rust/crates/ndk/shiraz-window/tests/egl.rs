// SPDX-License-Identifier: GPL-3.0-only
//! Rust counterpart of tests/egl_window.cpp.
use shiraz_window::{
    NativeWindow, Rect,
    buffer::{Descriptor, HardwareBuffer},
    egl::*,
    gles::{Binding, Clear, Framebuffer, Region, Renderbuffer},
};

#[test]
fn headless_config_window_lifetime_damage_and_resize() -> Result<()> {
    let d = Display::software();
    assert_eq!(d.configs(), Err(Error::NotInitialized));
    assert_eq!(take_error(), Some(Error::NotInitialized));
    assert_eq!(take_error(), None);
    d.initialize()?;
    assert_eq!(d.query(Query::Vendor)?, "Shiraz");
    assert!(
        d.query(Query::Extensions)?
            .contains("EGL_KHR_partial_update")
    );
    bind_api(Api::OpenGlEs)?;
    assert_eq!(query_api(), Api::OpenGlEs);
    assert_eq!(bind_api(Api::OpenGl), Err(Error::Unsupported));
    let choices = d.configs()?;
    let request = Requirements {
        client: Some(Client::Es2),
        surface: Some(SurfaceKind::Window),
        ..Requirements::default()
    };
    assert_eq!(d.choose_config(request)?, Some(choices[0]));
    assert_eq!(
        d.choose_config(Requirements {
            samples: 4,
            ..request
        })?,
        None
    );
    for name in [
        "eglChooseConfig",
        "eglGetConfigAttrib",
        "eglGetCurrentDisplay",
        "eglSwapBuffersWithDamageEXT",
        "eglSwapBuffersWithDamageKHR",
        "glBindFramebuffer",
    ] {
        assert_eq!(Command::lookup(name).unwrap().name(), name);
    }
    assert!(Command::lookup("unknown").is_none());
    assert!(Command::lookup("eglDupNativeFenceFDANDROID").is_none());
    let ctx = d.create_context(Client::Es2)?;
    let p = d.create_pbuffer(2, 2)?;
    {
        let mut current = ctx.make_current(&p, &p)?;
        assert!(Context::current().unwrap().same_context(&ctx));
        assert!(Display::current().unwrap().same_display(&d));
        assert!(Surface::current_draw().unwrap().same_surface(&p));
        assert!(Surface::current_read().unwrap().same_surface(&p));
        assert_eq!(ctx.client(), Client::Es2);
        assert!(current.gl().renderer().contains("CPU"));
        assert!(current.gl().version().contains("OpenGL ES"));
        assert_eq!(current.swap_buffers()?, Presentation::Offscreen);
        assert_eq!(d.terminate(), Err(Error::BadAccess));
        assert!(matches!(ctx.make_current(&p, &p), Err(Error::BadAccess)));
        current.release();
    }
    assert!(Surface::current_draw().is_none());
    assert!(Context::current().is_none());
    assert!(Display::current().is_none());
    let window = NativeWindow::new(2, 2)?;
    let s = d.create_window_surface(&window)?;
    let output = window.clone();
    drop(window);
    let mut c = ctx.make_current(&s, &s)?;
    assert_eq!(c.swap_interval(), 1);
    c.set_swap_interval(0);
    assert_eq!(c.swap_interval(), 0);
    assert_eq!(s.query()?.age, 0);
    assert_eq!(s.query()?.swap, SwapBehavior::Destroyed);
    s.set_attribute(Attribute::Swap(SwapBehavior::Destroyed))?;
    s.set_attribute(Attribute::DefaultResolve)?;
    assert_eq!(
        s.set_attribute(Attribute::Swap(SwapBehavior::Preserved)),
        Err(Error::BadMatch)
    );
    assert_eq!(s.set_attribute(Attribute::Width), Err(Error::BadAttribute));
    assert_eq!(take_error(), Some(Error::BadAttribute));
    let invalid = Rect {
        left: 1,
        ..Rect::default()
    };
    assert_eq!(c.swap_with_damage(&[invalid]), Err(Error::BadParameter));
    for (i, pixel) in [0xffff0000, 0xff00ff00, 0xff0000ffu32]
        .into_iter()
        .enumerate()
    {
        let mut color = [0., 0., 0., 1.];
        color[i] = 1.;
        c.gl().state.clear_color = color;
        c.gl().clear(Clear::COLOR)?;
        assert_eq!(
            c.swap_with_damage(&[Rect::full(2, 2)])?,
            Presentation::Posted
        );
        let mut pixels = [0; 4];
        output.snapshot().copy_argb(&mut pixels)?;
        assert_eq!(pixels, [pixel; 4]);
    }
    for w in [8, 3, 12] {
        output.set_buffers_geometry(w, w + 2, 1)?;
        assert_eq!(c.swap_buffers()?, Presentation::Resized);
        let q = s.query()?;
        assert_eq!((q.width, q.height), (w, w + 2));
        c.gl().bind_framebuffer(Binding::Both, None)?;
        c.gl().state.clear_color = [1., 0., 1., 1.];
        c.gl().clear(Clear::ALL)?;
        c.wait_client()?;
        assert!(c.completion_fence().signaled());
        c.swap_buffers()?;
        let mut pixels = vec![0; (w * (w + 2)) as usize];
        output.snapshot().copy_argb(&mut pixels)?;
        assert!(pixels.iter().all(|&p| p == 0xffff00ff));
    }
    drop(c);
    d.terminate()?;
    assert_eq!(s.query(), Err(Error::NotInitialized));
    d.initialize()?;
    assert_eq!(s.query(), Err(Error::BadSurface));
    let replacement = d.create_pbuffer(1, 1)?;
    assert!(matches!(
        ctx.make_current(&replacement, &replacement),
        Err(Error::BadContext)
    ));
    Ok(())
}

#[test]
fn framebuffer_routing_flip_pack_alignment_and_clipped_clear() -> Result<()> {
    let d = Display::software();
    d.initialize()?;
    let ctx = d.create_context(Client::Es3)?;
    let window = NativeWindow::new(3, 2)?;
    let s = d.create_window_surface(&window)?;
    let mut c = ctx.make_current(&s, &s)?;
    let gl = c.gl();
    gl.state.clear_color = [0.2, 0.4, 0.6, 1.];
    gl.clear(Clear::ALL)?;
    gl.state.scissor = Some(Region::new(-1, 0, 9, 1));
    gl.state.clear_color = [1., 1., 1., 0.];
    gl.state.color_mask = [true, false, false, false];
    gl.clear(Clear::COLOR)?;
    gl.state.scissor = None;
    gl.state.color_mask = [true; 4];
    gl.state.pack_alignment = 8;
    let mut dest = [0xab; 28];
    assert!(
        gl.read_pixels(Region::new(0, 0, 3, 2), &mut dest[..27])
            .is_err()
    );
    gl.read_pixels(Region::new(0, 0, 3, 2), &mut dest)?;
    assert_eq!(&dest[0..4], [255, 102, 153, 255]);
    assert_eq!(&dest[12..16], [0xab; 4]);
    assert_eq!(&dest[16..20], [51, 102, 153, 255]);
    let fb = Framebuffer::default();
    gl.bind_framebuffer(Binding::Draw, Some(&fb))?;
    assert!(!gl.framebuffer_complete(Binding::Both));
    assert!(gl.clear(Clear::COLOR).is_err());
    let color = Renderbuffer::new(2, 2)?;
    fb.attach(Some(&color));
    assert!(gl.framebuffer_complete(Binding::Both));
    gl.state.clear_color = [0., 0., 1., 1.];
    gl.clear(Clear::COLOR)?;
    assert_eq!(&color.color().read(None)?[..4], [0, 0, 255, 255]);
    gl.read_pixels(Region::new(0, 0, 1, 1), &mut dest)?;
    assert_eq!(&dest[..4], [255, 102, 153, 255]);
    c.swap_buffers()?;
    let posted = window.snapshot();
    assert_eq!(&posted.rgba()[..4], [51, 102, 153, 255]);
    assert_eq!(&posted.rgba()[12..16], [255, 102, 153, 255]);
    Ok(())
}

#[test]
fn displays_thread_ownership_and_failed_binding_rollback() -> Result<()> {
    let a = Display::software();
    let b = Display::software();
    a.initialize()?;
    b.initialize()?;
    let ctx = a.create_context(Client::Es1)?;
    let alternate = a.create_context(Client::Es3)?;
    let p = a.create_pbuffer(1, 1)?;
    let free = a.create_pbuffer(1, 1)?;
    let win = a.create_window_surface(&NativeWindow::new(1, 1)?)?;
    let foreign = b.create_pbuffer(1, 1)?;
    assert!(matches!(ctx.make_current(&win, &p), Err(Error::BadMatch)));
    assert!(matches!(
        ctx.make_current(&foreign, &foreign),
        Err(Error::BadMatch)
    ));
    assert_eq!(take_error(), Some(Error::BadMatch));
    let mut lease = ctx.make_current(&p, &p)?;
    lease.gl().state.clear_color = [0., 1., 0., 1.];
    std::thread::scope(|s| {
        s.spawn(|| {
            assert!(Context::current().is_none());
            assert_eq!(take_error(), None);
            assert!(matches!(
                ctx.make_current(&free, &free),
                Err(Error::BadAccess)
            ));
            assert!(matches!(
                alternate.make_current(&free, &p),
                Err(Error::BadAccess)
            ));
            assert_eq!(take_error(), Some(Error::BadAccess));
            // Failure to bind the read surface releases the attempted draw lease.
            alternate.make_current(&free, &free).unwrap();
        })
        .join()
        .unwrap()
    });
    assert_eq!(take_error(), None);
    drop(lease);
    std::thread::scope(|s| {
        s.spawn(|| {
            let mut next = ctx.make_current(&p, &p).unwrap();
            assert_eq!(next.gl().state.clear_color, [0., 1., 0., 1.]);
            assert_eq!(
                next.gl().bind_framebuffer(Binding::Draw, None),
                Err(shiraz_window::Error::Unsupported)
            );
        })
        .join()
        .unwrap()
    });
    a.terminate()?;
    assert!(b.configs().is_ok());
    Ok(())
}

#[test]
fn images_share_backing_storage_and_texture_leases_exclude_drawing() -> Result<()> {
    let d = Display::software();
    d.initialize()?;
    let invalid = HardwareBuffer::allocate(Descriptor::rgba(3, 2, 0x100))?;
    assert!(matches!(d.create_image(&invalid), Err(Error::BadMatch)));
    let buffer = HardwareBuffer::allocate(Descriptor::rgba(3, 2, 0x33))?;
    let dest = HardwareBuffer::allocate(buffer.describe())?;
    let img = d.create_image(&buffer)?;
    assert!(buffer.same_allocation(&img.client_buffer()));
    let pixmap = d.create_pixmap(&buffer)?;
    assert_eq!(pixmap.query()?.kind, SurfaceKind::Pixmap);
    assert!(matches!(pixmap.bind_tex_image(), Err(Error::BadMatch)));
    let p = d.pbuffer_from_client_buffer(&img.client_buffer())?;
    let read = d.create_pbuffer(1, 1)?;
    let ctx = d.create_context(Client::Es3)?;
    {
        let mut current = ctx.make_current(&p, &read)?;
        assert!(matches!(p.bind_tex_image(), Err(Error::BadAccess)));
        current.gl().state.clear_color = [0.5, 0.25, 1., 1.];
        current.gl().clear(Clear::COLOR)?;
        let mut pixel = [255; 4];
        current
            .gl()
            .read_pixels(Region::new(0, 0, 1, 1), &mut pixel)?;
        assert_eq!(pixel, [0; 4]);
        assert_eq!(read.copy_buffers(&buffer), Err(Error::BadMatch));
        p.copy_buffers(&buffer)?;
        p.copy_buffers(&dest)?;
    }
    let tex = p.bind_tex_image()?;
    assert!(matches!(ctx.make_current(&p, &p), Err(Error::BadAccess)));
    let texture = tex.image().client_buffer();
    assert_eq!(&texture.read(None)?[..4], [128, 64, 255, 255]);
    assert_eq!(&dest.read(None)?[..], &buffer.read(None)?[..]);
    drop(tex);
    ctx.make_current(&p, &p)?;
    Ok(())
}

#[test]
fn allocation_contention_and_disconnected_producer_errors_are_recoverable() -> Result<()> {
    use shiraz_window::reader::ImageReader;
    let d = Display::software();
    d.initialize()?;
    assert!(d.query(Query::Version)?.contains("CPU"));
    assert!(d.query(Query::ClientApis)?.contains("OpenGL_ES"));
    assert!(matches!(d.create_pbuffer(0, 1), Err(Error::BadParameter)));
    assert_eq!(take_error(), Some(Error::BadParameter));
    let reader = ImageReader::new(1, 1, 1)?;
    let w = reader.window();
    let s = d.create_window_surface(&w)?;
    let ctx = d.create_context(Client::Es3)?;
    let mut c = ctx.make_current(&s, &s)?;
    assert!(c.gl().version().contains("3."));
    let initial = w.revision();
    let lock = w.lock()?;
    assert_eq!(c.swap_buffers(), Err(Error::BadAccess));
    assert_eq!(take_error(), Some(Error::BadAccess));
    drop(lock);
    assert_eq!(c.swap_buffers()?, Presentation::Posted);
    assert_eq!(w.revision(), initial + 1);
    drop(reader);
    assert_eq!(c.swap_buffers(), Err(Error::BadSurface));
    assert_eq!(take_error(), Some(Error::BadSurface));
    assert_eq!(w.revision(), initial + 1);
    c.release();
    d.terminate()
}
