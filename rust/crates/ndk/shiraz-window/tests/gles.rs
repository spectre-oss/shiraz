// SPDX-License-Identifier: GPL-3.0-only
use shiraz_window::{
    Error, Result,
    egl::{Client, Display},
    gles::*,
};
fn with_gl(client: Client, render: impl FnOnce(&mut Gl) -> Result<()>) {
    let d = Display::software();
    d.initialize().unwrap();
    let ctx = d.create_context(client).unwrap();
    let surface = d.create_pbuffer(8, 8).unwrap();
    let mut current = ctx.make_current(&surface, &surface).unwrap();
    render(current.gl()).unwrap();
}

fn pixel(gl: &Gl, x: i32, y: i32) -> [u8; 4] {
    let mut dest = [0; 4];
    gl.read_pixels(Region::new(x, y, 1, 1), &mut dest).unwrap();
    dest
}
fn attrib(gl: &Gl, index: usize, width: usize, data: &[f32]) -> Result<()> {
    gl.vertices
        .set_attribute(index, &Buffer::from_floats(data)?, Layout::floats(width))?;
    gl.vertices.enable(index, true)
}

#[test]
fn gl10_textured_quad_and_replacement() {
    with_gl(Client::Es1, |gl| {
        assert_eq!(gl.client(), Client::Es1);
        assert!(gl.version().contains("OpenGL ES"));
        gl.state.clear_color = [1., 0., 0., 1.];
        gl.clear(Clear::COLOR)?;
        let mut bytes = [0; 8];
        gl.read_pixels(Region::new(0, 0, 1, 1), &mut bytes[4..])?;
        assert_eq!(bytes, [0, 0, 0, 0, 255, 0, 0, 255]);
        assert_eq!(
            gl.read_pixels(Region::new(0, 0, 2, 1), &mut bytes[4..]),
            Err(Error::Invalid)
        );
        let texture = Texture::rgba(2, 2, &[0, 255, 0, 255].repeat(4), 4)?;
        gl.bind_texture(0, Some(&texture))?;
        gl.fixed.textured = true;
        gl.fixed.projection = Matrix::ortho(-1., 1., -1., 1., -1., 1.)?;
        gl.fixed.model_view = Matrix::IDENTITY;
        attrib(gl, 0, 2, &[-1., -1., 1., -1., 1., 1., -1., 1.])?;
        attrib(gl, 1, 2, &[0., 0., 1., 0., 1., 1., 0., 1.])?;
        let indices = [0u8, 1, 2, 0, 2, 3];
        gl.draw_elements(Primitive::Triangles, &indices)?;
        for y in 0..8 {
            for x in 0..8 {
                assert_eq!(pixel(gl, x, y), [0, 255, 0, 255]);
            }
        }
        gl.texture_mut(0)?
            .sub_image(Region::new(0, 0, 2, 2), &[0, 0, 255, 255].repeat(4), 4)?;
        gl.draw_elements(Primitive::Triangles, &indices)?;
        assert_eq!(pixel(gl, 4, 4), [0, 0, 255, 255]);
        gl.finish()
    });
}

