// SPDX-License-Identifier: GPL-3.0-only
package android.graphics;

import android.content.ContentResolver;
import android.content.res.AssetFileDescriptor;
import android.content.res.AssetManager;
import android.content.res.Resources;
import android.graphics.drawable.AnimatedImageDrawable;
import android.graphics.drawable.BitmapDrawable;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.NinePatchDrawable;
import android.media.ExifInterface;
import android.net.Uri;
import android.util.Size;
import android.util.TypedValue;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.ByteBuffer;
import java.util.Locale;
import java.util.concurrent.Callable;

/** Modern Android image decoder supporting Bitmap and Drawable targets with header/post callbacks. */
public final class ImageDecoder implements AutoCloseable {
    public static final int ALLOCATOR_DEFAULT = 0;
    public static final int ALLOCATOR_SOFTWARE = 1;
    public static final int ALLOCATOR_SHARED_MEMORY = 2;
    public static final int ALLOCATOR_HARDWARE = 3;

    public static final int MEMORY_POLICY_LOW_RAM = 0;
    public static final int MEMORY_POLICY_DEFAULT = 1;

    public abstract static class Source {
        Source() {}

        abstract byte[] readBytes() throws IOException;

        Resources getResources() {
            return null;
        }

        int getSourceDensity() {
            return Bitmap.DENSITY_NONE;
        }
    }

    public static class ImageInfo {
        private final Size size;
        private final String mimeType;
        private final boolean animated;
        private final ColorSpace colorSpace;

        ImageInfo(Size size, String mimeType, boolean animated, ColorSpace colorSpace) {
            this.size = size;
            this.mimeType = mimeType;
            this.animated = animated;
            this.colorSpace = colorSpace;
        }

        public Size getSize() {
            return size;
        }

        public String getMimeType() {
            return mimeType;
        }

        public boolean isAnimated() {
            return animated;
        }

        public ColorSpace getColorSpace() {
            return colorSpace;
        }
    }

    public interface OnHeaderDecodedListener {
        void onHeaderDecoded(ImageDecoder decoder, ImageInfo info, Source source);
    }

    public interface OnPartialImageListener {
        boolean onPartialImage(DecodeException exception);
    }

    public static final class DecodeException extends IOException {
        public static final int SOURCE_EXCEPTION = 1;
        public static final int SOURCE_INCOMPLETE = 2;
        public static final int SOURCE_MALFORMED_DATA = 3;

        private final int error;
        private final Source source;

        DecodeException(int error, String msg, Throwable cause, Source source) {
            super(msg, cause);
            this.error = error;
            this.source = source;
        }

        public int getError() {
            return error;
        }

        public Source getSource() {
            return source;
        }
    }

    private final Source source;
    private final int intrinsicWidth;
    private final int intrinsicHeight;
    private final String mimeType;
    private final boolean animated;
    private int desiredWidth;
    private int desiredHeight;
    private int allocator = ALLOCATOR_DEFAULT;
    private boolean unpremultipliedRequired;
    private PostProcessor postProcessor;
    private OnPartialImageListener onPartialImageListener;
    private Rect cropRect;
    private boolean mutableRequired;
    private int memorySizePolicy = MEMORY_POLICY_DEFAULT;
    private boolean decodeAsAlphaMask;
    private ColorSpace targetColorSpace;
    private boolean closed;

    private ImageDecoder(
            Source source, int width, int height, String mimeType, boolean animated) {
        this.source = source;
        this.intrinsicWidth = width;
        this.intrinsicHeight = height;
        this.desiredWidth = width;
        this.desiredHeight = height;
        this.mimeType = mimeType;
        this.animated = animated;
    }

    private void checkNotClosed() {
        if (closed) {
            throw new IllegalStateException("ImageDecoder is closed");
        }
    }

    public static boolean isMimeTypeSupported(String mimeType) {
        if (mimeType == null) {
            throw new NullPointerException("mimeType");
        }
        String lower = mimeType.toLowerCase(Locale.US);
        return "image/png".equals(lower)
                || "image/jpeg".equals(lower)
                || "image/webp".equals(lower)
                || "image/gif".equals(lower)
                || "image/bmp".equals(lower)
                || "image/x-ms-bmp".equals(lower);
    }

