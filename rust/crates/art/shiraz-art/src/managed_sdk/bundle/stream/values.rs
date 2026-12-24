// SPDX-License-Identifier: GPL-3.0-only
//! Only these scalar types and their one-dimensional arrays are legal.
//! Class references come from the runtime, never from an XML attribute.
use super::*;

pub(super) const TAG: &str = "(Ljava/lang/Object;)Ljava/lang/String;";
pub(super) const PARSE: &str = "(Ljava/lang/Class;Ljava/lang/String;)Ljava/lang/Object;";
const BOOLEAN: &str = "Ljava/lang/Boolean;";

// XML tag, boxed type, array type.
pub(super) const TYPES: [(&str, &str, &str); 5] = [
    ("string", STRING, "[Ljava/lang/String;"),
    ("int", "Ljava/lang/Integer;", "[I"),
    ("long", "Ljava/lang/Long;", "[J"),
    ("double", "Ljava/lang/Double;", "[D"),
    ("boolean", BOOLEAN, "[Z"),
];

pub(super) fn token(dest: SmaliRegister, boxed: &str) -> SmaliOp {
    if boxed == STRING {
        Op(ConstClass {
            dest,
            class: STRING.into(),
        })
    } else {
        Op(SGetObject {
            dest,
            field: member(boxed, "TYPE", CLASS),
        })
    }
}

pub(super) fn tag() -> SmaliMethod {
    let mut ops = vec![
        Op(IfNez {
            reg: p(0),
            offset: label("present"),
        }),
        literal(v(0), "null"),
        Op(ReturnObject { src: v(0) }),
        Label(label("present")),
    ];
    let mut add = |name: &str, ty: &str| {
        let next = label(&format!("after_{name}"));
        ops.extend([
            Op(InstanceOf {
                dest: v(0),
                src: p(0),
                class: ty.into(),
            }),
            Op(IfEqz {
                reg: v(0),
                offset: next.clone(),
            }),
            literal(v(0), name),
            Op(ReturnObject { src: v(0) }),
            Label(next),
        ]);
    };
    add(NESTED, PERSISTABLE);
    for (name, boxed, array) in TYPES {
        add(name, boxed);
        add(&format!("{name}-array"), array);
    }
    ops.extend(exception(IO, "Value cannot be persisted"));
    helper("shirazXmlTag", TAG, 2, ops)
}

pub(super) fn parse() -> SmaliMethod {
    let mut ops = vec![
        token(v(0), STRING),
        Op(IfNe {
            reg1: p(0),
            reg2: v(0),
            offset: label("primitive"),
        }),
        Op(ReturnObject { src: p(1) }),
        Label(label("primitive")),
        Op(IfEqz {
            reg: p(1),
            offset: label("invalid"),
        }),
    ];
    for (name, boxed, _) in TYPES.into_iter().skip(1) {
        let next = label(&format!("after_{name}"));
        ops.extend([
            token(v(0), boxed),
            Op(IfNe {
                reg1: p(0),
                reg2: v(0),
                offset: next.clone(),
            }),
        ]);
        if boxed == BOOLEAN {
            for value in ["true", "false"] {
                ops.extend([
                    literal(v(0), value),
                    virtual_call(
                        STRING,
                        "equalsIgnoreCase",
                        "(Ljava/lang/String;)Z",
                        &[p(1), v(0)],
                    ),
                    Op(MoveResult { dest: v(0) }),
                    Op(IfNez {
                        reg: v(0),
                        offset: label("boolean"),
                    }),
                ]);
            }
            ops.extend([
                Op(Goto {
                    offset: label("invalid"),
                }),
                Label(label("boolean")),
            ]);
        }
        ops.extend([
            static_call(
                boxed,
                "valueOf",
                &format!("(Ljava/lang/String;){boxed}"),
                &[p(1)],
            ),
            Op(MoveResultObject { dest: v(0) }),
            Op(ReturnObject { src: v(0) }),
            Label(next),
        ]);
    }
    ops.push(Label(label("invalid")));
    ops.extend(exception(IO, "Invalid persistable XML value"));
    helper("shirazXmlParse", PARSE, 2, ops)
}
