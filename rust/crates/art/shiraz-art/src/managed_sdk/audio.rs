// SPDX-License-Identifier: GPL-3.0-only
//! Playback attributes and Spatializer listener bookkeeping. The output
//! backend is stereo. Register listeners without inventing state changes.
mod playback;

use super::dex::*;
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    SmaliClass,
    SmaliOp::{Label, Op},
};

pub(super) const ATTR: &str = "Landroid/media/AudioAttributes;";
pub(super) const BUILDER: &str = "Landroid/media/AudioAttributes$Builder;";
pub(super) const CREATOR: &str = "Landroid/media/AudioAttributes$1;";
pub(super) const SPATIALIZER: &str = "Landroid/media/Spatializer;";
pub(super) const CLASSES: [&str; 4] = [ATTR, BUILDER, CREATOR, SPATIALIZER];

const ARGUMENT: &str = "Ljava/lang/IllegalArgumentException;";
const SET_INT: &str = "(I)Landroid/media/AudioAttributes$Builder;";

pub(super) fn extend(class: &mut SmaliClass, name: &str) -> Result<()> {
    match name {
        ATTR => playback::attributes(class),
        CREATOR => playback::creator(class),
        BUILDER => {
            checked_setting(class, "setAllowedCapturePolicy", "capturePolicy", 1, 3)?;
            checked_setting(
                class,
                "setSpatializationBehavior",
                "spatializationBehavior",
                0,
                1,
            )
        }
        SPATIALIZER => {
            listeners(
                class,
                "OnSpatializerStateChangedListener",
                "mStateListeners",
            )?;
            listeners(
                class,
                "OnHeadTrackerAvailableListener",
                "mHeadTrackerListeners",
            )
        }
        _ => unreachable!(),
    }
}

fn checked_setting(
    class: &mut SmaliClass,
    name: &str,
    field: &str,
    min: i8,
    max: i8,
) -> Result<()> {
    let mut ops = vec![
        Op(Const4 {
            dest: v(0),
            value: min,
        }),
        Op(IfLt {
            reg1: p(1),
            reg2: v(0),
            offset: label("invalid"),
        }),
        Op(Const4 {
            dest: v(0),
            value: max,
        }),
        Op(IfGt {
            reg1: p(1),
            reg2: v(0),
            offset: label("invalid"),
        }),
        Op(IPut {
            src: p(1),
            object: p(0),
            field: member(BUILDER, field, "I"),
        }),
        Op(ReturnObject { src: p(0) }),
        Label(label("invalid")),
    ];
    ops.extend(exception(ARGUMENT, &format!("Invalid {field}")));
    replace(class, implementation(name, SET_INT, 2, ops))
}

/// The framework owns a ConcurrentHashMap per listener interface. A single
/// putIfAbsent prevents a duplicate from replacing the original executor,
/// including during concurrent registration.
fn listeners(class: &mut SmaliClass, interface: &str, field: &str) -> Result<()> {
    const MAP: &str = "Ljava/util/Map;";
    let listener = format!("Landroid/media/Spatializer${interface};");
    let existing = || {
        Op(IGetObject {
            dest: v(0),
            object: p(0),
            field: member(SPATIALIZER, field, MAP),
        })
    };
    let mut add = vec![
        existing(),
        Op(InvokeInterface {
            registers: vec![v(0), p(2), p(1)],
            method: call(
                MAP,
                "putIfAbsent",
                "(Ljava/lang/Object;Ljava/lang/Object;)Ljava/lang/Object;",
            ),
        }),
        Op(MoveResultObject { dest: v(0) }),
        Op(IfNez {
            reg: v(0),
            offset: label("duplicate"),
        }),
        Op(ReturnVoid),
        Label(label("duplicate")),
    ];
    add.extend(exception(ARGUMENT, "Listener already registered"));
    replace(
        class,
        implementation(
            &format!("add{interface}"),
            &format!("(Ljava/util/concurrent/Executor;{listener})V"),
            2,
            add,
        ),
    )?;
    let mut remove = vec![
        existing(),
        Op(InvokeInterface {
            registers: vec![v(0), p(1)],
            method: call(MAP, "remove", "(Ljava/lang/Object;)Ljava/lang/Object;"),
        }),
        Op(MoveResultObject { dest: v(0) }),
        Op(IfEqz {
            reg: v(0),
            offset: label("unknown"),
        }),
        Op(ReturnVoid),
        Label(label("unknown")),
    ];
    remove.extend(exception(ARGUMENT, "Listener not registered"));
    replace(
        class,
        implementation(
            &format!("remove{interface}"),
            &format!("({listener})V"),
            2,
            remove,
        ),
    )
}
