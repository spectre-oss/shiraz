// SPDX-License-Identifier: GPL-3.0-only
//! Android's playback parcel carries the capture policy, muted haptics
//! and spatialization settings in the internal flags word. getFlags() is
//! intentionally filtered, so it cannot be used for equality or transport.
use super::super::{dex::*, parcel::PARCEL};
use super::{ATTR, BUILDER, SET_INT};
use crate::Result;
use smali::smali_ops::{DexOp::*, SmaliRegister, p, v};
use smali::types::{
    Modifier, SmaliClass,
    SmaliOp::{self, Label, Op},
};

const PACKED: &str = "shirazPlaybackFlags";
const NO_PROJECTION: i16 = 1 << 10;
const NO_SYSTEM_CAPTURE: i16 = 1 << 12;
const NO_BUNDLE: i16 = -1977;
const SET_BOOL: &str = "(Z)Landroid/media/AudioAttributes$Builder;";

// Stored bit, field name, setter. Only the last value is an enum (0 or 1).
const FLAGS: [(i8, &str, &str); 3] = [
    (11, "hapticChannelsMuted", "setHapticChannelsMuted"),
    (14, "contentSpatialized", "setIsContentSpatialized"),
    (15, "spatializationBehavior", "setSpatializationBehavior"),
];

fn packed(object: SmaliRegister) -> SmaliOp {
    Op(InvokeDirect {
        registers: vec![object],
        method: call(ATTR, PACKED, "()I"),
    })
}

pub(super) fn attributes(class: &mut SmaliClass) -> Result<()> {
    let mut ops = vec![
        Op(IGet {
            dest: v(0),
            object: p(0),
            field: member(ATTR, "flags", "I"),
        }),
        Op(IGet {
            dest: v(1),
            object: p(0),
            field: member(ATTR, "capturePolicy", "I"),
        }),
        Op(Const4 {
            dest: v(2),
            value: 1,
        }),
        Op(IfEq {
            reg1: v(1),
            reg2: v(2),
            offset: label("capture_ok"),
        }),
        Op(OrIntLit16 {
            dest: v(0),
            src: v(0),
            literal: NO_PROJECTION,
        }),
        Op(Const4 {
            dest: v(2),
            value: 3,
        }),
        Op(IfNe {
            reg1: v(1),
            reg2: v(2),
            offset: label("capture_ok"),
        }),
        Op(OrIntLit16 {
            dest: v(0),
            src: v(0),
            literal: NO_SYSTEM_CAPTURE,
        }),
        Label(label("capture_ok")),
    ];
    for (bit, field, _) in FLAGS {
        ops.push(if field == "spatializationBehavior" {
            Op(IGet {
                dest: v(1),
                object: p(0),
                field: member(ATTR, field, "I"),
            })
        } else {
            Op(IGetBoolean {
                dest: v(1),
                object: p(0),
                field: member(ATTR, field, "Z"),
            })
        });
        ops.extend([
            Op(ShlIntLit8 {
                dest: v(1),
                src: v(1),
                literal: bit,
            }),
            Op(OrInt2Addr {
                reg: v(0),
                src: v(1),
            }),
        ]);
    }
    ops.push(Op(Return { src: v(0) }));
    let mut flags = implementation(PACKED, "()I", 3, ops);
    flags.modifiers = vec![Modifier::Private];
    class.methods.push(flags);

    // Keep the framework's comparisons and hash algorithm, substituting
    // the complete flags for each raw playback flags read.
    for (name, descriptor) in [("equals", "(Ljava/lang/Object;)Z"), ("hashCode", "()I")] {
        let target = method(class, name, descriptor)?;
        let mut found = false;
        for i in (0..target.ops.len()).rev() {
            if let Op(IGet {
                dest,
                object,
                field,
            }) = &target.ops[i]
                && field.class == ATTR
                && field.name == "flags"
            {
                let read = [
                    packed(object.clone()),
                    Op(MoveResult { dest: dest.clone() }),
                ];
                target.ops.splice(i..=i, read);
                found = true;
            }
        }
        if !found {
            return Err(super::super::dex_error(format!(
                "missing AudioAttributes flags in {name}"
            )));
        }
    }
    write(class)
}

fn write(class: &mut SmaliClass) -> Result<()> {
    let emit = || virtual_call(PARCEL, "writeInt", "(I)V", &[p(1), v(0)]);
    let ops = vec![
        Op(IGet {
            dest: v(0),
            object: p(0),
            field: member(ATTR, "usage", "I"),
        }),
        emit(),
        Op(IGet {
            dest: v(0),
            object: p(0),
            field: member(ATTR, "content", "I"),
        }),
        emit(),
        Op(Const4 {
            dest: v(0),
            value: -1,
        }), // No recording source.
        emit(),
        packed(p(0)),
        Op(MoveResult { dest: v(0) }),
        emit(),
        Op(AndIntLit8 {
            dest: v(0),
            src: p(2),
            literal: 1,
        }),
        emit(),
        Op(IfNez {
            reg: v(0),
            offset: label("flatten"),
        }),
        emit(), // Zero-length tag array.
        Op(Goto {
            offset: label("extras"),
        }),
        Label(label("flatten")),
        Op(ConstString {
            dest: v(0),
            value: String::new(),
        }),
        virtual_call(
            PARCEL,
            "writeString",
            "(Ljava/lang/String;)V",
            &[p(1), v(0)],
        ),
        Label(label("extras")),
        Op(Const16 {
            dest: v(0),
            value: NO_BUNDLE,
        }),
        emit(),
        Op(ReturnVoid),
    ];
    replace(
        class,
        implementation("writeToParcel", "(Landroid/os/Parcel;I)V", 1, ops),
    )
}

