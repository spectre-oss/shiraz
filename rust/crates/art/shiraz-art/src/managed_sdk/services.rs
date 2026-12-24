// SPDX-License-Identifier: GPL-3.0-only
//! Public context services and the in-process window Binder identity.
//! No privileged or remote service is exposed to the guest.
use super::{dex::*, dex_error};
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, SmaliClass,
    SmaliOp::{self, Op},
};

pub(super) mod queries;

pub(super) const REGISTRY: &str = "Landroid/os/ServiceManager;";
pub(super) const HOST: &str = "Lshiraz/runtime/ActivityRunner$HostContext;";
pub(super) const CONTEXT: &str = "Landroid/content/Context;";
const BINDER: &str = "Landroid/os/Binder;";
const NETSTATS: &str = "Landroid/app/usage/NetworkStatsManager;";

pub(super) fn registry(class: &mut SmaliClass) -> Result<()> {
    // Binder handles interface descriptor, ping and death notifications.
    // Unknown transactions still fail through Binder.onTransact.
    let mut field = field("window", BINDER, Modifier::Private);
    field.modifiers.extend([Modifier::Static, Modifier::Final]);
    class.fields.push(field);
    let window = || member(REGISTRY, "window", BINDER);
    let mut init = implementation(
        "<clinit>",
        "()V",
        3,
        vec![
            Op(NewInstance {
                dest: v(0),
                class: BINDER.into(),
            }),
            Op(InvokeDirect {
                registers: vec![v(0)],
                method: call(BINDER, "<init>", "()V"),
            }),
            Op(Const4 {
                dest: v(1),
                value: 0,
            }),
            Op(ConstString {
                dest: v(2),
                value: "android.view.IWindowManager".into(),
            }),
            virtual_call(
                BINDER,
                "attachInterface",
                "(Landroid/os/IInterface;Ljava/lang/String;)V",
                &[v(0), v(1), v(2)],
            ),
            Op(SPutObject {
                src: v(0),
                field: window(),
            }),
            Op(ReturnVoid),
        ],
    );
    init.modifiers = vec![Modifier::Static, Modifier::Constructor];
    init.constructor = true;
    class.methods.push(init);
    for method in ["checkService", "getService"] {
        replace(
            class,
            implementation(
                method,
                "(Ljava/lang/String;)Landroid/os/IBinder;",
                1,
                vec![
                    Op(ConstString {
                        dest: v(0),
                        value: "window".into(),
                    }),
                    virtual_call(
                        "Ljava/lang/String;",
                        "equals",
                        "(Ljava/lang/Object;)Z",
                        &[v(0), p(0)],
                    ),
                    Op(MoveResult { dest: v(0) }),
                    Op(IfEqz {
                        reg: v(0),
                        offset: label("absent"),
                    }),
                    Op(SGetObject {
                        dest: v(0),
                        field: window(),
                    }),
                    Op(ReturnObject { src: v(0) }),
                    SmaliOp::Label(label("absent")),
                    Op(Const4 {
                        dest: v(0),
                        value: 0,
                    }),
                    Op(ReturnObject { src: v(0) }),
                ],
            ),
        )?;
    }
    replace(
        class,
        implementation(
            "listServices",
            "()[Ljava/lang/String;",
            3,
            vec![
                Op(Const4 {
                    dest: v(0),
                    value: 1,
                }),
                Op(NewArray {
                    dest: v(0),
                    size_reg: v(0),
                    class: "[Ljava/lang/String;".into(),
                }),
                Op(Const4 {
                    dest: v(1),
                    value: 0,
                }),
                Op(ConstString {
                    dest: v(2),
                    value: "window".into(),
                }),
                Op(APutObject {
                    src: v(2),
                    array: v(0),
                    index: v(1),
                }),
                Op(ReturnObject { src: v(0) }),
            ],
        ),
    )
}

