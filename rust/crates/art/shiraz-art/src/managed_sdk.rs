// SPDX-License-Identifier: GPL-3.0-only
//! Build a small class path overlay for the requested SDK. Only the trusted
//! Shiraz framework and ART runtime are read. Input JARs and APKs are immutable.
#![forbid(unsafe_code)]

mod application;
mod assets;
mod audio;
mod back;
mod bundle;
mod ca_store;
mod configuration;
mod connectivity;
mod constants;
mod cursor;
mod desktop;
mod dex;
mod dialog;
mod display;
mod egl;
mod graphics;
mod host;
mod icons;
mod icu;
mod insets;
mod layers;
mod looper;
mod network_check;
mod parcel;
mod patterns;
mod properties;
mod resources;
mod services;
mod shutdown;
#[cfg(test)]
mod tests;
mod text;
mod uri;
mod vibrator;
mod web;
mod worker;
mod xml;

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use sha2::{Digest, Sha256};
use shiraz_platform::lock::atomic_write_file;
use shiraz_types::android::SdkLevel;
use smali::dex::{DexFile, builder::build_dex_file_bytes};
use smali::smali_ops::{DexOp, v};
use smali::types::{Modifier, SmaliClass, SmaliOp::Op};

use crate::{ArtError, Result};
pub(crate) use icu::stage_boot;

const VERSION: &str = "Landroid/os/Build$VERSION;";
const CONFIG: &str = "Landroid/content/res/Configuration;";
const DISPLAY: &str = "Landroid/view/Display;";
const BATTERY: &str = "Landroid/os/BatteryManager;";
const DEBUG: &str = "Landroid/os/Debug;";
const VIEW_CONFIG: &str = "Landroid/view/ViewConfiguration;";
const VIEW: &str = "Landroid/view/View;";
const WINDOW: &str = "Landroid/view/Window;";

pub(crate) fn selected(env: &BTreeMap<String, String>) -> Result<SdkLevel> {
    env.get(SdkLevel::ENV)
        .map(|raw| {
            raw.parse()
                .map_err(|e: &str| ArtError::Format(e.to_owned()))
        })
        .transpose()
        .map(Option::unwrap_or_default)
}

pub(crate) fn stage(work: &Path, sdk: SdkLevel, framework: &Path) -> Result<PathBuf> {
    stage_for_launch(work, sdk, framework, None, None)
}

// The daemon builds the same default overlay for the compiler, the standby
// VM and subsequent cold launches. Keep one verified result per daemon, keyed
// by the actual framework DEX. Never cache per-launch network probes.
struct DefaultOverlay {
    framework_hash: [u8; 32],
    dex: Arc<[u8]>,
}

fn default_overlay(framework: &[u8]) -> Result<Arc<[u8]>> {
    static CACHE: Mutex<Option<DefaultOverlay>> = Mutex::new(None);
    let framework_hash = Sha256::digest(framework).into();
    let mut cached = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(entry) = cached.as_ref()
        && entry.framework_hash == framework_hash
    {
        return Ok(Arc::clone(&entry.dex));
    }
    let dex: Arc<[u8]> = build(framework, SdkLevel::default(), false, None)?.into();
    *cached = Some(DefaultOverlay {
        framework_hash,
        dex: Arc::clone(&dex),
    });
    Ok(dex)
}

/// Build an immutable default framework for AOT and packaged launchers.
/// ART verifies the classes in a DEX against its predecessors. The SDK
/// overrides have to win class lookup but also need the rest of the framework
/// to resolve their supertypes. Put both DEX files in one compilation unit.
/// Never rewrite the installed framework or any APK.
pub fn bundle_framework(framework: &Path) -> Result<Vec<u8>> {
    use std::io::{Cursor, Write};
    const LIMIT: u64 = 64 * 1024 * 1024;
    let mut source = zip::ZipArchive::new(BufReader::new(File::open(framework)?))?;
    let dex = read_classes(&mut source)?;
    let overlay = default_overlay(&dex)?;
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .last_modified_time(zip::DateTime::default())
        .with_alignment(4);
    let mut out = zip::ZipWriter::new(Cursor::new(Vec::new()));
    out.start_file("classes.dex", options)?;
    out.write_all(&overlay)?;
    out.start_file("classes2.dex", options)?;
    out.write_all(&dex)?;
    // Preserve class path resources, including the built-in map. Only the
    // trusted, single-DEX Shiraz framework is an input to this routine.
    let mut remaining = LIMIT;
    for i in 0..source.len() {
        let entry = source.by_index(i)?;
        if entry.is_dir() || entry.name() == "classes.dex" {
            continue;
        }
        if entry.name() == "META-INF/shiraz-sdk.properties" {
            return Err(ArtError::Format(
                "Framework already has a managed SDK".into(),
            ));
        }
        if entry.name().starts_with("classes") && entry.name().ends_with(".dex") {
            return Err(ArtError::Format(
                "Unexpected secondary framework DEX".into(),
            ));
        }
        out.start_file(entry.name(), options)?;
        let copied = std::io::copy(&mut entry.take(remaining + 1), &mut out)?;
        remaining = remaining
            .checked_sub(copied)
            .ok_or_else(|| ArtError::Format("Framework resources exceed 64 MiB".into()))?;
    }
    // Distros that re-use this archive with the native CLI can recover the
    // unmodified source DEX for their own selectable SDK and AOT cache.
    out.start_file("META-INF/shiraz-sdk.properties", options)?;
    writeln!(
        out,
        "sdk={}\nsource=classes2.dex\nsha256={:x}",
        SdkLevel::default(),
        Sha256::digest(&dex)
    )?;
    Ok(out.finish()?.into_inner())
}

