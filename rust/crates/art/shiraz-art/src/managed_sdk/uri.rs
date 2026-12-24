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
