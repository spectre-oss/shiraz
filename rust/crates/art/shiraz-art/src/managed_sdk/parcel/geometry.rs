// SPDX-License-Identifier: GPL-3.0-only
//! Geometry parcelables serialize their coordinates in constructor order.
//! Use the same read path for CREATOR and for filling an existing object.
use super::super::dex::*;
use super::PARCEL;
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{SmaliClass, SmaliOp::Op};

const RECT: &str = "Landroid/graphics/Rect;";
const RECT_F: &str = "Landroid/graphics/RectF;";
const POINT_F: &str = "Landroid/graphics/PointF;";
const RECT_FIELDS: &[&str] = &["left", "top", "right", "bottom"];

pub(in super::super) const CLASSES: [&str; 6] = [
    RECT,
    RECT_F,
    POINT_F,
    "Landroid/graphics/Rect$1;",
    "Landroid/graphics/RectF$1;",
    "Landroid/graphics/PointF$1;",
];

pub(in super::super) fn extend(class: &mut SmaliClass) -> Result<()> {
    let name = class.name.as_jni_type();
    if let Some(base) = name.strip_suffix("$1;") {
        let owner = format!("{base};");
        return replace(
            class,
            implementation(
                "createFromParcel",
                &format!("(Landroid/os/Parcel;){owner}"),
                1,
                vec![
                    Op(NewInstance {
                        dest: v(0),
                        class: owner.clone(),
                    }),
                    Op(InvokeDirect {
                        registers: vec![v(0)],
                        method: call(&owner, "<init>", "()V"),
                    }),
                    virtual_call(
                        &owner,
                        "readFromParcel",
                        "(Landroid/os/Parcel;)V",
                        &[v(0), p(1)],
                    ),
                    Op(ReturnObject { src: v(0) }),
                ],
            ),
        );
    }
    let (fields, primitive, kind) = match name.as_str() {
        RECT => (RECT_FIELDS, "I", "Int"),
        RECT_F => (RECT_FIELDS, "F", "Float"),
        POINT_F => (&["x", "y"][..], "F", "Float"),
        _ => {
            return Err(super::super::dex_error(format!(
                "unknown geometry class {name}"
            )));
        }
    };
    let mut write = Vec::new();
    let mut read = Vec::new();
    for &coordinate in fields {
        let field = member(&name, coordinate, primitive);
        write.extend([
            Op(IGet {
                dest: v(0),
                object: p(0),
                field: field.clone(),
            }),
            virtual_call(
                PARCEL,
                &format!("write{kind}"),
                &format!("({primitive})V"),
                &[p(1), v(0)],
            ),
        ]);
        read.extend([
            virtual_call(
                PARCEL,
                &format!("read{kind}"),
                &format!("(){primitive}"),
                &[p(1)],
            ),
            Op(MoveResult { dest: v(0) }),
            Op(IPut {
                src: v(0),
                object: p(0),
                field,
            }),
        ]);
    }
    write.push(Op(ReturnVoid));
    read.push(Op(ReturnVoid));
    replace(
        class,
        implementation("writeToParcel", "(Landroid/os/Parcel;I)V", 1, write),
    )?;
    replace(
        class,
        implementation("readFromParcel", "(Landroid/os/Parcel;)V", 1, read),
    )
}