/// Select only the cache entry verified for this framework, boot image and ISA.
/// Non-default and per-launch SDK variants still use the separate overlay.
pub(crate) fn compiled_framework(
    cache: &Path,
    isa: &str,
    root: &Path,
    host: &Path,
    sdk: SdkLevel,
) -> Option<PathBuf> {
    let path = cache.join("stage").join(shiraz_aot::sdk_overlay_name());
    if sdk == SdkLevel::default()
        && std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file())
        && shiraz_aot::framework_aot_ready_for_isa(cache, root, host, isa)
    {
        Some(path)
    } else {
        None
    }
}

/// Stage the default SDK and framework before fingerprinting and compiling.
pub fn prepare_aot_sdk(cache: &Path, root: &Path) -> Result<()> {
    let framework = root.join("build/shiraz-framework.jar");
    let bundle = bundle_framework(&framework)?;
    let _lock = shiraz_aot::acquire_aot_lock(cache)?;
    let stage = cache.join("stage");
    std::fs::create_dir_all(&stage)?;
    let path = stage.join(shiraz_aot::sdk_overlay_name());
    if std::fs::symlink_metadata(&path)
        .is_ok_and(|meta| meta.is_file() && meta.len() == bundle.len() as u64)
        && std::fs::read(&path).is_ok_and(|b| b == bundle)
    {
        return Ok(());
    }
    atomic_write_file(&path, &bundle, 0o400, false)?;
    Ok(())
}

pub(crate) fn stage_for_launch(
    work: &Path,
    sdk: SdkLevel,
    framework: &Path,
    bridge: Option<&crate::digitalis::Digitalis>,
    check_origin: Option<&str>,
) -> Result<PathBuf> {
    let bytes = read_jar(framework)?;
    let gles_only = bridge.is_some_and(|bridge| !bridge.vulkan);
    let overlay = if sdk == SdkLevel::default() && !gles_only && check_origin.is_none() {
        default_overlay(&bytes)?
    } else {
        build(&bytes, sdk, gles_only, check_origin)?.into()
    };
    let suffix = if gles_only { "-gles" } else { "" };
    let probe = if check_origin.is_some() { "-check" } else { "" };
    let path = work.join(format!("sdk-{sdk}{suffix}{probe}.dex"));
    atomic_write_file(&path, &overlay, 0o400, false)?;
    Ok(path)
}

fn read_jar(framework: &Path) -> Result<Vec<u8>> {
    let mut jar = zip::ZipArchive::new(BufReader::new(File::open(framework)?))?;
    read_classes(&mut jar)
}

fn read_classes(jar: &mut zip::ZipArchive<BufReader<File>>) -> Result<Vec<u8>> {
    const LIMIT: u64 = 64 * 1024 * 1024;
    let entry = jar.by_name("classes.dex")?;
    let mut bytes = Vec::new();
    entry.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(ArtError::Format("Framework DEX exceeds 64 MiB".into()));
    }
    Ok(bytes)
}

fn select_classes(bytes: &[u8], wanted: &[&str]) -> Result<Vec<SmaliClass>> {
    let mut dex = DexFile::from_bytes(bytes).map_err(dex_error)?;
    dex.class_defs.retain(|class| {
        dex.types
            .get(class.class_idx)
            .and_then(|index| dex.strings.get(*index))
            .and_then(|s| s.to_string().ok())
            .is_some_and(|s| wanted.contains(&s.as_str()))
    });
    dex.to_smali().map_err(dex_error)
}

fn dex_error(e: impl std::fmt::Display) -> ArtError {
    ArtError::Format(format!("Cannot build Shiraz SDK classes: {e}"))
}

