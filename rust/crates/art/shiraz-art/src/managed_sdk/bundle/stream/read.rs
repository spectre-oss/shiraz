// SPDX-License-Identifier: GPL-3.0-only
//! Each read helper starts on its opening tag and leaves the parser at
//! the matching closing tag. KXmlParser enforces matching element names.
use super::*;
use smali::types::{CatchDirective, TryRange};

const READ_MAP: &str = "(Lorg/kxml2/io/KXmlParser;[I)Landroid/os/PersistableBundle;";
const READ_VALUE: &str = "(Lorg/kxml2/io/KXmlParser;[I)Ljava/lang/Object;";
const READ_ARRAY: &str = "(Lorg/kxml2/io/KXmlParser;[ILjava/lang/Class;)Ljava/lang/Object;";

// Scratch registers v7..v9 never hold a live value between XML operations.
fn expect(parser: SmaliRegister, open: Option<&str>) -> [SmaliOp; 5] {
    [
        virtual_call(PARSER, "nextTag", "()I", std::slice::from_ref(&parser)),
        Op(Const4 {
            dest: v(7),
            value: if open.is_some() { 2 } else { 3 },
        }),
        Op(Const4 {
            dest: v(8),
            value: 0,
        }),
        match open {
            Some(name) => literal(v(9), name),
            None => Op(Const4 {
                dest: v(9),
                value: 0,
            }),
        },
        virtual_call(
            PARSER,
            "require",
            "(ILjava/lang/String;Ljava/lang/String;)V",
            &[parser, v(7), v(8), v(9)],
        ),
    ]
}

fn attribute(dest: SmaliRegister, name: &str) -> [SmaliOp; 4] {
    [
        Op(Const4 {
            dest: v(7),
            value: 0,
        }),
        literal(v(8), name),
        virtual_call(
            PARSER,
            "getAttributeValue",
            "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
            &[p(0), v(7), v(8)],
        ),
        Op(MoveResultObject { dest }),
    ]
}

pub(super) fn stream() -> SmaliMethod {
    let mut ops = Vec::from(allowance());
    ops.extend([
        static_call(PERSISTABLE, "shirazXmlReader", input::DECODE, &[p(0)]),
        Op(MoveResultObject { dest: v(1) }),
        Label(label("parse")),
    ]);
    ops.extend(construct(v(2), PARSER, "()V", &[]));
    ops.push(virtual_call(
        PARSER,
        "setInput",
        "(Ljava/io/Reader;)V",
        &[v(2), v(1)],
    ));
    ops.extend(expect(v(2), Some("bundle")));
    ops.extend([
        static_call(PERSISTABLE, "shirazReadXmlMap", READ_MAP, &[v(2), v(0)]),
        Op(MoveResultObject { dest: v(0) }),
        virtual_call(PARSER, "next", "()I", &[v(2)]),
        Op(MoveResult { dest: v(1) }),
        Label(label("parsed")),
        Op(Const4 {
            dest: v(2),
            value: 1,
        }),
        Op(IfNe {
            reg1: v(1),
            reg2: v(2),
            offset: label("invalid"),
        }),
        Op(ReturnObject { src: v(0) }),
        Label(label("invalid")),
    ]);
    ops.extend(exception(IO, "Trailing persistable XML data"));
    ops.extend([Label(label("bad_xml")), Op(MoveException { dest: v(0) })]);
    ops.extend(construct(v(1), IO, "(Ljava/lang/Throwable;)V", &[v(0)]));
    ops.push(Op(Throw { src: v(1) }));
    for exception in [
        "Lorg/xmlpull/v1/XmlPullParserException;",
        "Ljava/lang/RuntimeException;",
    ] {
        ops.push(SmaliOp::Catch(CatchDirective::Catch {
            exception: exception.into(),
            try_range: TryRange {
                start: label("parse"),
                end: label("parsed"),
            },
            handler: label("bad_xml"),
        }));
    }
    let mut m = implementation(
        "readFromStream",
        "(Ljava/io/InputStream;)Landroid/os/PersistableBundle;",
        10,
        ops,
    );
    m.modifiers.push(Modifier::Static);
    m
}

pub(super) fn map() -> SmaliMethod {
    let mut ops = vec![
        virtual_call(PARSER, "getDepth", "()I", &[p(0)]),
        Op(MoveResult { dest: v(0) }),
        Op(Const16 {
            dest: v(1),
            value: MAX_DEPTH + 1,
        }),
        Op(IfGt {
            reg1: v(0),
            reg2: v(1),
            offset: label("invalid"),
        }),
    ];
    ops.extend(construct(v(0), PERSISTABLE, "()V", &[]));
    ops.extend([
        Op(IGetObject {
            dest: v(1),
            object: v(0),
            field: member(BASE, "values", MAP),
        }),
        Label(label("next")),
        virtual_call(PARSER, "nextTag", "()I", &[p(0)]),
        Op(MoveResult { dest: v(2) }),
        Op(Const4 {
            dest: v(3),
            value: 3,
        }),
        Op(IfEq {
            reg1: v(2),
            reg2: v(3),
            offset: label("done"),
        }),
        Op(Const4 {
            dest: v(3),
            value: 1,
        }),
        static_call(PERSISTABLE, "shirazXmlSpend", SPEND, &[p(1), v(3)]),
    ]);
    ops.extend(attribute(v(2), "name"));
    ops.extend([
        static_call(PERSISTABLE, "shirazReadXmlValue", READ_VALUE, &[p(0), p(1)]),
        Op(MoveResultObject { dest: v(3) }),
        interface_call(
            MAP,
            "put",
            "(Ljava/lang/Object;Ljava/lang/Object;)Ljava/lang/Object;",
            &[v(1), v(2), v(3)],
        ),
        Op(Goto {
            offset: label("next"),
        }),
        Label(label("done")),
        Op(ReturnObject { src: v(0) }),
        Label(label("invalid")),
    ]);
    ops.extend(exception(IO, "Persistable XML depth limit"));
    helper("shirazReadXmlMap", READ_MAP, 9, ops)
}