    public static Source createSource(final Resources res, final int resId) {
        if (res == null) {
            throw new NullPointerException("res");
        }
        return new Source() {
            private int density = Bitmap.DENSITY_NONE;

            @Override
            byte[] readBytes() throws IOException {
                try {
                    TypedValue value = new TypedValue();
                    byte[] bytes = res.shirazReadResourceFile(resId, value);
                    density = value.density == TypedValue.DENSITY_NONE
                            ? Bitmap.DENSITY_NONE
                            : (value.density == 0 ? 160 : value.density);
                    return bytes;
                } catch (RuntimeException e) {
                    throw new IOException("Failed to read resource " + resId, e);
                }
            }

            @Override
            Resources getResources() {
                return res;
            }

            @Override
            int getSourceDensity() {
                return density;
            }
        };
    }

    public static Source createSource(final ContentResolver cr, final Uri uri) {
        if (cr == null || uri == null) {
            throw new NullPointerException("ContentResolver/Uri");
        }
        return new Source() {
            @Override
            byte[] readBytes() throws IOException {
                InputStream is = cr.openInputStream(uri);
                if (is == null) {
                    throw new IOException("Unable to open URI: " + uri);
                }
                try {
                    return drainStream(is);
                } finally {
                    is.close();
                }
            }
        };
    }

    public static Source createSource(final AssetManager assets, final String fileName) {
        if (assets == null || fileName == null) {
            throw new NullPointerException("assets/fileName");
        }
        return new Source() {
            @Override
            byte[] readBytes() throws IOException {
                InputStream is = assets.open(fileName);
                try {
                    return drainStream(is);
                } finally {
                    is.close();
                }
            }
        };
    }

    public static Source createSource(final byte[] data, final int offset, final int length)
            throws ArrayIndexOutOfBoundsException {
        if (data == null) {
            throw new NullPointerException("data");
        }
        if (offset < 0 || length < 0 || offset >= data.length || offset > data.length - length) {
            if (data.length == 0 && offset == 0 && length == 0) {
                // Allow empty slice; decode will fail with DecodeException.
            } else if (offset < 0 || length < 0 || offset > data.length - length) {
                throw new ArrayIndexOutOfBoundsException("ImageDecoder byte range");
            }
        }
        return new Source() {
            @Override
            byte[] readBytes() {
                byte[] slice = new byte[length];
                System.arraycopy(data, offset, slice, 0, length);
                return slice;
            }
        };
    }

    public static Source createSource(byte[] data) {
        if (data == null) {
            throw new NullPointerException("data");
        }
        return createSource(data, 0, data.length);
    }

    public static Source createSource(final ByteBuffer buffer) {
        if (buffer == null) {
            throw new NullPointerException("buffer");
        }
        final ByteBuffer dup = buffer.slice();
        return new Source() {
            @Override
            byte[] readBytes() {
                ByteBuffer copy = dup.duplicate();
                byte[] bytes = new byte[copy.remaining()];
                copy.get(bytes);
                return bytes;
            }
        };
    }

    public static Source createSource(final File file) {
        if (file == null) {
            throw new NullPointerException("file");
        }
        return new Source() {
            @Override
            byte[] readBytes() throws IOException {
                InputStream is = new FileInputStream(file);
                try {
                    return drainStream(is);
                } finally {
                    is.close();
                }
            }
        };
    }

    public static Source createSource(final Callable<AssetFileDescriptor> callable) {
        if (callable == null) {
            throw new NullPointerException("callable");
        }
        return new Source() {
            @Override
            byte[] readBytes() throws IOException {
                AssetFileDescriptor afd;
                try {
                    afd = callable.call();
                } catch (IOException e) {
                    throw e;
                } catch (Exception e) {
                    throw new IOException("Callable failed", e);
                }
                if (afd == null) {
                    throw new IOException("Callable returned null AssetFileDescriptor");
                }
                try {
                    InputStream is = afd.createInputStream();
                    try {
                        return drainStream(is);
                    } finally {
                        is.close();
                    }
                } finally {
                    afd.close();
                }
            }
        };
    }

