// SPDX-License-Identifier: GPL-3.0-only
//! A Rust host supplies camera pixels. Every intermediate remains a Rust value.
use shiraz_ndk::{
    media::{
        camera::{CaptureFrame, Manager, Metadata},
        codec::{Codec, Release},
        format::MediaFormat,
    },
    nnapi::{Compilation, Kind, Memory, Model, Op},
    window::{
        NativeWindow, Rect,
        compositor::{Layer, compose},
        reader::ImageReader,
        surface::{SurfaceControl, SurfaceTexture, Transaction},
    },
};
use std::sync::Arc;

#[test]
fn camera_to_tensor_layers_png_and_display() {
    // Primary colors make pixel order and channel swaps unambiguous.
    let mut cameras = Manager::default();
    cameras
        .connect(
            "source",
            Metadata::default(),
            Arc::new(|_| {
                Ok(CaptureFrame {
                    width: 2,
                    height: 1,
                    rgba: vec![255, 0, 0, 255, 0, 0, 255, 255],
                })
            }),
        )
        .unwrap();
    let camera = cameras.open("source").unwrap();
    let reader = ImageReader::new(2, 1, 2).unwrap();
    let mut request = camera.request(1).unwrap();
    request.targets.add(&reader.window());
    let mut session = camera.session(request.targets.clone(), None).unwrap();
    let display = NativeWindow::new(4, 2).unwrap();
    let encoder_window = Codec::persistent_input_surface(4, 2).unwrap();
    let preview = SurfaceControl::from_window(&encoder_window, "preview");
    let overlay = SurfaceControl::from_window(&encoder_window, "overlay");
    session.capture(&[request]).unwrap();
    let (frame, ready) = reader.acquire_async(false).unwrap();
    let pixels = frame.hardware_buffer();
    let raw = Memory::from_hardware_buffer(&pixels).unwrap();
    let mut graph = Model::default();
    let packed = graph.add_operand(Kind::Quant8, &[2, 4]).unwrap();
    let planar = graph.add_operand(Kind::Quant8, &[4, 2]).unwrap();
    graph
        .add_operation(Op::Transpose, &[packed], planar)
        .unwrap();
    graph
        .identify_inputs_and_outputs(&[packed], &[planar])
        .unwrap();
    let program = Compilation::new(graph.finish().unwrap()).finish().unwrap();
    let mut exec = program.execution();
    exec.set_input_bytes(0, raw.bytes()).unwrap();
    exec.compute().unwrap();
    assert_eq!(
        exec.output(0).unwrap().bytes(),
        [255, 0, 0, 0, 0, 255, 255, 255]
    );

    let mut tx = Transaction::default();
    tx.edit(&preview).set_buffer(Some(pixels), ready);
    tx.edit(&preview).scale = Some([2., 2.]);
    let u = tx.edit(&overlay);
    u.color = Some([0., 1., 0., 1.]);
    u.position = Some([1, 0]);
    u.geometry = Some((Rect::full(2, 1), Rect::full(2, 1)));
    u.z_order = Some(1);
    u.alpha = Some(0.5);
    let stats = tx.apply().unwrap();
    assert!(stats.previous_release_fence(&preview).unwrap().signaled());
    drop(frame);
    drop(session);
    camera.close();
    let layers = SurfaceControl::snapshot(&[overlay, preview])
        .iter()
        .map(|s| Layer::from_state(s, encoder_window.dimensions()).unwrap())
        .collect();
    compose(&encoder_window, layers, 0xff000000).unwrap();
    let mut format = MediaFormat::new("image/png");
    format.set_i32("width", 4);
    format.set_i32("height", 2);
    let mut encoder = Codec::encoder("image/png").unwrap();
    encoder.configure(&format).unwrap();
    encoder.set_input_surface(encoder_window).unwrap();
    encoder.start().unwrap();
    encoder.queue_surface(8900).unwrap();
    let info = encoder.dequeue_output().unwrap();
    let mut decoder = Codec::decoder("image/png").unwrap();
    decoder.configure(&format).unwrap();
    decoder.set_output_surface(display.clone()).unwrap();
    decoder.start().unwrap();
    decoder.dequeue_input().unwrap()[..info.size].copy_from_slice(encoder.output_buffer().unwrap());
    decoder.queue_input(info).unwrap();
    encoder.release_output(Release::Discard).unwrap();
    assert_eq!(decoder.dequeue_output().unwrap().time_us, 8900);
    decoder
        .release_output(Release::RenderAt(8_900_000))
        .unwrap();
    let mut texture = SurfaceTexture::new(display);
    texture.attach(1).unwrap();
    let mut actual = [0; 8];
    texture
        .update_tex_image()
        .unwrap()
        .copy_argb(&mut actual)
        .unwrap();
    assert_eq!(
        actual,
        [
            0xffff0000, 0xff7f8000, 0xff00807f, 0xff0000ff, 0xffff0000, 0xffff0000, 0xff0000ff,
            0xff0000ff
        ]
    );
    assert_eq!(texture.timestamp(), 8_900_000);
}