#[test]
fn mipmaps_wrap_linear_sampling_and_shared_texture_target() -> Result<()> {
    let mut t = Texture::rgba(
        2,
        2,
        &[
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ],
        4,
    )?;
    assert_eq!(t.sample([0.25, 0.25], 0)?, [1., 0., 0., 1.]);
    assert_eq!(t.sample([-0.25, 0.25], 0)?, [0., 1., 0., 1.]);
    t.wrap = [Wrap::Mirror, Wrap::Clamp];
    assert_eq!(t.sample([-0.25, 1.25], 0)?, [0., 0., 1., 1.]);
    t.filter = Filter::Linear;
    assert_eq!(t.sample([0.5, 0.5], 0)?, [0.5, 0.5, 0.5, 1.]);
    t.generate_mipmap()?;
    assert_eq!(
        &t.level(1).unwrap().color().read(None)?[..],
        [128, 128, 128, 255]
    );
    assert!(t.level(2).is_none());
    assert_eq!(
        t.sub_image(Region::new(2, 1, 1, 1), &[0; 4], 4),
        Err(Error::Invalid)
    );
    assert_eq!(
        t.sub_image(Region::new(0, 0, 1, 1), &[0; 4], 3),
        Err(Error::Invalid)
    );
    let color = t.level(0).unwrap().color();
    let shared = Texture::from_buffer(&color)?;
    t.sub_image(Region::new(0, 0, 1, 1), &[51, 51, 51, 255], 1)?;
    assert!(t.level(1).is_none());
    assert_eq!(shared.sample([0.1, 0.1], 0)?, [0.2, 0.2, 0.2, 1.]);
    Ok(())
}

#[test]
fn clipped_faces_depth_stencil_and_blending_only_cover_shared_edges_once() {
    with_gl(Client::Es3, |gl| {
        let fullscreen = [-2., -2., 0., 2., -2., 0., 2., 2., 0., -2., 2., 0.];
        attrib(gl, 0, 3, &fullscreen)?;
        gl.clear(Clear::ALL)?;
        gl.state.stencil = Some(Stencil {
            pass: StencilOp::Increment,
            ..Stencil::default()
        });
        let blend = Blend {
            source: Factor::SourceAlpha,
            destination: Factor::OneMinusSourceAlpha,
            ..Blend::default()
        };
        gl.state.blend = Some([blend, Blend::default()]);
        gl.fixed.color = [1., 0., 0., 0.5];
        gl.draw_arrays(Primitive::TriangleFan, 0, 4)?;
        for y in 0..8 {
            for x in 0..8 {
                assert_eq!(pixel(gl, x, y), [128, 0, 0, 128]);
            }
        }
        gl.state.blend = None;
        gl.state.stencil = Some(Stencil {
            function: Compare::Equal,
            reference: 1,
            ..Stencil::default()
        });
        gl.state.depth_test = Some(Compare::Less);
        gl.fixed.color = [0., 1., 0., 1.];
        gl.draw_arrays(Primitive::TriangleFan, 0, 4)?;
        gl.fixed.color = [1., 0., 0., 1.];
        gl.draw_arrays(Primitive::TriangleFan, 0, 4)?;
        for y in 0..8 {
            for x in 0..8 {
                assert_eq!(pixel(gl, x, y), [0, 255, 0, 255]);
            }
        }
        gl.state.depth_test = Some(Compare::LessEqual);
        gl.state.cull = Some(Face::Front);
        gl.draw_arrays(Primitive::TriangleFan, 0, 4)?;
        assert_eq!(pixel(gl, 3, 3), [0, 255, 0, 255]);
        gl.state.front_face = Winding::Clockwise;
        gl.draw_arrays(Primitive::TriangleFan, 0, 4)?;
        assert_eq!(pixel(gl, 3, 3), [255, 0, 0, 255]);
        Ok(())
    });
}

fn simple_program() -> Program {
    // Same inputs as tests/java/GLES20Smoke.java and GLES30Smoke.java.
    let vs = Shader::compile(
        Stage::Vertex,
        "attribute vec2 position;void main(){gl_Position=vec4(position,0.0,1.0);}",
    )
    .unwrap();
    let fs = Shader::compile(
        Stage::Fragment,
        "precision mediump float;uniform vec4 color;void main(){gl_FragColor=color;}",
    )
    .unwrap();
    assert_eq!(vs.stage(), Stage::Vertex);
    Program::link(&vs, &fs, &[("position", 0)]).unwrap()
}

