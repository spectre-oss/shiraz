// SPDX-License-Identifier: GPL-3.0-only
import android.content.ContentProvider;
import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Context;
import android.content.ContextWrapper;
import android.content.pm.ProviderInfo;
import android.content.res.AssetFileDescriptor;
import android.content.res.Resources;
import android.database.Cursor;
import android.graphics.Bitmap;
import android.graphics.BitmapShader;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.ImageDecoder;
import android.graphics.Matrix;
import android.graphics.Paint;
import android.graphics.PixelFormat;
import android.graphics.PorterDuff;
import android.graphics.PorterDuffXfermode;
import android.graphics.PostProcessor;
import android.graphics.Rect;
import android.graphics.RectF;
import android.graphics.Shader;
import android.net.Uri;
import android.os.Parcel;
import android.os.ParcelFileDescriptor;
import android.util.DisplayMetrics;
import android.util.TypedValue;
import android.view.View;
import android.widget.ImageView;
import java.io.ByteArrayOutputStream;
import java.io.DataOutputStream;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.lang.reflect.Field;
import java.nio.ByteBuffer;
import shiraz.runtime.NativeGpu;
import shiraz.runtime.NativeSurface;

public final class M2bImagePipelineSmoke {
    private static void check(boolean ok, String why) {
        if (!ok) {
            throw new AssertionError(why);
        }
    }

    private static boolean expectedGpu() {
        String prop = System.getProperty("shiraz.expect.gpu");
        if (prop != null) {
            return Boolean.parseBoolean(prop);
        }
        return !"dummy".equals(System.getenv("SDL_VIDEODRIVER"))
                && !"software".equals(System.getenv("SHIRAZ_CANVAS"));
    }

    private static byte[] buildQuadrantJpeg(int w, int h) throws IOException {
        Bitmap bmp = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
        try {
            for (int y = 0; y < h; y++) {
                for (int x = 0; x < w; x++) {
                    boolean right = x >= w / 2;
                    boolean bottom = y >= h / 2;
                    int color;
                    if (!bottom && !right) {
                        color = Color.RED;
                    } else if (!bottom) {
                        color = Color.GREEN;
                    } else if (!right) {
                        color = Color.BLUE;
                    } else {
                        color = Color.WHITE;
                    }
                    bmp.setPixel(x, y, color);
                }
            }
            ByteArrayOutputStream out = new ByteArrayOutputStream();
            check(bmp.compress(Bitmap.CompressFormat.JPEG, 100, out), "JPEG compress failed");
            return out.toByteArray();
        } finally {
            bmp.recycle();
        }
    }

    private static byte[] injectExifApp1(byte[] jpeg, int orientation, boolean littleEndian)
            throws IOException {
        check(jpeg.length >= 2 && (jpeg[0] & 0xFF) == 0xFF && (jpeg[1] & 0xFF) == 0xD8, "SOI");
        ByteArrayOutputStream tiff = new ByteArrayOutputStream();
        if (littleEndian) {
            tiff.write('I');
            tiff.write('I');
            writeLe16(tiff, 0x002A);
            writeLe32(tiff, 8);
            writeLe16(tiff, 1);
            writeLe16(tiff, 0x0112);
            writeLe16(tiff, 3);
            writeLe32(tiff, 1);
            writeLe16(tiff, orientation);
            writeLe16(tiff, 0);
            writeLe32(tiff, 0);
        } else {
            DataOutputStream td = new DataOutputStream(tiff);
            td.writeByte('M');
            td.writeByte('M');
            td.writeShort(0x002A);
            td.writeInt(8);
            td.writeShort(1);
            td.writeShort(0x0112);
            td.writeShort(3);
            td.writeInt(1);
            td.writeShort(orientation);
            td.writeShort(0);
            td.writeInt(0);
            td.flush();
        }
        byte[] tiffBytes = tiff.toByteArray();
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        out.write(jpeg, 0, 2);
        out.write(0xFF);
        out.write(0xE1);
        int segLen = 2 + 6 + tiffBytes.length;
        out.write((segLen >>> 8) & 0xFF);
        out.write(segLen & 0xFF);
        out.write(new byte[] {'E', 'x', 'i', 'f', 0, 0});
        out.write(tiffBytes);
        out.write(jpeg, 2, jpeg.length - 2);
        return out.toByteArray();
    }

    private static void writeLe16(ByteArrayOutputStream out, int v) {
        out.write(v & 0xFF);
        out.write((v >>> 8) & 0xFF);
    }

    private static void writeLe32(ByteArrayOutputStream out, int v) {
        out.write(v & 0xFF);
        out.write((v >>> 8) & 0xFF);
        out.write((v >>> 16) & 0xFF);
        out.write((v >>> 24) & 0xFF);
    }

    private static int classifyCorner(int argb) {
        int r = (argb >>> 16) & 0xFF;
        int g = (argb >>> 8) & 0xFF;
        int b = argb & 0xFF;
        if (r > 180 && g < 80 && b < 80) return 0; // Red
        if (r < 80 && g > 180 && b < 80) return 1; // Green
        if (r < 80 && g < 80 && b > 180) return 2; // Blue
        if (r > 180 && g > 180 && b > 180) return 3; // White
        return -1;
    }

