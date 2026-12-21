// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.graphics.Bitmap;
import android.graphics.ImageFormat;
import android.graphics.Point;
import android.media.Image;
import android.os.DeadObjectException;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import java.io.File;
import java.nio.ByteBuffer;
import java.nio.file.Files;
import java.util.Arrays;
import java.util.Base64;
import java.util.BitSet;
import static shiraz.runtime.gms.PlayServicesSmoke.*;

public final class PlayBarcodeSmoke {
    static final class Frame {
        final int width, height, format;
        final byte[] y;
        final String text;

        Frame(int w, int h, int format, String text, String bits) {
            this.format = format;
            this.text = text;
            int scale = h == 1 || h > 50 ? 2 : 4;
            int vertical = h == 1 ? 64 : scale;
            width = w * scale + 40;
            height = h * vertical + 40;
            y = new byte[width * height];
            Arrays.fill(y, (byte) 255);
            BitSet black = BitSet.valueOf(Base64.getDecoder().decode(bits));
            for (int i = black.nextSetBit(0); i >= 0; i = black.nextSetBit(i + 1)) {
                int start = (20 + i / w * vertical) * width + 20 + i % w * scale;
                for (int j = 0; j < vertical; j++, start += width) Arrays.fill(y, start, start + scale, (byte) 0);
            }
        }

        ByteBuffer buffer() {
            ByteBuffer input = ByteBuffer.allocateDirect(y.length + 3);
            input.position(3);
            input.put(y);
            input.position(3);
            return input.asReadOnlyBuffer();
        }
    }

