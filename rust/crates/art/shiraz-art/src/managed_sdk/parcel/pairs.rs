// SPDX-License-Identifier: GPL-3.0-only
//! A count followed by key/value pairs. ArrayMap uses String keys, while
//! sparse arrays use ints. Typed values carry a presence marker, untyped
//! values carry a Parcel tag, and boolean entries store a single int.
use super::super::dex::*;
use super::{BAD, LIMIT, PARCEL};
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    SmaliClass, SmaliMethod,
    SmaliOp::{self, Label, Op},
};

const SPARSE: &str = "Landroid/util/SparseArray;";
const BOOLEAN: &str = "Landroid/util/SparseBooleanArray;";
const MAP: &str = "Landroid/util/ArrayMap;";

pub(super) fn extend(class: &mut SmaliClass, sdk: shiraz_types::android::SdkLevel) {
    for kind in [
        Pairs::Sparse,
        Pairs::Boolean,
        Pairs::TypedSparse,
        Pairs::TypedMap,
    ] {
        if !kind.typed() || sdk.level() >= 29 {
            class.methods.extend([write(kind), read(kind, false)]);
        }
    }
    if sdk.level() >= 33 {
        class.methods.push(read(Pairs::Sparse, true));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pairs {
    Sparse,
    Boolean,
    TypedSparse,
    TypedMap,
}

impl Pairs {
    fn typed(self) -> bool {
        matches!(self, Self::TypedSparse | Self::TypedMap)
    }
    fn owner(self) -> &'static str {
        match self {
            Self::Sparse | Self::TypedSparse => SPARSE,
            Self::Boolean => BOOLEAN,
            Self::TypedMap => MAP,
        }
    }
    fn suffix(self) -> &'static str {
        match self {
            Self::Sparse => "SparseArray",
            Self::Boolean => "SparseBooleanArray",
            Self::TypedSparse => "TypedSparseArray",
            Self::TypedMap => "TypedArrayMap",
        }
    }
}

fn write(kind: Pairs) -> SmaliMethod {
    let owner = kind.owner();
    let mut ops = vec![
        Op(IfNez {
            reg: p(1),
            offset: label("present"),
        }),
        Op(Const4 {
            dest: v(0),
            value: -1,
        }),
        virtual_call(PARCEL, "writeInt", "(I)V", &[p(0), v(0)]),
        Op(ReturnVoid),
        Label(label("present")),
        virtual_call(owner, "size", "()I", &[p(1)]),
        Op(MoveResult { dest: v(0) }),
        Op(IfLtz {
            reg: v(0),
            offset: label("invalid"),
        }),
        Op(Const {
            dest: v(1),
            value: LIMIT,
        }),
        Op(IfGt {
            reg1: v(0),
            reg2: v(1),
            offset: label("invalid"),
        }),
        virtual_call(PARCEL, "writeInt", "(I)V", &[p(0), v(0)]),
        Op(Const4 {
            dest: v(1),
            value: 0,
        }),
        Label(label("next")),
        Op(IfGe {
            reg1: v(1),
            reg2: v(0),
            offset: label("done"),
        }),
    ];
    if kind == Pairs::TypedMap {
        ops.extend([
            virtual_call(owner, "keyAt", "(I)Ljava/lang/Object;", &[p(1), v(1)]),
            Op(MoveResultObject { dest: v(2) }),
            Op(CheckCast {
                dest: v(2),
                class: "Ljava/lang/String;".into(),
            }),
            virtual_call(
                PARCEL,
                "writeString",
                "(Ljava/lang/String;)V",
                &[p(0), v(2)],
            ),
        ]);
    } else {
        ops.extend([
            virtual_call(owner, "keyAt", "(I)I", &[p(1), v(1)]),
            Op(MoveResult { dest: v(2) }),
            virtual_call(PARCEL, "writeInt", "(I)V", &[p(0), v(2)]),
        ]);
    }
    if kind == Pairs::Boolean {
        ops.extend([
            virtual_call(owner, "valueAt", "(I)Z", &[p(1), v(1)]),
            Op(MoveResult { dest: v(2) }),
            virtual_call(PARCEL, "writeBoolean", "(Z)V", &[p(0), v(2)]),
        ]);
    } else {
        ops.extend([
            virtual_call(owner, "valueAt", "(I)Ljava/lang/Object;", &[p(1), v(1)]),
            Op(MoveResultObject { dest: v(2) }),
        ]);
        if kind.typed() {
            ops.extend([
                Op(CheckCast {
                    dest: v(2),
                    class: "Landroid/os/Parcelable;".into(),
                }),
                virtual_call(
                    PARCEL,
                    "writeTypedObject",
                    "(Landroid/os/Parcelable;I)V",
                    &[p(0), v(2), p(2)],
                ),
            ]);
        } else {
            ops.push(virtual_call(
                PARCEL,
                "writeValue",
                "(Ljava/lang/Object;)V",
                &[p(0), v(2)],
            ));
        }
    }
    ops.extend([
        Op(AddIntLit8 {
            dest: v(1),
            src: v(1),
            literal: 1,
        }),
        Op(Goto {
            offset: label("next"),
        }),
        Label(label("done")),
        Op(ReturnVoid),
        Label(label("invalid")),
    ]);
    ops.extend(exception(BAD, "Invalid key/value count"));
    let flags = if kind.typed() { "I" } else { "" };
    implementation(
        &format!("write{}", kind.suffix()),
        &format!("({owner}{flags})V"),
        3,
        ops,
    )
}

