// SPDX-License-Identifier: GPL-3.0-only
//! Present the explicitly configured Java proxy consistently to Android
//! clients. No network is created or marked validated by these accessors.
use super::dex::*;
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, SmaliClass,
    SmaliOp::{self, Op},
};

pub(super) const MANAGER: &str = "Landroid/net/ConnectivityManager;";
pub(super) const WIFI: &str = "Landroid/net/wifi/WifiInfo;";
const PROXY: &str = "Landroid/net/Proxy;";
const DEFAULT: &str = "()Landroid/net/ProxyInfo;";
const PROPERTIES: &str = "(Landroid/net/Network;)Landroid/net/LinkProperties;";

/// Generated code can refer to the erased TransportInfo return type. Reuse
/// WifiInfo's copy and identifier redaction rather than duplicating them.
pub(super) fn wifi(class: &mut SmaliClass) {
    let mut bridge = implementation(
        "makeCopy",
        "(J)Landroid/net/TransportInfo;",
        1,
        vec![
            virtual_call(
                WIFI,
                "makeCopy",
                "(J)Landroid/net/wifi/WifiInfo;",
                &[p(0), p(1), p(2)],
            ),
            Op(MoveResultObject { dest: v(0) }),
            Op(ReturnObject { src: v(0) }),
        ],
    );
    bridge
        .modifiers
        .extend([Modifier::Bridge, Modifier::Synthetic]);
    class.methods.push(bridge);
}

pub(super) fn extend(class: &mut SmaliClass) -> Result<()> {
    replace(
        class,
        implementation(
            "getDefaultProxy",
            DEFAULT,
            2,
            vec![
                Op(InvokeStatic {
                    registers: vec![],
                    method: call(PROXY, "getDefaultHost", "()Ljava/lang/String;"),
                }),
                Op(MoveResultObject { dest: v(0) }),
                Op(IfEqz {
                    reg: v(0),
                    offset: label("none"),
                }),
                Op(InvokeStatic {
                    registers: vec![],
                    method: call(PROXY, "getDefaultPort", "()I"),
                }),
                Op(MoveResult { dest: v(1) }),
                Op(IfLez {
                    reg: v(1),
                    offset: label("none"),
                }),
                Op(InvokeStatic {
                    registers: vec![v(0), v(1)],
                    method: call(
                        "Landroid/net/ProxyInfo;",
                        "buildDirectProxy",
                        "(Ljava/lang/String;I)Landroid/net/ProxyInfo;",
                    ),
                }),
                Op(MoveResultObject { dest: v(0) }),
                Op(ReturnObject { src: v(0) }),
                SmaliOp::Label(label("none")),
                Op(Const4 {
                    dest: v(0),
                    value: 0,
                }),
                Op(ReturnObject { src: v(0) }),
            ],
        ),
    )?;
    let original = method(class, "getLinkProperties", PROPERTIES)?;
    original.modifiers = vec![Modifier::Private];
    original.name = "shirazLinkProperties".into();
    class.methods.push(implementation(
        "getLinkProperties",
        PROPERTIES,
        2,
        vec![
            Op(InvokeDirect {
                registers: vec![p(0), p(1)],
                method: call(MANAGER, "shirazLinkProperties", PROPERTIES),
            }),
            Op(MoveResultObject { dest: v(0) }),
            Op(IfEqz {
                reg: v(0),
                offset: label("done"),
            }),
            virtual_call(MANAGER, "getDefaultProxy", DEFAULT, &[p(0)]),
            Op(MoveResultObject { dest: v(1) }),
            virtual_call(
                "Landroid/net/LinkProperties;",
                "setHttpProxy",
                "(Landroid/net/ProxyInfo;)V",
                &[v(0), v(1)],
            ),
            SmaliOp::Label(label("done")),
            Op(ReturnObject { src: v(0) }),
        ],
    ));
    Ok(())
}
