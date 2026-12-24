// SPDX-License-Identifier: GPL-3.0-only
//! PackageManager icon lookups use the resolved activity's resources and
//! PackageItemInfo's normal application and default-icon fallbacks.
use super::{dex::*, services::PACKAGES};
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    SmaliClass,
    SmaliOp::{self, Op},
};

const COMPONENT: &str = "Landroid/content/ComponentName;";
const INTENT: &str = "Landroid/content/Intent;";
const ACTIVITY: &str = "Landroid/content/pm/ActivityInfo;";
const RESOLVED: &str = "Landroid/content/pm/ResolveInfo;";
const MISSING: &str = "Landroid/content/pm/PackageManager$NameNotFoundException;";
const DRAWABLE: &str = "Landroid/graphics/drawable/Drawable;";

pub(super) fn extend(class: &mut SmaliClass) {
    for argument in [COMPONENT, INTENT] {
        let signature = format!("({argument}){DRAWABLE}");
        if class
            .methods
            .iter()
            .any(|m| m.name == "getActivityIcon" && m.signature.to_jni() == signature)
        {
            continue;
        }
        let mut ops = if argument == COMPONENT {
            vec![
                Op(Const4 {
                    dest: v(0),
                    value: 0,
                }),
                virtual_call(
                    PACKAGES,
                    "getActivityInfo",
                    &format!("({COMPONENT}I){ACTIVITY}"),
                    &[p(0), p(1), v(0)],
                ),
                Op(MoveResultObject { dest: v(0) }),
            ]
        } else {
            vec![
                virtual_call(INTENT, "getComponent", &format!("(){COMPONENT}"), &[p(1)]),
                Op(MoveResultObject { dest: v(0) }),
                Op(IfEqz {
                    reg: v(0),
                    offset: label("implicit"),
                }),
                virtual_call(
                    PACKAGES,
                    "getActivityIcon",
                    &format!("({COMPONENT}){DRAWABLE}"),
                    &[p(0), v(0)],
                ),
                Op(MoveResultObject { dest: v(0) }),
                Op(ReturnObject { src: v(0) }),
                SmaliOp::Label(label("implicit")),
                Op(Const {
                    dest: v(0),
                    value: 0x10000,
                }), // MATCH_DEFAULT_ONLY
                virtual_call(
                    PACKAGES,
                    "resolveActivity",
                    &format!("({INTENT}I){RESOLVED}"),
                    &[p(0), p(1), v(0)],
                ),
                Op(MoveResultObject { dest: v(0) }),
                Op(IfEqz {
                    reg: v(0),
                    offset: label("missing"),
                }),
                Op(IGetObject {
                    dest: v(0),
                    object: v(0),
                    field: member(RESOLVED, "activityInfo", ACTIVITY),
                }),
            ]
        };
        ops.extend([
            Op(IfEqz {
                reg: v(0),
                offset: label("missing"),
            }),
            virtual_call(
                ACTIVITY,
                "loadIcon",
                &format!("({PACKAGES}){DRAWABLE}"),
                &[v(0), p(0)],
            ),
            Op(MoveResultObject { dest: v(0) }),
            Op(ReturnObject { src: v(0) }),
            SmaliOp::Label(label("missing")),
            Op(NewInstance {
                dest: v(0),
                class: MISSING.into(),
            }),
            Op(InvokeDirect {
                registers: vec![v(0)],
                method: call(MISSING, "<init>", "()V"),
            }),
            Op(Throw { src: v(0) }),
        ]);
        class
            .methods
            .push(implementation("getActivityIcon", &signature, 1, ops));
    }
}
