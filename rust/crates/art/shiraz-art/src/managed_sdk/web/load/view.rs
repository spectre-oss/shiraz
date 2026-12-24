// SPDX-License-Identifier: GPL-3.0-only
//! Route network URLs to the app VM's asynchronous loader. Preserve local
//! loadUrl behavior, including the framework's app-storage checks.
use super::*;

const SINGLE: &str = "(Ljava/lang/String;)V";
const EXTRA: &str = "(Ljava/lang/String;Ljava/util/Map;)V";
const LOCAL: &str = "shirazLoadLocal";
const CANCEL: &str = "shirazCancelPage";
const TITLE: &str = "shirazPageTitle";
const APPLY: &str = "shirazApplyTitle";
const EXECUTOR: &str = "Ljava/util/concurrent/Executor;";

fn cancel() -> SmaliOp {
    virtual_call(VIEW, CANCEL, "()V", &[p(0)])
}

pub(super) fn extend(class: &mut SmaliClass) -> Result<()> {
    class.fields.push(field(CURRENT, TASK, Modifier::Private));
    class.fields.push(field(TITLE, STRING, Modifier::Private));
    class.methods.push(local_method(
        CANCEL,
        "()V",
        2,
        vec![
            Op(IGetObject {
                dest: v(0),
                object: p(0),
                field: member(VIEW, CURRENT, TASK),
            }),
            Op(IfEqz {
                reg: v(0),
                offset: label("end"),
            }),
            Op(Const4 {
                dest: v(1),
                value: 0,
            }),
            Op(IPutObject {
                src: v(1),
                object: p(0),
                field: member(VIEW, CURRENT, TASK),
            }),
            Op(Const4 {
                dest: v(1),
                value: 1,
            }),
            virtual_call(ASYNC, "cancel", "(Z)Z", &[v(0), v(1)]),
            Label(label("end")),
            Op(ReturnVoid),
        ],
    ));
    for (name, sig) in [
        ("destroy", "()V"),
        ("stopLoading", "()V"),
        ("loadDocumentInternal", DOCUMENT),
    ] {
        method(class, name, sig)?.ops.insert(0, cancel());
    }
    let local = method(class, "loadUrl", SINGLE)?;
    local.name = LOCAL.into();
    local.modifiers = vec![Modifier::Private];
    class.methods.push(implementation(
        "loadUrl",
        SINGLE,
        1,
        vec![
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            virtual_call(VIEW, "shirazNavigate", EXTRA, &[p(0), p(1), v(0)]),
            Op(ReturnVoid),
        ],
    ));
    replace(
        class,
        implementation(
            "loadUrl",
            EXTRA,
            0,
            vec![
                virtual_call(VIEW, "shirazNavigate", EXTRA, &[p(0), p(1), p(2)]),
                Op(ReturnVoid),
            ],
        ),
    )?;
    let mut ops = vec![
        Op(IGetBoolean {
            dest: v(0),
            object: p(0),
            field: member(VIEW, "destroyed", "Z"),
        }),
        Op(IfNez {
            reg: v(0),
            offset: label("end"),
        }),
        static_call(URL, "isNetworkUrl", "(Ljava/lang/String;)Z", &[p(1)]),
        Op(MoveResult { dest: v(0) }),
        Op(IfNez {
            reg: v(0),
            offset: label("network"),
        }),
        Op(InvokeDirect {
            registers: vec![p(0), p(1)],
            method: call(VIEW, LOCAL, SINGLE),
        }),
        Op(ReturnVoid),
        Label(label("network")),
        cancel(),
    ];
    ops.extend(construct(v(0), TASK, INIT, &[p(0), p(1), p(2)]));
    ops.extend([
        Op(IPutObject {
            src: v(0),
            object: p(0),
            field: member(VIEW, CURRENT, TASK),
        }),
        Op(SGetObject {
            dest: v(1),
            field: member(ASYNC, "THREAD_POOL_EXECUTOR", EXECUTOR),
        }),
        Op(Const4 {
            dest: v(2),
            value: 0,
        }),
        Op(NewArray {
            dest: v(2),
            size_reg: v(2),
            class: "[Ljava/lang/Object;".into(),
        }),
        virtual_call(
            ASYNC,
            "executeOnExecutor",
            "(Ljava/util/concurrent/Executor;[Ljava/lang/Object;)Landroid/os/AsyncTask;",
            &[v(0), v(1), v(2)],
        ),
        Label(label("end")),
        Op(ReturnVoid),
    ]);
    class
        .methods
        .push(local_method("shirazNavigate", EXTRA, 3, ops));
    title(class)?;
    let dom = "Landroid/webkit/ShirazWebDom;";
    class.methods.push(implementation(
        "findAll",
        "(Ljava/lang/String;)I",
        1,
        vec![
            Op(IGetObject {
                dest: v(0),
                object: p(0),
                field: member(VIEW, "dom", dom),
            }),
            virtual_call(
                dom,
                "countTextMatches",
                "(Ljava/lang/String;)I",
                &[v(0), p(1)],
            ),
            Op(MoveResult { dest: v(0) }),
            Op(Return { src: v(0) }),
        ],
    ));
    Ok(())
}

// The plain text branch normally clears the title. Consume an extracted
// title before recording the entry and dispatching onPageFinished, without
// synthesizing any HTML or enabling script execution.
fn title(class: &mut SmaliClass) -> Result<()> {
    let doc = method(class, "loadDocumentInternal", DOCUMENT)?;
    let at = doc.ops.iter().position(|op| {
        matches!(op, Op(IPutObject { field, .. }) if field.name == "title" && field.class == VIEW)
    }).ok_or_else(|| {
        super::super::super::dex_error("missing WebView document title initialization")
    })?;
    doc.ops
        .insert(at + 1, virtual_call(VIEW, APPLY, "()V", &[p(0)]));
    let mut apply = Vec::new();
    for (pending, name, ty) in [
        (TITLE, "title", STRING),
        (certificate::PENDING, certificate::NAME, certificate::CERT),
    ] {
        apply.extend([
            Op(IGetObject {
                dest: v(0),
                object: p(0),
                field: member(VIEW, pending, ty),
            }),
            Op(IPutObject {
                src: v(0),
                object: p(0),
                field: member(VIEW, name, ty),
            }),
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            Op(IPutObject {
                src: v(0),
                object: p(0),
                field: member(VIEW, pending, ty),
            }),
        ]);
    }
    apply.push(Op(ReturnVoid));
    class.methods.push(local_method(APPLY, "()V", 1, apply));
    Ok(())
}