fn build(
    bytes: &[u8],
    sdk: SdkLevel,
    gles_only: bool,
    check_origin: Option<&str>,
) -> Result<Vec<u8>> {
    let mut wanted = vec![
        VERSION,
        assets::ASSET,
        assets::INPUT,
        text::SPAN,
        CONFIG,
        configuration::locales::LIST,
        properties::ENVIRONMENT,
        patterns::PATTERNS,
        patterns::LINKIFY,
        BATTERY,
        vibrator::VIBRATOR,
        DEBUG,
        WINDOW,
        back::DIALOG,
        DISPLAY,
        display::MODE,
        display::HDR,
        looper::LOOPER,
        worker::WORKER,
        ca_store::PROVIDER,
        parcel::PARCEL,
        bundle::BUNDLE,
        bundle::BASE,
        parcel::persistable::PERSISTABLE,
        parcel::persistable::CREATOR,
        layers::DRAWABLE,
        layers::LAYER,
        resources::RESOURCES,
        services::REGISTRY,
        services::queries::PERMISSION,
        connectivity::MANAGER,
        services::PACKAGES,
        configuration::WRAPPER,
        services::HOST,
        services::CONTEXT,
        uri::BUILDER,
        uri::CONTENT,
        xml::READER,
        cursor::MATRIX,
        cursor::SQLITE,
    ];
    wanted.extend(audio::CLASSES);
    wanted.extend(egl::CLASSES);
    wanted.extend(graphics::CLASSES);
    wanted.extend(web::CLASSES);
    wanted.extend(parcel::geometry::CLASSES);
    wanted.extend([desktop::ORIENTATION, desktop::SERVICES]);
    if sdk.level() >= 28 {
        wanted.push(VIEW_CONFIG);
        wanted.push(text::TEXT);
    }
    if sdk.level() >= 29 {
        wanted.extend([application::INFO, application::PACKAGES, assets::RESOLVER]);
    }
    if sdk.level() >= 30 {
        wanted.push(VIEW);
    }
    if sdk.level() >= 31 {
        wanted.extend([properties::BUILD, connectivity::WIFI]);
    }
    if sdk.level() >= 33 {
        wanted.push(back::ACTIVITY);
    }
    if check_origin.is_some() {
        wanted.push(network_check::CAPS);
    }
    // Some packaging targets carry a reduced set of framework classes.
    // Extend public fields only for classes present in this runtime.
    let mut selected = wanted.clone();
    constants::include(&mut selected, sdk);
    let mut classes = select_classes(bytes, &selected)?;
    for name in wanted {
        let class = classes
            .iter_mut()
            .find(|c| c.name.as_jni_type() == name)
            .ok_or_else(|| dex_error(format!("missing {name} in the framework")))?;
        match name {
            VERSION => build_version(class, sdk)?,
            assets::ASSET => assets::extend(class)?,
            assets::INPUT => assets::input(class)?,
            assets::RESOLVER => assets::resolver(class),
            text::SPAN => text::span(class)?,
            name if web::CLASSES.contains(&name) => web::extend(class, name, sdk)?,
            application::INFO | application::PACKAGES => application::extend(class, sdk)?,
            ca_store::PROVIDER => ca_store::provider(class)?,
            parcel::PARCEL => parcel::extend(class, sdk)?,
            bundle::BUNDLE => bundle::extend(class),
            bundle::BASE => bundle::access::base(class),
            parcel::persistable::PERSISTABLE => {
                parcel::persistable::bundle(class)?;
                if sdk.level() >= 30 {
                    bundle::stream::extend(class);
                }
            }
            parcel::persistable::CREATOR => parcel::persistable::creator(class)?,
            name if parcel::geometry::CLASSES.contains(&name) => parcel::geometry::extend(class)?,
            layers::DRAWABLE | layers::LAYER => layers::extend(class, name)?,
            resources::RESOURCES => resources::text(class)?,
            DISPLAY => display::surface(class, sdk),
            display::MODE | display::HDR => display::value(class, name, sdk)?,
            name if egl::CLASSES.contains(&name) => egl::extend(class, name)?,
            name if graphics::CLASSES.contains(&name) => graphics::extend(class, name, sdk),
            VIEW_CONFIG => host::gesture_thresholds(class, sdk),
            BATTERY => host::battery(class)?,
            vibrator::VIBRATOR => vibrator::extend(class, sdk),
            network_check::CAPS => network_check::capabilities(class)?,
            looper::LOOPER => {
                if let Some(origin) = check_origin {
                    network_check::before_main_loop(class, origin)?;
                }
                looper::extend(class)?;
                worker::looper(class)?;
            }
            worker::WORKER => worker::extend(class)?,
            xml::READER => xml::extend(class)?,
            services::REGISTRY => services::registry(class)?,
            services::queries::PERMISSION => services::queries::metadata(class, sdk),
            connectivity::MANAGER => connectivity::extend(class)?,
            connectivity::WIFI => connectivity::wifi(class),
            properties::BUILD => properties::build(class),
            properties::ENVIRONMENT => properties::storage(class, sdk),
            patterns::PATTERNS => patterns::extend(class)?,
            patterns::LINKIFY => patterns::linkify(class)?,
            uri::BUILDER => uri::extend(class)?,
            uri::CONTENT => uri::content(class, sdk)?,
            audio::ATTR | audio::CREATOR | audio::BUILDER | audio::SPATIALIZER => {
                audio::extend(class, name)?;
            }
            text::TEXT => text::extend(class)?,
            services::PACKAGES => {
                services::packages(class, gles_only)?;
                services::queries::extend(class, sdk);
                icons::extend(class);
            }
            configuration::WRAPPER => configuration::theme(class)?,
            services::HOST => services::host(class)?,
            services::CONTEXT => services::context(class)?,
            DEBUG => host::debug(class),
            desktop::ORIENTATION => desktop::orientation(class)?,
            desktop::SERVICES => desktop::services(class)?,
            cursor::MATRIX | cursor::SQLITE => cursor::extend(class),
            CONFIG => configuration::extend(class, sdk)?,
            configuration::locales::LIST => configuration::locales::extend(class, sdk),
            back::ACTIVITY => back::owner(class, name)?,
            back::DIALOG => {
                dialog::extend(class, sdk)?;
                if sdk.level() >= 33 {
                    back::owner(class, name)?;
                }
            }
            VIEW => {
                insets::view(class)?;
                if sdk.level() >= 33 {
                    back::view(class)?;
                }
            }
            WINDOW => {
                insets::attributes(class)?;
                if sdk.level() >= 33 {
                    back::window(class)?;
                }
                if sdk.level() >= 30 {
                    insets::window(class)?;
                }
            }
            _ => unreachable!(),
        }
    }
    if sdk.level() >= 30 {
        classes.push(insets::controller());
        classes.push(bundle::stream::output());
    }
    constants::extend(&mut classes, sdk);
    classes.push(parcel::strings::creator());
    classes.extend(display::creators());
    classes.extend(web::classes());
    classes.extend(resources::identifiers::classes(sdk));
    classes.push(assets::factory());
    classes.extend(patterns::classes());
    classes.extend([worker::exit_type(), shutdown::task(), ca_store::store()]);
    build_dex_file_bytes(&classes).map_err(dex_error)
}

