// SPDX-License-Identifier: GPL-3.0-only
//! API 31 font weight adjustments are a part of Configuration identity,
//! parceling and change reporting, in addition to the public int field.

use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, SmaliClass,
    SmaliOp::{self, Op},
};

use super::{CONFIG, dex::*};
use crate::Result;

const PARCEL: &str = "Landroid/os/Parcel;";
const UNDEFINED: i32 = i32::MAX;
const CHANGE_MASK: i32 = 0x1000_0000;

fn append_void(
    class: &mut SmaliClass,
    name: &str,
    descriptor: &str,
    extra: Vec<SmaliOp>,
) -> Result<()> {
    let m = method(class, name, descriptor)?;
    let returns: Vec<_> = m
        .ops
        .iter()
        .enumerate()
        .filter_map(|(i, op)| matches!(op, Op(ReturnVoid)).then_some(i))
        .collect();
    if returns.is_empty() || m.locals == 0 {
        return Err(super::dex_error(format!(
            "unexpected Configuration.{name} layout"
        )));
    }
    for i in returns.into_iter().rev() {
        m.ops.splice(i..i, extra.clone());
    }
    Ok(())
}

// Keep the original merge and equality logic intact. These private delegates
// are resolved only inside the same framework class.
fn wrap(class: &mut SmaliClass, name: &str, signature: &str, extra: Vec<SmaliOp>) -> Result<()> {
    let m = method(class, name, signature)?;
    m.name = format!("shirazBase{name}");
    m.modifiers = vec![Modifier::Private];
    let mut ops = vec![
        Op(InvokeDirect {
            registers: vec![p(0), p(1)],
            method: call(CONFIG, &m.name, signature),
        }),
        Op(MoveResult { dest: v(0) }),
    ];
    ops.extend(extra);
    ops.push(SmaliOp::Label(label("done")));
    ops.push(Op(Return { src: v(0) }));
    class.methods.push(implementation(name, signature, 3, ops));
    Ok(())
}

pub(super) fn extend(class: &mut SmaliClass) -> Result<()> {
    let weight = || member(CONFIG, "fontWeightAdjustment", "I");
    if class
        .fields
        .iter()
        .any(|f| f.name == "fontWeightAdjustment")
    {
        return Ok(());
    }
    class
        .fields
        .push(field("fontWeightAdjustment", "I", Modifier::Public));
    let mut sentinel = field("FONT_WEIGHT_ADJUSTMENT_UNDEFINED", "I", Modifier::Public);
    sentinel
        .modifiers
        .extend([Modifier::Static, Modifier::Final]);
    sentinel.initial_value = Some(UNDEFINED.to_string());
    class.fields.push(sentinel);
    let assign = || {
        Op(IPut {
            src: v(0),
            object: p(0),
            field: weight(),
        })
    };
    append_void(
        class,
        "<init>",
        "()V",
        vec![
            Op(Const {
                dest: v(0),
                value: UNDEFINED,
            }),
            assign(),
        ],
    )?;
    append_void(
        class,
        "setTo",
        "(Landroid/content/res/Configuration;)V",
        vec![
            Op(IGet {
                dest: v(0),
                object: p(1),
                field: weight(),
            }),
            assign(),
        ],
    )?;
    append_void(
        class,
        "writeToParcel",
        "(Landroid/os/Parcel;I)V",
        vec![
            Op(IGet {
                dest: v(0),
                object: p(0),
                field: weight(),
            }),
            virtual_call(PARCEL, "writeInt", "(I)V", &[p(1), v(0)]),
        ],
    )?;
    append_void(
        class,
        "readFromParcel",
        "(Landroid/os/Parcel;)V",
        vec![
            virtual_call(PARCEL, "readInt", "()I", &[p(1)]),
            Op(MoveResult { dest: v(0) }),
            assign(),
        ],
    )?;
    wrap(
        class,
        "equals",
        "(Ljava/lang/Object;)Z",
        vec![
            Op(IfEqz {
                reg: v(0),
                offset: label("done"),
            }),
            Op(CheckCast {
                dest: p(1),
                class: CONFIG.into(),
            }),
            Op(IGet {
                dest: v(1),
                object: p(0),
                field: weight(),
            }),
            Op(IGet {
                dest: v(2),
                object: p(1),
                field: weight(),
            }),
            Op(IfEq {
                reg1: v(1),
                reg2: v(2),
                offset: label("done"),
            }),
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
        ],
    )?;
    wrap(
        class,
        "updateFrom",
        "(Landroid/content/res/Configuration;)I",
        vec![
            Op(IGet {
                dest: v(1),
                object: p(1),
                field: weight(),
            }),
            Op(Const {
                dest: v(2),
                value: UNDEFINED,
            }),
            Op(IfEq {
                reg1: v(1),
                reg2: v(2),
                offset: label("done"),
            }),
            Op(IGet {
                dest: v(2),
                object: p(0),
                field: weight(),
            }),
            Op(IfEq {
                reg1: v(1),
                reg2: v(2),
                offset: label("done"),
            }),
            Op(IPut {
                src: v(1),
                object: p(0),
                field: weight(),
            }),
            Op(Const {
                dest: v(2),
                value: CHANGE_MASK,
            }),
            Op(OrInt {
                dest: v(0),
                src1: v(0),
                src2: v(2),
            }),
        ],
    )
}

pub(super) const WRAPPER: &str = "Landroid/view/ContextThemeWrapper;";
const THEME: &str = "Landroid/content/res/Resources$Theme;";
const RES: &str = "Landroid/content/res/Resources;";

// A configuration-specific Resources instance can belong to the same APK.
// Keep an exact-match theme by reference and reapply a sibling's styles
// through setTo, which checks the asset owner and every split path.
pub(super) fn theme(class: &mut SmaliClass) -> Result<()> {
    replace(
        class,
        implementation(
            "<init>",
            "(Landroid/content/Context;Landroid/content/res/Resources$Theme;)V",
            2,
            vec![
                Op(InvokeDirect {
                    registers: vec![p(0), p(1)],
                    method: call(
                        "Landroid/content/ContextWrapper;",
                        "<init>",
                        "(Landroid/content/Context;)V",
                    ),
                }),
                Op(IfEqz {
                    reg: p(2),
                    offset: label("assign"),
                }),
                virtual_call(
                    THEME,
                    "getResources",
                    "()Landroid/content/res/Resources;",
                    &[p(2)],
                ),
                Op(MoveResultObject { dest: v(0) }),
                virtual_call(
                    WRAPPER,
                    "getResources",
                    "()Landroid/content/res/Resources;",
                    &[p(0)],
                ),
                Op(MoveResultObject { dest: v(1) }),
                Op(IfEq {
                    reg1: v(0),
                    reg2: v(1),
                    offset: label("assign"),
                }),
                virtual_call(
                    RES,
                    "newTheme",
                    "()Landroid/content/res/Resources$Theme;",
                    &[v(1)],
                ),
                Op(MoveResultObject { dest: v(0) }),
                virtual_call(
                    THEME,
                    "setTo",
                    "(Landroid/content/res/Resources$Theme;)V",
                    &[v(0), p(2)],
                ),
                Op(MoveObject {
                    dest: p(2),
                    src: v(0),
                }),
                SmaliOp::Label(label("assign")),
                Op(IPutObject {
                    src: p(2),
                    object: p(0),
                    field: member(WRAPPER, "theme", THEME),
                }),
                Op(ReturnVoid),
            ],
        ),
    )
}
