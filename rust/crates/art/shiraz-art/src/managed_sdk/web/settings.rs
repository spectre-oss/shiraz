// SPDX-License-Identifier: GPL-3.0-only
//! Preferences belong to one WebSettings object. Retaining a preference
//! cannot grant a sandbox capability, expose local files, or enable an
//! unavailable browser feature. Keep the existing TextSize and TextZoom
//! methods on the same field.
pub(super) mod permission;
use super::*;

pub(super) fn extend(class: &mut SmaliClass, sdk: SdkLevel) -> Result<()> {
    int_constants(
        class,
        &[
            ("MENU_ITEM_NONE", 0),
            ("MENU_ITEM_SHARE", 1),
            ("MENU_ITEM_WEB_SEARCH", 2),
            ("MENU_ITEM_PROCESS_TEXT", 4),
        ],
    );
    if sdk.level() >= 29 {
        int_constants(
            class,
            &[
                ("FORCE_DARK_OFF", 0),
                ("FORCE_DARK_AUTO", 1),
                ("FORCE_DARK_ON", 2),
            ],
        );
    }
    let mut defaults = Vec::new();
    for pref in [
        "AllowFileAccessFromFileURLs",
        "AllowUniversalAccessFromFileURLs",
        "JavaScriptCanOpenWindowsAutomatically",
        "SupportMultipleWindows",
        "DatabaseEnabled",
        "LoadsImagesAutomatically",
        "BlockNetworkImage",
        "BlockNetworkLoads",
        "OffscreenPreRaster",
    ] {
        boolean(class, pref, &mut defaults)?;
    }
    if sdk.level() >= 33 {
        boolean(class, "AlgorithmicDarkeningAllowed", &mut defaults)?;
    }
    for (name, default) in [
        ("DefaultFontSize", 16),
        ("DefaultFixedFontSize", 13),
        ("MinimumFontSize", 8),
        ("MinimumLogicalFontSize", 8),
        ("DisabledActionModeMenuItems", 0),
        ("TextZoom", 100),
    ] {
        integer(class, name, default, &mut defaults)?;
    }
    if sdk.level() >= 29 {
        integer(class, "ForceDark", 1, &mut defaults)?;
    }
    for (name, default) in [
        ("StandardFontFamily", "sans-serif"),
        ("SansSerifFontFamily", "sans-serif"),
        ("SerifFontFamily", "serif"),
        ("FixedFontFamily", "monospace"),
        ("CursiveFontFamily", "cursive"),
        ("FantasyFontFamily", "fantasy"),
        ("DefaultTextEncodingName", "UTF-8"),
    ] {
        string(class, name, default, &mut defaults)?;
    }
    // AppCache has been retired even on platforms exposing the legacy
    // setters. No directory is created, and no caller path is accessed.
    if sdk.level() < 33 {
        for (name, sig) in [
            ("setAppCacheEnabled", "(Z)V"),
            ("setAppCachePath", "(Ljava/lang/String;)V"),
            ("setAppCacheMaxSize", "(J)V"),
        ] {
            install(class, implementation(name, sig, 0, vec![Op(ReturnVoid)]))?;
        }
    }
    permission::extend(class)?;
    let ctor = method(class, "<init>", "()V")?;
    ctor.locals = ctor.locals.max(1);
    let at = ctor
        .ops
        .iter()
        .rposition(|op| matches!(op, Op(ReturnVoid)))
        .ok_or_else(|| super::super::dex_error("missing WebSettings constructor return"))?;
    ctor.ops.splice(at..at, defaults);
    Ok(())
}

