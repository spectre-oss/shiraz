// SPDX-License-Identifier: GPL-3.0-only
//! API 30 window insets. Share the controller between a window and its
//! children and translate system bar changes to the existing View flags.

use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, ObjectIdentifier, SmaliClass, SmaliMethod,
    SmaliOp::{self, Op},
};

use super::{VIEW, WINDOW, dex::*};
use crate::Result;

const CONTROLLER: &str = "Lshiraz/runtime/InsetsController;";
const INTERFACE: &str = "Landroid/view/WindowInsetsController;";
const LISTENER: &str = "Landroid/view/WindowInsetsController$OnControllableInsetsChangedListener;";
const ANIMATION: &str = "Landroid/view/WindowInsetsAnimationControlListener;";
const GET: &str = "()Landroid/view/WindowInsetsController;";
const CONSTRUCT: &str = "(Landroid/view/View;)V";
const SET: &str = "Ljava/util/HashSet;";

pub(super) fn window(class: &mut SmaliClass) -> Result<()> {
    replace(
        class,
        implementation(
            "getInsetsController",
            GET,
            1,
            vec![
                virtual_call(WINDOW, "getDecorView", "()Landroid/view/View;", &[p(0)]),
                Op(MoveResultObject { dest: v(0) }),
                virtual_call(VIEW, "getWindowInsetsController", GET, &[v(0)]),
                Op(MoveResultObject { dest: v(0) }),
                Op(ReturnObject { src: v(0) }),
            ],
        ),
    )
}

pub(super) fn view(class: &mut SmaliClass) -> Result<()> {
    class
        .fields
        .push(field("shirazInsets", CONTROLLER, Modifier::Private));
    let instance = || member(VIEW, "shirazInsets", CONTROLLER);
    replace(
        class,
        implementation(
            "getWindowInsetsController",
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
                    class: CONTROLLER.into(),
                }),
                Op(InvokeDirect {
                    registers: vec![v(1), v(0)],
                    method: call(CONTROLLER, "<init>", CONSTRUCT),
                }),
                Op(IPutObject {
                    src: v(1),
                    object: v(0),
                    field: instance(),
                }),
                SmaliOp::Label(label("ready")),
                Op(ReturnObject { src: v(1) }),
            ],
        ),
    )
}

fn constructor() -> SmaliMethod {
    let mut init = implementation(
        "<init>",
        CONSTRUCT,
        1,
        vec![
            Op(InvokeDirect {
                registers: vec![p(0)],
                method: call("Ljava/lang/Object;", "<init>", "()V"),
            }),
            Op(IPutObject {
                src: p(1),
                object: p(0),
                field: member(CONTROLLER, "root", VIEW),
            }),
            Op(Const4 {
                dest: v(0),
                value: 1,
            }),
            Op(IPut {
                src: v(0),
                object: p(0),
                field: member(CONTROLLER, "behavior", "I"),
            }),
            Op(NewInstance {
                dest: v(0),
                class: SET.into(),
            }),
            Op(InvokeDirect {
                registers: vec![v(0)],
                method: call(SET, "<init>", "()V"),
            }),
            Op(IPutObject {
                src: v(0),
                object: p(0),
                field: member(CONTROLLER, "listeners", SET),
            }),
            Op(ReturnVoid),
        ],
    );
    init.modifiers.push(Modifier::Constructor);
    init
}

fn int_getter(method: &str, name: &str) -> SmaliMethod {
    implementation(
        method,
        "()I",
        1,
        vec![
            Op(IGet {
                dest: v(0),
                object: p(0),
                field: member(CONTROLLER, name, "I"),
            }),
            Op(Return { src: v(0) }),
        ],
    )
}

fn read_ui_flags() -> Vec<SmaliOp> {
    vec![
        Op(IGetObject {
            dest: v(0),
            object: p(0),
            field: member(CONTROLLER, "root", VIEW),
        }),
        virtual_call(VIEW, "getSystemUiVisibility", "()I", &[v(0)]),
        Op(MoveResult { dest: v(1) }),
    ]
}

