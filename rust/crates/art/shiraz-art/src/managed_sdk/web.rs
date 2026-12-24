// SPDX-License-Identifier: GPL-3.0-only
//! Additional APIs over the shared WebView. Keep the existing DOM, timers,
//! embedded data and file access checks in the framework. The class loader
//! is the framework's own; there is no installed Android WebView package.
mod clients;
mod history;
mod load;
mod settings;
mod url;
mod viewport;

use super::dex::*;
use crate::Result;
use shiraz_types::android::SdkLevel;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, SmaliClass, SmaliMethod,
    SmaliOp::{self, Label, Op},
};

pub(super) const VIEW: &str = "Landroid/webkit/WebView;";
pub(super) const SETTINGS: &str = "Landroid/webkit/WebSettings;";
const URL: &str = "Landroid/webkit/URLUtil;";
const CLIENT: &str = "Landroid/webkit/WebViewClient;";
const CHROME: &str = "Landroid/webkit/WebChromeClient;";
const PERMISSION: &str = "Landroid/webkit/PermissionRequest;";
const LOOPER: &str = "Landroid/os/Looper;";
const STRING: &str = "Ljava/lang/String;";
pub(super) const CLASSES: [&str; 6] = [VIEW, SETTINGS, URL, CLIENT, CHROME, PERMISSION];

pub(super) fn classes() -> [SmaliClass; 2] {
    load::classes()
}

pub(super) fn extend(class: &mut SmaliClass, owner: &str, sdk: SdkLevel) -> Result<()> {
    match owner {
        VIEW => {
            accessors(class, sdk)?;

            history::extend(class);
            viewport::extend(class);
            load::extend(class)?;
        }
        SETTINGS => settings::extend(class, sdk)?,
        URL => url::extend(class),
        CLIENT => clients::client(class),
        CHROME => clients::chrome(class)?,
        PERMISSION => string_constant(
            class,
            "RESOURCE_MIDI_SYSEX",
            "android.webkit.resource.MIDI_SYSEX",
        ),
        _ => unreachable!(),
    }
    Ok(())
}

// The shared framework supplies some setters without implementations.
// Install a matched pair even on platform levels that had only the setter.
fn install(class: &mut SmaliClass, m: SmaliMethod) -> Result<()> {
    if class
        .methods
        .iter()
        .any(|old| old.name == m.name && old.signature.to_jni() == m.signature.to_jni())
    {
        replace(class, m)
    } else {
        class.methods.push(m);
        Ok(())
    }
}

fn accessors(class: &mut SmaliClass, sdk: SdkLevel) -> Result<()> {
    constructors(class);
    let mut init = Vec::from(settings::permission::attach());
    init.extend(viewport::defaults());
    int_constants(
        class,
        &[
            ("RENDERER_PRIORITY_WAIVED", 0),
            ("RENDERER_PRIORITY_BOUND", 1),
            ("RENDERER_PRIORITY_IMPORTANT", 2),
        ],
    );
    for (name, value) in [
        ("SCHEME_GEO", "geo:0,0?q="),
        ("SCHEME_MAILTO", "mailto:"),
        ("SCHEME_TEL", "tel:"),
    ] {
        string_constant(class, name, value);
    }
    for (getter, name, ty) in [
        ("getWebChromeClient", "chrome", CHROME),
        ("getWebViewClient", "client", CLIENT),
        ("getOriginalUrl", "url", STRING),
    ] {
        let attr = || member(VIEW, name, ty);
        let mut ops = vec![Op(IGetObject {
            dest: v(0),
            object: p(0),
            field: attr(),
        })];
        if ty == CLIENT {
            ops.push(Op(IfNez {
                reg: v(0),
                offset: label("ready"),
            }));
            ops.extend(construct(v(0), CLIENT, "()V", &[]));
            ops.extend([
                Op(IPutObject {
                    src: v(0),
                    object: p(0),
                    field: attr(),
                }),
                Label(label("ready")),
            ]);
        }
        ops.push(Op(ReturnObject { src: v(0) }));
        class
            .methods
            .push(implementation(getter, &format!("(){ty}"), 1, ops));
    }
    class.methods.push(static_method(
        "getCurrentWebViewPackage",
        "()Landroid/content/pm/PackageInfo;",
        1,
        vec![
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            Op(ReturnObject { src: v(0) }),
        ],
    ));
    if sdk.level() >= 28 {
        class.methods.push(static_method(
            "getWebViewClassLoader",
            "()Ljava/lang/ClassLoader;",
            1,
            vec![
                Op(ConstClass {
                    dest: v(0),
                    class: VIEW.into(),
                }),
                virtual_call(
                    "Ljava/lang/Class;",
                    "getClassLoader",
                    "()Ljava/lang/ClassLoader;",
                    &[v(0)],
                ),
                Op(MoveResultObject { dest: v(0) }),
                Op(ReturnObject { src: v(0) }),
            ],
        ));
        // Capture the owner at construction, not the thread calling the getter.
        let name = "shirazOwner";
        let owner = || member(VIEW, name, LOOPER);
        class.fields.push(field(name, LOOPER, Modifier::Private));
        init.extend([
            static_call(LOOPER, "myLooper", "()Landroid/os/Looper;", &[]),
            Op(MoveResultObject { dest: v(0) }),
            Op(IPutObject {
                src: v(0),
                object: p(0),
                field: owner(),
            }),
        ]);
        class.methods.push(implementation(
            "getWebViewLooper",
            "()Landroid/os/Looper;",
            1,
            vec![
                Op(IGetObject {
                    dest: v(0),
                    object: p(0),
                    field: owner(),
                }),
                Op(ReturnObject { src: v(0) }),
            ],
        ));
    }
    let ctor = method(
        class,
        "<init>",
        "(Landroid/content/Context;Landroid/util/AttributeSet;I)V",
    )?;
    let at = ctor
        .ops
        .iter()
        .rposition(|op| matches!(op, Op(ReturnVoid)))
        .ok_or_else(|| super::dex_error("missing WebView constructor return"))?;
    ctor.locals = ctor.locals.max(1);
    ctor.ops.splice(at..at, init);
    Ok(())
}

fn constructors(class: &mut SmaliClass) {
    const BASE: &str = "(Landroid/content/Context;Landroid/util/AttributeSet;I)V";
    for (sig, private) in [
        (
            "(Landroid/content/Context;Landroid/util/AttributeSet;II)V",
            false,
        ),
        (
            "(Landroid/content/Context;Landroid/util/AttributeSet;IZ)V",
            true,
        ),
    ] {
        let mut ops = vec![Op(InvokeDirect {
            registers: vec![p(0), p(1), p(2), p(3)],
            method: call(VIEW, "<init>", BASE),
        })];
        if private {
            // The deprecated constructor cannot enable a private browser.
            ops.push(Op(IfEqz {
                reg: p(4),
                offset: label("end"),
            }));
            ops.extend(exception(
                "Ljava/lang/IllegalArgumentException;",
                "Private browsing is not supported",
            ));
            ops.push(Label(label("end")));
        }
        ops.push(Op(ReturnVoid));
        let mut init = implementation("<init>", sig, 2, ops);
        init.modifiers.push(Modifier::Constructor);
        class.methods.push(init);
    }
    class.methods.push(implementation(
        "isPrivateBrowsingEnabled",
        "()Z",
        1,
        vec![
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            Op(Return { src: v(0) }),
        ],
    ));
}
