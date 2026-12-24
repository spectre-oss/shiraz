// SPDX-License-Identifier: GPL-3.0-only
//! Parcel.STRING_CREATOR reads a String without a Parcelable presence
//! marker. Callers invoke it through the erased Parcelable.Creator type.
use super::super::dex::*;
use super::PARCEL;
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{Modifier, ObjectIdentifier, SmaliClass, SmaliOp::Op};

const INTERFACE: &str = "Landroid/os/Parcelable$Creator;";
const OWNER: &str = "Landroid/os/ShirazStringCreator;";
const OBJECT: &str = "Ljava/lang/Object;";

pub(super) fn extend(class: &mut SmaliClass) -> Result<()> {
    let mut creator = field("STRING_CREATOR", INTERFACE, Modifier::Public);
    creator
        .modifiers
        .extend([Modifier::Static, Modifier::Final]);
    class.fields.push(creator);
    let init = method(class, "<clinit>", "()V")?;
    init.locals = init.locals.max(1);
    init.ops.splice(
        0..0,
        [
            Op(NewInstance {
                dest: v(0),
                class: OWNER.into(),
            }),
            Op(InvokeDirect {
                registers: vec![v(0)],
                method: call(OWNER, "<init>", "()V"),
            }),
            Op(SPutObject {
                src: v(0),
                field: member(PARCEL, "STRING_CREATOR", INTERFACE),
            }),
        ],
    );
    Ok(())
}

pub(in super::super) fn creator() -> SmaliClass {
    let mut init = implementation(
        "<init>",
        "()V",
        0,
        vec![
            Op(InvokeDirect {
                registers: vec![p(0)],
                method: call(OBJECT, "<init>", "()V"),
            }),
            Op(ReturnVoid),
        ],
    );
    init.modifiers.push(Modifier::Constructor);
    let read = implementation(
        "createFromParcel",
        "(Landroid/os/Parcel;)Ljava/lang/Object;",
        1,
        vec![
            virtual_call(PARCEL, "readString", "()Ljava/lang/String;", &[p(1)]),
            Op(MoveResultObject { dest: v(0) }),
            Op(ReturnObject { src: v(0) }),
        ],
    );
    let array = implementation(
        "newArray",
        "(I)[Ljava/lang/Object;",
        1,
        vec![
            Op(NewArray {
                dest: v(0),
                size_reg: p(1),
                class: "[Ljava/lang/String;".into(),
            }),
            Op(ReturnObject { src: v(0) }),
        ],
    );
    SmaliClass {
        name: ObjectIdentifier::from_jni_type(OWNER),
        modifiers: vec![Modifier::Final],
        super_class: ObjectIdentifier::from_jni_type(OBJECT),
        implements: vec![ObjectIdentifier::from_jni_type(INTERFACE)],
        source: None,
        file_path: None,
        annotations: Vec::new(),
        fields: Vec::new(),
        methods: vec![init, read, array],
    }
}