    private static void testOpaqueGpuRetentionAndRgb565() throws Exception {
        Bitmap rgb565 = Bitmap.createBitmap(4, 4, Bitmap.Config.RGB_565);
        check(!rgb565.hasAlpha(), "RGB_565 must be !hasAlpha");
        check(rgb565.getPixel(0, 0) == Color.BLACK, "RGB_565 initial pixel must be 0xff000000");
        Field pxField = Bitmap.class.getDeclaredField("pixels");
        pxField.setAccessible(true);
        int[] rawPx = (int[]) pxField.get(rgb565);
        check(rawPx[0] == 0xff000000, "RGB_565 backing array normalized to 0xff000000");

        Bitmap opaque = Bitmap.createBitmap(4, 4, Bitmap.Config.ARGB_8888, false);
        opaque.eraseColor(Color.RED);
        check(!opaque.hasAlpha(), "opaque ARGB_8888 !hasAlpha");
        Matrix rot = new Matrix();
        rot.setRotate(90);
        Bitmap rotOpaque = Bitmap.createBitmap(opaque, 0, 0, 4, 4, rot, false);
        check(!rotOpaque.hasAlpha(), "rectStaysRect preserve !hasAlpha");
        rotOpaque.recycle();

        final boolean expectGpu = expectedGpu();
        final Field gpuField = Bitmap.class.getDeclaredField("gpu");
        gpuField.setAccessible(true);
        final boolean[] frameRan = {false};
        try (final NativeSurface surface = new NativeSurface(32, 32)) {
            surface.presentDispatched(1, new NativeSurface.ResizeCallback() {
                @Override public void onResize(int w, int h) {}
                @Override public boolean onFrame() {
                    frameRan[0] = true;
                    check(NativeGpu.available() == expectGpu,
                            "NativeGpu.available() mismatch: expected=" + expectGpu
                                    + " actual=" + NativeGpu.available());
                    final Bitmap screen = Bitmap.createBitmap(32, 32, Bitmap.Config.ARGB_8888);
                    try {
                        Canvas gpuCanvas = Canvas.shirazScreen(screen);
                        check(gpuCanvas.isHardwareAccelerated() == expectGpu,
                                "Canvas.isHardwareAccelerated() mismatch: expected=" + expectGpu);
                        rgb565.eraseColor(Color.BLUE);
                        if (expectGpu) {
                            gpuCanvas.drawBitmap(rgb565, 0, 0, null);
                            long h565First = gpuField.getLong(rgb565);
                            check(h565First != 0 && NativeGpu.valid(h565First),
                                    "RGB_565 uploaded to GPU");
                            gpuCanvas.drawBitmap(rgb565, 8, 0, null);
                            long h565Second = gpuField.getLong(rgb565);
                            check(h565Second == h565First,
                                    "RGB_565 GPU texture must be retained across draws");

                            gpuCanvas.drawBitmap(opaque, 0, 8, null);
                            long hOpqFirst = gpuField.getLong(opaque);
                            check(hOpqFirst != 0 && NativeGpu.valid(hOpqFirst),
                                    "Opaque ARGB_8888 uploaded to GPU");
                            gpuCanvas.drawBitmap(opaque, 8, 8, null);
                            long hOpqSecond = gpuField.getLong(opaque);
                            check(hOpqSecond == hOpqFirst,
                                    "Opaque ARGB_8888 GPU texture must be retained across draws");

                            Paint shaderPaint = new Paint();
                            shaderPaint.setShader(new BitmapShader(
                                    opaque, Shader.TileMode.CLAMP, Shader.TileMode.CLAMP));
                            gpuCanvas.drawRect(16, 0, 20, 4, shaderPaint);
                            check(gpuField.getLong(opaque) == hOpqFirst,
                                    "Opaque ARGB_8888 retained across first BitmapShader draw");
                            gpuCanvas.drawRect(20, 0, 24, 4, shaderPaint);
                            check(gpuField.getLong(opaque) == hOpqFirst,
                                    "Opaque ARGB_8888 retained across repeated BitmapShader draw");
                            check(screen.getPixel(16, 0) == Color.RED,
                                    "BitmapShader rendered opaque bitmap");

                            opaque.setPixel(0, 0, Color.MAGENTA);
                            check(gpuField.getLong(opaque) == 0,
                                    "cpuWrite (setPixel) must invalidate opaque GPU texture");
                            gpuCanvas.drawBitmap(opaque, 16, 16, null);
                            long hOpqReupload = gpuField.getLong(opaque);
                            check(hOpqReupload != 0 && NativeGpu.valid(hOpqReupload),
                                    "Updated opaque bitmap re-uploaded to GPU");
                            check(screen.getPixel(16, 16) == Color.MAGENTA,
                                    "Updated opaque pixel rendered cleanly");

                            opaque.eraseColor(Color.GREEN);
                            check(gpuField.getLong(opaque) == 0,
                                    "cpuWrite (eraseColor) must invalidate opaque GPU texture");
                            gpuCanvas.drawBitmap(opaque, 16, 16, null);
                            check(screen.getPixel(16, 16) == Color.GREEN,
                                    "Erased opaque bitmap re-uploaded cleanly");

                            final int[] crossErrors = {0};
                            Thread worker = new Thread(new Runnable() {
                                @Override public void run() {
                                    try {
                                        screen.getPixel(0, 0);
                                    } catch (IllegalStateException expected) {
                                        crossErrors[0]++;
                                    }
                                    try {
                                        screen.setPixel(0, 0, Color.BLACK);
                                    } catch (IllegalStateException expected) {
                                        crossErrors[0]++;
                                    }
                                    try {
                                        screen.eraseColor(Color.BLACK);
                                    } catch (IllegalStateException expected) {
                                        crossErrors[0]++;
                                    }
                                }
                            });
                            worker.start();
                            try {
                                worker.join();
                            } catch (InterruptedException e) {
                                Thread.currentThread().interrupt();
                                throw new AssertionError(e);
                            }
                            check(crossErrors[0] == 3,
                                    "Cross-thread gpuDirty getPixel/setPixel/eraseColor must throw");
                        } else {
                            gpuCanvas.drawBitmap(rgb565, 0, 0, null);
                            gpuCanvas.drawBitmap(opaque, 0, 8, null);
                            check(gpuField.getLong(rgb565) == 0 && gpuField.getLong(opaque) == 0,
                                    "Software fallback must not allocate GPU textures");
                            opaque.setPixel(0, 0, Color.MAGENTA);
                            gpuCanvas.drawBitmap(opaque, 16, 16, null);
                            check(screen.getPixel(16, 16) == Color.MAGENTA,
                                    "Software drawBitmap reflects setPixel");
                            opaque.eraseColor(Color.GREEN);
                            gpuCanvas.drawBitmap(opaque, 16, 16, null);
                            check(screen.getPixel(16, 16) == Color.GREEN,
                                    "Software drawBitmap reflects eraseColor");
                        }
                        screen.shirazPostToSurface(surface);
                    } catch (IllegalAccessException e) {
                        throw new AssertionError(e);
                    } finally {
                        screen.recycle();
                    }
                    return true;
                }
                @Override public void onKey(int a, int b, int c, int d, int e, int f, long g, long h) {}
                @Override public void onText(String s, long t) {}
                @Override public void onPointer(int a, float x, float y, int s, long t) {}
            });
        }
        check(frameRan[0], "onFrame must execute in testOpaqueGpuRetentionAndRgb565");
        rgb565.recycle();
        opaque.recycle();
    }

