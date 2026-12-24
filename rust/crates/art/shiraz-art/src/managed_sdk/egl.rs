// SPDX-License-Identifier: GPL-3.0-only
//! EGL14 and EGL10 share the same managed context and config registry.
//! Querying context attributes must not create a native context, change the
//! current thread's binding or allocate a surface.
mod constants;
mod query;

use super::dex::*;
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, SmaliClass,
    SmaliOp::{Label, Op},
};

const EGL14: &str = "Landroid/opengl/EGL14;";
const EGL10: &str = "Ljavax/microedition/khronos/egl/EGL10;";
const HOST: &str = "Ljavax/microedition/khronos/egl/HostEgl10;";
const CONTEXT: &str = "Ljavax/microedition/khronos/egl/HostEgl10$HostContext;";
const CONFIG: &str = "Ljavax/microedition/khronos/egl/HostEgl10$HostConfig;";
const DISPLAY: &str = "Ljavax/microedition/khronos/egl/HostEgl10$Display;";
const KHR_CONTEXT: &str = "Ljavax/microedition/khronos/egl/EGLContext;";
const CREATE: &str = "(Ljavax/microedition/khronos/egl/EGLDisplay;Ljavax/microedition/khronos/egl/EGLConfig;Ljavax/microedition/khronos/egl/EGLContext;[I)Ljavax/microedition/khronos/egl/EGLContext;";
const DESTROY: &str =
    "(Ljavax/microedition/khronos/egl/EGLDisplay;Ljavax/microedition/khronos/egl/EGLContext;)Z";
const QUERY: &str =
    "(Ljavax/microedition/khronos/egl/EGLDisplay;Ljavax/microedition/khronos/egl/EGLContext;I[I)Z";
const GLES: i16 = 0x30a0;
const SUCCESS: i16 = 0x3000;
const BAD_PARAMETER: i16 = 0x300c;

pub(super) const CLASSES: [&str; 4] = [EGL14, HOST, CONTEXT, KHR_CONTEXT];

pub(super) fn extend(class: &mut SmaliClass, owner: &str) -> Result<()> {
    match owner {
        EGL14 => {
            int_constants(class, constants::EGL);
            query::api(class);
            class.methods.push(static_method(
                "eglBindAPI",
                "(I)Z",
                1,
                vec![
                    static_call(KHR_CONTEXT, "shirazBindApi", "(I)Z", &[p(0)]),
                    Op(MoveResult { dest: v(0) }),
                    Op(Return { src: v(0) }),
                ],
            ));
            class.methods.push(static_method(
                "eglQueryAPI",
                "()I",
                1,
                vec![
                    Op(Const16 {
                        dest: v(0),
                        value: GLES,
                    }),
                    Op(Return { src: v(0) }),
                ],
            ));
        }
        CONTEXT => {
            for (name, ty) in [("shirazConfigId", "I"), ("shirazReleased", "Z")] {
                class.fields.push(field(name, ty, Modifier::Volatile));
            }
        }
        HOST => {
            lifecycle(class)?;
            query::host(class)?;
            bind(class);
        }
        KHR_CONTEXT => {
            // HostEgl10 has package visibility. Keep access within its
            // package, just as getEGL() does for the platform interface.
            class.methods.push(static_method(
                "shirazBindApi",
                "(I)Z",
                1,
                vec![
                    Op(SGetObject {
                        dest: v(0),
                        field: member(HOST, "INSTANCE", HOST),
                    }),
                    virtual_call(HOST, "shirazBindApi", "(I)Z", &[v(0), p(0)]),
                    Op(MoveResult { dest: v(0) }),
                    Op(Return { src: v(0) }),
                ],
            ));
        }
        _ => unreachable!(),
    }
    Ok(())
}

fn bind(class: &mut SmaliClass) {
    // All supported contexts use OpenGL ES, including the default binding.
    class.methods.push(implementation(
        "shirazBindApi",
        "(I)Z",
        2,
        vec![
            Op(Const16 {
                dest: v(0),
                value: GLES,
            }),
            Op(IfNe {
                reg1: v(0),
                reg2: p(1),
                offset: label("unsupported"),
            }),
            Op(Const16 {
                dest: v(0),
                value: SUCCESS,
            }),
            Op(Const4 {
                dest: v(1),
                value: 1,
            }),
            Op(Goto {
                offset: label("done"),
            }),
            Label(label("unsupported")),
            Op(Const16 {
                dest: v(0),
                value: BAD_PARAMETER,
            }),
            Op(Const4 {
                dest: v(1),
                value: 0,
            }),
            Label(label("done")),
            Op(IPut {
                src: v(0),
                object: p(0),
                field: member(HOST, "error", "I"),
            }),
            Op(Return { src: v(1) }),
        ],
    ));
}

fn lifecycle(class: &mut SmaliClass) -> Result<()> {
    for (name, sig, base) in [
        ("eglCreateContext", CREATE, "shirazCreateContext"),
        ("eglDestroyContext", DESTROY, "shirazDestroyContext"),
    ] {
        let original = method(class, name, sig)?;
        original.name = base.into();
        original.modifiers = vec![Modifier::Private];
    }
    class.methods.push(implementation(
        "eglCreateContext",
        CREATE,
        2,
        vec![
            Op(InvokeDirect {
                registers: vec![p(0), p(1), p(2), p(3), p(4)],
                method: call(HOST, "shirazCreateContext", CREATE),
            }),
            Op(MoveResultObject { dest: v(0) }),
            Op(InstanceOf {
                dest: v(1),
                src: v(0),
                class: CONTEXT.into(),
            }),
            Op(IfEqz {
                reg: v(1),
                offset: label("done"),
            }),
            Op(InstanceOf {
                dest: v(1),
                src: p(2),
                class: CONFIG.into(),
            }),
            Op(IfEqz {
                reg: v(1),
                offset: label("done"),
            }),
            Op(CheckCast {
                dest: p(2),
                class: CONFIG.into(),
            }),
            Op(CheckCast {
                dest: v(0),
                class: CONTEXT.into(),
            }),
            Op(IGet {
                dest: v(1),
                object: p(2),
                field: member(CONFIG, "id", "I"),
            }),
            Op(IPut {
                src: v(1),
                object: v(0),
                field: member(CONTEXT, "shirazConfigId", "I"),
            }),
            Label(label("done")),
            Op(ReturnObject { src: v(0) }),
        ],
    ));
    class.methods.push(implementation(
        "eglDestroyContext",
        DESTROY,
        1,
        vec![
            Op(InvokeDirect {
                registers: vec![p(0), p(1), p(2)],
                method: call(HOST, "shirazDestroyContext", DESTROY),
            }),
            Op(MoveResult { dest: v(0) }),
            Op(IfEqz {
                reg: v(0),
                offset: label("done"),
            }),
            Op(CheckCast {
                dest: p(2),
                class: CONTEXT.into(),
            }),
            Op(IPutBoolean {
                src: v(0),
                object: p(2),
                field: member(CONTEXT, "shirazReleased", "Z"),
            }),
            Label(label("done")),
            Op(Return { src: v(0) }),
        ],
    ));
    Ok(())
}
