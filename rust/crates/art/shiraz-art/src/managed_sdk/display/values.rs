// SPDX-License-Identifier: GPL-3.0-only
//! Parcel round trips for the presentation backend's one non-HDR mode.
//! Reject unsupported display descriptions rather than silently dropping
//! fields or allocating arrays sized by untrusted parcel data.
use super::*;

const WRITE: &str = "(Landroid/os/Parcel;I)V";
const EQUALS: &str = "(Ljava/lang/Object;)Z";

fn reader(class: &mut SmaliClass, owner: &str, mut ops: Vec<SmaliOp>) {
    ops.push(Label(label("invalid")));
    ops.extend(exception(
        "Landroid/os/BadParcelableException;",
        "Invalid or unsupported display description",
    ));
    let mut method = static_method(
        "shirazFromParcel",
        &format!("(Landroid/os/Parcel;){owner}"),
        5,
        ops,
    );
    method.modifiers = vec![Modifier::Static];
    class.methods.push(method);
}

fn read_integer(dest: u16) -> [SmaliOp; 2] {
    [
        virtual_call(PARCEL, "readInt", "()I", &[p(0)]),
        Op(MoveResult { dest: v(dest) }),
    ]
}

pub(super) fn mode(class: &mut SmaliClass, sdk: SdkLevel) {
    // All supported modes have id 1 and no alternate refresh rates.
    let mut write = Vec::new();
    for getter in [
        "getModeId",
        "getPhysicalWidth",
        "getPhysicalHeight",
        "getRefreshRate",
    ] {
        let (ret, method, sig) = if getter == "getRefreshRate" {
            ("()F", "writeFloat", "(F)V")
        } else {
            ("()I", "writeInt", "(I)V")
        };
        write.extend([
            virtual_call(MODE, getter, ret, &[p(0)]),
            Op(MoveResult { dest: v(0) }),
            virtual_call(PARCEL, method, sig, &[p(1), v(0)]),
        ]);
    }
    let mut read = Vec::new();
    read.extend(read_integer(0));
    read.extend([
        Op(Const4 {
            dest: v(1),
            value: 1,
        }),
        Op(IfNe {
            reg1: v(0),
            reg2: v(1),
            offset: label("invalid"),
        }),
    ]);
    for reg in [0, 1] {
        read.extend(read_integer(reg));
        read.push(Op(IfLez {
            reg: v(reg),
            offset: label("invalid"),
        }));
    }
    read.extend([
        virtual_call(PARCEL, "readFloat", "()F", &[p(0)]),
        Op(MoveResult { dest: v(2) }),
        static_call("Ljava/lang/Float;", "isFinite", "(F)Z", &[v(2)]),
        Op(MoveResult { dest: v(3) }),
        Op(IfEqz {
            reg: v(3),
            offset: label("invalid"),
        }),
        Op(Const4 {
            dest: v(3),
            value: 0,
        }),
        Op(CmplFloat {
            dest: v(3),
            src1: v(2),
            src2: v(3),
        }),
        Op(IfLez {
            reg: v(3),
            offset: label("invalid"),
        }),
    ]);
    if sdk.level() >= 31 {
        write.extend([
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            virtual_call(PARCEL, "writeInt", "(I)V", &[p(1), v(0)]),
        ]);
        read.extend(read_integer(3));
        read.push(Op(IfNez {
            reg: v(3),
            offset: label("invalid"),
        }));
    }
    write.push(Op(ReturnVoid));
    class
        .methods
        .push(implementation("writeToParcel", WRITE, 1, write));
    read.extend(construct(v(3), MODE, "(IIF)V", &[v(0), v(1), v(2)]));
    read.push(Op(ReturnObject { src: v(3) }));
    reader(class, MODE, read);
    mode_identity(class);
}

