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

pub(super) const PARCEL: &str = "Landroid/os/Parcel;";
const BUNDLE: &str = "Landroid/os/Bundle;";

pub(super) fn extend(class: &mut SmaliClass) -> Result<()> {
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
