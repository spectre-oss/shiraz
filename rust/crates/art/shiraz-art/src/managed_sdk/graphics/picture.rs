// SPDX-License-Identifier: GPL-3.0-only
//! Finish the recording, scale the recorded bounds onto the target canvas
//! and freeze the rendered result. A new picture recording cannot mutate it.
use super::*;

const PICTURE: &str = "Landroid/graphics/Picture;";
const CANVAS: &str = "Landroid/graphics/Canvas;";
const RECT: &str = "Landroid/graphics/Rect;";
const SCALED: &str =
    "(Landroid/graphics/Picture;IILandroid/graphics/Bitmap$Config;)Landroid/graphics/Bitmap;";

pub(super) fn extend(class: &mut SmaliClass) {
    class.methods.push(static_method(
        "createBitmap",
        "(Landroid/graphics/Picture;)Landroid/graphics/Bitmap;",
        3,
        vec![
            virtual_call(PICTURE, "getWidth", "()I", &[p(0)]),
            Op(MoveResult { dest: v(0) }),
            virtual_call(PICTURE, "getHeight", "()I", &[p(0)]),
            Op(MoveResult { dest: v(1) }),
            Op(SGetObject {
                dest: v(2),
                field: member(CONFIG, "ARGB_8888", CONFIG),
            }),
            static_call(BITMAP, "createBitmap", SCALED, &[p(0), v(0), v(1), v(2)]),
            Op(MoveResultObject { dest: v(0) }),
            Op(ReturnObject { src: v(0) }),
        ],
    ));
    let mut ops = vec![
        virtual_call(PICTURE, "endRecording", "()V", &[p(0)]),
        static_call(
            BITMAP,
            "createBitmap",
            "(IILandroid/graphics/Bitmap$Config;)Landroid/graphics/Bitmap;",
            &[p(1), p(2), p(3)],
        ),
        Op(MoveResultObject { dest: v(0) }),
    ];
    ops.extend(construct(
        v(1),
        CANVAS,
        "(Landroid/graphics/Bitmap;)V",
        &[v(0)],
    ));
    ops.push(Op(Const4 {
        dest: v(2),
        value: 0,
    }));
    ops.extend(construct(v(3), RECT, "(IIII)V", &[v(2), v(2), p(1), p(2)]));
    ops.extend([
        virtual_call(
            CANVAS,
            "drawPicture",
            "(Landroid/graphics/Picture;Landroid/graphics/Rect;)V",
            &[v(1), p(0), v(3)],
        ),
        virtual_call(
            CANVAS,
            "setBitmap",
            "(Landroid/graphics/Bitmap;)V",
            &[v(1), v(2)],
        ),
        virtual_call(BITMAP, "freeze", "()V", &[v(0)]),
        Op(ReturnObject { src: v(0) }),
    ]);
    class
        .methods
        .push(static_method("createBitmap", SCALED, 4, ops));
}
