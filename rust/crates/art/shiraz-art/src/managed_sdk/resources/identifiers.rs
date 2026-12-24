// SPDX-License-Identifier: GPL-3.0-only
//! Each SDK profile exposes the public resource IDs of its Android release.
//! A field describes a resource number. The installed framework-res package
//! independently determines whether the value or asset can be resolved.
mod catalog;

use super::super::dex::{call, field, implementation};
use shiraz_types::android::SdkLevel;
use smali::smali_ops::{DexOp::*, p};
use smali::types::{
    AnnotationElement, AnnotationValue, AnnotationVisibility, Modifier, ObjectIdentifier,
    SmaliAnnotation, SmaliClass, SmaliOp::Op, TypeSignature,
};
use std::ops::RangeInclusive;

const R: &str = "Landroid/R;";
const OBJECT: &str = "Ljava/lang/Object;";

struct ResourceType(&'static str, &'static [Sequence]);
// Adjacent identifiers share the platform interval and store their first
// number only. Gaps and aliases always start a new sequence.
struct Sequence(RangeInclusive<u16>, u32, &'static [&'static str]);

fn system(name: &str, elements: Vec<(&str, AnnotationValue)>) -> SmaliAnnotation {
    SmaliAnnotation {
        visibility: AnnotationVisibility::System,
        annotation_type: TypeSignature::from_jni(&format!("Ldalvik/annotation/{name};")),
        elements: elements
            .into_iter()
            .map(|(name, value)| AnnotationElement {
                name: name.into(),
                value,
            })
            .collect(),
    }
}

fn table(name: &str) -> SmaliClass {
    let mut init = implementation(
        "<init>",
        "()V",
        0,
        vec![
            Op(InvokeDirect {
                registers: vec![p(0)],
                method: call(OBJECT, "<init>", "()V"),
            }),
            Op(ReturnVoid),
        ],
    );
    init.modifiers.push(Modifier::Constructor);
    SmaliClass {
        name: ObjectIdentifier::from_jni_type(name),
        modifiers: vec![Modifier::Public, Modifier::Final],
        super_class: ObjectIdentifier::from_jni_type(OBJECT),
        implements: vec![],
        source: None,
        file_path: None,
        annotations: vec![],
        fields: vec![],
        methods: vec![init],
    }
}

pub(in super::super) fn classes(sdk: SdkLevel) -> Vec<SmaliClass> {
    use AnnotationValue::{Array, Single};
    let mut classes = Vec::with_capacity(catalog::TYPES.len() + 1);
    let mut members = Vec::with_capacity(catalog::TYPES.len() + 1);
    for ResourceType(kind, sequences) in catalog::TYPES {
        let name = format!("Landroid/R${kind};");
        let mut class = table(&name);
        members.push(name);
        class
            .annotations
            .push(system("EnclosingClass", vec![("value", Single(R.into()))]));
        class.annotations.push(system(
            "InnerClass",
            vec![
                ("accessFlags", Single("0x19".into())),
                ("name", Single(format!("{kind:?}"))),
            ],
        ));
        for Sequence(levels, start, names) in *sequences {
            if !levels.contains(&sdk.level()) {
                continue;
            }
            for (offset, name) in names.iter().enumerate() {
                let mut id = field(name, "I", Modifier::Public);
                id.modifiers.extend([Modifier::Static, Modifier::Final]);
                id.initial_value = Some((start + offset as u32).to_string());
                class.fields.push(id);
            }
        }
        classes.push(class);
    }
    // Preserve the framework's existing non-SDK styleable container.
    members.push("Landroid/R$styleable;".into());
    let mut outer = table(R);
    outer
        .annotations
        .push(system("MemberClasses", vec![("value", Array(members))]));
    classes.push(outer);
    classes
}

#[test]
fn public_identifiers_are_unique_and_complete_for_each_profile() {
    use std::collections::BTreeSet;
    for (level, expected) in (27..=33).zip([2462, 2487, 2522, 2547, 2663, 2667, 2706]) {
        let sdk = SdkLevel::try_from(level).unwrap();
        let tables = classes(sdk);
        assert_eq!(tables.len(), 22);
        let mut ids = BTreeSet::new();
        for table in &tables {
            let mut names = BTreeSet::new();
            for field in &table.fields {
                assert!(names.insert(&field.name));
                let id = field
                    .initial_value
                    .as_deref()
                    .unwrap()
                    .parse::<u32>()
                    .unwrap();
                assert_eq!(id >> 24, 1);
                assert!(ids.insert(id), "duplicate ID {id:#x} in SDK {level}");
            }
        }
        assert_eq!(ids.len(), expected, "SDK {level}");
    }
}
