// SPDX-License-Identifier: GPL-3.0-only
//! Preserve resource densities and caller-owned descriptor positions.
//! All decodes use BitmapFactory.decodeStream's existing size limit.
use super::*;
use smali::types::{CatchDirective, TryRange};

const STREAM: &str = "(Ljava/io/InputStream;Landroid/graphics/Rect;Landroid/graphics/BitmapFactory$Options;)Landroid/graphics/Bitmap;";
const RESOURCE: &str = "(Landroid/content/res/Resources;Landroid/util/TypedValue;Ljava/io/InputStream;Landroid/graphics/Rect;Landroid/graphics/BitmapFactory$Options;)Landroid/graphics/Bitmap;";
const FD: &str = "(Ljava/io/FileDescriptor;Landroid/graphics/Rect;Landroid/graphics/BitmapFactory$Options;)Landroid/graphics/Bitmap;";
const SEEK: &str = "(Ljava/io/FileDescriptor;JI)J";
const CONSTANTS: &str = "Landroid/system/OsConstants;";

pub(super) fn extend(class: &mut SmaliClass) {
    resources(class);
    descriptors(class);
}

pub(super) fn options(class: &mut SmaliClass) {
    // These compatibility flags have been ignored by Android decoders
    // since API 24. requestCancelDecode still sets the observable flag.
    for name in ["inPreferQualityOverSpeed", "mCancel"] {
        class.fields.push(field(name, "Z", Modifier::Public));
    }
    class.methods.push(implementation(
        "requestCancelDecode",
        "()V",
        1,
        vec![
            Op(Const4 {
                dest: v(0),
                value: 1,
            }),
            Op(IPutBoolean {
                src: v(0),
                object: p(0),
                field: member(OPTIONS, "mCancel", "Z"),
            }),
            Op(ReturnVoid),
        ],
    ));
}

