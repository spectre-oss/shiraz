// SPDX-License-Identifier: GPL-3.0-only
//! API 33 back events. Each decor has an independent dispatcher. Reuse
//! WindowOnBackInvokedDispatcher for callback order, observers and removal.
//! Legacy onBackPressed runs only for an unhandled, tracked key release.
use super::{VIEW, WINDOW, dex::*, dex_error};
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, SmaliClass,
    SmaliOp::{self, Op},
};

pub(super) const ACTIVITY: &str = "Landroid/app/Activity;";
pub(super) const DIALOG: &str = "Landroid/app/Dialog;";
const REAL: &str = "Landroid/window/WindowOnBackInvokedDispatcher;";
const GET: &str = "()Landroid/window/OnBackInvokedDispatcher;";
const NAME: &str = "getOnBackInvokedDispatcher";

pub(super) fn view(class: &mut SmaliClass) -> Result<()> {
    class
        .fields
        .push(field("shirazBack", REAL, Modifier::Private));
    let instance = || member(VIEW, "shirazBack", REAL);
    let mut getter = implementation(
        "shirazBackDispatcher",
        GET,
        2,
        vec![
            virtual_call(VIEW, "getRootView", "()Landroid/view/View;", &[p(0)]),
            Op(MoveResultObject { dest: v(0) }),
            Op(IGetObject {
                dest: v(1),
                object: v(0),
                field: instance(),
            }),
            Op(IfNez {
                reg: v(1),
                offset: label("ready"),
            }),
            Op(NewInstance {
                dest: v(1),
                class: REAL.into(),
            }),
            Op(InvokeDirect {
                registers: vec![v(1)],
                method: call(REAL, "<init>", "()V"),
            }),
            Op(IPutObject {
                src: v(1),
                object: v(0),
                field: instance(),
            }),
            SmaliOp::Label(label("ready")),
            Op(ReturnObject { src: v(1) }),
        ],
    );
    getter.modifiers = vec![Modifier::Final];
    class.methods.push(getter);
    replace(
        class,
        implementation(
            "findOnBackInvokedDispatcher",
            GET,
            1,
            vec![
                virtual_call(VIEW, "isAttachedToWindow", "()Z", &[p(0)]),
                Op(MoveResult { dest: v(0) }),
                Op(IfEqz {
                    reg: v(0),
                    offset: label("detached"),
                }),
                virtual_call(VIEW, "shirazBackDispatcher", GET, &[p(0)]),
                Op(MoveResultObject { dest: v(0) }),
                Op(ReturnObject { src: v(0) }),
                SmaliOp::Label(label("detached")),
                Op(Const4 {
                    dest: v(0),
                    value: 0,
                }),
                Op(ReturnObject { src: v(0) }),
            ],
        ),
    )
}

pub(super) fn window(class: &mut SmaliClass) -> Result<()> {
    replace(
        class,
        implementation(
            NAME,
            GET,
            1,
            vec![
                virtual_call(WINDOW, "getDecorView", "()Landroid/view/View;", &[p(0)]),
                Op(MoveResultObject { dest: v(0) }),
                virtual_call(VIEW, "shirazBackDispatcher", GET, &[v(0)]),
                Op(MoveResultObject { dest: v(0) }),
                Op(ReturnObject { src: v(0) }),
            ],
        ),
    )
}

pub(super) fn owner(class: &mut SmaliClass, owner: &str) -> Result<()> {
    let getter = implementation(
        NAME,
        GET,
        1,
        vec![
            virtual_call(owner, "getWindow", "()Landroid/view/Window;", &[p(0)]),
            Op(MoveResultObject { dest: v(0) }),
            virtual_call(WINDOW, NAME, GET, &[v(0)]),
            Op(MoveResultObject { dest: v(0) }),
            Op(ReturnObject { src: v(0) }),
        ],
    );
    if class
        .methods
        .iter()
        .any(|m| m.name == NAME && m.signature.to_jni() == GET)
    {
        replace(class, getter)?;
    } else {
        class.methods.push(getter);
    }
    let key = method(class, "onKeyUp", "(ILandroid/view/KeyEvent;)Z")?;
    let dispatch = key.ops.iter_mut().find(|op| {
        matches!(op, Op(InvokeVirtual{method,..}) if method.class==owner && method.name=="onBackPressed" && method.descriptor=="()V")
    }).ok_or_else(||dex_error(format!("missing {owner} back-key handler")))?;
    *dispatch = Op(InvokeDirect {
        registers: vec![p(0)],
        method: call(owner, "shirazBackKey", "()V"),
    });
    let mut back = implementation(
        "shirazBackKey",
        "()V",
        2,
        vec![
            virtual_call(owner, NAME, GET, &[p(0)]),
            Op(MoveResultObject { dest: v(0) }),
            Op(InstanceOf {
                dest: v(1),
                src: v(0),
                class: REAL.into(),
            }),
            Op(IfEqz {
                reg: v(1),
                offset: label("legacy"),
            }),
            Op(CheckCast {
                dest: v(0),
                class: REAL.into(),
            }),
            virtual_call(REAL, "dispatchOnBackInvoked", "()Z", &[v(0)]),
            Op(MoveResult { dest: v(0) }),
            Op(IfNez {
                reg: v(0),
                offset: label("done"),
            }),
            SmaliOp::Label(label("legacy")),
            virtual_call(owner, "onBackPressed", "()V", &[p(0)]),
            SmaliOp::Label(label("done")),
            Op(ReturnVoid),
        ],
    );
    back.modifiers = vec![Modifier::Private];
    class.methods.push(back);
    Ok(())
}