#[test]
fn gles20_and_30_vertex_buffers_shader_triangle_and_array_state() {
    for client in [Client::Es2, Client::Es3] {
        with_gl(client, |gl| {
            let p = simple_program();
            assert_eq!(p.attribute_location("position"), Some(0));
            assert_eq!(p.attributes()[0].kind, Type::Vec2);
            assert_eq!(
                p.uniforms()[0],
                Active {
                    name: "color".into(),
                    size: 1,
                    kind: Type::Vec4,
                    location: 0
                }
            );
            let location = p.uniform_location("color").unwrap();
            gl.use_program(Some(p))?;
            let first = VertexArray::default();
            let second = VertexArray::default();
            let data = [99., 99., -1., -1., 1., -1., 0., 1.];
            let buffer = Buffer::from_floats(&data[2..])?;
            assert_eq!(buffer.size(), 24);
            first.set_attribute(0, &buffer, Layout::floats(2))?;
            first.enable(0, true)?;
            gl.vertices = second.clone();
            gl.vertices.enable(0, false)?;
            assert!(!second.same_array(&first));
            gl.vertices = first.clone();
            assert!(gl.vertices.same_array(&first) && gl.vertices.enabled(0));
            gl.program_mut()
                .unwrap()
                .set_floats(location, &[0., 0., 1., 1.])?;
            gl.state.viewport = Region::new(0, 0, 8, 8);
            gl.state.clear_color = [1., 0., 0., 1.];
            gl.clear(Clear::COLOR)?;
            assert_eq!(
                gl.draw_arrays(Primitive::Triangles, 1, 3),
                Err(Error::Invalid)
            );
            assert_eq!(
                gl.draw_arrays(Primitive::Triangles, usize::MAX, 3),
                Err(Error::Invalid)
            );
            assert_eq!(buffer.update(20, &[0; 5]), Err(Error::Invalid));
            assert_eq!(buffer.update(usize::MAX, &[1; 3]), Err(Error::Invalid));
            gl.draw_arrays(Primitive::Triangles, 0, 3)?;
            assert_eq!(gl.state.clear_color, [1., 0., 0., 1.]);
            assert_eq!(pixel(gl, 4, 3), [0, 0, 255, 255]);
            assert_eq!(pixel(gl, 0, 7), [255, 0, 0, 255]);
            buffer.update(20, &(-1f32).to_ne_bytes())?;
            gl.clear(Clear::COLOR)?;
            gl.draw_arrays(Primitive::Triangles, 0, 3)?;
            assert_eq!(pixel(gl, 4, 3), [255, 0, 0, 255]);
            gl.use_program(None)
        });
    }
}
#[test]
fn es3_matrix_sampler_interpolated_varyings_and_uniform_arrays() {
    with_gl(Client::Es3, |gl| {
        let vs = Shader::compile(
            Stage::Vertex,
            r#"#version 300 es
            layout(location=3) in vec2 pos;
            in vec2 uv;
            uniform mat4 projection;
            out vec2 tex;
            void main() {
                tex = uv;
                gl_Position = projection * vec4(pos, 0., 1.);
            }"#,
        )
        .unwrap();
        let fs = Shader::compile(
            Stage::Fragment,
            r#"#version 300 es
            precision mediump float;
            in vec2 tex;
            uniform sampler2D source;
            uniform vec4 shades[2];
            out vec4 result;
            void main() {
                vec4 pixel = texture(source,tex);
                result = mix(pixel.bgra, shades[1], 0.25);
            }"#,
        )
        .unwrap();
        let mut p = Program::link(&vs, &fs, &[]).unwrap();
        assert_eq!(p.attribute_location("pos"), Some(3));
        assert_eq!(p.attribute_location("uv"), Some(0));
        assert_eq!(p.uniform_location("shades[2]"), None);
        let shade = p.uniform_location("shades[1]").unwrap();
        assert_eq!(p.set_integers(shade, &[0; 4]), Err(Error::Invalid));
        assert_eq!(p.set_floats(shade, &[0.; 8]), Err(Error::Invalid));
        p.set_floats(shade, &[0., 1., 0., 1.])?;
        p.set_floats(
            p.uniform_location("projection").unwrap(),
            &Matrix::IDENTITY.0,
        )?;
        let unit = p.uniform_location("source").unwrap();
        assert_eq!(p.set_integers(unit, &[8]), Err(Error::Invalid));
        p.set_integers(unit, &[2])?;
        gl.use_program(Some(p))?;
        let t = Texture::rgba(2, 1, &[255, 0, 0, 255, 0, 0, 255, 255], 4)?;
        gl.bind_texture(2, Some(&t))?;
        attrib(gl, 3, 2, &[-1., -1., 1., -1., -1., 1., 1., 1.])?;
        attrib(gl, 0, 2, &[0., 0., 1., 0., 0., 1., 1., 1.])?;
        gl.draw_arrays(Primitive::TriangleStrip, 0, 4)?;
        assert_eq!(pixel(gl, 1, 6), [0, 64, 191, 255]);
        assert_eq!(pixel(gl, 6, 6), [191, 64, 0, 255]);
        Ok(())
    });
}

