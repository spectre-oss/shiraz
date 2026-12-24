// SPDX-License-Identifier: GPL-3.0-only
//! A typed array and an erased reader for framework Parcelable.Creator
//! implementations. The reader invokes one trusted method with the Parcel.
use super::super::dex::*;
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, ObjectIdentifier, SmaliClass,
    SmaliOp::{self, Op},
};

const INTERFACE: &str = "Landroid/os/Parcelable$Creator;";
const OBJECT: &str = "Ljava/lang/Object;";

pub(in super::super) fn install(
    class: &mut SmaliClass,
    field_name: &str,
    creator: &str,
) -> Result<()> {
    let owner = class.name.as_jni_type();
    let mut definition = field(field_name, INTERFACE, Modifier::Public);
    definition
        .modifiers
        .extend([Modifier::Static, Modifier::Final]);
    class.fields.push(definition);
    if !class.methods.iter().any(|m| m.name == "<clinit>") {
        let mut init = implementation("<clinit>", "()V", 1, vec![Op(ReturnVoid)]);
        init.constructor = true;
        init.modifiers = vec![Modifier::Static, Modifier::Constructor];
        class.methods.push(init);
    }
    let init = method(class, "<clinit>", "()V")?;
    init.locals = init.locals.max(1);
    let [allocate, init_object] = construct(v(0), creator, "()V", &[]);
    init.ops.splice(
        0..0,
        [
            allocate,
            init_object,
            Op(SPutObject {
                src: v(0),
                field: member(&owner, field_name, INTERFACE),
            }),
        ],
    );
    Ok(())
}

pub(in super::super) fn implementation_for(name: &str, item: &str, read: SmaliOp) -> SmaliClass {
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
            read,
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
                class: format!("[{item}"),
            }),
            Op(ReturnObject { src: v(0) }),
        ],
    );
    SmaliClass {
        name: ObjectIdentifier::from_jni_type(name),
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
