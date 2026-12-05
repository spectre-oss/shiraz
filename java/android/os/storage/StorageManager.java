// SPDX-License-Identifier: GPL-3.0-only
package android.os.storage;

import java.io.File;
import java.util.ArrayList;
import java.util.List;
import shiraz.runtime.HostStorage;

/** Reports Shiraz's existing app-scoped primary volume; no host disk enumeration. */
public class StorageManager {
    /** Android API identifier for default internal storage, not a device identity. */
    public static final java.util.UUID UUID_DEFAULT=java.util.UUID.fromString("41217664-9172-527a-b3d5-edabb50a7d69");
    private final HostStorage storage;
    private final StorageVolume primary;
    private StorageManager(HostStorage storage) {
        if(storage==null)throw new NullPointerException("storage");
        this.storage=storage;primary=new StorageVolume(storage);
    }
    public static class StorageVolumeCallback {
        public StorageVolumeCallback() {
        }

        public void onStateChanged(StorageVolume volume) {
        }
    }

    private final List<StorageVolumeCallback> callbacks = new ArrayList<StorageVolumeCallback>();

    public static StorageManager shirazForStorage(HostStorage storage) { return new StorageManager(storage); }
    public StorageVolume getPrimaryStorageVolume() { return primary; }
    public List<StorageVolume> getStorageVolumes() {
        ArrayList<StorageVolume> result=new ArrayList<StorageVolume>(1);result.add(primary);return result;
    }
    public StorageVolume getStorageVolume(File file) { return storage.onPrimary(file)?primary:null; }
    public java.util.UUID getUuidForPath(File path) throws java.io.IOException {
        java.util.Objects.requireNonNull(path, "path");
        return UUID_DEFAULT;
    }
    public long getCacheQuotaBytes(java.util.UUID storageUuid) throws java.io.IOException {
        java.util.Objects.requireNonNull(storageUuid, "storageUuid");
        if (!UUID_DEFAULT.equals(storageUuid)) throw new java.io.IOException("Unknown storage volume");
        return 64L * 1024L * 1024L;
    }
    public long getAllocatableBytes(java.util.UUID storageUuid) throws java.io.IOException {
        java.util.Objects.requireNonNull(storageUuid, "storageUuid");
        if (!UUID_DEFAULT.equals(storageUuid)) throw new java.io.IOException("Unknown storage volume");
        return Math.max(0L, storage.data().getUsableSpace());
    }
    public void registerStorageVolumeCallback(java.util.concurrent.Executor executor, StorageVolumeCallback callback) {
        java.util.Objects.requireNonNull(executor, "executor");
        java.util.Objects.requireNonNull(callback, "callback");
        synchronized (callbacks) {
            if (!callbacks.contains(callback)) {
                callbacks.add(callback);
            }
        }
    }
    public void unregisterStorageVolumeCallback(StorageVolumeCallback callback) {
        java.util.Objects.requireNonNull(callback, "callback");
        synchronized (callbacks) {
            callbacks.remove(callback);
        }
    }
}
