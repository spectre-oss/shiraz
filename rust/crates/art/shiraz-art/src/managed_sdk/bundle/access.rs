// SPDX-License-Identifier: GPL-3.0-only
//! Retain shallow copy semantics when constructing a Bundle from a
//! PersistableBundle or merging its entries with an existing BaseBundle.
use super::*;

pub(in super::super) fn base(class: &mut SmaliClass) {
    let values = || member(BASE, "values", "Ljava/util/Map;");
    class.methods.push(implementation(
        "putAll",
        "(Landroid/os/PersistableBundle;)V",
        2,
        vec![
            Op(IGetObject {
                dest: v(0),
                object: p(0),
                field: values(),
            }),
            Op(IGetObject {
                dest: v(1),
                object: p(1),
                field: values(),
            }),
            Op(InvokeInterface {
                registers: vec![v(0), v(1)],
                method: call("Ljava/util/Map;", "putAll", "(Ljava/util/Map;)V"),
            }),
            Op(ReturnVoid),
        ],
    ));
}

pub(super) fn extend(class: &mut SmaliClass) {
    let mut init = implementation(
        "<init>",
        "(Landroid/os/PersistableBundle;)V",
        0,
        vec![
            Op(InvokeDirect {
                registers: vec![p(0), p(1)],
                method: call(BASE, "<init>", "(Landroid/os/BaseBundle;)V"),
            }),
            Op(ReturnVoid),
        ],
    );
    init.modifiers.push(Modifier::Constructor);
    class.methods.extend([
        init,
        // The two-argument Android overload has a boxed return type. Keep
        // BaseBundle's unboxed accessor for callers already compiled for it.
        implementation(
            "getByte",
            "(Ljava/lang/String;B)Ljava/lang/Byte;",
            1,
            vec![
                virtual_call(
                    BASE,
                    "getByte",
                    "(Ljava/lang/String;B)B",
                    &[p(0), p(1), p(2)],
                ),
                Op(MoveResult { dest: v(0) }),
                Op(InvokeStatic {
                    registers: vec![v(0)],
                    method: call("Ljava/lang/Byte;", "valueOf", "(B)Ljava/lang/Byte;"),
                }),
                Op(MoveResultObject { dest: v(0) }),
                Op(ReturnObject { src: v(0) }),
            ],
        ),
        implementation(
            "putCharSequenceArrayList",
            "(Ljava/lang/String;Ljava/util/ArrayList;)V",
            1,
            vec![
                Op(IGetObject {
                    dest: v(0),
                    object: p(0),
                    field: member(BASE, "values", "Ljava/util/Map;"),
                }),
                Op(InvokeInterface {
                    registers: vec![v(0), p(1), p(2)],
                    method: call(
                        "Ljava/util/Map;",
                        "put",
                        "(Ljava/lang/Object;Ljava/lang/Object;)Ljava/lang/Object;",
                    ),
                }),
                Op(ReturnVoid),
            ],
        ),
        implementation(
            "getCharSequenceArrayList",
            "(Ljava/lang/String;)Ljava/util/ArrayList;",
            2,
            vec![
                Op(ConstClass {
                    dest: v(0),
                    class: LIST.into(),
                }),
                Op(Const4 {
                    dest: v(1),
                    value: 0,
                }),
                virtual_call(
                    BASE,
                    "value",
                    "(Ljava/lang/String;Ljava/lang/Class;Ljava/lang/Object;)Ljava/lang/Object;",
                    &[p(0), p(1), v(0), v(1)],
                ),
                Op(MoveResultObject { dest: v(0) }),
                Op(CheckCast {
                    dest: v(0),
                    class: LIST.into(),
                }),
                Op(ReturnObject { src: v(0) }),
            ],
        ),
    ]);
}
