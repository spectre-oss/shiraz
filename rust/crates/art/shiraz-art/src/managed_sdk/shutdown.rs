// SPDX-License-Identifier: GPL-3.0-only
//! During final process teardown, quitting a MessageQueue cannot wake a
//! callback waiting on a semaphore. Give callbacks a second to finish, then
//! request cancellation from a daemon, outside the main thread and registry
//! lock. A network callback may consume the first interrupt and resume its
//! wait. Retry once per second within the shutdown budget. The original
//! owner still waits for completion with its own hard deadline.
use super::{dex::*, dex_error, worker::WORKER};
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, ObjectIdentifier, SmaliClass, SmaliMethod,
    SmaliOp::{self, Op},
};

const TASK: &str = "Landroid/os/ShirazHandlerShutdown;";
const THREAD: &str = "Ljava/lang/Thread;";
const ARRAY: &str = "[Landroid/os/HandlerThread;";
const START: &str = "([Landroid/os/HandlerThread;J)V";

fn now() -> SmaliOp {
    Op(InvokeStatic {
        registers: vec![],
        method: call("Ljava/lang/System;", "nanoTime", "()J"),
    })
}

fn schedule() -> SmaliMethod {
    let mut m = implementation(
        "schedule",
        START,
        2,
        vec![
            Op(ConstWide16 {
                dest: v(0),
                value: 2000,
            }),
            Op(CmpLong {
                dest: v(0),
                src1: p(1),
                src2: v(0),
            }),
            Op(IfLtz {
                reg: v(0),
                offset: label("end"),
            }),
            Op(ArrayLength {
                dest: v(0),
                array: p(0),
            }),
            Op(IfEqz {
                reg: v(0),
                offset: label("end"),
            }),
            Op(NewInstance {
                dest: v(0),
                class: TASK.into(),
            }),
            Op(InvokeDirect {
                registers: vec![v(0), p(0), p(1), p(2)],
                method: call(TASK, "<init>", START),
            }),
            Op(Const4 {
                dest: v(1),
                value: 1,
            }),
            virtual_call(THREAD, "setDaemon", "(Z)V", &[v(0), v(1)]),
            virtual_call(THREAD, "start", "()V", &[v(0)]),
            SmaliOp::Label(label("end")),
            Op(ReturnVoid),
        ],
    );
    m.modifiers = vec![Modifier::Static];
    m
}

pub(super) fn task() -> SmaliClass {
    let workers = || member(TASK, "workers", ARRAY);
    let deadline = || member(TASK, "deadline", "J");
    let mut init = implementation(
        "<init>",
        START,
        4,
        vec![
            Op(InvokeDirect {
                registers: vec![p(0)],
                method: call(THREAD, "<init>", "()V"),
            }),
            Op(IPutObject {
                src: p(1),
                object: p(0),
                field: workers(),
            }),
            Op(ConstWide32 {
                dest: v(0),
                value: 1_000_000,
            }),
            Op(MulLong {
                dest: v(0),
                src1: p(2),
                src2: v(0),
            }),
            now(),
            Op(MoveResultWide { dest: v(2) }),
            Op(AddLong {
                dest: v(0),
                src1: v(0),
                src2: v(2),
            }),
            Op(IPutWide {
                src: v(0),
                object: p(0),
                field: deadline(),
            }),
            Op(ReturnVoid),
        ],
    );
    init.modifiers.push(Modifier::Constructor);
    let run = implementation(
        "run",
        "()V",
        6,
        vec![
            SmaliOp::Label(label("wait")),
            Op(ConstWide16 {
                dest: v(0),
                value: 1000,
            }),
            Op(InvokeStatic {
                registers: vec![v(0), v(1)],
                method: call(THREAD, "sleep", "(J)V"),
            }),
            Op(IGetWide {
                dest: v(0),
                object: p(0),
                field: deadline(),
            }),
            now(),
            Op(MoveResultWide { dest: v(2) }),
            Op(SubLong {
                dest: v(0),
                src1: v(0),
                src2: v(2),
            }),
            Op(ConstWide16 {
                dest: v(2),
                value: 0,
            }),
            Op(CmpLong {
                dest: v(0),
                src1: v(0),
                src2: v(2),
            }),
            Op(IfLez {
                reg: v(0),
                offset: label("end"),
            }),
            Op(IGetObject {
                dest: v(0),
                object: p(0),
                field: workers(),
            }),
            Op(ArrayLength {
                dest: v(1),
                array: v(0),
            }),
            Op(Const4 {
                dest: v(2),
                value: 0,
            }),
            Op(Const4 {
                dest: v(5),
                value: 0,
            }),
            SmaliOp::Label(label("next")),
            Op(IfGe {
                reg1: v(2),
                reg2: v(1),
                offset: label("retry"),
            }),
            Op(AGetObject {
                dest: v(3),
                array: v(0),
                index: v(2),
            }),
            virtual_call(WORKER, "shirazActive", "()Z", &[v(3)]),
            Op(MoveResult { dest: v(4) }),
            Op(IfEqz {
                reg: v(4),
                offset: label("advance"),
            }),
            Op(Const4 {
                dest: v(5),
                value: 1,
            }),
            Op(IPutBoolean {
                src: v(5),
                object: v(3),
                field: member(WORKER, "shirazShutdownInterrupt", "Z"),
            }),
            virtual_call(THREAD, "interrupt", "()V", &[v(3)]),
            SmaliOp::Label(label("advance")),
            Op(AddIntLit8 {
                dest: v(2),
                src: v(2),
                literal: 1,
            }),
            Op(Goto {
                offset: label("next"),
            }),
            SmaliOp::Label(label("retry")),
            Op(IfNez {
                reg: v(5),
                offset: label("wait"),
            }),
            SmaliOp::Label(label("end")),
            Op(ReturnVoid),
        ],
    );
    SmaliClass {
        name: ObjectIdentifier::from_jni_type(TASK),
        modifiers: vec![Modifier::Final],
        super_class: ObjectIdentifier::from_jni_type(THREAD),
        implements: vec![],
        source: None,
        file_path: None,
        annotations: vec![],
        fields: vec![
            field("workers", ARRAY, Modifier::Private),
            field("deadline", "J", Modifier::Private),
        ],
        methods: vec![init, schedule(), run],
    }
}

pub(super) fn extend(shutdown: &mut SmaliMethod) -> Result<()> {
    let (index, array) = shutdown
        .ops
        .iter()
        .enumerate()
        .find_map(|(i, op)| match op {
            Op(CheckCast { dest, class }) if class == ARRAY => Some((i, dest.clone())),
            _ => None,
        })
        .ok_or_else(|| dex_error("missing HandlerThread snapshot"))?;
    let schedule_at = shutdown
        .ops
        .iter()
        .enumerate()
        .skip(index + 1)
        .find_map(|(i, op)| {
            matches!(op, Op(ArrayLength { array: src, .. }) if *src == array).then_some(i)
        })
        .ok_or_else(|| dex_error("missing HandlerThread iteration"))?;
    shutdown.ops.insert(
        schedule_at,
        Op(InvokeStatic {
            registers: vec![array, p(0), p(1)],
            method: call(TASK, "schedule", START),
        }),
    );
    Ok(())
}
