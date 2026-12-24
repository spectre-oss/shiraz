// SPDX-License-Identifier: GPL-3.0-only
//! Translate Android's orientation and component availability rules for a
//! freeform desktop window and an optional remote service broker.

use super::{dex::*, dex_error};
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    SmaliClass,
    SmaliOp::{self, Op},
};

pub(super) const ORIENTATION: &str = "Lshiraz/runtime/OrientationRequest;";
pub(super) const SERVICES: &str = "Lshiraz/runtime/HostServices;";
const UNSUPPORTED: &str = "Ljava/lang/UnsupportedOperationException;";

// Keep the framework's monitor, validation, preference deduplication and
// one-shot resize. Behind uses the existing window. Sensor requests follow
// user resizes. Reverse modes affect aspect, never rotate desktop pixels.
pub(super) fn orientation(class: &mut SmaliClass) -> Result<()> {
    let m = method(class, "request", "(III)V")?;
    let Some(start) = m
        .ops
        .iter()
        .position(|op| matches!(op, Op(NewInstance { class, .. }) if class == UNSUPPORTED))
    else {
        return Ok(());
    };
    let end = m.ops[start..]
        .iter()
        .position(|op| matches!(op, Op(Throw { .. })))
        .ok_or_else(|| dex_error("missing orientation fallback"))?
        + start;
    if !m.ops[start..end].iter().any(
        |op| matches!(op, Op(ConstString { value, .. }) if value.starts_with("Sensor/reverse/behind")),
    ) {
        return Err(dex_error("unrecognized orientation policy"));
    }
    m.ops.drain(start..=end);
    // Persist the original value for getRequestedOrientation. Only normalize
    // reverseLandscape and reversePortrait for the following aspect selection.
    let index = m
        .ops
        .iter()
        .position(|op| matches!(op, Op(IPut { field, src, .. }) if field.name == "requested" && *src == p(1)))
        .ok_or_else(|| dex_error("missing orientation assignment"))?
        + 1;
    let temp = v(m.locals as u16);
    m.locals += 1;
    m.ops.splice(
        index..index,
        [
            Op(Const16 {
                dest: temp.clone(),
                value: 8,
            }),
            Op(IfLt {
                reg1: p(1),
                reg2: temp.clone(),
                offset: label("aspect"),
            }),
            Op(Const16 {
                dest: temp.clone(),
                value: 9,
            }),
            Op(IfGt {
                reg1: p(1),
                reg2: temp,
                offset: label("aspect"),
            }),
            Op(AddIntLit8 {
                dest: p(1),
                src: p(1),
                literal: -8,
            }),
            SmaliOp::Label(label("aspect")),
        ],
    );
    Ok(())
}

// The broker path has already been tried before resolve() is invoked.
// When no process is available Android returns null for startService and
// false for stopService. Never execute another process's service locally.
pub(super) fn services(class: &mut SmaliClass) -> Result<()> {
    let m = method(
        class,
        "resolve",
        "(Landroid/content/Intent;)Landroid/content/ComponentName;",
    )?;
    let Some(i) = m.ops.windows(4).position(|ops| {
        matches!(ops, [
        Op(NewInstance { class, .. }), Op(ConstString { value, .. }), Op(InvokeDirect{..}), Op(Throw{..})
    ] if class == UNSUPPORTED && value.starts_with("Separate service processes"))
    }) else {
        return Ok(());
    };
    m.ops.splice(
        i..i + 4,
        [
            Op(ConstString {
                dest: v(0),
                value: "HostServices".into(),
            }),
            Op(ConstString {
                dest: v(1),
                value: "No broker available for separate service process".into(),
            }),
            Op(InvokeStatic {
                registers: vec![v(0), v(1)],
                method: call(
                    "Landroid/util/Log;",
                    "w",
                    "(Ljava/lang/String;Ljava/lang/String;)I",
                ),
            }),
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            Op(ReturnObject { src: v(0) }),
        ],
    );
    Ok(())
}
