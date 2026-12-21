// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime;

import android.graphics.Bitmap;
import android.graphics.Color;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.util.Properties;

public final class CameraImageChecks {
    private static void check(boolean value, String message) {
        if (!value) throw new AssertionError(message);
    }

    public static void run(File home, CapturePermissions policy, Properties manifest) {
        Bitmap image = Bitmap.createBitmap(8, 8, Bitmap.Config.ARGB_8888);
        image.eraseColor(Color.RED);
        ByteArrayOutputStream png = new ByteArrayOutputStream();
        try {
            check(image.compress(Bitmap.CompressFormat.PNG, 100, png), "encode test image");
        } finally {
            image.recycle();
        }
        int[] pixels = CameraInput.decode(png.toByteArray());
        check(pixels != null && pixels.length == 2 + 640 * 480, "bounded camera frame");
        check(pixels[2] == Color.WHITE && pixels[2 + 240 * 640 + 320] == Color.RED, "letterbox");
        policy.selectImage(pixels);
        check(policy.granted(CapturePermissions.CAMERA) && CameraInput.count() == 1, "selected image available");
        try {
            CapturePermissions.authorize(CapturePermissions.CAMERA);
            throw new AssertionError("image incorrectly granted a real webcam");
        } catch (SecurityException expected) { }
        check(!new CapturePermissions(home, "Test", manifest).granted(CapturePermissions.CAMERA),
                "image persisted a host camera permission");
        long lease = policy.begin(CapturePermissions.CAMERA, new Runnable() {
            @Override public void run() { }
        });
        try (CameraInput camera = CameraInput.open(policy)) {
            int[] first = camera.frame(true);
            first[2] = Color.GREEN;
            check(camera.frame(true)[2] == Color.WHITE && camera.size()[0] == 640,
                    "private immutable source for callbacks");
            policy.end(lease);
            check(camera.frame(true) == null && !policy.granted(CapturePermissions.CAMERA),
                    "closing the last consumer drops the image");
        }
        policy.selectImage(pixels);
        policy.setForeground(false);
        policy.setForeground(true);
        check(policy.cameraImage() == null && !policy.granted(CapturePermissions.CAMERA),
                "deactivation clears the selected image");
        policy.selectImage(pixels);
        policy.revoke(CapturePermissions.CAMERA);
        check(policy.cameraImage() == null, "revocation clears the selected image");
        System.out.println("CAMERA_SELECTED_IMAGE_OK");
    }

    private CameraImageChecks() {}
}
