// SPDX-License-Identifier: GPL-3.0-only
//! A Parcelable creator is represented by the Parcelable class name.
//! Check the type before class initialization or any access to CREATOR.
use super::super::dex::*;
use super::{BAD, PARCEL};
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    CatchDirective, SmaliClass, SmaliMethod,
    SmaliOp::{self, Label, Op},
    TryRange,
};

const CLASS: &str = "Ljava/lang/Class;";
const CREATOR: &str = "Landroid/os/Parcelable$Creator;";
const PARCELABLE: &str = "Landroid/os/Parcelable;";
const FIELD: &str = "Ljava/lang/reflect/Field;";
const MODIFIER: &str = "Ljava/lang/reflect/Modifier;";

pub(super) fn extend(class: &mut SmaliClass, sdk: shiraz_types::android::SdkLevel) {
    if sdk.level() >= 30 {
        class.methods.extend([write(), read(false)]);
    }
    if sdk.level() >= 33 {
        class.methods.push(read(true));
    }
}

fn write() -> SmaliMethod {
    implementation(
        "writeParcelableCreator",
        "(Landroid/os/Parcelable;)V",
        1,
        vec![
            virtual_call(
                "Ljava/lang/Object;",
                "getClass",
                "()Ljava/lang/Class;",
                &[p(1)],
            ),
            Op(MoveResultObject { dest: v(0) }),
            virtual_call(CLASS, "getName", "()Ljava/lang/String;", &[v(0)]),
            Op(MoveResultObject { dest: v(0) }),
            virtual_call(
                PARCEL,
                "writeString",
                "(Ljava/lang/String;)V",
                &[p(0), v(0)],
            ),
            Op(ReturnVoid),
        ],
    )
}

fn read(checked: bool) -> SmaliMethod {
    let mut ops = Vec::new();
    if checked {
        ops.push(super::require_class(2));
    }
    ops.extend([
        virtual_call(PARCEL, "readString", "()Ljava/lang/String;", &[p(0)]),
        Op(MoveResultObject { dest: v(0) }),
        Op(IfNez {
            reg: v(0),
            offset: label("resolve"),
        }),
        Op(Const4 {
            dest: v(0),
            value: 0,
        }),
        Op(ReturnObject { src: v(0) }),
        Label(label("resolve")),
        Op(MoveObject {
            dest: v(1),
            src: p(1),
        }),
        Op(IfNez {
            reg: v(1),
            offset: label("lookup"),
        }),
        Op(ConstClass {
            dest: v(1),
            class: PARCEL.into(),
        }),
        virtual_call(
            CLASS,
            "getClassLoader",
            "()Ljava/lang/ClassLoader;",
            &[v(1)],
        ),
        Op(MoveResultObject { dest: v(1) }),
        Label(label("lookup")),
        Op(Const4 {
            dest: v(2),
            value: 0,
        }),
        Op(InvokeStatic {
            registers: vec![v(0), v(2), v(1)],
            method: call(
                CLASS,
                "forName",
                "(Ljava/lang/String;ZLjava/lang/ClassLoader;)Ljava/lang/Class;",
            ),
        }),
        Op(MoveResultObject { dest: v(0) }),
        Op(ConstClass {
            dest: v(1),
            class: PARCELABLE.into(),
        }),
        virtual_call(
            CLASS,
            "isAssignableFrom",
            "(Ljava/lang/Class;)Z",
            &[v(1), v(0)],
        ),
        Op(MoveResult { dest: v(1) }),
        Op(IfEqz {
            reg: v(1),
            offset: label("invalid"),
        }),
    ]);
    if checked {
        ops.extend([
            virtual_call(
                CLASS,
                "isAssignableFrom",
                "(Ljava/lang/Class;)Z",
                &[p(2), v(0)],
            ),
            Op(MoveResult { dest: v(1) }),
            Op(IfEqz {
                reg: v(1),
                offset: label("invalid"),
            }),
        ]);
    }
    ops.extend([
        Op(ConstString {
            dest: v(1),
            value: "CREATOR".into(),
        }),
        virtual_call(
            CLASS,
            "getField",
            "(Ljava/lang/String;)Ljava/lang/reflect/Field;",
            &[v(0), v(1)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        virtual_call(FIELD, "getModifiers", "()I", &[v(0)]),
        Op(MoveResult { dest: v(1) }),
        Op(InvokeStatic {
            registers: vec![v(1)],
            method: call(MODIFIER, "isStatic", "(I)Z"),
        }),
        Op(MoveResult { dest: v(1) }),
        Op(IfEqz {
            reg: v(1),
            offset: label("invalid"),
        }),
        virtual_call(FIELD, "getType", "()Ljava/lang/Class;", &[v(0)]),
        Op(MoveResultObject { dest: v(1) }),
        Op(ConstClass {
            dest: v(2),
            class: CREATOR.into(),
        }),
        virtual_call(
            CLASS,
            "isAssignableFrom",
            "(Ljava/lang/Class;)Z",
            &[v(2), v(1)],
        ),
        Op(MoveResult { dest: v(1) }),
        Op(IfEqz {
            reg: v(1),
            offset: label("invalid"),
        }),
        // getField only resolves public fields. The enclosing widget or
        // nested saved state class can itself be nonpublic.
        virtual_call(FIELD, "getDeclaringClass", "()Ljava/lang/Class;", &[v(0)]),
        Op(MoveResultObject { dest: v(1) }),
        virtual_call(CLASS, "getModifiers", "()I", &[v(1)]),
        Op(MoveResult { dest: v(1) }),
        Op(InvokeStatic {
            registers: vec![v(1)],
            method: call(MODIFIER, "isPublic", "(I)Z"),
        }),
        Op(MoveResult { dest: v(1) }),
        Op(IfNez {
            reg: v(1),
            offset: label("get"),
        }),
        Op(Const4 {
            dest: v(1),
            value: 1,
        }),
        virtual_call(FIELD, "setAccessible", "(Z)V", &[v(0), v(1)]),
        Label(label("get")),
        Op(Const4 {
            dest: v(1),
            value: 0,
        }),
        virtual_call(
            FIELD,
            "get",
            "(Ljava/lang/Object;)Ljava/lang/Object;",
            &[v(0), v(1)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        Label(label("resolved")),
        Op(IfEqz {
            reg: v(0),
            offset: label("invalid"),
        }),
        Op(CheckCast {
            dest: v(0),
            class: CREATOR.into(),
        }),
        Op(ReturnObject { src: v(0) }),
        Label(label("failed")),
        Op(MoveException { dest: v(0) }),
        Label(label("invalid")),
    ]);
    ops.extend(exception(BAD, "Invalid or incompatible Parcelable creator"));
    ops.push(SmaliOp::Catch(CatchDirective::Catch {
        exception: "Ljava/lang/ReflectiveOperationException;".into(),
        try_range: TryRange {
            start: label("resolve"),
            end: label("resolved"),
        },
        handler: label("failed"),
    }));
    let sig = if checked {
        "(Ljava/lang/ClassLoader;Ljava/lang/Class;)Landroid/os/Parcelable$Creator;"
    } else {
        "(Ljava/lang/ClassLoader;)Landroid/os/Parcelable$Creator;"
    };
    implementation("readParcelableCreator", sig, 3, ops)
}
