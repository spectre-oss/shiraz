// SPDX-License-Identifier: GPL-3.0-only
//! Decode a bounded response on the worker. Convert HTML into plain text.
//! The live DOM sees only a text node, so neither markup nor embedded code
//! from a server can access app JavaScript interfaces, storage or files.
use super::*;

const BYTES: &str = "(Ljava/io/InputStream;)[B";
const CHARSET: &str = "(Ljava/lang/String;)Ljava/nio/charset/Charset;";
const TEXT: &str = "(Ljava/lang/String;)Ljava/lang/String;";
const MATCHER: &str = "Ljava/util/regex/Matcher;";
const PATTERN: &str = "Ljava/util/regex/Pattern;";
const HTML: &str = "Landroid/text/Html;";

pub(super) fn extend(class: &mut SmaliClass) {
    // Bridge two private static WebView helpers without changing their
    // visibility or duplicating the framework's stream limit and charset rules.
    for (name, target, sig) in [
        ("shirazPageBytes", "readContent", BYTES),
        ("shirazPageCharset", "charsetOf", CHARSET),
    ] {
        let mut m = static_method(
            name,
            sig,
            1,
            vec![
                static_call(VIEW, target, sig, &[p(0)]),
                Op(MoveResultObject { dest: v(0) }),
                Op(ReturnObject { src: v(0) }),
            ],
        );
        m.modifiers = vec![Modifier::Static];
        class.methods.push(m);
    }
}

fn plain(reg: u16) -> [SmaliOp; 4] {
    [
        static_call(
            HTML,
            "fromHtml",
            "(Ljava/lang/String;)Landroid/text/Spanned;",
            &[v(reg)],
        ),
        Op(MoveResultObject { dest: v(reg) }),
        virtual_call(
            "Ljava/lang/Object;",
            "toString",
            "()Ljava/lang/String;",
            &[v(reg)],
        ),
        Op(MoveResultObject { dest: v(reg) }),
    ]
}

// Reduce the document to text before the framework's entity and whitespace
// decoder sees it. In particular, do not build spans for megabytes of remote
// links, parse remote attributes or use an executable DOM as a sanitizer.
fn strip(pattern: &str) -> [SmaliOp; 4] {
    [
        literal(v(0), pattern),
        literal(v(1), " "),
        virtual_call(
            STRING,
            "replaceAll",
            "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
            &[v(2), v(0), v(1)],
        ),
        Op(MoveResultObject { dest: v(2) }),
    ]
}

pub(super) fn read_page() -> SmaliMethod {
    let mut ops = vec![
        Op(IfNez {
            reg: p(1),
            offset: label("start"),
        }),
        literal(v(0), ""),
        Op(ReturnObject { src: v(0) }),
        Label(label("start")),
        static_call(VIEW, "shirazPageBytes", BYTES, &[p(1)]),
        Op(MoveResultObject { dest: v(0) }),
        Label(label("done")),
        virtual_call(INPUT, "close", "()V", &[p(1)]),
        Op(IfEqz {
            reg: p(3),
            offset: label("media"),
        }),
        literal(v(1), "charset="),
        virtual_call(STRING, "concat", TEXT, &[v(1), p(3)]),
        Op(MoveResultObject { dest: v(1) }),
        Op(Goto {
            offset: label("decode"),
        }),
        Label(label("media")),
        Op(MoveObject {
            dest: v(1),
            src: p(2),
        }),
        Label(label("decode")),
        static_call(VIEW, "shirazPageCharset", CHARSET, &[v(1)]),
        Op(MoveResultObject { dest: v(1) }),
    ];
    ops.extend(construct(
        v(2),
        STRING,
        "([BLjava/nio/charset/Charset;)V",
        &[v(0), v(1)],
    ));
    ops.extend([
        Op(Const4 {
            dest: v(3),
            value: 0,
        }),
        Op(IfEqz {
            reg: p(2),
            offset: label("limit"),
        }),
        literal(
            v(0),
            r"(?i)\s*(?:text/html|application/xhtml\+xml)\s*(?:;.*)?",
        ),
        virtual_call(STRING, "matches", "(Ljava/lang/String;)Z", &[p(2), v(0)]),
        Op(MoveResult { dest: v(0) }),
        Op(IfEqz {
            reg: v(0),
            offset: label("limit"),
        }),
    ]);
    ops.extend(strip(r"(?is)<!--.*?(?:-->|\z)|<(script|style|template|noscript)\b[^>]*+(?:>|\z).*?(?:</\1\s*+>|\z)"));
    ops.extend([
        literal(v(0), r"(?i)<title\s*>([^<]{0,512})</title\s*>"),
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
            &[v(0), v(2)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        virtual_call(MATCHER, "find", "()Z", &[v(0)]),
        Op(MoveResult { dest: v(1) }),
        Op(IfEqz {
            reg: v(1),
            offset: label("html"),
        }),
        Op(Const4 {
            dest: v(1),
            value: 1,
        }),
        virtual_call(MATCHER, "group", "(I)Ljava/lang/String;", &[v(0), v(1)]),
        Op(MoveResultObject { dest: v(0) }),
    ]);
    ops.extend(plain(0));
    ops.extend([write_object("title", STRING, v(0)), Label(label("html"))]);
    ops.extend(strip(r"<[^>]*+(?:>|\z)"));
    ops.extend([
        Op(Const4 {
            dest: v(3),
            value: 1,
        }),
        Label(label("limit")),
        virtual_call(STRING, "length", "()I", &[v(2)]),
        Op(MoveResult { dest: v(0) }),
        Op(Const16 {
            dest: v(1),
            value: 32000,
        }),
        Op(IfLe {
            reg1: v(0),
            reg2: v(1),
            offset: label("decode_text"),
        }),
        Op(Const4 {
            dest: v(0),
            value: 0,
        }),
        virtual_call(
            STRING,
            "substring",
            "(II)Ljava/lang/String;",
            &[v(2), v(0), v(1)],
        ),
        Op(MoveResultObject { dest: v(2) }),
        Label(label("decode_text")),
        Op(IfEqz {
            reg: v(3),
            offset: label("return"),
        }),
    ]);
    ops.extend(plain(2));
    ops.extend([
        Label(label("return")),
        Op(ReturnObject { src: v(2) }),
        Label(label("close")),
        Op(MoveException { dest: v(0) }),
        virtual_call(INPUT, "close", "()V", &[p(1)]),
        Op(Throw { src: v(0) }),
        cleanup("start", "done", "close"),
    ]);
    local_method("shirazReadPage", READ, 4, ops)
}