    private static byte[] drainStream(InputStream is) throws IOException {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        byte[] buf = new byte[8192];
        int n;
        while ((n = is.read(buf)) != -1) {
            if (n == 0) {
                int b = is.read();
                if (b < 0) break;
                out.write(b);
            } else {
                out.write(buf, 0, n);
            }
            if (out.size() > 32 * 1024 * 1024) {
                throw new IOException("Image stream exceeds 32MiB limit");
            }
        }
        return out.toByteArray();
    }

    public void setTargetSize(int width, int height) {
        checkNotClosed();
        if (width <= 0 || height <= 0) {
            throw new IllegalArgumentException("Dimensions must be positive: " + width + "x" + height);
        }
        this.desiredWidth = width;
        this.desiredHeight = height;
    }

    public void setTargetSampleSize(int sampleSize) {
        checkNotClosed();
        if (sampleSize < 1) {
            throw new IllegalArgumentException("sampleSize must be >= 1");
        }
        this.desiredWidth = Math.max(1, intrinsicWidth / sampleSize);
        this.desiredHeight = Math.max(1, intrinsicHeight / sampleSize);
    }

    public void setAllocator(int allocator) {
        checkNotClosed();
        if (allocator < ALLOCATOR_DEFAULT || allocator > ALLOCATOR_HARDWARE) {
            throw new IllegalArgumentException("Invalid allocator: " + allocator);
        }
        this.allocator = allocator;
    }

    public int getAllocator() {
        return allocator;
    }

    public void setUnpremultipliedRequired(boolean unpremultipliedRequired) {
        checkNotClosed();
        this.unpremultipliedRequired = unpremultipliedRequired;
    }

    public boolean isUnpremultipliedRequired() {
        return unpremultipliedRequired;
    }

    public void setPostProcessor(PostProcessor postProcessor) {
        checkNotClosed();
        this.postProcessor = postProcessor;
    }

    public PostProcessor getPostProcessor() {
        return postProcessor;
    }

    public void setOnPartialImageListener(OnPartialImageListener listener) {
        checkNotClosed();
        this.onPartialImageListener = listener;
    }

    public OnPartialImageListener getOnPartialImageListener() {
        return onPartialImageListener;
    }

    public void setCrop(Rect subset) {
        checkNotClosed();
        this.cropRect = subset == null ? null : new Rect(subset);
    }

    public Rect getCrop() {
        return cropRect == null ? null : new Rect(cropRect);
    }

    public void setMutableRequired(boolean mutable) {
        checkNotClosed();
        this.mutableRequired = mutable;
    }

    public boolean isMutableRequired() {
        return mutableRequired;
    }

    public void setMemorySizePolicy(int policy) {
        checkNotClosed();
        if (policy != MEMORY_POLICY_LOW_RAM && policy != MEMORY_POLICY_DEFAULT) {
            throw new IllegalArgumentException("Invalid memory policy: " + policy);
        }
        this.memorySizePolicy = policy;
    }

    public int getMemorySizePolicy() {
        return memorySizePolicy;
    }

    public void setDecodeAsAlphaMaskEnabled(boolean enabled) {
        checkNotClosed();
        this.decodeAsAlphaMask = enabled;
    }

    public boolean isDecodeAsAlphaMaskEnabled() {
        return decodeAsAlphaMask;
    }

    public void setTargetColorSpace(ColorSpace colorSpace) {
        checkNotClosed();
        this.targetColorSpace = colorSpace;
    }

    @Override
    public void close() {
        closed = true;
    }

    @Override
    protected void finalize() throws Throwable {
        try {
            close();
        } finally {
            super.finalize();
        }
    }

    public static Drawable decodeDrawable(Source src) throws IOException {
        return decodeDrawableImpl(src, null);
    }

    public static Drawable decodeDrawable(Source src, OnHeaderDecodedListener listener)
            throws IOException {
        if (listener == null) {
            throw new NullPointerException("listener");
        }
        return decodeDrawableImpl(src, listener);
    }