fn read(kind: Pairs, checked: bool) -> SmaliMethod {
    let owner = kind.owner();
    let mut ops = Vec::new();
    if checked {
        ops.push(super::require_class(2));
    }
    ops.extend(super::nullable_count());
    ops.extend(super::check_count(LIMIT, 3));
    ops.extend([
        Op(NewInstance {
            dest: v(1),
            class: owner.into(),
        }),
        Op(InvokeDirect {
            registers: vec![v(1), v(0)],
            method: call(owner, "<init>", "(I)V"),
        }),
        Label(label("next")),
        Op(IfEqz {
            reg: v(0),
            offset: label("done"),
        }),
    ]);
    if kind == Pairs::TypedMap {
        ops.extend([
            virtual_call(PARCEL, "readString", "()Ljava/lang/String;", &[p(0)]),
            Op(MoveResultObject { dest: v(2) }),
        ]);
    } else {
        ops.extend([
            virtual_call(PARCEL, "readInt", "()I", &[p(0)]),
            Op(MoveResult { dest: v(2) }),
        ]);
    }
    let params = read_item(&mut ops, kind, checked);
    let insert = match kind {
        Pairs::TypedMap => (
            "put",
            "(Ljava/lang/Object;Ljava/lang/Object;)Ljava/lang/Object;",
        ),
        Pairs::Boolean => ("append", "(IZ)V"),
        _ => ("append", "(ILjava/lang/Object;)V"),
    };
    ops.extend([
        virtual_call(owner, insert.0, insert.1, &[v(1), v(2), v(3)]),
        Op(AddIntLit8 {
            dest: v(0),
            src: v(0),
            literal: -1,
        }),
        Op(Goto {
            offset: label("next"),
        }),
        Label(label("done")),
        Op(ReturnObject { src: v(1) }),
        Label(label("invalid")),
    ]);
    ops.extend(exception(BAD, "Invalid key/value count"));
    let prefix = if kind.typed() { "create" } else { "read" };
    implementation(
        &format!("{prefix}{}", kind.suffix()),
        &format!("({params}){owner}"),
        4,
        ops,
    )
}

fn read_item(ops: &mut Vec<SmaliOp>, kind: Pairs, checked: bool) -> &'static str {
    if kind == Pairs::Boolean {
        ops.extend([
            virtual_call(PARCEL, "readBoolean", "()Z", &[p(0)]),
            Op(MoveResult { dest: v(3) }),
        ]);
        return "";
    }
    if kind.typed() {
        ops.extend([
            virtual_call(
                PARCEL,
                "readTypedObject",
                "(Landroid/os/Parcelable$Creator;)Ljava/lang/Object;",
                &[p(0), p(1)],
            ),
            Op(MoveResultObject { dest: v(3) }),
        ]);
        return "Landroid/os/Parcelable$Creator;";
    }
    ops.extend([
        super::read_value(checked),
        Op(MoveResultObject { dest: v(3) }),
    ]);
    if checked {
        "Ljava/lang/ClassLoader;Ljava/lang/Class;"
    } else {
        "Ljava/lang/ClassLoader;"
    }
}