#[test]
fn unsupported_shaders_link_failures_and_expression_limits_are_diagnostics() {
    let compile = |source: &str| Shader::compile(Stage::Fragment, source);
    for invalid in [
        "",
        "/*",
        "void main(){}",
        "void main(){gl_FragColor=unknown;}",
        "void main(){gl_FragColor=1.0;}",
        "void main(){gl_FragColor=vec4(0.,1.);}",
        "void main(){gl_FragColor=vec4(0.).XYZW;}",
        "void main(){gl_FragColor=vec4(1.,2.,3.,4.,5.);}",
        "void main(){if(true)gl_FragColor=vec4(1.);}",
        "void main(){gl_FragColor=vec4(normalize(vec2(1.)).z);}",
        "void main(){gl_FragColor=vec4(1./2);}",
        "uniform mat4 x[18446744073709551615];void main(){}",
        "uniform vec4 colors[2]; void main(){gl_FragColor=colors[2];}",
        "uniform float x;void main(){x=2.;gl_FragColor=vec4(x);}",
        "void main(){gl_FragColor=vec4(9e999);}",
        "void main(){gl_FragColor=vec4(1.);}other",
        "#extension abc\nvoid main(){}",
    ] {
        assert!(
            !compile(invalid).unwrap_err().to_string().is_empty(),
            "{invalid}"
        );
    }
    assert!(compile(&"a".repeat(65537)).is_err());
    assert!(
        compile(&format!(
            "void main(){{gl_FragColor={}vec4(1.){};}}",
            "(".repeat(80),
            ")".repeat(80)
        ))
        .is_err()
    );
    let vs = Shader::compile(
        Stage::Vertex,
        "in vec4 a; in vec4 b; void main(){gl_Position=a+b;}",
    )
    .unwrap();
    let fs = compile("void main(){gl_FragColor=vec4(1.);}").unwrap();
    assert!(Program::link(&vs, &fs, &[("a", 0), ("b", 0)]).is_err());
    assert!(Program::link(&vs, &fs, &[("a", 16)]).is_err());
    let missing = compile("varying vec4 v; void main(){gl_FragColor=v;}").unwrap();
    assert!(Program::link(&vs, &missing, &[]).is_err());
    assert!(Program::link(&fs, &vs, &[]).is_err());
}

