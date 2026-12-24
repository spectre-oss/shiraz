// SPDX-License-Identifier: GPL-3.0-only
//! Keep extra value fields in equality and hashing. Supply both the typed
//! Configuration comparator and the erased Comparable bridge used by ART.
use super::*;
use smali::types::{ObjectIdentifier, SmaliMethod};

const TYPED: &str = "(Landroid/content/res/Configuration;)I";

pub(super) fn extend(class: &mut SmaliClass, added: &[&str], sdk: SdkLevel) -> Result<()> {
    if !added.is_empty() {
        let mut equals = vec![
            Op(IfEqz {
                reg: v(0),
                offset: label("done"),
            }),
            Op(CheckCast {
                dest: p(1),
                class: CONFIG.into(),
            }),
        ];
        let mut hash = Vec::new();
        for name in added {
            let property = member(CONFIG, name, "I");
            equals.extend([
                Op(IGet {
                    dest: v(1),
                    object: p(0),
                    field: property.clone(),
                }),
                Op(IGet {
                    dest: v(2),
                    object: p(1),
                    field: property.clone(),
                }),
                Op(IfNe {
                    reg1: v(1),
                    reg2: v(2),
                    offset: label("different"),
                }),
            ]);
            hash.extend([
                Op(MulIntLit8 {
                    dest: v(0),
                    src: v(0),
                    literal: 31,
                }),
                Op(IGet {
                    dest: v(1),
                    object: p(0),
                    field: property,
                }),
                Op(AddInt {
                    dest: v(0),
                    src1: v(0),
                    src2: v(1),
                }),
            ]);
        }
        equals.extend([
            Op(Goto {
                offset: label("done"),
            }),
            Label(label("different")),
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
        ]);
        wrap(class, "equals", "(Ljava/lang/Object;)Z", equals)?;
        wrap(class, "hashCode", "()I", hash)?;
    }
    class
        .implements
        .push(ObjectIdentifier::from_jni_type("Ljava/lang/Comparable;"));
    class.methods.push(compare(sdk));
    let mut bridge = implementation(
        "compareTo",
        "(Ljava/lang/Object;)I",
        1,
        vec![
            Op(CheckCast {
                dest: p(1),
                class: CONFIG.into(),
            }),
            virtual_call(CONFIG, "compareTo", TYPED, &[p(0), p(1)]),
            Op(MoveResult { dest: v(0) }),
            Op(Return { src: v(0) }),
        ],
    );
    bridge
        .modifiers
        .extend([Modifier::Synthetic, Modifier::Bridge]);
    class.methods.push(bridge);
    Ok(())
}

fn compare(sdk: SdkLevel) -> SmaliMethod {
    let mut ops = Vec::new();
    for name in [
        "fontScale",
        "mcc",
        "mnc",
        "locales",
        "touchscreen",
        "keyboard",
        "keyboardHidden",
        "hardKeyboardHidden",
        "navigation",
        "navigationHidden",
        "orientation",
        COLOR,
        "screenLayout",
        "uiMode",
        "screenWidthDp",
        "screenHeightDp",
        "smallestScreenWidthDp",
        "densityDpi",
        WEIGHT,
    ] {
        if name == WEIGHT && sdk.level() < 31 {
            continue;
        }
        if name == "locales" {
            for index in 0..=1 {
                ops.extend([
                    virtual_call(
                        CONFIG,
                        "getLocales",
                        "()Landroid/os/LocaleList;",
                        &[p(index)],
                    ),
                    Op(MoveResultObject { dest: v(index) }),
                    virtual_call(
                        "Landroid/os/LocaleList;",
                        "toLanguageTags",
                        "()Ljava/lang/String;",
                        &[v(index)],
                    ),
                    Op(MoveResultObject { dest: v(index) }),
                ]);
            }
            ops.push(virtual_call(
                "Ljava/lang/String;",
                "compareTo",
                "(Ljava/lang/String;)I",
                &[v(0), v(1)],
            ));
        } else {
            let (ty, owner, sig) = if name == "fontScale" {
                ("F", "Ljava/lang/Float;", "(FF)I")
            } else {
                ("I", "Ljava/lang/Integer;", "(II)I")
            };
            for index in 0..=1 {
                ops.push(Op(IGet {
                    dest: v(index),
                    object: p(index),
                    field: member(CONFIG, name, ty),
                }));
            }
            ops.push(static_call(owner, "compare", sig, &[v(0), v(1)]));
        }
        ops.extend([
            Op(MoveResult { dest: v(0) }),
            Op(IfNez {
                reg: v(0),
                offset: label("done"),
            }),
        ]);
    }
    ops.extend([Label(label("done")), Op(Return { src: v(0) })]);
    implementation("compareTo", TYPED, 2, ops)
}
