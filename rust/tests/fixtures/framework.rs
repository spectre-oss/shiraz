// SPDX-License-Identifier: GPL-3.0-only
//! A small, valid runtime input for the mock dalvikvm processes. Keep the
//! framework reader and SDK class generation active even without an ART tree.
use smali::{dex::builder::build_dex_file_bytes, types::SmaliClass};
use std::io::Write;
use std::path::Path;

pub fn write(root: &Path) {
    let mut classes = Vec::new();
    for (name, methods) in [
        (
            "android/os/Build$VERSION",
            "static profileApi()I static <clinit>()V",
        ),
        ("android/os/BatteryManager", "isCharging()Z"),
        (
            "android/webkit/WebView",
            concat!(
                "<init>(Landroid/content/Context;Landroid/util/AttributeSet;I)V ",
                "destroy()V stopLoading()V loadUrl(Ljava/lang/String;)V ",
                "loadUrl(Ljava/lang/String;Ljava/util/Map;)V ",
                "loadDocumentInternal(Ljava/lang/String;Ljava/lang/String;ZZ)V"
            ),
        ),
        ("android/webkit/WebSettings", "<init>()V"),
        ("android/webkit/URLUtil", ""),
        ("android/webkit/WebViewClient", ""),
        (
            "android/webkit/WebChromeClient",
            "onConsoleMessage(Landroid/webkit/ConsoleMessage;)Z",
        ),
        ("android/webkit/PermissionRequest", ""),
        ("android/os/Build", ""),
        ("android/os/Environment", ""),
        ("android/os/LocaleList", ""),
        ("android/content/pm/PermissionInfo", ""),
        ("android/net/wifi/WifiInfo", ""),
        ("android/util/Patterns", "static <clinit>()V"),
        ("android/text/util/Linkify", "static <clinit>()V"),
        ("android/os/Bundle", ""),
        ("android/os/BaseBundle", ""),
        (
            "android/os/PersistableBundle",
            "writeToParcel(Landroid/os/Parcel;I)V",
        ),
        (
            "android/os/PersistableBundle$1",
            "createFromParcel(Landroid/os/Parcel;)Landroid/os/PersistableBundle;",
        ),
        (
            "android/graphics/PointF",
            "writeToParcel(Landroid/os/Parcel;I)V readFromParcel(Landroid/os/Parcel;)V",
        ),
        (
            "android/graphics/PointF$1",
            "createFromParcel(Landroid/os/Parcel;)Landroid/graphics/PointF;",
        ),
        (
            "android/graphics/Rect",
            "writeToParcel(Landroid/os/Parcel;I)V readFromParcel(Landroid/os/Parcel;)V",
        ),
        (
            "android/graphics/Rect$1",
            "createFromParcel(Landroid/os/Parcel;)Landroid/graphics/Rect;",
        ),
        (
            "android/graphics/RectF",
            "writeToParcel(Landroid/os/Parcel;I)V readFromParcel(Landroid/os/Parcel;)V",
        ),
        (
            "android/graphics/RectF$1",
            "createFromParcel(Landroid/os/Parcel;)Landroid/graphics/RectF;",
        ),
        ("android/graphics/drawable/LayerDrawable$Layer", "<init>()V"),
        (
            "android/graphics/drawable/LayerDrawable",
            concat!(
                "findIndexByLayerId(I)I findDrawableByLayerId(I)Landroid/graphics/drawable/Drawable; ",
                "getPadding(Landroid/graphics/Rect;)Z"
            ),
        ),
        (
            "android/content/ContentUris",
            "static withAppendedId(Landroid/net/Uri;J)Landroid/net/Uri;",
        ),
        (
            "android/media/AudioAttributes",
            "equals(Ljava/lang/Object;)Z hashCode()I writeToParcel(Landroid/os/Parcel;I)V",
        ),
        (
            "android/media/AudioAttributes$Builder",
            concat!(
                "setSpatializationBehavior(I)Landroid/media/AudioAttributes$Builder; ",
                "setAllowedCapturePolicy(I)Landroid/media/AudioAttributes$Builder;"
            ),
        ),
        (
            "android/media/AudioAttributes$1",
            "createFromParcel(Landroid/os/Parcel;)Landroid/media/AudioAttributes;",
        ),
        (
            "android/media/Spatializer",
            concat!(
                "addOnSpatializerStateChangedListener(Ljava/util/concurrent/Executor;Landroid/media/Spatializer$OnSpatializerStateChangedListener;)V ",
                "removeOnSpatializerStateChangedListener(Landroid/media/Spatializer$OnSpatializerStateChangedListener;)V ",
                "addOnHeadTrackerAvailableListener(Ljava/util/concurrent/Executor;Landroid/media/Spatializer$OnHeadTrackerAvailableListener;)V ",
                "removeOnHeadTrackerAvailableListener(Landroid/media/Spatializer$OnHeadTrackerAvailableListener;)V"
            ),
        ),
        (
            "android/os/ServiceManager",
            concat!(
                "static getService(Ljava/lang/String;)Landroid/os/IBinder; ",
                "static checkService(Ljava/lang/String;)Landroid/os/IBinder; ",
                "static listServices()[Ljava/lang/String;"
            ),
        ),
        (
            "shiraz/runtime/ActivityRunner$HostContext",
            "<init>()V getSystemService(Ljava/lang/String;)Ljava/lang/Object;",
        ),
        (
            "android/content/Context",
            "getSystemServiceName(Ljava/lang/Class;)Ljava/lang/String;",
        ),
        (
            "android/view/ContextThemeWrapper",
            "<init>(Landroid/content/Context;Landroid/content/res/Resources$Theme;)V",
        ),
        (
            "android/content/pm/PackageManager",
            "static getVulkanCapabilities()[I",
        ),
        (
            "android/net/ConnectivityManager",
            concat!(
                "getDefaultProxy()Landroid/net/ProxyInfo; ",
                "getLinkProperties(Landroid/net/Network;)Landroid/net/LinkProperties;"
            ),
        ),
        ("android/widget/TextView", "ensure(I)V"),
        (
            "android/net/Uri$Builder",
            "<init>()V clearQuery()Landroid/net/Uri$Builder;",
        ),
        ("android/os/Debug", ""),
        (
            "android/net/NetworkCapabilities",
            "static shirazHost(I)Landroid/net/NetworkCapabilities;",
        ),
        (
            "android/app/Dialog",
            "onKeyUp(ILandroid/view/KeyEvent;)Z onCreatePanelMenu(ILandroid/view/Menu;)Z onPreparePanel(ILandroid/view/View;Landroid/view/Menu;)Z onMenuItemSelected(ILandroid/view/MenuItem;)Z onPanelClosed(ILandroid/view/Menu;)V",
        ),
        ("android/app/Activity", "onKeyUp(ILandroid/view/KeyEvent;)Z"),
        (
            "android/content/res/Resources",
            "getText(I)Ljava/lang/CharSequence; getString(I)Ljava/lang/String;",
        ),
        (
            "android/os/Parcel",
            "static <clinit>()V writeBundle(Landroid/os/Bundle;)V readBundle(Ljava/lang/ClassLoader;)Landroid/os/Bundle;",
        ),
        ("shiraz/runtime/HostTrustProvider", "<init>()V"),
        ("android/content/pm/ApplicationInfo", ""),
        (
            "shiraz/runtime/HostPackageManager",
            "getApplicationInfo(Ljava/lang/String;I)Landroid/content/pm/ApplicationInfo;",
        ),
        ("shiraz/runtime/BinaryXml", "read()V"),
        (
            "android/os/Looper",
            "dispatch(Landroid/os/Message;)V static loop()V static prepareMainLooper()V",
        ),
        (
            "android/os/HandlerThread",
            "run()V static shirazShutdown(J)V",
        ),
        ("android/R$attr", ""),
        ("android/R$id", ""),
        ("android/database/MatrixCursor", ""),
        ("android/database/sqlite/SQLiteCursor", ""),
        ("shiraz/runtime/OrientationRequest", "request(III)V"),
        (
            "shiraz/runtime/HostServices",
            "resolve(Landroid/content/Intent;)Landroid/content/ComponentName;",
        ),
        ("android/view/ViewConfiguration", ""),
        ("android/view/Display", ""),
        ("android/os/Vibrator", ""),
        (
            "android/content/res/AssetFileDescriptor",
            "writeToParcel(Landroid/os/Parcel;I)V",
        ),
        ("android/content/ContentResolver", ""),
        (
            "android/content/res/AssetFileDescriptor$AutoCloseInputStream",
            "read()I",
        ),
        ("android/text/style/DynamicDrawableSpan", "<init>(I)V"),
        ("android/graphics/Bitmap", ""),
        ("android/graphics/Color", ""),
        ("android/graphics/BitmapFactory", ""),
        ("android/graphics/BitmapFactory$Options", ""),
        ("android/opengl/EGL14", ""),
        ("javax/microedition/khronos/egl/EGLContext", ""),
        ("javax/microedition/khronos/egl/HostEgl10$HostContext", ""),
        (
            "javax/microedition/khronos/egl/HostEgl10",
            "eglCreateContext(Ljavax/microedition/khronos/egl/EGLDisplay;Ljavax/microedition/khronos/egl/EGLConfig;Ljavax/microedition/khronos/egl/EGLContext;[I)Ljavax/microedition/khronos/egl/EGLContext; eglDestroyContext(Ljavax/microedition/khronos/egl/EGLDisplay;Ljavax/microedition/khronos/egl/EGLContext;)Z eglQueryContext(Ljavax/microedition/khronos/egl/EGLDisplay;Ljavax/microedition/khronos/egl/EGLContext;I[I)Z",
        ),
        ("android/view/Display$Mode", ""),
        ("android/view/Display$HdrCapabilities", ""),
        (
            "android/view/View",
            "getWindowInsetsController()Landroid/view/WindowInsetsController; findOnBackInvokedDispatcher()Landroid/window/OnBackInvokedDispatcher;",
        ),
        (
            "android/view/Window",
            "getInsetsController()Landroid/view/WindowInsetsController; getAttributes()Landroid/view/WindowManager$LayoutParams; getOnBackInvokedDispatcher()Landroid/window/OnBackInvokedDispatcher;",
        ),
        (
            "android/content/res/Configuration",
            concat!(
                "<init>()V setTo(Landroid/content/res/Configuration;)V ",
                "writeToParcel(Landroid/os/Parcel;I)V readFromParcel(Landroid/os/Parcel;)V ",
                "equals(Ljava/lang/Object;)Z hashCode()I updateFrom(Landroid/content/res/Configuration;)I"
            ),
        ),
    ] {
        let mut source = format!(".class public L{name};\n.super Ljava/lang/Object;\n");
        if name == "android/graphics/drawable/LayerDrawable" {
            source.push_str(
                ".field private final layers:[Landroid/graphics/drawable/LayerDrawable$Layer;\n",
            );
        }
        if name == "android/os/Build$VERSION" {
            source.push_str(".field public static RELEASE:Ljava/lang/String;\n");
        }
        if name == "android/os/HandlerThread" {
            source.push_str(".field private static shuttingDown:Z\n");
        }
        let mut modifiers = "public";
        for method in methods.split_ascii_whitespace() {
            if method == "static" {
                modifiers = "public static";
                continue;
            }
            let body = if method == "<clinit>()V" && name == "android/os/Build$VERSION" {
                "const-string v0, \"8.1.0\"\nsput-object v0, Landroid/os/Build$VERSION;->RELEASE:Ljava/lang/String;\nreturn-void"
            } else if method.starts_with("loadDocumentInternal(") {
                "const/4 v0, 0x0\niput-object v0, p0, Landroid/webkit/WebView;->title:Ljava/lang/String;\nreturn-void"
            } else if name == "android/media/AudioAttributes" && !method.ends_with('V') {
                "iget v0, p0, Landroid/media/AudioAttributes;->flags:I\nreturn v0"
            } else if name == "shiraz/runtime/HostTrustProvider" {
                "invoke-direct {p0}, Ljava/security/Provider;-><init>()V\nreturn-void"
            } else if method.starts_with("getApplicationInfo(") {
                "const/4 v0, 0x0\niput-object p1, v0, Landroid/content/pm/ApplicationInfo;->packageName:Ljava/lang/String;\nreturn-object v0"
            } else if method == "shirazShutdown(J)V" {
                "const/4 v0, 0x0\ncheck-cast v0, [Landroid/os/HandlerThread;\narray-length v0, v0\ninvoke-virtual {v0}, Landroid/os/HandlerThread;->isAlive()Z\nreturn-void"
            } else if method == "run()V" {
                "invoke-virtual {p0}, Landroid/os/HandlerThread;->onLooperPrepared()V\ninvoke-static {}, Landroid/os/Looper;->loop()V\nreturn-void"
            } else if method.starts_with("onKeyUp(") {
                if name == "android/app/Dialog" {
                    "invoke-virtual {p0}, Landroid/app/Dialog;->onBackPressed()V\nconst/4 v0, 0x1\nreturn v0"
                } else {
                    "invoke-virtual {p0}, Landroid/app/Activity;->onBackPressed()V\nconst/4 v0, 0x1\nreturn v0"
                }
            } else if method.starts_with("ensure(") {
                "const/4 v0, 0x0\ninvoke-virtual {v0}, Landroid/text/TextPaint;->getFontMetricsInt()Landroid/graphics/Paint$FontMetricsInt;\nreturn-void"
            } else if method.starts_with("dispatch(") {
                "const/4 v0, 0x0\ninvoke-virtual {v0, p1}, Landroid/os/Handler;->dispatchMessage(Landroid/os/Message;)V\nreturn-void"
            } else if method.ends_with('V') {
                "return-void"
            } else if method.ends_with(';') {
                "const/4 v0, 0x0\nreturn-object v0"
            } else {
                "const/4 v0, 0x0\nreturn v0"
            };
            source.push_str(&format!(
                ".method {modifiers} {method}\n.locals 1\n{body}\n.end method\n"
            ));
            modifiers = "public";
        }
        classes.push(SmaliClass::from_smali(&source).expect("mock framework class"));
    }
    let file = std::fs::File::create(root.join("build/shiraz-framework.jar")).unwrap();
    let mut jar = zip::ZipWriter::new(file);
    jar.start_file("classes.dex", zip::write::SimpleFileOptions::default())
        .unwrap();
    jar.write_all(&build_dex_file_bytes(&classes).unwrap())
        .unwrap();
    jar.finish().unwrap();
}