fn build_version(class: &mut SmaliClass, sdk: SdkLevel) -> Result<()> {
    // Preserve the framework's runtime version, security patch, and class
    // metadata. Only the API level and release are selected by the launcher.
    let api = dex::method(class, "profileApi", "()I")?;
    api.locals = 1;
    api.registers = None;
    api.ops = vec![
        Op(DexOp::Const16 {
            dest: v(0),
            value: sdk.level() as i16,
        }),
        Op(DexOp::Return { src: v(0) }),
    ];
    let init = dex::method(class, "<clinit>", "()V")?;
    let (index, dest) = init
        .ops
        .iter()
        .enumerate()
        .find_map(|(i, op)| match op {
            Op(DexOp::SPutObject { src, field })
                if field.class == VERSION && field.name == "RELEASE" =>
            {
                Some((i, src.clone()))
            }
            _ => None,
        })
        .ok_or_else(|| dex_error("missing Build.VERSION.RELEASE initializer"))?;
    init.ops.insert(
        index,
        Op(DexOp::ConstString {
            dest,
            value: sdk.release().to_owned(),
        }),
    );
    for (name, descriptor, value) in [
        ("DEVICE_INITIAL_SDK_INT", "I", sdk.to_string()),
        ("RESOURCES_SDK_INT", "I", sdk.to_string()),
        // Android reports zero on devices with no certified media class.
        ("MEDIA_PERFORMANCE_CLASS", "I", "0".into()),
        (
            "RELEASE_OR_CODENAME",
            "Ljava/lang/String;",
            format!("\"{}\"", sdk.release()),
        ),
        (
            "RELEASE_OR_PREVIEW_DISPLAY",
            "Ljava/lang/String;",
            format!("\"{}\"", sdk.release()),
        ),
    ] {
        if !class.fields.iter().any(|f| f.name == name) {
            let mut field = dex::field(name, descriptor, Modifier::Public);
            field.modifiers.extend([Modifier::Static, Modifier::Final]);
            field.initial_value = Some(value);
            class.fields.push(field);
        }
    }
    Ok(())
}
