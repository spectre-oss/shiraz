// SPDX-License-Identifier: GPL-3.0-only
//! PersistableBundle shares the existing BundleParcel wire format, but its
//! decoder must never load an application class or accept a binder handle.
//! Validate and copy the tree before emitting any bytes.
use super::super::dex::*;
use super::{BUNDLE, LIMIT, PARCEL};
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, SmaliClass, SmaliMethod,
    SmaliOp::{Label, Op},
};

mod decode;
pub(in super::super) const PERSISTABLE: &str = "Landroid/os/PersistableBundle;";
pub(in super::super) const CREATOR: &str = "Landroid/os/PersistableBundle$1;";
const READ: &str = "(I[I)Landroid/os/PersistableBundle;";
const PLAIN: &str = "()Landroid/os/PersistableBundle;";
const LOADER: &str = "(Ljava/lang/ClassLoader;)Landroid/os/PersistableBundle;";
const BASE: &str = "Landroid/os/BaseBundle;";

pub(super) fn extend(class: &mut SmaliClass) {
    class.methods.extend([
        implementation(
            "writePersistableBundle",
            "(Landroid/os/PersistableBundle;)V",
            1,
            vec![
                Op(IfNez {
                    reg: p(1),
                    offset: label("write"),
                }),
                Op(Const4 {
                    dest: v(0),
                    value: -1,
                }),
                virtual_call(PARCEL, "writeInt", "(I)V", &[p(0), v(0)]),
                Op(ReturnVoid),
                Label(label("write")),
                Op(Const4 {
                    dest: v(0),
                    value: 0,
                }),
                virtual_call(
                    PERSISTABLE,
                    "writeToParcel",
                    "(Landroid/os/Parcel;I)V",
                    &[p(1), p(0), v(0)],
                ),
                Op(ReturnVoid),
            ],
        ),
        implementation(
            "readPersistableBundle",
            PLAIN,
            1,
            vec![
                Op(Const4 {
                    dest: v(0),
                    value: 0,
                }),
                virtual_call(PARCEL, "readPersistableBundle", LOADER, &[p(0), v(0)]),
                Op(MoveResultObject { dest: v(0) }),
                Op(ReturnObject { src: v(0) }),
            ],
        ),
        implementation(
            "readPersistableBundle",
            LOADER,
            3,
            vec![
                Op(Const4 {
                    dest: v(0),
                    value: 1,
                }),
                Op(NewArray {
                    dest: v(1),
                    size_reg: v(0),
                    class: "[I".into(),
                }),
                Op(Const4 {
                    dest: v(0),
                    value: 0,
                }),
                Op(Const {
                    dest: v(2),
                    value: LIMIT,
                }),
                Op(APut {
                    src: v(2),
                    array: v(1),
                    index: v(0),
                }),
                Op(InvokeDirect {
                    registers: vec![p(0), v(0), v(1)],
                    method: call(PARCEL, "shirazReadPersistable", READ),
                }),
                Op(MoveResultObject { dest: v(0) }),
                Op(IfEqz {
                    reg: v(0),
                    offset: label("done"),
                }),
                Op(IfEqz {
                    reg: p(1),
                    offset: label("done"),
                }),
                virtual_call(
                    BASE,
                    "setClassLoader",
                    "(Ljava/lang/ClassLoader;)V",
                    &[v(0), p(1)],
                ),
                Label(label("done")),
                Op(ReturnObject { src: v(0) }),
            ],
        ),
        decode::read(),
    ]);
}

pub(in super::super) fn bundle(class: &mut SmaliClass) -> Result<()> {
    class.methods.push(as_bundle());
    replace(
        class,
        implementation(
            "writeToParcel",
            "(Landroid/os/Parcel;I)V",
            1,
            vec![
                // deepCopy enforces the framework's cycle, node and depth limits.
                virtual_call(PERSISTABLE, "deepCopy", PLAIN, &[p(0)]),
                Op(MoveResultObject { dest: v(0) }),
                Op(InvokeDirect {
                    registers: vec![v(0)],
                    method: call(PERSISTABLE, "shirazAsBundle", "()Landroid/os/Bundle;"),
                }),
                Op(MoveResultObject { dest: v(0) }),
                virtual_call(
                    BUNDLE,
                    "writeToParcel",
                    "(Landroid/os/Parcel;I)V",
                    &[v(0), p(1), p(2)],
                ),
                Op(ReturnVoid),
            ],
        ),
    )
}

// Replace nested persistables with ordinary Bundles on the private copy.
// BundleParcel otherwise encodes them as general Parcelable objects.
fn as_bundle() -> SmaliMethod {
    let mut m = implementation(
        "shirazAsBundle",
        "()Landroid/os/Bundle;",
        5,
        vec![
            Op(NewInstance {
                dest: v(0),
                class: BUNDLE.into(),
            }),
            Op(InvokeDirect {
                registers: vec![v(0), p(0)],
                method: call(BUNDLE, "<init>", "(Landroid/os/PersistableBundle;)V"),
            }),
            virtual_call(BASE, "keySet", "()Ljava/util/Set;", &[p(0)]),
            Op(MoveResultObject { dest: v(1) }),
            Op(InvokeInterface {
                registers: vec![v(1)],
                method: call("Ljava/util/Set;", "iterator", "()Ljava/util/Iterator;"),
            }),
            Op(MoveResultObject { dest: v(1) }),
            Label(label("next")),
            Op(InvokeInterface {
                registers: vec![v(1)],
                method: call("Ljava/util/Iterator;", "hasNext", "()Z"),
            }),
            Op(MoveResult { dest: v(2) }),
            Op(IfEqz {
                reg: v(2),
                offset: label("done"),
            }),
            Op(InvokeInterface {
                registers: vec![v(1)],
                method: call("Ljava/util/Iterator;", "next", "()Ljava/lang/Object;"),
            }),
            Op(MoveResultObject { dest: v(2) }),
            Op(CheckCast {
                dest: v(2),
                class: "Ljava/lang/String;".into(),
            }),
            virtual_call(
                BASE,
                "get",
                "(Ljava/lang/String;)Ljava/lang/Object;",
                &[p(0), v(2)],
            ),
            Op(MoveResultObject { dest: v(3) }),
            Op(InstanceOf {
                dest: v(4),
                src: v(3),
                class: PERSISTABLE.into(),
            }),
            Op(IfEqz {
                reg: v(4),
                offset: label("next"),
            }),
            Op(CheckCast {
                dest: v(3),
                class: PERSISTABLE.into(),
            }),
            Op(InvokeDirect {
                registers: vec![v(3)],
                method: call(PERSISTABLE, "shirazAsBundle", "()Landroid/os/Bundle;"),
            }),
            Op(MoveResultObject { dest: v(3) }),
            virtual_call(
                BUNDLE,
                "putBundle",
                "(Ljava/lang/String;Landroid/os/Bundle;)V",
                &[v(0), v(2), v(3)],
            ),
            Op(Goto {
                offset: label("next"),
            }),
            Label(label("done")),
            Op(ReturnObject { src: v(0) }),
        ],
    );
    m.modifiers = vec![Modifier::Private];
    m
}

pub(in super::super) fn creator(class: &mut SmaliClass) -> Result<()> {
    replace(
        class,
        implementation(
            "createFromParcel",
            "(Landroid/os/Parcel;)Landroid/os/PersistableBundle;",
            1,
            vec![
                virtual_call(PARCEL, "readPersistableBundle", PLAIN, &[p(1)]),
                Op(MoveResultObject { dest: v(0) }),
                Op(ReturnObject { src: v(0) }),
            ],
        ),
    )
}
