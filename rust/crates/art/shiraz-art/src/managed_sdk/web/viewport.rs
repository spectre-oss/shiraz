// SPDX-License-Identifier: GPL-3.0-only
//! The Shiraz document surface is an EditText. Zoom by changing its text
//! size and letting the widget reflow. Measure the live Layout, including
//! wrapping, and keep classifier overrides on the actual selection target.
use super::*;

const TEXT: &str = "Landroid/widget/TextView;";
const EDIT: &str = "Landroid/widget/EditText;";
const SCALE: &str = "shirazScale";
const SET: &str = "shirazSetScale";
const MIN: f32 = 0.25;
const MAX: f32 = 5.0;
const STEP: f32 = 1.25;

fn body() -> SmaliOp {
    Op(IGetObject {
        dest: v(0),
        object: p(0),
        field: member(VIEW, "body", EDIT),
    })
}

fn number(dest: u16, value: f32) -> SmaliOp {
    Op(Const {
        dest: v(dest),
        value: value.to_bits() as i32,
    })
}

pub(super) fn defaults() -> [SmaliOp; 2] {
    [
        number(0, 1.0),
        Op(IPut {
            src: v(0),
            object: p(0),
            field: member(VIEW, SCALE, "F"),
        }),
    ]
}

pub(super) fn extend(class: &mut SmaliClass) {
    class.methods.push(implementation(
        "getContentHeight",
        "()I",
        1,
        vec![
            body(),
            virtual_call(TEXT, "getLayout", "()Landroid/text/Layout;", &[v(0)]),
            Op(MoveResultObject { dest: v(0) }),
            Op(IfEqz {
                reg: v(0),
                offset: label("none"),
            }),
            virtual_call("Landroid/text/Layout;", "getHeight", "()I", &[v(0)]),
            Op(MoveResult { dest: v(0) }),
            Op(Return { src: v(0) }),
            Label(label("none")),
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            Op(Return { src: v(0) }),
        ],
    ));
    {
        let get = "()Landroid/view/textclassifier/TextClassifier;";
        let set = "(Landroid/view/textclassifier/TextClassifier;)V";
        class.methods.push(implementation(
            "getTextClassifier",
            get,
            1,
            vec![
                body(),
                virtual_call(TEXT, "getTextClassifier", get, &[v(0)]),
                Op(MoveResultObject { dest: v(0) }),
                Op(ReturnObject { src: v(0) }),
            ],
        ));
        class.methods.push(implementation(
            "setTextClassifier",
            set,
            1,
            vec![
                body(),
                virtual_call(TEXT, "setTextClassifier", set, &[v(0), p(1)]),
                Op(ReturnVoid),
            ],
        ));
    }
    class.fields.push(field(SCALE, "F", Modifier::Private));
    class.methods.push(implementation(
        "getScale",
        "()F",
        1,
        vec![
            Op(IGet {
                dest: v(0),
                object: p(0),
                field: member(VIEW, SCALE, "F"),
            }),
            Op(Return { src: v(0) }),
        ],
    ));
    class.methods.push(implementation(
        "setInitialScale",
        "(I)V",
        2,
        vec![
            number(0, 1.0),
            Op(IfLez {
                reg: p(1),
                offset: label("set"),
            }),
            Op(IntToFloat {
                dest: v(0),
                src: p(1),
            }),
            number(1, 100.0),
            Op(DivFloat {
                dest: v(0),
                src1: v(0),
                src2: v(1),
            }),
            Label(label("set")),
            virtual_call(VIEW, SET, "(F)Z", &[p(0), v(0)]),
            Op(ReturnVoid),
        ],
    ));
    zoom(class);
}

