// SPDX-License-Identifier: GPL-3.0-only
//! Array payloads are a signed length followed by individual values. A
//! Java char occupies an int in Parcel. Object entries carry a type tag.
use super::super::dex::*;
use super::{BAD, LIMIT, PARCEL};
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    SmaliClass, SmaliMethod,
    SmaliOp::{self, Label, Op},
};

const MAX_CAPACITY: i32 = 16 * 1024 * 1024;

pub(super) fn extend(class: &mut SmaliClass, sdk: shiraz_types::android::SdkLevel) {
    class.methods.extend([
        capacity(),
        write(false),
        write(true),
        read(Array::Chars),
        read(Array::FillChars),
        read(Array::Objects),
    ]);
    if sdk.level() >= 33 {
        class.methods.push(read(Array::Checked));
    }
}

// Calling ensure() here would invalidate handles and enlarge the payload.
// Grow just the backing buffer. The existing capacity getter also checks
// that the caller has not recycled this Parcel.
fn capacity() -> SmaliMethod {
    let mut ops = vec![
        virtual_call(PARCEL, "dataCapacity", "()I", &[p(0)]),
        Op(MoveResult { dest: v(0) }),
        Op(IfLtz {
            reg: p(1),
            offset: label("invalid"),
        }),
        Op(Const {
            dest: v(1),
            value: MAX_CAPACITY,
        }),
        Op(IfGt {
            reg1: p(1),
            reg2: v(1),
            offset: label("invalid"),
        }),
        Op(IfLe {
            reg1: p(1),
            reg2: v(0),
            offset: label("done"),
        }),
        Op(IGetObject {
            dest: v(0),
            object: p(0),
            field: member(PARCEL, "data", "[B"),
        }),
        Op(InvokeStatic {
            registers: vec![v(0), p(1)],
            method: call("Ljava/util/Arrays;", "copyOf", "([BI)[B"),
        }),
        Op(MoveResultObject { dest: v(0) }),
        Op(IPutObject {
            src: v(0),
            object: p(0),
            field: member(PARCEL, "data", "[B"),
        }),
        Label(label("done")),
        Op(ReturnVoid),
        Label(label("invalid")),
    ];
    ops.extend(exception(
        "Ljava/lang/IllegalArgumentException;",
        "Parcel capacity",
    ));
    implementation("setDataCapacity", "(I)V", 2, ops)
}

fn write(chars: bool) -> SmaliMethod {
    let mut ops = vec![
        Op(IfNez {
            reg: p(1),
            offset: label("present"),
        }),
        Op(Const4 {
            dest: v(0),
            value: -1,
        }),
        virtual_call(PARCEL, "writeInt", "(I)V", &[p(0), v(0)]),
        Op(ReturnVoid),
        Label(label("present")),
        Op(ArrayLength {
            dest: v(0),
            array: p(1),
        }),
        Op(Const {
            dest: v(1),
            value: if chars { MAX_CAPACITY / 4 - 1 } else { LIMIT },
        }),
        Op(IfGt {
            reg1: v(0),
            reg2: v(1),
            offset: label("invalid"),
        }),
        virtual_call(PARCEL, "writeInt", "(I)V", &[p(0), v(0)]),
    ];
    ops.extend(begin());
    let (name, sig) = if chars {
        ops.extend([
            Op(AGetChar {
                dest: v(2),
                array: p(1),
                index: v(1),
            }),
            virtual_call(PARCEL, "writeInt", "(I)V", &[p(0), v(2)]),
        ]);
        ("writeCharArray", "([C)V")
    } else {
        ops.extend([
            Op(AGetObject {
                dest: v(2),
                array: p(1),
                index: v(1),
            }),
            virtual_call(PARCEL, "writeValue", "(Ljava/lang/Object;)V", &[p(0), v(2)]),
        ]);
        ("writeArray", "([Ljava/lang/Object;)V")
    };
    ops.extend(end());
    ops.extend([Op(ReturnVoid), Label(label("invalid"))]);
    ops.extend(exception(BAD, "Invalid array length"));
    implementation(name, sig, 3, ops)
}

