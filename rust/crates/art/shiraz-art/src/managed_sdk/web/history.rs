// SPDX-License-Identifier: GPL-3.0-only
//! Navigate the existing WebView history. Android saveState stores browsing
//! history, not page contents. A restored Bundle must never execute a script,
//! load a file, or initiate a request. Validate every entry before publishing
//! the new list, and leave the caller's unrelated Bundle keys alone.
use super::*;

const ENTRY: &str = "Landroid/webkit/WebView$HistoryEntry;";
const LIST: &str = "Ljava/util/List;";
const BUNDLE: &str = "Landroid/os/Bundle;";
const ARRAY: &str = "[Ljava/lang/String;";
const SIGNATURE: &str = "(Landroid/os/Bundle;)Landroid/webkit/WebBackForwardList;";
const INDEX: &str = "android.webkit.WebView.currentIndex";
const URLS: &str = "android.webkit.WebView.urls";
const TITLES: &str = "android.webkit.WebView.titles";
const MAX_ENTRIES: i16 = 256;
const MAX_STRING: i16 = 8192;

pub(super) fn extend(class: &mut SmaliClass) {
    navigate(class);
    save(class);
    restore(class);
}

fn navigate(class: &mut SmaliClass) {
    let index = || member(VIEW, "historyIndex", "I");
    let can_go = vec![
        Op(IGet {
            dest: v(0),
            object: p(0),
            field: index(),
        }),
        Op(IfLtz {
            reg: v(0),
            offset: label("no"),
        }),
        // The current index is nonnegative. Positive overflow always gives
        // a negative result, so the two range checks cover every int delta.
        Op(AddInt2Addr {
            reg: v(0),
            src: p(1),
        }),
        Op(IfLtz {
            reg: v(0),
            offset: label("no"),
        }),
        Op(IGetObject {
            dest: v(1),
            object: p(0),
            field: member(VIEW, "history", LIST),
        }),
        interface_call(LIST, "size", "()I", &[v(1)]),
        Op(MoveResult { dest: v(1) }),
        Op(IfGe {
            reg1: v(0),
            reg2: v(1),
            offset: label("no"),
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
    ];
    class
        .methods
        .push(implementation("canGoBackOrForward", "(I)Z", 2, can_go));
    class.methods.push(implementation(
        "goBackOrForward",
        "(I)V",
        1,
        vec![
            virtual_call(VIEW, "canGoBackOrForward", "(I)Z", &[p(0), p(1)]),
            Op(MoveResult { dest: v(0) }),
            Op(IfEqz {
                reg: v(0),
                offset: label("end"),
            }),
            Op(IGet {
                dest: v(0),
                object: p(0),
                field: index(),
            }),
            Op(AddInt2Addr {
                reg: v(0),
                src: p(1),
            }),
            Op(IPut {
                src: v(0),
                object: p(0),
                field: index(),
            }),
            virtual_call(VIEW, "reload", "()V", &[p(0)]),
            Label(label("end")),
            Op(ReturnVoid),
        ],
    ));
}

// Shared register layout for the snapshot methods. v0 is the live list,
// v1 its cursor, v2 the count, v3 and v4 the URL and title vectors.
fn begin() -> Vec<SmaliOp> {
    vec![
        Op(IfEqz {
            reg: p(1),
            offset: label("invalid"),
        }),
        Op(IGetBoolean {
            dest: v(1),
            object: p(0),
            field: member(VIEW, "destroyed", "Z"),
        }),
        Op(IfNez {
            reg: v(1),
            offset: label("invalid"),
        }),
        Op(IGetObject {
            dest: v(0),
            object: p(0),
            field: member(VIEW, "history", LIST),
        }),
    ]
}

fn check_bounds(ops: &mut Vec<SmaliOp>) {
    ops.extend([
        Op(IfLtz {
            reg: v(1),
            offset: label("invalid"),
        }),
        Op(IfGe {
            reg1: v(1),
            reg2: v(2),
            offset: label("invalid"),
        }),
        Op(Const16 {
            dest: v(5),
            value: MAX_ENTRIES,
        }),
        Op(IfGt {
            reg1: v(2),
            reg2: v(5),
            offset: label("invalid"),
        }),
    ]);
}

fn check_strings(ops: &mut Vec<SmaliOp>) {
    ops.extend([
        Op(IfEqz {
            reg: v(7),
            offset: label("invalid"),
        }),
        Op(Const16 {
            dest: v(9),
            value: MAX_STRING,
        }),
    ]);
    for reg in [7, 8] {
        if reg == 8 {
            ops.push(Op(IfEqz {
                reg: v(8),
                offset: label("no_title"),
            }));
        }
        ops.extend([
            virtual_call(STRING, "length", "()I", &[v(reg)]),
            Op(MoveResult { dest: v(10) }),
            Op(IfGt {
                reg1: v(10),
                reg2: v(9),
                offset: label("invalid"),
            }),
        ]);
    }
    ops.push(Label(label("no_title")));
}

fn finish(class: &mut SmaliClass, name: &str, mut ops: Vec<SmaliOp>) {
    ops.extend([
        virtual_call(
            VIEW,
            "copyBackForwardList",
            "()Landroid/webkit/WebBackForwardList;",
            &[p(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        Op(ReturnObject { src: v(0) }),
        Label(label("invalid")),
        Op(Const4 {
            dest: v(0),
            value: 0,
        }),
        Op(ReturnObject { src: v(0) }),
    ]);
    class.methods.push(implementation(name, SIGNATURE, 12, ops));
}

fn save(class: &mut SmaliClass) {
    let mut ops = begin();
    ops.extend([
        Op(IGet {
            dest: v(1),
            object: p(0),
            field: member(VIEW, "historyIndex", "I"),
        }),
        interface_call(LIST, "size", "()I", &[v(0)]),
        Op(MoveResult { dest: v(2) }),
    ]);
    check_bounds(&mut ops);
    ops.extend([
        Op(NewArray {
            dest: v(3),
            size_reg: v(2),
            class: ARRAY.into(),
        }),
        Op(NewArray {
            dest: v(4),
            size_reg: v(2),
            class: ARRAY.into(),
        }),
        Op(Const4 {
            dest: v(5),
            value: 0,
        }),
        Label(label("copy")),
        interface_call(LIST, "get", "(I)Ljava/lang/Object;", &[v(0), v(5)]),
        Op(MoveResultObject { dest: v(6) }),
        Op(CheckCast {
            dest: v(6),
            class: ENTRY.into(),
        }),
        Op(IGetObject {
            dest: v(7),
            object: v(6),
            field: member(ENTRY, "url", STRING),
        }),
        Op(IGetObject {
            dest: v(8),
            object: v(6),
            field: member(ENTRY, "title", STRING),
        }),
    ]);
    check_strings(&mut ops);
    ops.extend([
        Op(APutObject {
            src: v(7),
            array: v(3),
            index: v(5),
        }),
        Op(APutObject {
            src: v(8),
            array: v(4),
            index: v(5),
        }),
        Op(AddIntLit8 {
            dest: v(5),
            src: v(5),
            literal: 1,
        }),
        Op(IfLt {
            reg1: v(5),
            reg2: v(2),
            offset: label("copy"),
        }),
        literal(v(5), INDEX),
        virtual_call(
            BUNDLE,
            "putInt",
            "(Ljava/lang/String;I)V",
            &[p(1), v(5), v(1)],
        ),
    ]);
    for (reg, key) in [(3, URLS), (4, TITLES)] {
        ops.extend([
            literal(v(5), key),
            virtual_call(
                BUNDLE,
                "putStringArray",
                "(Ljava/lang/String;[Ljava/lang/String;)V",
                &[p(1), v(5), v(reg)],
            ),
        ]);
    }
    finish(class, "saveState", ops);
}

fn restore(class: &mut SmaliClass) {
    let mut ops = begin();
    ops.extend([
        interface_call(LIST, "isEmpty", "()Z", &[v(0)]),
        Op(MoveResult { dest: v(5) }),
        Op(IfEqz {
            reg: v(5),
            offset: label("invalid"),
        }),
        literal(v(5), INDEX),
        Op(Const4 {
            dest: v(1),
            value: -1,
        }),
        virtual_call(
            BUNDLE,
            "getInt",
            "(Ljava/lang/String;I)I",
            &[p(1), v(5), v(1)],
        ),
        Op(MoveResult { dest: v(1) }),
    ]);
    for (reg, key) in [(3, URLS), (4, TITLES)] {
        ops.extend([
            literal(v(5), key),
            virtual_call(
                BUNDLE,
                "getStringArray",
                "(Ljava/lang/String;)[Ljava/lang/String;",
                &[p(1), v(5)],
            ),
            Op(MoveResultObject { dest: v(reg) }),
            Op(IfEqz {
                reg: v(reg),
                offset: label("invalid"),
            }),
        ]);
    }
    ops.extend([
        Op(ArrayLength {
            dest: v(2),
            array: v(3),
        }),
        Op(ArrayLength {
            dest: v(5),
            array: v(4),
        }),
        Op(IfNe {
            reg1: v(2),
            reg2: v(5),
            offset: label("invalid"),
        }),
    ]);
    check_bounds(&mut ops);
    ops.extend(construct(v(11), "Ljava/util/ArrayList;", "(I)V", &[v(2)]));
    ops.extend([
        Op(Const4 {
            dest: v(5),
            value: 0,
        }),
        Label(label("copy")),
        Op(AGetObject {
            dest: v(7),
            array: v(3),
            index: v(5),
        }),
        Op(AGetObject {
            dest: v(8),
            array: v(4),
            index: v(5),
        }),
    ]);
    check_strings(&mut ops);
    ops.extend([
        literal(v(9), ""),
        Op(Const4 {
            dest: v(10),
            value: 0,
        }),
    ]);
    ops.extend(construct(
        v(6),
        ENTRY,
        "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Z)V",
        &[v(7), v(8), v(9), v(10)],
    ));
    ops.extend([
        interface_call(LIST, "add", "(Ljava/lang/Object;)Z", &[v(11), v(6)]),
        Op(AddIntLit8 {
            dest: v(5),
            src: v(5),
            literal: 1,
        }),
        Op(IfLt {
            reg1: v(5),
            reg2: v(2),
            offset: label("copy"),
        }),
        interface_call(LIST, "addAll", "(Ljava/util/Collection;)Z", &[v(0), v(11)]),
        Op(IPut {
            src: v(1),
            object: p(0),
            field: member(VIEW, "historyIndex", "I"),
        }),
    ]);
    for (reg, name) in [(3, "url"), (4, "title")] {
        ops.extend([
            Op(AGetObject {
                dest: v(5),
                array: v(reg),
                index: v(1),
            }),
            Op(IPutObject {
                src: v(5),
                object: p(0),
                field: member(VIEW, name, STRING),
            }),
        ]);
    }
    finish(class, "restoreState", ops);
}