fn boolean(class: &mut SmaliClass, name: &str, defaults: &mut Vec<SmaliOp>) -> Result<()> {
    let get = match name {
        "SupportMultipleWindows" => "supportMultipleWindows".into(),
        "AlgorithmicDarkeningAllowed" => "isAlgorithmicDarkeningAllowed".into(),
        _ => format!("get{name}"),
    };
    let slot = format!("shiraz{name}");
    let attr = || member(SETTINGS, &slot, "Z");
    class.fields.push(field(&slot, "Z", Modifier::Private));
    if name == "LoadsImagesAutomatically" {
        defaults.extend([
            Op(Const4 {
                dest: v(0),
                value: 1,
            }),
            Op(IPutBoolean {
                src: v(0),
                object: p(0),
                field: attr(),
            }),
        ]);
    }
    install(
        class,
        implementation(
            &get,
            "()Z",
            1,
            vec![
                Op(IGetBoolean {
                    dest: v(0),
                    object: p(0),
                    field: attr(),
                }),
                Op(Return { src: v(0) }),
            ],
        ),
    )?;
    install(
        class,
        implementation(
            &format!("set{name}"),
            "(Z)V",
            0,
            vec![
                Op(IPutBoolean {
                    src: p(1),
                    object: p(0),
                    field: attr(),
                }),
                Op(ReturnVoid),
            ],
        ),
    )
}

fn integer(
    class: &mut SmaliClass,
    name: &str,
    default: i16,
    defaults: &mut Vec<SmaliOp>,
) -> Result<()> {
    let slot = if name == "TextZoom" {
        "textZoom".into()
    } else {
        format!("shiraz{name}")
    };
    let attr = || member(SETTINGS, &slot, "I");
    if name != "TextZoom" {
        class.fields.push(field(&slot, "I", Modifier::Private));
        defaults.extend([
            Op(Const16 {
                dest: v(0),
                value: default,
            }),
            Op(IPut {
                src: v(0),
                object: p(0),
                field: attr(),
            }),
        ]);
    }
    install(
        class,
        implementation(
            &format!("get{name}"),
            "()I",
            1,
            vec![
                Op(IGet {
                    dest: v(0),
                    object: p(0),
                    field: attr(),
                }),
                Op(Return { src: v(0) }),
            ],
        ),
    )?;
    let mut ops = Vec::new();
    if name.ends_with("FontSize") {
        for (bound, limit) in [("max", 1), ("min", 72)] {
            ops.extend([
                Op(Const16 {
                    dest: v(0),
                    value: limit,
                }),
                static_call("Ljava/lang/Math;", bound, "(II)I", &[p(1), v(0)]),
                Op(MoveResult { dest: p(1) }),
            ]);
        }
    }
    ops.extend([
        Op(IPut {
            src: p(1),
            object: p(0),
            field: attr(),
        }),
        Op(ReturnVoid),
    ]);
    install(class, implementation(&format!("set{name}"), "(I)V", 1, ops))
}

fn string(
    class: &mut SmaliClass,
    name: &str,
    default: &str,
    defaults: &mut Vec<SmaliOp>,
) -> Result<()> {
    let slot = format!("shiraz{name}");
    let attr = || member(SETTINGS, &slot, STRING);
    class.fields.push(field(&slot, STRING, Modifier::Private));
    defaults.extend([
        literal(v(0), default),
        Op(IPutObject {
            src: v(0),
            object: p(0),
            field: attr(),
        }),
    ]);
    install(
        class,
        implementation(
            &format!("get{name}"),
            "()Ljava/lang/String;",
            1,
            vec![
                Op(IGetObject {
                    dest: v(0),
                    object: p(0),
                    field: attr(),
                }),
                Op(ReturnObject { src: v(0) }),
            ],
        ),
    )?;
    install(
        class,
        implementation(
            &format!("set{name}"),
            "(Ljava/lang/String;)V",
            0,
            vec![
                Op(IfEqz {
                    reg: p(1),
                    offset: label("skip"),
                }),
                Op(IPutObject {
                    src: p(1),
                    object: p(0),
                    field: attr(),
                }),
                Label(label("skip")),
                Op(ReturnVoid),
            ],
        ),
    )
}