    public static Bitmap decodeBitmap(Source src) throws IOException {
        return decodeBitmapImpl(src, null);
    }

    public static Bitmap decodeBitmap(Source src, OnHeaderDecodedListener listener)
            throws IOException {
        if (listener == null) {
            throw new NullPointerException("listener");
        }
        return decodeBitmapImpl(src, listener);
    }

    private static Drawable decodeDrawableImpl(Source src, OnHeaderDecodedListener listener)
            throws IOException {
        if (src == null) {
            throw new NullPointerException("src");
        }
        byte[] bytes = readSourceBytes(src);
        DecodedData decoded = inspectAndDecode(src, bytes);
        ImageDecoder decoder = new ImageDecoder(
                src, decoded.width, decoded.height, decoded.mimeType, decoded.animated);
        try {
            if (listener != null) {
                ImageInfo info = new ImageInfo(
                        new Size(decoded.width, decoded.height),
                        decoded.mimeType,
                        decoded.animated,
                        ColorSpace.get(ColorSpace.Named.SRGB));
                listener.onHeaderDecoded(decoder, info, src);
            }
            if (decoder.mutableRequired) {
                throw new IllegalStateException("Cannot decode a mutable Drawable");
            }
            decoder.validateConfiguration();
            if (decoded.animated && decoded.movie != null) {
                AnimatedImageDrawable anim = new AnimatedImageDrawable();
                anim.shirazConfigure(
                        decoded.movie, decoder.desiredWidth, decoder.desiredHeight,
                        decoder.cropRect, decoder.postProcessor);
                return anim;
            }
            Bitmap bmp = decoder.transformBitmap(decoded.bitmap, false);
            byte[] chunk = bmp.getNinePatchChunk();
            Resources res = src.getResources();
            if (chunk != null && NinePatch.isNinePatchChunk(chunk)) {
                Rect padding = new Rect();
                new NinePatch(bmp, chunk, null).shirazPadding(padding);
                return new NinePatchDrawable(res, bmp, chunk, padding, null);
            }
            return res != null ? new BitmapDrawable(res, bmp) : new BitmapDrawable(bmp);
        } finally {
            decoder.close();
        }
    }

    private static Bitmap decodeBitmapImpl(Source src, OnHeaderDecodedListener listener)
            throws IOException {
        if (src == null) {
            throw new NullPointerException("src");
        }
        byte[] bytes = readSourceBytes(src);
        DecodedData decoded = inspectAndDecode(src, bytes);
        ImageDecoder decoder = new ImageDecoder(
                src, decoded.width, decoded.height, decoded.mimeType, decoded.animated);
        try {
            if (listener != null) {
                ImageInfo info = new ImageInfo(
                        new Size(decoded.width, decoded.height),
                        decoded.mimeType,
                        decoded.animated,
                        ColorSpace.get(ColorSpace.Named.SRGB));
                listener.onHeaderDecoded(decoder, info, src);
            }
            decoder.validateConfiguration();
            return decoder.transformBitmap(decoded.bitmap, decoder.mutableRequired);
        } finally {
            decoder.close();
        }
    }

    private static byte[] readSourceBytes(Source src) throws IOException {
        try {
            byte[] data = src.readBytes();
            if (data == null || data.length == 0) {
                throw new DecodeException(
                        DecodeException.SOURCE_INCOMPLETE, "Empty image data", null, src);
            }
            return data;
        } catch (DecodeException e) {
            throw e;
        } catch (IOException e) {
            throw new DecodeException(DecodeException.SOURCE_EXCEPTION, e.getMessage(), e, src);
        }
    }

    private static final class DecodedData {
        final Bitmap bitmap;
        final Movie movie;
        final int width;
        final int height;
        final String mimeType;
        final boolean animated;

        DecodedData(
                Bitmap bitmap, Movie movie, int width, int height,
                String mimeType, boolean animated) {
            this.bitmap = bitmap;
            this.movie = movie;
            this.width = width;
            this.height = height;
            this.mimeType = mimeType;
            this.animated = animated;
        }
    }

