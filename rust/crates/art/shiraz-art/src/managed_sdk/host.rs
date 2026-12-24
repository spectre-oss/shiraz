// SPDX-License-Identifier: GPL-3.0-only
//! Host display geometry and charging status. Export only the charging bit,
//! without adding power supply devices or host sysfs paths to the sandbox.

use super::dex::{implementation, replace};
use crate::Result;
use smali::smali_ops::{DexOp::*, v};
use smali::types::{SmaliClass, SmaliOp::Op};
use std::{fs, path::Path};

fn charging(supplies: &Path) -> bool {
    let Ok(items) = fs::read_dir(supplies) else {
        return false;
    };
    items.flatten().take(64).any(|entry| {
        let path = entry.path();
        fs::read_to_string(path.join("type")).is_ok_and(|s| s.trim() == "Battery")
            && fs::read_to_string(path.join("status"))
                .is_ok_and(|s| matches!(s.trim(), "Charging" | "Full"))
    })
}

pub(super) fn battery(class: &mut SmaliClass) -> Result<()> {
    let value =
        i8::from(cfg!(target_os = "linux") && charging(Path::new("/sys/class/power_supply")));
    replace(
        class,
        implementation(
            "isCharging",
            "()Z",
            1,
            vec![Op(Const4 { dest: v(0), value }), Op(Return { src: v(0) })],
        ),
    )
}

pub(super) fn display(class: &mut SmaliClass) {
    // All pixels of the rectangular SDL surface are usable.
    if !class.methods.iter().any(|m| m.name == "getCutout") {
        class.methods.push(implementation(
            "getCutout",
            "()Landroid/view/DisplayCutout;",
            1,
            vec![
                Op(Const4 {
                    dest: v(0),
                    value: 0,
                }),
                Op(ReturnObject { src: v(0) }),
            ],
        ));
    }
}

pub(super) fn gesture_thresholds(class: &mut SmaliClass, sdk: shiraz_types::android::SdkLevel) {
    use super::{VIEW_CONFIG, dex::call};
    use smali::{smali_ops::p, types::Modifier};
    // Half the default touch slop, and a 27 mm two-finger span at mdpi.
    // Use ViewConfiguration's own density when scaling these thresholds.
    for (api, name, dp) in [
        (28, "getScaledHoverSlop", 4),
        (29, "getScaledMinimumScalingSpan", 170),
    ] {
        if sdk.level() >= api && !class.methods.iter().any(|m| m.name == name) {
            class.methods.push(implementation(
                name,
                "()I",
                1,
                vec![
                    Op(Const16 {
                        dest: v(0),
                        value: dp,
                    }),
                    Op(InvokeDirect {
                        registers: vec![p(0), v(0)],
                        method: call(VIEW_CONFIG, "dp", "(I)I"),
                    }),
                    Op(MoveResult { dest: v(0) }),
                    Op(Return { src: v(0) }),
                ],
            ));
        }
    }
    // Dimensionless Android policy, with no device-specific override.
    for (api, name, is_static) in [
        (29, "getAmbiguousGestureMultiplier", true),
        (30, "getScaledAmbiguousGestureMultiplier", false),
    ] {
        if sdk.level() >= api && !class.methods.iter().any(|m| m.name == name) {
            let mut method = implementation(
                name,
                "()F",
                1,
                vec![
                    Op(Const {
                        dest: v(0),
                        value: 2f32.to_bits() as i32,
                    }),
                    Op(Return { src: v(0) }),
                ],
            );
            if is_static {
                method.modifiers.push(Modifier::Static);
            }
            class.methods.push(method);
        }
    }
}

pub(super) fn debug(class: &mut SmaliClass) {
    use super::dex::call;
    use smali::types::Modifier;
    // Keep nanosecond precision by going directly to the ART thread clock.
    if class.methods.iter().any(|m| m.name == "threadCpuTimeNanos") {
        return;
    }
    let mut method = implementation(
        "threadCpuTimeNanos",
        "()J",
        2,
        vec![
            Op(InvokeStatic {
                registers: vec![],
                method: call("Ldalvik/system/VMDebug;", "threadCpuTimeNanos", "()J"),
            }),
            Op(MoveResultWide { dest: v(0) }),
            Op(ReturnWide { src: v(0) }),
        ],
    );
    method.modifiers.push(Modifier::Static);
    class.methods.push(method);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_charging_or_full_battery_reports_charging() {
        let root = tempfile::tempdir().unwrap();
        assert!(!charging(root.path()));
        let device = root.path().join("BAT0");
        fs::create_dir(&device).unwrap();
        fs::write(device.join("type"), "Battery\n").unwrap();
        for (status, expected) in [
            ("Unknown", false),
            ("Discharging", false),
            ("Not charging", false),
            ("Charging\n", true),
            ("Full", true),
        ] {
            fs::write(device.join("status"), status).unwrap();
            assert_eq!(charging(root.path()), expected);
        }
        fs::write(device.join("type"), "Mains").unwrap();
        assert!(!charging(root.path()));
    }
}
