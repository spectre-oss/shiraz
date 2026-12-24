// SPDX-License-Identifier: GPL-3.0-only
//! Report the installed package's <profileable> metadata independently of
//! FLAG_DEBUGGABLE. These accessors cannot change the process's dumpability.
use super::{dex::*, dex_error};
use crate::Result;
use shiraz_types::android::SdkLevel;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{Modifier, SmaliClass, SmaliOp::Op};

pub(super) const INFO: &str = "Landroid/content/pm/ApplicationInfo;";
pub(super) const PACKAGES: &str = "Lshiraz/runtime/HostPackageManager;";
const SET: &str = "(Landroid/content/pm/ApplicationInfo;)V";
const LOOKUP: &str = "(Ljava/lang/String;I)Landroid/content/pm/ApplicationInfo;";
const FLAGS: &[(u16, &str, &str, &str, i8)] = &[
    (
        29,
        "isProfileableByShell",
        "shirazProfileableByShell",
        "applicationInfo.profileableByShell",
        0,
    ),
    (
        31,
        "isProfileable",
        "shirazProfileable",
        "applicationInfo.profileable",
        1,
    ),
];

pub(super) fn extend(class: &mut SmaliClass, sdk: SdkLevel) -> Result<()> {
    let mut assign = Vec::new();
    for &(level, name, key, property, default) in FLAGS {
        if sdk.level() < level {
            continue;
        }
        let flag = member(INFO, key, "Z");
        if class.name.as_jni_type() == INFO {
            class.fields.push(field(key, "Z", Modifier::Public));
            class.methods.push(implementation(
                name,
                "()Z",
                1,
                vec![
                    Op(IGetBoolean {
                        dest: v(0),
                        object: p(0),
                        field: flag,
                    }),
                    Op(Return { src: v(0) }),
                ],
            ));
        } else {
            assign.extend([
                Op(ConstString {
                    dest: v(0),
                    value: property.into(),
                }),
                Op(Const4 {
                    dest: v(1),
                    value: default,
                }),
                Op(InvokeDirect {
                    registers: vec![p(0), v(0), v(1)],
                    method: call(PACKAGES, "bool", "(Ljava/lang/String;Z)Z"),
                }),
                Op(MoveResult { dest: v(0) }),
                Op(IPutBoolean {
                    src: v(0),
                    object: p(1),
                    field: flag,
                }),
            ]);
        }
    }
    if assign.is_empty() {
        return Ok(());
    }
    let get = method(class, "getApplicationInfo", LOOKUP)?;
    let (index, info) = get
        .ops
        .iter()
        .enumerate()
        .find_map(|(i, op)| match op {
            Op(IPutObject { object, field, .. })
                if field.class == INFO && field.name == "packageName" =>
            {
                Some((i, object.clone()))
            }
            _ => None,
        })
        .ok_or_else(|| dex_error("missing application metadata initialization"))?;
    get.ops.insert(
        index + 1,
        Op(InvokeDirect {
            registers: vec![p(0), info],
            method: call(PACKAGES, "shirazProfiling", SET),
        }),
    );
    assign.push(Op(ReturnVoid));
    let mut set = implementation("shirazProfiling", SET, 2, assign);
    set.modifiers = vec![Modifier::Private];
    class.methods.push(set);
    Ok(())
}
