// SPDX-License-Identifier: GPL-3.0-only
//! Keep child padding (nested sum or stacked maximum) as the fallback
//! for every unspecified edge. Start/end follow the current layout direction
//! even when it changes after setPaddingRelative.
use super::super::dex::*;
use super::{CHILD, DRAWABLE, SIDES};
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, SmaliClass, SmaliMethod,
    SmaliOp::{Label, Op},
};

const RECT: &str = "Landroid/graphics/Rect;";
const PADDING: &str = "shirazPadding";
const RELATIVE: &str = "shirazRelative";
const GET: &str = "(Landroid/graphics/Rect;)Z";

pub(super) fn extend(class: &mut SmaliClass) -> Result<()> {
    class.fields.extend([
        field(PADDING, RECT, Modifier::Private),
        field(RELATIVE, "Z", Modifier::Private),
    ]);
    for side in SIDES {
        class.methods.push(getter(side));
    }
    class.methods.extend([setter(false), setter(true)]);
    let child = method(class, "getPadding", GET)?;
    child.name = "shirazChildPadding".into();
    child.modifiers = vec![Modifier::Private];
    class.methods.push(resolved());
    Ok(())
}

fn setter(relative: bool) -> SmaliMethod {
    let name = if relative {
        "setPaddingRelative"
    } else {
        "setPadding"
    };
    implementation(
        name,
        "(IIII)V",
        1,
        vec![
            Op(NewInstance {
                dest: v(0),
                class: RECT.into(),
            }),
            Op(InvokeDirect {
                registers: vec![v(0), p(1), p(2), p(3), p(4)],
                method: call(RECT, "<init>", "(IIII)V"),
            }),
            Op(IPutObject {
                src: v(0),
                object: p(0),
                field: member(DRAWABLE, PADDING, RECT),
            }),
            Op(Const4 {
                dest: v(0),
                value: i8::from(relative),
            }),
            Op(IPutBoolean {
                src: v(0),
                object: p(0),
                field: member(DRAWABLE, RELATIVE, "Z"),
            }),
            virtual_call(CHILD, "invalidateSelf", "()V", &[p(0)]),
            Op(ReturnVoid),
        ],
    )
}

fn getter(side: &str) -> SmaliMethod {
    let mut ops = vec![
        Op(IGetObject {
            dest: v(0),
            object: p(0),
            field: member(DRAWABLE, PADDING, RECT),
        }),
        Op(IfEqz {
            reg: v(0),
            offset: label("unset"),
        }),
    ];
    let edge = match side {
        "Start" => "Left",
        "End" => "Right",
        other => other,
    };
    if matches!(edge, "Left" | "Right") {
        ops.push(Op(IGetBoolean {
            dest: v(1),
            object: p(0),
            field: member(DRAWABLE, RELATIVE, "Z"),
        }));
        ops.push(if edge == side {
            Op(IfNez {
                reg: v(1),
                offset: label("unset"),
            })
        } else {
            Op(IfEqz {
                reg: v(1),
                offset: label("unset"),
            })
        });
    }
    ops.extend([
        Op(IGet {
            dest: v(1),
            object: v(0),
            field: member(RECT, &edge.to_ascii_lowercase(), "I"),
        }),
        Op(Return { src: v(1) }),
        Label(label("unset")),
        Op(Const4 {
            dest: v(1),
            value: -1,
        }),
        Op(Return { src: v(1) }),
    ]);
    implementation(&format!("get{side}Padding"), "()I", 2, ops)
}

fn resolved() -> SmaliMethod {
    let mut ops = vec![
        Op(InvokeDirect {
            registers: vec![p(0), p(1)],
            method: call(DRAWABLE, "shirazChildPadding", GET),
        }),
        Op(MoveResult { dest: v(0) }),
        Op(IGetObject {
            dest: v(1),
            object: p(0),
            field: member(DRAWABLE, PADDING, RECT),
        }),
        Op(IfEqz {
            reg: v(1),
            offset: label("original"),
        }),
        Op(IGetBoolean {
            dest: v(2),
            object: p(0),
            field: member(DRAWABLE, RELATIVE, "Z"),
        }),
        Op(IfEqz {
            reg: v(2),
            offset: label("absolute"),
        }),
        virtual_call(CHILD, "getLayoutDirection", "()I", &[p(0)]),
        Op(MoveResult { dest: v(2) }),
        Label(label("absolute")),
        Op(Const4 {
            dest: v(0),
            value: 0,
        }),
    ];
    for edge in ["left", "right", "top", "bottom"] {
        let read = |name| {
            Op(IGet {
                dest: v(3),
                object: v(1),
                field: member(RECT, name, "I"),
            })
        };
        ops.push(read(edge));
        if matches!(edge, "left" | "right") {
            let resolved = label(&format!("{edge}_resolved"));
            ops.extend([
                Op(IfEqz {
                    reg: v(2),
                    offset: resolved.clone(),
                }),
                read(if edge == "left" { "right" } else { "left" }),
                Label(resolved),
            ]);
        }
        let keep = label(&format!("keep_{edge}"));
        ops.extend([
            Op(IfLtz {
                reg: v(3),
                offset: keep.clone(),
            }),
            Op(IPut {
                src: v(3),
                object: p(1),
                field: member(RECT, edge, "I"),
            }),
            Label(keep),
            Op(IGet {
                dest: v(3),
                object: p(1),
                field: member(RECT, edge, "I"),
            }),
            Op(OrInt2Addr {
                reg: v(0),
                src: v(3),
            }),
        ]);
    }
    ops.extend([
        Op(IfEqz {
            reg: v(0),
            offset: label("zero"),
        }),
        Op(Const4 {
            dest: v(0),
            value: 1,
        }),
        Label(label("original")),
        Op(Return { src: v(0) }),
        Label(label("zero")),
        Op(Const4 {
            dest: v(0),
            value: 0,
        }),
        Op(Return { src: v(0) }),
    ]);
    implementation("getPadding", GET, 4, ops)
}
