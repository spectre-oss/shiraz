// SPDX-License-Identifier: GPL-3.0-only
//! URL processing stays inside ART. Use the existing Uri and MimeTypeMap
//! implementations. No file is opened by the filename suggestion API.
mod filename;

use super::*;

const THREE_STRINGS: &str =
    "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;";
const STRING_RESULT: &str = "()Ljava/lang/String;";
const TRANSFORM: &str = "(Ljava/lang/String;)Ljava/lang/String;";
const ENCODE: &str = "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;";

pub(super) fn extend(class: &mut SmaliClass) {
    class.methods.push(static_method(
        "composeSearchUrl",
        THREE_STRINGS,
        4,
        vec![
            virtual_call(STRING, "indexOf", "(Ljava/lang/String;)I", &[p(1), p(2)]),
            Op(MoveResult { dest: v(0) }),
            Op(IfLtz {
                reg: v(0),
                offset: label("missing"),
            }),
            literal(v(1), "UTF-8"),
            static_call("Ljava/net/URLEncoder;", "encode", ENCODE, &[p(0), v(1)]),
            Op(MoveResultObject { dest: v(1) }),
            Op(Const4 {
                dest: v(2),
                value: 0,
            }),
            virtual_call(
                STRING,
                "substring",
                "(II)Ljava/lang/String;",
                &[p(1), v(2), v(0)],
            ),
            Op(MoveResultObject { dest: v(2) }),
            virtual_call(STRING, "length", "()I", &[p(2)]),
            Op(MoveResult { dest: v(3) }),
            Op(AddInt2Addr {
                reg: v(0),
                src: v(3),
            }),
            virtual_call(STRING, "substring", "(I)Ljava/lang/String;", &[p(1), v(0)]),
            Op(MoveResultObject { dest: v(0) }),
            virtual_call(STRING, "concat", TRANSFORM, &[v(2), v(1)]),
            Op(MoveResultObject { dest: v(1) }),
            virtual_call(STRING, "concat", TRANSFORM, &[v(1), v(0)]),
            Op(MoveResultObject { dest: v(0) }),
            Op(ReturnObject { src: v(0) }),
            Label(label("missing")),
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            Op(ReturnObject { src: v(0) }),
        ],
    ));
    // One Latin-1 character per byte preserves arbitrary binary input,
    // including NUL and non-UTF-8 sequences. '+' must remain literal.
    let mut ops = vec![literal(v(0), "ISO-8859-1")];
    ops.extend(construct(
        v(1),
        STRING,
        "([BLjava/lang/String;)V",
        &[p(0), v(0)],
    ));
    ops.extend([
        literal(v(2), "+"),
        literal(v(3), "%2B"),
        virtual_call(
            STRING,
            "replace",
            "(Ljava/lang/CharSequence;Ljava/lang/CharSequence;)Ljava/lang/String;",
            &[v(1), v(2), v(3)],
        ),
        Op(MoveResultObject { dest: v(1) }),
        static_call("Ljava/net/URLDecoder;", "decode", ENCODE, &[v(1), v(0)]),
        Op(MoveResultObject { dest: v(1) }),
        virtual_call(STRING, "getBytes", "(Ljava/lang/String;)[B", &[v(1), v(0)]),
        Op(MoveResultObject { dest: v(1) }),
        Op(ReturnObject { src: v(1) }),
    ]);
    class
        .methods
        .push(static_method("decode", "([B)[B", 4, ops));
    filename::extend(class);
}
