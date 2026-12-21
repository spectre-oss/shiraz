// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.graphics.Bitmap;
import android.graphics.ImageFormat;
import android.media.Image;
import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.Collections;
import java.util.EnumMap;
import java.util.EnumSet;
import java.util.List;
import java.util.Map;
import shiraz.internal.zxing.BarcodeFormat;
import shiraz.internal.zxing.BinaryBitmap;
import shiraz.internal.zxing.DecodeHintType;
import shiraz.internal.zxing.LuminanceSource;
import shiraz.internal.zxing.MultiFormatReader;
import shiraz.internal.zxing.NotFoundException;
import shiraz.internal.zxing.PlanarYUVLuminanceSource;
import shiraz.internal.zxing.RGBLuminanceSource;
import shiraz.internal.zxing.Result;
import shiraz.internal.zxing.common.HybridBinarizer;
import shiraz.internal.zxing.multi.GenericMultipleBarcodeReader;

/** Only synchronous reads of buffers the caller supplied. No camera, files or URL access. */
final class BarcodeReader {
    private static final int MAX_PIXELS = 4096 * 2160;
    private static final int MAX_RESULTS = 16;
    // Bit position in the Android Vision and ML Kit format mask.
    private static final BarcodeFormat[] FORMATS = {
        BarcodeFormat.CODE_128, BarcodeFormat.CODE_39, BarcodeFormat.CODE_93, BarcodeFormat.CODABAR,
        BarcodeFormat.DATA_MATRIX, BarcodeFormat.EAN_13, BarcodeFormat.EAN_8, BarcodeFormat.ITF,
        BarcodeFormat.QR_CODE, BarcodeFormat.UPC_A, BarcodeFormat.UPC_E, BarcodeFormat.PDF_417, BarcodeFormat.AZTEC
    };
    private final EnumSet<BarcodeFormat> formats = EnumSet.noneOf(BarcodeFormat.class);

    BarcodeReader(int mask) {
        for (int i = 0; i < FORMATS.length; i++) {
            if (mask == 0 || (mask & (1 << i)) != 0) formats.add(FORMATS[i]);
        }
    }

    static int format(BarcodeFormat format) {
        for (int i = 0; i < FORMATS.length; i++) if (FORMATS[i] == format) return 1 << i;
        throw new IllegalArgumentException("Unrecognized barcode format");
    }

    private static boolean valid(int width, int height) {
        return width >= 1 && height >= 1 && width <= 8192 && height <= 8192 && (long) width * height <= MAX_PIXELS;
    }

    private static LuminanceSource bitmap(Bitmap bitmap) {
        int width = bitmap.getWidth(), height = bitmap.getHeight();
        if (!valid(width, height) || bitmap.isRecycled()) return null;
        int[] pixels = new int[width * height];
        bitmap.getPixels(pixels, 0, width, 0, 0, width, height);
        return new RGBLuminanceSource(width, height, pixels);
    }

    private static LuminanceSource luma(Object image, int format, int width, int height) {
        if (format == -1 && image instanceof Bitmap) return bitmap((Bitmap) image);
        if (!valid(width, height)) return null;
        int row = width, stride = 1;
        ByteBuffer bytes;
        if (format == ImageFormat.YUV_420_888 && image instanceof Image) {
            Image frame = (Image) image;
            if (frame.getFormat() != format || frame.getWidth() != width || frame.getHeight() != height) return null;
            Image.Plane[] planes = frame.getPlanes();
            if (planes == null || planes.length == 0 || planes[0] == null) return null;
            Image.Plane y = planes[0];
            bytes = y.getBuffer().duplicate();
            row = y.getRowStride();
            stride = y.getPixelStride();
        } else if ((format == ImageFormat.NV21 || format == ImageFormat.YV12 || format == ImageFormat.Y8)
                && image instanceof ByteBuffer) {
            bytes = ((ByteBuffer) image).duplicate();
            if (format == ImageFormat.YV12) row = (width + 15) & ~15;
        } else return null;
        long occupied = (long) (width - 1) * stride + 1;
        if (stride < 1 || row < occupied || (long) (height - 1) * row + occupied > bytes.remaining()) return null;
        byte[] y = new byte[width * height];
        if (stride == 1 && row == width) bytes.get(y);
        else {
            int offset = bytes.position();
            for (int j = 0; j < height; j++) {
                int base = offset + j * row;
                if (stride == 1) {
                    bytes.position(base);
                    bytes.get(y, j * width, width);
                } else for (int i = 0; i < width; i++) y[j * width + i] = bytes.get(base + i * stride);
            }
        }
        return source(y, width, height);
    }

    private static LuminanceSource source(byte[] pixels, int width, int height) {
        return new PlanarYUVLuminanceSource(pixels, width, height, 0, 0, width, height, false);
    }

    private static LuminanceSource oriented(LuminanceSource raw, int rotation) {
        if (rotation == 0 || raw == null) return raw;
        if (rotation == 90 || rotation == 180 || rotation == 270) rotation /= 90;
        if (rotation < 1 || rotation > 3) return null;
        int width = raw.getWidth(), height = raw.getHeight();
        byte[] pixels = raw.getMatrix(), out = new byte[width * height];
        for (int y = 0; y < height; y++) {
            for (int x = 0; x < width; x++) {
                int i = y * width + x;
                int destination = rotation == 1 ? x * height + height - 1 - y
                        : rotation == 2 ? out.length - 1 - i : (width - 1 - x) * height + y;
                out[destination] = pixels[i];
            }
        }
        return rotation == 2 ? source(out, width, height) : source(out, height, width);
    }

    List<Result> decode(Object input, SafeParcel meta, boolean mlKit, int method) {
        if (input == null || formats.isEmpty()) return Collections.emptyList();
        int format = mlKit ? meta.integer(1, -1) : method == 1 ? ImageFormat.NV21 : -1;
        int width = meta.integer(2, 0), height = meta.integer(3, 0);
        int rotation = meta.integer(mlKit ? 4 : 6, 0);
        LuminanceSource raw = oriented(luma(input, format, width, height), rotation);
        if (raw == null) return Collections.emptyList();
        Map<DecodeHintType, Object> hints = new EnumMap<DecodeHintType, Object>(DecodeHintType.class);
        hints.put(DecodeHintType.POSSIBLE_FORMATS, formats);
        hints.put(DecodeHintType.ALSO_INVERTED, Boolean.TRUE);
        GenericMultipleBarcodeReader reader = new GenericMultipleBarcodeReader(new MultiFormatReader());
        try {
            Result[] decoded = reader.decodeMultiple(new BinaryBitmap(new HybridBinarizer(raw)), hints);
            List<Result> result = new ArrayList<Result>();
            for (Result item : decoded) {
                if (formats.contains(item.getBarcodeFormat()) && item.getText() != null
                        && item.getText().length() <= 8192) result.add(item);
                if (result.size() >= MAX_RESULTS) break;
            }
            return result;
        } catch (NotFoundException noResult) {
            return Collections.emptyList();
        }
    }
}
