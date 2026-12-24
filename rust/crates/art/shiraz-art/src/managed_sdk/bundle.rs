// SPDX-License-Identifier: GPL-3.0-only
//! Bundle.deepCopy is an in-process container copy. Parceling here would
//! invoke application code, discard the class loader and change Parcelable
//! identity. The identity map records copies before visiting their children.
use super::dex::*;
use smali::smali_ops::{DexOp::*, SmaliRegister, p, v};
use smali::types::{
    Modifier, SmaliClass,
    SmaliOp::{self, Label, Op},
};

pub(super) mod access;
pub(super) mod stream;

pub(super) const BUNDLE: &str = "Landroid/os/Bundle;";
pub(super) const BASE: &str = "Landroid/os/BaseBundle;";
const PERSISTABLE: &str = "Landroid/os/PersistableBundle;";
const ARRAY: &str = "Ljava/lang/reflect/Array;";
const OBJECT: &str = "Ljava/lang/Object;";
const CLASS: &str = "Ljava/lang/Class;";
const LIST: &str = "Ljava/util/ArrayList;";
const COPIES: &str = "Ljava/util/IdentityHashMap;";
const COPY: &str = "(Ljava/lang/Object;Ljava/util/IdentityHashMap;I)Ljava/lang/Object;";

fn copy(value: SmaliRegister, map: SmaliRegister, depth: SmaliRegister) -> SmaliOp {
    Op(InvokeStatic {
        registers: vec![value, map, depth],
        method: call(BUNDLE, "shirazCopyValue", COPY),
    })
}

fn remember() -> SmaliOp {
    virtual_call(
        COPIES,
        "put",
        "(Ljava/lang/Object;Ljava/lang/Object;)Ljava/lang/Object;",
        &[p(1), p(0), v(0)],
    )
}

