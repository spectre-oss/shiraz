// SPDX-License-Identifier: GPL-3.0-only
//! Guest build and storage properties. The mounted ART root is already
//! visible to the guest. The app-specific primary volume never confers
//! legacy shared storage or Android's all-files access.
use super::dex::*;
use shiraz_types::android::SdkLevel;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    SmaliClass,
    SmaliOp::{Label, Op},
};

pub(super) const BUILD: &str = "Landroid/os/Build;";
pub(super) const ENVIRONMENT: &str = "Landroid/os/Environment;";

pub(super) fn build(class: &mut SmaliClass) {
    // The desktop runtime has no OEM SKU.
    for name in ["SKU", "ODM_SKU"] {
        string_constant(class, name, "unknown");
    }
}

pub(super) fn storage(class: &mut SmaliClass, sdk: SdkLevel) {
    for (since, name, value) in [
        (23, "MEDIA_EJECTING", "ejecting"),
        (29, "DIRECTORY_AUDIOBOOKS", "Audiobooks"),
        (29, "DIRECTORY_SCREENSHOTS", "Screenshots"),
        (31, "DIRECTORY_RECORDINGS", "Recordings"),
    ] {
        if sdk.level() >= since {
            string_constant(class, name, value);
        }
    }

    let mut ops = vec![
        literal(v(0), "ANDROID_ROOT"),
        static_call(
            "Ljava/lang/System;",
            "getenv",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[v(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        Op(IfNez {
            reg: v(0),
            offset: label("root"),
        }),
        literal(v(0), "/system"),
        Label(label("root")),
    ];
    ops.extend(construct(
        v(1),
        "Ljava/io/File;",
        "(Ljava/lang/String;)V",
        &[v(0)],
    ));
    ops.push(Op(ReturnObject { src: v(1) }));
    class.methods.push(static_method(
        "getRootDirectory",
        "()Ljava/io/File;",
        2,
        ops,
    ));

    for (since, name) in [
        (29, "isExternalStorageLegacy"),
        (30, "isExternalStorageManager"),
    ] {
        if sdk.level() < since {
            continue;
        }
        for (signature, check) in [
            (
                "()Z",
                static_call(
                    ENVIRONMENT,
                    "storage",
                    "()Lshiraz/runtime/HostStorage;",
                    &[],
                ),
            ),
            (
                "(Ljava/io/File;)Z",
                static_call(ENVIRONMENT, "requirePrimary", "(Ljava/io/File;)V", &[p(0)]),
            ),
        ] {
            class.methods.push(static_method(
                name,
                signature,
                1,
                vec![
                    check,
                    Op(Const4 {
                        dest: v(0),
                        value: 0,
                    }),
                    Op(Return { src: v(0) }),
                ],
            ));
        }
    }
}
