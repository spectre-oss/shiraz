// SPDX-License-Identifier: GPL-3.0-only
use super::*;

const COPY: &str = "(Landroid/graphics/Bitmap$Config;Z)Landroid/graphics/Bitmap;";
const ALPHA: &str = "(Landroid/graphics/Paint;[I)Landroid/graphics/Bitmap;";

pub(super) fn extend(class: &mut SmaliClass, sdk: SdkLevel) {
    metrics(class);
    reconfigure(class);
    mipmaps(class);
    alpha(class);
    if sdk.level() >= 29 {
        colors(class);
    }
    if sdk.level() >= 31 {
        // Parcels already transfer bitmap pixels by value. Within this
        // process an immutable snapshot can safely be reused by its holders.
        class.methods.push(implementation(
            "asShared",
            "()Landroid/graphics/Bitmap;",
            2,
            vec![
                virtual_call(
                    BITMAP,
                    "getConfig",
                    "()Landroid/graphics/Bitmap$Config;",
                    &[p(0)],
                ),
                Op(MoveResultObject { dest: v(0) }),
                Op(Const4 {
                    dest: v(1),
                    value: 0,
                }),
                virtual_call(BITMAP, "copy", COPY, &[p(0), v(0), v(1)]),
                Op(MoveResultObject { dest: v(0) }),
                Op(ReturnObject { src: v(0) }),
            ],
        ));
        let mut ops = vec![live()];
        ops.extend(exception(
            "Ljava/lang/IllegalStateException;",
            "Software bitmap has no hardware buffer",
        ));
        class.methods.push(implementation(
            "getHardwareBuffer",
            "()Landroid/hardware/HardwareBuffer;",
            2,
            ops,
        ));
    }
}

fn live() -> SmaliOp {
    virtual_call(BITMAP, "requireLive", "()V", &[p(0)])
}

fn metrics(class: &mut SmaliClass) {
    for alpha in ["", "Z"] {
        let target = format!("(II{CONFIG}{alpha}){BITMAP}");
        let mut args = vec![p(1), p(2), p(3)];
        if !alpha.is_empty() {
            args.push(p(4));
        }
        class.methods.push(static_method(
            "createBitmap",
            &format!("({METRICS}II{CONFIG}{alpha}){BITMAP}"),
            2,
            vec![
                static_call(BITMAP, "createBitmap", &target, &args),
                Op(MoveResultObject { dest: v(0) }),
                Op(IfEqz {
                    reg: p(0),
                    offset: label("done"),
                }),
                Op(IGet {
                    dest: v(1),
                    object: p(0),
                    field: member(METRICS, "densityDpi", "I"),
                }),
                virtual_call(BITMAP, "setDensity", "(I)V", &[v(0), v(1)]),
                Label(label("done")),
                Op(ReturnObject { src: v(0) }),
            ],
        ));
    }
}

fn reconfigure(class: &mut SmaliClass) {
    for (name, sig, index) in [
        ("setWidth", "(I)V", 1),
        ("setHeight", "(I)V", 2),
        ("setConfig", "(Landroid/graphics/Bitmap$Config;)V", 3),
    ] {
        let mut args = vec![p(0), v(0), v(1), v(2)];
        args[index] = p(1);
        class.methods.push(implementation(
            name,
            sig,
            3,
            vec![
                Op(IGet {
                    dest: v(0),
                    object: p(0),
                    field: member(BITMAP, "width", "I"),
                }),
                Op(IGet {
                    dest: v(1),
                    object: p(0),
                    field: member(BITMAP, "height", "I"),
                }),
                Op(IGetObject {
                    dest: v(2),
                    object: p(0),
                    field: member(BITMAP, "config", CONFIG),
                }),
                virtual_call(
                    BITMAP,
                    "reconfigure",
                    "(IILandroid/graphics/Bitmap$Config;)V",
                    &args,
                ),
                Op(ReturnVoid),
            ],
        ));
    }
}

fn mipmaps(class: &mut SmaliClass) {
    // Mipmap generation is a rendering hint. It does not allocate textures.
    let hint = || member(BITMAP, "shirazMipMap", "Z");
    class
        .fields
        .push(field("shirazMipMap", "Z", Modifier::Private));
    class.methods.push(implementation(
        "hasMipMap",
        "()Z",
        1,
        vec![
            live(),
            Op(IGetBoolean {
                dest: v(0),
                object: p(0),
                field: hint(),
            }),
            Op(Return { src: v(0) }),
        ],
    ));
    class.methods.push(implementation(
        "setHasMipMap",
        "(Z)V",
        0,
        vec![
            live(),
            Op(IPutBoolean {
                src: p(1),
                object: p(0),
                field: hint(),
            }),
            Op(ReturnVoid),
        ],
    ));
}

