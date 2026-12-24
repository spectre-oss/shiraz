// SPDX-License-Identifier: GPL-3.0-only
//! The three built-in Linkify callbacks are regular interface instances.
//! Application code may pass them back to any Linkify overload.
use super::*;

const MATCH: &str = "Landroid/text/util/Linkify$MatchFilter;";
const TRANSFORM: &str = "Landroid/text/util/Linkify$TransformFilter;";
const ACCEPT: &str = "(Ljava/lang/CharSequence;II)Z";
const TEXT: &str = "Ljava/lang/CharSequence;";
const WEB: &str = "Landroid/text/util/ShirazUrlMatch;";
const PHONE: &str = "Landroid/text/util/ShirazPhoneMatch;";
const DIGITS: &str = "Landroid/text/util/ShirazPhoneTransform;";

pub(in super::super) fn linkify(class: &mut SmaliClass) -> Result<()> {
    let mut ops = Vec::new();
    for (name, ty, owner) in [
        ("sUrlMatchFilter", MATCH, WEB),
        ("sPhoneNumberMatchFilter", MATCH, PHONE),
        ("sPhoneNumberTransformFilter", TRANSFORM, DIGITS),
    ] {
        compiled_field(class, name, ty);
        ops.extend(construct(v(0), owner, "()V", &[]));
        ops.push(Op(SPutObject {
            src: v(0),
            field: member(LINKIFY, name, ty),
        }));
    }
    let init = method(class, "<clinit>", "()V")?;
    init.locals = init.locals.max(1);
    init.ops.splice(0..0, ops);
    Ok(())
}

pub(in super::super) fn classes() -> [SmaliClass; 3] {
    [
        adapter(WEB, MATCH, url()),
        adapter(PHONE, MATCH, phone()),
        adapter(DIGITS, TRANSFORM, transform()),
    ]
}

fn adapter(owner: &str, ty: &str, method: SmaliMethod) -> SmaliClass {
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
        name: ObjectIdentifier::from_jni_type(owner),
        modifiers: vec![Modifier::Final],
        super_class: ObjectIdentifier::from_jni_type(OBJECT),
        implements: vec![ObjectIdentifier::from_jni_type(ty)],
        source: None,
        file_path: None,
        annotations: Vec::new(),
        fields: Vec::new(),
        methods: vec![init, method],
    }
}

fn url() -> SmaliMethod {
    // Don't recognize an email domain as a separate web link.
    implementation(
        "acceptMatch",
        ACCEPT,
        2,
        vec![
            Op(IfEqz {
                reg: p(2),
                offset: label("yes"),
            }),
            Op(AddIntLit8 {
                dest: v(0),
                src: p(2),
                literal: -1,
            }),
            interface_call(TEXT, "charAt", "(I)C", &[p(1), v(0)]),
            Op(MoveResult { dest: v(0) }),
            Op(Const16 {
                dest: v(1),
                value: b'@' as i16,
            }),
            Op(IfNe {
                reg1: v(0),
                reg2: v(1),
                offset: label("yes"),
            }),
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            Op(Return { src: v(0) }),
            Label(label("yes")),
            Op(Const4 {
                dest: v(0),
                value: 1,
            }),
            Op(Return { src: v(0) }),
        ],
    )
}

fn phone() -> SmaliMethod {
    implementation(
        "acceptMatch",
        ACCEPT,
        3,
        vec![
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            Op(Const4 {
                dest: v(1),
                value: 5,
            }),
            Label(label("next")),
            Op(IfGe {
                reg1: p(2),
                reg2: p(3),
                offset: label("no"),
            }),
            interface_call(TEXT, "charAt", "(I)C", &[p(1), p(2)]),
            Op(MoveResult { dest: v(2) }),
            static_call("Ljava/lang/Character;", "isDigit", "(C)Z", &[v(2)]),
            Op(MoveResult { dest: v(2) }),
            Op(AddIntLit8 {
                dest: p(2),
                src: p(2),
                literal: 1,
            }),
            Op(IfEqz {
                reg: v(2),
                offset: label("next"),
            }),
            Op(AddIntLit8 {
                dest: v(0),
                src: v(0),
                literal: 1,
            }),
            Op(IfLt {
                reg1: v(0),
                reg2: v(1),
                offset: label("next"),
            }),
            Op(Const4 {
                dest: v(0),
                value: 1,
            }),
            Op(Return { src: v(0) }),
            Label(label("no")),
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            Op(Return { src: v(0) }),
        ],
    )
}

fn transform() -> SmaliMethod {
    implementation(
        "transformUrl",
        "(Ljava/util/regex/Matcher;Ljava/lang/String;)Ljava/lang/String;",
        1,
        vec![
            static_call(PATTERNS, "digitsAndPlusOnly", GROUP, &[p(1)]),
            Op(MoveResultObject { dest: v(0) }),
            Op(ReturnObject { src: v(0) }),
        ],
    )
}
