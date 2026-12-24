// SPDX-License-Identifier: GPL-3.0-only
//! Public link detection APIs. These are text heuristics, never security
//! checks. Keep individual names and labels bounded and rely on the guest's
//! existing Java regex engine for Unicode and Matcher semantics.
use super::dex::*;
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, ObjectIdentifier, SmaliClass, SmaliMethod,
    SmaliOp::{Label, Op},
};

mod filters;
pub(super) const PATTERNS: &str = "Landroid/util/Patterns;";
pub(super) const LINKIFY: &str = "Landroid/text/util/Linkify;";
pub(super) use filters::{classes, linkify};

const PATTERN: &str = "Ljava/util/regex/Pattern;";
const MATCHER: &str = "Ljava/util/regex/Matcher;";
const GROUP: &str = "(Ljava/util/regex/Matcher;)Ljava/lang/String;";
const BUILDER: &str = "Ljava/lang/StringBuilder;";
const STRING: &str = "Ljava/lang/String;";
const OBJECT: &str = "Ljava/lang/Object;";

pub(super) fn extend(class: &mut SmaliClass) -> Result<()> {
    // Match DNS syntax and international names without a frozen list of
    // registered suffixes. The legacy TLD patterns expose this same policy.
    let top = r"(?i:(?:xn--[a-z0-9-]{1,59}|[\p{L}\p{M}]{2,63}))";
    let label = r"[\p{L}\p{N}](?:[\p{L}\p{M}\p{N}_-]{0,61}[\p{L}\p{N}])?";
    let octet = r"(?:25[0-5]|2[0-4][0-9]|1[0-9]{2}|[1-9]?[0-9])";
    let domain = format!(r"(?:(?:{label}\.){{1,127}}{top}|(?:{octet}\.){{3}}{octet})");
    let protocol = r"(?:(?i:https?|rtsp)://(?:[^\s/:@]{1,64}(?::[^\s/@]{0,64})?@)?)?";
    let path = r#"(?:[/?#](?:[^\s<>"']*[^\s<>"'.,;:!?)\]])?)?"#;
    let url = format!(r"{protocol}{domain}(?::[0-9]{{1,5}})?{path}(?![\p{{L}}\p{{N}}_-])");
    let phone = r"(?<![\p{L}\p{N}])(?:\+?[0-9]{1,4}[ .-]?)?(?:\([0-9]{2,6}\)[ .-]?)?[0-9][0-9 .()-]{1,48}[0-9]";
    let mut ops = Vec::new();
    for (name, pattern) in [
        ("TOP_LEVEL_DOMAIN", top),
        ("DOMAIN_NAME", &domain),
        ("WEB_URL", &url),
        ("PHONE", phone),
    ] {
        compiled_field(class, name, PATTERN);
        ops.extend([
            literal(v(0), pattern),
            static_call(
                PATTERN,
                "compile",
                "(Ljava/lang/String;)Ljava/util/regex/Pattern;",
                &[v(0)],
            ),
            Op(MoveResultObject { dest: v(0) }),
            Op(SPutObject {
                src: v(0),
                field: member(PATTERNS, name, PATTERN),
            }),
        ]);
    }
    for name in ["TOP_LEVEL_DOMAIN_STR", "TOP_LEVEL_DOMAIN_STR_FOR_WEB_URL"] {
        compiled_field(class, name, STRING);
        ops.extend([
            literal(v(0), top),
            Op(SPutObject {
                src: v(0),
                field: member(PATTERNS, name, STRING),
            }),
        ]);
    }
    let init = method(class, "<clinit>", "()V")?;
    init.locals = init.locals.max(1);
    init.ops.splice(0..0, ops);
    class.methods.extend([digits(), concat()]);
    Ok(())
}

fn compiled_field(class: &mut SmaliClass, name: &str, ty: &str) {
    let mut f = field(name, ty, Modifier::Public);
    f.modifiers.extend([Modifier::Static, Modifier::Final]);
    class.fields.push(f);
}

fn digits() -> SmaliMethod {
    static_method(
        "digitsAndPlusOnly",
        GROUP,
        3,
        vec![
            virtual_call(MATCHER, "group", "()Ljava/lang/String;", &[p(0)]),
            Op(MoveResultObject { dest: v(0) }),
            literal(v(1), "[^0-9+]"),
            literal(v(2), ""),
            virtual_call(
                STRING,
                "replaceAll",
                "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                &[v(0), v(1), v(2)],
            ),
            Op(MoveResultObject { dest: v(0) }),
            Op(ReturnObject { src: v(0) }),
        ],
    )
}

fn concat() -> SmaliMethod {
    let mut ops = Vec::from(construct(v(0), BUILDER, "()V", &[]));
    ops.extend([
        virtual_call(MATCHER, "groupCount", "()I", &[p(0)]),
        Op(MoveResult { dest: v(1) }),
        Op(Const4 {
            dest: v(2),
            value: 1,
        }),
        Label(label("next")),
        Op(IfGt {
            reg1: v(2),
            reg2: v(1),
            offset: label("end"),
        }),
        virtual_call(MATCHER, "group", "(I)Ljava/lang/String;", &[p(0), v(2)]),
        Op(MoveResultObject { dest: v(3) }),
        virtual_call(
            BUILDER,
            "append",
            "(Ljava/lang/String;)Ljava/lang/StringBuilder;",
            &[v(0), v(3)],
        ),
        Op(AddIntLit8 {
            dest: v(2),
            src: v(2),
            literal: 1,
        }),
        Op(Goto {
            offset: label("next"),
        }),
        Label(label("end")),
        virtual_call(BUILDER, "toString", "()Ljava/lang/String;", &[v(0)]),
        Op(MoveResultObject { dest: v(0) }),
        Op(ReturnObject { src: v(0) }),
    ]);
    static_method("concatGroups", GROUP, 4, ops)
}
