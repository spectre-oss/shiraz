// SPDX-License-Identifier: GPL-3.0-only
use super::*;

pub(in super::super) const WRAPPER: &str = "Landroid/view/ContextThemeWrapper;";
const THEME: &str = "Landroid/content/res/Resources$Theme;";
const RES: &str = "Landroid/content/res/Resources;";

// A configuration-specific Resources instance can belong to the same APK.
// Keep an exact-match theme by reference and reapply a sibling's styles
// through setTo, which checks the asset owner and every split path.
pub(in super::super) fn theme(class: &mut SmaliClass) -> Result<()> {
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
