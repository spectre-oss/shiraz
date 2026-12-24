// SPDX-License-Identifier: GPL-3.0-only
//! Configuration masks and resource tests from the public Android SDK.
use super::*;

pub(super) fn extend(class: &mut SmaliClass, sdk: SdkLevel) {
    int_constants(
        class,
        &[
            ("COLOR_MODE_HDR_MASK", 0x0c),
            ("COLOR_MODE_HDR_NO", 0x04),
            ("COLOR_MODE_HDR_SHIFT", 2),
            ("COLOR_MODE_HDR_UNDEFINED", 0),
            ("COLOR_MODE_HDR_YES", 0x08),
            ("COLOR_MODE_UNDEFINED", 0),
            ("COLOR_MODE_WIDE_COLOR_GAMUT_MASK", 3),
            ("COLOR_MODE_WIDE_COLOR_GAMUT_NO", 1),
            ("COLOR_MODE_WIDE_COLOR_GAMUT_UNDEFINED", 0),
            ("COLOR_MODE_WIDE_COLOR_GAMUT_YES", 2),
            ("DENSITY_DPI_UNDEFINED", 0),
            ("ORIENTATION_SQUARE", 3),
            ("SCREENLAYOUT_LAYOUTDIR_SHIFT", 6),
            ("SCREENLAYOUT_LAYOUTDIR_UNDEFINED", 0),
            ("SCREENLAYOUT_LONG_MASK", 0x30),
            ("SCREENLAYOUT_LONG_NO", 0x10),
            ("SCREENLAYOUT_LONG_UNDEFINED", 0),
            ("SCREENLAYOUT_LONG_YES", 0x20),
            ("SCREENLAYOUT_ROUND_MASK", 0x300),
            ("SCREENLAYOUT_ROUND_NO", 0x100),
            ("SCREENLAYOUT_ROUND_UNDEFINED", 0),
            ("SCREENLAYOUT_ROUND_YES", 0x200),
            ("SCREENLAYOUT_SIZE_LARGE", 3),
            ("SCREENLAYOUT_SIZE_MASK", 15),
            ("SCREENLAYOUT_SIZE_NORMAL", 2),
            ("SCREENLAYOUT_SIZE_SMALL", 1),
            ("SCREENLAYOUT_SIZE_UNDEFINED", 0),
            ("SCREENLAYOUT_SIZE_XLARGE", 4),
            ("SCREENLAYOUT_UNDEFINED", 0),
            ("SCREEN_HEIGHT_DP_UNDEFINED", 0),
            ("SCREEN_WIDTH_DP_UNDEFINED", 0),
            ("SMALLEST_SCREEN_WIDTH_DP_UNDEFINED", 0),
            ("UI_MODE_NIGHT_UNDEFINED", 0),
            ("UI_MODE_TYPE_APPLIANCE", 5),
            ("UI_MODE_TYPE_CAR", 3),
            ("UI_MODE_TYPE_DESK", 2),
            ("UI_MODE_TYPE_MASK", 15),
            ("UI_MODE_TYPE_TELEVISION", 4),
            ("UI_MODE_TYPE_UNDEFINED", 0),
            ("UI_MODE_TYPE_VR_HEADSET", 7),
            ("UI_MODE_TYPE_WATCH", 6),
        ],
    );
    for (since, name, property, mask, expected) in [
        (26, "isScreenWideColorGamut", COLOR, 3, 2),
        (26, "isScreenHdr", COLOR, 12, 8),
        (23, "isScreenRound", "screenLayout", 0x300, 0x200),
        (30, "isNightModeActive", "uiMode", 0x30, 0x20),
    ] {
        if sdk.level() < since {
            continue;
        }
        let mut ops = vec![
            Op(IGet {
                dest: v(0),
                object: p(0),
                field: member(CONFIG, property, "I"),
            }),
            Op(AndIntLit16 {
                dest: v(0),
                src: v(0),
                literal: mask,
            }),
            Op(Const16 {
                dest: v(1),
                value: expected,
            }),
            Op(IfNe {
                reg1: v(0),
                reg2: v(1),
                offset: label("no"),
            }),
        ];
        ops.extend(result());
        class.methods.push(implementation(name, "()Z", 2, ops));
    }
    let mut ops = vec![
        Op(IGet {
            dest: v(0),
            object: p(0),
            field: member(CONFIG, "screenLayout", "I"),
        }),
        Op(AndIntLit8 {
            dest: v(0),
            src: v(0),
            literal: 15,
        }),
        Op(IfEqz {
            reg: v(0),
            offset: label("no"),
        }),
        Op(IfLt {
            reg1: v(0),
            reg2: p(1),
            offset: label("no"),
        }),
    ];
    ops.extend(result());
    class
        .methods
        .push(implementation("isLayoutSizeAtLeast", "(I)Z", 1, ops));
    let mut reset = Vec::from(construct(v(0), CONFIG, "()V", &[]));
    reset.extend([
        Op(Const {
            dest: v(1),
            value: 1f32.to_bits() as i32,
        }),
        Op(IPut {
            src: v(1),
            object: v(0),
            field: member(CONFIG, "fontScale", "F"),
        }),
        virtual_call(
            CONFIG,
            "setTo",
            "(Landroid/content/res/Configuration;)V",
            &[p(0), v(0)],
        ),
        Op(ReturnVoid),
    ]);
    class
        .methods
        .push(implementation("setToDefaults", "()V", 2, reset));
}

fn result() -> [SmaliOp; 5] {
    [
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
    ]
}