    private static void testCanvasMatrixPreservationAndDensity() {
        Canvas emptyCanvas = new Canvas();
        emptyCanvas.setDensity(320);
        check(emptyCanvas.getDensity() == 320, "Canvas.getDensity honors customDensity when bitmap==null");

        Bitmap src = Bitmap.createBitmap(2, 2, Bitmap.Config.ARGB_8888);
        src.setPixel(0, 0, Color.RED);
        src.setPixel(1, 0, Color.GREEN);
        src.setPixel(0, 1, Color.BLUE);
        src.setPixel(1, 1, Color.WHITE);

        Bitmap dst = Bitmap.createBitmap(100, 100, Bitmap.Config.ARGB_8888);
        Canvas c = new Canvas(dst);
        int prev = c.shirazPushViewSize(100, 100);
        try {
            c.translate(10f, 20f);
            c.scale(2f, 3f);
            Matrix expectedMatrix = c.getMatrix();
            c.drawBitmap(src, 0f, 0f, null);
            check(c.getMatrix().equals(expectedMatrix), "Canvas matrix preserved under viewSize");
            check(dst.getPixel(10, 20) == Color.RED, "Scaled/translated top-left pixel");
            check(dst.getPixel(13, 25) == Color.WHITE, "Scaled/translated bottom-right pixel");
            check(dst.getPixel(49, 49) == 0, "drawBitmap(0,0) must not center in viewWidth");

            dst.eraseColor(0);
            c.setMatrix(null);
            c.translate(30f, 10f);
            c.rotate(90f);
            Matrix rotMatrix = c.getMatrix();
            c.drawBitmap(src, 0f, 0f, null);
            check(c.getMatrix().equals(rotMatrix), "Rotated Canvas matrix preserved");
            check(dst.getPixel(29, 10) == Color.RED && dst.getPixel(28, 11) == Color.WHITE,
                    "Rotated drawBitmap(0,0) lands at transformed coordinates");

            // Empty source rect in affine() branch must be a clean no-op, OOB must throw.
            c.drawBitmap(src, new Rect(0, 0, 0, 0), new RectF(0, 0, 2, 2), null);
            boolean threw = false;
            try {
                c.drawBitmap(src, new Rect(0, 0, 5, 5), new RectF(0, 0, 2, 2), null);
            } catch (IllegalArgumentException expected) {
                threw = true;
            }
            check(threw, "affine drawBitmap OOB source rect must throw");
        } finally {
            c.shirazPopViewSize(prev);
        }

        final boolean expectGpu = expectedGpu();
        final Bitmap srcDense = Bitmap.createBitmap(4, 4, Bitmap.Config.ARGB_8888);
        for (int y = 0; y < 4; y++) {
            for (int x = 0; x < 4; x++) {
                int qColor = (y < 2)
                        ? (x < 2 ? Color.RED : Color.GREEN)
                        : (x < 2 ? Color.BLUE : Color.WHITE);
                srcDense.setPixel(x, y, qColor);
            }
        }
        srcDense.setDensity(320);
        final boolean[] matrixFrameRan = {false};
        try (final NativeSurface surface = new NativeSurface(64, 64)) {
            surface.presentDispatched(1, new NativeSurface.ResizeCallback() {
                @Override public void onResize(int w, int h) {}
                @Override public boolean onFrame() {
                    matrixFrameRan[0] = true;
                    check(NativeGpu.available() == expectGpu,
                            "NativeGpu.available() mismatch in matrix test");
                    Bitmap screen = Bitmap.createBitmap(64, 64, Bitmap.Config.ARGB_8888);
                    try {
                        Canvas gc = Canvas.shirazScreen(screen);
                        check(gc.isHardwareAccelerated() == expectGpu,
                                "GpuCanvas hardware acceleration mismatch in matrix test");
                        int pushed = gc.shirazPushViewSize(64, 64);
                        try {
                            gc.translate(4f, 6f);
                            gc.scale(2f, 2f);
                            Matrix expectedGc = gc.getMatrix();
                            gc.drawBitmap(src, 0f, 0f, null);
                            check(gc.getMatrix().equals(expectedGc),
                                    "GpuCanvas drawBitmap(0,0) preserves matrix under viewSize");
                            check(screen.getPixel(4, 6) == Color.RED
                                    && screen.getPixel(7, 9) == Color.WHITE
                                    && screen.getPixel(31, 31) == 0,
                                    "GpuCanvas drawBitmap(0,0) pixel positions under viewSize");

                            screen.eraseColor(0);
                            gc.setMatrix(null);
                            gc.translate(30f, 10f);
                            gc.rotate(90f);
                            Matrix expectedRot = gc.getMatrix();
                            gc.drawBitmap(srcDense, 0f, 0f, null);
                            check(gc.getMatrix().equals(expectedRot),
                                    "GpuCanvas rotated matrix preserved");
                            check(screen.getPixel(29, 10) == Color.RED
                                    && screen.getPixel(28, 11) == Color.WHITE,
                                    "GpuCanvas rotated + density-scaled drawBitmap pixels");
                        } finally {
                            gc.shirazPopViewSize(pushed);
                        }
                        screen.shirazPostToSurface(surface);
                    } finally {
                        screen.recycle();
                    }
                    return true;
                }
                @Override public void onKey(int a, int b, int c, int d, int e, int f, long g, long h) {}
                @Override public void onText(String s, long t) {}
                @Override public void onPointer(int a, float x, float y, int s, long t) {}
            });
        }
        check(matrixFrameRan[0], "onFrame must execute in testCanvasMatrixPreservationAndDensity");
        srcDense.recycle();
        dst.recycle();
        src.recycle();
    }

