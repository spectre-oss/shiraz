// SPDX-License-Identifier: GPL-3.0-only
//! Android initially blocks network loads when INTERNET was not requested.
//! A settings setter cannot override a missing app permission. The actual
//! request checks its context again and also requires online sandbox mode.
use super::*;

const DENIED: &str = "shirazNoInternetPermission";
const BLOCK: &str = "shirazBlockNetworkLoads";
const INIT: &str = "shirazConfigureNetwork";
const SIG: &str = "(Landroid/content/Context;)V";

pub(in super::super) fn attach() -> [SmaliOp; 2] {
    [
        Op(IGetObject {
            dest: v(0),
            object: p(0),
            field: member(VIEW, "settings", SETTINGS),
        }),
        virtual_call(SETTINGS, INIT, SIG, &[v(0), p(1)]),
    ]
}

pub(super) fn extend(class: &mut SmaliClass) -> Result<()> {
    class.fields.push(field(DENIED, "Z", Modifier::Private));
    let denied = || member(SETTINGS, DENIED, "Z");
    let block = || member(SETTINGS, BLOCK, "Z");
    let mut init = implementation(
        INIT,
        SIG,
        1,
        vec![
            literal(v(0), "android.permission.INTERNET"),
            virtual_call(
                "Landroid/content/Context;",
                "checkSelfPermission",
                "(Ljava/lang/String;)I",
                &[p(1), v(0)],
            ),
            Op(MoveResult { dest: v(0) }),
            Op(IfEqz {
                reg: v(0),
                offset: label("end"),
            }),
            Op(Const4 {
                dest: v(0),
                value: 1,
            }),
            Op(IPutBoolean {
                src: v(0),
                object: p(0),
                field: denied(),
            }),
            Op(IPutBoolean {
                src: v(0),
                object: p(0),
                field: block(),
            }),
            Label(label("end")),
            Op(ReturnVoid),
        ],
    );
    init.modifiers = vec![Modifier::Final];
    class.methods.push(init);
    let mut guard = vec![
        Op(IfNez {
            reg: p(1),
            offset: label("set"),
        }),
        Op(IGetBoolean {
            dest: v(0),
            object: p(0),
            field: denied(),
        }),
        Op(IfEqz {
            reg: v(0),
            offset: label("set"),
        }),
    ];
    guard.extend(exception(
        "Ljava/lang/SecurityException;",
        "WebView requires android.permission.INTERNET",
    ));
    guard.push(Label(label("set")));
    let setter = method(class, "setBlockNetworkLoads", "(Z)V")?;
    setter.locals = setter.locals.max(2);
    setter.ops.splice(0..0, guard);
    Ok(())
}
