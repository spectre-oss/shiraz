// SPDX-License-Identifier: GPL-3.0-only
//! Package inventory queries, separate from permission enforcement.
//! Match public platform declarations by SDK, then consult only package
//! manifests already visible through this context's PackageManager.
use super::super::dex::*;
use super::PACKAGES;
use shiraz_types::android::SdkLevel;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, SmaliClass, SmaliMethod,
    SmaliOp::{Label, Op},
};
use std::collections::BTreeMap;

mod catalog;
use catalog::{Declaration, PLATFORM};

const ITEM: &str = "Landroid/content/pm/PackageItemInfo;";
const INFO: &str = "Landroid/content/pm/PackageInfo;";
const MISSING: &str = "Landroid/content/pm/PackageManager$NameNotFoundException;";
const STRING: &str = "Ljava/lang/String;";
const LOOKUP: &str = "(Ljava/lang/String;)Landroid/content/pm/PermissionInfo;";
const INSTALLED: i32 = 0x4000_0000;
pub(in super::super) const PERMISSION: &str = "Landroid/content/pm/PermissionInfo;";

pub(in super::super) fn extend(class: &mut SmaliClass, sdk: SdkLevel) {
    class.methods.extend([platform(sdk), permission()]);
    // Shiraz installs complete APKs. No Instant App or updatable Android
    // system modules exist in the standalone runtime.
    class.methods.push(implementation(
        "isInstantApp",
        "(Ljava/lang/String;)Z",
        1,
        vec![
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            Op(Return { src: v(0) }),
        ],
    ));
    if sdk.level() >= 29 {
        class.methods.extend([
            implementation(
                "getInstalledModules",
                "(I)Ljava/util/List;",
                1,
                vec![
                    static_call(
                        "Ljava/util/Collections;",
                        "emptyList",
                        "()Ljava/util/List;",
                        &[],
                    ),
                    Op(MoveResultObject { dest: v(0) }),
                    Op(ReturnObject { src: v(0) }),
                ],
            ),
            implementation(
                "getModuleInfo",
                "(Ljava/lang/String;I)Landroid/content/pm/ModuleInfo;",
                1,
                Vec::from(missing()),
            ),
            implementation(
                "isDeviceUpgrading",
                "()Z",
                1,
                vec![
                    Op(Const4 {
                        dest: v(0),
                        value: 0,
                    }),
                    Op(Return { src: v(0) }),
                ],
            ),
        ]);
    }
}

fn missing() -> [smali::types::SmaliOp; 3] {
    [
        Op(NewInstance {
            dest: v(0),
            class: MISSING.into(),
        }),
        Op(InvokeDirect {
            registers: vec![v(0), p(1)],
            method: call(MISSING, "<init>", "(Ljava/lang/String;)V"),
        }),
        Op(Throw { src: v(0) }),
    ]
}

pub(in super::super) fn metadata(class: &mut SmaliClass, sdk: SdkLevel) {
    for (name, ty) in [
        ("group", STRING),
        ("flags", "I"),
        ("descriptionRes", "I"),
        ("nonLocalizedDescription", "Ljava/lang/CharSequence;"),
    ] {
        class.fields.push(field(name, ty, Modifier::Public));
    }
    int_constants(
        class,
        &[
            ("FLAG_COSTS_MONEY", 1),
            ("FLAG_INSTALLED", INSTALLED),
            ("PROTECTION_FLAG_APPOP", 0x40),
            ("PROTECTION_FLAG_DEVELOPMENT", 0x20),
            ("PROTECTION_FLAG_INSTALLER", 0x100),
            ("PROTECTION_FLAG_INSTANT", 0x1000),
            ("PROTECTION_FLAG_PRE23", 0x80),
            ("PROTECTION_FLAG_PREINSTALLED", 0x400),
            ("PROTECTION_FLAG_PRIVILEGED", 0x10),
            ("PROTECTION_FLAG_RUNTIME_ONLY", 0x2000),
            ("PROTECTION_FLAG_SETUP", 0x800),
            ("PROTECTION_FLAG_SYSTEM", 0x10),
            ("PROTECTION_FLAG_VERIFIER", 0x200),
            ("PROTECTION_MASK_FLAGS", 0xfff0),
            ("PROTECTION_SIGNATURE_OR_SYSTEM", 3),
        ],
    );
    if sdk.level() >= 29 {
        int_constants(
            class,
            &[
                ("FLAG_HARD_RESTRICTED", 4),
                ("FLAG_IMMUTABLY_RESTRICTED", 16),
                ("FLAG_SOFT_RESTRICTED", 8),
            ],
        );
    }
    if sdk.level() >= 31 {
        int_constants(class, &[("PROTECTION_INTERNAL", 4)]);
    }
}

