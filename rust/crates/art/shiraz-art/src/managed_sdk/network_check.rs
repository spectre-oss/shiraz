// SPDX-License-Identifier: GPL-3.0-only
//! A route and a configured proxy do not establish Internet connectivity.
//! On explicit request, check one HTTPS origin in the confined VM, with the
//! same resolver, trust store, proxy and kernel policy as the app. No redirects,
//! cookies from the app, automatic background traffic, or response bodies.
use super::{dex::*, dex_error};
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    CatchDirective, Modifier, SmaliClass, SmaliMethod,
    SmaliOp::{self, Op},
    TryRange,
};

pub(super) const CAPS: &str = "Landroid/net/NetworkCapabilities;";
const URL: &str = "Ljava/net/URL;";
const HTTP: &str = "Ljava/net/HttpURLConnection;";
const TLS: &str = "Ljavax/net/ssl/HttpsURLConnection;";
const OUT: &str = "Ljava/io/PrintStream;";
const CLOCK: &str = "Landroid/os/SystemClock;";
const STAMP: &str = "shirazCheckedAt";
const CHECK: &str = "shirazCheckNetwork";

pub(super) fn before_main_loop(class: &mut SmaliClass, origin: &str) -> Result<()> {
    // At this point ActivityRunner has installed its normal TLS provider. No
    // app classes have run. Do the opt-in check once before UI dispatch.
    let prepare = method(class, "prepareMainLooper", "()V")?;
    prepare.locals = prepare.locals.max(1);
    prepare.ops.splice(
        0..0,
        [
            Op(ConstString {
                dest: v(0),
                value: origin.into(),
            }),
            Op(InvokeStatic {
                registers: vec![v(0)],
                method: call(CAPS, CHECK, "(Ljava/lang/String;)V"),
            }),
        ],
    );
    Ok(())
}

fn elapsed() -> SmaliOp {
    Op(InvokeStatic {
        registers: vec![],
        method: call(CLOCK, "elapsedRealtime", "()J"),
    })
}

fn probe() -> SmaliMethod {
    let mut ops = vec![
        Op(Const4 {
            dest: v(0),
            value: 0,
        }),
        Op(Const4 {
            dest: v(1),
            value: -1,
        }),
        SmaliOp::Label(label("request")),
        Op(NewInstance {
            dest: v(2),
            class: URL.into(),
        }),
        Op(InvokeDirect {
            registers: vec![v(2), p(0)],
            method: call(URL, "<init>", "(Ljava/lang/String;)V"),
        }),
        virtual_call(URL, "openConnection", "()Ljava/net/URLConnection;", &[v(2)]),
        Op(MoveResultObject { dest: v(2) }),
        Op(CheckCast {
            dest: v(2),
            class: TLS.into(),
        }),
        Op(MoveObject {
            dest: v(0),
            src: v(2),
        }),
        Op(Const16 {
            dest: v(2),
            value: 3000,
        }),
        virtual_call(HTTP, "setConnectTimeout", "(I)V", &[v(0), v(2)]),
        virtual_call(HTTP, "setReadTimeout", "(I)V", &[v(0), v(2)]),
        Op(Const4 {
            dest: v(2),
            value: 0,
        }),
        virtual_call(HTTP, "setInstanceFollowRedirects", "(Z)V", &[v(0), v(2)]),
        virtual_call(HTTP, "setUseCaches", "(Z)V", &[v(0), v(2)]),
        Op(ConstString {
            dest: v(2),
            value: "HEAD".into(),
        }),
        virtual_call(
            HTTP,
            "setRequestMethod",
            "(Ljava/lang/String;)V",
            &[v(0), v(2)],
        ),
        virtual_call(HTTP, "getResponseCode", "()I", &[v(0)]),
        Op(MoveResult { dest: v(1) }),
        SmaliOp::Label(label("response")),
        Op(Goto {
            offset: label("close"),
        }),
        SmaliOp::Label(label("failed")),
        Op(MoveException { dest: v(2) }),
        // The preflight runs before any app classes. Report only the
        // platform exception type. Messages can include addresses, proxy
        // details or certificate contents.
        virtual_call(
            "Ljava/lang/Object;",
            "getClass",
            "()Ljava/lang/Class;",
            &[v(2)],
        ),
        Op(MoveResultObject { dest: v(2) }),
        virtual_call(
            "Ljava/lang/Class;",
            "getName",
            "()Ljava/lang/String;",
            &[v(2)],
        ),
        Op(MoveResultObject { dest: v(2) }),
        Op(SGetObject {
            dest: v(3),
            field: member("Ljava/lang/System;", "err", OUT),
        }),
        Op(ConstString {
            dest: v(4),
            value: "SHIRAZ_NETWORK_ERROR type=".into(),
        }),
        virtual_call(OUT, "print", "(Ljava/lang/String;)V", &[v(3), v(4)]),
        virtual_call(OUT, "println", "(Ljava/lang/String;)V", &[v(3), v(2)]),
        SmaliOp::Label(label("close")),
        Op(IfEqz {
            reg: v(0),
            offset: label("report"),
        }),
        virtual_call(HTTP, "disconnect", "()V", &[v(0)]),
        SmaliOp::Label(label("report")),
        Op(SGetObject {
            dest: v(0),
            field: member("Ljava/lang/System;", "err", OUT),
        }),
        Op(ConstString {
            dest: v(2),
            value: "SHIRAZ_NETWORK_CHECK status=".into(),
        }),
        virtual_call(OUT, "print", "(Ljava/lang/String;)V", &[v(0), v(2)]),
        virtual_call(OUT, "println", "(I)V", &[v(0), v(1)]),
        Op(Const16 {
            dest: v(2),
            value: 200,
        }),
        Op(IfLt {
            reg1: v(1),
            reg2: v(2),
            offset: label("done"),
        }),
        Op(Const16 {
            dest: v(2),
            value: 300,
        }),
        Op(IfGe {
            reg1: v(1),
            reg2: v(2),
            offset: label("done"),
        }),
        elapsed(),
        Op(MoveResultWide { dest: v(0) }),
        Op(SPutWide {
            src: v(0),
            field: member(CAPS, STAMP, "J"),
        }),
        SmaliOp::Label(label("done")),
        Op(ReturnVoid),
    ];
    ops.push(SmaliOp::Catch(CatchDirective::Catch {
        exception: "Ljava/io/IOException;".into(),
        try_range: TryRange {
            start: label("request"),
            end: label("response"),
        },
        handler: label("failed"),
    }));
    let mut method = implementation(CHECK, "(Ljava/lang/String;)V", 5, ops);
    method.modifiers.push(Modifier::Static);
    method
}

