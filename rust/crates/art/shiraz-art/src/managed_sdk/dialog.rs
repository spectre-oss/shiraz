// SPDX-License-Identifier: GPL-3.0-only
//! Route dialogs through the existing Window and its actual decor. Keep
//! the dialog's overlay bookkeeping intact when the first child is added.
mod menus;

use super::{VIEW, WINDOW, back::DIALOG, dex::*};
use crate::Result;
use shiraz_types::android::SdkLevel;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, SmaliClass,
    SmaliOp::{self, Label, Op},
};

const CONTENT: &str = "(Landroid/view/View;Landroid/view/ViewGroup$LayoutParams;)V";
const LOOKUP: &str = "(I)Landroid/view/View;";

fn window() -> SmaliOp {
    Op(IGetObject {
        dest: v(0),
        object: p(0),
        field: member(DIALOG, "window", WINDOW),
    })
}

pub(super) fn extend(class: &mut SmaliClass, sdk: SdkLevel) -> Result<()> {
    class.methods.push(implementation(
        "addContentView",
        CONTENT,
        1,
        vec![
            static_call("Lshiraz/runtime/DialogOverlay;", "requireMain", "()V", &[]),
            Op(IGetObject {
                dest: v(0),
                object: p(0),
                field: member(DIALOG, "content", VIEW),
            }),
            Op(IfNez {
                reg: v(0),
                offset: label("append"),
            }),
            // Dialog's Window subclass establishes layout and ownership here.
            window(),
            virtual_call(WINDOW, "setContentView", CONTENT, &[v(0), p(1), p(2)]),
            Op(ReturnVoid),
            Label(label("append")),
            window(),
            virtual_call(WINDOW, "addContentView", CONTENT, &[v(0), p(1), p(2)]),
            Op(ReturnVoid),
        ],
    ));
    if sdk.level() >= 28 {
        let mut ops = vec![
            virtual_call(DIALOG, "findViewById", LOOKUP, &[p(0), p(1)]),
            Op(MoveResultObject { dest: v(0) }),
            Op(IfNez {
                reg: v(0),
                offset: label("found"),
            }),
        ];
        ops.extend(exception(
            "Ljava/lang/IllegalArgumentException;",
            "ID does not reference a View inside this Dialog",
        ));
        ops.extend([Label(label("found")), Op(ReturnObject { src: v(0) })]);
        let mut require = implementation("requireViewById", LOOKUP, 2, ops);
        require.modifiers.push(Modifier::Final);
        class.methods.push(require);
    }
    class.methods.push(implementation(
        "getVolumeControlStream",
        "()I",
        1,
        vec![
            window(),
            virtual_call(WINDOW, "getVolumeControlStream", "()I", &[v(0)]),
            Op(MoveResult { dest: v(0) }),
            Op(Return { src: v(0) }),
        ],
    ));
    class.methods.push(implementation(
        "setVolumeControlStream",
        "(I)V",
        1,
        vec![
            window(),
            virtual_call(WINDOW, "setVolumeControlStream", "(I)V", &[v(0), p(1)]),
            Op(ReturnVoid),
        ],
    ));
    dispatch(class);
    menus::extend(class)
}

fn dispatch(class: &mut SmaliClass) {
    for (event, handler, key) in [
        ("GenericMotionEvent", "onGenericMotionEvent", false),
        ("TrackballEvent", "onTrackballEvent", false),
        ("KeyShortcutEvent", "onKeyShortcut", true),
    ] {
        let sig = if key {
            "(Landroid/view/KeyEvent;)Z"
        } else {
            "(Landroid/view/MotionEvent;)Z"
        };
        let callback = if key {
            "(ILandroid/view/KeyEvent;)Z"
        } else {
            sig
        };
        // Unhandled events belong to the embedding app. A dialog subclass
        // may consume one after normal dispatch to its focused view fails.
        class.methods.push(implementation(
            handler,
            callback,
            1,
            vec![
                Op(Const4 {
                    dest: v(0),
                    value: 0,
                }),
                Op(Return { src: v(0) }),
            ],
        ));
        let mut ops = vec![
            window(),
            virtual_call(WINDOW, &format!("superDispatch{event}"), sig, &[v(0), p(1)]),
            Op(MoveResult { dest: v(0) }),
            Op(IfNez {
                reg: v(0),
                offset: label("done"),
            }),
        ];
        let mut args = vec![p(0)];
        if key {
            ops.extend([
                virtual_call("Landroid/view/KeyEvent;", "getKeyCode", "()I", &[p(1)]),
                Op(MoveResult { dest: v(0) }),
            ]);
            args.push(v(0));
        }
        args.push(p(1));
        ops.extend([
            virtual_call(DIALOG, handler, callback, &args),
            Op(MoveResult { dest: v(0) }),
            Label(label("done")),
            Op(Return { src: v(0) }),
        ]);
        class
            .methods
            .push(implementation(&format!("dispatch{event}"), sig, 1, ops));
    }
    const SEARCH: &str = "Landroid/view/SearchEvent;";
    let event = || member(DIALOG, "shirazSearchEvent", SEARCH);
    class
        .fields
        .push(field("shirazSearchEvent", SEARCH, Modifier::Private));
    class.methods.push(implementation(
        "onSearchRequested",
        "(Landroid/view/SearchEvent;)Z",
        1,
        vec![
            Op(IPutObject {
                src: p(1),
                object: p(0),
                field: event(),
            }),
            virtual_call(DIALOG, "onSearchRequested", "()Z", &[p(0)]),
            Op(MoveResult { dest: v(0) }),
            Op(Return { src: v(0) }),
        ],
    ));
    class.methods.push(implementation(
        "getSearchEvent",
        "()Landroid/view/SearchEvent;",
        1,
        vec![
            Op(IGetObject {
                dest: v(0),
                object: p(0),
                field: event(),
            }),
            Op(ReturnObject { src: v(0) }),
        ],
    ));
}
