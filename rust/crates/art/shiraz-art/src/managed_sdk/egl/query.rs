// SPDX-License-Identifier: GPL-3.0-only
use super::*;

const API: &str = "(Landroid/opengl/EGLDisplay;Landroid/opengl/EGLContext;I[II)Z";
const BAD_ATTRIBUTE: i16 = 0x3004;
const BAD_CONTEXT: i16 = 0x3006;
const BAD_DISPLAY: i16 = 0x3008;

pub(super) fn api(class: &mut SmaliClass) {
    // Use a single-element scratch array. Preserve every caller slot on
    // errors and let EGL10 own the error returned by eglGetError().
    class.methods.push(static_method(
        "eglQueryContext",
        API,
        4,
        vec![
            static_call(
                EGL14,
                "hostDisplay",
                "(Landroid/opengl/EGLDisplay;)Ljavax/microedition/khronos/egl/EGLDisplay;",
                &[p(0)],
            ),
            Op(MoveResultObject { dest: v(0) }),
            static_call(
                EGL14,
                "unwrapContext",
                "(Landroid/opengl/EGLContext;)Ljavax/microedition/khronos/egl/EGLContext;",
                &[p(1)],
            ),
            Op(MoveResultObject { dest: v(1) }),
            Op(Const4 {
                dest: v(2),
                value: 0,
            }),
            Op(IfEqz {
                reg: p(3),
                offset: label("query"),
            }),
            Op(IfLtz {
                reg: p(4),
                offset: label("query"),
            }),
            Op(ArrayLength {
                dest: v(3),
                array: p(3),
            }),
            Op(IfGe {
                reg1: p(4),
                reg2: v(3),
                offset: label("query"),
            }),
            Op(Const4 {
                dest: v(2),
                value: 1,
            }),
            Op(NewArray {
                dest: v(2),
                size_reg: v(2),
                class: "[I".into(),
            }),
            Label(label("query")),
            static_call(
                EGL14,
                "egl",
                "()Ljavax/microedition/khronos/egl/EGL10;",
                &[],
            ),
            Op(MoveResultObject { dest: v(3) }),
            interface_call(
                EGL10,
                "eglQueryContext",
                QUERY,
                &[v(3), v(0), v(1), p(2), v(2)],
            ),
            Op(MoveResult { dest: v(0) }),
            Op(IfEqz {
                reg: v(0),
                offset: label("done"),
            }),
            Op(Const4 {
                dest: v(1),
                value: 0,
            }),
            Op(AGet {
                dest: v(1),
                array: v(2),
                index: v(1),
            }),
            Op(APut {
                src: v(1),
                array: p(3),
                index: p(4),
            }),
            Label(label("done")),
            Op(Return { src: v(0) }),
        ],
    ));
}

pub(super) fn host(class: &mut SmaliClass) -> Result<()> {
    let mut ops = vec![
        Op(Const16 {
            dest: v(0),
            value: BAD_DISPLAY,
        }),
        Op(IGetObject {
            dest: v(1),
            object: p(0),
            field: member(HOST, "display", DISPLAY),
        }),
        Op(IfNe {
            reg1: v(1),
            reg2: p(1),
            offset: label("fail"),
        }),
        Op(Const16 {
            dest: v(0),
            value: BAD_CONTEXT,
        }),
        Op(InstanceOf {
            dest: v(1),
            src: p(2),
            class: CONTEXT.into(),
        }),
        Op(IfEqz {
            reg: v(1),
            offset: label("fail"),
        }),
        Op(CheckCast {
            dest: p(2),
            class: CONTEXT.into(),
        }),
        Op(IGetBoolean {
            dest: v(1),
            object: p(2),
            field: member(CONTEXT, "shirazReleased", "Z"),
        }),
        Op(IfNez {
            reg: v(1),
            offset: label("fail"),
        }),
        Op(Const16 {
            dest: v(0),
            value: BAD_PARAMETER,
        }),
        Op(IfEqz {
            reg: p(4),
            offset: label("fail"),
        }),
        Op(ArrayLength {
            dest: v(1),
            array: p(4),
        }),
        Op(IfEqz {
            reg: v(1),
            offset: label("fail"),
        }),
    ];
    for (attribute, name) in [
        (0x3098, "version"),
        (0x3028, "shirazConfigId"),
        (0x3097, "client"),
        (0x3086, "buffer"),
    ] {
        ops.extend([
            Op(Const16 {
                dest: v(0),
                value: attribute,
            }),
            Op(IfEq {
                reg1: p(3),
                reg2: v(0),
                offset: label(name),
            }),
        ]);
    }
    ops.extend([
        Op(Const16 {
            dest: v(0),
            value: BAD_ATTRIBUTE,
        }),
        Label(label("fail")),
        Op(IPut {
            src: v(0),
            object: p(0),
            field: member(HOST, "error", "I"),
        }),
        Op(Const4 {
            dest: v(0),
            value: 0,
        }),
        Op(Return { src: v(0) }),
    ]);
    for name in ["version", "shirazConfigId"] {
        ops.extend([
            Label(label(name)),
            Op(IGet {
                dest: v(0),
                object: p(2),
                field: member(CONTEXT, name, "I"),
            }),
            Op(Goto {
                offset: label("success"),
            }),
        ]);
    }
    ops.extend([
        Label(label("client")),
        Op(Const16 {
            dest: v(0),
            value: GLES,
        }),
        Op(Goto {
            offset: label("success"),
        }),
        Label(label("buffer")),
        virtual_call(
            HOST,
            "eglGetCurrentContext",
            "()Ljavax/microedition/khronos/egl/EGLContext;",
            &[p(0)],
        ),
        Op(MoveResultObject { dest: v(1) }),
        Op(Const16 {
            dest: v(0),
            value: 0x3038,
        }), // EGL_NONE
        Op(IfNe {
            reg1: v(1),
            reg2: p(2),
            offset: label("success"),
        }),
        Op(Const16 {
            dest: v(0),
            value: 0x3084,
        }), // EGL_BACK_BUFFER
        Label(label("success")),
        Op(Const4 {
            dest: v(1),
            value: 0,
        }),
        Op(APut {
            src: v(0),
            array: p(4),
            index: v(1),
        }),
        Op(Const16 {
            dest: v(0),
            value: SUCCESS,
        }),
        Op(IPut {
            src: v(0),
            object: p(0),
            field: member(HOST, "error", "I"),
        }),
        Op(Const4 {
            dest: v(0),
            value: 1,
        }),
        Op(Return { src: v(0) }),
    ]);
    replace(class, implementation("eglQueryContext", QUERY, 2, ops))
}
