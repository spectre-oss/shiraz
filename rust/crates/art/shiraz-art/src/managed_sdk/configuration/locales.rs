// SPDX-License-Identifier: GPL-3.0-only
//! Match supported language tags in the user's preference order. Use the
//! runtime ICU data to distinguish scripts such as Hant and Hans. Pseudo
//! locales match only themselves.
use super::super::dex::*;
use shiraz_types::android::SdkLevel;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, SmaliClass, SmaliMethod,
    SmaliOp::{Label, Op},
};

pub(in super::super) const LIST: &str = "Landroid/os/LocaleList;";
const LOCALE: &str = "Ljava/util/Locale;";
const ICU: &str = "Landroid/icu/util/ULocale;";
const STRING: &str = "Ljava/lang/String;";
const MATCH: &str = "(Ljava/util/Locale;Ljava/util/Locale;)Z";
const PSEUDO: &str = "(Landroid/icu/util/ULocale;)Z";
const EQUALS: &str = "(Ljava/lang/Object;)Z";

pub(in super::super) fn extend(class: &mut SmaliClass, sdk: SdkLevel) {
    let (pseudo, match_name) = (
        if sdk.level() >= 29 {
            "isPseudoLocale"
        } else {
            "shirazPseudoLocale"
        },
        if sdk.level() >= 33 {
            "matchesLanguageAndScript"
        } else {
            "shirazLocaleMatch"
        },
    );
    let mut is_pseudo = pseudo_locale(pseudo);
    let mut matches = language(match_name, pseudo);
    if sdk.level() < 29 {
        is_pseudo.modifiers = vec![Modifier::Private, Modifier::Static];
    }
    if sdk.level() < 33 {
        matches.modifiers = vec![Modifier::Private, Modifier::Static];
    }
    class
        .methods
        .extend([is_pseudo, matches, first(match_name)]);
}

fn pseudo_locale(name: &str) -> SmaliMethod {
    let mut ops = vec![
        Op(IfEqz {
            reg: p(0),
            offset: label("no"),
        }),
        virtual_call(ICU, "toLanguageTag", "()Ljava/lang/String;", &[p(0)]),
        Op(MoveResultObject { dest: v(0) }),
    ];
    for tag in ["en-XA", "ar-XB"] {
        ops.extend([
            literal(v(1), tag),
            virtual_call(STRING, "equals", EQUALS, &[v(0), v(1)]),
            Op(MoveResult { dest: v(1) }),
            Op(IfNez {
                reg: v(1),
                offset: label("yes"),
            }),
        ]);
    }
    ops.extend(result());
    static_method(name, PSEUDO, 2, ops)
}

fn result() -> [smali::types::SmaliOp; 6] {
    [
        Label(label("no")),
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
    ]
}

fn language(name: &str, pseudo: &str) -> SmaliMethod {
    let mut ops = vec![
        virtual_call(LOCALE, "equals", EQUALS, &[p(0), p(1)]),
        Op(MoveResult { dest: v(0) }),
        Op(IfNez {
            reg: v(0),
            offset: label("yes"),
        }),
        virtual_call(LOCALE, "getLanguage", "()Ljava/lang/String;", &[p(0)]),
        Op(MoveResultObject { dest: v(0) }),
        virtual_call(LOCALE, "getLanguage", "()Ljava/lang/String;", &[p(1)]),
        Op(MoveResultObject { dest: v(1) }),
        virtual_call(STRING, "equals", EQUALS, &[v(0), v(1)]),
        Op(MoveResult { dest: v(0) }),
        Op(IfEqz {
            reg: v(0),
            offset: label("no"),
        }),
    ];
    for index in 0..=1 {
        ops.extend([
            static_call(
                ICU,
                "forLocale",
                "(Ljava/util/Locale;)Landroid/icu/util/ULocale;",
                &[p(index)],
            ),
            Op(MoveResultObject { dest: v(index) }),
            static_call(LIST, pseudo, PSEUDO, &[v(index)]),
            Op(MoveResult { dest: v(2) }),
            Op(IfNez {
                reg: v(2),
                offset: label("no"),
            }),
            static_call(
                ICU,
                "addLikelySubtags",
                "(Landroid/icu/util/ULocale;)Landroid/icu/util/ULocale;",
                &[v(index)],
            ),
            Op(MoveResultObject { dest: v(index) }),
            virtual_call(ICU, "getScript", "()Ljava/lang/String;", &[v(index)]),
            Op(MoveResultObject { dest: v(index) }),
        ]);
    }
    ops.extend([
        virtual_call(STRING, "isEmpty", "()Z", &[v(0)]),
        Op(MoveResult { dest: v(2) }),
        Op(IfEqz {
            reg: v(2),
            offset: label("compare"),
        }),
        // No likely script. A supported region, if specified, must match.
        virtual_call(LOCALE, "getCountry", "()Ljava/lang/String;", &[p(0)]),
        Op(MoveResultObject { dest: v(0) }),
        virtual_call(STRING, "isEmpty", "()Z", &[v(0)]),
        Op(MoveResult { dest: v(2) }),
        Op(IfNez {
            reg: v(2),
            offset: label("yes"),
        }),
        virtual_call(LOCALE, "getCountry", "()Ljava/lang/String;", &[p(1)]),
        Op(MoveResultObject { dest: v(1) }),
        Label(label("compare")),
        virtual_call(STRING, "equals", EQUALS, &[v(0), v(1)]),
        Op(MoveResult { dest: v(0) }),
        Op(Return { src: v(0) }),
    ]);
    ops.extend(result());
    static_method(name, MATCH, 3, ops)
}