fn apply_ui_flags(ops: &mut Vec<SmaliOp>) {
    ops.extend([
        virtual_call(VIEW, "setSystemUiVisibility", "(I)V", &[v(0), v(1)]),
        virtual_call(VIEW, "requestApplyInsets", "()V", &[v(0)]),
        Op(ReturnVoid),
    ]);
}

fn change_visibility(hide: bool) -> SmaliMethod {
    let mut ops = read_ui_flags();
    // Insets Type.statusBars -> SYSTEM_UI_FLAG_FULLSCREEN, navigationBars
    // -> SYSTEM_UI_FLAG_HIDE_NAVIGATION. Leave all unrelated bits intact.
    for (name, kind, flag) in [("status", 1, 4), ("navigation", 2, 2)] {
        ops.extend([
            Op(AndIntLit16 {
                dest: v(2),
                src: p(1),
                literal: kind,
            }),
            Op(IfEqz {
                reg: v(2),
                offset: label(name),
            }),
            Op(if hide {
                OrIntLit16 {
                    dest: v(1),
                    src: v(1),
                    literal: flag,
                }
            } else {
                AndIntLit16 {
                    dest: v(1),
                    src: v(1),
                    literal: !flag,
                }
            }),
            SmaliOp::Label(label(name)),
        ]);
    }
    apply_ui_flags(&mut ops);
    implementation(if hide { "hide" } else { "show" }, "(I)V", 3, ops)
}

fn appearance() -> SmaliMethod {
    let mut ops = read_ui_flags();
    let appearance = || member(CONTROLLER, "appearance", "I");
    // old & !mask | (appearance & mask)
    ops.extend([
        Op(IGet {
            dest: v(2),
            object: p(0),
            field: appearance(),
        }),
        Op(NotInt {
            dest: v(3),
            src: p(2),
        }),
        Op(AndInt {
            dest: v(2),
            src1: v(2),
            src2: v(3),
        }),
        Op(AndInt {
            dest: v(3),
            src1: p(1),
            src2: p(2),
        }),
        Op(OrInt {
            dest: v(2),
            src1: v(2),
            src2: v(3),
        }),
        Op(IPut {
            src: v(2),
            object: p(0),
            field: appearance(),
        }),
    ]);
    for (name, mask, flag) in [("status", 8, 8192), ("navigation", 16, 16)] {
        ops.extend([
            Op(AndIntLit16 {
                dest: v(3),
                src: p(2),
                literal: mask,
            }),
            Op(IfEqz {
                reg: v(3),
                offset: label(name),
            }),
            Op(AndIntLit16 {
                dest: v(1),
                src: v(1),
                literal: !flag,
            }),
            Op(AndIntLit16 {
                dest: v(3),
                src: v(2),
                literal: mask,
            }),
            Op(IfEqz {
                reg: v(3),
                offset: label(name),
            }),
            Op(OrIntLit16 {
                dest: v(1),
                src: v(1),
                literal: flag,
            }),
            SmaliOp::Label(label(name)),
        ]);
    }
    apply_ui_flags(&mut ops);
    implementation("setSystemBarsAppearance", "(II)V", 4, ops)
}

fn listener(add: bool) -> SmaliMethod {
    let action = if add { "add" } else { "remove" };
    let mut ops = vec![
        Op(IGetObject {
            dest: v(0),
            object: p(0),
            field: member(CONTROLLER, "listeners", SET),
        }),
        virtual_call(SET, action, "(Ljava/lang/Object;)Z", &[v(0), p(1)]),
    ];
    if add {
        ops.extend([
            Op(MoveResult { dest: v(0) }),
            Op(IfEqz {
                reg: v(0),
                offset: label("done"),
            }),
            Op(Const4 {
                dest: v(0),
                value: 3,
            }),
            Op(InvokeInterface {
                registers: vec![p(1), p(0), v(0)],
                method: call(
                    LISTENER,
                    "onControllableInsetsChanged",
                    "(Landroid/view/WindowInsetsController;I)V",
                ),
            }),
            SmaliOp::Label(label("done")),
        ]);
    }
    ops.push(Op(ReturnVoid));
    implementation(
        &format!("{action}OnControllableInsetsChangedListener"),
        &format!("({LISTENER})V"),
        1,
        ops,
    )
}