    // Fixed test vectors from ZXing 3.6.0 MultiFormatWriter at native size.
    // The string stores row-major dark modules as Base64 of BitSet.toByteArray().
    static final Frame[] FRAMES = {
        new Frame(144, 1, 1, "Shiraz123",
                "YAm7yFBYkpeGveVsTtPJ07gG"),
        new Frame(113, 1, 2, "SHIRAZ",
                "IG21ppXVslbTSstWaQs="),
        new Frame(101, 1, 4, "SHIRAZ",
                "oN6aJo02rch1qVi9"),
        new Frame(81, 1, 8, "12345",
                "oEk1lTZVSyslDQ=="),
        new Frame(14, 14, 16, "Shiraz",
                "VVW1v/pkvKlOT5zfJNat1lpb1x2s6cr/Dw=="),
        new Frame(104, 1, 32, "5901234123457",
                "ULTcTPZy1WwT6uQiBQ=="),
        new Frame(76, 1, 64, "96385074",
                "ULTea1e5U6RT"),
        new Frame(127, 1, 128, "123456789012",
                "oC7quIvi4qio47o4uqjjAg=="),
        new Frame(33, 33, 256, "https://shiraz.example/hello",
                "AAAAAAAAAAAAAAAAAAAAAAB/bvwBgjAIAnQ50wXo6qUL0FVTFyDIqCDAX1V/AAClAADj/jAAKhjxAaRN4gawLCwJgGZREKC"
                + "mFRFAVjVugM7htwD1fV8AAB4jAPy1VAQICo4I0EX7DaDL/TBAl7xYgKCrjgB/EyMB"),
        new Frame(104, 1, 512, "036000291452",
                "UKxXj8Vi1eYy6+Q2BQ=="),
        new Frame(60, 1, 1024, "04252614",
                "UC7ZydYzVQ=="),
        new Frame(163, 88, 2048, "Shiraz",
                "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
                + "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
                + "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
                + "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
                + "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
                + "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
                + "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
                + "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
                + "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA/yq++qwYyLDw6uEvSgAAAAAAAAD4V/HVZ8V"
                + "AhoVXD39RAgAAAAAAAMC/iq8+KwYyLLx6+IsSAAAAAAAAAP5VfPVZMZBh4dXDX5QAAAAAAAAA8K/iK8ZTiM9mrwT+ogQAAA"
                + "AAAACAfxVfMZ5CfDZ7JfAXJQAAAAAAAAD8q/iK8RTis9krgb8oAQAAAAAAAOBfxVeMpxCfzV4J/EUJAAAAAAAAAP8qrn6Em"
                + "xuftOLjL0oAAAAAAAAA+Fdx9SPc3PikFR9/UQIAAAAAAADAv4qrH+Hmxiet+PiLEgAAAAAAAAD+VVz9CDc3PmnFx1+UAAAA"
                + "AAAAAPCvYj3fLIJ0OPU8/qIEAAAAAAAAgH8V6/lmEaTDqefxFyUAAAAAAAAA/KtYzzeLIB1OPY+/KAEAAAAAAADgX8V6vlk"
                + "E6XDqefxFCQAAAAAAAAD/KtYhJL6pD/M65y9KAAAAAAAAAPhXsQ4h8U19mNc5f1ECAAAAAAAAwL+KdQiJb+rDvM75ixIAAA"
                + "AAAAAA/lWsQ0h8Ux/mdc5flAAAAAAAAADwr+L1QlyD8WSvh/6iBAAAAAAAAIB/Fa8X4hqMJ3s99BclAAAAAAAAAPyreL0Q1"
                + "2A82euhvygBAAAAAAAA4F/F64W4BuPJXg/9RQkAAAAAAAAA/you943ueRez3OMvSgAAAAAAAAD4V3G5b3TPu5jlHn9RAgAA"
                + "AAAAAMC/ist9o3vexSz3+IsSAAAAAAAAAP5VXO4b3fMuZrnHX5Q="),
        new Frame(15, 15, 4096, "Shiraz",
                "NJZ0QoPU//eAQV+5qFHVKfr2VQI2/yt7xim07A=="),
        new Frame(37, 37, 256, "WIFI:T:WPA;S:local-example;P:fixture-only;;",
                "AAAAAAAAAAAAAAAAAAAAAAAAAH9PxR8gCCcJAnSpI12ALpapC9DFt3QBgtSOIMBfVfUHAJjlAABb0lIQQKLcJQKwz44ZgII"
                + "AywCAZ4gVAQysiweA1XmmBQCpAvIAYbkdHuDUHXECfNt3XICHFLQPcI0AXwEAaiEywJ/7VwAI8vpYAF1Z/Q2g63CmAnRxvn"
                + "aAoESiC/A3jX0="),
        new Frame(29, 29, 256, "tel:+12025550144",
                "AAAAAAAAAAAAAAAAAAAAf8gfIGgKAnRJXYCurQvQxXQBgq4gwF/1BwDgAADfswrAF+ECmEk6gI3KAzAdjwAAHjbAXzQDCMI"
                + "gAF35AqDrJQF0xQKAoI0C8Nef"),
        new Frame(29, 29, 256, "hello from Shiraz",
                "AAAAAAAAAAAAAAAAAAAAf8QfIKgIAnQ9XYAupgvQ1XQBgp4gwF/1BwA4AADLzA3AMCcDBO9agF/gDSBuGAAA+inAX/wDCII"
                + "EAF02GKDr8QJ0+VWAoAUA8Jet"),
        new Frame(33, 33, 256, "mailto:local@example.invalid",
                "AAAAAAAAAAAAAAAAAAAAAAB/Qv0BgjYLAnQ51gXo2qML0EVTFyCouiDAX1V/AABAAADf96oAOhXSAEANcwY4udYMUKZzF2D"
                + "1JQlAFnxpgBTCzwBp/98AAFYjAPwF1AYIsooI0FX/D6Ar1TpAVzxSgKBGmQB/ZdQB"),
        new Frame(29, 29, 256, "geo:48.2,16.3",
                "AAAAAAAAAAAAAAAAAAAAf90fIIgJAnQtXYCuqQvQlXQBgrwgwF/1BwDAAABPPxcg8+ICgD1ggJ4cCeAslQAAagrAn8kBCCJ"
                + "kAF0yDaBrlgF03QKAoCwJ8Jd8"),
        new Frame(33, 33, 256, "SMSTO:+12025550124:hello",
                "AAAAAAAAAAAAAAAAAAAAAAB/ofwBgnIIAnRN1AXouqUL0GVJFyDoqCDAX1V/AADGAABzFOkBfIA1AxQdTgDQmBwCwJ1QCqD"
                + "mXicAFLYaAIRnowBfER8BAI7jA/wRVQAIiowH0JXxB6CLmjhAl1YpgKAIfAB/Hc4B"),
        new Frame(45, 45, 256, "BEGIN:VCARD\nVERSION:3.0\nFN:Local Example\nEMAIL:demo@example.invalid\nTEL:+12025550144\nEND:VCARD",
                "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAB/2UrWHyDoriwIAnTx2zpdgC4iZqYL0PXuZ3QBgpIIqiDAX1VV9QcA6KQoAABnR5v"
                + "5GaDVTPOTA/wrrz5ogEOCoOQJAKxLmV8AXqz98wUA32T/ywS47YjkWgBqohTwD0AkUFMfALg5s+9BANkhojoNEJ3LEXcBDi"
                + "h5qgHA2f2vJwVQ4eJCUgBJpAxhFUA0mGsdAIw78+tNAMaDDEwJMKdLGf8BACZ5IgbAn62r1gUIygjoiABd5BT/B6BLlGOCA"
                + "XQ98tJNgKCSrKAB8LdLPVMB"),
        new Frame(45, 45, 256, "BEGIN:VEVENT\nSUMMARY:Meeting\nDTSTART:20250422T123000Z\nDTEND:20250422T130000Z\nEND:VEVENT",
                "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAB/IcnTHyAoB2MKAnRNqENdgK6L6KYL0GUVfXUBgg46jCDAX1VV9QcAYHVjAABzNE6"
                + "SHqAhLH6uAZQLBusqgNIpOzQOEJT2IL4ABipi5yZAdL9wvwC4dRWHLADJNU7MAeBkLDJkAogVzqoTAEwp+fAKwIf2RL4BLC"
                + "qitCYAOP6otgCQTFkDJABrs09sGSAWHHJjAmAPjiIWAIJqEQwOMOaGxB8BAC5mJy7An3+g1AAIalGPqABdt0z0G6AL7HJsA"
                + "3QBgtIbgKBpdYIH8JcGwo4B")
    };

