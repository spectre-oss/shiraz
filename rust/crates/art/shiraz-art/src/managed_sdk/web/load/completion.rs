// SPDX-License-Identifier: GPL-3.0-only
//! Only the latest navigation can publish a result. Callbacks run on the
//! main Handler. Transport failures leave the previous document untouched.
use super::*;

const HTTP_CALLBACK: &str = "(Landroid/webkit/WebView;Landroid/webkit/WebResourceRequest;Landroid/webkit/WebResourceResponse;)V";
const ERROR_CALLBACK: &str = "(Landroid/webkit/WebView;Landroid/webkit/WebResourceRequest;Landroid/webkit/WebResourceError;)V";
pub(super) fn extend(class: &mut SmaliClass) {
    let current = || member(VIEW, CURRENT, TASK);
    let mut ops = vec![
        Op(IGetObject {
            dest: v(0),
            object: p(0),
            field: current(),
        }),
        Op(IfNe {
            reg1: v(0),
            reg2: p(1),
            offset: label("end"),
        }),
        Op(IGetObject {
            dest: v(1),
            object: p(1),
            field: member(TASK, "url", STRING),
        }),
        virtual_call(
            VIEW,
            "getWebViewClient",
            "()Landroid/webkit/WebViewClient;",
            &[p(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        Op(IGet {
            dest: v(2),
            object: p(1),
            field: member(TASK, "error", "I"),
        }),
        Op(IfEqz {
            reg: v(2),
            offset: label("http"),
        }),
        Op(Const4 {
            dest: v(3),
            value: 0,
        }),
        Op(IPutObject {
            src: v(3),
            object: p(0),
            field: current(),
        }),
        virtual_call(
            CLIENT,
            "onPageStarted",
            "(Landroid/webkit/WebView;Ljava/lang/String;Landroid/graphics/Bitmap;)V",
            &[v(0), p(0), v(1), v(3)],
        ),
    ];
    ops.extend(construct(v(3), FAILURE, "(I)V", &[v(2)]));
    ops.extend([
        virtual_call(
            CLIENT,
            "onReceivedError",
            ERROR_CALLBACK,
            &[v(0), p(0), p(1), v(3)],
        ),
        virtual_call(
            CLIENT,
            "onPageFinished",
            "(Landroid/webkit/WebView;Ljava/lang/String;)V",
            &[v(0), p(0), v(1)],
        ),
        Op(ReturnVoid),
        Label(label("http")),
        Op(IGetObject {
            dest: v(2),
            object: p(1),
            field: member(TASK, "response", RESPONSE),
        }),
        Op(IfEqz {
            reg: v(2),
            offset: label("show"),
        }),
        virtual_call(RESPONSE, "getStatusCode", "()I", &[v(2)]),
        Op(MoveResult { dest: v(3) }),
        Op(Const16 {
            dest: v(4),
            value: 400,
        }),
        Op(IfLt {
            reg1: v(3),
            reg2: v(4),
            offset: label("show"),
        }),
        virtual_call(
            CLIENT,
            "onReceivedHttpError",
            HTTP_CALLBACK,
            &[v(0), p(0), p(1), v(2)],
        ),
    ]);
    // A callback can start a new load or destroy the view.
    ops.extend([
        Op(IGetObject {
            dest: v(0),
            object: p(0),
            field: current(),
        }),
        Op(IfNe {
            reg1: v(0),
            reg2: p(1),
            offset: label("end"),
        }),
        Label(label("show")),
        Op(Const4 {
            dest: v(3),
            value: 0,
        }),
        Op(IPutObject {
            src: v(3),
            object: p(0),
            field: current(),
        }),
        Op(IGetObject {
            dest: v(2),
            object: p(1),
            field: member(TASK, "title", STRING),
        }),
        Op(IPutObject {
            src: v(2),
            object: p(0),
            field: member(VIEW, "shirazPageTitle", STRING),
        }),
        Op(IGetObject {
            dest: v(2),
            object: p(1),
            field: member(TASK, certificate::NAME, certificate::CERT),
        }),
        Op(IPutObject {
            src: v(2),
            object: p(0),
            field: member(VIEW, certificate::PENDING, certificate::CERT),
        }),
        Op(IGetObject {
            dest: v(2),
            object: p(1),
            field: member(TASK, "text", STRING),
        }),
        Op(Const4 {
            dest: v(4),
            value: 1,
        }),
        Op(InvokeDirect {
            registers: vec![p(0), v(1), v(2), v(3), v(4)],
            method: call(VIEW, "loadDocumentInternal", DOCUMENT),
        }),
        Label(label("end")),
        Op(ReturnVoid),
    ]);
    class
        .methods
        .push(local_method("shirazCompletePage", FINISH, 5, ops));
}

pub(super) fn failure() -> SmaliClass {
    let mut c = helper(FAILURE, ERROR);
    let code = || member(FAILURE, "code", "I");
    c.fields.push(field("code", "I", Modifier::Private));
    let mut init = implementation(
        "<init>",
        "(I)V",
        0,
        vec![
            Op(InvokeDirect {
                registers: vec![p(0)],
                method: call(ERROR, "<init>", "()V"),
            }),
            Op(IPut {
                src: p(1),
                object: p(0),
                field: code(),
            }),
            Op(ReturnVoid),
        ],
    );
    init.modifiers = vec![Modifier::Constructor];
    c.methods.push(init);
    c.methods.push(implementation(
        "getErrorCode",
        "()I",
        1,
        vec![
            Op(IGet {
                dest: v(0),
                object: p(0),
                field: code(),
            }),
            Op(Return { src: v(0) }),
        ],
    ));
    let mut ops = vec![Op(IGet {
        dest: v(0),
        object: p(0),
        field: code(),
    })];
    for (number, message) in [
        (-2, "Host lookup failed"),
        (-6, "Connection denied or unavailable"),
        (-8, "Request timed out"),
        (-11, "TLS handshake failed"),
        (-12, "Invalid URL"),
    ] {
        let next = label(&format!("other{}", -number));
        ops.extend([
            Op(Const16 {
                dest: v(1),
                value: number,
            }),
            Op(IfNe {
                reg1: v(0),
                reg2: v(1),
                offset: next.clone(),
            }),
            literal(v(1), message),
            Op(ReturnObject { src: v(1) }),
            Label(next),
        ]);
    }
    ops.extend([
        literal(v(1), "Cannot read page"),
        Op(ReturnObject { src: v(1) }),
    ]);
    c.methods.push(implementation(
        "getDescription",
        "()Ljava/lang/CharSequence;",
        2,
        ops,
    ));
    c
}
