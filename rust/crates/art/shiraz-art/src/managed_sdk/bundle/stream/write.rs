// SPDX-License-Identifier: GPL-3.0-only
//! Stream ordinary Android XML with the platform serializer. Keep the
//! original value until the type has been checked against the allowlist.
use super::*;

const WRITE_MAP: &str = "(Lorg/xmlpull/v1/XmlSerializer;Landroid/os/PersistableBundle;[II)V";
const WRITE_ARRAY: &str = "(Lorg/xmlpull/v1/XmlSerializer;Ljava/lang/Object;[I)V";
const ITER: &str = "Ljava/util/Iterator;";

// v7 is always a null namespace. v8 holds the attribute name.
fn element(writer: SmaliRegister, open: bool, tag: SmaliRegister) -> SmaliOp {
    interface_call(
        WRITER,
        if open { "startTag" } else { "endTag" },
        "(Ljava/lang/String;Ljava/lang/String;)Lorg/xmlpull/v1/XmlSerializer;",
        &[writer, v(7), tag],
    )
}

fn attribute(name: &str, value: SmaliRegister) -> [SmaliOp; 2] {
    [
        literal(v(8), name),
        interface_call(
            WRITER,
            "attribute",
            "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Lorg/xmlpull/v1/XmlSerializer;",
            &[p(0), v(7), v(8), value],
        ),
    ]
}

pub(super) fn stream() -> SmaliMethod {
    let mut ops = Vec::from(allowance());
    ops.extend(construct(v(2), STREAM, output::INIT, &[p(1)]));
    ops.extend([
        static_call(
            "Landroid/util/Xml;",
            "newSerializer",
            "()Lorg/xmlpull/v1/XmlSerializer;",
            &[],
        ),
        Op(MoveResultObject { dest: v(3) }),
        literal(v(4), "UTF-8"),
        interface_call(
            WRITER,
            "setOutput",
            "(Ljava/io/OutputStream;Ljava/lang/String;)V",
            &[v(3), v(2), v(4)],
        ),
        Op(Const4 {
            dest: v(7),
            value: 0,
        }),
        literal(v(4), "bundle"),
        element(v(3), true, v(4)),
        static_call(
            PERSISTABLE,
            "shirazWriteXmlMap",
            WRITE_MAP,
            &[v(3), p(0), v(0), v(1)],
        ),
        element(v(3), false, v(4)),
        interface_call(WRITER, "flush", "()V", &[v(3)]),
        Op(ReturnVoid),
    ]);
    implementation("writeToStream", output::INIT, 8, ops)
}