fn mode_identity(class: &mut SmaliClass) {
    let mut equals = vec![
        Op(InstanceOf {
            dest: v(0),
            src: p(1),
            class: MODE.into(),
        }),
        Op(IfEqz {
            reg: v(0),
            offset: label("end"),
        }),
        Op(CheckCast {
            dest: p(1),
            class: MODE.into(),
        }),
    ];
    let mut hash = vec![Op(Const4 {
        dest: v(0),
        value: 1,
    })];
    for (name, ty) in [("width", "I"), ("height", "I"), ("refresh", "F")] {
        let read = |dest, object| {
            Op(IGet {
                dest,
                object,
                field: member(MODE, name, ty),
            })
        };
        equals.extend([read(v(1), p(0)), read(v(2), p(1))]);
        hash.push(read(v(1), p(0)));
        if ty == "F" {
            equals.extend([
                static_call("Ljava/lang/Float;", "compare", "(FF)I", &[v(1), v(2)]),
                Op(MoveResult { dest: v(1) }),
                Op(IfNez {
                    reg: v(1),
                    offset: label("different"),
                }),
            ]);
            hash.extend([
                static_call("Ljava/lang/Float;", "floatToIntBits", "(F)I", &[v(1)]),
                Op(MoveResult { dest: v(1) }),
            ]);
        } else {
            equals.push(Op(IfNe {
                reg1: v(1),
                reg2: v(2),
                offset: label("different"),
            }));
        }
        hash.extend([
            Op(MulIntLit8 {
                dest: v(0),
                src: v(0),
                literal: 31,
            }),
            Op(AddInt2Addr {
                reg: v(0),
                src: v(1),
            }),
        ]);
    }
    equals.extend([
        Op(Return { src: v(0) }),
        Label(label("different")),
        Op(Const4 {
            dest: v(0),
            value: 0,
        }),
        Label(label("end")),
        Op(Return { src: v(0) }),
    ]);
    hash.push(Op(Return { src: v(0) }));
    class
        .methods
        .push(implementation("equals", EQUALS, 3, equals));
    class
        .methods
        .push(implementation("hashCode", "()I", 2, hash));
}

pub(super) fn hdr(class: &mut SmaliClass) {
    // getSupportedHdrTypes is empty. All three luminances are INVALID_LUMINANCE.
    let invalid = (-1.0_f32).to_bits() as i32;
    let mut write = vec![
        Op(Const4 {
            dest: v(0),
            value: 0,
        }),
        virtual_call(PARCEL, "writeInt", "(I)V", &[p(1), v(0)]),
        Op(Const {
            dest: v(0),
            value: invalid,
        }),
    ];
    let mut read = Vec::new();
    read.extend(read_integer(0));
    read.extend([
        Op(IfNez {
            reg: v(0),
            offset: label("invalid"),
        }),
        Op(Const {
            dest: v(1),
            value: invalid,
        }),
    ]);
    for _ in 0..3 {
        write.push(virtual_call(PARCEL, "writeFloat", "(F)V", &[p(1), v(0)]));
        read.extend([
            virtual_call(PARCEL, "readFloat", "()F", &[p(0)]),
            Op(MoveResult { dest: v(0) }),
            Op(CmplFloat {
                dest: v(0),
                src1: v(0),
                src2: v(1),
            }),
            Op(IfNez {
                reg: v(0),
                offset: label("invalid"),
            }),
        ]);
    }
    write.push(Op(ReturnVoid));
    class
        .methods
        .push(implementation("writeToParcel", WRITE, 1, write));
    read.extend(construct(v(0), HDR, "()V", &[]));
    read.push(Op(ReturnObject { src: v(0) }));
    reader(class, HDR, read);
    // This final value type has no varying fields on an SDR-only backend.
    class.methods.push(implementation(
        "equals",
        EQUALS,
        1,
        vec![
            Op(InstanceOf {
                dest: v(0),
                src: p(1),
                class: HDR.into(),
            }),
            Op(Return { src: v(0) }),
        ],
    ));
    class.methods.push(implementation(
        "hashCode",
        "()I",
        1,
        vec![
            Op(Const4 {
                dest: v(0),
                value: 1,
            }),
            Op(Return { src: v(0) }),
        ],
    ));
}
