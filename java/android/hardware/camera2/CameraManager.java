// SPDX-License-Identifier: GPL-3.0-only

package android.hardware.camera2;

import android.content.Context;
import android.graphics.ImageFormat;
import android.graphics.Rect;
import android.hardware.camera2.params.SessionConfiguration;
import android.hardware.camera2.params.StreamConfigurationMap;
import android.os.Handler;
import android.util.Size;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.Executor;
import shiraz.runtime.NativeCapture;

public final class CameraManager {
    private static final int DEFAULT_WIDTH = 640;
    private static final int DEFAULT_HEIGHT = 480;

    private final Object mLock = new Object();
    private final Map<AvailabilityCallback, Object> mAvailabilityCallbacks =
            new LinkedHashMap<AvailabilityCallback, Object>();
    private final Map<TorchCallback, Object> mTorchCallbacks =
            new LinkedHashMap<TorchCallback, Object>();

    public CameraManager() {
    }

    public CameraManager(Context context) {
    }

    private static int hostCameraCount() {
        try {
            int count = NativeCapture.cameraCount();
            return count > 0 ? count : 0;
        } catch (LinkageError | SecurityException ignored) {
            return 0;
        }
    }

    private static boolean isValidCameraId(String cameraId, int count) {
        if (cameraId == null || cameraId.isEmpty() || count <= 0) {
            return false;
        }
        if (cameraId.length() > 1 && cameraId.charAt(0) == '0') {
            return false;
        }
        int parsed = 0;
        for (int i = 0; i < cameraId.length(); i++) {
            char ch = cameraId.charAt(i);
            if (ch < '0' || ch > '9') {
                return false;
            }
            parsed = parsed * 10 + (ch - '0');
            if (parsed >= count) {
                return false;
            }
        }
        return true;
    }

    public String[] getCameraIdList() throws CameraAccessException {
        int count = hostCameraCount();
        if (count == 0) {
            return new String[0];
        }
        String[] ids = new String[count];
        for (int i = 0; i < count; i++) {
            ids[i] = String.valueOf(i);
        }
        return ids;
    }

    public Set<Set<String>> getConcurrentCameraIds() throws CameraAccessException {
        return Collections.emptySet();
    }

    public boolean isConcurrentSessionConfigurationSupported(
            Map<String, SessionConfiguration> cameraIdAndSessionConfig)
            throws CameraAccessException {
        if (cameraIdAndSessionConfig == null) {
            throw new IllegalArgumentException("cameraIdAndSessionConfig must not be null");
        }
        return false;
    }

    public void registerAvailabilityCallback(AvailabilityCallback callback, Handler handler) {
        if (callback == null) {
            throw new IllegalArgumentException("callback must not be null");
        }
        synchronized (mLock) {
            mAvailabilityCallbacks.put(callback, handler);
        }
    }

    public void registerAvailabilityCallback(Executor executor, AvailabilityCallback callback) {
        if (executor == null) {
            throw new IllegalArgumentException("executor must not be null");
        }
        if (callback == null) {
            throw new IllegalArgumentException("callback must not be null");
        }
        synchronized (mLock) {
            mAvailabilityCallbacks.put(callback, executor);
        }
    }

    public void unregisterAvailabilityCallback(AvailabilityCallback callback) {
        synchronized (mLock) {
            mAvailabilityCallbacks.remove(callback);
        }
    }

    public void registerTorchCallback(TorchCallback callback, Handler handler) {
        if (callback == null) {
            throw new IllegalArgumentException("callback must not be null");
        }
        synchronized (mLock) {
            mTorchCallbacks.put(callback, handler);
        }
    }

    public void registerTorchCallback(Executor executor, TorchCallback callback) {
        if (executor == null) {
            throw new IllegalArgumentException("executor must not be null");
        }
        if (callback == null) {
            throw new IllegalArgumentException("callback must not be null");
        }
        synchronized (mLock) {
            mTorchCallbacks.put(callback, executor);
        }
    }

    public void unregisterTorchCallback(TorchCallback callback) {
        synchronized (mLock) {
            mTorchCallbacks.remove(callback);
        }
    }

    private static void requireCameraId(String cameraId) {
        if (cameraId == null) {
            throw new IllegalArgumentException("cameraId was null");
        }
    }

    private static void requireKnownCameraId(String cameraId) {
        requireCameraId(cameraId);
        if (!isValidCameraId(cameraId, hostCameraCount())) {
            throw new IllegalArgumentException("Unknown camera ID " + cameraId);
        }
    }