fn alpha(class: &mut SmaliClass) {
    class.methods.push(implementation(
        "extractAlpha",
        "()Landroid/graphics/Bitmap;",
        1,
        vec![
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            virtual_call(BITMAP, "extractAlpha", ALPHA, &[p(0), v(0), v(0)]),
            Op(MoveResultObject { dest: v(0) }),
            Op(ReturnObject { src: v(0) }),
        ],
    ));
    let mut ops = vec![
        live(),
        Op(IfEqz {
            reg: p(1),
            offset: label("copy"),
        }),
        virtual_call(
            "Landroid/graphics/Paint;",
            "getMaskFilter",
            "()Landroid/graphics/MaskFilter;",
            &[p(1)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        Op(IfEqz {
            reg: v(0),
            offset: label("copy"),
        }),
    ];
    ops.extend(exception(
        "Ljava/lang/UnsupportedOperationException;",
        "Filtered alpha masks are not supported",
    ));
    ops.extend([
        Label(label("copy")),
        Op(SGetObject {
            dest: v(0),
            field: member(CONFIG, "ALPHA_8", CONFIG),
        }),
        Op(Const4 {
            dest: v(1),
            value: 1,
        }),
        virtual_call(BITMAP, "copy", COPY, &[p(0), v(0), v(1)]),
        Op(MoveResultObject { dest: v(0) }),
        virtual_call(BITMAP, "setHasAlpha", "(Z)V", &[v(0), v(1)]),
        Op(IfEqz {
            reg: p(2),
            offset: label("done"),
        }),
        Op(ArrayLength {
            dest: v(2),
            array: p(2),
        }),
        Op(IfLe {
            reg1: v(2),
            reg2: v(1),
            offset: label("done"),
        }),
        Op(Const4 {
            dest: v(2),
            value: 0,
        }),
        Op(APut {
            src: v(2),
            array: p(2),
            index: v(2),
        }),
        Op(APut {
            src: v(2),
            array: p(2),
            index: v(1),
        }),
        Label(label("done")),
        Op(ReturnObject { src: v(0) }),
    ]);
    class
        .methods
        .push(implementation("extractAlpha", ALPHA, 3, ops));
}

fn colors(class: &mut SmaliClass) {
    class.methods.push(implementation(
        "getColor",
        "(II)Landroid/graphics/Color;",
        1,
        vec![
            virtual_call(BITMAP, "getPixel", "(II)I", &[p(0), p(1), p(2)]),
            Op(MoveResult { dest: v(0) }),
            static_call(COLOR, "valueOf", "(I)Landroid/graphics/Color;", &[v(0)]),
            Op(MoveResultObject { dest: v(0) }),
            Op(ReturnObject { src: v(0) }),
        ],
    ));
    class.methods.push(implementation(
        "eraseColor",
        "(J)V",
        1,
        vec![
            static_call(
                "Landroid/graphics/SweepGradient;",
                "packedColorToArgb",
                "(J)I",
                &[p(1), p(2)],
            ),
            Op(MoveResult { dest: v(0) }),
            virtual_call(BITMAP, "eraseColor", "(I)V", &[p(0), v(0)]),
            Op(ReturnVoid),
        ],
    ));
    let mut ops = vec![
        live(),
        Op(IfEqz {
            reg: p(1),
            offset: label("bad"),
        }),
        virtual_call(
            BITMAP,
            "getColorSpace",
            "()Landroid/graphics/ColorSpace;",
            &[p(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        Op(IfEqz {
            reg: v(0),
            offset: label("bad"),
        }),
        virtual_call(SPACE, "isSrgb", "()Z", &[p(1)]),
        Op(MoveResult { dest: v(0) }),
        Op(IfEqz {
            reg: v(0),
            offset: label("unsupported"),
        }),
        Op(ReturnVoid),
        Label(label("bad")),
    ];
    ops.extend(exception(
        "Ljava/lang/IllegalArgumentException;",
        "Bitmap needs a valid color space",
    ));
    ops.push(Label(label("unsupported")));
    ops.extend(exception(
        "Ljava/lang/UnsupportedOperationException;",
        "Only sRGB is supported",
    ));
    class.methods.push(implementation(
        "setColorSpace",
        "(Landroid/graphics/ColorSpace;)V",
        2,
        ops,
    ));
}