pub(super) fn extend(class: &mut SmaliClass) {
    access::extend(class);
    class.methods.push(implementation(
        "deepCopy",
        "()Landroid/os/Bundle;",
        2,
        vec![
            Op(NewInstance {
                dest: v(0),
                class: COPIES.into(),
            }),
            Op(InvokeDirect {
                registers: vec![v(0)],
                method: call(COPIES, "<init>", "()V"),
            }),
            Op(Const4 {
                dest: v(1),
                value: 0,
            }),
            copy(p(0), v(0), v(1)),
            Op(MoveResultObject { dest: v(0) }),
            Op(CheckCast {
                dest: v(0),
                class: BUNDLE.into(),
            }),
            Op(ReturnObject { src: v(0) }),
        ],
    ));
    let mut ops = vec![
        Op(IfEqz {
            reg: p(0),
            offset: label("unchanged"),
        }),
        virtual_call(
            COPIES,
            "get",
            "(Ljava/lang/Object;)Ljava/lang/Object;",
            &[p(1), p(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        Op(IfNez {
            reg: v(0),
            offset: label("copied"),
        }),
        Op(Const16 {
            dest: v(1),
            value: 64,
        }),
        Op(IfGt {
            reg1: p(2),
            reg2: v(1),
            offset: label("limit"),
        }),
        virtual_call(COPIES, "size", "()I", &[p(1)]),
        Op(MoveResult { dest: v(1) }),
        Op(Const {
            dest: v(2),
            value: 65_536,
        }),
        Op(IfGe {
            reg1: v(1),
            reg2: v(2),
            offset: label("limit"),
        }),
        Op(AddIntLit8 {
            dest: p(2),
            src: p(2),
            literal: 1,
        }),
    ];
    copy_entries(&mut ops);
    copy_list(&mut ops);
    copy_array(&mut ops);
    ops.extend([
        Label(label("unchanged")),
        Op(ReturnObject { src: p(0) }),
        Label(label("copied")),
        Op(ReturnObject { src: v(0) }),
        Label(label("limit")),
    ]);
    ops.extend(exception(
        "Ljava/lang/IllegalArgumentException;",
        "Bundle copy limit",
    ));
    let mut helper = implementation("shirazCopyValue", COPY, 5, ops);
    helper.modifiers = vec![Modifier::Private, Modifier::Static];
    class.methods.push(helper);
}

fn copy_entries(ops: &mut Vec<SmaliOp>) {
    const ENTRY: &str = "Ljava/util/Map$Entry;";
    const ITER: &str = "Ljava/util/Iterator;";
    const MAP: &str = "Ljava/util/Map;";
    // The shallow constructor keeps the source's loader. Each copied map
    // entry can be replaced in place without invalidating the iterator.
    ops.extend([
        Op(InstanceOf {
            dest: v(1),
            src: p(0),
            class: BUNDLE.into(),
        }),
        Op(IfEqz {
            reg: v(1),
            offset: label("persistable"),
        }),
        Op(CheckCast {
            dest: p(0),
            class: BUNDLE.into(),
        }),
        Op(NewInstance {
            dest: v(0),
            class: BUNDLE.into(),
        }),
        Op(InvokeDirect {
            registers: vec![v(0), p(0)],
            method: call(BUNDLE, "<init>", "(Landroid/os/Bundle;)V"),
        }),
        remember(),
        Op(IGetObject {
            dest: v(1),
            object: v(0),
            field: member(BASE, "values", MAP),
        }),
        Op(InvokeInterface {
            registers: vec![v(1)],
            method: call(MAP, "entrySet", "()Ljava/util/Set;"),
        }),
        Op(MoveResultObject { dest: v(1) }),
        Op(InvokeInterface {
            registers: vec![v(1)],
            method: call("Ljava/util/Set;", "iterator", "()Ljava/util/Iterator;"),
        }),
        Op(MoveResultObject { dest: v(1) }),
        Label(label("entry")),
        Op(InvokeInterface {
            registers: vec![v(1)],
            method: call(ITER, "hasNext", "()Z"),
        }),
        Op(MoveResult { dest: v(2) }),
        Op(IfEqz {
            reg: v(2),
            offset: label("copied"),
        }),
        Op(InvokeInterface {
            registers: vec![v(1)],
            method: call(ITER, "next", "()Ljava/lang/Object;"),
        }),
        Op(MoveResultObject { dest: v(2) }),
        Op(CheckCast {
            dest: v(2),
            class: ENTRY.into(),
        }),
        Op(InvokeInterface {
            registers: vec![v(2)],
            method: call(ENTRY, "getValue", "()Ljava/lang/Object;"),
        }),
        Op(MoveResultObject { dest: v(3) }),
        copy(v(3), p(1), p(2)),
        Op(MoveResultObject { dest: v(3) }),
        Op(InvokeInterface {
            registers: vec![v(2), v(3)],
            method: call(ENTRY, "setValue", "(Ljava/lang/Object;)Ljava/lang/Object;"),
        }),
        Op(Goto {
            offset: label("entry"),
        }),
        Label(label("persistable")),
        Op(InstanceOf {
            dest: v(1),
            src: p(0),
            class: PERSISTABLE.into(),
        }),
        Op(IfEqz {
            reg: v(1),
            offset: label("list"),
        }),
        Op(CheckCast {
            dest: p(0),
            class: PERSISTABLE.into(),
        }),
        virtual_call(
            PERSISTABLE,
            "deepCopy",
            "()Landroid/os/PersistableBundle;",
            &[p(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        remember(),
        Op(ReturnObject { src: v(0) }),
    ]);
}

fn copy_list(ops: &mut Vec<SmaliOp>) {
    ops.extend([
        Label(label("list")),
        Op(InstanceOf {
            dest: v(1),
            src: p(0),
            class: LIST.into(),
        }),
        Op(IfEqz {
            reg: v(1),
            offset: label("array"),
        }),
        Op(CheckCast {
            dest: p(0),
            class: LIST.into(),
        }),
        virtual_call(LIST, "size", "()I", &[p(0)]),
        Op(MoveResult { dest: v(1) }),
        Op(NewInstance {
            dest: v(0),
            class: LIST.into(),
        }),
        Op(InvokeDirect {
            registers: vec![v(0), v(1)],
            method: call(LIST, "<init>", "(I)V"),
        }),
        remember(),
        Op(Const4 {
            dest: v(2),
            value: 0,
        }),
        Label(label("item")),
        Op(IfGe {
            reg1: v(2),
            reg2: v(1),
            offset: label("copied"),
        }),
        virtual_call(LIST, "get", "(I)Ljava/lang/Object;", &[p(0), v(2)]),
        Op(MoveResultObject { dest: v(3) }),
        copy(v(3), p(1), p(2)),
        Op(MoveResultObject { dest: v(3) }),
        virtual_call(LIST, "add", "(Ljava/lang/Object;)Z", &[v(0), v(3)]),
        Op(AddIntLit8 {
            dest: v(2),
            src: v(2),
            literal: 1,
        }),
        Op(Goto {
            offset: label("item"),
        }),
    ]);
}

fn copy_array(ops: &mut Vec<SmaliOp>) {
    ops.extend([
        Label(label("array")),
        virtual_call(OBJECT, "getClass", "()Ljava/lang/Class;", &[p(0)]),
        Op(MoveResultObject { dest: v(1) }),
        virtual_call(CLASS, "getComponentType", "()Ljava/lang/Class;", &[v(1)]),
        Op(MoveResultObject { dest: v(1) }),
        Op(IfEqz {
            reg: v(1),
            offset: label("unchanged"),
        }),
        Op(InvokeStatic {
            registers: vec![p(0)],
            method: call(ARRAY, "getLength", "(Ljava/lang/Object;)I"),
        }),
        Op(MoveResult { dest: v(2) }),
        Op(InvokeStatic {
            registers: vec![v(1), v(2)],
            method: call(
                ARRAY,
                "newInstance",
                "(Ljava/lang/Class;I)Ljava/lang/Object;",
            ),
        }),
        Op(MoveResultObject { dest: v(0) }),
        remember(),
        Op(Const4 {
            dest: v(3),
            value: 0,
        }),
        Op(InvokeStatic {
            registers: vec![p(0), v(3), v(0), v(3), v(2)],
            method: call(
                "Ljava/lang/System;",
                "arraycopy",
                "(Ljava/lang/Object;ILjava/lang/Object;II)V",
            ),
        }),
        Op(ReturnObject { src: v(0) }),
    ]);
}
