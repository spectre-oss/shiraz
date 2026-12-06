// SPDX-License-Identifier: GPL-3.0-only

import android.graphics.ImageFormat;
import android.graphics.Rect;
import android.hardware.camera2.CameraAccessException;
import android.hardware.camera2.CameraCharacteristics;
import android.hardware.camera2.CameraDevice;
import android.hardware.camera2.CameraManager;
import android.hardware.camera2.CameraMetadata;
import android.hardware.camera2.params.StreamConfigurationMap;
import android.os.Handler;
import android.os.Looper;
import android.util.Size;
import java.util.Arrays;
import shiraz.runtime.NativeCapture;

public final class CameraManagerSmoke {
    private static void check(boolean cond, String msg) {
        if (!cond) {
            throw new AssertionError(msg);
        }
    }

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        CameraManager mgr = new CameraManager();
        int expectedCount = 0;
        try {
            expectedCount = Math.max(0, NativeCapture.cameraCount());
        } catch (LinkageError | SecurityException ignored) {
            expectedCount = 0;
        }

        String[] ids = mgr.getCameraIdList();
        check(ids != null, "camera id list non-null");
        check(ids.length == expectedCount,
                "cameraIdList length=" + ids.length + " expected=" + expectedCount);

        for (int i = 0; i < expectedCount; i++) {
            String expectedId = String.valueOf(i);
            check(expectedId.equals(ids[i]), "id[" + i + "] == " + expectedId);
        }

        for (String badId : new String[] {"99", "00", "-1", ""}) {
            boolean caught = false;
            try {
                mgr.getCameraCharacteristics(badId);
            } catch (IllegalArgumentException expected) {
                caught = true;
            }
            check(caught, "unknown camera id rejected: " + badId);
        }

        boolean caughtNull = false;
        try {
            mgr.getCameraCharacteristics(null);
        } catch (IllegalArgumentException expected) {
            caughtNull = true;
        }
        check(caughtNull, "null camera id rejected");

        CameraDevice.StateCallback dummyCb = new CameraDevice.StateCallback() {
            @Override
            public void onOpened(CameraDevice camera) {}

            @Override
            public void onDisconnected(CameraDevice camera) {}

            @Override
            public void onError(CameraDevice camera, int error) {}
        };

        if (expectedCount > 0) {
            CameraCharacteristics chars = mgr.getCameraCharacteristics("0");
            check(chars != null, "characteristics non-null");
            Integer facing = chars.get(CameraCharacteristics.LENS_FACING);
            check(facing != null && facing.intValue() == CameraMetadata.LENS_FACING_FRONT,
                    "LENS_FACING_FRONT");
            Integer orient = chars.get(CameraCharacteristics.SENSOR_ORIENTATION);
            check(orient != null && orient.intValue() == 0, "SENSOR_ORIENTATION");
            Integer hwLevel = chars.get(CameraCharacteristics.INFO_SUPPORTED_HARDWARE_LEVEL);
            check(hwLevel != null
                            && hwLevel.intValue() == CameraMetadata.INFO_SUPPORTED_HARDWARE_LEVEL_LEGACY,
                    "INFO_SUPPORTED_HARDWARE_LEVEL_LEGACY");
            Boolean flash = chars.get(CameraCharacteristics.FLASH_INFO_AVAILABLE);
            check(flash != null && !flash.booleanValue(), "FLASH_INFO_AVAILABLE false");
            Rect active = chars.get(CameraCharacteristics.SENSOR_INFO_ACTIVE_ARRAY_SIZE);
            check(active != null && active.width() == 640 && active.height() == 480,
                    "active array 640x480");
            int[] caps = chars.get(CameraCharacteristics.REQUEST_AVAILABLE_CAPABILITIES);
            check(caps != null && caps.length == 1
                            && caps[0] == CameraMetadata.REQUEST_AVAILABLE_CAPABILITIES_BACKWARD_COMPATIBLE,
                    "REQUEST_AVAILABLE_CAPABILITIES");

            StreamConfigurationMap map =
                    chars.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP);
            check(map != null, "StreamConfigurationMap non-null");
            Size[] yuvSizes = map.getOutputSizes(ImageFormat.YUV_420_888);
            check(yuvSizes != null && yuvSizes.length == 1
                            && yuvSizes[0].getWidth() == 640 && yuvSizes[0].getHeight() == 480,
                    "YUV_420_888 size 640x480: " + Arrays.toString(yuvSizes));
            Size[] jpegSizes = map.getOutputSizes(ImageFormat.JPEG);
            check(jpegSizes != null && jpegSizes.length == 1, "JPEG size present");

            boolean openBlocked = false;
            try {
                mgr.openCamera("0", dummyCb, new Handler(Looper.getMainLooper()));
            } catch (CameraAccessException expected) {
                openBlocked = expected.getReason() == CameraAccessException.CAMERA_DISABLED;
            }
            check(openBlocked, "openCamera throws CAMERA_DISABLED");

            boolean torchBlocked = false;
            try {
                mgr.setTorchMode("0", true);
            } catch (CameraAccessException expected) {
                torchBlocked = expected.getReason() == CameraAccessException.CAMERA_DISABLED;
            }
            check(torchBlocked, "setTorchMode throws CAMERA_DISABLED");
        } else {
            boolean unknownOpen = false;
            try {
                mgr.openCamera("0", dummyCb, new Handler(Looper.getMainLooper()));
            } catch (IllegalArgumentException expected) {
                unknownOpen = true;
            }
            check(unknownOpen, "openCamera unknown id 0 when count == 0");
        }

        System.out.println("CAMERA_MANAGER_SMOKE_OK");
    }
}
