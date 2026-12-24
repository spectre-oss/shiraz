// SPDX-License-Identifier: GPL-3.0-only
//! Drawable lookup returns the topmost match. Index lookup and replacement
//! use the first match. A child may still be attached at another index.
use super::super::dex::*;
use super::{CHILD, DRAWABLE, LAYER, LAYERS, layer, update};
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    SmaliClass, SmaliMethod,
    SmaliOp::{self, Label, Op},
};

const CALLBACK: &str = "(Landroid/graphics/drawable/Drawable$Callback;)V";
const REPLACE: &str = "(ILandroid/graphics/drawable/Drawable;)V";
const ARGUMENT: &str = "Ljava/lang/IllegalArgumentException;";

fn array() -> SmaliOp {
    Op(IGetObject {
        dest: v(0),
        object: p(0),
        field: member(DRAWABLE, "layers", LAYERS),
    })
}

pub(super) fn extend(class: &mut SmaliClass) -> Result<()> {
    replace(class, lookup(false))?;
    replace(class, lookup(true))?;
    class.methods.push(append());
    class.methods.push(replace_child());
    class.methods.push(implementation(
        "setDrawableByLayerId",
        "(ILandroid/graphics/drawable/Drawable;)Z",
        1,
        vec![
            virtual_call(DRAWABLE, "findIndexByLayerId", "(I)I", &[p(0), p(1)]),
            Op(MoveResult { dest: v(0) }),
            Op(IfLtz {
                reg: v(0),
                offset: label("missing"),
            }),
            virtual_call(DRAWABLE, "setDrawable", REPLACE, &[p(0), v(0), p(2)]),
            Op(Const4 {
                dest: v(0),
                value: 1,
            }),
            Op(Return { src: v(0) }),
            Label(label("missing")),
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            Op(Return { src: v(0) }),
        ],
    ));
    Ok(())
}

fn lookup(top: bool) -> SmaliMethod {
    let mut ops = vec![
        array(),
        Op(ArrayLength {
            dest: v(1),
            array: v(0),
        }),
    ];
    if top {
        ops.extend([
            Label(label("next")),
            Op(AddIntLit8 {
                dest: v(1),
                src: v(1),
                literal: -1,
            }),
            Op(IfLtz {
                reg: v(1),
                offset: label("missing"),
            }),
        ]);
    } else {
        ops.extend([
            Op(Const4 {
                dest: v(2),
                value: 0,
            }),
            Label(label("next")),
            Op(IfGe {
                reg1: v(2),
                reg2: v(1),
                offset: label("missing"),
            }),
        ]);
    }
    let index = if top { v(1) } else { v(2) };
    ops.extend([
        Op(AGetObject {
            dest: v(3),
            array: v(0),
            index,
        }),
        Op(IGet {
            dest: v(4),
            object: v(3),
            field: member(LAYER, "id", "I"),
        }),
    ]);
    if top {
        ops.extend([
            Op(IfNe {
                reg1: v(4),
                reg2: p(1),
                offset: label("next"),
            }),
            Op(IGetObject {
                dest: v(4),
                object: v(3),
                field: member(LAYER, "child", CHILD),
            }),
            Op(ReturnObject { src: v(4) }),
            Label(label("missing")),
            Op(Const4 {
                dest: v(4),
                value: 0,
            }),
            Op(ReturnObject { src: v(4) }),
        ]);
        implementation(
            "findDrawableByLayerId",
            "(I)Landroid/graphics/drawable/Drawable;",
            5,
            ops,
        )
    } else {
        ops.extend([
            Op(IfEq {
                reg1: v(4),
                reg2: p(1),
                offset: label("found"),
            }),
            Op(AddIntLit8 {
                dest: v(2),
                src: v(2),
                literal: 1,
            }),
            Op(Goto {
                offset: label("next"),
            }),
            Label(label("missing")),
            Op(Const4 {
                dest: v(2),
                value: -1,
            }),
            Label(label("found")),
            Op(Return { src: v(2) }),
        ]);
        implementation("findIndexByLayerId", "(I)I", 5, ops)
    }
}