#[test]
fn subpixel_coverage_matches_the_window_adapter() {
    // Measured via glReadPixels on the C++ adapter with a 32 x 32 pbuffer.
    let cases = [
        ([-1.0625, -0.75, 1.3125, 2.3125, 0.625, 1.0625], 61, 44797),
        ([-1.5625, 2.1875, 0.25, -0.25, -0.0625, -1.5], 302, 149887),
        ([-2.0625, -1.625, 0.25, -1.5, 1.0, 0.6875], 352, 103344),
        ([-2.4375, 1.6875, 2.5, -0.5625, -0.125, 1.0625], 134, 114122),
        ([-2.1875, -1.875, 0.5625, 0.375, -2.25, 0.625], 283, 141945),
        (
            [
                -1.104897,
                -0.0530768,
                1.4222398,
                -0.12413129,
                0.7453061,
                0.42877698,
            ],
            154,
            87026,
        ),
        ([0.625, 0.625, 0.0625, 0.3125, -1.0, -0.375], 8, 4922),
    ];
    let d = Display::software();
    d.initialize().unwrap();
    let ctx = d.create_context(Client::Es2).unwrap();
    let p = d.create_pbuffer(32, 32).unwrap();
    let mut current = ctx.make_current(&p, &p).unwrap();
    let gl = current.gl();
    let mut program = simple_program();
    program.set_floats(0, &[0., 0., 1., 1.]).unwrap();
    gl.use_program(Some(program)).unwrap();
    for (positions, count, positions_sum) in cases {
        gl.clear(Clear::COLOR).unwrap();
        attrib(gl, 0, 2, &positions).unwrap();
        gl.draw_arrays(Primitive::Triangles, 0, 3).unwrap();
        let mut pixels = [0; 4096];
        gl.read_pixels(Region::new(0, 0, 32, 32), &mut pixels)
            .unwrap();
        let covered = pixels
            .as_chunks::<4>()
            .0
            .iter()
            .enumerate()
            .filter(|(_, p)| p[2] == 255);
        assert_eq!(covered.clone().count(), count);
        assert_eq!(covered.map(|(i, _)| i + 1).sum::<usize>(), positions_sum);
    }
}

#[test]
fn normalized_attributes_lines_points_sample_masks_and_bad_geometry() {
    with_gl(Client::Es2, |gl| {
        let vbo = Buffer::default();
        vbo.upload(&[128, 0, 127, 0, 0, 127, 0, 129])?;
        gl.vertices.set_attribute(
            0,
            &vbo,
            Layout {
                components: 2,
                component: Component::I8,
                normalized: true,
                stride: 2,
                offset: 0,
            },
        )?;
        gl.vertices.enable(0, true)?;
        assert_eq!(
            gl.draw_elements(Primitive::Lines, &[0u16, 4]),
            Err(Error::Invalid)
        );
        gl.draw_arrays(Primitive::Lines, 0, 4)?;
        assert_eq!(pixel(gl, 0, 4), [255; 4]);
        gl.state.clear_color = [0.; 4];
        gl.clear(Clear::COLOR)?;
        gl.state.sample_coverage = Some((1., true));
        gl.draw_arrays(Primitive::LineLoop, 0, 3)?;
        assert!(pixel(gl, 0, 4).iter().all(|v| *v == 0));
        gl.state.sample_coverage = None;
        gl.draw_arrays(Primitive::LineStrip, 0, 3)?;
        assert_eq!(pixel(gl, 1, 4), [255; 4]);
        attrib(gl, 0, 2, &[0., 0., 0., 0., f32::NAN, 0., 1e36, 1e36])?;
        gl.clear(Clear::COLOR)?;
        gl.draw_arrays(Primitive::Lines, 0, 4)?;
        gl.draw_arrays(Primitive::Points, 0, 4)?;
        assert_eq!(pixel(gl, 4, 4), [255; 4]);
        gl.state.line_width = f32::INFINITY;
        assert_eq!(gl.draw_arrays(Primitive::Lines, 0, 2), Err(Error::Invalid));
        gl.state.line_width = 1.;
        assert!(gl.draw_arrays(Primitive::Triangles, 0, 0).is_ok());
        assert!(
            gl.draw_elements(Primitive::TriangleFan, &[] as &[u8])
                .is_ok()
        );
        assert!(
            gl.vertices
                .set_attribute(0, &vbo, Layout::floats(0))
                .is_err()
        );
        assert!(
            gl.vertices
                .set_attribute(16, &vbo, Layout::floats(1))
                .is_err()
        );
        assert!(gl.vertices.enable(16, true).is_err());
        gl.vertices.set_attribute(
            0,
            &vbo,
            Layout {
                stride: usize::MAX,
                ..Layout::floats(1)
            },
        )?;
        assert!(gl.draw_arrays(Primitive::Triangles, 0, 3).is_err());
        Ok(())
    });
}

