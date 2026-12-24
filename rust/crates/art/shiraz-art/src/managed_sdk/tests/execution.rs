// SPDX-License-Identifier: GPL-3.0-only
//! Execute a small, test-owned DEX against the same staged classes as a
//! CLI launch. This needs a local standalone ART and compiled framework,
//! but no APKs, display, network, accounts or Android system image.

use super::*;
use std::process::Command;

mod graphics;
mod parcel;
mod platform;
mod web;

#[test]
#[ignore = "requires Linux standalone ART and the framework, resource and native library builds"]
fn sdk_behavior_on_standalone_art() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../..")
        .canonicalize()
        .unwrap();
    let host = root.join("context/art_standalone/out/host/linux-x86");
    let jar = root.join("build/shiraz-framework.jar");
    let tmp = tempfile::tempdir().unwrap();
    let work = tmp.path();
    let main = SmaliClass::from_smali(PROBE).unwrap();
    let worker = SmaliClass::from_smali(WORKER_PROBE).unwrap();
    let parcel = SmaliClass::from_smali(parcel::PROBE).unwrap();
    let platform = SmaliClass::from_smali(platform::PROBE).unwrap();
    let graphics = SmaliClass::from_smali(graphics::PROBE).unwrap();
    let web = SmaliClass::from_smali(web::PROBE).unwrap();
    let probe = work.join("test.dex");
    fs::write(
        &probe,
        build_dex_file_bytes(&[main, worker, parcel, platform, graphics, web]).unwrap(),
    )
    .unwrap();
    let libs = std::env::join_paths([
        host.join("lib64"),
        root.join(".local/lib"),
        root.join("build"),
    ])
    .unwrap();
    for level in [27, 32, 33] {
        let sdk = SdkLevel::try_from(level).unwrap();
        let dex = stage(work, sdk, &jar).unwrap();
        let mut jars = crate::art_command::JARS
            .iter()
            .map(|name| host.join("framework").join(name))
            .collect::<Vec<_>>();
        if let Some(extra) = stage_boot(work, sdk, &host, HostOs::Linux).unwrap() {
            jars.insert(1, extra);
        }
        let boot = std::env::join_paths(jars).unwrap();
        let classpath = std::env::join_paths([&probe, &dex, &jar]).unwrap();
        let output = Command::new("timeout")
            .arg("45")
            .arg(host.join("bin/dalvikvm64"))
            .arg(format!(
                "-Djava.library.path={}",
                root.join("build").display()
            ))
            .arg(format!(
                "-Dshiraz.frameworkResources={}",
                root.join("build/framework-res/framework-res.apk").display()
            ))
            .arg(format!("-Xbootclasspath:{}", boot.to_string_lossy()))
            .args(["-Xnoimage-dex2oat", "-cp"])
            .arg(classpath)
            .arg("shiraz.test.SdkRoundTrip")
            .arg(level.to_string())
            .current_dir(work)
            .env_clear()
            .env("HOME", work)
            .env("ANDROID_DATA", work)
            .env("ANDROID_ROOT", &host)
            .env("LD_LIBRARY_PATH", &libs)
            .env("BOOTCLASSPATH", &boot)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "SDK {level}: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

// The fixture is independent of the Rust instruction builders under test.
// A verifier failure, missing method, or failed assertion exits ART nonzero.
const PROBE: &str = r#".class public Lshiraz/test/SdkRoundTrip;
.super Ljava/lang/Object;

.method public static main([Ljava/lang/String;)V
.locals 3
const/4 v0, 0x0
aget-object v0, p0, v0
invoke-static {v0}, Ljava/lang/Integer;->parseInt(Ljava/lang/String;)I
move-result v0
sget v1, Landroid/os/Build$VERSION;->SDK_INT:I
if-ne v0, v1, :fail
invoke-static {v0}, Lshiraz/test/ParcelChecks;->run(I)V
invoke-static {v0}, Lshiraz/test/PlatformChecks;->run(I)V
invoke-static {v0}, Lshiraz/test/GraphicsChecks;->run(I)V
invoke-static {}, Landroid/webkit/ShirazWebChecks;->run()V
invoke-static {}, Lshiraz/test/SdkRoundTrip;->containers()V
invoke-static {}, Lshiraz/test/SdkRoundTrip;->layers()V
invoke-static {}, Lshiraz/test/SdkRoundTrip;->uri()V
invoke-static {}, Lshiraz/test/RetryingWorker;->check()V
const/16 v2, 0x20
if-lt v0, v2, :done
invoke-static {}, Lshiraz/test/SdkRoundTrip;->playback()V
:done
return-void
:fail
new-instance v0, Ljava/lang/AssertionError;
invoke-direct {v0}, Ljava/lang/AssertionError;-><init>()V
throw v0
.end method

.method private static containers()V
.locals 6
new-instance v0, Landroid/os/Bundle;
invoke-direct {v0}, Landroid/os/Bundle;-><init>()V
const-string v1, "self"
invoke-virtual {v0, v1, v0}, Landroid/os/Bundle;->putBundle(Ljava/lang/String;Landroid/os/Bundle;)V
invoke-virtual {v0}, Landroid/os/Bundle;->deepCopy()Landroid/os/Bundle;
move-result-object v2
if-eq v0, v2, :fail
invoke-virtual {v2, v1}, Landroid/os/Bundle;->getBundle(Ljava/lang/String;)Landroid/os/Bundle;
move-result-object v3
if-ne v3, v2, :fail
invoke-static {}, Landroid/os/Parcel;->obtain()Landroid/os/Parcel;
move-result-object v0
new-instance v2, Landroid/util/SparseArray;
invoke-direct {v2}, Landroid/util/SparseArray;-><init>()V
const/4 v3, 0x5
invoke-virtual {v2, v3, v1}, Landroid/util/SparseArray;->put(ILjava/lang/Object;)V
invoke-virtual {v0, v2}, Landroid/os/Parcel;->writeSparseArray(Landroid/util/SparseArray;)V
new-instance v2, Landroid/util/Size;
invoke-direct {v2, v3, v3}, Landroid/util/Size;-><init>(II)V
invoke-virtual {v0, v2}, Landroid/os/Parcel;->writeSize(Landroid/util/Size;)V
const/4 v4, 0x0
invoke-virtual {v0, v4}, Landroid/os/Parcel;->setDataPosition(I)V
invoke-virtual {v0, v4}, Landroid/os/Parcel;->readSparseArray(Ljava/lang/ClassLoader;)Landroid/util/SparseArray;
move-result-object v5
invoke-virtual {v5, v3}, Landroid/util/SparseArray;->get(I)Ljava/lang/Object;
move-result-object v5
invoke-virtual {v1, v5}, Ljava/lang/String;->equals(Ljava/lang/Object;)Z
move-result v5
if-eqz v5, :fail
invoke-virtual {v0}, Landroid/os/Parcel;->readSize()Landroid/util/Size;
move-result-object v5
invoke-virtual {v2, v5}, Landroid/util/Size;->equals(Ljava/lang/Object;)Z
move-result v5
if-eqz v5, :fail
invoke-virtual {v0}, Landroid/os/Parcel;->dataAvail()I
move-result v5
if-nez v5, :fail
invoke-virtual {v0}, Landroid/os/Parcel;->recycle()V
return-void
:fail
new-instance v0, Ljava/lang/AssertionError;
invoke-direct {v0}, Ljava/lang/AssertionError;-><init>()V
throw v0
.end method

.method private static layers()V
.locals 7
const/4 v0, 0x0
new-array v1, v0, [Landroid/graphics/drawable/Drawable;
new-instance v2, Landroid/graphics/drawable/LayerDrawable;
invoke-direct {v2, v1}, Landroid/graphics/drawable/LayerDrawable;-><init>([Landroid/graphics/drawable/Drawable;)V
new-instance v1, Landroid/graphics/drawable/ColorDrawable;
invoke-direct {v1}, Landroid/graphics/drawable/ColorDrawable;-><init>()V
invoke-virtual {v2, v1}, Landroid/graphics/drawable/LayerDrawable;->addLayer(Landroid/graphics/drawable/Drawable;)I
move-result v3
if-nez v3, :fail
invoke-virtual {v1}, Landroid/graphics/drawable/Drawable;->getCallback()Landroid/graphics/drawable/Drawable$Callback;
move-result-object v4
if-ne v4, v2, :fail
const/4 v3, 0x1
const/4 v4, 0x3
invoke-virtual {v2, v3, v0, v4, v0}, Landroid/graphics/drawable/LayerDrawable;->setPaddingRelative(IIII)V
invoke-virtual {v2, v3}, Landroid/graphics/drawable/Drawable;->setLayoutDirection(I)Z
new-instance v5, Landroid/graphics/Rect;
invoke-direct {v5}, Landroid/graphics/Rect;-><init>()V
invoke-virtual {v2, v5}, Landroid/graphics/drawable/LayerDrawable;->getPadding(Landroid/graphics/Rect;)Z
move-result v6
if-eqz v6, :fail
iget v6, v5, Landroid/graphics/Rect;->left:I
if-ne v6, v4, :fail
invoke-virtual {v2, v0, v0}, Landroid/graphics/drawable/LayerDrawable;->setDrawable(ILandroid/graphics/drawable/Drawable;)V
invoke-virtual {v1}, Landroid/graphics/drawable/Drawable;->getCallback()Landroid/graphics/drawable/Drawable$Callback;
move-result-object v4
if-nez v4, :fail
return-void
:fail
new-instance v0, Ljava/lang/AssertionError;
invoke-direct {v0}, Ljava/lang/AssertionError;-><init>()V
throw v0
.end method

.method private static uri()V
.locals 3
const-string v0, "content://host/a%2Fb?q=1#test"
invoke-static {v0}, Landroid/net/Uri;->parse(Ljava/lang/String;)Landroid/net/Uri;
move-result-object v0
const-wide/16 v1, 0x2a
invoke-static {v0, v1, v2}, Landroid/content/ContentUris;->withAppendedId(Landroid/net/Uri;J)Landroid/net/Uri;
move-result-object v0
invoke-virtual {v0}, Landroid/net/Uri;->toString()Ljava/lang/String;
move-result-object v0
const-string v1, "content://host/a%2Fb/42?q=1#test"
invoke-virtual {v0, v1}, Ljava/lang/String;->equals(Ljava/lang/Object;)Z
move-result v1
if-nez v1, :done
new-instance v0, Ljava/lang/AssertionError;
invoke-direct {v0}, Ljava/lang/AssertionError;-><init>()V
throw v0
:done
return-void
.end method

.method private static playback()V
.locals 5
new-instance v0, Landroid/media/AudioAttributes$Builder;
invoke-direct {v0}, Landroid/media/AudioAttributes$Builder;-><init>()V
const/4 v1, 0x1
invoke-virtual {v0, v1}, Landroid/media/AudioAttributes$Builder;->setIsContentSpatialized(Z)Landroid/media/AudioAttributes$Builder;
invoke-virtual {v0}, Landroid/media/AudioAttributes$Builder;->build()Landroid/media/AudioAttributes;
move-result-object v2
invoke-virtual {v0, v1}, Landroid/media/AudioAttributes$Builder;->setSpatializationBehavior(I)Landroid/media/AudioAttributes$Builder;
invoke-virtual {v0}, Landroid/media/AudioAttributes$Builder;->build()Landroid/media/AudioAttributes;
move-result-object v0
invoke-virtual {v2, v0}, Landroid/media/AudioAttributes;->equals(Ljava/lang/Object;)Z
move-result v3
if-nez v3, :fail
invoke-static {}, Landroid/os/Parcel;->obtain()Landroid/os/Parcel;
move-result-object v2
invoke-virtual {v0, v2, v1}, Landroid/media/AudioAttributes;->writeToParcel(Landroid/os/Parcel;I)V
const/4 v3, 0x0
invoke-virtual {v2, v3}, Landroid/os/Parcel;->setDataPosition(I)V
sget-object v4, Landroid/media/AudioAttributes;->CREATOR:Landroid/os/Parcelable$Creator;
invoke-interface {v4, v2}, Landroid/os/Parcelable$Creator;->createFromParcel(Landroid/os/Parcel;)Ljava/lang/Object;
move-result-object v4
invoke-virtual {v0, v4}, Landroid/media/AudioAttributes;->equals(Ljava/lang/Object;)Z
move-result v3
if-eqz v3, :fail
invoke-virtual {v2}, Landroid/os/Parcel;->dataAvail()I
move-result v3
if-nez v3, :fail
invoke-virtual {v2}, Landroid/os/Parcel;->recycle()V
return-void
:fail
new-instance v0, Ljava/lang/AssertionError;
invoke-direct {v0}, Ljava/lang/AssertionError;-><init>()V
throw v0
.end method
"#;

// A callback can consume the first InterruptedException and resume waiting.
// Check both the short hard deadline and a subsequent cooperative shutdown.
const WORKER_PROBE: &str = r#".class public Lshiraz/test/RetryingWorker;
.super Landroid/os/HandlerThread;

.field private final ready:Ljava/util/concurrent/CountDownLatch;
.field private volatile interrupts:I

.method public constructor <init>()V
.locals 2
const-string v0, "test-retry"
invoke-direct {p0, v0}, Landroid/os/HandlerThread;-><init>(Ljava/lang/String;)V
new-instance v0, Ljava/util/concurrent/CountDownLatch;
const/4 v1, 0x1
invoke-direct {v0, v1}, Ljava/util/concurrent/CountDownLatch;-><init>(I)V
iput-object v0, p0, Lshiraz/test/RetryingWorker;->ready:Ljava/util/concurrent/CountDownLatch;
return-void
.end method

.method public run()V
.locals 3
iget-object v0, p0, Lshiraz/test/RetryingWorker;->ready:Ljava/util/concurrent/CountDownLatch;
invoke-virtual {v0}, Ljava/util/concurrent/CountDownLatch;->countDown()V
:again
const-wide/16 v0, 0x1770
:begin
invoke-static {v0, v1}, Ljava/lang/Thread;->sleep(J)V
:end
.catch Ljava/lang/InterruptedException; {:begin .. :end} :caught
return-void
:caught
move-exception v2
iget v0, p0, Lshiraz/test/RetryingWorker;->interrupts:I
add-int/lit8 v0, v0, 0x1
iput v0, p0, Lshiraz/test/RetryingWorker;->interrupts:I
const/4 v1, 0x2
if-lt v0, v1, :again
return-void
.end method

.method public static check()V
.locals 4
new-instance v0, Lshiraz/test/RetryingWorker;
invoke-direct {v0}, Lshiraz/test/RetryingWorker;-><init>()V
invoke-virtual {v0}, Landroid/os/HandlerThread;->start()V
iget-object v1, v0, Lshiraz/test/RetryingWorker;->ready:Ljava/util/concurrent/CountDownLatch;
invoke-virtual {v1}, Ljava/util/concurrent/CountDownLatch;->await()V
const-wide/16 v1, 0x32
:begin
invoke-static {v1, v2}, Landroid/os/HandlerThread;->shirazShutdown(J)V
:end
.catch Ljava/lang/IllegalStateException; {:begin .. :end} :timeout
goto :fail
:timeout
move-exception v3
const-wide/16 v1, 0xfa0
invoke-static {v1, v2}, Landroid/os/HandlerThread;->shirazShutdown(J)V
iget v1, v0, Lshiraz/test/RetryingWorker;->interrupts:I
const/4 v2, 0x2
if-ne v1, v2, :fail
invoke-virtual {v0}, Ljava/lang/Thread;->isAlive()Z
move-result v1
if-nez v1, :fail
return-void
:fail
new-instance v0, Ljava/lang/AssertionError;
invoke-direct {v0}, Ljava/lang/AssertionError;-><init>()V
throw v0
.end method
"#;
