// SPDX-License-Identifier: GPL-3.0-only
//! Default framework callbacks are overridable. Form resubmission, more
//! redirects, invalid certificates, popups and quota increases all require
//! an explicit application decision; the base clients decline them.
use super::*;

const MESSAGE: &str = "Landroid/os/Message;";
const MSGS: &str = "(Landroid/webkit/WebView;Landroid/os/Message;Landroid/os/Message;)V";
const KEY: &str = "(Landroid/webkit/WebView;Landroid/view/KeyEvent;)Z";
const CONSOLE: &str = "Landroid/webkit/ConsoleMessage;";
const LEGACY: &str = "(Ljava/lang/String;ILjava/lang/String;)V";
const QUOTA: &str = "Landroid/webkit/WebStorage$QuotaUpdater;";

fn notifications(class: &mut SmaliClass, entries: &[(&str, &str)]) {
    for &(name, sig) in entries {
        class
            .methods
            .push(implementation(name, sig, 0, vec![Op(ReturnVoid)]));
    }
}

pub(super) fn client(class: &mut SmaliClass) {
    int_constants(class, &[("ERROR_UNSAFE_RESOURCE", -16)]);
    notifications(
        class,
        &[
            (
                "onReceivedLoginRequest",
                "(Landroid/webkit/WebView;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V",
            ),
            ("onScaleChanged", "(Landroid/webkit/WebView;FF)V"),
            (
                "doUpdateVisitedHistory",
                "(Landroid/webkit/WebView;Ljava/lang/String;Z)V",
            ),
            (
                "onUnhandledKeyEvent",
                "(Landroid/webkit/WebView;Landroid/view/KeyEvent;)V",
            ),
        ],
    );
    for name in ["onFormResubmission", "onTooManyRedirects"] {
        class.methods.push(implementation(
            name,
            MSGS,
            0,
            vec![
                Op(IfEqz {
                    reg: p(2),
                    offset: label("end"),
                }),
                virtual_call(MESSAGE, "sendToTarget", "()V", &[p(2)]),
                Label(label("end")),
                Op(ReturnVoid),
            ],
        ));
    }
    class.methods.push(implementation(
        "shouldOverrideKeyEvent",
        KEY,
        1,
        vec![
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            Op(Return { src: v(0) }),
        ],
    ));
    class.methods.push(implementation(
        "onReceivedSslError",
        "(Landroid/webkit/WebView;Landroid/webkit/SslErrorHandler;Landroid/net/http/SslError;)V",
        0,
        vec![
            virtual_call(
                CLIENT,
                "onReceivedSslError",
                "(Landroid/webkit/WebView;Landroid/webkit/SslErrorHandler;Ljava/lang/Object;)V",
                &[p(0), p(1), p(2), p(3)],
            ),
            Op(ReturnVoid),
        ],
    ));
}

pub(super) fn chrome(class: &mut SmaliClass) -> Result<()> {
    notifications(
        class,
        &[
            ("onCloseWindow", "(Landroid/webkit/WebView;)V"),
            ("onRequestFocus", "(Landroid/webkit/WebView;)V"),
            (
                "onReceivedTouchIconUrl",
                "(Landroid/webkit/WebView;Ljava/lang/String;Z)V",
            ),
            ("onConsoleMessage", LEGACY),
        ],
    );
    class.methods.push(implementation(
        "onCreateWindow",
        "(Landroid/webkit/WebView;ZZLandroid/os/Message;)Z",
        1,
        vec![
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            Op(Return { src: v(0) }),
        ],
    ));
    class.methods.push(implementation(
        "onJsTimeout",
        "()Z",
        1,
        vec![
            Op(Const4 {
                dest: v(0),
                value: 1,
            }),
            Op(Return { src: v(0) }),
        ],
    ));
    class.methods.push(implementation(
        "onShowCustomView",
        "(Landroid/view/View;ILandroid/webkit/WebChromeClient$CustomViewCallback;)V",
        0,
        vec![
            virtual_call(
                CHROME,
                "onShowCustomView",
                "(Landroid/view/View;Landroid/webkit/WebChromeClient$CustomViewCallback;)V",
                &[p(0), p(1), p(3)],
            ),
            Op(ReturnVoid),
        ],
    ));
    class.methods.push(implementation(
        "onExceededDatabaseQuota",
        "(Ljava/lang/String;Ljava/lang/String;JJJLandroid/webkit/WebStorage$QuotaUpdater;)V",
        0,
        vec![
            Op(IfEqz {
                reg: p(9),
                offset: label("end"),
            }),
            interface_call(QUOTA, "updateQuota", "(J)V", &[p(9), p(3), p(4)]),
            Label(label("end")),
            Op(ReturnVoid),
        ],
    ));
    class.methods.push(implementation(
        "onReachedMaxAppCacheSize",
        "(JJLandroid/webkit/WebStorage$QuotaUpdater;)V",
        2,
        vec![
            Op(IfEqz {
                reg: p(5),
                offset: label("end"),
            }),
            Op(ConstWide16 {
                dest: v(0),
                value: 0,
            }),
            interface_call(QUOTA, "updateQuota", "(J)V", &[p(5), v(0), v(1)]),
            Label(label("end")),
            Op(ReturnVoid),
        ],
    ));
    replace(
        class,
        implementation(
            "onConsoleMessage",
            "(Landroid/webkit/ConsoleMessage;)Z",
            3,
            vec![
                Op(IfEqz {
                    reg: p(1),
                    offset: label("end"),
                }),
                virtual_call(CONSOLE, "message", "()Ljava/lang/String;", &[p(1)]),
                Op(MoveResultObject { dest: v(0) }),
                virtual_call(CONSOLE, "lineNumber", "()I", &[p(1)]),
                Op(MoveResult { dest: v(1) }),
                virtual_call(CONSOLE, "sourceId", "()Ljava/lang/String;", &[p(1)]),
                Op(MoveResultObject { dest: v(2) }),
                virtual_call(
                    CHROME,
                    "onConsoleMessage",
                    LEGACY,
                    &[p(0), v(0), v(1), v(2)],
                ),
                Label(label("end")),
                Op(Const4 {
                    dest: v(0),
                    value: 0,
                }),
                Op(Return { src: v(0) }),
            ],
        ),
    )
}
