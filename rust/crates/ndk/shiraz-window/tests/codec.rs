// SPDX-License-Identifier: GPL-3.0-only
use shiraz_window::{bitmap::*, buffer::CPU_READ, decoder::*, *};
use std::io::Cursor;
fn encode(bitmap: &Bitmap, format: Compression) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    bitmap.compress(format, 95, &mut data)?;
    Ok(data)
}

#[test]
fn png_jpeg_webp_round_trips() -> Result<()> {
    let b = Bitmap::from_argb(8, 8, PixelFormat::Rgba8888, &[0xffc85028; 64])?;
    for (format, mime, lossless) in [
        (Compression::Png, "image/png", true),
        (Compression::Jpeg, "image/jpeg", false),
        (Compression::WebpLossy, "image/webp", false),
        (Compression::WebpLossless, "image/webp", true),
    ] {
        let bytes = encode(&b, format)?;
        if format == Compression::WebpLossy {
            assert!(bytes.windows(4).any(|s| s == b"VP8 "));
        }
        let mut d = Decoder::from_reader(Cursor::new(&bytes))?;
        assert_eq!(d.header().mime_type, mime);
        assert_eq!(d.sampled_size(2)?, (4, 4));
        assert_eq!(d.sampled_size(100)?, (1, 1));
        assert_eq!(d.sampled_size(0), Err(Error::Invalid));
        assert_eq!(d.frame_info().rect, Rect::full(8, 8));
        assert!(!d.is_animated());
        assert_eq!(d.advance_frame(), Err(Error::EndOfStream));
        let out = d.decode()?;
        if lossless {
            assert_eq!(out.pixels(), b.pixels());
        } else {
            for (v, w) in out.pixels().iter().zip(b.pixels()) {
                assert!(v.abs_diff(*w) < 15);
            }
        }
        if format == Compression::Jpeg {
            d.set_format(PixelFormat::Rgb565)?;
            assert_eq!(d.decode()?.pixels().len(), 128);
        }
    }
    assert!(b.compress(Compression::Png, 101, Vec::new()).is_err());
    assert!(b.compress(Compression::Png, 80, &mut [0u8; 4][..]).is_err());
    Ok(())
}

#[test]
fn alpha_stride_and_crop() -> Result<()> {
    let mut info = BitmapInfo::new(2, 2, PixelFormat::Rgba8888)?;
    info.stride = 10;
    let b = Bitmap::from_pixels(
        info,
        vec![
            100, 50, 25, 128, 0, 0, 0, 0, 99, 99, 2, 50, 0, 255, 1, 1, 1, 1, 99, 99,
        ],
    )?;
    assert_eq!(b.hardware_buffer(CPU_READ)?.read(None)?.len(), 16);
    let png = encode(&b, Compression::Png)?;
    let mut d = Decoder::from_buffer(&png)?;
    assert_eq!(d.set_format(PixelFormat::Rgb565), Err(Error::Unsupported));
    assert_eq!(&d.decode()?.pixels()[..4], &[100, 50, 25, 128]);
    d.set_unpremultiplied(true);
    assert_eq!(&d.decode()?.pixels()[..4], &[199, 100, 50, 128]);
    d.set_format(PixelFormat::Alpha8)?;
    assert_eq!(d.decode()?.pixels(), [128, 0, 255, 1]);
    d.set_target_size(4, 4)?;
    d.set_crop(Rect {
        left: 1,
        top: 1,
        right: 3,
        bottom: 3,
    })?;
    assert_eq!(d.minimum_stride(), 2);
    let mut guard = [44; 6];
    assert!(d.decode_into(&mut guard, usize::MAX).is_err());
    assert!(d.decode_into(&mut guard, 1).is_err());
    assert!(d.decode_into(&mut guard, 4).is_err());
    assert_eq!(guard, [44; 6]);
    d.decode_into(&mut guard, 3)?;
    assert_eq!(guard, [128, 0, 44, 255, 1, 44]);
    assert!(d.set_target_size(16385, 1).is_err());
    assert_eq!(d.output_size(), (2, 2));
    d.set_target_size(16384, 1)?;
    assert!(d.set_crop(Rect::full(16385, 1)).is_err());
    assert!(
        d.set_crop(Rect {
            left: -1,
            ..Rect::full(1, 1)
        })
        .is_err()
    );
    d.set_crop(Rect::default())?;
    assert_eq!(d.minimum_stride(), 16384);
    assert!(Decoder::from_buffer(&[]).is_err());
    assert!(Decoder::from_buffer(&png[..12]).is_err());
    assert_eq!(result_to_string(-10), "ANDROID_IMAGE_DECODER_FINISHED");
    Ok(())
}