/// Read only what this playback implementation can represent. Do not lose
/// tags, recording sources or extras by silently treating them as empty.
pub(super) fn creator(class: &mut SmaliClass) -> Result<()> {
    let read = || virtual_call(PARCEL, "readInt", "()I", &[p(1)]);
    let set = |setter| virtual_call(BUILDER, setter, SET_INT, &[v(0), v(1)]);
    let mut ops = vec![
        Op(NewInstance {
            dest: v(0),
            class: BUILDER.into(),
        }),
        Op(InvokeDirect {
            registers: vec![v(0)],
            method: call(BUILDER, "<init>", "()V"),
        }),
        read(),
        Op(MoveResult { dest: v(1) }),
        set("setUsage"),
        read(),
        Op(MoveResult { dest: v(1) }),
        set("setContentType"),
        read(),
        Op(MoveResult { dest: v(1) }),
        Op(Const4 {
            dest: v(2),
            value: -1,
        }),
        Op(IfNe {
            reg1: v(1),
            reg2: v(2),
            offset: label("invalid"),
        }),
        read(),
        Op(MoveResult { dest: v(2) }),
        Op(AndIntLit16 {
            dest: v(1),
            src: v(2),
            literal: 0x3ff,
        }),
        set("setFlags"),
        Op(AndIntLit16 {
            dest: v(3),
            src: v(2),
            literal: NO_SYSTEM_CAPTURE,
        }),
        Op(Const4 {
            dest: v(1),
            value: 3,
        }),
        Op(IfNez {
            reg: v(3),
            offset: label("policy"),
        }),
        Op(AndIntLit16 {
            dest: v(3),
            src: v(2),
            literal: NO_PROJECTION,
        }),
        Op(Const4 {
            dest: v(1),
            value: 2,
        }),
        Op(IfNez {
            reg: v(3),
            offset: label("policy"),
        }),
        Op(Const4 {
            dest: v(1),
            value: 1,
        }),
        Label(label("policy")),
        set("setAllowedCapturePolicy"),
    ];
    for (bit, field, setter) in FLAGS {
        let descriptor = if field == "spatializationBehavior" {
            SET_INT
        } else {
            SET_BOOL
        };
        ops.extend([
            Op(UshrIntLit8 {
                dest: v(1),
                src: v(2),
                literal: bit,
            }),
            Op(AndIntLit8 {
                dest: v(1),
                src: v(1),
                literal: 1,
            }),
            virtual_call(BUILDER, setter, descriptor, &[v(0), v(1)]),
        ]);
    }
    ops.extend([
        read(),
        Op(MoveResult { dest: v(1) }),
        Op(IfNez {
            reg: v(1),
            offset: label("flattened"),
        }),
        read(),
        Op(MoveResult { dest: v(1) }),
        Op(IfNez {
            reg: v(1),
            offset: label("invalid"),
        }),
        Op(Goto {
            offset: label("extras"),
        }),
        Label(label("flattened")),
        Op(Const4 {
            dest: v(3),
            value: 1,
        }),
        Op(IfNe {
            reg1: v(1),
            reg2: v(3),
            offset: label("invalid"),
        }),
        virtual_call(PARCEL, "readString", "()Ljava/lang/String;", &[p(1)]),
        Op(MoveResultObject { dest: v(1) }),
        Op(ConstString {
            dest: v(2),
            value: String::new(),
        }),
        virtual_call(
            "Ljava/lang/String;",
            "equals",
            "(Ljava/lang/Object;)Z",
            &[v(2), v(1)],
        ),
        Op(MoveResult { dest: v(1) }),
        Op(IfEqz {
            reg: v(1),
            offset: label("invalid"),
        }),
        Label(label("extras")),
        read(),
        Op(MoveResult { dest: v(1) }),
        Op(Const16 {
            dest: v(2),
            value: NO_BUNDLE,
        }),
        Op(IfNe {
            reg1: v(1),
            reg2: v(2),
            offset: label("invalid"),
        }),
        virtual_call(
            BUILDER,
            "build",
            "()Landroid/media/AudioAttributes;",
            &[v(0)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        Op(ReturnObject { src: v(0) }),
        Label(label("invalid")),
    ]);
    ops.extend(exception(
        "Landroid/os/BadParcelableException;",
        "Unsupported AudioAttributes payload",
    ));
    replace(
        class,
        implementation(
            "createFromParcel",
            "(Landroid/os/Parcel;)Landroid/media/AudioAttributes;",
            4,
            ops,
        ),
    )
}
