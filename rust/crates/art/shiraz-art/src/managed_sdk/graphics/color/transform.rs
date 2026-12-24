// SPDX-License-Identifier: GPL-3.0-only
//! Reuse ColorSpace.Connector so the default intent, white point and
//! transfer functions are identical for packed and component inputs.
use super::*;

const CONNECT: &str = "(Landroid/graphics/ColorSpace;Landroid/graphics/ColorSpace;)Landroid/graphics/ColorSpace$Connector;";
const DEST: &str = "(JLandroid/graphics/ColorSpace;)J";
const VIA: &str = "(JLandroid/graphics/ColorSpace$Connector;)J";
const FLOATS: &str = "(FFFFLandroid/graphics/ColorSpace$Connector;)J";
const SPACES: &str = "(FFFFLandroid/graphics/ColorSpace;Landroid/graphics/ColorSpace;)J";

pub(super) fn extend(class: &mut SmaliClass) {
    class.methods.push(static_method(
        "convert",
        "(ILandroid/graphics/ColorSpace;)J",
        2,
        vec![
            static_call(COLOR, "pack", "(I)J", &[p(0)]),
            Op(MoveResultWide { dest: v(0) }),
            static_call(COLOR, "convert", DEST, &[v(0), v(1), p(1)]),
            Op(MoveResultWide { dest: v(0) }),
            Op(ReturnWide { src: v(0) }),
        ],
    ));
    class.methods.push(static_method(
        "convert",
        DEST,
        2,
        vec![
            static_call(
                COLOR,
                "colorSpace",
                "(J)Landroid/graphics/ColorSpace;",
                &[p(0), p(1)],
            ),
            Op(MoveResultObject { dest: v(0) }),
            static_call(SPACE, "connect", CONNECT, &[v(0), p(2)]),
            Op(MoveResultObject { dest: v(0) }),
            static_call(COLOR, "convert", VIA, &[p(0), p(1), v(0)]),
            Op(MoveResultWide { dest: v(0) }),
            Op(ReturnWide { src: v(0) }),
        ],
    ));
    let mut ops = Vec::new();
    for (name, reg) in CHANNELS.iter().zip(0..4) {
        ops.extend([
            static_call(COLOR, name, "(J)F", &[p(0), p(1)]),
            Op(MoveResult { dest: v(reg) }),
        ]);
    }
    ops.extend([
        static_call(COLOR, "convert", FLOATS, &[v(0), v(1), v(2), v(3), p(2)]),
        Op(MoveResultWide { dest: v(0) }),
        Op(ReturnWide { src: v(0) }),
    ]);
    class.methods.push(static_method("convert", VIA, 4, ops));
    class.methods.push(static_method(
        "convert",
        SPACES,
        2,
        vec![
            static_call(SPACE, "connect", CONNECT, &[p(4), p(5)]),
            Op(MoveResultObject { dest: v(0) }),
            static_call(COLOR, "convert", FLOATS, &[p(0), p(1), p(2), p(3), v(0)]),
            Op(MoveResultWide { dest: v(0) }),
            Op(ReturnWide { src: v(0) }),
        ],
    ));
    components(class);
}

fn components(class: &mut SmaliClass) {
    let mut ops = vec![
        virtual_call(CONNECTOR, "transform", "(FFF)[F", &[p(4), p(0), p(1), p(2)]),
        Op(MoveResultObject { dest: v(0) }),
        virtual_call(
            CONNECTOR,
            "getDestination",
            "()Landroid/graphics/ColorSpace;",
            &[p(4)],
        ),
        Op(MoveResultObject { dest: v(1) }),
    ];
    for i in 0..3 {
        ops.extend([
            Op(Const4 {
                dest: v(2),
                value: i as i8,
            }),
            Op(AGet {
                dest: p(i),
                array: v(0),
                index: v(2),
            }),
        ]);
    }
    ops.extend([
        static_call(COLOR, "pack", PACK, &[p(0), p(1), p(2), p(3), v(1)]),
        Op(MoveResultWide { dest: v(0) }),
        Op(ReturnWide { src: v(0) }),
    ]);
    class.methods.push(static_method("convert", FLOATS, 3, ops));
    // Keep unquantized object components when converting to the same space.
    class.methods.push(implementation(
        "convert",
        "(Landroid/graphics/ColorSpace;)Landroid/graphics/Color;",
        3,
        vec![
            virtual_call(
                COLOR,
                "getColorSpace",
                "()Landroid/graphics/ColorSpace;",
                &[p(0)],
            ),
            Op(MoveResultObject { dest: v(0) }),
            static_call(SPACE, "connect", CONNECT, &[v(0), p(1)]),
            Op(MoveResultObject { dest: v(0) }),
            virtual_call(COLOR, "getComponents", "()[F", &[p(0)]),
            Op(MoveResultObject { dest: v(1) }),
            virtual_call(CONNECTOR, "transform", "([F)[F", &[v(0), v(1)]),
            Op(MoveResultObject { dest: v(2) }),
            static_call(
                COLOR,
                "valueOf",
                "([FLandroid/graphics/ColorSpace;)Landroid/graphics/Color;",
                &[v(2), p(1)],
            ),
            Op(MoveResultObject { dest: v(0) }),
            Op(ReturnObject { src: v(0) }),
        ],
    ));
}