fn append() -> SmaliMethod {
    let mut ops = vec![
        array(),
        Op(ArrayLength {
            dest: v(1),
            array: v(0),
        }),
        // The constructor enforces the same 256-layer allocation bound.
        Op(Const16 {
            dest: v(2),
            value: 256,
        }),
        Op(IfGe {
            reg1: v(1),
            reg2: v(2),
            offset: label("invalid"),
        }),
        Op(IfEq {
            reg1: p(0),
            reg2: p(1),
            offset: label("invalid"),
        }),
        Op(AddIntLit8 {
            dest: v(2),
            src: v(1),
            literal: 1,
        }),
        Op(InvokeStatic {
            registers: vec![v(0), v(2)],
            method: call(
                "Ljava/util/Arrays;",
                "copyOf",
                "([Ljava/lang/Object;I)[Ljava/lang/Object;",
            ),
        }),
        Op(MoveResultObject { dest: v(0) }),
        Op(CheckCast {
            dest: v(0),
            class: LAYERS.into(),
        }),
        Op(NewInstance {
            dest: v(2),
            class: LAYER.into(),
        }),
        Op(InvokeDirect {
            registers: vec![v(2)],
            method: call(LAYER, "<init>", "()V"),
        }),
        Op(APutObject {
            src: v(2),
            array: v(0),
            index: v(1),
        }),
        Op(IPutObject {
            src: v(0),
            object: p(0),
            field: member(DRAWABLE, "layers", LAYERS),
        }),
        virtual_call(DRAWABLE, "setDrawable", REPLACE, &[p(0), v(1), p(1)]),
        Op(Return { src: v(1) }),
        Label(label("invalid")),
    ];
    ops.extend(exception(ARGUMENT, "Invalid drawable or too many layers"));
    implementation(
        "addLayer",
        "(Landroid/graphics/drawable/Drawable;)I",
        3,
        ops,
    )
}

fn replace_child() -> SmaliMethod {
    let child = || member(LAYER, "child", CHILD);
    let mut ops = vec![
        Op(IfEq {
            reg1: p(0),
            reg2: p(2),
            offset: label("invalid"),
        }),
        layer(),
        Op(MoveResultObject { dest: v(0) }),
        Op(IGetObject {
            dest: v(1),
            object: v(0),
            field: child(),
        }),
        Op(IfEq {
            reg1: p(2),
            reg2: v(1),
            offset: label("done"),
        }),
        Op(IPutObject {
            src: p(2),
            object: v(0),
            field: child(),
        }),
        Op(IfEqz {
            reg: v(1),
            offset: label("attach"),
        }),
        virtual_call(
            CHILD,
            "getCallback",
            "()Landroid/graphics/drawable/Drawable$Callback;",
            &[v(1)],
        ),
        Op(MoveResultObject { dest: v(2) }),
        Op(IfNe {
            reg1: p(0),
            reg2: v(2),
            offset: label("attach"),
        }),
        array(),
        Op(ArrayLength {
            dest: v(2),
            array: v(0),
        }),
        Label(label("scan")),
        Op(AddIntLit8 {
            dest: v(2),
            src: v(2),
            literal: -1,
        }),
        Op(IfLtz {
            reg: v(2),
            offset: label("detach"),
        }),
        Op(AGetObject {
            dest: v(3),
            array: v(0),
            index: v(2),
        }),
        Op(IGetObject {
            dest: v(3),
            object: v(3),
            field: child(),
        }),
        Op(IfNe {
            reg1: v(1),
            reg2: v(3),
            offset: label("scan"),
        }),
        Op(Goto {
            offset: label("attach"),
        }),
        Label(label("detach")),
        Op(Const4 {
            dest: v(2),
            value: 0,
        }),
        virtual_call(CHILD, "setCallback", CALLBACK, &[v(1), v(2)]),
        Label(label("attach")),
        Op(IfEqz {
            reg: p(2),
            offset: label("redraw"),
        }),
        virtual_call(CHILD, "setCallback", CALLBACK, &[p(2), p(0)]),
    ];
    for attr in ["LayoutDirection", "Level"] {
        ops.extend([
            virtual_call(CHILD, &format!("get{attr}"), "()I", &[p(0)]),
            Op(MoveResult { dest: v(0) }),
            virtual_call(CHILD, &format!("set{attr}"), "(I)Z", &[p(2), v(0)]),
        ]);
    }
    ops.extend([
        virtual_call(CHILD, "getState", "()[I", &[p(0)]),
        Op(MoveResultObject { dest: v(0) }),
        virtual_call(CHILD, "setState", "([I)Z", &[p(2), v(0)]),
        virtual_call(CHILD, "isVisible", "()Z", &[p(0)]),
        Op(MoveResult { dest: v(0) }),
        Op(Const4 {
            dest: v(1),
            value: 0,
        }),
        virtual_call(CHILD, "setVisible", "(ZZ)Z", &[p(2), v(0), v(1)]),
        Label(label("redraw")),
        update(),
        Label(label("done")),
        Op(ReturnVoid),
        Label(label("invalid")),
    ]);
    ops.extend(exception(ARGUMENT, "Recursive layer"));
    implementation("setDrawable", REPLACE, 4, ops)
}
