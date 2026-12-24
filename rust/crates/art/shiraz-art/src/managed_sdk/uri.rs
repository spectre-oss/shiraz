// SPDX-License-Identifier: GPL-3.0-only
//! A fresh Uri.Builder represents an empty, hierarchical URI. Only an
//! explicit opaque part needs a scheme. Clearing a query also switches
//! the builder back to hierarchical mode.
use super::dex::*;
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{SmaliClass, SmaliOp::Op};

pub(super) const BUILDER: &str = "Landroid/net/Uri$Builder;";

pub(super) fn extend(class: &mut SmaliClass) -> Result<()> {
    replace(
        class,
        implementation(
            "<init>",
            "()V",
            1,
            vec![
                Op(InvokeDirect {
                    registers: vec![p(0)],
                    method: call("Ljava/lang/Object;", "<init>", "()V"),
                }),
                Op(Const4 {
                    dest: v(0),
                    value: 1,
                }),
                Op(IPutBoolean {
                    src: v(0),
                    object: p(0),
                    field: member(BUILDER, "hierarchical", "Z"),
                }),
                Op(ReturnVoid),
            ],
        ),
    )?;
    replace(
        class,
        implementation(
            "clearQuery",
            "()Landroid/net/Uri$Builder;",
            1,
            vec![
                Op(Const4 {
                    dest: v(0),
                    value: 0,
                }),
                virtual_call(
                    BUILDER,
                    "encodedQuery",
                    "(Ljava/lang/String;)Landroid/net/Uri$Builder;",
                    &[p(0), v(0)],
                ),
                Op(ReturnObject { src: p(0) }),
            ],
        ),
    )
}

pub(super) const CONTENT: &str = "Landroid/content/ContentUris;";
const URI: &str = "Landroid/net/Uri;";
const APPEND: &str = "(Landroid/net/Uri$Builder;J)Landroid/net/Uri$Builder;";
const PATH: &str = "(Ljava/lang/String;)Landroid/net/Uri$Builder;";

/// Work on path segments only. The query and fragment belong after the
/// appended ID, including when the base path contains escaped slashes.
pub(super) fn content(class: &mut SmaliClass, sdk: shiraz_types::android::SdkLevel) -> Result<()> {
    use smali::types::Modifier;
    let mut append = implementation(
        "appendId",
        APPEND,
        1,
        vec![
            Op(InvokeStatic {
                registers: vec![p(1), p(2)],
                method: call("Ljava/lang/Long;", "toString", "(J)Ljava/lang/String;"),
            }),
            Op(MoveResultObject { dest: v(0) }),
            virtual_call(BUILDER, "appendEncodedPath", PATH, &[p(0), v(0)]),
            Op(ReturnObject { src: p(0) }),
        ],
    );
    append.modifiers.push(Modifier::Static);
    class.methods.push(append);
    replace(
        class,
        implementation(
            "withAppendedId",
            "(Landroid/net/Uri;J)Landroid/net/Uri;",
            1,
            vec![
                virtual_call(URI, "buildUpon", "()Landroid/net/Uri$Builder;", &[p(0)]),
                Op(MoveResultObject { dest: v(0) }),
                Op(InvokeStatic {
                    registers: vec![v(0), p(1), p(2)],
                    method: call(CONTENT, "appendId", APPEND),
                }),
                virtual_call(BUILDER, "build", "()Landroid/net/Uri;", &[v(0)]),
                Op(MoveResultObject { dest: v(0) }),
                Op(ReturnObject { src: v(0) }),
            ],
        ),
    )?;
    if sdk.level() >= 29 {
        use smali::types::SmaliOp::Label;
        let mut ops = vec![
            virtual_call(URI, "getLastPathSegment", "()Ljava/lang/String;", &[p(0)]),
            Op(MoveResultObject { dest: v(0) }),
            Op(IfNez {
                reg: v(0),
                offset: label("has_id"),
            }),
        ];
        ops.extend(exception(
            "Ljava/lang/IllegalArgumentException;",
            "Missing content URI ID",
        ));
        ops.extend([
            Label(label("has_id")),
            Op(InvokeStatic {
                registers: vec![v(0)],
                method: call("Ljava/lang/Long;", "parseLong", "(Ljava/lang/String;)J"),
            }),
            virtual_call(URI, "buildUpon", "()Landroid/net/Uri$Builder;", &[p(0)]),
            Op(MoveResultObject { dest: v(0) }),
            Op(Const4 {
                dest: v(1),
                value: 0,
            }),
            virtual_call(BUILDER, "path", PATH, &[v(0), v(1)]),
            virtual_call(URI, "getPathSegments", "()Ljava/util/List;", &[p(0)]),
            Op(MoveResultObject { dest: v(1) }),
            Op(InvokeInterface {
                registers: vec![v(1)],
                method: call("Ljava/util/List;", "size", "()I"),
            }),
            Op(MoveResult { dest: v(2) }),
            Op(AddIntLit8 {
                dest: v(2),
                src: v(2),
                literal: -1,
            }),
            Op(Const4 {
                dest: v(3),
                value: 0,
            }),
            Label(label("segment")),
            Op(IfGe {
                reg1: v(3),
                reg2: v(2),
                offset: label("done"),
            }),
            Op(InvokeInterface {
                registers: vec![v(1), v(3)],
                method: call("Ljava/util/List;", "get", "(I)Ljava/lang/Object;"),
            }),
            Op(MoveResultObject { dest: v(4) }),
            Op(CheckCast {
                dest: v(4),
                class: "Ljava/lang/String;".into(),
            }),
            virtual_call(BUILDER, "appendPath", PATH, &[v(0), v(4)]),
            Op(AddIntLit8 {
                dest: v(3),
                src: v(3),
                literal: 1,
            }),
            Op(Goto {
                offset: label("segment"),
            }),
            Label(label("done")),
            virtual_call(BUILDER, "build", "()Landroid/net/Uri;", &[v(0)]),
            Op(MoveResultObject { dest: v(0) }),
            Op(ReturnObject { src: v(0) }),
        ]);
        let mut remove = implementation("removeId", "(Landroid/net/Uri;)Landroid/net/Uri;", 5, ops);
        remove.modifiers.push(Modifier::Static);
        class.methods.push(remove);
    }
    Ok(())
}