pub(super) fn map() -> SmaliMethod {
    let mut ops = vec![
        Op(Const16 {
            dest: v(1),
            value: MAX_DEPTH,
        }),
        Op(IfGt {
            reg1: p(3),
            reg2: v(1),
            offset: label("invalid"),
        }),
        Op(Const4 {
            dest: v(7),
            value: 0,
        }),
        virtual_call(BASE, "keySet", "()Ljava/util/Set;", &[p(1)]),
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
        Op(Const4 {
            dest: v(1),
            value: 1,
        }),
        static_call(PERSISTABLE, "shirazXmlSpend", SPEND, &[p(2), v(1)]),
        interface_call(ITER, "next", "()Ljava/lang/Object;", &[v(0)]),
        Op(MoveResultObject { dest: v(1) }),
        Op(CheckCast {
            dest: v(1),
            class: STRING.into(),
        }),
        virtual_call(
            BASE,
            "get",
            "(Ljava/lang/String;)Ljava/lang/Object;",
            &[p(1), v(1)],
        ),
        Op(MoveResultObject { dest: v(2) }),
        static_call(PERSISTABLE, "shirazXmlTag", values::TAG, &[v(2)]),
        Op(MoveResultObject { dest: v(3) }),
        element(p(0), true, v(3)),
        Op(IfEqz {
            reg: v(1),
            offset: label("contents"),
        }),
    ];
    ops.extend(attribute("name", v(1)));
    ops.extend([
        Label(label("contents")),
        Op(IfEqz {
            reg: v(2),
            offset: label("end"),
        }),
        Op(InstanceOf {
            dest: v(4),
            src: v(2),
            class: PERSISTABLE.into(),
        }),
        Op(IfEqz {
            reg: v(4),
            offset: label("scalar"),
        }),
        Op(CheckCast {
            dest: v(2),
            class: PERSISTABLE.into(),
        }),
        Op(AddIntLit8 {
            dest: v(4),
            src: p(3),
            literal: 1,
        }),
        static_call(
            PERSISTABLE,
            "shirazWriteXmlMap",
            WRITE_MAP,
            &[p(0), v(2), p(2), v(4)],
        ),
        Op(Goto {
            offset: label("end"),
        }),
        Label(label("scalar")),
        Op(InstanceOf {
            dest: v(4),
            src: v(2),
            class: STRING.into(),
        }),
        Op(IfEqz {
            reg: v(4),
            offset: label("other"),
        }),
        Op(CheckCast {
            dest: v(2),
            class: STRING.into(),
        }),
        interface_call(
            WRITER,
            "text",
            "(Ljava/lang/String;)Lorg/xmlpull/v1/XmlSerializer;",
            &[p(0), v(2)],
        ),
        Op(Goto {
            offset: label("end"),
        }),
        Label(label("other")),
        virtual_call(OBJECT, "getClass", "()Ljava/lang/Class;", &[v(2)]),
        Op(MoveResultObject { dest: v(4) }),
        virtual_call(CLASS, "isArray", "()Z", &[v(4)]),
        Op(MoveResult { dest: v(4) }),
        Op(IfEqz {
            reg: v(4),
            offset: label("number"),
        }),
        static_call(
            PERSISTABLE,
            "shirazWriteXmlArray",
            WRITE_ARRAY,
            &[p(0), v(2), p(2)],
        ),
        Op(Goto {
            offset: label("end"),
        }),
        Label(label("number")),
        virtual_call(OBJECT, "toString", "()Ljava/lang/String;", &[v(2)]),
        Op(MoveResultObject { dest: v(4) }),
    ]);
    ops.extend(attribute("value", v(4)));
    ops.extend([
        Label(label("end")),
        element(p(0), false, v(3)),
        Op(Goto16 {
            offset: label("next"),
        }),
        Label(label("done")),
        Op(ReturnVoid),
        Label(label("invalid")),
    ]);
    ops.extend(exception(IO, "Persistable XML depth limit"));
    helper("shirazWriteXmlMap", WRITE_MAP, 9, ops)
}

pub(super) fn array() -> SmaliMethod {
    let mut ops = vec![
        Op(Const4 {
            dest: v(7),
            value: 0,
        }),
        static_call(ARRAY, "getLength", "(Ljava/lang/Object;)I", &[p(1)]),
        Op(MoveResult { dest: v(0) }),
        static_call(PERSISTABLE, "shirazXmlSpend", SPEND, &[p(2), v(0)]),
        static_call(
            "Ljava/lang/Integer;",
            "toString",
            "(I)Ljava/lang/String;",
            &[v(0)],
        ),
        Op(MoveResultObject { dest: v(1) }),
    ];
    ops.extend(attribute("num", v(1)));
    ops.extend([
        literal(v(1), "item"),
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
        element(p(0), true, v(1)),
        static_call(
            ARRAY,
            "get",
            "(Ljava/lang/Object;I)Ljava/lang/Object;",
            &[p(1), v(2)],
        ),
        Op(MoveResultObject { dest: v(3) }),
        Op(IfEqz {
            reg: v(3),
            offset: label("end"),
        }),
        virtual_call(OBJECT, "toString", "()Ljava/lang/String;", &[v(3)]),
        Op(MoveResultObject { dest: v(3) }),
    ]);
    ops.extend(attribute("value", v(3)));
    ops.extend([
        Label(label("end")),
        element(p(0), false, v(1)),
        Op(AddIntLit8 {
            dest: v(2),
            src: v(2),
            literal: 1,
        }),
        Op(Goto {
            offset: label("next"),
        }),
        Label(label("done")),
        Op(ReturnVoid),
    ]);
    helper("shirazWriteXmlArray", WRITE_ARRAY, 9, ops)
}