// v0 is the best index so far. Only compare higher-priority preferences
// for the next supported tag, and stop at the first user's choice.
fn first(match_name: &str) -> SmaliMethod {
    implementation(
        "getFirstMatch",
        "([Ljava/lang/String;)Ljava/util/Locale;",
        6,
        vec![
            virtual_call(LIST, "size", "()I", &[p(0)]),
            Op(MoveResult { dest: v(0) }),
            Op(Const4 {
                dest: v(1),
                value: 1,
            }),
            Op(IfLe {
                reg1: v(0),
                reg2: v(1),
                offset: label("primary"),
            }),
            Op(ArrayLength {
                dest: v(1),
                array: p(1),
            }),
            Op(Const4 {
                dest: v(2),
                value: 0,
            }),
            Label(label("tag")),
            Op(IfGe {
                reg1: v(2),
                reg2: v(1),
                offset: label("done"),
            }),
            Op(AGetObject {
                dest: v(3),
                array: p(1),
                index: v(2),
            }),
            static_call(
                LOCALE,
                "forLanguageTag",
                "(Ljava/lang/String;)Ljava/util/Locale;",
                &[v(3)],
            ),
            Op(MoveResultObject { dest: v(3) }),
            Op(AddIntLit8 {
                dest: v(2),
                src: v(2),
                literal: 1,
            }),
            Op(Const4 {
                dest: v(4),
                value: 0,
            }),
            Label(label("preference")),
            Op(IfGe {
                reg1: v(4),
                reg2: v(0),
                offset: label("tag"),
            }),
            virtual_call(LIST, "get", "(I)Ljava/util/Locale;", &[p(0), v(4)]),
            Op(MoveResultObject { dest: v(5) }),
            static_call(LIST, match_name, MATCH, &[v(3), v(5)]),
            Op(MoveResult { dest: v(5) }),
            Op(IfEqz {
                reg: v(5),
                offset: label("next"),
            }),
            Op(Move {
                dest: v(0),
                src: v(4),
            }),
            Op(IfEqz {
                reg: v(0),
                offset: label("primary"),
            }),
            Op(Goto {
                offset: label("tag"),
            }),
            Label(label("next")),
            Op(AddIntLit8 {
                dest: v(4),
                src: v(4),
                literal: 1,
            }),
            Op(Goto {
                offset: label("preference"),
            }),
            Label(label("done")),
            virtual_call(LIST, "get", "(I)Ljava/util/Locale;", &[p(0), v(0)]),
            Op(MoveResultObject { dest: v(1) }),
            Op(IfEqz {
                reg: v(1),
                offset: label("primary"),
            }),
            Op(ReturnObject { src: v(1) }),
            Label(label("primary")),
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            virtual_call(LIST, "get", "(I)Ljava/util/Locale;", &[p(0), v(0)]),
            Op(MoveResultObject { dest: v(0) }),
            Op(ReturnObject { src: v(0) }),
        ],
    )
}
