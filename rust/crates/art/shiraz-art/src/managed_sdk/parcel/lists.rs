// SPDX-License-Identifier: GPL-3.0-only
//! Fill the caller's List in place. Replace existing entries before growing
//! or shrinking, so a fixed-size list also works for an equal-length result.
use super::super::dex::*;
use super::{BAD, PARCEL};
use smali::smali_ops::{DexOp::*, SmaliRegister, p, v};
use smali::types::{
    SmaliClass, SmaliMethod,
    SmaliOp::{self, Label, Op},
};

const LIST: &str = "Ljava/util/List;";
const ARRAY_LIST: &str = "Ljava/util/ArrayList;";

pub(super) fn extend(class: &mut SmaliClass, sdk: shiraz_types::android::SdkLevel) {
    class.methods.push(read(Items::Strings));
    if sdk.level() >= 29 {
        class.methods.push(read(Items::Parcelables));
    }
    if sdk.level() >= 33 {
        class.methods.extend([
            read(Items::CheckedParcelables),
            read(Items::CheckedValues),
            array_list(),
        ]);
    }
}

#[derive(Clone, Copy)]
enum Items {
    Strings,
    Parcelables,
    CheckedParcelables,
    CheckedValues,
}

fn list(name: &str, descriptor: &str, registers: &[SmaliRegister]) -> SmaliOp {
    Op(InvokeInterface {
        registers: registers.to_vec(),
        method: call(LIST, name, descriptor),
    })
}

fn read(kind: Items) -> SmaliMethod {
    let (name, sig, item) = match kind {
        Items::Strings => (
            "readStringList",
            "(Ljava/util/List;)V",
            virtual_call(PARCEL, "readString", "()Ljava/lang/String;", &[p(0)]),
        ),
        Items::Parcelables => (
            "readParcelableList",
            "(Ljava/util/List;Ljava/lang/ClassLoader;)Ljava/util/List;",
            virtual_call(
                PARCEL,
                "readParcelable",
                "(Ljava/lang/ClassLoader;)Landroid/os/Parcelable;",
                &[p(0), p(2)],
            ),
        ),
        Items::CheckedParcelables => (
            "readParcelableList",
            "(Ljava/util/List;Ljava/lang/ClassLoader;Ljava/lang/Class;)Ljava/util/List;",
            virtual_call(
                PARCEL,
                "readParcelable",
                "(Ljava/lang/ClassLoader;Ljava/lang/Class;)Ljava/lang/Object;",
                &[p(0), p(2), p(3)],
            ),
        ),
        Items::CheckedValues => (
            "readList",
            "(Ljava/util/List;Ljava/lang/ClassLoader;Ljava/lang/Class;)V",
            virtual_call(
                PARCEL,
                "readValue",
                "(Ljava/lang/ClassLoader;Ljava/lang/Class;)Ljava/lang/Object;",
                &[p(0), p(2), p(3)],
            ),
        ),
    };
    let mut ops = Vec::new();
    if matches!(kind, Items::CheckedValues | Items::CheckedParcelables) {
        ops.push(super::require_class(3));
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
        list("clear", "()V", &[p(1)]),
        Op(Goto {
            offset: label("done"),
        }),
        Label(label("present")),
    ]);
    ops.extend(super::check_count(super::LIMIT, 2));
    ops.extend([
        list("size", "()I", &[p(1)]),
        Op(MoveResult { dest: v(1) }),
        Op(Const4 {
            dest: v(2),
            value: 0,
        }),
        Label(label("item")),
        Op(IfGe {
            reg1: v(2),
            reg2: v(0),
            offset: label("trim"),
        }),
        item,
        Op(MoveResultObject { dest: v(3) }),
        Op(IfGe {
            reg1: v(2),
            reg2: v(1),
            offset: label("add"),
        }),
        list(
            "set",
            "(ILjava/lang/Object;)Ljava/lang/Object;",
            &[p(1), v(2), v(3)],
        ),
        Op(Goto {
            offset: label("advance"),
        }),
        Label(label("add")),
        list("add", "(Ljava/lang/Object;)Z", &[p(1), v(3)]),
        Label(label("advance")),
        Op(AddIntLit8 {
            dest: v(2),
            src: v(2),
            literal: 1,
        }),
        Op(Goto {
            offset: label("item"),
        }),
        Label(label("trim")),
        Op(IfLe {
            reg1: v(1),
            reg2: v(0),
            offset: label("done"),
        }),
        Op(AddIntLit8 {
            dest: v(1),
            src: v(1),
            literal: -1,
        }),
        list("remove", "(I)Ljava/lang/Object;", &[p(1), v(1)]),
        Op(Goto {
            offset: label("trim"),
        }),
        Label(label("done")),
    ]);
    ops.push(if matches!(kind, Items::Strings | Items::CheckedValues) {
        Op(ReturnVoid)
    } else {
        Op(ReturnObject { src: p(1) })
    });
    ops.push(Label(label("invalid")));
    ops.extend(exception(BAD, "Invalid Parcel list length"));
    implementation(name, sig, 4, ops)
}

fn array_list() -> SmaliMethod {
    let mut ops = vec![super::require_class(2)];
    ops.extend(super::nullable_count());
    ops.extend(super::check_count(super::LIMIT, 2));
    ops.extend([
        Op(NewInstance {
            dest: v(1),
            class: ARRAY_LIST.into(),
        }),
        Op(InvokeDirect {
            registers: vec![v(1), v(0)],
            method: call(ARRAY_LIST, "<init>", "(I)V"),
        }),
        Label(label("next")),
        Op(IfEqz {
            reg: v(0),
            offset: label("done"),
        }),
        super::read_value(true),
        Op(MoveResultObject { dest: v(2) }),
        virtual_call(ARRAY_LIST, "add", "(Ljava/lang/Object;)Z", &[v(1), v(2)]),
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
    ops.extend(exception(BAD, "Invalid Parcel list length"));
    implementation(
        "readArrayList",
        "(Ljava/lang/ClassLoader;Ljava/lang/Class;)Ljava/util/ArrayList;",
        3,
        ops,
    )
}
