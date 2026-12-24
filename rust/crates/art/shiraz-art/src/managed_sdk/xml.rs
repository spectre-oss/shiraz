// SPDX-License-Identifier: GPL-3.0-only
//! Android compiled resources can have an empty default namespace (including
//! a stripped namespace in a resource-ID based drawable). This is not a tag
//! name. Retain all string-pool checks and reject embedded NULs.

use super::{dex::*, dex_error};
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, SmaliClass,
    SmaliOp::{self, Op},
};

pub(super) const READER: &str = "Lshiraz/runtime/BinaryXml;";
const GET: &str = "(I)Ljava/lang/String;";

pub(super) fn extend(class: &mut SmaliClass) -> Result<()> {
    let read = class
        .methods
        .iter_mut()
        .find(|m| m.name == "read")
        .ok_or_else(|| dex_error("missing compiled XML reader"))?;
    // Only the paired prefix and URI validations discard their results.
    // Element name lookups are always followed by move-result-object.
    let prefix = call(READER, "string", GET);
    let name = call(READER, "name", GET);
    let Some(index) = read.ops.windows(4).position(|ops| {
        matches!(
            ops,
            [
                Op(InvokeDirect { method: first, .. }),
                Op(MoveObjectFrom16 { .. } | MoveObject { .. }),
                Op(InvokeDirect { method: second, .. }),
                next
            ] if *first == prefix && *second == name && !matches!(next, Op(MoveResultObject { .. }))
        )
    }) else {
        return Ok(());
    };
    if let Op(InvokeDirect { method, .. }) = &mut read.ops[index + 2] {
        method.name = "namespaceUri".into();
    }
    let mut m = implementation(
        "namespaceUri",
        GET,
        2,
        vec![
            Op(InvokeDirect {
                registers: vec![p(0), p(1)],
                method: prefix,
            }),
            Op(MoveResultObject { dest: v(0) }),
            Op(Const4 {
                dest: v(1),
                value: 0,
            }),
            virtual_call("Ljava/lang/String;", "indexOf", "(I)I", &[v(0), v(1)]),
            Op(MoveResult { dest: v(1) }),
            Op(IfLtz {
                reg: v(1),
                offset: label("valid"),
            }),
            Op(InvokeDirect {
                registers: vec![p(0)],
                method: call(READER, "bad", "()Ljava/lang/IllegalArgumentException;"),
            }),
            Op(MoveResultObject { dest: v(1) }),
            Op(Throw { src: v(1) }),
            SmaliOp::Label(label("valid")),
            Op(ReturnObject { src: v(0) }),
        ],
    );
    m.modifiers = vec![Modifier::Private];
    class.methods.push(m);
    Ok(())
}
