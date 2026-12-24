// SPDX-License-Identifier: GPL-3.0-only
//! Public android.R identifiers introduced in Android 12L, from the API 32 SDK.
use super::dex;
use smali::types::{Modifier, SmaliClass};

pub(super) const ATTR: &str = "Landroid/R$attr;";
pub(super) const ID: &str = "Landroid/R$id;";

pub(super) fn extend(class: &mut SmaliClass) {
    let ids: &[(&str, u32)] = match class.name.as_jni_type().as_str() {
        ATTR => &[("shouldUseDefaultUnfoldTransition", 16844364)],
        ID => &[
            ("accessibilityActionDragStart", 16908373),
            ("accessibilityActionDragDrop", 16908374),
            ("accessibilityActionDragCancel", 16908375),
        ],
        _ => unreachable!(),
    };
    for &(name, value) in ids {
        if class.fields.iter().any(|f| f.name == name) {
            continue;
        }
        let mut field = dex::field(name, "I", Modifier::Public);
        field.modifiers.extend([Modifier::Static, Modifier::Final]);
        field.initial_value = Some(value.to_string());
        class.fields.push(field);
    }
}

pub(super) const RESOURCES: &str = "Landroid/content/res/Resources;";

/// In Android, getString delegates to getText. Calling a subclass's getString
/// from super.getText recurses for wrappers that customize string lookup.
/// Reuse the framework's own synchronized native access, facade selection,
/// resource lifetime checks, and NotFoundException behavior.
pub(super) fn text(class: &mut SmaliClass) -> crate::Result<()> {
    use smali::smali_ops::{DexOp::*, p, v};
    use smali::types::SmaliOp::Op;
    const STRING: &str = "(I)Ljava/lang/String;";
    const TEXT: &str = "(I)Ljava/lang/CharSequence;";
    let original = dex::method(class, "getString", STRING)?.clone();
    let text = dex::method(class, "getText", TEXT)?;
    text.modifiers = original.modifiers;
    text.locals = original.locals;
    text.registers = original.registers;
    text.ops = original.ops;
    for op in &mut text.ops {
        if let Op(InvokeVirtual { method, .. }) = op
            && method.class == RESOURCES
            && method.name == "getString"
            && method.descriptor == STRING
        {
            *method = dex::call(RESOURCES, "getText", TEXT);
        }
    }
    let string = dex::method(class, "getString", STRING)?;
    string
        .modifiers
        .retain(|m| !matches!(m, Modifier::Synchronized | Modifier::DeclaredSynchronized));
    dex::replace(
        class,
        dex::implementation(
            "getString",
            STRING,
            1,
            vec![
                dex::virtual_call(RESOURCES, "getText", TEXT, &[p(0), p(1)]),
                Op(MoveResultObject { dest: v(0) }),
                dex::virtual_call(
                    "Ljava/lang/Object;",
                    "toString",
                    "()Ljava/lang/String;",
                    &[v(0)],
                ),
                Op(MoveResultObject { dest: v(0) }),
                Op(ReturnObject { src: v(0) }),
            ],
        ),
    )
}