#[test]
fn input_to_frame_callback_with_shader_assets_and_texture_readback() {
    use shiraz_ndk::{
        assets::AssetManager,
        input::{InputEvent, InputQueue, KeyEvent},
        looper::{Choreographer, INPUT, Looper, Poll},
        window::{
            bitmap::{Bitmap, Compression, PixelFormat},
            decoder::Decoder,
            egl::{Client, Display, Presentation},
            gles::{Buffer, Layout, Primitive, Program, Shader, Stage},
        },
    };
    use std::{io::read_to_string, time::Duration};

    let assets = AssetManager::from_entries([
        (
            "shaders/preview.vert",
            b"attribute vec2 pos; varying vec2 uv;
            void main(){ uv=vec2(0.5)+pos*vec2(0.5,-0.5); gl_Position=vec4(pos,0.,1.); }"
                .to_vec(),
        ),
        (
            "shaders/preview.frag",
            b"precision mediump float; varying vec2 uv;
            uniform sampler2D camera; void main(){gl_FragColor=texture2D(camera,uv).bgra;}"
                .to_vec(),
        ),
    ])
    .unwrap();
    let source = NativeWindow::new(1, 2).unwrap();
    source
        .post_rgba(1, 2, &[255, 0, 0, 255, 0, 0, 255, 255])
        .unwrap();
    let mut surface_texture = SurfaceTexture::new(source);
    surface_texture.attach(42).unwrap();

    let l = Looper::prepare();
    let frames = Choreographer::for_thread().unwrap();
    let input = Arc::new(InputQueue::default());
    input.attach(&l, 13, None).unwrap();
    let sender = input.clone();
    std::thread::spawn(move || {
        sender
            .push(InputEvent::Key(KeyEvent {
                key_code: 66,
                ..Default::default()
            }))
            .unwrap();
    })
    .join()
    .unwrap();
    assert_eq!(
        l.poll_once(Some(Duration::from_secs(2))),
        Poll::Ready {
            ident: 13,
            events: INPUT
        }
    );
    let event = input.get_event().unwrap();
    assert!(matches!(
        event,
        InputEvent::Key(KeyEvent { key_code: 66, .. })
    ));
    let reader = ImageReader::new(1, 2, 1).unwrap();
    let output = reader.window();
    frames
        .post_frame(Duration::ZERO, move |_| {
            let load = |stage, path: &str| {
                let code = read_to_string(assets.open(path).unwrap()).unwrap();
                Shader::compile(stage, &code).unwrap()
            };
            let vs = load(Stage::Vertex, "shaders/preview.vert");
            let fs = load(Stage::Fragment, "shaders/preview.frag");
            let program = Program::link(&vs, &fs, &[("pos", 0)]).unwrap();
            let display = Display::software();
            display.initialize().unwrap();
            let context = display.create_context(Client::Es2).unwrap();
            let surface = display.create_window_surface(&output).unwrap();
            let mut current = context.make_current(&surface, &surface).unwrap();
            let gl = current.gl();
            gl.use_program(Some(program)).unwrap();
            gl.bind_surface_texture(0, &mut surface_texture).unwrap();
            let vertices = Buffer::from_floats(&[-1., -1., 1., -1., -1., 1., 1., 1.]).unwrap();
            gl.vertices
                .set_attribute(0, &vertices, Layout::floats(2))
                .unwrap();
            gl.vertices.enable(0, true).unwrap();
            gl.draw_arrays(Primitive::TriangleStrip, 0, 4).unwrap();
            assert_eq!(current.swap_buffers().unwrap(), Presentation::Posted);
            current.release();
            display.terminate().unwrap();
        })
        .unwrap();
    input.finish(event, true);
    assert_eq!(l.poll_once(Some(Duration::from_secs(2))), Poll::Callback);
    let frame = reader.acquire_next().unwrap();
    let plane = frame.plane(0).unwrap();
    assert_eq!(&*plane.data, [0, 0, 255, 255, 255, 0, 0, 255]);
    let mut pixels = [0; 2];
    reader.window().snapshot().copy_argb(&mut pixels).unwrap();
    let mut png = Vec::new();
    Bitmap::from_argb(1, 2, PixelFormat::Rgba8888, &pixels)
        .unwrap()
        .compress(Compression::Png, 100, &mut png)
        .unwrap();
    let decoded = Decoder::from_buffer(&png).unwrap().decode().unwrap();
    assert_eq!(decoded.pixels(), &*plane.data);
}