pub(super) fn context(class: &mut SmaliClass) -> Result<()> {
    let mut name = field(
        "NETWORK_STATS_SERVICE",
        "Ljava/lang/String;",
        Modifier::Public,
    );
    name.modifiers.extend([Modifier::Static, Modifier::Final]);
    name.initial_value = Some("\"netstats\"".into());
    class.fields.push(name);
    let m = method(
        class,
        "getSystemServiceName",
        "(Ljava/lang/Class;)Ljava/lang/String;",
    )?;
    m.locals = m.locals.max(1);
    m.ops.splice(
        0..0,
        [
            Op(ConstClass {
                dest: v(0),
                class: NETSTATS.into(),
            }),
            Op(IfNe {
                reg1: v(0),
                reg2: p(1),
                offset: label("next"),
            }),
            Op(ConstString {
                dest: v(0),
                value: "netstats".into(),
            }),
            Op(ReturnObject { src: v(0) }),
            SmaliOp::Label(label("next")),
        ],
    );
    Ok(())
}

pub(super) fn host(class: &mut SmaliClass) -> Result<()> {
    // A HostContext has a stable network statistics manager. Construct it
    // once so the type and string lookups share callback registrations.
    let mut stats = field("networkStats", NETSTATS, Modifier::Private);
    stats.modifiers.push(Modifier::Final);
    class.fields.push(stats);
    let instance = || member(HOST, "networkStats", NETSTATS);
    let init = class
        .methods
        .iter_mut()
        .find(|m| m.name == "<init>")
        .ok_or_else(|| dex_error("missing HostContext constructor"))?;
    let end = init
        .ops
        .iter()
        .position(|op| matches!(op, Op(ReturnVoid)))
        .ok_or_else(|| dex_error("missing HostContext initialization"))?;
    init.locals = init.locals.max(2);
    init.ops.splice(
        end..end,
        [
            Op(NewInstance {
                dest: v(0),
                class: NETSTATS.into(),
            }),
            Op(InvokeDirect {
                registers: vec![v(0)],
                method: call(NETSTATS, "<init>", "()V"),
            }),
            Op(MoveObjectFrom16 {
                dest: v(1),
                src: p(0),
            }),
            Op(IPutObject {
                src: v(0),
                object: v(1),
                field: instance(),
            }),
        ],
    );
    let m = method(
        class,
        "getSystemService",
        "(Ljava/lang/String;)Ljava/lang/Object;",
    )?;
    m.locals = m.locals.max(1);
    m.ops.splice(
        0..0,
        [
            Op(ConstString {
                dest: v(0),
                value: "netstats".into(),
            }),
            virtual_call(
                "Ljava/lang/String;",
                "equals",
                "(Ljava/lang/Object;)Z",
                &[v(0), p(1)],
            ),
            Op(MoveResult { dest: v(0) }),
            Op(IfEqz {
                reg: v(0),
                offset: label("next"),
            }),
            Op(IGetObject {
                dest: v(0),
                object: p(0),
                field: instance(),
            }),
            Op(ReturnObject { src: v(0) }),
            SmaliOp::Label(label("next")),
        ],
    );
    Ok(())
}

pub(super) const PACKAGES: &str = "Landroid/content/pm/PackageManager;";

pub(super) fn packages(class: &mut SmaliClass, gles_only: bool) -> Result<()> {
    if gles_only {
        // Match PackageManager's unavailable result even if the host GPU
        // supports Vulkan. A translated process needs the guest proxy too.
        replace(
            class,
            implementation(
                "getVulkanCapabilities",
                "()[I",
                2,
                vec![
                    Op(Const4 {
                        dest: v(0),
                        value: 0,
                    }),
                    Op(Const4 {
                        dest: v(1),
                        value: -1,
                    }),
                    Op(FilledNewArray {
                        registers: vec![v(0), v(1)],
                        class: "[I".into(),
                    }),
                    Op(MoveResultObject { dest: v(0) }),
                    Op(ReturnObject { src: v(0) }),
                ],
            ),
        )?;
    }
    // The launcher publishes a fixed package inventory for this process.
    // Android returns null when no installs, removals or updates have occurred
    // since the caller's sequence number.
    if !class.methods.iter().any(|m| m.name == "getChangedPackages") {
        class.methods.push(implementation(
            "getChangedPackages",
            "(I)Landroid/content/pm/ChangedPackages;",
            1,
            vec![
                Op(Const4 {
                    dest: v(0),
                    value: 0,
                }),
                Op(ReturnObject { src: v(0) }),
            ],
        ));
    }
    Ok(())
}