    private static DecodedData inspectAndDecode(Source src, byte[] bytes) throws DecodeException {
        if (Movie.isGif(bytes, 0, bytes.length)) {
            Movie movie = Movie.decodeGif(bytes, 0, bytes.length);
            if (movie == null || movie.shirazFrames().length == 0) {
                throw new DecodeException(
                        DecodeException.SOURCE_MALFORMED_DATA, "Malformed GIF stream", null, src);
            }
            Movie.Frame[] frames = movie.shirazFrames();
            return new DecodedData(
                    frames[0].bitmap, movie, movie.width(), movie.height(),
                    "image/gif", frames.length > 1);
        }
        if (Movie.isBmp(bytes, 0, bytes.length)) {
            Bitmap bmp = Movie.decodeBmp(bytes, 0, bytes.length);
            if (bmp == null) {
                throw new DecodeException(
                        DecodeException.SOURCE_MALFORMED_DATA, "Malformed BMP stream", null, src);
            }
            return new DecodedData(bmp, null, bmp.getWidth(), bmp.getHeight(), "image/bmp", false);
        }
        BitmapFactory.Options opts = new BitmapFactory.Options();
        opts.inScaled = false;
        Bitmap bmp = BitmapFactory.decodeByteArray(bytes, 0, bytes.length, opts);
        if (bmp == null || opts.outWidth <= 0 || opts.outHeight <= 0) {
            throw new DecodeException(
                    DecodeException.SOURCE_MALFORMED_DATA, "Unsupported or malformed image", null, src);
        }
        int srcDensity = src.getSourceDensity();
        if (srcDensity != Bitmap.DENSITY_NONE) {
            bmp.setDensity(srcDensity);
        } else if (src.getResources() != null) {
            bmp.setDensity(Bitmap.DENSITY_NONE);
        }
        String mime = opts.outMimeType != null ? opts.outMimeType : "image/png";
        if ("image/jpeg".equals(mime)) {
            bmp.setHasAlpha(false);
        }
        int orientation = readExifOrientation(mime, bytes);
        if (orientation >= ExifInterface.ORIENTATION_FLIP_HORIZONTAL
                && orientation <= ExifInterface.ORIENTATION_ROTATE_270) {
            bmp = applyExifOrientation(bmp, orientation);
        }
        return new DecodedData(bmp, null, bmp.getWidth(), bmp.getHeight(), mime, false);
    }

    private static int readExifOrientation(String mime, byte[] bytes) {
        if ("image/jpeg".equals(mime) || "image/png".equals(mime)) {
            try (ByteArrayInputStream in = new ByteArrayInputStream(bytes)) {
                ExifInterface exif = new ExifInterface(in);
                return exif.getAttributeInt(
                        ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_NORMAL);
            } catch (IOException | RuntimeException ignored) {
                return ExifInterface.ORIENTATION_NORMAL;
            }
        }
        if ("image/webp".equals(mime)) {
            byte[] exifBytes = extractWebpExif(bytes);
            if (exifBytes != null) {
                try (ByteArrayInputStream in = new ByteArrayInputStream(exifBytes)) {
                    ExifInterface exif =
                            new ExifInterface(in, ExifInterface.STREAM_TYPE_EXIF_DATA_ONLY);
                    return exif.getAttributeInt(
                            ExifInterface.TAG_ORIENTATION, ExifInterface.ORIENTATION_NORMAL);
                } catch (IOException | RuntimeException ignored) {
                    return ExifInterface.ORIENTATION_NORMAL;
                }
            }
        }
        return ExifInterface.ORIENTATION_NORMAL;
    }