// Group names with identical metadata so large SDK profiles share the
// initialization instructions. Every call returns an independent object.
fn platform(sdk: SdkLevel) -> SmaliMethod {
    let mut groups = BTreeMap::new();
    for Declaration(name, levels, protection, flags, group) in PLATFORM {
        if levels.contains(&sdk.level()) {
            groups
                .entry((*protection, *flags, *group))
                .or_insert_with(Vec::new)
                .push(*name);
        }
    }
    let mut ops = Vec::new();
    for (index, ((protection, flags, group), names)) in groups.into_iter().enumerate() {
        let found = label(&format!("matched_{index}"));
        let next = label(&format!("next_{index}"));
        for name in names {
            ops.extend([
                literal(v(0), name),
                virtual_call(STRING, "equals", "(Ljava/lang/Object;)Z", &[v(0), p(0)]),
                Op(MoveResult { dest: v(0) }),
                Op(IfNez {
                    reg: v(0),
                    offset: found.clone(),
                }),
            ]);
        }
        ops.extend([
            Op(Goto {
                offset: next.clone(),
            }),
            Label(found),
            Op(Const {
                dest: v(1),
                value: protection,
            }),
            Op(Const {
                dest: v(2),
                value: flags | INSTALLED,
            }),
            match group {
                Some(group) => literal(v(3), group),
                None => Op(Const4 {
                    dest: v(3),
                    value: 0,
                }),
            },
            Op(Goto16 {
                offset: label("build"),
            }),
            Label(next),
        ]);
    }
    ops.extend([
        Op(Const4 {
            dest: v(0),
            value: 0,
        }),
        Op(ReturnObject { src: v(0) }),
        Label(label("build")),
    ]);
    ops.extend(construct(v(0), PERMISSION, "()V", &[]));
    ops.extend([
        Op(IPutObject {
            src: p(0),
            object: v(0),
            field: member(ITEM, "name", STRING),
        }),
        Op(IPut {
            src: v(1),
            object: v(0),
            field: member(PERMISSION, "protectionLevel", "I"),
        }),
        Op(IPut {
            src: v(2),
            object: v(0),
            field: member(PERMISSION, "flags", "I"),
        }),
        Op(IPutObject {
            src: v(3),
            object: v(0),
            field: member(PERMISSION, "group", STRING),
        }),
        literal(v(1), "android"),
        Op(IPutObject {
            src: v(1),
            object: v(0),
            field: member(ITEM, "packageName", STRING),
        }),
        Op(ReturnObject { src: v(0) }),
    ]);
    let mut m = static_method("shirazPlatformPermission", LOOKUP, 4, ops);
    m.modifiers = vec![Modifier::Private, Modifier::Static];
    m
}

fn permission() -> SmaliMethod {
    let mut ops = vec![
        static_call(PACKAGES, "shirazPlatformPermission", LOOKUP, &[p(1)]),
        Op(MoveResultObject { dest: v(0) }),
        Op(IfEqz {
            reg: v(0),
            offset: label("packages"),
        }),
        Op(ReturnObject { src: v(0) }),
        Label(label("packages")),
        // Forward GET_META_DATA only. Unrelated permission-specific flags
        // are not valid package query flags.
        Op(AndIntLit16 {
            dest: v(0),
            src: p(2),
            literal: 0x80,
        }),
        Op(OrIntLit16 {
            dest: v(0),
            src: v(0),
            literal: 0x1000,
        }),
        virtual_call(
            PACKAGES,
            "getInstalledPackages",
            "(I)Ljava/util/List;",
            &[p(0), v(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        interface_call(
            "Ljava/util/List;",
            "iterator",
            "()Ljava/util/Iterator;",
            &[v(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        Label(label("package")),
        interface_call("Ljava/util/Iterator;", "hasNext", "()Z", &[v(0)]),
        Op(MoveResult { dest: v(1) }),
        Op(IfEqz {
            reg: v(1),
            offset: label("missing"),
        }),
        interface_call(
            "Ljava/util/Iterator;",
            "next",
            "()Ljava/lang/Object;",
            &[v(0)],
        ),
        Op(MoveResultObject { dest: v(1) }),
        Op(CheckCast {
            dest: v(1),
            class: INFO.into(),
        }),
        Op(IGetObject {
            dest: v(1),
            object: v(1),
            field: member(INFO, "permissions", "[Landroid/content/pm/PermissionInfo;"),
        }),
        Op(IfEqz {
            reg: v(1),
            offset: label("package"),
        }),
        Op(ArrayLength {
            dest: v(2),
            array: v(1),
        }),
        Op(Const4 {
            dest: v(3),
            value: 0,
        }),
        Label(label("entry")),
        Op(IfGe {
            reg1: v(3),
            reg2: v(2),
            offset: label("package"),
        }),
        Op(AGetObject {
            dest: v(4),
            array: v(1),
            index: v(3),
        }),
        Op(AddIntLit8 {
            dest: v(3),
            src: v(3),
            literal: 1,
        }),
        Op(IfEqz {
            reg: v(4),
            offset: label("entry"),
        }),
        Op(IGetObject {
            dest: v(5),
            object: v(4),
            field: member(ITEM, "name", STRING),
        }),
        virtual_call(STRING, "equals", "(Ljava/lang/Object;)Z", &[p(1), v(5)]),
        Op(MoveResult { dest: v(5) }),
        Op(IfEqz {
            reg: v(5),
            offset: label("entry"),
        }),
        Op(ReturnObject { src: v(4) }),
        Label(label("missing")),
    ];
    ops.extend(missing());
    implementation(
        "getPermissionInfo",
        "(Ljava/lang/String;I)Landroid/content/pm/PermissionInfo;",
        6,
        ops,
    )
}
