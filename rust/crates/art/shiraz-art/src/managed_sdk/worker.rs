// SPDX-License-Identifier: GPL-3.0-only
//! A HandlerThread subclass can run its own loop in onLooperPrepared and
//! restart it every time it returns. After process shutdown, next() always
//! returns null. Allow normal loop exit, then unwind a repeated entry on the
//! closed queue through the worker's existing finally block. Never detach a
//! worker or suppress the deadline for a callback that is still running.
use super::{dex::*, dex_error, looper::LOOPER};
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    CatchDirective, Modifier, ObjectIdentifier, SmaliClass, SmaliMethod,
    SmaliOp::{self, Op},
    TryRange,
};

pub(super) const WORKER: &str = "Landroid/os/HandlerThread;";
const STOP: &str = "Landroid/os/ShirazLoopExit;";
const THROWABLE: &str = "Ljava/lang/Throwable;";
const THREAD: &str = "Ljava/lang/Thread;";

pub(super) fn exit_type() -> SmaliClass {
    let mut init = implementation(
        "<init>",
        "()V",
        0,
        vec![
            Op(InvokeDirect {
                registers: vec![p(0)],
                method: call(THROWABLE, "<init>", "()V"),
            }),
            Op(ReturnVoid),
        ],
    );
    init.modifiers.push(Modifier::Constructor);
    SmaliClass {
        name: ObjectIdentifier::from_jni_type(STOP),
        modifiers: vec![Modifier::Final],
        super_class: ObjectIdentifier::from_jni_type(THROWABLE),
        implements: vec![],
        source: None,
        file_path: None,
        annotations: vec![],
        fields: vec![],
        methods: vec![init],
    }
}

fn loops() -> SmaliMethod {
    let mut m = implementation(
        "shirazRunLoops",
        "()V",
        2,
        vec![
            SmaliOp::Label(label("begin")),
            virtual_call(WORKER, "onLooperPrepared", "()V", &[p(0)]),
            Op(InvokeStatic {
                registers: vec![],
                method: call(LOOPER, "loop", "()V"),
            }),
            SmaliOp::Label(label("end")),
            Op(ReturnVoid),
            SmaliOp::Label(label("finished")),
            Op(MoveException { dest: v(0) }),
            Op(ReturnVoid),
            // An interruptible Kotlin callback can propagate the checked
            // InterruptedException through Handler.dispatchMessage. Consume
            // it only when this specific worker was cancelled by teardown.
            SmaliOp::Label(label("interrupted")),
            Op(MoveException { dest: v(0) }),
            Op(IGetBoolean {
                dest: v(1),
                object: p(0),
                field: member(WORKER, "shirazShutdownInterrupt", "Z"),
            }),
            Op(IfEqz {
                reg: v(1),
                offset: label("rethrow"),
            }),
            Op(ReturnVoid),
            SmaliOp::Label(label("rethrow")),
            Op(Throw { src: v(0) }),
            SmaliOp::Catch(CatchDirective::Catch {
                exception: "Ljava/lang/InterruptedException;".into(),
                try_range: TryRange {
                    start: label("begin"),
                    end: label("end"),
                },
                handler: label("interrupted"),
            }),
            SmaliOp::Catch(CatchDirective::Catch {
                exception: STOP.into(),
                try_range: TryRange {
                    start: label("begin"),
                    end: label("end"),
                },
                handler: label("finished"),
            }),
        ],
    );
    m.modifiers = vec![Modifier::Private];
    m
}