    private static byte[] extractWebpExif(byte[] data) {
        if (data.length < 12
                || data[0] != 'R' || data[1] != 'I' || data[2] != 'F' || data[3] != 'F'
                || data[8] != 'W' || data[9] != 'E' || data[10] != 'B' || data[11] != 'P') {
            return null;
        }
        int pos = 12;
        while (pos + 8 <= data.length) {
            long chunkSize = (data[pos + 4] & 0xFFL)
                    | ((data[pos + 5] & 0xFFL) << 8)
                    | ((data[pos + 6] & 0xFFL) << 16)
                    | ((data[pos + 7] & 0xFFL) << 24);
            int remaining = data.length - (pos + 8);
            if (chunkSize > remaining) {
                break;
            }
            if (data[pos] == 'E' && data[pos + 1] == 'X'
                    && data[pos + 2] == 'I' && data[pos + 3] == 'F') {
                int len = (int) chunkSize;
                byte[] payload = new byte[len];
                System.arraycopy(data, pos + 8, payload, 0, len);
                return payload;
            }
            long padded = chunkSize + (chunkSize & 1L);
            if (padded > remaining) {
                break;
            }
            pos += 8 + (int) padded;
        }
        return null;
    }

    private static Bitmap applyExifOrientation(Bitmap src, int orientation) {
        int w = src.getWidth();
        int h = src.getHeight();
        int outW = orientation >= ExifInterface.ORIENTATION_TRANSPOSE ? h : w;
        int outH = orientation >= ExifInterface.ORIENTATION_TRANSPOSE ? w : h;
        int[] srcPixels = new int[w * h];
        src.getPixels(srcPixels, 0, w, 0, 0, w, h);
        int[] dstPixels = new int[outW * outH];
        for (int dy = 0; dy < outH; dy++) {
            for (int dx = 0; dx < outW; dx++) {
                int sx;
                int sy;
                switch (orientation) {
                    case ExifInterface.ORIENTATION_FLIP_HORIZONTAL:
                        sx = w - 1 - dx;
                        sy = dy;
                        break;
                    case ExifInterface.ORIENTATION_ROTATE_180:
                        sx = w - 1 - dx;
                        sy = h - 1 - dy;
                        break;
                    case ExifInterface.ORIENTATION_FLIP_VERTICAL:
                        sx = dx;
                        sy = h - 1 - dy;
                        break;
                    case ExifInterface.ORIENTATION_TRANSPOSE:
                        sx = dy;
                        sy = dx;
                        break;
                    case ExifInterface.ORIENTATION_ROTATE_90:
                        sx = dy;
                        sy = h - 1 - dx;
                        break;
                    case ExifInterface.ORIENTATION_TRANSVERSE:
                        sx = w - 1 - dy;
                        sy = h - 1 - dx;
                        break;
                    case ExifInterface.ORIENTATION_ROTATE_270:
                        sx = w - 1 - dy;
                        sy = dx;
                        break;
                    default:
                        sx = dx;
                        sy = dy;
                        break;
                }
                dstPixels[dy * outW + dx] = srcPixels[sy * w + sx];
            }
        }
        Bitmap oriented = Bitmap.fromPixels(outW, outH, dstPixels);
        oriented.setDensity(src.getDensity());
        if (!src.hasAlpha()) {
            oriented.setHasAlpha(false);
        }
        oriented.ninePatchChunk = src.ninePatchChunk;
        oriented.freeze();
        src.recycle();
        return oriented;
    }

    private void validateConfiguration() {
        if (unpremultipliedRequired && postProcessor != null) {
            throw new IllegalStateException("Cannot have unpremultiplied pixels and PostProcessor");
        }
        if (allocator == ALLOCATOR_HARDWARE && mutableRequired) {
            throw new IllegalStateException("Cannot make mutable HARDWARE Bitmap");
        }
        if (cropRect != null) {
            if (cropRect.width() <= 0 || cropRect.height() <= 0
                    || cropRect.left < 0 || cropRect.top < 0
                    || cropRect.right > desiredWidth || cropRect.bottom > desiredHeight) {
                throw new IllegalStateException("Crop rectangle out of target bounds: " + cropRect);
            }
        }
    }

