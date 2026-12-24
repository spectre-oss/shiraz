// SPDX-License-Identifier: GPL-3.0-only
//! Long colors use an ARGB integer in the high word for sRGB. Other
//! encodings use three half-floats, ten alpha bits and a six-bit space id.
use super::*;

pub(super) fn extend(class: &mut SmaliClass) {
    class.methods.push(static_method(
        "pack",
        "(I)J",
        3,
        vec![
            Op(IntToLong {
                dest: v(0),
                src: p(0),
            }),
            Op(Const16 {
                dest: v(2),
                value: 32,
            }),
            Op(ShlLong {
                dest: v(0),
                src1: v(0),
                src2: v(2),
            }),
            Op(ReturnWide { src: v(0) }),
        ],
    ));
    for (sig, constructor, params) in [
        ("(FFF)J", THREE, vec![p(0), p(1), p(2)]),
        ("(FFFF)J", FOUR, vec![p(0), p(1), p(2), p(3)]),
        (PACK, VALUE, vec![p(0), p(1), p(2), p(3), p(4)]),
    ] {
        class.methods.push(static_method(
            "pack",
            sig,
            2,
            vec![
                static_call(COLOR, "valueOf", constructor, &params),
                Op(MoveResultObject { dest: v(0) }),
                virtual_call(COLOR, "pack", "()J", &[v(0)]),
                Op(MoveResultWide { dest: v(0) }),
                Op(ReturnWide { src: v(0) }),
            ],
        ));
    }
    space(class);
    channels(class);
    let mut ops = vec![
        static_call(
            COLOR,
            "colorSpace",
            "(J)Landroid/graphics/ColorSpace;",
            &[p(0), p(1)],
        ),
        Op(MoveResultObject { dest: v(4) }),
    ];
    for (channel, reg) in CHANNELS.iter().zip(0..4) {
        ops.extend([
            static_call(COLOR, channel, "(J)F", &[p(0), p(1)]),
            Op(MoveResult { dest: v(reg) }),
        ]);
    }
    ops.extend([
        static_call(COLOR, "valueOf", VALUE, &[v(0), v(1), v(2), v(3), v(4)]),
        Op(MoveResultObject { dest: v(0) }),
        Op(ReturnObject { src: v(0) }),
    ]);
    class.methods.push(static_method("valueOf", PACKED, 5, ops));
    class.methods.push(static_method(
        "toArgb",
        "(J)I",
        1,
        vec![
            static_call(COLOR, "valueOf", PACKED, &[p(0), p(1)]),
            Op(MoveResultObject { dest: v(0) }),
            virtual_call(COLOR, "toArgb", "()I", &[v(0)]),
            Op(MoveResult { dest: v(0) }),
            Op(Return { src: v(0) }),
        ],
    ));
}

fn id() -> [SmaliOp; 2] {
    [
        Op(LongToInt {
            dest: v(0),
            src: p(0),
        }),
        Op(AndIntLit8 {
            dest: v(0),
            src: v(0),
            literal: 63,
        }),
    ]
}

fn space(class: &mut SmaliClass) {
    let mut ops = Vec::from(id());
    ops.extend([
        static_call(
            NAMED,
            "values",
            "()[Landroid/graphics/ColorSpace$Named;",
            &[],
        ),
        Op(MoveResultObject { dest: v(1) }),
        Op(ArrayLength {
            dest: v(2),
            array: v(1),
        }),
        Op(IfGe {
            reg1: v(0),
            reg2: v(2),
            offset: label("bad"),
        }),
        Op(AGetObject {
            dest: v(0),
            array: v(1),
            index: v(0),
        }),
        static_call(
            SPACE,
            "get",
            "(Landroid/graphics/ColorSpace$Named;)Landroid/graphics/ColorSpace;",
            &[v(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        Op(ReturnObject { src: v(0) }),
        Label(label("bad")),
    ]);
    ops.extend(exception(
        "Ljava/lang/IllegalArgumentException;",
        "Unknown color space id",
    ));
    class.methods.push(static_method(
        "colorSpace",
        "(J)Landroid/graphics/ColorSpace;",
        3,
        ops,
    ));
    for (name, signature) in [
        ("isSrgb", "(J)Z"),
        ("isInColorSpace", "(JLandroid/graphics/ColorSpace;)Z"),
    ] {
        let mut ops = Vec::from(id());
        if name == "isSrgb" {
            ops.push(Op(IfNez {
                reg: v(0),
                offset: label("no"),
            }));
        } else {
            ops.extend([
                virtual_call(SPACE, "getId", "()I", &[p(2)]),
                Op(MoveResult { dest: v(1) }),
                Op(IfNe {
                    reg1: v(0),
                    reg2: v(1),
                    offset: label("no"),
                }),
            ]);
        }
        ops.extend([
            Op(Const4 {
                dest: v(0),
                value: 1,
            }),
            Op(Return { src: v(0) }),
            Label(label("no")),
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            Op(Return { src: v(0) }),
        ]);
        class.methods.push(static_method(name, signature, 2, ops));
    }
    class.methods.push(static_method(
        "isWideGamut",
        "(J)Z",
        1,
        vec![
            static_call(
                COLOR,
                "colorSpace",
                "(J)Landroid/graphics/ColorSpace;",
                &[p(0), p(1)],
            ),
            Op(MoveResultObject { dest: v(0) }),
            virtual_call(SPACE, "isWideGamut", "()Z", &[v(0)]),
            Op(MoveResult { dest: v(0) }),
            Op(Return { src: v(0) }),
        ],
    ));
}

fn channels(class: &mut SmaliClass) {
    for (name, shift) in CHANNELS.iter().zip([48, 32, 16, 6]) {
        let mut ops = Vec::from(id());
        ops.extend([
            Op(IfNez {
                reg: v(0),
                offset: label("half"),
            }),
            Op(Const16 {
                dest: v(0),
                value: 32,
            }),
            Op(UshrLong {
                dest: v(0),
                src1: p(0),
                src2: v(0),
            }),
            Op(LongToInt {
                dest: v(0),
                src: v(0),
            }),
            static_call(COLOR, name, "(I)I", &[v(0)]),
            Op(MoveResult { dest: v(0) }),
            Op(Const {
                dest: v(1),
                value: 255_f32.to_bits() as i32,
            }),
            Op(Goto {
                offset: label("scale"),
            }),
            Label(label("half")),
            Op(Const16 {
                dest: v(0),
                value: shift,
            }),
            Op(UshrLong {
                dest: v(0),
                src1: p(0),
                src2: v(0),
            }),
            Op(LongToInt {
                dest: v(0),
                src: v(0),
            }),
        ]);
        if shift == 6 {
            ops.extend([
                Op(AndIntLit16 {
                    dest: v(0),
                    src: v(0),
                    literal: 1023,
                }),
                Op(Const {
                    dest: v(1),
                    value: 1023_f32.to_bits() as i32,
                }),
            ]);
        } else {
            ops.extend([
                Op(IntToShort {
                    dest: v(0),
                    src: v(0),
                }),
                static_call("Landroid/util/Half;", "toFloat", "(S)F", &[v(0)]),
                Op(MoveResult { dest: v(0) }),
                Op(Return { src: v(0) }),
            ]);
        }
        ops.extend([
            Label(label("scale")),
            Op(IntToFloat {
                dest: v(0),
                src: v(0),
            }),
            Op(DivFloat {
                dest: v(0),
                src1: v(0),
                src2: v(1),
            }),
            Op(Return { src: v(0) }),
        ]);
        class.methods.push(static_method(name, "(J)F", 2, ops));
    }
}