// Shiraz does not own host system-bar surfaces. Follow the Android contract
// for a request that cannot be granted by cancelling it before onReady.
fn animation() -> SmaliMethod {
    implementation(
        "controlWindowInsetsAnimation",
        "(IJLandroid/view/animation/Interpolator;Landroid/os/CancellationSignal;Landroid/view/WindowInsetsAnimationControlListener;)V",
        1,
        vec![
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            Op(InvokeInterface {
                registers: vec![p(6), v(0)],
                method: call(
                    ANIMATION,
                    "onCancelled",
                    "(Landroid/view/WindowInsetsAnimationController;)V",
                ),
            }),
            Op(ReturnVoid),
        ],
    )
}

pub(super) fn controller() -> SmaliClass {
    SmaliClass {
        name: ObjectIdentifier::from_jni_type(CONTROLLER),
        modifiers: vec![Modifier::Public, Modifier::Final],
        super_class: ObjectIdentifier::from_jni_type("Ljava/lang/Object;"),
        implements: vec![ObjectIdentifier::from_jni_type(INTERFACE)],
        source: None,
        file_path: None,
        annotations: Vec::new(),
        fields: vec![
            field("root", VIEW, Modifier::Private),
            field("appearance", "I", Modifier::Private),
            field("behavior", "I", Modifier::Private),
            field("listeners", SET, Modifier::Private),
        ],
        methods: vec![
            constructor(),
            change_visibility(false),
            change_visibility(true),
            appearance(),
            int_getter("getSystemBarsAppearance", "appearance"),
            int_getter("getSystemBarsBehavior", "behavior"),
            implementation(
                "setSystemBarsBehavior",
                "(I)V",
                0,
                vec![
                    Op(IPut {
                        src: p(1),
                        object: p(0),
                        field: member(CONTROLLER, "behavior", "I"),
                    }),
                    Op(ReturnVoid),
                ],
            ),
            listener(true),
            listener(false),
            animation(),
        ],
    }
}

// A decor attached to the desktop window already has a stable Binder from
// ViewTreeObserver. Expose that very same identity to LayoutParams users.
// Getting the attributes must not create a decor or replace an explicit token.
pub(super) fn attributes(class: &mut SmaliClass) -> Result<()> {
    const PARAMS: &str = "Landroid/view/WindowManager$LayoutParams;";
    const GET_PARAMS: &str = "()Landroid/view/WindowManager$LayoutParams;";
    let token = || member(PARAMS, "token", "Landroid/os/IBinder;");
    replace(
        class,
        implementation(
            "getAttributes",
            GET_PARAMS,
            2,
            vec![
                Op(IGetObject {
                    dest: v(0),
                    object: p(0),
                    field: member(WINDOW, "attributes", PARAMS),
                }),
                Op(IGetObject {
                    dest: v(1),
                    object: v(0),
                    field: token(),
                }),
                Op(IfNez {
                    reg: v(1),
                    offset: label("done"),
                }),
                virtual_call(WINDOW, "peekDecorView", "()Landroid/view/View;", &[p(0)]),
                Op(MoveResultObject { dest: v(1) }),
                Op(IfEqz {
                    reg: v(1),
                    offset: label("done"),
                }),
                virtual_call(VIEW, "getWindowToken", "()Landroid/os/IBinder;", &[v(1)]),
                Op(MoveResultObject { dest: v(1) }),
                Op(IPutObject {
                    src: v(1),
                    object: v(0),
                    field: token(),
                }),
                SmaliOp::Label(label("done")),
                Op(ReturnObject { src: v(0) }),
            ],
        ),
    )
}