fn resources(class: &mut SmaliClass) {
    let source = || member(OPTIONS, "inDensity", "I");
    let target = || member(OPTIONS, "inTargetDensity", "I");
    let mut ops = vec![Op(IfNez {
        reg: p(4),
        offset: label("options"),
    })];
    ops.extend(construct(p(4), OPTIONS, "()V", &[]));
    ops.extend([
        Label(label("options")),
        Op(Const4 {
            dest: v(2),
            value: 0,
        }),
        Op(IfEqz {
            reg: p(1),
            offset: label("target"),
        }),
        Op(IGet {
            dest: v(0),
            object: p(4),
            field: source(),
        }),
        Op(IfNez {
            reg: v(0),
            offset: label("target"),
        }),
        Op(IGet {
            dest: v(0),
            object: p(1),
            field: member("Landroid/util/TypedValue;", "density", "I"),
        }),
        Op(Const {
            dest: v(1),
            value: 0xffff,
        }), // DENSITY_NONE
        Op(IfNe {
            reg1: v(0),
            reg2: v(1),
            offset: label("scale"),
        }),
        Op(Const4 {
            dest: v(2),
            value: 1,
        }),
        Op(Goto {
            offset: label("target"),
        }),
        Label(label("scale")),
        Op(IfNez {
            reg: v(0),
            offset: label("source"),
        }),
        Op(Const16 {
            dest: v(0),
            value: 160,
        }),
        Label(label("source")),
        Op(IPut {
            src: v(0),
            object: p(4),
            field: source(),
        }),
        Label(label("target")),
        Op(IfEqz {
            reg: p(0),
            offset: label("read"),
        }),
        Op(IGet {
            dest: v(0),
            object: p(4),
            field: target(),
        }),
        Op(IfNez {
            reg: v(0),
            offset: label("read"),
        }),
        virtual_call(
            "Landroid/content/res/Resources;",
            "getDisplayMetrics",
            "()Landroid/util/DisplayMetrics;",
            &[p(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        Op(IGet {
            dest: v(0),
            object: v(0),
            field: member(METRICS, "densityDpi", "I"),
        }),
        Op(IPut {
            src: v(0),
            object: p(4),
            field: target(),
        }),
        Label(label("read")),
        static_call(FACTORY, "decodeStream", STREAM, &[p(2), p(3), p(4)]),
        Op(MoveResultObject { dest: v(0) }),
        Op(IfEqz {
            reg: v(0),
            offset: label("done"),
        }),
        Op(IfEqz {
            reg: v(2),
            offset: label("done"),
        }),
        Op(Const4 {
            dest: v(1),
            value: 0,
        }),
        virtual_call(BITMAP, "setDensity", "(I)V", &[v(0), v(1)]),
        Label(label("done")),
        Op(ReturnObject { src: v(0) }),
    ]);
    class
        .methods
        .push(static_method("decodeResourceStream", RESOURCE, 3, ops));
}

fn descriptors(class: &mut SmaliClass) {
    class.methods.push(static_method(
        "decodeFileDescriptor",
        "(Ljava/io/FileDescriptor;)Landroid/graphics/Bitmap;",
        1,
        vec![
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            static_call(FACTORY, "decodeFileDescriptor", FD, &[p(0), v(0), v(0)]),
            Op(MoveResultObject { dest: v(0) }),
            Op(ReturnObject { src: v(0) }),
        ],
    ));
    // Pipes have no position. Decode them at the current stream offset.
    let mut seek = static_method(
        "shirazSeek",
        SEEK,
        2,
        vec![
            Label(label("seek")),
            static_call(
                "Landroid/system/Os;",
                "lseek",
                SEEK,
                &[p(0), p(1), p(2), p(3)],
            ),
            Op(MoveResultWide { dest: v(0) }),
            Label(label("ok")),
            Op(ReturnWide { src: v(0) }),
            Label(label("pipe")),
            Op(MoveException { dest: v(0) }),
            Op(ConstWide16 {
                dest: v(0),
                value: -1,
            }),
            Op(ReturnWide { src: v(0) }),
            SmaliOp::Catch(CatchDirective::Catch {
                exception: "Landroid/system/ErrnoException;".into(),
                try_range: TryRange {
                    start: label("seek"),
                    end: label("ok"),
                },
                handler: label("pipe"),
            }),
        ],
    );
    seek.modifiers = vec![Modifier::Private, Modifier::Static];
    class.methods.push(seek);

    // Android's FileInputStream(FileDescriptor) does not own its fd. No
    // path lookup, descriptor duplication or close is required here.
    let mut ops = Vec::from(construct(
        v(0),
        "Ljava/io/FileInputStream;",
        "(Ljava/io/FileDescriptor;)V",
        &[p(0)],
    ));
    ops.extend([
        Op(ConstWide16 {
            dest: v(1),
            value: 0,
        }),
        Op(SGet {
            dest: v(3),
            field: member(CONSTANTS, "SEEK_CUR", "I"),
        }),
        static_call(FACTORY, "shirazSeek", SEEK, &[p(0), v(1), v(2), v(3)]),
        Op(MoveResultWide { dest: v(1) }),
        Op(ConstWide16 {
            dest: v(3),
            value: 0,
        }),
        Op(CmpLong {
            dest: v(4),
            src1: v(1),
            src2: v(3),
        }),
        Op(SGet {
            dest: v(3),
            field: member(CONSTANTS, "SEEK_SET", "I"),
        }),
        Label(label("decode")),
        static_call(FACTORY, "decodeStream", STREAM, &[v(0), p(1), p(2)]),
        Op(MoveResultObject { dest: v(0) }),
        Label(label("return")),
        Op(IfLtz {
            reg: v(4),
            offset: label("done"),
        }),
        static_call(FACTORY, "shirazSeek", SEEK, &[p(0), v(1), v(2), v(3)]),
        Label(label("done")),
        Op(ReturnObject { src: v(0) }),
        Label(label("restore")),
        Op(MoveException { dest: v(0) }),
        Op(IfLtz {
            reg: v(4),
            offset: label("rethrow"),
        }),
        static_call(FACTORY, "shirazSeek", SEEK, &[p(0), v(1), v(2), v(3)]),
        Label(label("rethrow")),
        Op(Throw { src: v(0) }),
        SmaliOp::Catch(CatchDirective::CatchAll {
            try_range: TryRange {
                start: label("decode"),
                end: label("return"),
            },
            handler: label("restore"),
        }),
    ]);
    class
        .methods
        .push(static_method("decodeFileDescriptor", FD, 5, ops));
}
