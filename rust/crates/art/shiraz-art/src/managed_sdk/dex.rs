// SPDX-License-Identifier: GPL-3.0-only
//! Typed DEX references for the framework extensions. Only use constant
//! descriptors from the runtime here, never names supplied by a package.

use crate::Result;
use smali::smali_ops::{DexOp, FieldRef, Label, MethodRef, SmaliRegister};
use smali::types::{
    MethodSignature, Modifier, SmaliClass, SmaliField, SmaliMethod, SmaliOp, TypeSignature,
};

pub(super) fn method<'a>(
    class: &'a mut SmaliClass,
    name: &str,
    descriptor: &str,
) -> Result<&'a mut SmaliMethod> {
    class
        .methods
        .iter_mut()
        .find(|m| m.name == name && m.signature.to_jni() == descriptor)
        .ok_or_else(|| super::dex_error(format!("missing {}->{name}{descriptor}", class.name)))
}

pub(super) fn field(name: &str, descriptor: &str, visibility: Modifier) -> SmaliField {
    SmaliField {
        name: name.into(),
        modifiers: vec![visibility],
        signature: TypeSignature::from_jni(descriptor),
        initial_value: None,
        annotations: Vec::new(),
    }
}

pub(super) fn member(class: &str, name: &str, descriptor: &str) -> FieldRef {
    FieldRef {
        class: class.into(),
        name: name.into(),
        descriptor: descriptor.into(),
    }
}

pub(super) fn call(class: &str, name: &str, descriptor: &str) -> MethodRef {
    MethodRef {
        class: class.into(),
        name: name.into(),
        descriptor: descriptor.into(),
    }
}

pub(super) fn virtual_call(
    class: &str,
    name: &str,
    descriptor: &str,
    registers: &[SmaliRegister],
) -> SmaliOp {
    SmaliOp::Op(DexOp::InvokeVirtual {
        method: call(class, name, descriptor),
        registers: registers.to_vec(),
    })
}

pub(super) fn label(name: &str) -> Label {
    Label(format!("shiraz_{name}"))
}

/// Finish an exceptional path. Uses the first two local registers, which
/// are dead on this path because the last instruction always throws.
pub(super) fn exception(class: &str, message: &str) -> [SmaliOp; 4] {
    use smali::smali_ops::{DexOp::*, v};
    use smali::types::SmaliOp::Op;
    [
        Op(NewInstance {
            dest: v(0),
            class: class.into(),
        }),
        Op(ConstString {
            dest: v(1),
            value: message.into(),
        }),
        Op(InvokeDirect {
            registers: vec![v(0), v(1)],
            method: call(class, "<init>", "(Ljava/lang/String;)V"),
        }),
        Op(Throw { src: v(0) }),
    ]
}

pub(super) fn implementation(
    name: &str,
    descriptor: &str,
    locals: u32,
    ops: Vec<SmaliOp>,
) -> SmaliMethod {
    SmaliMethod {
        name: name.into(),
        modifiers: vec![Modifier::Public],
        constructor: name == "<init>",
        signature: MethodSignature::from_jni(descriptor),
        registers: None,
        locals,
        params: vec![],
        annotations: vec![],
        ops,
    }
}

pub(super) fn replace(class: &mut SmaliClass, method: SmaliMethod) -> Result<()> {
    let original = self::method(class, &method.name, &method.signature.to_jni())?;
    original.locals = method.locals;
    original.registers = None;
    original.ops = method.ops;
    Ok(())
}
