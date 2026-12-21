// SPDX-License-Identifier: GPL-3.0-only
use shiraz_window::{
    Error, NativeWindow, Rect, Result,
    buffer::{CPU_READ, CPU_WRITE, Descriptor, HardwareBuffer},
    compositor::{Layer, Viewport, compose, over},
};

#[test]
fn letterbox_coordinates_and_half_open_edges() -> Result<()> {
    let v = Viewport::fit((360, 640), (1280, 720))?;
    assert_eq!((v.width, v.height), (405., 720.));
    assert_eq!(v.map_pointer([640., 360.], (360, 640)), Some([180., 320.]));
    for p in [[0., 0.], [v.x + v.width, 0.], [640., 720.], [f64::NAN, 0.]] {
        assert_eq!(v.map_pointer(p, (360, 640)), None);
    }
    assert_eq!(Viewport::fit((0, 100), (500, 300)), Err(Error::Invalid));
    Ok(())
}

#[test]
fn straight_alpha_matches_all_opacity_pairs() {
    // Same sequence of source and destination colors as tests/compositor.cpp.
    let mut random = 1234567u32;
    let mut next = || {
        random = random.wrapping_mul(1664525).wrapping_add(1013904223);
        random
    };
    for alpha in 0..256 {
        for opacity in 0..=u8::MAX {
            for kind in 0..4 {
                let src = alpha << 24 | (next() & 0x00ff_ffff);
                let mut dst = next();
                match kind {
                    0 => dst |= 0xff00_0000,
                    1 => dst &= 0x00ff_ffff,
                    2 => dst = 0,
                    _ => {}
                }
                let sa = (alpha * u32::from(opacity) + 127) / 255;
                let da = ((dst >> 24) * (255 - sa) + 127) / 255;
                let mut want = (sa + da) << 24;
                for shift in [0, 8, 16] {
                    let s = src >> shift & 255;
                    let d = dst >> shift & 255;
                    want |= (s * sa + d * da + (sa + da) / 2)
                        .checked_div(sa + da)
                        .unwrap_or(0)
                        << shift;
                }
                assert_eq!(over(src, dst, opacity), want);
            }
        }
    }
}

#[test]
fn stable_order_clipping_hidden_and_translucent_layers() -> Result<()> {
    let window = NativeWindow::new(2, 2)?;
    let mut red = Layer::solid(0xffff0000, 2, 2)?;
    red.position = [-1, -1];
    let mut blue = Layer::solid(0xff0000ff, 1, 1)?;
    blue.z = 1;
    let mut far = red.clone();
    far.position = [i32::MAX, i32::MIN];
    compose(&window, vec![blue.clone(), red.clone(), far], 0xff000000)?;
    let mut colors = [0; 4];
    window.snapshot().copy_argb(&mut colors)?;
    assert_eq!(colors, [0xff0000ff, 0xff000000, 0xff000000, 0xff000000]);
    blue.z = 0;
    red.opacity = 128;
    compose(&window, vec![blue.clone(), red.clone()], 0)?;
    window.snapshot().copy_argb(&mut colors)?;
    assert_eq!(colors, [0xff80007f, 0, 0, 0]);
    red.visible = false;
    blue.opacity = 0;
    compose(&window, vec![red, blue], 0xff123456)?;
    window.snapshot().copy_argb(&mut colors)?;
    assert_eq!(colors, [0xff123456; 4]);
    Ok(())
}

#[test]
fn crop_rotate_flip_and_scale_and_rollback_on_locked_pixels() -> Result<()> {
    let window = NativeWindow::new(2, 2)?;
    let src = NativeWindow::new(3, 2)?;
    let (a, b, c, d) = (0xff010101, 0xff020202, 0xff030303, 0xff040404);
    src.post_argb(3, 2, &[0, a, b, 0, c, d])?;
    let mut layer = Layer::frame(src.snapshot());
    layer.crop = Rect {
        left: 1,
        top: 0,
        right: 3,
        bottom: 2,
    };
    layer.size = [2, 2];
    let mut colors = [0; 4];
    for (transform, want) in [
        (0, [a, b, c, d]),
        (1, [b, a, d, c]),
        (2, [c, d, a, b]),
        (3, [d, c, b, a]),
        (4, [c, a, d, b]),
        (5, [d, b, c, a]),
        (6, [a, c, b, d]),
        (7, [b, d, a, c]),
    ] {
        layer.transform = transform;
        compose(&window, vec![layer.clone()], 0)?;
        window.snapshot().copy_argb(&mut colors)?;
        assert_eq!(colors, want);
    }
    layer.transform = 0;
    layer.size = [4, 4];
    compose(&window, vec![layer.clone()], 0)?;
    window.snapshot().copy_argb(&mut colors)?;
    assert_eq!(colors, [a; 4]);
    let old = window.snapshot();
    let buffer = HardwareBuffer::allocate(Descriptor::rgba(2, 2, CPU_READ | CPU_WRITE))?;
    let mut lock = buffer.write(None)?;
    lock[0] = 23;
    assert_eq!(lock[0], 23);
    assert_eq!(
        compose(&window, vec![Layer::buffer(buffer.clone())], 0),
        Err(Error::Busy)
    );
    layer.crop.right = 4;
    assert_eq!(compose(&window, vec![layer], 0), Err(Error::Invalid));
    assert_eq!(window.revision(), old.revision());
    assert_eq!(window.snapshot().rgba(), old.rgba());
    drop(lock);
    Ok(())
}
