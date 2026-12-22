// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime;

import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.RectF;
import android.os.SystemClock;

/** An Android camera session has either a real device or one explicitly chosen still image. */
public final class CameraInput implements AutoCloseable {
    private final CapturePermissions policy;
    private final long handle;
    private volatile int[] still;
    private volatile boolean closed;
    private long nextFrame;
    private long stalledSince, darkSince;
    private boolean darkReported;

    private CameraInput(CapturePermissions policy, int[] frame) {
        this.policy = policy;
        still = frame;
        handle = frame == null ? NativeCapture.cameraOpen() : 0;
    }

    public static CameraInput open(CapturePermissions policy) {
        int[] selected;
        synchronized (policy) {
            policy.require(CapturePermissions.CAMERA);
            selected = policy.cameraImage();
        }
        // Never switch a still session to a real camera, even after hotplug.
        return new CameraInput(policy, selected);
    }

    public static int count() {
        CapturePermissions permissions = CapturePermissions.current();
        return permissions != null && permissions.cameraImage() != null ? 1 : NativeCapture.cameraCount();
    }

    public int[] size() {
        if (closed) throw new IllegalStateException("Camera closed");
        return handle == 0 ? new int[]{640, 480} : NativeCapture.cameraSize(handle);
    }

    public int[] frame(boolean snapshot) {
        if (closed) return null;
        if (handle != 0) {
            if (snapshot) return NativeCapture.cameraSnapshot(handle);
            int[] frame = NativeCapture.cameraFrame(handle);
            long now = SystemClock.uptimeMillis();
            if (frame == null) {
                if (stalledSince == 0) stalledSince = now;
                if (now - stalledSince > 3000) throw new IllegalStateException("Camera stopped delivering frames");
                return null;
            }
            stalledSince = 0;
            // Some privacy shutters and inactive virtual devices send valid
            // black frames. Never substitute another camera on the user's behalf.
            if (!darkReported) {
                boolean dark = true;
                int step = Math.max(1, (frame.length - 2) / 257);
                for (int i = 2; i < frame.length; i += step) {
                    if ((frame[i] & 0x00f8f8f8) != 0) {
                        dark = false;
                        break;
                    }
                }
                if (!dark) darkSince = 0;
                else if (darkSince == 0) darkSince = now;
                else if (now - darkSince >= 2000) {
                    policy.cameraDark();
                    darkReported = true;
                }
            }
            return frame;
        }
        // Keep one-shot barcode callbacks working without a busy loop.
        if (!snapshot) {
            long delay = nextFrame - SystemClock.uptimeMillis();
            if (delay > 0) SystemClock.sleep(Math.min(delay, 100));
            nextFrame = SystemClock.uptimeMillis() + 100;
        }
        int[] image = still;
        if (closed || image == null || policy.cameraImage() != image) return null;
        return image.clone();
    }

    @Override public synchronized void close() {
        if (closed) return;
        closed = true;
        still = null;
        if (handle != 0) NativeCapture.close(handle);
    }

    /** Decode off the UI thread, retain only the fitted pixels, and omit metadata. */
    static int[] decode(byte[] bytes) {
        BitmapFactory.Options options = new BitmapFactory.Options();
        options.inJustDecodeBounds = true;
        BitmapFactory.decodeByteArray(bytes, 0, bytes.length, options);
        if (options.outWidth < 1 || options.outHeight < 1
                || (long) options.outWidth * options.outHeight > 16L * 1024 * 1024) return null;
        options.inJustDecodeBounds = false;
        options.inSampleSize = Math.max(1, Math.max(options.outWidth / 640, options.outHeight / 480));
        Bitmap source = BitmapFactory.decodeByteArray(bytes, 0, bytes.length, options);
        if (source == null) return null;
        Bitmap output = Bitmap.createBitmap(640, 480, Bitmap.Config.ARGB_8888);
        try {
            float scale = Math.min(1, Math.min(640f / source.getWidth(), 480f / source.getHeight()));
            float halfX = source.getWidth() * scale / 2, halfY = source.getHeight() * scale / 2;
            output.eraseColor(Color.WHITE);
            new Canvas(output).drawBitmap(source, null, new RectF(320 - halfX, 240 - halfY,
                    320 + halfX, 240 + halfY), new Paint(Paint.FILTER_BITMAP_FLAG));
            int[] frame = new int[2 + 640 * 480];
            frame[0] = 640;
            frame[1] = 480;
            output.getPixels(frame, 2, 640, 0, 0, 640, 480);
            return frame;
        } finally {
            source.recycle();
            output.recycle();
        }
    }
}
