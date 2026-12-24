// SPDX-License-Identifier: GPL-3.0-only
//! API 27-33 Content-Disposition supports the filename parameter. Take the
//! basename after decoding the path and before choosing an extension, so
//! encoded separators cannot turn a suggested filename into a directory.
use super::*;

const MIME: &str = "Landroid/webkit/MimeTypeMap;";
const PATTERN: &str = "Ljava/util/regex/Pattern;";
const MATCHER: &str = "Ljava/util/regex/Matcher;";
const BASE: &str = "shirazDownloadName";

pub(super) fn extend(class: &mut SmaliClass) {
    basename(class);
    let mut ops = vec![
        static_call(URL, BASE, ENCODE, &[p(0), p(1)]),
        Op(MoveResultObject { dest: v(0) }),
        static_call(MIME, "getSingleton", "()Landroid/webkit/MimeTypeMap;", &[]),
        Op(MoveResultObject { dest: v(1) }),
        Op(Const16 {
            dest: v(2),
            value: 46,
        }),
        virtual_call(STRING, "lastIndexOf", "(I)I", &[v(0), v(2)]),
        Op(MoveResult { dest: v(2) }),
        Op(IfLtz {
            reg: v(2),
            offset: label("extension"),
        }),
        Op(IfEqz {
            reg: p(2),
            offset: label("return"),
        }),
        Op(AddIntLit8 {
            dest: v(3),
            src: v(2),
            literal: 1,
        }),
        virtual_call(STRING, "substring", "(I)Ljava/lang/String;", &[v(0), v(3)]),
        Op(MoveResultObject { dest: v(3) }),
        virtual_call(MIME, "getMimeTypeFromExtension", TRANSFORM, &[v(1), v(3)]),
        Op(MoveResultObject { dest: v(3) }),
        Op(IfEqz {
            reg: v(3),
            offset: label("return"),
        }),
        virtual_call(
            STRING,
            "equalsIgnoreCase",
            "(Ljava/lang/String;)Z",
            &[p(2), v(3)],
        ),
        Op(MoveResult { dest: v(3) }),
        Op(IfNez {
            reg: v(3),
            offset: label("return"),
        }),
        Label(label("extension")),
        virtual_call(MIME, "getExtensionFromMimeType", TRANSFORM, &[v(1), p(2)]),
        Op(MoveResultObject { dest: v(3) }),
        Op(IfNez {
            reg: v(3),
            offset: label("known"),
        }),
        // An unknown MIME type cannot improve an existing suffix.
        Op(IfGez {
            reg: v(2),
            offset: label("return"),
        }),
        literal(v(3), "bin"),
        Op(IfEqz {
            reg: p(2),
            offset: label("append"),
        }),
        literal(v(4), "text/"),
        virtual_call(STRING, "startsWith", "(Ljava/lang/String;)Z", &[p(2), v(4)]),
        Op(MoveResult { dest: v(4) }),
        Op(IfEqz {
            reg: v(4),
            offset: label("append"),
        }),
        literal(v(3), "txt"),
        Op(Goto {
            offset: label("append"),
        }),
        Label(label("known")),
        Op(IfLtz {
            reg: v(2),
            offset: label("append"),
        }),
        Op(Const4 {
            dest: v(4),
            value: 0,
        }),
        virtual_call(
            STRING,
            "substring",
            "(II)Ljava/lang/String;",
            &[v(0), v(4), v(2)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        Label(label("append")),
        literal(v(4), "."),
    ];
    for suffix in [4, 3] {
        ops.extend([
            virtual_call(STRING, "concat", TRANSFORM, &[v(0), v(suffix)]),
            Op(MoveResultObject { dest: v(0) }),
        ]);
    }
    ops.extend([Label(label("return")), Op(ReturnObject { src: v(0) })]);
    class
        .methods
        .push(static_method("guessFileName", THREE_STRINGS, 5, ops));
}

fn basename(class: &mut SmaliClass) {
    let mut ops = vec![
        Op(IfEqz {
            reg: p(1),
            offset: label("path"),
        }),
        literal(
            v(0),
            r#"(?i)(?:^|;)[ \t]*filename[ \t]*=[ \t]*(?:"([^"\r\n]*)"|([^;\r\n"]*))"#,
        ),
        static_call(
            PATTERN,
            "compile",
            "(Ljava/lang/String;)Ljava/util/regex/Pattern;",
            &[v(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        virtual_call(
            PATTERN,
            "matcher",
            "(Ljava/lang/CharSequence;)Ljava/util/regex/Matcher;",
            &[v(0), p(1)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        virtual_call(MATCHER, "find", "()Z", &[v(0)]),
        Op(MoveResult { dest: v(1) }),
        Op(IfEqz {
            reg: v(1),
            offset: label("path"),
        }),
    ];
    for group in [1, 2] {
        ops.extend([
            Op(Const4 {
                dest: v(1),
                value: group,
            }),
            virtual_call(MATCHER, "group", "(I)Ljava/lang/String;", &[v(0), v(1)]),
            Op(MoveResultObject { dest: v(2) }),
            Op(IfNez {
                reg: v(2),
                offset: label("leaf"),
            }),
        ]);
    }
    ops.extend([
        Label(label("path")),
        Op(IfEqz {
            reg: p(0),
            offset: label("fallback"),
        }),
        static_call(
            "Landroid/net/Uri;",
            "parse",
            "(Ljava/lang/String;)Landroid/net/Uri;",
            &[p(0)],
        ),
        Op(MoveResultObject { dest: v(2) }),
        virtual_call("Landroid/net/Uri;", "getPath", STRING_RESULT, &[v(2)]),
        Op(MoveResultObject { dest: v(2) }),
        Op(IfEqz {
            reg: v(2),
            offset: label("fallback"),
        }),
        Label(label("leaf")),
        Op(Const16 {
            dest: v(0),
            value: 92,
        }),
        Op(Const16 {
            dest: v(1),
            value: 47,
        }),
        virtual_call(
            STRING,
            "replace",
            "(CC)Ljava/lang/String;",
            &[v(2), v(0), v(1)],
        ),
        Op(MoveResultObject { dest: v(2) }),
        virtual_call(STRING, "lastIndexOf", "(I)I", &[v(2), v(1)]),
        Op(MoveResult { dest: v(0) }),
        Op(AddIntLit8 {
            dest: v(0),
            src: v(0),
            literal: 1,
        }),
        virtual_call(STRING, "substring", "(I)Ljava/lang/String;", &[v(2), v(0)]),
        Op(MoveResultObject { dest: v(2) }),
        virtual_call(STRING, "trim", STRING_RESULT, &[v(2)]),
        Op(MoveResultObject { dest: v(2) }),
        literal(v(0), r"\.{0,2}"),
        virtual_call(STRING, "matches", "(Ljava/lang/String;)Z", &[v(2), v(0)]),
        Op(MoveResult { dest: v(0) }),
        Op(IfNez {
            reg: v(0),
            offset: label("fallback"),
        }),
        literal(v(0), r"[\x00-\x1f\x7f]"),
        literal(v(1), "_"),
        virtual_call(STRING, "replaceAll", ENCODE, &[v(2), v(0), v(1)]),
        Op(MoveResultObject { dest: v(2) }),
        Op(ReturnObject { src: v(2) }),
        Label(label("fallback")),
        literal(v(0), "downloadfile"),
        Op(ReturnObject { src: v(0) }),
    ]);
    let mut base = static_method(BASE, ENCODE, 3, ops);
    base.modifiers = vec![Modifier::Private, Modifier::Static];
    class.methods.push(base);
}