fn zoom(class: &mut SmaliClass) {
    // Clamp the resulting scale, not each intermediate text size. Reversing
    // a zoom keeps the original font density and app size preferences.
    let mut ops = Vec::new();
    for (name, limit) in [("min", MAX), ("max", MIN)] {
        ops.extend([
            number(0, limit),
            static_call("Ljava/lang/Math;", name, "(FF)F", &[p(1), v(0)]),
            Op(MoveResult { dest: p(1) }),
        ]);
    }
    ops.extend([
        virtual_call(VIEW, "getScale", "()F", &[p(0)]),
        Op(MoveResult { dest: v(1) }),
        Op(CmplFloat {
            dest: v(2),
            src1: v(1),
            src2: p(1),
        }),
        Op(IfEqz {
            reg: v(2),
            offset: label("same"),
        }),
        body(),
        virtual_call(TEXT, "getTextSize", "()F", &[v(0)]),
        Op(MoveResult { dest: v(2) }),
        Op(DivFloat {
            dest: v(3),
            src1: p(1),
            src2: v(1),
        }),
        Op(MulFloat {
            dest: v(2),
            src1: v(2),
            src2: v(3),
        }),
        Op(Const4 {
            dest: v(3),
            value: 0,
        }),
        virtual_call(TEXT, "setTextSize", "(IF)V", &[v(0), v(3), v(2)]),
        Op(IPut {
            src: p(1),
            object: p(0),
            field: member(VIEW, SCALE, "F"),
        }),
        virtual_call(
            VIEW,
            "getWebViewClient",
            "()Landroid/webkit/WebViewClient;",
            &[p(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        virtual_call(
            CLIENT,
            "onScaleChanged",
            "(Landroid/webkit/WebView;FF)V",
            &[v(0), p(0), v(1), p(1)],
        ),
        Op(Const4 {
            dest: v(0),
            value: 1,
        }),
        Op(Return { src: v(0) }),
        Label(label("same")),
        Op(Const4 {
            dest: v(0),
            value: 0,
        }),
        Op(Return { src: v(0) }),
    ]);
    let mut m = implementation(SET, "(F)Z", 4, ops);
    m.modifiers = vec![Modifier::Final];
    class.methods.push(m);

    for (name, limit, factor) in [("In", MAX, STEP), ("Out", MIN, 1.0 / STEP)] {
        let can = format!("canZoom{name}");
        class.methods.push(implementation(
            &can,
            "()Z",
            2,
            vec![
                virtual_call(VIEW, "getScale", "()F", &[p(0)]),
                Op(MoveResult { dest: v(0) }),
                number(1, limit),
                Op(CmplFloat {
                    dest: v(0),
                    src1: v(0),
                    src2: v(1),
                }),
                Op(IfEqz {
                    reg: v(0),
                    offset: label("end"),
                }),
                Op(Const4 {
                    dest: v(0),
                    value: 1,
                }),
                Label(label("end")),
                Op(Return { src: v(0) }),
            ],
        ));
        class.methods.push(implementation(
            &format!("zoom{name}"),
            "()Z",
            2,
            vec![
                virtual_call(VIEW, "getScale", "()F", &[p(0)]),
                Op(MoveResult { dest: v(0) }),
                number(1, factor),
                Op(MulFloat {
                    dest: v(0),
                    src1: v(0),
                    src2: v(1),
                }),
                virtual_call(VIEW, SET, "(F)Z", &[p(0), v(0)]),
                Op(MoveResult { dest: v(0) }),
                Op(Return { src: v(0) }),
            ],
        ));
    }
    let mut ops = vec![
        number(0, 0.01),
        Op(CmplFloat {
            dest: v(1),
            src1: p(1),
            src2: v(0),
        }),
        Op(IfLtz {
            reg: v(1),
            offset: label("bad_factor"),
        }),
        number(0, 100.0),
        Op(CmpgFloat {
            dest: v(1),
            src1: p(1),
            src2: v(0),
        }),
        Op(IfGtz {
            reg: v(1),
            offset: label("bad_factor"),
        }),
        virtual_call(VIEW, "getScale", "()F", &[p(0)]),
        Op(MoveResult { dest: v(0) }),
        Op(MulFloat {
            dest: v(0),
            src1: v(0),
            src2: p(1),
        }),
        virtual_call(VIEW, SET, "(F)Z", &[p(0), v(0)]),
        Op(ReturnVoid),
        Label(label("bad_factor")),
    ];
    ops.extend(exception(
        "Ljava/lang/IllegalArgumentException;",
        "WebView zoom factor must be in [0.01, 100]",
    ));
    class.methods.push(implementation("zoomBy", "(F)V", 2, ops));
}
