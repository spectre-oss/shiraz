// SPDX-License-Identifier: GPL-3.0-only
//! Decode the persistable subset of BundleParcel tags. Reject every other
//! tag before looking at its payload. The remaining entry budget is shared
//! by all descendants, including siblings at the same nesting level.
use super::super::{BAD, check_count};
use super::*;
use smali::types::SmaliOp;

pub(super) fn read() -> SmaliMethod {
    let mut ops = vec![
        Op(Const16 {
            dest: v(0),
            value: 64,
        }),
        Op(IfGe {
            reg1: p(1),
            reg2: v(0),
            offset: label("invalid"),
        }),
        virtual_call(PARCEL, "readInt", "()I", &[p(0)]),
        Op(MoveResult { dest: v(0) }),
        Op(IfNez {
            reg: p(1),
            offset: label("present"),
        }),
        Op(Const4 {
            dest: v(1),
            value: -1,
        }),
        Op(IfNe {
            reg1: v(0),
            reg2: v(1),
            offset: label("present"),
        }),
        Op(Const4 {
            dest: v(1),
            value: 0,
        }),
        Op(ReturnObject { src: v(1) }),
        Label(label("present")),
    ];
    // Each entry needs at least a key length and a value tag.
    ops.extend(check_count(LIMIT, 3));
    ops.extend([
        Op(Const4 {
            dest: v(2),
            value: 0,
        }),
        Op(AGet {
            dest: v(1),
            array: p(2),
            index: v(2),
        }),
        Op(SubInt {
            dest: v(1),
            src1: v(1),
            src2: v(0),
        }),
        Op(IfLtz {
            reg: v(1),
            offset: label("invalid"),
        }),
        Op(APut {
            src: v(1),
            array: p(2),
            index: v(2),
        }),
        Op(NewInstance {
            dest: v(2),
            class: PERSISTABLE.into(),
        }),
        Op(InvokeDirect {
            registers: vec![v(2), v(0)],
            method: call(PERSISTABLE, "<init>", "(I)V"),
        }),
        Label(label("entry")),
        Op(IfEqz {
            reg: v(0),
            offset: label("done"),
        }),
        virtual_call(PARCEL, "readString", "()Ljava/lang/String;", &[p(0)]),
        Op(MoveResultObject { dest: v(3) }),
        virtual_call(PARCEL, "readInt", "()I", &[p(0)]),
        Op(MoveResult { dest: v(4) }),
        Op(IfNez {
            reg: v(4),
            offset: label("values"),
        }),
        Op(Const4 {
            dest: v(5),
            value: 0,
        }),
        virtual_call(
            BASE,
            "putString",
            "(Ljava/lang/String;Ljava/lang/String;)V",
            &[v(2), v(3), v(5)],
        ),
        Op(Goto16 {
            offset: label("next"),
        }),
        Label(label("values")),
    ]);
    for (tag, kind, ty) in [
        (1, "String", "Ljava/lang/String;"),
        (2, "Int", "I"),
        (3, "Long", "J"),
        (4, "Boolean", "Z"),
        (6, "Double", "D"),
        (13, "IntArray", "[I"),
        (14, "LongArray", "[J"),
        (15, "StringArray", "[Ljava/lang/String;"),
        (16, "BooleanArray", "[Z"),
        (18, "DoubleArray", "[D"),
    ] {
        scalar(&mut ops, tag, kind, ty);
    }
    ops.extend([
        Op(Const16 {
            dest: v(5),
            value: 10,
        }),
        Op(IfNe {
            reg1: v(4),
            reg2: v(5),
            offset: label("invalid"),
        }),
        Op(AddIntLit8 {
            dest: v(5),
            src: p(1),
            literal: 1,
        }),
        Op(InvokeDirect {
            registers: vec![p(0), v(5), p(2)],
            method: call(PARCEL, "shirazReadPersistable", READ),
        }),
        Op(MoveResultObject { dest: v(5) }),
        virtual_call(
            PERSISTABLE,
            "putPersistableBundle",
            "(Ljava/lang/String;Landroid/os/PersistableBundle;)V",
            &[v(2), v(3), v(5)],
        ),
        Label(label("next")),
        Op(AddIntLit8 {
            dest: v(0),
            src: v(0),
            literal: -1,
        }),
        Op(Goto16 {
            offset: label("entry"),
        }),
        Label(label("done")),
        Op(ReturnObject { src: v(2) }),
        Label(label("invalid")),
    ]);
    ops.extend(exception(BAD, "Invalid PersistableBundle contents or size"));
    let mut m = implementation("shirazReadPersistable", READ, 7, ops);
    m.modifiers = vec![Modifier::Private];
    m
}

// v2 holds the result, v3 the key and v4 the tag. Long/double values use
// both remaining registers. The tag and descriptor list above is closed.
fn scalar(ops: &mut Vec<SmaliOp>, tag: i16, kind: &str, ty: &str) {
    let next = label(&format!("after_{kind}"));
    let prefix = if ty.starts_with('[') {
        "create"
    } else {
        "read"
    };
    let mut args = vec![v(2), v(3), v(5)];
    let result = match ty {
        "J" | "D" => {
            args.push(v(6));
            MoveResultWide { dest: v(5) }
        }
        "I" | "Z" => MoveResult { dest: v(5) },
        _ => MoveResultObject { dest: v(5) },
    };
    ops.extend([
        Op(Const16 {
            dest: v(5),
            value: tag,
        }),
        Op(IfNe {
            reg1: v(4),
            reg2: v(5),
            offset: next.clone(),
        }),
        virtual_call(
            PARCEL,
            &format!("{prefix}{kind}"),
            &format!("(){ty}"),
            &[p(0)],
        ),
        Op(result),
        virtual_call(
            BASE,
            &format!("put{kind}"),
            &format!("(Ljava/lang/String;{ty})V"),
            &args,
        ),
        Op(Goto16 {
            offset: label("next"),
        }),
        Label(next),
    ]);
}
