// SPDX-License-Identifier: GPL-3.0-only
//! Looper message logging. Capture the Printer once per dispatch. A callback
//! replacing its printer still receives the matching finish on the old one.
use super::{dex::*, dex_error};
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, SmaliClass, SmaliMethod,
    SmaliOp::{self, Op},
};

pub(super) const LOOPER: &str = "Landroid/os/Looper;";
const HANDLER: &str = "Landroid/os/Handler;";
const MESSAGE: &str = "Landroid/os/Message;";
const PRINTER: &str = "Landroid/util/Printer;";
const BUILDER: &str = "Ljava/lang/StringBuilder;";
const DISPATCH: &str = "(Landroid/os/Message;)V";
const LOGGED: &str = "(Landroid/os/Handler;Landroid/os/Message;)V";

fn line(start: bool) -> Vec<SmaliOp> {
    let end = if start { "start" } else { "end" };
    let prefix = if start {
        ">>>>> Dispatching to "
    } else {
        "<<<<< Finished to "
    };
    let append = |ty: &str| {
        virtual_call(
            BUILDER,
            "append",
            &format!("({ty}){BUILDER}"),
            &[v(1), v(2)],
        )
    };
    let mut ops = vec![
        Op(IfEqz {
            reg: v(0),
            offset: label(end),
        }),
        Op(NewInstance {
            dest: v(1),
            class: BUILDER.into(),
        }),
        Op(ConstString {
            dest: v(2),
            value: prefix.into(),
        }),
        Op(InvokeDirect {
            registers: vec![v(1), v(2)],
            method: call(BUILDER, "<init>", "(Ljava/lang/String;)V"),
        }),
        virtual_call(
            BUILDER,
            "append",
            "(Ljava/lang/Object;)Ljava/lang/StringBuilder;",
            &[v(1), p(1)],
        ),
        Op(ConstString {
            dest: v(2),
            value: " ".into(),
        }),
        append("Ljava/lang/String;"),
        virtual_call(MESSAGE, "getCallback", "()Ljava/lang/Runnable;", &[p(2)]),
        Op(MoveResultObject { dest: v(2) }),
        append("Ljava/lang/Object;"),
    ];
    if start {
        ops.extend([
            Op(ConstString {
                dest: v(2),
                value: ": ".into(),
            }),
            append("Ljava/lang/String;"),
            Op(IGet {
                dest: v(2),
                object: p(2),
                field: member(MESSAGE, "what", "I"),
            }),
            append("I"),
        ]);
    }
    ops.extend([
        virtual_call(BUILDER, "toString", "()Ljava/lang/String;", &[v(1)]),
        Op(MoveResultObject { dest: v(1) }),
        Op(InvokeInterface {
            registers: vec![v(0), v(1)],
            method: call(PRINTER, "println", "(Ljava/lang/String;)V"),
        }),
        SmaliOp::Label(label(end)),
    ]);
    ops
}

fn logged_dispatch() -> SmaliMethod {
    let mut ops = vec![Op(IGetObject {
        dest: v(0),
        object: p(0),
        field: member(LOOPER, "logging", PRINTER),
    })];
    ops.extend(line(true));
    ops.push(virtual_call(
        HANDLER,
        "dispatchMessage",
        DISPATCH,
        &[p(1), p(2)],
    ));
    ops.extend(line(false));
    ops.push(Op(ReturnVoid));
    let mut m = implementation("shirazDispatch", LOGGED, 3, ops);
    m.modifiers = vec![Modifier::Private];
    m
}

pub(super) fn extend(class: &mut SmaliClass) -> Result<()> {
    if class.methods.iter().any(|m| m.name == "setMessageLogging") {
        return Ok(());
    }
    let m = method(class, "dispatch", DISPATCH)?;
    // Keep the host timing, exception cleanup and Message recycling in place.
    let target = call(HANDLER, "dispatchMessage", DISPATCH);
    let Some(op) = m
        .ops
        .iter_mut()
        .find(|op| matches!(op, Op(InvokeVirtual { method, .. }) if *method == target))
    else {
        return Err(dex_error("missing Handler.dispatchMessage"));
    };
    let Op(InvokeVirtual { registers, .. }) = op else {
        unreachable!()
    };
    let mut args = vec![p(0)];
    args.append(registers);
    *op = Op(InvokeDirect {
        registers: args,
        method: call(LOOPER, "shirazDispatch", LOGGED),
    });
    let mut logging = field("logging", PRINTER, Modifier::Private);
    logging.modifiers.push(Modifier::Volatile);
    class.fields.push(logging);
    class.methods.push(implementation(
        "setMessageLogging",
        "(Landroid/util/Printer;)V",
        0,
        vec![
            Op(IPutObject {
                src: p(1),
                object: p(0),
                field: member(LOOPER, "logging", PRINTER),
            }),
            Op(ReturnVoid),
        ],
    ));
    class.methods.push(logged_dispatch());
    Ok(())
}