// Length in v0, index in v1.
fn begin() -> [SmaliOp; 3] {
    [
        Op(Const4 {
            dest: v(1),
            value: 0,
        }),
        Label(label("next")),
        Op(IfGe {
            reg1: v(1),
            reg2: v(0),
            offset: label("done"),
        }),
    ]
}

fn end() -> [SmaliOp; 3] {
    [
        Op(AddIntLit8 {
            dest: v(1),
            src: v(1),
            literal: 1,
        }),
        Op(Goto {
            offset: label("next"),
        }),
        Label(label("done")),
    ]
}

#[derive(Clone, Copy)]
enum Array {
    Chars,
    FillChars,
    Objects,
    Checked,
}

fn read(array: Array) -> SmaliMethod {
    let mut ops = Vec::new();
    if matches!(array, Array::Checked) {
        ops.push(super::require_class(2));
    }
    if matches!(array, Array::FillChars) {
        ops.extend([
            virtual_call(PARCEL, "readInt", "()I", &[p(0)]),
            Op(MoveResult { dest: v(0) }),
            Op(ArrayLength {
                dest: v(1),
                array: p(1),
            }),
            Op(IfNe {
                reg1: v(0),
                reg2: v(1),
                offset: label("invalid"),
            }),
        ]);
    } else {
        ops.extend(super::nullable_count());
    }
    let chars = matches!(array, Array::Chars | Array::FillChars);
    ops.extend(super::check_count(
        if chars { MAX_CAPACITY / 4 - 1 } else { LIMIT },
        2,
    ));
    let (name, signature) = match array {
        Array::Chars => {
            ops.push(Op(NewArray {
                dest: v(2),
                size_reg: v(0),
                class: "[C".into(),
            }));
            ("createCharArray", "()[C")
        }
        Array::FillChars => {
            ops.push(Op(MoveObject {
                dest: v(2),
                src: p(1),
            }));
            ("readCharArray", "([C)V")
        }
        Array::Objects => {
            ops.push(Op(NewArray {
                dest: v(2),
                size_reg: v(0),
                class: "[Ljava/lang/Object;".into(),
            }));
            ("readArray", "(Ljava/lang/ClassLoader;)[Ljava/lang/Object;")
        }
        Array::Checked => {
            ops.extend([
                Op(InvokeStatic {
                    registers: vec![p(2), v(0)],
                    method: call(
                        "Ljava/lang/reflect/Array;",
                        "newInstance",
                        "(Ljava/lang/Class;I)Ljava/lang/Object;",
                    ),
                }),
                Op(MoveResultObject { dest: v(2) }),
                Op(CheckCast {
                    dest: v(2),
                    class: "[Ljava/lang/Object;".into(),
                }),
            ]);
            (
                "readArray",
                "(Ljava/lang/ClassLoader;Ljava/lang/Class;)[Ljava/lang/Object;",
            )
        }
    };
    ops.extend(begin());
    if chars {
        ops.extend([
            virtual_call(PARCEL, "readInt", "()I", &[p(0)]),
            Op(MoveResult { dest: v(3) }),
            Op(IntToChar {
                dest: v(3),
                src: v(3),
            }),
            Op(APutChar {
                src: v(3),
                array: v(2),
                index: v(1),
            }),
        ]);
    } else {
        ops.extend([
            super::read_value(matches!(array, Array::Checked)),
            Op(MoveResultObject { dest: v(3) }),
            Op(APutObject {
                src: v(3),
                array: v(2),
                index: v(1),
            }),
        ]);
    }
    ops.extend(end());
    ops.push(if matches!(array, Array::FillChars) {
        Op(ReturnVoid)
    } else {
        Op(ReturnObject { src: v(2) })
    });
    ops.push(Label(label("invalid")));
    ops.extend(exception(BAD, "Invalid Parcel array length"));
    implementation(name, signature, 4, ops)
}
