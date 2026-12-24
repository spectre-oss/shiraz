// SPDX-License-Identifier: GPL-3.0-only
//! Model the app's one rectangular SDR presentation surface, without
//! disclosing properties of monitors connected to the desktop.
mod values;

use super::{
    DISPLAY,
    dex::*,
    parcel::{PARCEL, creator},
};
use crate::Result;
use shiraz_types::android::SdkLevel;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, ObjectIdentifier, SmaliClass,
    SmaliOp::{self, Label, Op},
};

pub(super) const MODE: &str = "Landroid/view/Display$Mode;";
pub(super) const HDR: &str = "Landroid/view/Display$HdrCapabilities;";
const FACTORIES: [(&str, &str); 2] = [
    (MODE, "Landroid/view/ShirazModeCreator;"),
    (HDR, "Landroid/view/ShirazHdrCreator;"),
];

pub(super) fn surface(class: &mut SmaliClass, sdk: SdkLevel) {
    int_constants(
        class,
        &[
            ("FLAG_SUPPORTS_PROTECTED_BUFFERS", 1),
            ("FLAG_SECURE", 2),
            ("FLAG_PRIVATE", 4),
            ("FLAG_PRESENTATION", 8),
            ("FLAG_ROUND", 16),
            ("STATE_UNKNOWN", 0),
            ("STATE_OFF", 1),
            ("STATE_ON", 2),
            ("STATE_DOZE", 3),
            ("STATE_DOZE_SUSPEND", 4),
            ("STATE_VR", 5),
        ],
    );
    if sdk.level() >= 28 {
        int_constants(class, &[("STATE_ON_SUSPEND", 6)]);
    }
    class.methods.push(implementation(
        "getState",
        "()I",
        1,
        vec![
            virtual_call(DISPLAY, "isValid", "()Z", &[p(0)]),
            Op(MoveResult { dest: v(0) }),
            Op(IfEqz {
                reg: v(0),
                offset: label("done"),
            }),
            Op(Const4 {
                dest: v(0),
                value: 2,
            }),
            Label(label("done")),
            Op(Return { src: v(0) }),
        ],
    ));
    for (level, name, sig) in [
        (27, "isWideColorGamut", "()Z"),
        (29, "getCutout", "()Landroid/view/DisplayCutout;"),
        (
            29,
            "getPreferredWideGamutColorSpace",
            "()Landroid/graphics/ColorSpace;",
        ),
        (30, "isMinimalPostProcessingSupported", "()Z"),
        (
            31,
            "getDeviceProductInfo",
            "()Landroid/hardware/display/DeviceProductInfo;",
        ),
    ] {
        if sdk.level() >= level && !class.methods.iter().any(|m| m.name == name) {
            let ret = if sig == "()Z" {
                Return { src: v(0) }
            } else {
                ReturnObject { src: v(0) }
            };
            class.methods.push(implementation(
                name,
                sig,
                1,
                vec![
                    Op(Const4 {
                        dest: v(0),
                        value: 0,
                    }),
                    Op(ret),
                ],
            ));
        }
    }
    // SDL exposes no phase offset. Budget one frame at the current refresh
    // rate. The native presentation backend supplies a nominal rate headless.
    class.methods.push(implementation(
        "getAppVsyncOffsetNanos",
        "()J",
        2,
        vec![
            Op(ConstWide16 {
                dest: v(0),
                value: 0,
            }),
            Op(ReturnWide { src: v(0) }),
        ],
    ));
    class.methods.push(implementation(
        "getPresentationDeadlineNanos",
        "()J",
        4,
        vec![
            virtual_call(DISPLAY, "getRefreshRate", "()F", &[p(0)]),
            Op(MoveResult { dest: v(0) }),
            Op(FloatToDouble {
                dest: v(0),
                src: v(0),
            }),
            Op(ConstWide {
                dest: v(2),
                value: 1_000_000_000_f64.to_bits() as i64,
            }),
            Op(DivDouble {
                dest: v(0),
                src1: v(2),
                src2: v(0),
            }),
            static_call("Ljava/lang/Math;", "round", "(D)J", &[v(0), v(1)]),
            Op(MoveResultWide { dest: v(0) }),
            Op(ReturnWide { src: v(0) }),
        ],
    ));
}

pub(super) fn creators() -> [SmaliClass; 2] {
    FACTORIES.map(|(owner, name)| {
        creator::implementation_for(
            name,
            owner,
            static_call(
                owner,
                "shirazFromParcel",
                &format!("(Landroid/os/Parcel;){owner}"),
                &[p(1)],
            ),
        )
    })
}

pub(super) fn value(class: &mut SmaliClass, owner: &str, sdk: SdkLevel) -> Result<()> {
    let creator = if owner == MODE {
        FACTORIES[0].1
    } else {
        FACTORIES[1].1
    };
    creator::install(class, "CREATOR", creator)?;
    class
        .implements
        .push(ObjectIdentifier::from_jni_type("Landroid/os/Parcelable;"));
    class.methods.push(implementation(
        "describeContents",
        "()I",
        1,
        vec![
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            Op(Return { src: v(0) }),
        ],
    ));
    if owner == MODE {
        if sdk.level() >= 31 {
            class.methods.push(implementation(
                "getAlternativeRefreshRates",
                "()[F",
                1,
                vec![
                    Op(Const4 {
                        dest: v(0),
                        value: 0,
                    }),
                    Op(NewArray {
                        dest: v(0),
                        size_reg: v(0),
                        class: "[F".into(),
                    }),
                    Op(ReturnObject { src: v(0) }),
                ],
            ));
        }
        values::mode(class, sdk);
    } else {
        int_constants(
            class,
            &[
                ("HDR_TYPE_DOLBY_VISION", 1),
                ("HDR_TYPE_HDR10", 2),
                ("HDR_TYPE_HLG", 3),
            ],
        );
        if sdk.level() >= 29 {
            int_constants(class, &[("HDR_TYPE_HDR10_PLUS", 4)]);
        }
        values::hdr(class);
    }
    Ok(())
}