fn app1(payload: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0xff, 0xe1];
    bytes.extend(((payload.len() + 2) as u16).to_be_bytes());
    bytes.extend(payload);
    bytes
}
fn oriented(jpeg: &[u8], little: bool, orientation: u16) -> Vec<u8> {
    let word = |n: u16| {
        if little {
            n.to_le_bytes()
        } else {
            n.to_be_bytes()
        }
    };
    let long = |n: u32| {
        if little {
            n.to_le_bytes()
        } else {
            n.to_be_bytes()
        }
    };
    let mut exif = b"Exif\0\0".to_vec();
    exif.extend(if little { b"II" } else { b"MM" });
    exif.extend(word(42));
    exif.extend(long(8));
    exif.extend(word(1));
    exif.extend(word(0x112));
    exif.extend(word(3));
    exif.extend(long(1));
    exif.extend(word(orientation));
    exif.extend([0; 6]);
    [
        &jpeg[..2],
        &app1(b"http://ns.adobe.com/xap/1.0/\0<x/>"),
        &app1(&exif),
        &jpeg[2..],
    ]
    .concat()
}
#[test]
fn all_exif_orientations_with_xmp() -> Result<()> {
    let colors = [0xffff0000, 0xff00ff00, 0xff0000ff, 0xffffffff];
    let pixels = (0..32 * 16)
        .map(|i| colors[(i / 256) * 2 + (i % 32) / 16])
        .collect::<Vec<_>>();
    let jpeg = encode(
        &Bitmap::from_argb(32, 16, PixelFormat::Rgba8888, &pixels)?,
        Compression::Jpeg,
    )?;
    let expected = [
        [0, 1, 2, 3],
        [1, 0, 3, 2],
        [3, 2, 1, 0],
        [2, 3, 0, 1],
        [0, 2, 1, 3],
        [2, 0, 3, 1],
        [3, 1, 2, 0],
        [1, 3, 0, 2],
    ];
    for endian in [false, true] {
        for (i, corners) in expected.iter().enumerate() {
            let d = Decoder::from_buffer(&oriented(&jpeg, endian, i as u16 + 1))?;
            let (w, h) = d.output_size();
            assert_eq!((w, h), if i < 4 { (32, 16) } else { (16, 32) });
            let decoded = d.decode()?;
            for (p, &c) in [0, w - 1, (h - 1) * w, w * h - 1].into_iter().zip(corners) {
                let pixel = &decoded.pixels()[p as usize * 4..p as usize * 4 + 3];
                let rgb = colors[c].to_be_bytes();
                assert!(
                    pixel
                        .iter()
                        .zip(&rgb[1..])
                        .all(|(a, b)| a.abs_diff(*b) < 20),
                    "orientation {}",
                    i + 1
                );
            }
        }
    }
    Ok(())
}
#[test]
fn animated_webp_advances_and_rewinds() -> Result<()> {
    let mut encoder =
        webp_lossy::AnimationEncoder::new(8, 8, webp_lossy::Config::new(85.), Default::default())
            .unwrap();
    encoder.add_frame(&[255, 0, 0, 255].repeat(64), 0).unwrap();
    encoder.add_frame(&[0, 255, 0, 255].repeat(64), 40).unwrap();
    let animation = encoder.finish_at(100).unwrap();
    let mut d = Decoder::from_buffer(&animation)?;
    assert!(d.is_animated());
    assert_eq!(d.frame_info().duration_ns, 40_000_000);
    let first = d.decode()?;
    assert!(first.pixels()[0] > 230);
    d.advance_frame()?;
    assert!(d.decode()?.pixels()[1] > 230);
    assert_eq!(d.frame_info().duration_ns, 60_000_000);
    assert_eq!(d.advance_frame(), Err(Error::EndOfStream));
    d.rewind();
    assert_eq!(d.decode()?.pixels(), first.pixels());
    Ok(())
}