fn branch(tag: &str, target: &str) -> [SmaliOp; 4] {
    [
        literal(v(1), tag),
        virtual_call(STRING, "equals", "(Ljava/lang/Object;)Z", &[v(1), v(0)]),
        Op(MoveResult { dest: v(1) }),
        Op(IfNez {
            reg: v(1),
            offset: label(target),
        }),
    ]
}

pub(super) fn value() -> SmaliMethod {
    let mut ops = vec![
        virtual_call(PARSER, "getName", "()Ljava/lang/String;", &[p(0)]),
        Op(MoveResultObject { dest: v(0) }),
    ];
    ops.extend(branch("null", "null"));
    ops.extend(branch("string", "string"));
    ops.extend(branch(NESTED, "nested"));
    for (name, boxed, _) in values::TYPES {
        ops.push(values::token(v(2), boxed));
        if boxed != STRING {
            ops.extend(branch(name, "scalar"));
        }
        ops.extend(branch(&format!("{name}-array"), "array"));
    }
    ops.extend(exception(IO, "Unknown persistable XML tag"));
    ops.extend([
        Label(label("nested")),
        static_call(PERSISTABLE, "shirazReadXmlMap", READ_MAP, &[p(0), p(1)]),
        Op(MoveResultObject { dest: v(0) }),
        Op(ReturnObject { src: v(0) }),
        Label(label("array")),
        static_call(
            PERSISTABLE,
            "shirazReadXmlArray",
            READ_ARRAY,
            &[p(0), p(1), v(2)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        Op(ReturnObject { src: v(0) }),
        Label(label("string")),
        virtual_call(PARSER, "nextText", "()Ljava/lang/String;", &[p(0)]),
        Op(MoveResultObject { dest: v(0) }),
        Op(ReturnObject { src: v(0) }),
        Label(label("scalar")),
    ]);
    ops.extend(attribute(v(1), "value"));
    ops.extend([
        static_call(PERSISTABLE, "shirazXmlParse", values::PARSE, &[v(2), v(1)]),
        Op(MoveResultObject { dest: v(0) }),
        Op(Goto {
            offset: label("end"),
        }),
        Label(label("null")),
        Op(Const4 {
            dest: v(0),
            value: 0,
        }),
        Label(label("end")),
    ]);
    ops.extend(expect(p(0), None));
    ops.push(Op(ReturnObject { src: v(0) }));
    helper("shirazReadXmlValue", READ_VALUE, 10, ops)
}

pub(super) fn array() -> SmaliMethod {
    let mut ops = Vec::from(attribute(v(0), "num"));
    ops.extend([
        static_call(
            "Ljava/lang/Integer;",
            "parseInt",
            "(Ljava/lang/String;)I",
            &[v(0)],
        ),
        Op(MoveResult { dest: v(0) }),
        static_call(PERSISTABLE, "shirazXmlSpend", SPEND, &[p(1), v(0)]),
        static_call(
            ARRAY,
            "newInstance",
            "(Ljava/lang/Class;I)Ljava/lang/Object;",
            &[p(2), v(0)],
        ),
        Op(MoveResultObject { dest: v(1) }),
        Op(Const4 {
            dest: v(2),
            value: 0,
        }),
        Label(label("next")),
        Op(IfGe {
            reg1: v(2),
            reg2: v(0),
            offset: label("done"),
        }),
    ]);
    ops.extend(expect(p(0), Some("item")));
    ops.extend(attribute(v(3), "value"));
    ops.extend([
        static_call(PERSISTABLE, "shirazXmlParse", values::PARSE, &[p(2), v(3)]),
        Op(MoveResultObject { dest: v(3) }),
        static_call(
            ARRAY,
            "set",
            "(Ljava/lang/Object;ILjava/lang/Object;)V",
            &[v(1), v(2), v(3)],
        ),
    ]);
    ops.extend(expect(p(0), None));
    ops.extend([
        Op(AddIntLit8 {
            dest: v(2),
            src: v(2),
            literal: 1,
        }),
        Op(Goto {
            offset: label("next"),
        }),
        Label(label("done")),
    ]);
    ops.extend(expect(p(0), None));
    ops.push(Op(ReturnObject { src: v(1) }));
    helper("shirazReadXmlArray", READ_ARRAY, 10, ops)
}