    static IBinder create(Client app, boolean mlKit, int mask) throws Exception {
        return create(app, mlKit, mask, false);
    }

    static IBinder create(Client app, boolean mlKit, int mask, boolean all) throws Exception {
        IBinder creator = mlKit ? new MlKitBarcodeCreator() : new BarcodeCreator();
        try (Call call = new Call(creator)) {
            call.data.writeStrongBinder(new LocalObject(app));
            int options = object(call.data);
            integer(call.data, mlKit ? 1 : 2, mask);
            if (mlKit) integer(call.data, 2, all ? 1 : 0);
            end(call.data, options);
            IBinder detector = call.send(1).readStrongBinder();
            check(detector != null, "detector");
            return detector;
        }
    }

    static void scan(IBinder detector, Frame frame, boolean mlKit, Object input, int format,
                     int rotation, int width, boolean expect) throws Exception {
        try (Call call = new Call(detector)) {
            call.data.writeStrongBinder(new LocalObject(input));
            int meta = object(call.data);
            integer(call.data, 1, mlKit ? format : 1);
            integer(call.data, 2, width);
            integer(call.data, 3, frame.height);
            integer(call.data, mlKit ? 4 : 6, rotation);
            end(call.data, meta);
            Parcel reply = call.send(mlKit ? 3 : format == -1 ? 2 : 1);
            int count = reply.readInt();
            check(count == (expect ? 1 : 0), "count " + count + " format " + frame.format + " rotation " + rotation);
            if (expect) {
                SafeParcel barcode = SafeParcel.required(reply);
                check(barcode.integer(mlKit ? 1 : 2, -1) == frame.format, "format " + frame.format);
                check(frame.text.equals(barcode.string(3)), "value mismatch " + frame.format);
                Point[] corners = barcode.parcelables(mlKit ? 5 : 6, Point.CREATOR, 64);
                check(corners != null && corners.length > 0, "missing corners " + frame.format);
                for (Point point : corners) {
                    check(point != null && point.x >= 0 && point.y >= 0 && point.x < Math.max(width, frame.height)
                            && point.y < Math.max(width, frame.height), "point bounds");
                }
                if (frame.format == 256) detail(barcode, frame.text, mlKit);
            }
            reply.enforceNoDataAvail();
        }
    }