fn before_loop() -> SmaliMethod {
    let done = || label("done");
    let mut m = implementation(
        "shirazBeforeLoop",
        "()V",
        3,
        vec![
            Op(SGetBoolean {
                dest: v(0),
                field: member(WORKER, "shuttingDown", "Z"),
            }),
            Op(IfEqz {
                reg: v(0),
                offset: done(),
            }),
            Op(InvokeStatic {
                registers: vec![],
                method: call(THREAD, "currentThread", "()Ljava/lang/Thread;"),
            }),
            Op(MoveResultObject { dest: v(0) }),
            Op(InstanceOf {
                dest: v(1),
                src: v(0),
                class: WORKER.into(),
            }),
            Op(IfEqz {
                reg: v(1),
                offset: done(),
            }),
            Op(CheckCast {
                dest: v(0),
                class: WORKER.into(),
            }),
            Op(MoveObject {
                dest: v(2),
                src: v(0),
            }),
            Op(IGetObject {
                dest: v(0),
                object: v(0),
                field: member(WORKER, "looper", LOOPER),
            }),
            Op(IfEqz {
                reg: v(0),
                offset: done(),
            }),
            virtual_call(LOOPER, "shirazUsesBlockingLoop", "()Z", &[v(0)]),
            Op(MoveResult { dest: v(1) }),
            Op(IfNez {
                reg: v(1),
                offset: done(),
            }),
            virtual_call(LOOPER, "shirazIsQuitting", "()Z", &[v(0)]),
            Op(MoveResult { dest: v(1) }),
            Op(IfEqz {
                reg: v(1),
                offset: done(),
            }),
            // Some loops catch every Throwable and retry. A second attempt
            // after cancellation cannot dispatch a message. Park permanently
            // in the runtime until DedicatedProcess exits, instead of spinning.
            Op(IGetBoolean {
                dest: v(0),
                object: v(2),
                field: member(WORKER, "shirazCancelled", "Z"),
            }),
            Op(IfEqz {
                reg: v(0),
                offset: label("cancel"),
            }),
            Op(IPutBoolean {
                src: v(0),
                object: v(2),
                field: member(WORKER, "shirazParked", "Z"),
            }),
            SmaliOp::Label(label("park")),
            Op(InvokeStatic {
                registers: vec![],
                method: call(THREAD, "interrupted", "()Z"),
            }),
            Op(InvokeStatic {
                registers: vec![],
                method: call("Ljava/util/concurrent/locks/LockSupport;", "park", "()V"),
            }),
            Op(Goto {
                offset: label("park"),
            }),
            SmaliOp::Label(label("cancel")),
            Op(Const4 {
                dest: v(0),
                value: 1,
            }),
            Op(IPutBoolean {
                src: v(0),
                object: v(2),
                field: member(WORKER, "shirazCancelled", "Z"),
            }),
            Op(NewInstance {
                dest: v(0),
                class: STOP.into(),
            }),
            Op(InvokeDirect {
                registers: vec![v(0)],
                method: call(STOP, "<init>", "()V"),
            }),
            Op(Throw { src: v(0) }),
            SmaliOp::Label(done()),
            Op(ReturnVoid),
        ],
    );
    m.modifiers = vec![Modifier::Static];
    m
}

pub(super) fn looper(class: &mut SmaliClass) -> Result<()> {
    method(class, "loop", "()V")?.ops.insert(
        0,
        Op(InvokeStatic {
            registers: vec![],
            method: call(WORKER, "shirazBeforeLoop", "()V"),
        }),
    );
    Ok(())
}

pub(super) fn extend(class: &mut SmaliClass) -> Result<()> {
    let closing = class
        .fields
        .iter_mut()
        .find(|f| f.name == "shuttingDown")
        .ok_or_else(|| dex_error("missing HandlerThread shutdown flag"))?;
    if !closing.modifiers.contains(&Modifier::Volatile) {
        closing.modifiers.push(Modifier::Volatile);
    }
    let run = method(class, "run", "()V")?;
    let prepared = call(WORKER, "onLooperPrepared", "()V");
    let dispatch = call(LOOPER, "loop", "()V");
    let i = run
        .ops
        .windows(2)
        .position(|pair| {
            matches!(
                pair,
                [Op(InvokeVirtual { method: a, .. }), Op(InvokeStatic { method: b, .. })]
                    if *a == prepared && *b == dispatch
            )
        })
        .ok_or_else(|| dex_error("missing HandlerThread message loop"))?;
    run.ops.splice(
        i..i + 2,
        [Op(InvokeDirect {
            registers: vec![p(0)],
            method: call(WORKER, "shirazRunLoops", "()V"),
        })],
    );
    let shutdown = method(class, "shirazShutdown", "(J)V")?;
    super::shutdown::extend(shutdown)?;
    let is_alive = call(WORKER, "isAlive", "()Z");
    let alive = shutdown
        .ops
        .iter_mut()
        .find(|op| matches!(op, Op(InvokeVirtual { method, .. }) if *method == is_alive))
        .ok_or_else(|| dex_error("missing HandlerThread shutdown wait"))?;
    let Op(InvokeVirtual { registers, .. }) = alive else {
        unreachable!()
    };
    *alive = Op(InvokeDirect {
        registers: std::mem::take(registers),
        method: call(WORKER, "shirazActive", "()Z"),
    });
    // A parked worker never goes back to guest code. All other workers
    // must finish their finally blocks within the original timeout.
    let mut active = implementation(
        "shirazActive",
        "()Z",
        1,
        vec![
            Op(IGetBoolean {
                dest: v(0),
                object: p(0),
                field: member(WORKER, "shirazParked", "Z"),
            }),
            Op(IfEqz {
                reg: v(0),
                offset: label("check"),
            }),
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            Op(Return { src: v(0) }),
            SmaliOp::Label(label("check")),
            virtual_call(WORKER, "isAlive", "()Z", &[p(0)]),
            Op(MoveResult { dest: v(0) }),
            Op(Return { src: v(0) }),
        ],
    );
    active.modifiers = vec![Modifier::Private];
    let mut parked = field("shirazParked", "Z", Modifier::Private);
    parked.modifiers.push(Modifier::Volatile);
    class
        .fields
        .extend([parked, field("shirazCancelled", "Z", Modifier::Private)]);
    class
        .fields
        .push(field("shirazShutdownInterrupt", "Z", Modifier::Volatile));
    class.methods.extend([loops(), before_loop(), active]);
    Ok(())
}