    private static Bitmap renderImageView(ImageView iv, int w, int h) {
        iv.measure(
                View.MeasureSpec.makeMeasureSpec(w, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(h, View.MeasureSpec.EXACTLY));
        iv.layout(0, 0, w, h);
        Bitmap out = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
        iv.draw(new Canvas(out));
        return out;
    }

    private static void testImageViewCenterCropAndContentUri() throws Exception {
        final byte[] rotatedJpeg = injectExifApp1(buildQuadrantJpeg(16, 8), 6, true);
        final java.io.File tmpJpeg = java.io.File.createTempFile("m2b-exif-", ".jpg");
        try (java.io.FileOutputStream fos = new java.io.FileOutputStream(tmpJpeg)) {
            fos.write(rotatedJpeg);
        }
        try {
        final String authority = "org.shiraz.m2b.provider";
        ContentProvider provider = new ContentProvider() {
            @Override public boolean onCreate() { return true; }
            @Override public Cursor query(Uri u, String[] p, String s, String[] sa, String so) { return null; }
            @Override public String getType(Uri u) { return "image/jpeg"; }
            @Override public Uri insert(Uri u, ContentValues v) { return null; }
            @Override public int delete(Uri u, String s, String[] sa) { return 0; }
            @Override public int update(Uri u, ContentValues v, String s, String[] sa) { return 0; }
            @Override
            public AssetFileDescriptor openAssetFile(Uri uri, String mode)
                    throws FileNotFoundException {
                return new AssetFileDescriptor(
                        ParcelFileDescriptor.open(tmpJpeg, ParcelFileDescriptor.MODE_READ_ONLY),
                        0, rotatedJpeg.length);
            }
        };

        Context ctx = new ContextWrapper(null) {
            private ContentResolver resolver;
            @Override public Resources getResources() { return null; }
            @Override public String getPackageName() { return "org.shiraz.m2b"; }
            @Override
            public ContentResolver getContentResolver() {
                if (resolver == null) {
                    resolver = new ContentResolver(this);
                }
                return resolver;
            }
        };
        ProviderInfo pinfo = new ProviderInfo();
        pinfo.authority = authority;
        provider.attachInfo(ctx, pinfo);

        // Landscape 6x2 in square 4x4 CENTER_CROP
        Bitmap land = Bitmap.createBitmap(6, 2, Bitmap.Config.ARGB_8888);
        for (int y = 0; y < 2; y++) {
            for (int x = 0; x < 6; x++) {
                land.setPixel(x, y, x < 2 ? Color.RED : (x < 4 ? Color.GREEN : Color.BLUE));
            }
        }
        ImageView iv = new ImageView(ctx);
        iv.setScaleType(ImageView.ScaleType.CENTER_CROP);
        iv.setImageBitmap(land);
        ((android.graphics.drawable.BitmapDrawable) iv.getDrawable()).setFilterBitmap(false);
        Bitmap sq = renderImageView(iv, 4, 4);
        check(sq.getPixel(0, 0) == Color.GREEN && sq.getPixel(3, 3) == Color.GREEN,
                "Landscape CENTER_CROP in square centers middle green band");
        sq.recycle();
        land.recycle();

        // Portrait 2x6 in landscape 8x4 CENTER_CROP
        Bitmap port = Bitmap.createBitmap(2, 6, Bitmap.Config.ARGB_8888);
        for (int y = 0; y < 6; y++) {
            for (int x = 0; x < 2; x++) {
                port.setPixel(x, y, y < 2 ? Color.RED : (y < 4 ? Color.GREEN : Color.BLUE));
            }
        }
        iv.setImageBitmap(port);
        ((android.graphics.drawable.BitmapDrawable) iv.getDrawable()).setFilterBitmap(false);
        Bitmap wide = renderImageView(iv, 8, 4);
        check(wide.getPixel(0, 0) == Color.GREEN && wide.getPixel(7, 3) == Color.GREEN,
                "Portrait CENTER_CROP in landscape centers middle green band");
        wide.recycle();
        port.recycle();

        // Padding + cropToPadding
        Bitmap padSrc = Bitmap.createBitmap(2, 2, Bitmap.Config.ARGB_8888);
        padSrc.eraseColor(Color.RED);
        iv.setImageBitmap(padSrc);
        iv.setPadding(1, 1, 1, 1);
        iv.setCropToPadding(true);
        Bitmap padded = renderImageView(iv, 4, 4);
        check(padded.getPixel(0, 0) == 0 && padded.getPixel(1, 1) == Color.RED
                && padded.getPixel(3, 3) == 0, "cropToPadding clips to padding");
        padded.recycle();
        iv.setCropToPadding(false);
        iv.setPadding(0, 0, 0, 0);
        padSrc.recycle();

        // content:// URI with EXIF orientation 6 (16x8 -> 8x16)
        iv.setScaleType(ImageView.ScaleType.FIT_XY);
        Uri contentUri = Uri.parse("content://" + authority + "/photo.jpg");
        iv.setImageURI(contentUri);
        check(iv.getDrawable() != null, "setImageURI decoded content:// URI");
        check(iv.getDrawable().getIntrinsicWidth() == 8
                && iv.getDrawable().getIntrinsicHeight() == 16,
                "setImageURI applied EXIF orientation to intrinsic size");
        Bitmap uriRendered = renderImageView(iv, 8, 16);
        check(classifyCorner(uriRendered.getPixel(0, 0)) == 2
                && classifyCorner(uriRendered.getPixel(7, 0)) == 0,
                "setImageURI rendered oriented JPEG corners");
        uriRendered.recycle();

        // Challenge 3: ContentProvider throwing SecurityException / IllegalArgumentException clears drawable safely
        final String denyAuthority = authority + ".deny";
        ContentProvider denyProvider = new ContentProvider() {
            @Override public boolean onCreate() { return true; }
            @Override public Cursor query(Uri u, String[] p, String s, String[] sa, String so) { return null; }
            @Override public String getType(Uri u) { return "image/jpeg"; }
            @Override public Uri insert(Uri u, ContentValues v) { return null; }
            @Override public int delete(Uri u, String s, String[] sa) { return 0; }
            @Override public int update(Uri u, ContentValues v, String s, String[] sa) { return 0; }
            @Override
            public AssetFileDescriptor openAssetFile(Uri uri, String mode)
                    throws FileNotFoundException {
                String path = uri.getPath();
                if ("/sec".equals(path)) {
                    throw new SecurityException("permission revoked");
                }
                throw new IllegalArgumentException("invalid content uri");
            }
        };
        ProviderInfo denyInfo = new ProviderInfo();
        denyInfo.authority = denyAuthority;
        denyProvider.attachInfo(ctx, denyInfo);

        Bitmap placeholder = Bitmap.createBitmap(2, 2, Bitmap.Config.ARGB_8888);
        placeholder.eraseColor(Color.RED);
        iv.setImageBitmap(placeholder);
        check(iv.getDrawable() != null, "Pre-condition drawable set");
        iv.setImageURI(Uri.parse("content://" + denyAuthority + "/sec"));
        check(iv.getDrawable() == null, "SecurityException in setImageURI clears drawable to null");

        iv.setImageBitmap(placeholder);
        iv.setImageURI(Uri.parse("content://" + denyAuthority + "/bad"));
        check(iv.getDrawable() == null, "IllegalArgumentException in setImageURI clears drawable to null");
        placeholder.recycle();
        } finally {
            tmpJpeg.delete();
        }
    }

    private static void testImageDecoderExifCropUnpremulPostProcessor() throws Exception {
        byte[] baseJpeg = buildQuadrantJpeg(16, 8);
        int[][] expected = {
            {0, 0, 0, 0},
            {0, 1, 2, 3},
            {1, 0, 3, 2},
            {3, 2, 1, 0},
            {2, 3, 0, 1},
            {0, 2, 1, 3},
            {2, 0, 3, 1},
            {3, 1, 2, 0},
            {1, 3, 0, 2},
        };
        for (int endian = 0; endian < 2; endian++) {
            boolean little = endian == 0;
            for (int ori = 1; ori <= 8; ori++) {
                final int orientation = ori;
                byte[] jpg = injectExifApp1(baseJpeg, ori, little);
                final int[] reported = {0, 0};
                Bitmap bmp = ImageDecoder.decodeBitmap(
                        ImageDecoder.createSource(jpg),
                        new ImageDecoder.OnHeaderDecodedListener() {
                            @Override
                            public void onHeaderDecoded(
                                    ImageDecoder decoder, ImageDecoder.ImageInfo info,
                                    ImageDecoder.Source src) {
                                reported[0] = info.getSize().getWidth();
                                reported[1] = info.getSize().getHeight();
                            }
                        });
                int ew = ori >= 5 ? 8 : 16;
                int eh = ori >= 5 ? 16 : 8;
                check(reported[0] == ew && reported[1] == eh,
                        "EXIF ImageInfo size mismatch ori=" + ori);
                check(bmp.getWidth() == ew && bmp.getHeight() == eh,
                        "EXIF decoded size mismatch ori=" + ori);
                check(!bmp.hasAlpha(), "JPEG decoded bitmap must be !hasAlpha");
                check(classifyCorner(bmp.getPixel(0, 0)) == expected[orientation][0], "TL ori=" + ori);
                check(classifyCorner(bmp.getPixel(ew - 1, 0)) == expected[orientation][1], "TR ori=" + ori);
                check(classifyCorner(bmp.getPixel(0, eh - 1)) == expected[orientation][2], "BL ori=" + ori);
                check(classifyCorner(bmp.getPixel(ew - 1, eh - 1)) == expected[orientation][3], "BR ori=" + ori);
                bmp.recycle();
            }
        }

        // Oriented setTargetSize + setCrop + sampleSize + OOB rejection
        final byte[] ori6 = injectExifApp1(baseJpeg, 6, false);
        Bitmap cropped = ImageDecoder.decodeBitmap(
                ImageDecoder.createSource(ori6),
                new ImageDecoder.OnHeaderDecodedListener() {
                    @Override
                    public void onHeaderDecoded(
                            ImageDecoder decoder, ImageDecoder.ImageInfo info,
                            ImageDecoder.Source src) {
                        decoder.setTargetSize(8, 16);
                        decoder.setCrop(new Rect(5, 1, 7, 3));
                        decoder.setMemorySizePolicy(ImageDecoder.MEMORY_POLICY_LOW_RAM);
                    }
                });
        check(cropped.getWidth() == 2 && cropped.getHeight() == 2, "Cropped size");
        check(cropped.getConfig() == Bitmap.Config.RGB_565 && !cropped.hasAlpha(),
                "Cropped JPEG retains !hasAlpha and selects RGB_565 in LOW_RAM");
        check(classifyCorner(cropped.getPixel(0, 0)) == 0, "Oriented crop top-right is Red");
        cropped.recycle();

        Bitmap sampled = ImageDecoder.decodeBitmap(
                ImageDecoder.createSource(ori6),
                new ImageDecoder.OnHeaderDecodedListener() {
                    @Override
                    public void onHeaderDecoded(
                            ImageDecoder decoder, ImageDecoder.ImageInfo info,
                            ImageDecoder.Source src) {
                        decoder.setTargetSampleSize(2);
                        decoder.setCrop(new Rect(0, 0, 4, 8));
                    }
                });
        check(sampled.getWidth() == 4 && sampled.getHeight() == 8, "Sampled crop oriented size");
        sampled.recycle();

        boolean oobThrew = false;
        try {
            ImageDecoder.decodeBitmap(
                    ImageDecoder.createSource(ori6),
                    new ImageDecoder.OnHeaderDecodedListener() {
                        @Override
                        public void onHeaderDecoded(
                                ImageDecoder decoder, ImageDecoder.ImageInfo info,
                                ImageDecoder.Source src) {
                            decoder.setCrop(new Rect(0, 0, 12, 8));
                        }
                    });
        } catch (IllegalStateException expectedEx) {
            oobThrew = true;
        }
        check(oobThrew, "Out-of-bounds oriented cropRect must throw IllegalStateException");

        // Unpremultiplied PNG decoding + straight RGB crop preservation + buffer layout
        Bitmap pngSrc = Bitmap.createBitmap(2, 1, Bitmap.Config.ARGB_8888);
        pngSrc.setPremultiplied(false);
        pngSrc.setPixel(0, 0, 0x80402010);
        pngSrc.setPixel(1, 0, 0x00112233);
        ByteArrayOutputStream pngOut = new ByteArrayOutputStream();
        check(pngSrc.compress(Bitmap.CompressFormat.PNG, 100, pngOut), "PNG compress");
        pngSrc.recycle();
        byte[] pngBytes = pngOut.toByteArray();

        Bitmap unpremul = ImageDecoder.decodeBitmap(
                ImageDecoder.createSource(pngBytes),
                new ImageDecoder.OnHeaderDecodedListener() {
                    @Override
                    public void onHeaderDecoded(
                            ImageDecoder decoder, ImageDecoder.ImageInfo info,
                            ImageDecoder.Source src) {
                        decoder.setUnpremultipliedRequired(true);
                    }
                });
        check(!unpremul.isPremultiplied(), "Decoded unpremultiplied flag");
        check(unpremul.getPixel(0, 0) == 0x80402010, "Unpremultiplied pixel 0");
        ByteBuffer buf = ByteBuffer.allocate(8);
        unpremul.copyPixelsToBuffer(buf);
        check(buf.get(0) == 0x40 && buf.get(1) == 0x20 && buf.get(2) == 0x10
                && buf.get(3) == (byte) 0x80,
                "copyPixelsToBuffer outputs straight RGBA when !isPremultiplied");
        Bitmap unpremulCopy = unpremul.copy(Bitmap.Config.ARGB_8888, false);
        check(!unpremulCopy.isPremultiplied(), "copy preserves !isPremultiplied");
        unpremulCopy.recycle();
        unpremul.recycle();

        // Unscaled crop preserves straight RGB for alpha == 0 pixel
        Bitmap unpremulCrop = ImageDecoder.decodeBitmap(
                ImageDecoder.createSource(pngBytes),
                new ImageDecoder.OnHeaderDecodedListener() {
                    @Override
                    public void onHeaderDecoded(
                            ImageDecoder decoder, ImageDecoder.ImageInfo info,
                            ImageDecoder.Source src) {
                        decoder.setUnpremultipliedRequired(true);
                        decoder.setCrop(new Rect(1, 0, 2, 1));
                    }
                });
        check(!unpremulCrop.isPremultiplied(), "Cropped unpremul flag");
        check(unpremulCrop.getPixel(0, 0) == 0x00112233,
                "Unscaled unpremultiplied crop preserves straight RGB on alpha==0");
        unpremulCrop.recycle();

        // Challenge 2: Scaled unpremultiplied PNG (setTargetSize, setTargetSampleSize, density scaling)
        Bitmap scaledSrc = Bitmap.createBitmap(2, 2, Bitmap.Config.ARGB_8888);
        scaledSrc.setPremultiplied(false);
        scaledSrc.setPixel(0, 0, 0x00112233);
        scaledSrc.setPixel(1, 0, 0x00112233);
        scaledSrc.setPixel(0, 1, 0x80402010);
        scaledSrc.setPixel(1, 1, 0x80402010);
        ByteArrayOutputStream scaledPngOut = new ByteArrayOutputStream();
        check(scaledSrc.compress(Bitmap.CompressFormat.PNG, 100, scaledPngOut), "Scaled PNG compress");
        scaledSrc.recycle();
        final byte[] scaledPngBytes = scaledPngOut.toByteArray();

        Bitmap unpremulScaled = ImageDecoder.decodeBitmap(
                ImageDecoder.createSource(scaledPngBytes),
                new ImageDecoder.OnHeaderDecodedListener() {
                    @Override
                    public void onHeaderDecoded(
                            ImageDecoder decoder, ImageDecoder.ImageInfo info,
                            ImageDecoder.Source src) {
                        decoder.setUnpremultipliedRequired(true);
                        decoder.setTargetSize(4, 4);
                    }
                });
        check(unpremulScaled.getWidth() == 4 && unpremulScaled.getHeight() == 4,
                "Scaled unpremultiplied target size 4x4");
        check(!unpremulScaled.isPremultiplied(), "Scaled unpremultiplied flag preserved");
        check(unpremulScaled.getPixel(0, 0) == 0x00112233
                && unpremulScaled.getPixel(3, 0) == 0x00112233,
                "Scaled unpremultiplied alpha==0 row preserves straight RGB");
        check(unpremulScaled.getPixel(0, 3) == 0x80402010,
                "Scaled unpremultiplied translucent row preserves straight ARGB");
        ByteBuffer scaledBuf = ByteBuffer.allocate(unpremulScaled.getByteCount());
        unpremulScaled.copyPixelsToBuffer(scaledBuf);
        check(scaledBuf.get(0) == 0x11 && scaledBuf.get(1) == 0x22
                && scaledBuf.get(2) == 0x33 && scaledBuf.get(3) == 0x00,
                "Scaled unpremultiplied copyPixelsToBuffer preserves straight bytes");

        // Reviewer Low Note: Bitmap Parcel round-trip preserves !isPremultiplied() and straight RGB
        Parcel parcel = Parcel.obtain();
        try {
            unpremulScaled.writeToParcel(parcel, 0);
            parcel.setDataPosition(0);
            Bitmap parceled = Bitmap.CREATOR.createFromParcel(parcel);
            try {
                check(!parceled.isPremultiplied(), "Parcel round-trip preserves !isPremultiplied");
                check(!parceled.isMutable(), "Parcel round-trip preserves !isMutable");
                check(parceled.getPixel(0, 0) == 0x00112233,
                        "Parcel round-trip preserves straight RGB on alpha==0");
                ByteBuffer pBuf = ByteBuffer.allocate(parceled.getByteCount());
                parceled.copyPixelsToBuffer(pBuf);
                check(pBuf.get(0) == 0x11 && pBuf.get(1) == 0x22
                        && pBuf.get(2) == 0x33 && pBuf.get(3) == 0x00,
                        "Parcel round-trip copyPixelsToBuffer outputs straight RGBA");
            } finally {
                parceled.recycle();
            }
        } finally {
            parcel.recycle();
        }
        unpremulScaled.recycle();

        // Sampled unpremultiplied 4x4 -> 2x2
        Bitmap sampleSrc = Bitmap.createBitmap(4, 4, Bitmap.Config.ARGB_8888);
        sampleSrc.setPremultiplied(false);
        for (int y = 0; y < 4; y++) {
            for (int x = 0; x < 4; x++) {
                sampleSrc.setPixel(x, y, y < 2 ? 0x00112233 : 0x80402010);
            }
        }
        ByteArrayOutputStream samplePngOut = new ByteArrayOutputStream();
        check(sampleSrc.compress(Bitmap.CompressFormat.PNG, 100, samplePngOut), "Sample PNG compress");
        sampleSrc.recycle();
        Bitmap unpremulSampled = ImageDecoder.decodeBitmap(
                ImageDecoder.createSource(samplePngOut.toByteArray()),
                new ImageDecoder.OnHeaderDecodedListener() {
                    @Override
                    public void onHeaderDecoded(
                            ImageDecoder decoder, ImageDecoder.ImageInfo info,
                            ImageDecoder.Source src) {
                        decoder.setUnpremultipliedRequired(true);
                        decoder.setTargetSampleSize(2);
                    }
                });
        check(unpremulSampled.getWidth() == 2 && unpremulSampled.getHeight() == 2,
                "Sampled unpremultiplied size 2x2");
        check(!unpremulSampled.isPremultiplied(), "Sampled unpremultiplied flag");
        check(unpremulSampled.getPixel(0, 0) == 0x00112233
                && unpremulSampled.getPixel(1, 1) == 0x80402010,
                "Sampled unpremultiplied preserves straight pixels");
        unpremulSampled.recycle();

        // Opaque JPEG + unpremultipliedRequired + setTargetSize + MEMORY_POLICY_LOW_RAM -> RGB_565
        Bitmap lowRamScaled = ImageDecoder.decodeBitmap(
                ImageDecoder.createSource(baseJpeg),
                new ImageDecoder.OnHeaderDecodedListener() {
                    @Override
                    public void onHeaderDecoded(
                            ImageDecoder decoder, ImageDecoder.ImageInfo info,
                            ImageDecoder.Source src) {
                        decoder.setUnpremultipliedRequired(true);
                        decoder.setTargetSize(8, 4);
                        decoder.setMemorySizePolicy(ImageDecoder.MEMORY_POLICY_LOW_RAM);
                    }
                });
        check(!lowRamScaled.hasAlpha() && lowRamScaled.getConfig() == Bitmap.Config.RGB_565,
                "Opaque scaled LOW_RAM selects RGB_565 even with unpremultipliedRequired");
        lowRamScaled.recycle();

        // Resource density scaling (160 -> 320 dpi) with unpremultipliedRequired preserves straight RGB
        Bitmap resSrc = Bitmap.createBitmap(2, 2, Bitmap.Config.ARGB_8888);
        resSrc.setPremultiplied(false);
        resSrc.eraseColor(0x00112233);
        ByteArrayOutputStream resPngOut = new ByteArrayOutputStream();
        check(resSrc.compress(Bitmap.CompressFormat.PNG, 100, resPngOut), "Res PNG compress");
        resSrc.recycle();
        final byte[] resPngBytes = resPngOut.toByteArray();
        java.io.File fwLib = new java.io.File(
                "context/art_standalone/out/host/linux-x86/lib64/libandroidfw.so");
        if (fwLib.isFile()) {
            System.load(fwLib.getAbsolutePath());
        }
        Resources fakeRes = new Resources(null) {
            @Override
            public synchronized byte[] shirazReadResourceFile(int id, TypedValue out) {
                out.density = 160;
                return resPngBytes;
            }
            @Override
            public synchronized DisplayMetrics getDisplayMetrics() {
                DisplayMetrics dm = new DisplayMetrics();
                dm.densityDpi = 320;
                dm.density = 2.0f;
                return dm;
            }
        };
        Bitmap resScaled = ImageDecoder.decodeBitmap(
                ImageDecoder.createSource(fakeRes, 1),
                new ImageDecoder.OnHeaderDecodedListener() {
                    @Override
                    public void onHeaderDecoded(
                            ImageDecoder decoder, ImageDecoder.ImageInfo info,
                            ImageDecoder.Source src) {
                        decoder.setUnpremultipliedRequired(true);
                    }
                });
        check(resScaled.getWidth() == 4 && resScaled.getHeight() == 4,
                "Resource density scaling 160->320 produces 4x4");
        check(resScaled.getDensity() == 320, "Resource density scaling sets 320 dpi");
        check(!resScaled.isPremultiplied(), "Resource density scaling preserves !isPremultiplied");
        check(resScaled.getPixel(2, 2) == 0x00112233,
                "Resource density scaling preserves straight RGB on alpha==0");
        resScaled.recycle();

        // unpremultipliedRequired + PostProcessor must throw IllegalStateException
        boolean conflictThrew = false;
        try {
            ImageDecoder.decodeBitmap(
                    ImageDecoder.createSource(pngBytes),
                    new ImageDecoder.OnHeaderDecodedListener() {
                        @Override
                        public void onHeaderDecoded(
                                ImageDecoder decoder, ImageDecoder.ImageInfo info,
                                ImageDecoder.Source src) {
                            decoder.setUnpremultipliedRequired(true);
                            decoder.setPostProcessor(new PostProcessor() {
                                @Override public int onPostProcess(Canvas c) { return PixelFormat.UNKNOWN; }
                            });
                        }
                    });
        } catch (IllegalStateException expectedEx) {
            conflictThrew = true;
        }
        check(conflictThrew, "unpremultiplied + PostProcessor must throw IllegalStateException");

        // MEMORY_POLICY_LOW_RAM + PostProcessor TRANSLUCENT keeps ARGB_8888 & alpha corners
        Bitmap roundAvatar = ImageDecoder.decodeBitmap(
                ImageDecoder.createSource(ori6),
                new ImageDecoder.OnHeaderDecodedListener() {
                    @Override
                    public void onHeaderDecoded(
                            ImageDecoder decoder, ImageDecoder.ImageInfo info,
                            ImageDecoder.Source src) {
                        decoder.setMemorySizePolicy(ImageDecoder.MEMORY_POLICY_LOW_RAM);
                        decoder.setPostProcessor(new PostProcessor() {
                            @Override
                            public int onPostProcess(Canvas c) {
                                Paint p = new Paint();
                                p.setXfermode(new PorterDuffXfermode(PorterDuff.Mode.CLEAR));
                                p.setColor(Color.TRANSPARENT);
                                c.drawRect(0, 0, 2, 2, p);
                                return PixelFormat.TRANSLUCENT;
                            }
                        });
                    }
                });
        check(roundAvatar.getConfig() == Bitmap.Config.ARGB_8888 && roundAvatar.hasAlpha(),
                "TRANSLUCENT PostProcessor under LOW_RAM must stay ARGB_8888");
        check(roundAvatar.getPixel(0, 0) == 0,
                "TRANSLUCENT PostProcessor corner transparency preserved");
        roundAvatar.recycle();

        // MEMORY_POLICY_LOW_RAM + PostProcessor OPAQUE selects RGB_565
        Bitmap opaqueProcessed = ImageDecoder.decodeBitmap(
                ImageDecoder.createSource(pngBytes),
                new ImageDecoder.OnHeaderDecodedListener() {
                    @Override
                    public void onHeaderDecoded(
                            ImageDecoder decoder, ImageDecoder.ImageInfo info,
                            ImageDecoder.Source src) {
                        decoder.setMemorySizePolicy(ImageDecoder.MEMORY_POLICY_LOW_RAM);
                        decoder.setPostProcessor(new PostProcessor() {
                            @Override
                            public int onPostProcess(Canvas c) {
                                c.drawColor(Color.BLUE);
                                return PixelFormat.OPAQUE;
                            }
                        });
                    }
                });
        check(opaqueProcessed.getConfig() == Bitmap.Config.RGB_565 && !opaqueProcessed.hasAlpha(),
                "OPAQUE PostProcessor under LOW_RAM selects RGB_565");
        opaqueProcessed.recycle();
    }

    public static void main(String[] args) throws Exception {
        testOpaqueGpuRetentionAndRgb565();
        testCanvasMatrixPreservationAndDensity();
        testImageViewCenterCropAndContentUri();
        testImageDecoderExifCropUnpremulPostProcessor();
        System.out.println("M2B_IMAGE_PIPELINE_SMOKE_OK");
    }
}