#[test]
fn apng_restores_previous_pixels_after_a_partial_frame() -> Result<()> {
    let mut encoded = vec![];
    {
        let mut encoder = png::Encoder::new(&mut encoded, 2, 1);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_animated(3, 5).unwrap();
        encoder.set_frame_delay(1, 25).unwrap();
        let mut w = encoder.write_header().unwrap();
        w.write_image_data(&[255, 0, 0, 255, 255, 0, 0, 255])
            .unwrap();
        w.set_frame_dimension(1, 1).unwrap();
        w.set_dispose_op(png::DisposeOp::Previous).unwrap();
        w.write_image_data(&[0, 255, 0, 255]).unwrap();
        w.set_dispose_op(png::DisposeOp::None).unwrap();
        w.set_frame_position(1, 0).unwrap();
        w.write_image_data(&[0, 0, 255, 255]).unwrap();
        w.finish().unwrap();
    }
    let mut d = Decoder::from_reader(Cursor::new(&encoded))?;
    assert_eq!(d.repeat_count(), 4);
    assert!(d.is_animated());
    assert_eq!(d.frame_info().duration_ns, 40_000_000);
    d.set_data_space(123);
    d.set_internally_handle_dispose_previous(true)?;
    let first = d.decode()?;
    assert_eq!(first.info().data_space, 123);
    assert_eq!(first.pixels(), [255, 0, 0, 255, 255, 0, 0, 255]);
    d.advance_frame()?;
    assert_eq!(d.decode()?.pixels(), [0, 255, 0, 255, 255, 0, 0, 255]);
    d.advance_frame()?;
    assert_eq!(d.decode()?.pixels(), [255, 0, 0, 255, 0, 0, 255, 255]);
    assert_eq!(d.advance_frame(), Err(Error::EndOfStream));
    d.rewind();
    assert_eq!(d.decode()?.pixels(), first.pixels());
    Ok(())
}

#[test]
fn bitmap_channel_conversions_and_stride_validation() -> Result<()> {
    let colors = [0xffff0000, 0xff00ff00, 0xff0000ff, 0xffffffff];
    let packed = Bitmap::from_argb(2, 2, PixelFormat::Rgb565, &colors)?;
    assert_eq!(packed.info().stride, 4);
    let rgba = Bitmap::from_argb(2, 2, PixelFormat::Rgba8888, &colors)?;
    assert_eq!(packed.to_rgba()?, rgba.pixels());
    let hardware = packed.hardware_buffer(CPU_READ)?;
    assert_eq!(hardware.describe().format, buffer::Format::Rgb565);
    assert_eq!(&*hardware.read(None)?, packed.pixels());
    let alpha = Bitmap::from_argb(2, 1, PixelFormat::Alpha8, &[0x01ff0000, 0x8800ffff])?;
    assert_eq!(alpha.to_rgba()?, [0, 0, 0, 1, 0, 0, 0, 0x88]);
    assert_eq!(
        alpha.hardware_buffer(CPU_READ).err(),
        Some(Error::Unsupported)
    );
    let mut invalid = rgba.info();
    invalid.stride = 7;
    assert_eq!(Bitmap::new(invalid).unwrap_err(), Error::Invalid);
    invalid.stride = usize::MAX;
    assert_eq!(Bitmap::new(invalid).unwrap_err(), Error::Invalid);
    assert_eq!(
        Bitmap::from_pixels(rgba.info(), vec![0; 7]).unwrap_err(),
        Error::Invalid
    );
    assert_eq!(
        Bitmap::from_argb(2, 1, PixelFormat::Rgb565, &colors).unwrap_err(),
        Error::Invalid
    );
    Ok(())
}

#[test]
fn decoder_diagnostics_and_short_inputs() {
    for (i, suffix) in [
        "SUCCESS",
        "INCOMPLETE",
        "ERROR",
        "INVALID_CONVERSION",
        "INVALID_SCALE",
        "BAD_PARAMETER",
        "INVALID_INPUT",
        "SEEK_ERROR",
        "INTERNAL_ERROR",
        "UNSUPPORTED_FORMAT",
        "FINISHED",
        "INVALID_STATE",
        "UNKNOWN",
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(
            result_to_string(-(i as i32)),
            format!("ANDROID_IMAGE_DECODER_{suffix}")
        );
    }
    let gif = b"GIF89a\x01\0\x01\0";
    assert!(matches!(Decoder::from_buffer(gif), Err(Error::Unsupported)));
    for b in [
        &b"\x89PNG\r\n\x1a\n"[..],
        b"RIFF\x05\0\0\0WEBP",
        b"\xff\xd8\xff\xe1",
    ] {
        assert!(Decoder::from_buffer(b).is_err());
    }
}
