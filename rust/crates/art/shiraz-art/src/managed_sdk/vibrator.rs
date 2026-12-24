// SPDX-License-Identifier: GPL-3.0-only
//! The desktop host has no vibration motor. Preserve argument validation
//! on legacy overloads and distinguish unsupported effects from unknown ones.
use super::dex::*;
use shiraz_types::android::SdkLevel;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, SmaliClass,
    SmaliOp::{Label, Op},
};

pub(super) const VIBRATOR: &str = "Landroid/os/Vibrator;";

pub(super) fn extend(class: &mut SmaliClass, sdk: SdkLevel) {
    for (sig, target) in [
        ("(JLandroid/media/AudioAttributes;)V", "(J)V"),
        ("([JILandroid/media/AudioAttributes;)V", "([JI)V"),
    ] {
        class.methods.push(implementation(
            "vibrate",
            sig,
            0,
            vec![
                virtual_call(VIBRATOR, "vibrate", target, &[p(0), p(1), p(2)]),
                Op(ReturnVoid),
            ],
        ));
    }
    if sdk.level() < 30 {
        return;
    }
    int_constants(
        class,
        &[
            ("VIBRATION_EFFECT_SUPPORT_UNKNOWN", 0),
            ("VIBRATION_EFFECT_SUPPORT_YES", 1),
            ("VIBRATION_EFFECT_SUPPORT_NO", 2),
        ],
    );
    for (level, name, ty) in [
        (30, "areEffectsSupported", "[I"),
        (30, "arePrimitivesSupported", "[Z"),
        (31, "getPrimitiveDurations", "[I"),
    ] {
        if sdk.level() < level {
            continue;
        }
        let mut ops = vec![
            Op(ArrayLength {
                dest: v(0),
                array: p(1),
            }),
            Op(NewArray {
                dest: v(0),
                size_reg: v(0),
                class: ty.into(),
            }),
        ];
        if name == "areEffectsSupported" {
            ops.extend([
                Op(Const4 {
                    dest: v(1),
                    value: 2,
                }),
                static_call("Ljava/util/Arrays;", "fill", "([II)V", &[v(0), v(1)]),
            ]);
        }
        ops.push(Op(ReturnObject { src: v(0) }));
        let mut m = implementation(name, &format!("([I){ty}"), 2, ops);
        m.modifiers.push(Modifier::Varargs);
        class.methods.push(m);
    }
    for (name, ret, no) in [
        ("areAllEffectsSupported", "I", 2),
        ("areAllPrimitivesSupported", "Z", 0),
    ] {
        // Empty queries are vacuously supported.
        let mut m = implementation(
            name,
            &format!("([I){ret}"),
            1,
            vec![
                Op(ArrayLength {
                    dest: v(0),
                    array: p(1),
                }),
                Op(IfEqz {
                    reg: v(0),
                    offset: label("empty"),
                }),
                Op(Const4 {
                    dest: v(0),
                    value: no,
                }),
                Op(Return { src: v(0) }),
                Label(label("empty")),
                Op(Const4 {
                    dest: v(0),
                    value: 1,
                }),
                Op(Return { src: v(0) }),
            ],
        );
        m.modifiers.push(Modifier::Varargs);
        class.methods.push(m);
    }
    if sdk.level() >= 31 {
        class.methods.push(implementation(
            "getId",
            "()I",
            1,
            vec![
                Op(Const4 {
                    dest: v(0),
                    value: -1,
                }),
                Op(Return { src: v(0) }),
            ],
        ));
    }
}