#[test]
fn swizzles_vector_math_and_precision_qualifiers() {
    with_gl(Client::Es3, |gl| {
        let vertex = Shader::compile(
            Stage::Vertex,
            "/* shader */ attribute highp vec2 a; void main(void){gl_Position=vec4(a,0.0,1.0);}",
        )
        .unwrap();
        let fragment = Shader::compile(
            Stage::Fragment,
            r#"#version 100
            precision mediump float;
            uniform ivec2 offset;
            uniform vec3 light;
            void main(){
                // Keep the entire expression in the representable range.
                vec2 p = (gl_FragCoord.xy + vec2(offset)) / 8.0;
                float z = dot(normalize(light), vec3(1.,0.,0.));
                gl_FragColor=vec4(clamp(abs(-p),0.,1.),min(1.0,max(0.,z)),1.);
            }"#,
        )
        .unwrap();
        let mut program = Program::link(&vertex, &fragment, &[]).unwrap();
        program.set_integers(0, &[-1, 1])?;
        program.set_floats(1, &[3., 4., 0.])?;
        assert_eq!(program.set_integers(0, &[i32::MAX, 0]), Err(Error::Invalid));
        gl.use_program(Some(program))?;
        attrib(gl, 0, 2, &[-1., -1., 3., -1., -1., 3.])?;
        gl.draw_arrays(Primitive::Triangles, 0, 3)?;
        assert_eq!(pixel(gl, 1, 2), [16, 112, 153, 255]);
        Ok(())
    });
}

#[test]
fn active_sampler_validation_and_framebuffer_feedback() {
    with_gl(Client::Es1, |gl| {
        assert_eq!(
            gl.use_program(Some(simple_program())),
            Err(Error::Unsupported)
        );
        gl.fixed.textured = true;
        assert_eq!(gl.validate_program(), Err(Error::Invalid));
        let mut t = Texture::rgba(2, 1, &[255, 0, 0, 255, 0, 0, 255, 255], 4)?;
        t.mipmap_hint = MipmapHint::Fastest;
        t.generate_mipmap()?;
        assert_eq!(t.sample([0., 0.], 1)?, [1., 0., 0., 1.]);
        gl.bind_texture(0, Some(&t))?;
        gl.validate_program()?;
        let fb = Framebuffer::default();
        assert!(!fb.complete());
        fb.attach(t.level(0));
        assert!(fb.complete());
        gl.bind_framebuffer(Binding::Both, Some(&fb))?;
        assert_eq!(gl.validate_program(), Err(Error::Invalid));
        gl.fixed.textured = false;
        gl.validate_program()?;
        gl.draw_arrays(Primitive::Points, 0, 1)?;
        Ok(())
    });
}