    private static CameraCharacteristics buildHostCameraCharacteristics() {
        Size[] sizes = new Size[] {new Size(DEFAULT_WIDTH, DEFAULT_HEIGHT)};
        Map<Integer, Size[]> outputFormats = new LinkedHashMap<Integer, Size[]>();
        outputFormats.put(Integer.valueOf(ImageFormat.PRIVATE), sizes);
        outputFormats.put(Integer.valueOf(ImageFormat.YUV_420_888), sizes);
        outputFormats.put(Integer.valueOf(ImageFormat.JPEG), sizes);
        outputFormats.put(Integer.valueOf(ImageFormat.NV21), sizes);
        StreamConfigurationMap streamMap =
                new StreamConfigurationMap(outputFormats, Collections.<Integer, Size[]>emptyMap());

        Map<CameraCharacteristics.Key<?>, Object> props =
                new LinkedHashMap<CameraCharacteristics.Key<?>, Object>();
        props.put(
                CameraCharacteristics.LENS_FACING,
                Integer.valueOf(CameraMetadata.LENS_FACING_FRONT));
        props.put(CameraCharacteristics.SENSOR_ORIENTATION, Integer.valueOf(0));
        props.put(
                CameraCharacteristics.INFO_SUPPORTED_HARDWARE_LEVEL,
                Integer.valueOf(CameraMetadata.INFO_SUPPORTED_HARDWARE_LEVEL_LEGACY));
        props.put(CameraCharacteristics.FLASH_INFO_AVAILABLE, Boolean.FALSE);
        props.put(
                CameraCharacteristics.SENSOR_INFO_ACTIVE_ARRAY_SIZE,
                new Rect(0, 0, DEFAULT_WIDTH, DEFAULT_HEIGHT));
        props.put(
                CameraCharacteristics.REQUEST_AVAILABLE_CAPABILITIES,
                new int[] {CameraMetadata.REQUEST_AVAILABLE_CAPABILITIES_BACKWARD_COMPATIBLE});
        props.put(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP, streamMap);
        return new CameraCharacteristics(props);
    }

    public CameraCharacteristics getCameraCharacteristics(String cameraId)
            throws CameraAccessException {
        requireKnownCameraId(cameraId);
        return buildHostCameraCharacteristics();
    }

    public CameraExtensionCharacteristics getCameraExtensionCharacteristics(String cameraId)
            throws CameraAccessException {
        requireKnownCameraId(cameraId);
        return new CameraExtensionCharacteristics(cameraId);
    }

    public CameraDevice.CameraDeviceSetup getCameraDeviceSetup(String cameraId)
            throws CameraAccessException {
        requireKnownCameraId(cameraId);
        throw new UnsupportedOperationException(
                "CameraDeviceSetup is not supported for camera ID " + cameraId);
    }

    public boolean isCameraDeviceSetupSupported(String cameraId) throws CameraAccessException {
        requireKnownCameraId(cameraId);
        return false;
    }

    public void openCamera(
            String cameraId,
            CameraDevice.StateCallback callback,
            Handler handler)
            throws CameraAccessException {
        requireKnownCameraId(cameraId);
        if (callback == null) {
            throw new IllegalArgumentException("callback was null");
        }
        throw new CameraAccessException(
                CameraAccessException.CAMERA_DISABLED,
                "Camera2 capture sessions are not implemented; use android.hardware.Camera");
    }

    public void openCamera(
            String cameraId,
            Executor executor,
            CameraDevice.StateCallback callback)
            throws CameraAccessException {
        requireKnownCameraId(cameraId);
        if (executor == null) {
            throw new IllegalArgumentException("executor was null");
        }
        if (callback == null) {
            throw new IllegalArgumentException("callback was null");
        }
        throw new CameraAccessException(
                CameraAccessException.CAMERA_DISABLED,
                "Camera2 capture sessions are not implemented; use android.hardware.Camera");
    }

    public void setTorchMode(String cameraId, boolean enabled) throws CameraAccessException {
        requireKnownCameraId(cameraId);
        throw new CameraAccessException(
                CameraAccessException.CAMERA_DISABLED,
                "Host camera does not expose a flash unit");
    }

    public void turnOnTorchWithStrengthLevel(String cameraId, int torchStrength)
            throws CameraAccessException {
        requireKnownCameraId(cameraId);
        throw new CameraAccessException(
                CameraAccessException.CAMERA_DISABLED,
                "Host camera does not expose a flash unit");
    }

    public int getTorchStrengthLevel(String cameraId) throws CameraAccessException {
        requireKnownCameraId(cameraId);
        throw new CameraAccessException(
                CameraAccessException.CAMERA_DISABLED,
                "Host camera does not expose a flash unit");
    }

    public abstract static class AvailabilityCallback {
        public AvailabilityCallback() {
        }

        public void onCameraAvailable(String cameraId) {
        }

        public void onCameraUnavailable(String cameraId) {
        }

        public void onCameraAccessPrioritiesChanged() {
        }

        public void onPhysicalCameraAvailable(String cameraId, String physicalCameraId) {
        }

        public void onPhysicalCameraUnavailable(String cameraId, String physicalCameraId) {
        }
    }

    public abstract static class TorchCallback {
        public TorchCallback() {
        }

        public void onTorchModeUnavailable(String cameraId) {
        }

        public void onTorchModeChanged(String cameraId, boolean enabled) {
        }

        public void onTorchStrengthLevelChanged(String cameraId, int newStrengthLevel) {
        }
    }
}