pub(super) fn capabilities(class: &mut SmaliClass) -> Result<()> {
    // Expose successful validation to both getNetworkCapabilities and network
    // callbacks through the same snapshot. Expire this one-shot evidence
    // after five minutes. Never turn a missing route into a connected one.
    let mut stamp = field(STAMP, "J", Modifier::Private);
    stamp
        .modifiers
        .extend([Modifier::Static, Modifier::Volatile]);
    class.fields.push(stamp);
    class.methods.push(probe());
    let signature = "(I)Landroid/net/NetworkCapabilities;";
    let host = method(class, "shirazHost", signature)?;
    if !host.modifiers.contains(&Modifier::Static) {
        return Err(dex_error("expected static host capability factory"));
    }
    host.name = "shirazRoute".into();
    host.modifiers = vec![Modifier::Private, Modifier::Static];
    let mut checked = implementation(
        "shirazHost",
        signature,
        6,
        vec![
            Op(InvokeStatic {
                registers: vec![p(0)],
                method: call(CAPS, "shirazRoute", signature),
            }),
            Op(MoveResultObject { dest: v(0) }),
            Op(SGetWide {
                dest: v(1),
                field: member(CAPS, STAMP, "J"),
            }),
            Op(ConstWide16 {
                dest: v(3),
                value: 0,
            }),
            Op(CmpLong {
                dest: v(5),
                src1: v(1),
                src2: v(3),
            }),
            Op(IfLez {
                reg: v(5),
                offset: label("done"),
            }),
            elapsed(),
            Op(MoveResultWide { dest: v(3) }),
            Op(SubLong {
                dest: v(3),
                src1: v(3),
                src2: v(1),
            }),
            Op(ConstWide32 {
                dest: v(1),
                value: 300_000,
            }),
            Op(CmpLong {
                dest: v(5),
                src1: v(3),
                src2: v(1),
            }),
            Op(IfGez {
                reg: v(5),
                offset: label("done"),
            }),
            Op(Const16 {
                dest: v(1),
                value: 16,
            }), // NET_CAPABILITY_VALIDATED
            virtual_call(CAPS, "addCapability", signature, &[v(0), v(1)]),
            SmaliOp::Label(label("done")),
            Op(ReturnObject { src: v(0) }),
        ],
    );
    checked.modifiers.push(Modifier::Static);
    class.methods.push(checked);
    Ok(())
}