#[test]
fn guard_band_is_clipped_to_viewport_and_stencil_failure_updates_only_stencil() {
    with_gl(Client::Es1, |gl| {
        let model = Matrix::ortho(-1., 1., -1., 1., -1., 1.)?;
        let projection = Matrix::ortho(0., 2., 0., 2., 0., 2.)?;
        let v = [0.7, 0.2, 0.5, 1.];
        assert_eq!(
            (projection * model).transform(v),
            projection.transform(model.transform(v))
        );
        assert_eq!(model * Matrix::default(), model);
        assert!(Matrix::ortho(1., 1., 0., 2., 0., 2.).is_err());
        assert_eq!(
            gl.read_pixels(Region::new(8, 0, 1, 1), &mut [0; 4]),
            Err(Error::Invalid)
        );
        gl.clear(Clear::ALL)?;
        gl.state.viewport = Region::new(2, 3, 5, 4);
        gl.state.polygon_offset = Some([1., 1.]);
        gl.state.stencil = Some(Stencil {
            function: Compare::Never,
            reference: 77,
            fail: StencilOp::Replace,
            ..Stencil::default()
        });
        attrib(gl, 0, 2, &[-5., -5., 5., -5., 5., 5., -5., 5.])?;
        gl.draw_arrays(Primitive::TriangleFan, 0, 4)?;
        assert_eq!(pixel(gl, 3, 4), [0; 4]);
        gl.state.stencil = Some(Stencil {
            function: Compare::Equal,
            reference: 77,
            ..Stencil::default()
        });
        gl.state.viewport = Region::new(0, 0, 8, 8);
        gl.draw_arrays(Primitive::TriangleFan, 0, 4)?;
        for y in 0..8 {
            for x in 0..8 {
                let inside = (2..7).contains(&x) && (3..7).contains(&y);
                assert_eq!(pixel(gl, x, y), if inside { [255; 4] } else { [0; 4] });
            }
        }
        Ok(())
    });
}

#[test]
fn shared_uniform_matrix_columns_and_clipped_interpolation() {
    with_gl(Client::Es3, |gl| {
        let vs = Shader::compile(
            Stage::Vertex,
            r#"
          in vec2 point;
          uniform mat2 scale;
          uniform vec3 tint;
          out vec3 value;
          void main(){
            value=tint + vec3(point * 0.125,0.);
            gl_Position=vec4(scale * point,0.,1.);
          }"#,
        )
        .unwrap();
        let fs = Shader::compile(
            Stage::Fragment,
            r#"
          uniform mat3 channels[2];
          uniform ivec3 mask;
          uniform vec3 tint;
          in vec3 value;
          out vec4 result;
          void main(){
            vec3 color=channels[1] * (value + tint);
            result=vec4(color * vec3(mask.zxy), 1.0e+0);
          }"#,
        )
        .unwrap();
        let mut p = Program::link(&vs, &fs, &[]).unwrap();
        assert_eq!(p.uniforms().len(), 4);
        p.set_floats(p.uniform_location("scale").unwrap(), &[1., 0., 0., 1.])?;
        p.set_floats(p.uniform_location("tint").unwrap(), &[0.25, 0.25, 0.5])?;
        p.set_floats(
            p.uniform_location("channels[1]").unwrap(),
            &[0., 1., 0., 1., 0., 0., 0., 0., 1.],
        )?;
        p.set_integers(p.uniform_location("mask").unwrap(), &[1, 0, 1])?;
        gl.use_program(Some(p))?;
        attrib(gl, 0, 2, &[-1., -1., 3., -1., -1., 3.])?;
        gl.draw_arrays(Primitive::Triangles, 0, 3)?;
        for y in 0..8 {
            for x in 0..8 {
                let comp = |i: i32| (255. * (0.5 + (i as f32 - 3.5) / 32.)).round() as u8;
                assert_eq!(pixel(gl, x, y), [comp(y), comp(x), 0, 255]);
            }
        }
        let before = pixel(gl, 1, 1);
        attrib(
            gl,
            0,
            2,
            &[-3., 0., 3., 0., -3., 10., 3., 10., 0., 3., 1., 4.],
        )?;
        gl.draw_arrays(Primitive::Lines, 0, 6)?;
        assert_eq!(pixel(gl, 1, 1), before);
        Ok(())
    });
}