    private static Bitmap scaleStraight(Bitmap src, int dstW, int dstH) {
        int srcW = src.getWidth();
        int srcH = src.getHeight();
        int[] srcPx = new int[srcW * srcH];
        src.getPixels(srcPx, 0, srcW, 0, 0, srcW, srcH);
        int[] dstPx = new int[dstW * dstH];
        int[] x0Arr = new int[dstW];
        int[] x1Arr = new int[dstW];
        int[] fxArr = new int[dstW];
        for (int x = 0; x < dstW; x++) {
            double sx = ((x + 0.5) * srcW) / dstW - 0.5;
            if (sx <= 0.0) {
                x0Arr[x] = 0;
                x1Arr[x] = 0;
                fxArr[x] = 0;
            } else if (sx >= srcW - 1) {
                x0Arr[x] = srcW - 1;
                x1Arr[x] = srcW - 1;
                fxArr[x] = 0;
            } else {
                int x0 = (int) sx;
                x0Arr[x] = x0;
                x1Arr[x] = Math.min(x0 + 1, srcW - 1);
                fxArr[x] = (int) Math.round((sx - x0) * 256.0);
            }
        }
        for (int y = 0; y < dstH; y++) {
            double sy = ((y + 0.5) * srcH) / dstH - 0.5;
            int y0;
            int y1;
            int fy;
            if (sy <= 0.0) {
                y0 = 0;
                y1 = 0;
                fy = 0;
            } else if (sy >= srcH - 1) {
                y0 = srcH - 1;
                y1 = srcH - 1;
                fy = 0;
            } else {
                y0 = (int) sy;
                y1 = Math.min(y0 + 1, srcH - 1);
                fy = (int) Math.round((sy - y0) * 256.0);
            }
            int row0 = y0 * srcW;
            int row1 = y1 * srcW;
            int dstRow = y * dstW;
            int iy = 256 - fy;
            for (int x = 0; x < dstW; x++) {
                int x0 = x0Arr[x];
                int x1 = x1Arr[x];
                int fx = fxArr[x];
                int ix = 256 - fx;
                int c00 = srcPx[row0 + x0];
                int c10 = srcPx[row0 + x1];
                int c01 = srcPx[row1 + x0];
                int c11 = srcPx[row1 + x1];
                int w00 = ix * iy;
                int w10 = fx * iy;
                int w01 = ix * fy;
                int w11 = fx * fy;
                int a = (((c00 >>> 24) & 0xFF) * w00 + ((c10 >>> 24) & 0xFF) * w10
                        + ((c01 >>> 24) & 0xFF) * w01 + ((c11 >>> 24) & 0xFF) * w11 + 32768) >>> 16;
                int r = (((c00 >>> 16) & 0xFF) * w00 + ((c10 >>> 16) & 0xFF) * w10
                        + ((c01 >>> 16) & 0xFF) * w01 + ((c11 >>> 16) & 0xFF) * w11 + 32768) >>> 16;
                int g = (((c00 >>> 8) & 0xFF) * w00 + ((c10 >>> 8) & 0xFF) * w10
                        + ((c01 >>> 8) & 0xFF) * w01 + ((c11 >>> 8) & 0xFF) * w11 + 32768) >>> 16;
                int b = ((c00 & 0xFF) * w00 + (c10 & 0xFF) * w10
                        + (c01 & 0xFF) * w01 + (c11 & 0xFF) * w11 + 32768) >>> 16;
                dstPx[dstRow + x] = (a << 24) | (r << 16) | (g << 8) | b;
            }
        }
        Bitmap out = Bitmap.createBitmap(dstW, dstH, Bitmap.Config.ARGB_8888);
        out.setDensity(src.getDensity());
        out.setPixels(dstPx, 0, dstW, 0, 0, dstW, dstH);
        if (!src.hasAlpha()) {
            out.setHasAlpha(false);
        }
        out.setPremultiplied(false);
        return out;
    }