    private static void detail(SafeParcel barcode, String text, boolean mlKit) {
        int type = barcode.integer(mlKit ? 6 : 5, -1);
        int start = mlKit ? 1 : 2;
        if (text.startsWith("https:")) {
            check(type == 8 && text.equals(barcode.object(11).string(start + 1)), "link");
        } else if (text.startsWith("WIFI:")) {
            SafeParcel wifi = barcode.object(10);
            check(type == 9 && "local-example".equals(wifi.string(start)) && wifi.integer(start + 2, 0) == 2, "wifi");
        } else if (text.startsWith("tel:")) {
            check(type == 4 && text.substring(4).equals(barcode.object(8).string(start + 1)), "phone");
        } else if (text.startsWith("mailto:")) {
            check(type == 2 && text.substring(7).equals(barcode.object(7).string(start + 1)), "email");
        } else if (text.startsWith("geo:")) {
            check(type == 10 && Double.longBitsToDouble(barcode.object(12).number(start, 0L)) == 48.2, "coordinates");
        } else if (text.startsWith("SMSTO:")) {
            check(type == 6 && "hello".equals(barcode.object(9).string(start)), "message");
        } else if (text.startsWith("BEGIN:VCARD")) {
            check(type == 1 && "Local Example".equals(barcode.object(14).object(start).string(start)), "contact");
        } else if (text.startsWith("BEGIN:VEVENT")) {
            SafeParcel time = barcode.object(13).object(start + 5);
            check(type == 11 && time.integer(start, 0) == 2025 && time.integer(start + 3, -1) == 12, "calendar");
        } else check(type == 7, "plain text");
    }

    static Image image(final Frame frame) {
        final ByteBuffer y = ByteBuffer.allocate(2 * frame.y.length + frame.height * 7);
        for (int i = 0; i < frame.y.length; i++) y.put(2 * i + (i / frame.width) * 7, frame.y[i]);
        return new Image() {
            @Override public int getWidth() { return frame.width; }
            @Override public int getHeight() { return frame.height; }
            @Override public int getFormat() { return ImageFormat.YUV_420_888; }
            @Override public long getTimestamp() { return 0L; }
            @Override public Plane[] getPlanes() {
                return new Plane[]{new Plane() {
                    @Override public int getRowStride() { return 2 * frame.width + 7; }
                    @Override public int getPixelStride() { return 2; }
                    @Override public ByteBuffer getBuffer() { return y.asReadOnlyBuffer(); }
                }};
            }
            @Override public void close() { throw new AssertionError("caller owns image"); }
        };
    }

