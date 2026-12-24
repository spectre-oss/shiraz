// SPDX-License-Identifier: GPL-3.0-only
//! Dialog panel callbacks and context-menu listener wiring. Menu popup
//! presentation is still owned by Window / View.
use super::*;
use smali::types::ObjectIdentifier;

const ITEM: &str = "(Landroid/view/MenuItem;)Z";
const CLOSED: &str = "(Landroid/view/Menu;)V";
const OPTIONS: &str = "(Landroid/view/Menu;)Z";
const LISTENER: &str = "Landroid/view/View$OnCreateContextMenuListener;";

pub(super) fn extend(class: &mut SmaliClass) -> Result<()> {
    class
        .implements
        .push(ObjectIdentifier::from_jni_type(LISTENER));
    class.methods.push(implementation("onCreateContextMenu",
        "(Landroid/view/ContextMenu;Landroid/view/View;Landroid/view/ContextMenu$ContextMenuInfo;)V",
        0,vec![Op(ReturnVoid)]));
    for (name, register) in [
        ("registerForContextMenu", true),
        ("unregisterForContextMenu", false),
    ] {
        let mut ops = Vec::new();
        if !register {
            ops.push(Op(Const4 {
                dest: v(0),
                value: 0,
            }));
        }
        ops.extend([
            virtual_call(
                VIEW,
                "setOnCreateContextMenuListener",
                "(Landroid/view/View$OnCreateContextMenuListener;)V",
                &[p(1), if register { p(0) } else { v(0) }],
            ),
            Op(ReturnVoid),
        ]);
        class
            .methods
            .push(implementation(name, "(Landroid/view/View;)V", 1, ops));
    }
    class.methods.push(implementation(
        "openContextMenu",
        "(Landroid/view/View;)V",
        0,
        vec![
            virtual_call(VIEW, "showContextMenu", "()Z", &[p(1)]),
            Op(ReturnVoid),
        ],
    ));
    for (action, panel) in [
        ("openOptionsMenu", "openPanel"),
        ("closeOptionsMenu", "closePanel"),
        ("invalidateOptionsMenu", "invalidatePanelMenu"),
    ] {
        let mut ops = vec![
            window(),
            Op(Const4 {
                dest: v(1),
                value: 0,
            }),
        ];
        // FEATURE_OPTIONS_PANEL is zero. openPanel accepts a nullable KeyEvent.
        ops.push(if panel == "openPanel" {
            virtual_call(
                WINDOW,
                panel,
                "(ILandroid/view/KeyEvent;)V",
                &[v(0), v(1), v(1)],
            )
        } else {
            virtual_call(WINDOW, panel, "(I)V", &[v(0), v(1)])
        });
        ops.push(Op(ReturnVoid));
        class.methods.push(implementation(action, "()V", 2, ops));
    }
    for (name, signature, yes) in [
        ("onCreateOptionsMenu", OPTIONS, true),
        ("onPrepareOptionsMenu", OPTIONS, true),
        ("onOptionsItemSelected", ITEM, false),
        ("onContextItemSelected", ITEM, false),
    ] {
        class.methods.push(implementation(
            name,
            signature,
            1,
            vec![
                Op(Const4 {
                    dest: v(0),
                    value: i8::from(yes),
                }),
                Op(Return { src: v(0) }),
            ],
        ));
    }
    for handler in ["onOptionsMenuClosed", "onContextMenuClosed"] {
        class
            .methods
            .push(implementation(handler, CLOSED, 0, vec![Op(ReturnVoid)]));
    }
    for (name, sig, handler, index) in [
        (
            "onCreatePanelMenu",
            "(ILandroid/view/Menu;)Z",
            "onCreateOptionsMenu",
            2,
        ),
        (
            "onPreparePanel",
            "(ILandroid/view/View;Landroid/view/Menu;)Z",
            "onPrepareOptionsMenu",
            3,
        ),
    ] {
        replace(
            class,
            implementation(
                name,
                sig,
                1,
                vec![
                    Op(IfNez {
                        reg: p(1),
                        offset: label("skip"),
                    }),
                    virtual_call(DIALOG, handler, OPTIONS, &[p(0), p(index)]),
                    Op(MoveResult { dest: v(0) }),
                    Op(Return { src: v(0) }),
                    Label(label("skip")),
                    Op(Const4 {
                        dest: v(0),
                        value: 0,
                    }),
                    Op(Return { src: v(0) }),
                ],
            ),
        )?;
    }
    for (name, sig, options, context, callback) in [
        (
            "onMenuItemSelected",
            "(ILandroid/view/MenuItem;)Z",
            "onOptionsItemSelected",
            "onContextItemSelected",
            ITEM,
        ),
        (
            "onPanelClosed",
            "(ILandroid/view/Menu;)V",
            "onOptionsMenuClosed",
            "onContextMenuClosed",
            CLOSED,
        ),
    ] {
        let mut ops = vec![
            Op(IfEqz {
                reg: p(1),
                offset: label("options"),
            }),
            Op(Const4 {
                dest: v(0),
                value: 6,
            }), // FEATURE_CONTEXT_MENU
            Op(IfNe {
                reg1: p(1),
                reg2: v(0),
                offset: label("skip"),
            }),
            virtual_call(DIALOG, context, callback, &[p(0), p(2)]),
        ];
        let finish = |ops: &mut Vec<SmaliOp>| {
            if callback == ITEM {
                ops.extend([Op(MoveResult { dest: v(0) }), Op(Return { src: v(0) })]);
            } else {
                ops.push(Op(ReturnVoid));
            }
        };
        finish(&mut ops);
        ops.extend([
            Label(label("options")),
            virtual_call(DIALOG, options, callback, &[p(0), p(2)]),
        ]);
        finish(&mut ops);
        ops.push(Label(label("skip")));
        if callback == ITEM {
            ops.extend([
                Op(Const4 {
                    dest: v(0),
                    value: 0,
                }),
                Op(Return { src: v(0) }),
            ]);
        } else {
            ops.push(Op(ReturnVoid));
        }
        replace(class, implementation(name, sig, 1, ops))?;
    }
    Ok(())
}