    private Bitmap transformBitmap(Bitmap raw, boolean wantMutable) {
        Bitmap current = raw;
        if (desiredWidth != current.getWidth() || desiredHeight != current.getHeight()) {
            Bitmap scaled = unpremultipliedRequired
                    ? scaleStraight(current, desiredWidth, desiredHeight)
                    : Bitmap.createScaledBitmap(current, desiredWidth, desiredHeight, true);
            if (!current.hasAlpha()) {
                scaled.setHasAlpha(false);
            }
            if (current != raw) {
                current.recycle();
            }
            current = scaled;
        }
        if (cropRect != null) {
            Bitmap cropped;
            if (unpremultipliedRequired) {
                cropped = Bitmap.createBitmap(
                        cropRect.width(), cropRect.height(), Bitmap.Config.ARGB_8888);
                cropped.setDensity(current.getDensity());
                int[] sub = new int[cropRect.width() * cropRect.height()];
                current.getPixels(
                        sub, 0, cropRect.width(),
                        cropRect.left, cropRect.top, cropRect.width(), cropRect.height());
                cropped.setPixels(
                        sub, 0, cropRect.width(), 0, 0, cropRect.width(), cropRect.height());
                if (!current.hasAlpha()) {
                    cropped.setHasAlpha(false);
                }
            } else {
                cropped = Bitmap.createBitmap(
                        current, cropRect.left, cropRect.top, cropRect.width(), cropRect.height());
                if (!current.hasAlpha()) {
                    cropped.setHasAlpha(false);
                }
            }
            if (current != raw) {
                current.recycle();
            }
            current = cropped;
        }
        if (postProcessor != null) {
            Bitmap mutableWork = current.copy(Bitmap.Config.ARGB_8888, true);
            if (current != raw) {
                current.recycle();
            }
            mutableWork.setHasAlpha(true);
            Canvas canvas = new Canvas(mutableWork);
            int format = postProcessor.onPostProcess(canvas);
            if (format == PixelFormat.OPAQUE) {
                mutableWork.setHasAlpha(false);
            }
            current = mutableWork;
        }
        Bitmap.Config targetCfg = decodeAsAlphaMask
                ? Bitmap.Config.ALPHA_8
                : (memorySizePolicy == MEMORY_POLICY_LOW_RAM && !current.hasAlpha()
                        ? Bitmap.Config.RGB_565
                        : Bitmap.Config.ARGB_8888);
        if (current.getConfig() != targetCfg || (wantMutable && !current.isMutable())) {
            Bitmap converted = current.copy(targetCfg, wantMutable);
            if (current != raw) {
                current.recycle();
            }
            current = converted;
        } else if (!wantMutable && current.isMutable()) {
            if (current != raw) {
                current.freeze();
            } else {
                current = current.copy(targetCfg, false);
            }
        }
        Resources res = source.getResources();
        if (res != null && source.getSourceDensity() != Bitmap.DENSITY_NONE
                && desiredWidth == intrinsicWidth && desiredHeight == intrinsicHeight
                && cropRect == null) {
            int srcDpi = source.getSourceDensity();
            int dstDpi = res.getDisplayMetrics().densityDpi;
            if (srcDpi > 0 && dstDpi > 0 && srcDpi != dstDpi) {
                int sw = Math.max(1, (current.getWidth() * dstDpi + srcDpi / 2) / srcDpi);
                int sh = Math.max(1, (current.getHeight() * dstDpi + srcDpi / 2) / srcDpi);
                if (sw != current.getWidth() || sh != current.getHeight()) {
                    Bitmap scaled = (unpremultipliedRequired
                            && targetCfg == Bitmap.Config.ARGB_8888)
                            ? scaleStraight(current, sw, sh)
                            : Bitmap.createScaledBitmap(current, sw, sh, true);
                    scaled.setDensity(dstDpi);
                    if (!current.hasAlpha() && targetCfg != Bitmap.Config.RGB_565) {
                        scaled.setHasAlpha(false);
                    }
                    Bitmap finalBmp;
                    if (scaled.getConfig() == targetCfg && !wantMutable) {
                        scaled.freeze();
                        finalBmp = scaled;
                    } else {
                        finalBmp = scaled.copy(targetCfg, wantMutable);
                        scaled.recycle();
                    }
                    if (current != raw) {
                        current.recycle();
                    }
                    current = finalBmp;
                }
                current.setDensity(dstDpi);
            }
        }
        if (unpremultipliedRequired && current.getConfig() == Bitmap.Config.ARGB_8888) {
            current.setPremultiplied(false);
        }
        return current;
    }
}
