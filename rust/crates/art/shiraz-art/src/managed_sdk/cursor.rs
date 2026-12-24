// SPDX-License-Identifier: GPL-3.0-only
//! Android's MatrixCursor is an AbstractCursor. ART checks this relationship
//! when verifying callers, even before a query returns a cursor.
use super::dex::{call, member};
use smali::smali_ops::DexOp::*;
use smali::types::{ObjectIdentifier, SmaliClass, SmaliOp::Op};

const BASE: &str = "Landroid/database/AbstractCursor;";
pub(super) const MATRIX: &str = "Landroid/database/MatrixCursor;";
pub(super) const SQLITE: &str = "Landroid/database/sqlite/SQLiteCursor;";

pub(super) fn extend(class: &mut SmaliClass) {
    if class.name.as_jni_type() == MATRIX {
        class.super_class = ObjectIdentifier::from_jni_type(BASE);
        // Keep the row store, row observers and typed conversions. Inherit
        // final movement methods and use a single position for all queries.
        class
            .fields
            .retain(|f| !matches!(f.name.as_str(), "position" | "closed"));
        class.methods.retain(|m| {
            !matches!(
                m.name.as_str(),
                "move"
                    | "moveToFirst"
                    | "moveToLast"
                    | "moveToNext"
                    | "moveToPrevious"
                    | "moveToPosition"
                    | "isFirst"
                    | "isLast"
                    | "isBeforeFirst"
                    | "isAfterLast"
            )
        });
    }
    for method in &mut class.methods {
        for op in &mut method.ops {
            match op {
                Op(InvokeDirect { method: target, .. })
                    if method.constructor
                        && *target == call("Ljava/lang/Object;", "<init>", "()V") =>
                {
                    target.class = BASE.to_owned();
                }
                // SQLiteCursor also resets the position on requery.
                Op(IGet { field, .. } | IPut { field, .. })
                    if matches!(field.class.as_str(), MATRIX | SQLITE)
                        && field.name == "position" =>
                {
                    *field = member(BASE, "mPos", "I");
                }
                Op(IGetBoolean { field, .. } | IPutBoolean { field, .. })
                    if field.class == MATRIX && field.name == "closed" =>
                {
                    *field = member(BASE, "mClosed", "Z");
                }
                _ => {}
            }
        }
    }
}