    private static void exercise(Client app, boolean kit) throws Exception {
        for (Frame frame : FRAMES) {
            IBinder detector = create(app, kit, frame.format);
            ByteBuffer pixels = frame.buffer();
            if (kit) try (Call init = new Call(detector)) { init.send(1); }
            scan(detector, frame, kit, pixels, ImageFormat.NV21, 0, frame.width, true);
            check(pixels.position() == 3 && pixels.remaining() == frame.y.length, "consumed frame");
            try (Call close = new Call(detector)) { close.send(kit ? 2 : 3); }
            check(!detector.isBinderAlive(), "close");
            try {
                scan(detector, frame, kit, pixels, ImageFormat.NV21, 0, frame.width, true);
                throw new AssertionError("stale detector");
            } catch (DeadObjectException expected) { }
        }
        Frame frame = FRAMES[8];
        IBinder reader = create(app, kit, 0);
        if (kit) {
            try {
                scan(reader, frame, true, frame.buffer(), ImageFormat.NV21, 0, frame.width, true);
                throw new AssertionError("scan before init");
            } catch (IllegalStateException expected) { }
            try (Call init = new Call(reader)) { init.send(1); }
            scan(reader, frame, true, image(frame), ImageFormat.YUV_420_888, 0, frame.width, true);
            int row = (frame.width + 15) & ~15;
            ByteBuffer padded = ByteBuffer.allocate(row * frame.height);
            for (int i = 0; i < frame.height; i++) {
                padded.position(i * row);
                padded.put(frame.y, i * frame.width, frame.width);
            }
            padded.rewind();
            scan(reader, frame, true, padded, ImageFormat.YV12, 0, frame.width, true);
            IBinder all = create(app, true, 16, true);
            try (Call init = new Call(all)) { init.send(1); }
            scan(all, frame, true, frame.buffer(), ImageFormat.NV21, 0, frame.width, true);
            try (Call close = new Call(all)) { close.send(2); }
        }
        for (int rotation : new int[]{1, 2, 3, 90, 180, 270}) {
            scan(reader, frame, kit, frame.buffer(), ImageFormat.NV21, rotation, frame.width, true);
        }
        int[] pixels = new int[frame.y.length];
        for (int i = 0; i < pixels.length; i++) pixels[i] = frame.y[i] == 0 ? 0xff000000 : 0xffffffff;
        Bitmap image = Bitmap.createBitmap(pixels, frame.width, frame.height, Bitmap.Config.ARGB_8888);
        try {
            scan(reader, frame, kit, image, -1, 0, frame.width, true);
        } finally { image.recycle(); }
        scan(reader, frame, kit, ByteBuffer.allocate(2), ImageFormat.NV21, 0, frame.width, false);
        scan(reader, frame, kit, frame.buffer(), ImageFormat.NV21, 4, frame.width, false);
        scan(reader, frame, kit, frame.buffer(), ImageFormat.NV21, 0, Integer.MAX_VALUE, false);
        scan(reader, frame, kit, ByteBuffer.allocate(frame.y.length), ImageFormat.NV21, 0, frame.width, false);
        scan(reader, frame, kit, "file:///never-read", ImageFormat.NV21, 0, frame.width, false);
        try (Call close = new Call(reader)) { close.send(kit ? 2 : 3); }
        IBinder wrong = create(app, kit, 16);
        if (kit) try (Call init = new Call(wrong)) { init.send(1); }
        scan(wrong, frame, kit, frame.buffer(), ImageFormat.NV21, 0, frame.width, false);
        try (Call close = new Call(wrong)) { close.send(kit ? 2 : 3); }
    }

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        File dir = Files.createTempDirectory(new File("build").toPath(), "barcode-test-").toFile();
        try (Client client = new Client(dir)) {
            exercise(client, false);
            exercise(client, true);
            check(dir.list().length == 0, "scanner stored data");
            try {
                client.getClass().getClassLoader().loadClass("com.google.zxing.MultiFormatReader");
                throw new AssertionError("replaced guest barcode SDK");
            } catch (ClassNotFoundException expected) { }
        } finally {
            Looper.shirazShutdownMain();
            Files.delete(dir.toPath());
        }
        System.out.println("PLAY_BARCODE_OK");
    }
}
