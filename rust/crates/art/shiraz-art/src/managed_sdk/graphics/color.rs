// SPDX-License-Identifier: GPL-3.0-only
//! Color overloads share the existing ColorSpace connector, sRGB component
//! clamping, and transfer function. Packed colors store alpha last in the
//! float interfaces and first in the ARGB integer.
mod packed;
mod transform;

use super::*;

const THREE: &str = "(FFF)Landroid/graphics/Color;";
const FOUR: &str = "(FFFF)Landroid/graphics/Color;";
const VALUE: &str = "(FFFFLandroid/graphics/ColorSpace;)Landroid/graphics/Color;";
const PACKED: &str = "(J)Landroid/graphics/Color;";
const PACK: &str = "(FFFFLandroid/graphics/ColorSpace;)J";
const NAMED: &str = "Landroid/graphics/ColorSpace$Named;";
const RGB: &str = "Landroid/graphics/ColorSpace$Rgb;";
const CONNECTOR: &str = "Landroid/graphics/ColorSpace$Connector;";
const CHANNELS: [&str; 4] = ["red", "green", "blue", "alpha"];

pub(super) fn extend(class: &mut SmaliClass) {
    constructors(class);
    packed::extend(class);
    luminance(class);
    transform::extend(class);
}

fn srgb() -> [SmaliOp; 3] {
    [
        Op(SGetObject {
            dest: v(0),
            field: member(NAMED, "SRGB", NAMED),
        }),
        static_call(
            SPACE,
            "get",
            "(Landroid/graphics/ColorSpace$Named;)Landroid/graphics/ColorSpace;",
            &[v(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
    ]
}

fn constructors(class: &mut SmaliClass) {
    let mut ops = Vec::from(srgb());
    ops.extend([
        static_call(COLOR, "valueOf", VALUE, &[p(0), p(1), p(2), p(3), v(0)]),
        Op(MoveResultObject { dest: v(0) }),
        Op(ReturnObject { src: v(0) }),
    ]);
    class.methods.push(static_method("valueOf", FOUR, 1, ops));
    class.methods.push(static_method(
        "valueOf",
        THREE,
        1,
        vec![
            Op(Const {
                dest: v(0),
                value: 1_f32.to_bits() as i32,
            }),
            static_call(COLOR, "valueOf", FOUR, &[p(0), p(1), p(2), v(0)]),
            Op(MoveResultObject { dest: v(0) }),
            Op(ReturnObject { src: v(0) }),
        ],
    ));

    let mut ops = vec![
        Op(ArrayLength {
            dest: v(0),
            array: p(0),
        }),
        Op(Const4 {
            dest: v(1),
            value: 4,
        }),
        Op(IfGe {
            reg1: v(0),
            reg2: v(1),
            offset: label("copy"),
        }),
    ];
    ops.extend(exception(
        "Ljava/lang/IllegalArgumentException;",
        "Color requires four components",
    ));
    ops.push(Label(label("copy")));
    for i in 0..4 {
        ops.extend([
            Op(Const4 {
                dest: v(i),
                value: i as i8,
            }),
            Op(AGet {
                dest: v(i),
                array: p(0),
                index: v(i),
            }),
        ]);
    }
    ops.extend([
        static_call(COLOR, "valueOf", VALUE, &[v(0), v(1), v(2), v(3), p(1)]),
        Op(MoveResultObject { dest: v(0) }),
        Op(ReturnObject { src: v(0) }),
    ]);
    class.methods.push(static_method(
        "valueOf",
        "([FLandroid/graphics/ColorSpace;)Landroid/graphics/Color;",
        4,
        ops,
    ));
    for (name, sig, constructor, params) in [
        ("rgb", "(FFF)I", THREE, vec![p(0), p(1), p(2)]),
        ("argb", "(FFFF)I", FOUR, vec![p(1), p(2), p(3), p(0)]),
    ] {
        class.methods.push(static_method(
            name,
            sig,
            1,
            vec![
                static_call(COLOR, "valueOf", constructor, &params),
                Op(MoveResultObject { dest: v(0) }),
                virtual_call(COLOR, "toArgb", "()I", &[v(0)]),
                Op(MoveResult { dest: v(0) }),
                Op(Return { src: v(0) }),
            ],
        ));
    }
}

fn luminance(class: &mut SmaliClass) {
    // Relative luminance operates on linear-light components. In particular
    // mid-gray is near 0.216, not the encoded sRGB component value of 0.502.
    let mut ops = vec![
        virtual_call(
            COLOR,
            "getColorSpace",
            "()Landroid/graphics/ColorSpace;",
            &[p(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        Op(CheckCast {
            dest: v(0),
            class: RGB.into(),
        }),
        virtual_call(
            RGB,
            "getEotf",
            "()Ljava/util/function/DoubleUnaryOperator;",
            &[v(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        Op(ConstWide16 {
            dest: v(1),
            value: 0,
        }),
    ];
    for (channel, weight) in CHANNELS.iter().zip([0.2126_f64, 0.7152, 0.0722]) {
        ops.extend([
            virtual_call(COLOR, channel, "()F", &[p(0)]),
            Op(MoveResult { dest: v(3) }),
            Op(FloatToDouble {
                dest: v(3),
                src: v(3),
            }),
            interface_call(
                "Ljava/util/function/DoubleUnaryOperator;",
                "applyAsDouble",
                "(D)D",
                &[v(0), v(3), v(4)],
            ),
            Op(MoveResultWide { dest: v(3) }),
            Op(ConstWide {
                dest: v(5),
                value: weight.to_bits() as i64,
            }),
            Op(MulDouble2Addr {
                reg: v(3),
                src: v(5),
            }),
            Op(AddDouble2Addr {
                reg: v(1),
                src: v(3),
            }),
        ]);
    }
    ops.extend([
        Op(DoubleToFloat {
            dest: v(0),
            src: v(1),
        }),
        Op(Return { src: v(0) }),
    ]);
    class
        .methods
        .push(implementation("luminance", "()F", 7, ops));
    for (sig, constructor, params) in [
        ("(I)F", "(I)Landroid/graphics/Color;", vec![p(0)]),
        ("(J)F", PACKED, vec![p(0), p(1)]),
    ] {
        class.methods.push(static_method(
            "luminance",
            sig,
            1,
            vec![
                static_call(COLOR, "valueOf", constructor, &params),
                Op(MoveResultObject { dest: v(0) }),
                virtual_call(COLOR, "luminance", "()F", &[v(0)]),
                Op(MoveResult { dest: v(0) }),
                Op(Return { src: v(0) }),
            ],
        ));
    }
}
