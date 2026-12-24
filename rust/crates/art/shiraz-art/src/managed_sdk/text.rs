// SPDX-License-Identifier: GPL-3.0-only
//! API 28 TextView line spacing. Shiraz uses one baseline step for an entire
//! TextView. Expand that step to contain the shaped text's actual ink bounds
//! when the app opts in to spacing from fallback fonts.
use super::{dex::*, dex_error};
use crate::Result;
use smali::smali_ops::{DexOp::*, RegisterRange, p, v};
use smali::types::{
    Modifier, SmaliClass,
    SmaliOp::{self, Op},
};

pub(super) const TEXT: &str = "Landroid/widget/TextView;";
const PAINT: &str = "Landroid/text/TextPaint;";
const RECT: &str = "Landroid/graphics/Rect;";
const METRICS: &str = "Landroid/graphics/Paint$FontMetricsInt;";
const GET_METRICS: &str = "()Landroid/graphics/Paint$FontMetricsInt;";

fn preference() -> smali::smali_ops::FieldRef {
    member(TEXT, "shirazFallbackLineSpacing", "Z")
}

pub(super) fn extend(class: &mut SmaliClass) -> Result<()> {
    if class
        .methods
        .iter()
        .any(|m| m.name == "setFallbackLineSpacing")
    {
        return Ok(());
    }
    let ensure = method(class, "ensure", "(I)V")?;
    let target = call(PAINT, "getFontMetricsInt", GET_METRICS);
    let get = ensure
        .ops
        .iter_mut()
        .find(|op| matches!(op, Op(InvokeVirtual { method, .. }) if *method == target))
        .ok_or_else(|| dex_error("missing TextView font measurement"))?;
    *get = Op(InvokeDirectRange {
        range: RegisterRange::Span {
            start: p(0),
            end: p(0),
        },
        method: call(TEXT, "shirazMetrics", GET_METRICS),
    });
    class
        .fields
        .push(field("shirazFallbackLineSpacing", "Z", Modifier::Private));
    class.methods.push(implementation(
        "isFallbackLineSpacing",
        "()Z",
        1,
        vec![
            Op(IGetBoolean {
                dest: v(0),
                object: p(0),
                field: preference(),
            }),
            Op(Return { src: v(0) }),
        ],
    ));
    class.methods.push(implementation(
        "setFallbackLineSpacing",
        "(Z)V",
        1,
        vec![
            Op(IGetBoolean {
                dest: v(0),
                object: p(0),
                field: preference(),
            }),
            Op(IfEq {
                reg1: v(0),
                reg2: p(1),
                offset: label("done"),
            }),
            Op(IPutBoolean {
                src: p(1),
                object: p(0),
                field: preference(),
            }),
            Op(InvokeDirect {
                registers: vec![p(0)],
                method: call(TEXT, "changed", "()V"),
            }),
            SmaliOp::Label(label("done")),
            Op(ReturnVoid),
        ],
    ));
    let mut ops = vec![
        Op(IGetObject {
            dest: v(1),
            object: p(0),
            field: member(TEXT, "paint", PAINT),
        }),
        virtual_call(PAINT, "getFontMetricsInt", GET_METRICS, &[v(1)]),
        Op(MoveResultObject { dest: v(0) }),
        Op(IGetBoolean {
            dest: v(2),
            object: p(0),
            field: preference(),
        }),
        Op(IfEqz {
            reg: v(2),
            offset: label("done"),
        }),
        Op(InvokeDirect {
            registers: vec![p(0)],
            method: call(TEXT, "displayed", "()Ljava/lang/String;"),
        }),
        Op(MoveResultObject { dest: v(2) }),
        virtual_call("Ljava/lang/String;", "length", "()I", &[v(2)]),
        Op(MoveResult { dest: v(4) }),
        Op(IfEqz {
            reg: v(4),
            offset: label("done"),
        }),
        Op(Const4 {
            dest: v(3),
            value: 0,
        }),
        Op(NewInstance {
            dest: v(5),
            class: RECT.into(),
        }),
        Op(InvokeDirect {
            registers: vec![v(5)],
            method: call(RECT, "<init>", "()V"),
        }),
        virtual_call(
            PAINT,
            "getTextBounds",
            "(Ljava/lang/String;IILandroid/graphics/Rect;)V",
            &[v(1), v(2), v(3), v(4), v(5)],
        ),
    ];
    for (metric, edge, combine) in [
        ("ascent", "top", "min"),
        ("top", "top", "min"),
        ("descent", "bottom", "max"),
        ("bottom", "bottom", "max"),
    ] {
        ops.extend([
            Op(IGet {
                dest: v(1),
                object: v(0),
                field: member(METRICS, metric, "I"),
            }),
            Op(IGet {
                dest: v(2),
                object: v(5),
                field: member(RECT, edge, "I"),
            }),
            Op(InvokeStatic {
                registers: vec![v(1), v(2)],
                method: call("Ljava/lang/Math;", combine, "(II)I"),
            }),
            Op(MoveResult { dest: v(1) }),
            Op(IPut {
                src: v(1),
                object: v(0),
                field: member(METRICS, metric, "I"),
            }),
        ]);
    }
    ops.extend([
        SmaliOp::Label(label("done")),
        Op(ReturnObject { src: v(0) }),
    ]);
    let mut m = implementation("shirazMetrics", GET_METRICS, 6, ops);
    m.modifiers = vec![Modifier::Private];
    class.methods.push(m);
    Ok(())
}

pub(super) const SPAN: &str = "Landroid/text/style/DynamicDrawableSpan;";

/// Framework subclasses read the protected Android field directly. Keep
/// Shiraz's original field too for existing callers compiled against it.
pub(super) fn span(class: &mut SmaliClass) -> Result<()> {
    let mut alignment = field("mVerticalAlignment", "I", Modifier::Protected);
    alignment.modifiers.push(Modifier::Final);
    class.fields.push(alignment);
    let init = method(class, "<init>", "(I)V")?;
    let at = init
        .ops
        .iter()
        .position(|op| matches!(op, Op(ReturnVoid)))
        .ok_or_else(|| dex_error("missing DynamicDrawableSpan constructor return"))?;
    init.ops.insert(
        at,
        Op(IPut {
            src: p(1),
            object: p(0),
            field: member(SPAN, "mVerticalAlignment", "I"),
        }),
    );
    Ok(())
}
