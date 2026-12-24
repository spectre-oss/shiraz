// SPDX-License-Identifier: GPL-3.0-only
//! A sparse array is a count followed by key/value pairs. Untyped values
//! include Parcel's type tag. Typed values use the supplied creator and
//! only a presence marker. Check the count before allocating the array.
use super::super::dex::*;
use super::PARCEL;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    SmaliClass, SmaliMethod,
    SmaliOp::{Label, Op},
};

const SPARSE: &str = "Landroid/util/SparseArray;";
const LIMIT: i32 = 65_536;
const BAD: &str = "Landroid/os/BadParcelableException;";

pub(super) fn extend(class: &mut SmaliClass, sdk: shiraz_types::android::SdkLevel) {
    class.methods.extend([write(false), read(Values::Tagged)]);
    if sdk.level() >= 29 {
        class.methods.extend([write(true), read(Values::Typed)]);
    }
    if sdk.level() >= 33 {
        class.methods.push(read(Values::Checked));
    }
}

fn write(typed: bool) -> SmaliMethod {
    let (name, signature) = if typed {
        ("writeTypedSparseArray", "(Landroid/util/SparseArray;I)V")
    } else {
        ("writeSparseArray", "(Landroid/util/SparseArray;)V")
    };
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
        virtual_call(SPARSE, "size", "()I", &[p(1)]),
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
        virtual_call(SPARSE, "keyAt", "(I)I", &[p(1), v(1)]),
        Op(MoveResult { dest: v(2) }),
        virtual_call(PARCEL, "writeInt", "(I)V", &[p(0), v(2)]),
        virtual_call(SPARSE, "valueAt", "(I)Ljava/lang/Object;", &[p(1), v(1)]),
        Op(MoveResultObject { dest: v(2) }),
    ];
    if typed {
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
    ops.extend(exception(BAD, "Invalid sparse array size"));
    implementation(name, signature, 3, ops)
}

enum Values {
    Tagged,
    Typed,
    Checked,
}

fn read(values: Values) -> SmaliMethod {
    let (name, signature, value) = match values {
        Values::Tagged => (
            "readSparseArray",
            "(Ljava/lang/ClassLoader;)Landroid/util/SparseArray;",
            virtual_call(
                PARCEL,
                "readValue",
                "(Ljava/lang/ClassLoader;)Ljava/lang/Object;",
                &[p(0), p(1)],
            ),
        ),
        Values::Typed => (
            "createTypedSparseArray",
            "(Landroid/os/Parcelable$Creator;)Landroid/util/SparseArray;",
            virtual_call(
                PARCEL,
                "readTypedObject",
                "(Landroid/os/Parcelable$Creator;)Ljava/lang/Object;",
                &[p(0), p(1)],
            ),
        ),
        Values::Checked => (
            "readSparseArray",
            "(Ljava/lang/ClassLoader;Ljava/lang/Class;)Landroid/util/SparseArray;",
            virtual_call(
                PARCEL,
                "readValue",
                "(Ljava/lang/ClassLoader;Ljava/lang/Class;)Ljava/lang/Object;",
                &[p(0), p(1), p(2)],
            ),
        ),
    };
    let mut ops = Vec::new();
    if matches!(values, Values::Checked) {
        ops.push(Op(InvokeStatic {
            registers: vec![p(2)],
            method: call(
                "Ljava/util/Objects;",
                "requireNonNull",
                "(Ljava/lang/Object;)Ljava/lang/Object;",
            ),
        }));
    }
    ops.extend([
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
        // Every key needs four bytes and every value at least one int.
        virtual_call(PARCEL, "dataAvail", "()I", &[p(0)]),
        Op(MoveResult { dest: v(1) }),
        Op(UshrIntLit8 {
            dest: v(1),
            src: v(1),
            literal: 3,
        }),
        Op(IfGt {
            reg1: v(0),
            reg2: v(1),
            offset: label("invalid"),
        }),
        Op(NewInstance {
            dest: v(1),
            class: SPARSE.into(),
        }),
        Op(InvokeDirect {
            registers: vec![v(1), v(0)],
            method: call(SPARSE, "<init>", "(I)V"),
        }),
        Label(label("next")),
        Op(IfEqz {
            reg: v(0),
            offset: label("done"),
        }),
        virtual_call(PARCEL, "readInt", "()I", &[p(0)]),
        Op(MoveResult { dest: v(2) }),
        value,
        Op(MoveResultObject { dest: v(3) }),
        virtual_call(
            SPARSE,
            "append",
            "(ILjava/lang/Object;)V",
            &[v(1), v(2), v(3)],
        ),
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
    ops.extend(exception(BAD, "Invalid sparse array size"));
    implementation(name, signature, 4, ops)
}
