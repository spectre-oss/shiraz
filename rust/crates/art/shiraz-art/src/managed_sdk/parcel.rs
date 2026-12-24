// SPDX-License-Identifier: GPL-3.0-only
//! Parcel.writeBundle and Bundle.writeToParcel share a payload. A null
//! Bundle has the sentinel -1. Zero is a valid, empty Bundle. Keep the
//! framework's bounded BundleParcel decoder and the separate presence marker
//! protocol for writeTypedObject/readTypedObject.
use super::dex::*;
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    SmaliClass,
    SmaliOp::{self, Op},
};

mod arrays;
mod count;
pub(super) mod creator;
mod creators;
pub(super) mod geometry;
mod lists;
mod pairs;
pub(super) mod persistable;
pub(super) mod strings;
use count::{check_count, nullable_count, read_value, require_class};

const LIMIT: i32 = 65_536;
const BAD: &str = "Landroid/os/BadParcelableException;";
pub(super) const PARCEL: &str = "Landroid/os/Parcel;";
const BUNDLE: &str = "Landroid/os/Bundle;";

pub(super) fn extend(class: &mut SmaliClass, sdk: shiraz_types::android::SdkLevel) -> Result<()> {
    dimensions(class);
    pairs::extend(class, sdk);
    arrays::extend(class, sdk);
    lists::extend(class, sdk);
    creators::extend(class, sdk);
    persistable::extend(class);
    strings::extend(class)?;
    replace(
        class,
        implementation(
            "writeBundle",
            "(Landroid/os/Bundle;)V",
            1,
            vec![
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
                SmaliOp::Label(label("present")),
                Op(Const4 {
                    dest: v(0),
                    value: 0,
                }),
                virtual_call(
                    BUNDLE,
                    "writeToParcel",
                    "(Landroid/os/Parcel;I)V",
                    &[p(1), p(0), v(0)],
                ),
                Op(ReturnVoid),
            ],
        ),
    )?;
    replace(
        class,
        implementation(
            "readBundle",
            "(Ljava/lang/ClassLoader;)Landroid/os/Bundle;",
            3,
            vec![
                virtual_call(PARCEL, "dataPosition", "()I", &[p(0)]),
                Op(MoveResult { dest: v(0) }),
                virtual_call(PARCEL, "readInt", "()I", &[p(0)]),
                Op(MoveResult { dest: v(1) }),
                Op(Const4 {
                    dest: v(2),
                    value: -1,
                }),
                Op(IfNe {
                    reg1: v(1),
                    reg2: v(2),
                    offset: label("present"),
                }),
                Op(Const4 {
                    dest: v(0),
                    value: 0,
                }),
                Op(ReturnObject { src: v(0) }),
                SmaliOp::Label(label("present")),
                virtual_call(PARCEL, "setDataPosition", "(I)V", &[p(0), v(0)]),
                Op(InvokeStatic {
                    registers: vec![p(0), p(1)],
                    method: call(
                        "Landroid/os/BundleParcel;",
                        "read",
                        "(Landroid/os/Parcel;Ljava/lang/ClassLoader;)Landroid/os/Bundle;",
                    ),
                }),
                Op(MoveResultObject { dest: v(0) }),
                Op(ReturnObject { src: v(0) }),
            ],
        ),
    )
}

/// Size and SizeF are two adjacent values. No type or presence tags are
/// present unless the caller explicitly uses Parcel.writeValue.
fn dimensions(class: &mut SmaliClass) {
    for (name, primitive, kind) in [("Size", "I", "Int"), ("SizeF", "F", "Float")] {
        let ty = format!("Landroid/util/{name};");
        let mut write = Vec::new();
        let mut read = vec![Op(NewInstance {
            dest: v(0),
            class: ty.clone(),
        })];
        for (reg, getter) in [(v(1), "getWidth"), (v(2), "getHeight")] {
            write.extend([
                virtual_call(&ty, getter, &format!("(){primitive}"), &[p(1)]),
                Op(MoveResult { dest: v(0) }),
                virtual_call(
                    PARCEL,
                    &format!("write{kind}"),
                    &format!("({primitive})V"),
                    &[p(0), v(0)],
                ),
            ]);
            read.extend([
                virtual_call(
                    PARCEL,
                    &format!("read{kind}"),
                    &format!("(){primitive}"),
                    &[p(0)],
                ),
                Op(MoveResult { dest: reg }),
            ]);
        }
        write.push(Op(ReturnVoid));
        read.extend([
            Op(InvokeDirect {
                registers: vec![v(0), v(1), v(2)],
                method: call(&ty, "<init>", &format!("({primitive}{primitive})V")),
            }),
            Op(ReturnObject { src: v(0) }),
        ]);
        class.methods.push(implementation(
            &format!("write{name}"),
            &format!("({ty})V"),
            1,
            write,
        ));
        class.methods.push(implementation(
            &format!("read{name}"),
            &format!("(){ty}"),
            3,
            read,
        ));
    }
}
