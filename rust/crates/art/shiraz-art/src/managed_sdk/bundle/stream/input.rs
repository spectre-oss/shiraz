// SPDX-License-Identifier: GPL-3.0-only
//! Decode a bounded UTF-8 document before handing it to the pull parser.
//! A Reader fixes the encoding. Declarations (including DTDs) are outside
//! the persistable XML vocabulary and are rejected before parsing.
use super::*;

pub(super) const DECODE: &str = "(Ljava/io/InputStream;)Ljava/io/Reader;";
const BUFFER: &str = "Ljava/io/ByteArrayOutputStream;";
const BYTE_BUFFER: &str = "Ljava/nio/ByteBuffer;";
const CHARSET: &str = "Ljava/nio/charset/Charset;";

pub(super) fn decode() -> SmaliMethod {
    let mut ops = Vec::from(construct(v(0), BUFFER, "()V", &[]));
    ops.extend([
        Op(Const16 {
            dest: v(1),
            value: 8192,
        }),
        Op(NewArray {
            dest: v(1),
            size_reg: v(1),
            class: "[B".into(),
        }),
        Op(Const {
            dest: v(2),
            value: MAX_BYTES,
        }),
        Op(Const4 {
            dest: v(3),
            value: 0,
        }),
        Label(label("read")),
        virtual_call("Ljava/io/InputStream;", "read", "([B)I", &[p(0), v(1)]),
        Op(MoveResult { dest: v(4) }),
        Op(Const4 {
            dest: v(5),
            value: -1,
        }),
        Op(IfEq {
            reg1: v(4),
            reg2: v(5),
            offset: label("done"),
        }),
        Op(IfLez {
            reg: v(4),
            offset: label("invalid"),
        }),
        Op(IfGt {
            reg1: v(4),
            reg2: v(2),
            offset: label("invalid"),
        }),
        Op(SubInt {
            dest: v(2),
            src1: v(2),
            src2: v(4),
        }),
        virtual_call(BUFFER, "write", "([BII)V", &[v(0), v(1), v(3), v(4)]),
        Op(Goto {
            offset: label("read"),
        }),
        Label(label("done")),
        virtual_call(BUFFER, "toByteArray", "()[B", &[v(0)]),
        Op(MoveResultObject { dest: v(0) }),
        static_call(BYTE_BUFFER, "wrap", "([B)Ljava/nio/ByteBuffer;", &[v(0)]),
        Op(MoveResultObject { dest: v(0) }),
        Op(SGetObject {
            dest: v(1),
            field: member("Ljava/nio/charset/StandardCharsets;", "UTF_8", CHARSET),
        }),
        virtual_call(
            CHARSET,
            "newDecoder",
            "()Ljava/nio/charset/CharsetDecoder;",
            &[v(1)],
        ),
        Op(MoveResultObject { dest: v(1) }),
        virtual_call(
            "Ljava/nio/charset/CharsetDecoder;",
            "decode",
            "(Ljava/nio/ByteBuffer;)Ljava/nio/CharBuffer;",
            &[v(1), v(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        virtual_call(OBJECT, "toString", "()Ljava/lang/String;", &[v(0)]),
        Op(MoveResultObject { dest: v(0) }),
        literal(v(1), "<!"),
        virtual_call(STRING, "indexOf", "(Ljava/lang/String;)I", &[v(0), v(1)]),
        Op(MoveResult { dest: v(1) }),
        Op(IfGez {
            reg: v(1),
            offset: label("invalid"),
        }),
    ]);
    ops.extend(construct(
        v(1),
        "Ljava/io/StringReader;",
        "(Ljava/lang/String;)V",
        &[v(0)],
    ));
    ops.extend([Op(ReturnObject { src: v(1) }), Label(label("invalid"))]);
    ops.extend(exception(IO, "Invalid persistable XML input"));
    helper("shirazXmlReader", DECODE, 6, ops)
}
