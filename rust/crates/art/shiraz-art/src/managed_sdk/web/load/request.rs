// SPDX-License-Identifier: GPL-3.0-only
//! Snapshot the navigation on the UI thread. A response supplied by an app
//! interceptor works offline. Only the fallback HTTP handler opens sockets.
use super::*;

const CONTEXT: &str = "Landroid/content/Context;";
const REMOTE: &str = "shirazFetch";

pub(super) fn task() -> SmaliClass {
    let mut c = helper(TASK, ASYNC);
    c.implements.push(ObjectIdentifier::from_jni_type(REQUEST));
    for (name, ty) in [
        ("view", VIEW),
        ("url", STRING),
        ("headers", MAP),
        ("client", CLIENT),
        ("blocked", "Z"),
        ("agent", STRING),
        ("error", "I"),
        ("response", RESPONSE),
        ("title", STRING),
        (certificate::NAME, certificate::CERT),
        ("text", STRING),
    ] {
        c.fields.push(local_field(name, ty));
    }
    c.methods.extend([
        constructor(),
        run(),
        finish(),
        http::fetch(REMOTE),
        http::set_headers(),
        body::read_page(),
        certificate::capture(),
    ]);
    getters(&mut c);
    c
}

fn constructor() -> SmaliMethod {
    let mut ops = vec![
        Op(InvokeDirect {
            registers: vec![p(0)],
            method: call(ASYNC, "<init>", "()V"),
        }),
        write_object("view", VIEW, p(1)),
        write_object("url", STRING, p(2)),
        virtual_call(
            VIEW,
            "getWebViewClient",
            "()Landroid/webkit/WebViewClient;",
            &[p(1)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        write_object("client", CLIENT, v(0)),
        Op(IfNez {
            reg: p(3),
            offset: label("copy"),
        }),
        static_call(
            "Ljava/util/Collections;",
            "emptyMap",
            "()Ljava/util/Map;",
            &[],
        ),
        Op(MoveResultObject { dest: p(3) }),
        Label(label("copy")),
    ];
    ops.extend(construct(
        v(0),
        "Ljava/util/LinkedHashMap;",
        "(Ljava/util/Map;)V",
        &[p(3)],
    ));
    ops.extend([
        static_call(
            "Ljava/util/Collections;",
            "unmodifiableMap",
            "(Ljava/util/Map;)Ljava/util/Map;",
            &[v(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        write_object("headers", MAP, v(0)),
        virtual_call(
            VIEW,
            "getSettings",
            "()Landroid/webkit/WebSettings;",
            &[p(1)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        virtual_call(
            SETTINGS,
            "getUserAgentString",
            "()Ljava/lang/String;",
            &[v(0)],
        ),
        Op(MoveResultObject { dest: v(1) }),
        write_object("agent", STRING, v(1)),
        virtual_call(SETTINGS, "getBlockNetworkLoads", "()Z", &[v(0)]),
        Op(MoveResult { dest: v(1) }),
        Op(IfNez {
            reg: v(1),
            offset: label("block"),
        }),
        virtual_call(SETTINGS, "getCacheMode", "()I", &[v(0)]),
        Op(MoveResult { dest: v(1) }),
        Op(Const4 {
            dest: v(2),
            value: 3,
        }),
        Op(IfEq {
            reg1: v(1),
            reg2: v(2),
            offset: label("block"),
        }),
        virtual_call(VIEW, "getContext", "()Landroid/content/Context;", &[p(1)]),
        Op(MoveResultObject { dest: v(0) }),
        literal(v(1), "android.permission.INTERNET"),
        virtual_call(
            CONTEXT,
            "checkSelfPermission",
            "(Ljava/lang/String;)I",
            &[v(0), v(1)],
        ),
        Op(MoveResult { dest: v(0) }),
        Op(IfNez {
            reg: v(0),
            offset: label("block"),
        }),
        // Never initiate implicit WebView traffic in an unconfigured process.
        literal(v(0), "SHIRAZ_SANDBOX_NETWORK"),
        static_call(
            "Ljava/lang/System;",
            "getenv",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[v(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        literal(v(1), "1"),
        virtual_call(STRING, "equals", "(Ljava/lang/Object;)Z", &[v(1), v(0)]),
        Op(MoveResult { dest: v(0) }),
        Op(IfNez {
            reg: v(0),
            offset: label("done"),
        }),
        Label(label("block")),
        Op(Const4 {
            dest: v(0),
            value: 1,
        }),
        Op(IPutBoolean {
            src: v(0),
            object: p(0),
            field: member(TASK, "blocked", "Z"),
        }),
        Label(label("done")),
        Op(ReturnVoid),
    ]);
    let mut init = implementation("<init>", INIT, 3, ops);
    init.modifiers = vec![Modifier::Constructor];
    init
}

fn getters(c: &mut SmaliClass) {
    for (name, value) in [("isForMainFrame", 1), ("isRedirect", 0), ("hasGesture", 0)] {
        c.methods.push(implementation(
            name,
            "()Z",
            1,
            vec![Op(Const4 { dest: v(0), value }), Op(Return { src: v(0) })],
        ));
    }
    c.methods.push(implementation(
        "getMethod",
        "()Ljava/lang/String;",
        1,
        vec![literal(v(0), "GET"), Op(ReturnObject { src: v(0) })],
    ));
    c.methods.push(implementation(
        "getRequestHeaders",
        "()Ljava/util/Map;",
        1,
        vec![
            read_object("headers", MAP, 0),
            Op(ReturnObject { src: v(0) }),
        ],
    ));
    c.methods.push(implementation(
        "getUrl",
        "()Landroid/net/Uri;",
        1,
        vec![
            read_object("url", STRING, 0),
            static_call(
                "Landroid/net/Uri;",
                "parse",
                "(Ljava/lang/String;)Landroid/net/Uri;",
                &[v(0)],
            ),
            Op(MoveResultObject { dest: v(0) }),
            Op(ReturnObject { src: v(0) }),
        ],
    ));
}

fn run() -> SmaliMethod {
    let mut ops = vec![
        Label(label("start")),
        read_object("view", VIEW, 0),
        read_object("client", CLIENT, 1),
        virtual_call(
            CLIENT,
            "shouldInterceptRequest",
            "(Landroid/webkit/WebView;Landroid/webkit/WebResourceRequest;)Landroid/webkit/WebResourceResponse;",
            &[v(1), v(0), p(0)],
        ),
        Op(MoveResultObject { dest: v(1) }),
        Op(IfEqz {
            reg: v(1),
            offset: label("network"),
        }),
        write_object("response", RESPONSE, v(1)),
        virtual_call(RESPONSE, "getMimeType", "()Ljava/lang/String;", &[v(1)]),
        Op(MoveResultObject { dest: v(2) }),
        virtual_call(RESPONSE, "getEncoding", "()Ljava/lang/String;", &[v(1)]),
        Op(MoveResultObject { dest: v(3) }),
        virtual_call(RESPONSE, "getData", "()Ljava/io/InputStream;", &[v(1)]),
        Op(MoveResultObject { dest: v(1) }),
        virtual_call(TASK, "shirazReadPage", READ, &[p(0), v(1), v(2), v(3)]),
        Op(MoveResultObject { dest: v(0) }),
        Op(ReturnObject { src: v(0) }),
        Label(label("network")),
        Op(IGetBoolean {
            dest: v(0),
            object: p(0),
            field: member(TASK, "blocked", "Z"),
        }),
        Op(IfNez {
            reg: v(0),
            offset: label("blocked"),
        }),
        virtual_call(ASYNC, "isCancelled", "()Z", &[p(0)]),
        Op(MoveResult { dest: v(0) }),
        Op(IfNez {
            reg: v(0),
            offset: label("blocked"),
        }),
        virtual_call(TASK, REMOTE, "()Ljava/lang/String;", &[p(0)]),
        Op(MoveResultObject { dest: v(0) }),
        Op(ReturnObject { src: v(0) }),
        Label(label("end")),
    ];
    // Never echo exception strings: they can contain app URLs or headers.
    let errors = [
        ("Ljava/net/UnknownHostException;", -2),
        ("Ljava/net/ConnectException;", -6),
        ("Ljava/net/SocketTimeoutException;", -8),
        ("Ljavax/net/ssl/SSLException;", -11),
        ("Ljava/net/MalformedURLException;", -12),
        ("Ljava/io/IOException;", -7),
        ("Ljava/lang/SecurityException;", -6),
        ("Ljava/lang/IllegalArgumentException;", -12),
    ];
    for (i, (_, code)) in errors.iter().enumerate() {
        ops.extend([
            Label(label(&format!("failure{i}"))),
            Op(MoveException { dest: v(0) }),
            Op(Const16 {
                dest: v(0),
                value: *code,
            }),
            Op(Goto {
                offset: label("failed"),
            }),
        ]);
    }
    ops.extend([
        Label(label("blocked")),
        Op(Const16 {
            dest: v(0),
            value: -6,
        }),
        Label(label("failed")),
        Op(IPut {
            src: v(0),
            object: p(0),
            field: member(TASK, "error", "I"),
        }),
        Op(Const4 {
            dest: v(0),
            value: 0,
        }),
        Op(ReturnObject { src: v(0) }),
    ]);
    for (i, (exception, _)) in errors.into_iter().enumerate() {
        ops.push(SmaliOp::Catch(CatchDirective::Catch {
            exception: exception.into(),
            try_range: try_range("start", "end"),
            handler: label(&format!("failure{i}")),
        }));
    }
    implementation(
        "doInBackground",
        "([Ljava/lang/Object;)Ljava/lang/Object;",
        4,
        ops,
    )
}

fn finish() -> SmaliMethod {
    implementation(
        "onPostExecute",
        "(Ljava/lang/Object;)V",
        1,
        vec![
            read_object("view", VIEW, 0),
            Op(CheckCast {
                dest: p(1),
                class: STRING.into(),
            }),
            write_object("text", STRING, p(1)),
            virtual_call(VIEW, "shirazCompletePage", FINISH, &[v(0), p(0)]),
            Op(ReturnVoid),
        ],
    )
}
