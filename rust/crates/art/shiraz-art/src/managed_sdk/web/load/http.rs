// SPDX-License-Identifier: GPL-3.0-only
//! A single explicit main-frame GET. Keep platform DNS, proxies, TLS and
//! cleartext policy in the guest. Never follow a redirect with app headers,
//! supply a custom verifier, or retry a TLS failure over cleartext.
use super::*;

const NET_URL: &str = "Ljava/net/URL;";
const POLICY: &str = "Landroid/security/NetworkSecurityPolicy;";
const HEADERS: &str = "(Ljava/net/HttpURLConnection;)V";
const ITER: &str = "Ljava/util/Iterator;";
const ENTRY: &str = "Ljava/util/Map$Entry;";
const SET: &str = "(Ljava/lang/String;Ljava/lang/String;)V";

pub(super) fn fetch(name: &str) -> SmaliMethod {
    let mut ops = vec![read_object("url", STRING, 0)];
    ops.extend(construct(v(1), NET_URL, "(Ljava/lang/String;)V", &[v(0)]));
    ops.extend([
        virtual_call(NET_URL, "getUserInfo", "()Ljava/lang/String;", &[v(1)]),
        Op(MoveResultObject { dest: v(2) }),
        Op(IfNez {
            reg: v(2),
            offset: label("bad_url"),
        }),
        virtual_call(NET_URL, "getHost", "()Ljava/lang/String;", &[v(1)]),
        Op(MoveResultObject { dest: v(2) }),
        virtual_call(STRING, "isEmpty", "()Z", &[v(2)]),
        Op(MoveResult { dest: v(3) }),
        Op(IfNez {
            reg: v(3),
            offset: label("bad_url"),
        }),
        static_call(URL, "isHttpsUrl", "(Ljava/lang/String;)Z", &[v(0)]),
        Op(MoveResult { dest: v(3) }),
        Op(IfNez {
            reg: v(3),
            offset: label("open"),
        }),
        static_call(
            POLICY,
            "getInstance",
            "()Landroid/security/NetworkSecurityPolicy;",
            &[],
        ),
        Op(MoveResultObject { dest: v(3) }),
        virtual_call(
            POLICY,
            "isCleartextTrafficPermitted",
            "(Ljava/lang/String;)Z",
            &[v(3), v(2)],
        ),
        Op(MoveResult { dest: v(3) }),
        Op(IfNez {
            reg: v(3),
            offset: label("open"),
        }),
    ]);
    ops.extend(exception(
        "Ljava/lang/SecurityException;",
        "Cleartext web traffic denied",
    ));
    ops.push(Label(label("bad_url")));
    ops.extend(exception(
        "Ljava/net/MalformedURLException;",
        "Invalid WebView authority",
    ));
    ops.extend([
        Label(label("open")),
        virtual_call(
            NET_URL,
            "openConnection",
            "()Ljava/net/URLConnection;",
            &[v(1)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        Op(CheckCast {
            dest: v(0),
            class: HTTP.into(),
        }),
        Label(label("start")),
        Op(Const4 {
            dest: v(1),
            value: 0,
        }),
        virtual_call(HTTP, "setInstanceFollowRedirects", "(Z)V", &[v(0), v(1)]),
        virtual_call(HTTP, "setUseCaches", "(Z)V", &[v(0), v(1)]),
        Op(Const16 {
            dest: v(1),
            value: 6000,
        }),
        virtual_call(HTTP, "setConnectTimeout", "(I)V", &[v(0), v(1)]),
        virtual_call(HTTP, "setReadTimeout", "(I)V", &[v(0), v(1)]),
        virtual_call(TASK, "shirazRequestHeaders", HEADERS, &[p(0), v(0)]),
        virtual_call(HTTP, "getResponseCode", "()I", &[v(0)]),
        Op(MoveResult { dest: v(1) }),
        virtual_call(TASK, "shirazCaptureCertificate", HEADERS, &[p(0), v(0)]),
        Op(Const16 {
            dest: v(3),
            value: 200,
        }),
        Op(IfLt {
            reg1: v(1),
            reg2: v(3),
            offset: label("invalid"),
        }),
        Op(Const16 {
            dest: v(3),
            value: 300,
        }),
        Op(IfLt {
            reg1: v(1),
            reg2: v(3),
            offset: label("ok"),
        }),
        Op(Const16 {
            dest: v(3),
            value: 400,
        }),
        Op(IfLt {
            reg1: v(1),
            reg2: v(3),
            offset: label("invalid"),
        }),
        Op(Const16 {
            dest: v(3),
            value: 599,
        }),
        Op(IfGt {
            reg1: v(1),
            reg2: v(3),
            offset: label("invalid"),
        }),
        // Error callbacks see the real HTTP status, never an exception
        // manufactured by getInputStream on 4xx or 5xx responses.
        virtual_call(HTTP, "getContentType", "()Ljava/lang/String;", &[v(0)]),
        Op(MoveResultObject { dest: v(2) }),
        Op(Const4 {
            dest: v(3),
            value: 0,
        }),
    ]);
    ops.extend(construct(
        v(4),
        RESPONSE,
        "(Ljava/lang/String;Ljava/lang/String;Ljava/io/InputStream;)V",
        &[v(2), v(3), v(3)],
    ));
    ops.extend([
        literal(v(5), "HTTP error"),
        virtual_call(
            RESPONSE,
            "setStatusCodeAndReasonPhrase",
            "(ILjava/lang/String;)V",
            &[v(4), v(1), v(5)],
        ),
        write_object("response", RESPONSE, v(4)),
        virtual_call(HTTP, "getErrorStream", "()Ljava/io/InputStream;", &[v(0)]),
        Op(MoveResultObject { dest: v(1) }),
        Op(Goto {
            offset: label("read"),
        }),
        Label(label("invalid")),
    ]);
    ops.push(literal(v(5), "Unsupported HTTP response or redirect"));
    ops.extend(construct(
        v(4),
        "Ljava/io/IOException;",
        "(Ljava/lang/String;)V",
        &[v(5)],
    ));
    ops.push(Op(Throw { src: v(4) }));
    ops.extend([
        Label(label("ok")),
        virtual_call(HTTP, "getContentType", "()Ljava/lang/String;", &[v(0)]),
        Op(MoveResultObject { dest: v(2) }),
        virtual_call(HTTP, "getInputStream", "()Ljava/io/InputStream;", &[v(0)]),
        Op(MoveResultObject { dest: v(1) }),
        Label(label("read")),
        Op(Const4 {
            dest: v(3),
            value: 0,
        }),
        virtual_call(TASK, "shirazReadPage", READ, &[p(0), v(1), v(2), v(3)]),
        Op(MoveResultObject { dest: v(1) }),
        Label(label("done")),
        virtual_call(HTTP, "disconnect", "()V", &[v(0)]),
        Op(ReturnObject { src: v(1) }),
        Label(label("disconnect")),
        Op(MoveException { dest: v(1) }),
        virtual_call(HTTP, "disconnect", "()V", &[v(0)]),
        Op(Throw { src: v(1) }),
        cleanup("start", "done", "disconnect"),
    ]);
    local_method(name, "()Ljava/lang/String;", 6, ops)
}

pub(super) fn set_headers() -> SmaliMethod {
    // Additional request headers cannot override the selected destination,
    // the proxy, credentials for that proxy, or message framing.
    let mut ops = vec![
        read_object("agent", STRING, 0),
        Op(IfEqz {
            reg: v(0),
            offset: label("extra"),
        }),
        virtual_call(STRING, "isEmpty", "()Z", &[v(0)]),
        Op(MoveResult { dest: v(1) }),
        Op(IfNez {
            reg: v(1),
            offset: label("extra"),
        }),
        literal(v(1), "User-Agent"),
        virtual_call(HTTP, "setRequestProperty", SET, &[p(1), v(1), v(0)]),
        Label(label("extra")),
        read_object("headers", MAP, 0),
        interface_call(MAP, "entrySet", "()Ljava/util/Set;", &[v(0)]),
        Op(MoveResultObject { dest: v(0) }),
        interface_call(
            "Ljava/util/Set;",
            "iterator",
            "()Ljava/util/Iterator;",
            &[v(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        Label(label("next")),
        interface_call(ITER, "hasNext", "()Z", &[v(0)]),
        Op(MoveResult { dest: v(1) }),
        Op(IfEqz {
            reg: v(1),
            offset: label("done"),
        }),
        interface_call(ITER, "next", "()Ljava/lang/Object;", &[v(0)]),
        Op(MoveResultObject { dest: v(1) }),
        Op(CheckCast {
            dest: v(1),
            class: ENTRY.into(),
        }),
    ];
    for (name, reg) in [("getKey", 2), ("getValue", 3)] {
        ops.extend([
            interface_call(ENTRY, name, "()Ljava/lang/Object;", &[v(1)]),
            Op(MoveResultObject { dest: v(reg) }),
            Op(InstanceOf {
                dest: v(4),
                src: v(reg),
                class: STRING.into(),
            }),
            Op(IfEqz {
                reg: v(4),
                offset: label("next"),
            }),
            Op(CheckCast {
                dest: v(reg),
                class: STRING.into(),
            }),
        ]);
    }
    for (reg, expr) in [
        (
            2,
            r"(?i)(?!host$|connection$|proxy-.*|content-length$|transfer-encoding$|upgrade$|te$|trailer$)[a-z0-9_-]+",
        ),
        (3, r"[^\x00-\x08\x0a-\x1f\x7f]*"),
    ] {
        ops.extend([
            literal(v(4), expr),
            virtual_call(STRING, "matches", "(Ljava/lang/String;)Z", &[v(reg), v(4)]),
            Op(MoveResult { dest: v(4) }),
            Op(IfEqz {
                reg: v(4),
                offset: label("next"),
            }),
        ]);
    }
    ops.extend([
        virtual_call(HTTP, "setRequestProperty", SET, &[p(1), v(2), v(3)]),
        Op(Goto {
            offset: label("next"),
        }),
        Label(label("done")),
        Op(ReturnVoid),
    ]);
    local_method("shirazRequestHeaders", HEADERS, 5, ops)
}
