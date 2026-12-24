// SPDX-License-Identifier: GPL-3.0-only
//! Typed file opens go through the existing resolver, including its access
//! checks and cancellation path. Region parcels keep an owned descriptor
//! in Parcel's object table and never serialize a process-local fd number.
use super::{
    dex::*,
    parcel::{PARCEL, creator},
};
use crate::Result;
use smali::smali_ops::{DexOp::*, RegisterRange, p, v};
use smali::types::{
    CatchDirective, Modifier, SmaliClass,
    SmaliOp::{self, Label, Op},
    TryRange,
};

pub(super) const ASSET: &str = "Landroid/content/res/AssetFileDescriptor;";
pub(super) const INPUT: &str = "Landroid/content/res/AssetFileDescriptor$AutoCloseInputStream;";
pub(super) const RESOLVER: &str = "Landroid/content/ContentResolver;";
const FD: &str = "Landroid/os/ParcelFileDescriptor;";
const BUNDLE: &str = "Landroid/os/Bundle;";
const FACTORY: &str = "Landroid/content/res/ShirazAssetCreator;";
const CREATOR: &str = "Landroid/os/Parcelable$Creator;";
const READ: &str = "(Landroid/os/Parcel;)Landroid/content/res/AssetFileDescriptor;";
const WRITE: &str = "(Landroid/os/Parcel;I)V";

/// ART's FileInputStream.read() calls the virtual bulk read. The framework's
/// single-byte wrapper was therefore subtracting the same byte twice. Use
/// the synchronized region read directly for both bounds and accounting.
pub(super) fn input(class: &mut SmaliClass) -> Result<()> {
    replace(
        class,
        implementation(
            "read",
            "()I",
            3,
            vec![
                Op(Const4 {
                    dest: v(0),
                    value: 1,
                }),
                Op(Const4 {
                    dest: v(1),
                    value: 0,
                }),
                Op(NewArray {
                    dest: v(2),
                    size_reg: v(0),
                    class: "[B".into(),
                }),
                virtual_call(INPUT, "read", "([BII)I", &[p(0), v(2), v(1), v(0)]),
                Op(MoveResult { dest: v(0) }),
                Op(IfLez {
                    reg: v(0),
                    offset: label("end"),
                }),
                Op(AGetByte {
                    dest: v(0),
                    array: v(2),
                    index: v(1),
                }),
                Op(AndIntLit16 {
                    dest: v(0),
                    src: v(0),
                    literal: 255,
                }),
                Op(Return { src: v(0) }),
                Label(label("end")),
                Op(Const4 {
                    dest: v(0),
                    value: -1,
                }),
                Op(Return { src: v(0) }),
            ],
        ),
    )
}

pub(super) fn resolver(class: &mut SmaliClass) {
    for (name, target) in [
        ("openFile", FD),
        ("openAssetFile", ASSET),
        ("openTypedAssetFile", ASSET),
    ] {
        let typed = name == "openTypedAssetFile";
        let extra = if typed { BUNDLE } else { "" };
        let sig = format!(
            "(Landroid/net/Uri;Ljava/lang/String;{extra}Landroid/os/CancellationSignal;){target}"
        );
        let mut args = vec![p(0), p(1), p(2), p(3)];
        if typed {
            args.push(p(4));
        }
        let mut alias = implementation(
            name,
            &sig,
            1,
            vec![
                virtual_call(RESOLVER, &format!("{name}Descriptor"), &sig, &args),
                Op(MoveResultObject { dest: v(0) }),
                Op(ReturnObject { src: v(0) }),
            ],
        );
        alias.modifiers.push(Modifier::Final);
        class.methods.push(alias);
    }
}

pub(super) fn factory() -> SmaliClass {
    creator::implementation_for(
        FACTORY,
        ASSET,
        static_call(ASSET, "shirazFromParcel", READ, &[p(1)]),
    )
}

pub(super) fn extend(class: &mut SmaliClass) -> Result<()> {
    creator::install(class, "CREATOR", FACTORY)?;
    let mut ops = vec![
        Op(IGetObject {
            dest: v(0),
            object: p(0),
            field: member(ASSET, "descriptor", FD),
        }),
        virtual_call(FD, "writeToParcel", WRITE, &[v(0), p(1), p(2)]),
    ];
    for field in ["start", "length"] {
        ops.extend([
            Op(IGetWide {
                dest: v(0),
                object: p(0),
                field: member(ASSET, field, "J"),
            }),
            virtual_call(PARCEL, "writeLong", "(J)V", &[p(1), v(0), v(1)]),
        ]);
    }
    ops.extend([
        Op(IGetObject {
            dest: v(0),
            object: p(0),
            field: member(ASSET, "extras", BUNDLE),
        }),
        virtual_call(
            PARCEL,
            "writeBundle",
            "(Landroid/os/Bundle;)V",
            &[p(1), v(0)],
        ),
        Op(ReturnVoid),
    ]);
    replace(class, implementation("writeToParcel", WRITE, 2, ops))?;
    read(class);
    Ok(())
}

fn read(class: &mut SmaliClass) {
    let mut ops = vec![
        Op(SGetObject {
            dest: v(1),
            field: member(FD, "CREATOR", CREATOR),
        }),
        interface_call(
            CREATOR,
            "createFromParcel",
            "(Landroid/os/Parcel;)Ljava/lang/Object;",
            &[v(1), p(0)],
        ),
        Op(MoveResultObject { dest: v(1) }),
        Op(CheckCast {
            dest: v(1),
            class: FD.into(),
        }),
        Label(label("region")),
    ];
    for dest in [v(2), v(4)] {
        ops.extend([
            virtual_call(PARCEL, "readLong", "()J", &[p(0)]),
            Op(MoveResultWide { dest }),
        ]);
    }
    ops.extend([
        virtual_call(PARCEL, "readBundle", "()Landroid/os/Bundle;", &[p(0)]),
        Op(MoveResultObject { dest: v(6) }),
        Op(NewInstance {
            dest: v(0),
            class: ASSET.into(),
        }),
        Op(InvokeDirectRange {
            range: RegisterRange::Span {
                start: v(0),
                end: v(6),
            },
            method: call(
                ASSET,
                "<init>",
                "(Landroid/os/ParcelFileDescriptor;JJLandroid/os/Bundle;)V",
            ),
        }),
        Label(label("owned")),
        Op(ReturnObject { src: v(0) }),
        // The descriptor was duplicated before reading the rest of the
        // region. A bad offset, length or extras must not leak the copy.
        Label(label("close")),
        Op(MoveException { dest: v(0) }),
        Op(IfEqz {
            reg: v(1),
            offset: label("fail"),
        }),
        virtual_call(FD, "close", "()V", &[v(1)]),
        Label(label("fail")),
        Op(Throw { src: v(0) }),
        SmaliOp::Catch(CatchDirective::CatchAll {
            try_range: TryRange {
                start: label("region"),
                end: label("owned"),
            },
            handler: label("close"),
        }),
    ]);
    let mut read = static_method("shirazFromParcel", READ, 7, ops);
    read.modifiers = vec![Modifier::Static];
    class.methods.push(read);
}
