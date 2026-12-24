// SPDX-License-Identifier: GPL-3.0-only
//! Common register contract for collection readers. The length lives in
//! v0 and v1 is scratch. The caller supplies the invalid-data branch.
use super::super::dex::*;
use super::PARCEL;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::SmaliOp::{self, Label, Op};

pub(super) fn require_class(index: u16) -> SmaliOp {
    Op(InvokeStatic {
        registers: vec![p(index)],
        method: call(
            "Ljava/util/Objects;",
            "requireNonNull",
            "(Ljava/lang/Object;)Ljava/lang/Object;",
        ),
    })
}

pub(super) fn read_value(checked: bool) -> SmaliOp {
    if checked {
        virtual_call(
            PARCEL,
            "readValue",
            "(Ljava/lang/ClassLoader;Ljava/lang/Class;)Ljava/lang/Object;",
            &[p(0), p(1), p(2)],
        )
    } else {
        virtual_call(
            PARCEL,
            "readValue",
            "(Ljava/lang/ClassLoader;)Ljava/lang/Object;",
            &[p(0), p(1)],
        )
    }
}

pub(super) fn nullable_count() -> [SmaliOp; 7] {
    [
        virtual_call(PARCEL, "readInt", "()I", &[p(0)]),
        Op(MoveResult { dest: v(0) }),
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
    ]
}

/// Require at least 2^shift available bytes per entry (a tag or length
/// for an array item, two such words for a key and value). Shifting the
/// available bytes avoids multiplying an untrusted count.
pub(super) fn check_count(limit: i32, shift: i8) -> [SmaliOp; 7] {
    [
        Op(IfLtz {
            reg: v(0),
            offset: label("invalid"),
        }),
        Op(Const {
            dest: v(1),
            value: limit,
        }),
        Op(IfGt {
            reg1: v(0),
            reg2: v(1),
            offset: label("invalid"),
        }),
        virtual_call(PARCEL, "dataAvail", "()I", &[p(0)]),
        Op(MoveResult { dest: v(1) }),
        Op(UshrIntLit8 {
            dest: v(1),
            src: v(1),
            literal: shift,
        }),
        Op(IfGt {
            reg1: v(0),
            reg2: v(1),
            offset: label("invalid"),
        }),
    ]
}
