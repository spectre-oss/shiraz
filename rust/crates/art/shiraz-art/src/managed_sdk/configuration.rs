// SPDX-License-Identifier: GPL-3.0-only
//! Preserve display and font settings in copies, parcels, merges and comparisons.
//! Wide color and HDR are independent bit groups in the Android colorMode field.

use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, SmaliClass,
    SmaliOp::{self, Op},
};

use super::{CONFIG, dex::*};
use shiraz_types::android::SdkLevel;
use smali::types::SmaliOp::Label;

mod compare;
pub(super) mod locales;
mod qualifiers;
mod theme;
use crate::Result;
pub(super) use theme::{WRAPPER, theme};

const PARCEL: &str = "Landroid/os/Parcel;";
const UNDEFINED: i32 = i32::MAX;
const FONT_CHANGE: i32 = 0x1000_0000;
const COLOR_CHANGE: i16 = 0x4000;
const COLOR: &str = "colorMode";
const WEIGHT: &str = "fontWeightAdjustment";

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

// Wrap the existing framework logic without changing its locale, density
// or orientation handling. v0 is always the base method's return value.
fn wrap(class: &mut SmaliClass, name: &str, signature: &str, extra: Vec<SmaliOp>) -> Result<()> {
    let m = method(class, name, signature)?;
    m.name = format!("shirazBase{name}");
    m.modifiers = vec![Modifier::Private];
    let mut ops = vec![
        Op(InvokeDirect {
            registers: if signature == "()I" {
                vec![p(0)]
            } else {
                vec![p(0), p(1)]
            },
            method: call(CONFIG, &m.name, signature),
        }),
        Op(MoveResult { dest: v(0) }),
    ];
    ops.extend(extra);
    ops.push(Label(label("done")));
    ops.push(Op(Return { src: v(0) }));
    class.methods.push(implementation(name, signature, 4, ops));
    Ok(())
}

pub(super) fn extend(class: &mut SmaliClass, sdk: SdkLevel) -> Result<()> {
    let mut added = Vec::new();
    for (api, name) in [(26, COLOR), (31, WEIGHT)] {
        if sdk.level() < api || class.fields.iter().any(|f| f.name == name) {
            continue;
        }
        added.push(name);
        class.fields.push(field(name, "I", Modifier::Public));
        transport(class, name)?;
    }
    if added.contains(&WEIGHT) {
        int_constants(class, &[("FONT_WEIGHT_ADJUSTMENT_UNDEFINED", UNDEFINED)]);
        append_void(
            class,
            "<init>",
            "()V",
            vec![
                Op(Const {
                    dest: v(0),
                    value: UNDEFINED,
                }),
                Op(IPut {
                    src: v(0),
                    object: p(0),
                    field: member(CONFIG, WEIGHT, "I"),
                }),
            ],
        )?;
    }
    if !added.is_empty() {
        let mut delta = Vec::new();
        if added.contains(&COLOR) {
            merge_group(&mut delta, 3);
            merge_group(&mut delta, 12);
        }
        if added.contains(&WEIGHT) {
            merge_weight(&mut delta);
        }
        wrap(
            class,
            "updateFrom",
            "(Landroid/content/res/Configuration;)I",
            delta,
        )?;
    }
    compare::extend(class, &added, sdk)?;
    qualifiers::extend(class, sdk);
    Ok(())
}

fn transport(class: &mut SmaliClass, name: &str) -> Result<()> {
    let property = || member(CONFIG, name, "I");
    let assign = || {
        Op(IPut {
            src: v(0),
            object: p(0),
            field: property(),
        })
    };
    append_void(
        class,
        "setTo",
        "(Landroid/content/res/Configuration;)V",
        vec![
            Op(IGet {
                dest: v(0),
                object: p(1),
                field: property(),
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
                field: property(),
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
    )
}

fn merge_group(ops: &mut Vec<SmaliOp>, mask: i8) {
    let next = label(&format!("after_color_{mask}"));
    let color = || member(CONFIG, COLOR, "I");
    ops.extend([
        Op(IGet {
            dest: v(1),
            object: p(1),
            field: color(),
        }),
        Op(AndIntLit8 {
            dest: v(1),
            src: v(1),
            literal: mask,
        }),
        Op(IfEqz {
            reg: v(1),
            offset: next.clone(),
        }),
        Op(IGet {
            dest: v(2),
            object: p(0),
            field: color(),
        }),
        Op(AndIntLit8 {
            dest: v(3),
            src: v(2),
            literal: !mask,
        }),
        Op(OrInt {
            dest: v(3),
            src1: v(3),
            src2: v(1),
        }),
        Op(IfEq {
            reg1: v(2),
            reg2: v(3),
            offset: next.clone(),
        }),
        Op(IPut {
            src: v(3),
            object: p(0),
            field: color(),
        }),
        Op(OrIntLit16 {
            dest: v(0),
            src: v(0),
            literal: COLOR_CHANGE,
        }),
        Label(next),
    ]);
}

fn merge_weight(ops: &mut Vec<SmaliOp>) {
    let weight = || member(CONFIG, WEIGHT, "I");
    ops.extend([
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
            value: FONT_CHANGE,
        }),
        Op(OrInt {
            dest: v(0),
            src1: v(0),
            src2: v(2),
        }),
    ]);
}