#[test]
fn shader_stage_interfaces_must_agree() {
    let v = Shader::compile(
        Stage::Vertex,
        "out vec2 uv; uniform float n; void main(){ uv=vec2(n); gl_Position=vec4(0.); }",
    )
    .unwrap();
    for (decl, reason) in [
        ("in vec3 uv;", "mismatched varying"),
        ("uniform vec2 n;", "mismatched uniform"),
        ("uniform float n[2];", "mismatched uniform"),
    ] {
        let f = Shader::compile(
            Stage::Fragment,
            &format!("{decl} void main(){{gl_FragColor=vec4(0.);}}"),
        )
        .unwrap();
        assert_eq!(Program::link(&v, &f, &[]).unwrap_err().message, reason);
    }
    let declarations = (0..9)
        .map(|i| format!("varying float x{i};"))
        .collect::<String>();
    let assignments = (0..9).map(|i| format!("x{i}=0.;")).collect::<String>();
    let v = Shader::compile(
        Stage::Vertex,
        &format!("{declarations} void main(){{{assignments} gl_Position=vec4(0.);}}"),
    )
    .unwrap();
    let f = Shader::compile(
        Stage::Fragment,
        &format!("{declarations} void main(){{gl_FragColor=vec4(0.);}}"),
    )
    .unwrap();
    assert_eq!(
        Program::link(&v, &f, &[]).unwrap_err().message,
        "too many varyings"
    );
}

#[test]
fn surface_texture_uploads_rows_filters_and_rebinds_after_resize() {
    use shiraz_window::{NativeWindow, surface::SurfaceTexture};
    with_gl(Client::Es1, |gl| {
        let w = NativeWindow::new(1, 2)?;
        let mut st = SurfaceTexture::new(w.clone());
        assert_eq!(gl.bind_surface_texture(0, &mut st), Err(Error::Unsupported));
        st.attach(16)?;
        assert_eq!(st.attached_name(), Some(16));
        let mut writer = w.lock()?;
        writer
            .rgba_mut()
            .copy_from_slice(&[255, 0, 0, 255, 0, 0, 255, 255]);
        writer.unlock_and_post_at(1234)?;
        assert_eq!(gl.bind_surface_texture(8, &mut st), Err(Error::Invalid));
        assert_eq!(st.timestamp(), 0);
        gl.bind_surface_texture(0, &mut st)?;
        assert_eq!(st.timestamp(), 1234);
        let texture = gl.texture_mut(0)?;
        assert_eq!(texture.sample([0., -1.], 0)?, [1., 0., 0., 1.]);
        assert_eq!(texture.sample([0., 2.], 0)?, [0., 0., 1., 1.]);
        assert_eq!(texture.sample([0., 0.5], 0)?, [0.5, 0., 0.5, 1.]);
        gl.fixed.textured = true;
        attrib(gl, 0, 2, &[-1., -1., 1., -1., -1., 1., 1., 1.])?;
        attrib(gl, 1, 2, &[0., 0., 1., 0., 0., 1., 1., 1.])?;
        gl.draw_arrays(Primitive::TriangleStrip, 0, 4)?;
        assert_eq!(pixel(gl, 0, 0), [255, 0, 0, 255]);
        assert_eq!(pixel(gl, 0, 7), [0, 0, 255, 255]);

        w.resize(2, 1)?;
        w.post_rgba(2, 1, &[0, 255, 0, 255].repeat(2))?;
        st.detach();
        assert_eq!(gl.bind_surface_texture(0, &mut st), Err(Error::Unsupported));
        assert_eq!(st.timestamp(), 1234);
        assert_eq!(gl.texture_mut(0)?.level(0).unwrap().dimensions(), (1, 2));
        st.attach(17)?;
        gl.bind_surface_texture(0, &mut st)?;
        assert_eq!(st.timestamp(), w.snapshot().timestamp());
        assert_eq!(gl.texture_mut(0)?.level(0).unwrap().dimensions(), (2, 1));
        gl.draw_arrays(Primitive::TriangleStrip, 0, 4)?;
        assert_eq!(pixel(gl, 0, 0), [0, 255, 0, 255]);
        Ok(())
    });
}
