// SPDX-License-Identifier: GPL-3.0-only
//! No native surface is needed to exercise a software bitmap or to query
//! the requested API and version of an unbound EGL context.
pub(super) const PROBE: &str = r#".class public Lshiraz/test/GraphicsChecks;
.super Ljava/lang/Object;

.method public static run(I)V
.locals 5
invoke-static {}, Lshiraz/test/GraphicsChecks;->colors()V
invoke-static {}, Lshiraz/test/GraphicsChecks;->egl()V
const/4 v0, 0x0
const/4 v1, 0x2
sget-object v2, Landroid/graphics/Bitmap$Config;->ARGB_8888:Landroid/graphics/Bitmap$Config;
invoke-static {v0, v1, v1, v2}, Landroid/graphics/Bitmap;->createBitmap(Landroid/util/DisplayMetrics;IILandroid/graphics/Bitmap$Config;)Landroid/graphics/Bitmap;
move-result-object v1
const v2, 0x40102030
invoke-virtual {v1, v0, v0, v2}, Landroid/graphics/Bitmap;->setPixel(III)V
invoke-virtual {v1}, Landroid/graphics/Bitmap;->extractAlpha()Landroid/graphics/Bitmap;
move-result-object v3
invoke-virtual {v3, v0, v0}, Landroid/graphics/Bitmap;->getPixel(II)I
move-result v3
const v4, 0x40000000
if-ne v3, v4, :fail
const/4 v3, 0x1
invoke-virtual {v1, v3}, Landroid/graphics/Bitmap;->setHasMipMap(Z)V
invoke-virtual {v1}, Landroid/graphics/Bitmap;->hasMipMap()Z
move-result v4
if-eqz v4, :fail
const/16 v3, 0x1f
if-lt p0, v3, :done
invoke-virtual {v1}, Landroid/graphics/Bitmap;->asShared()Landroid/graphics/Bitmap;
move-result-object v3
invoke-virtual {v3}, Landroid/graphics/Bitmap;->isMutable()Z
move-result v4
if-nez v4, :fail
invoke-virtual {v1, v0, v0, v0}, Landroid/graphics/Bitmap;->setPixel(III)V
invoke-virtual {v3, v0, v0}, Landroid/graphics/Bitmap;->getPixel(II)I
move-result v4
if-ne v4, v2, :fail
:begin
invoke-virtual {v1}, Landroid/graphics/Bitmap;->getHardwareBuffer()Landroid/hardware/HardwareBuffer;
:end
.catch Ljava/lang/IllegalStateException; {:begin .. :end} :caught
:fail
new-instance v0, Ljava/lang/AssertionError;
invoke-direct {v0}, Ljava/lang/AssertionError;-><init>()V
throw v0
:caught
move-exception v0
:done
return-void
.end method

.method private static colors()V
.locals 5
const v0, 0x7fff0000
invoke-static {v0}, Landroid/graphics/Color;->pack(I)J
move-result-wide v1
invoke-static {v1, v2}, Landroid/graphics/Color;->toArgb(J)I
move-result v3
if-ne v0, v3, :fail
invoke-static {v1, v2}, Landroid/graphics/Color;->red(J)F
move-result v3
const v4, 0x3f800000
cmpl-float v3, v3, v4
if-nez v3, :fail
invoke-static {v1, v2}, Landroid/graphics/Color;->luminance(J)F
move-result v0
const v3, 0x3e4ccccd
cmpl-float v4, v0, v3
if-lez v4, :fail
const v3, 0x3e800000
cmpg-float v4, v0, v3
if-gez v4, :fail
invoke-static {v1, v2}, Landroid/graphics/Color;->colorSpace(J)Landroid/graphics/ColorSpace;
move-result-object v0
invoke-static {v1, v2, v0}, Landroid/graphics/Color;->convert(JLandroid/graphics/ColorSpace;)J
move-result-wide v3
cmp-long v0, v1, v3
if-nez v0, :fail
return-void
:fail
new-instance v0, Ljava/lang/AssertionError;
invoke-direct {v0}, Ljava/lang/AssertionError;-><init>()V
throw v0
.end method

.method private static egl()V
.locals 7
const/16 v0, 0x30a0
invoke-static {v0}, Landroid/opengl/EGL14;->eglBindAPI(I)Z
move-result v1
if-eqz v1, :fail
invoke-static {}, Landroid/opengl/EGL14;->eglQueryAPI()I
move-result v1
if-ne v0, v1, :fail
const/4 v2, 0x0
invoke-static {v2}, Landroid/opengl/EGL14;->eglGetDisplay(I)Landroid/opengl/EGLDisplay;
move-result-object v0
const/4 v3, 0x1
new-array v1, v3, [Landroid/opengl/EGLConfig;
new-array v4, v3, [I
const/4 v5, 0x0
invoke-static/range {v0 .. v5}, Landroid/opengl/EGL14;->eglGetConfigs(Landroid/opengl/EGLDisplay;[Landroid/opengl/EGLConfig;II[II)Z
move-result v6
if-eqz v6, :fail
aget-object v1, v1, v2
sget-object v6, Landroid/opengl/EGL14;->EGL_NO_CONTEXT:Landroid/opengl/EGLContext;
invoke-static {v0, v1, v6, v2, v5}, Landroid/opengl/EGL14;->eglCreateContext(Landroid/opengl/EGLDisplay;Landroid/opengl/EGLConfig;Landroid/opengl/EGLContext;[II)Landroid/opengl/EGLContext;
move-result-object v1
const/16 v2, 0x3098
invoke-static {v0, v1, v2, v4, v5}, Landroid/opengl/EGL14;->eglQueryContext(Landroid/opengl/EGLDisplay;Landroid/opengl/EGLContext;I[II)Z
move-result v6
if-eqz v6, :fail
aget v2, v4, v5
if-ne v2, v3, :fail
const/16 v2, 0x3000
invoke-static {v0, v1, v2, v4, v5}, Landroid/opengl/EGL14;->eglQueryContext(Landroid/opengl/EGLDisplay;Landroid/opengl/EGLContext;I[II)Z
move-result v6
if-nez v6, :fail
invoke-static {}, Landroid/opengl/EGL14;->eglGetError()I
move-result v6
const/16 v2, 0x3004
if-ne v2, v6, :fail
return-void
:fail
new-instance v0, Ljava/lang/AssertionError;
invoke-direct {v0}, Ljava/lang/AssertionError;-><init>()V
throw v0
.end method
"#;
