// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;
import android.util.Base64;
import java.nio.charset.StandardCharsets;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;

/** Local-only Block Store. Keys are values, never host filenames. */
final class Blockstore extends Endpoint {
    // SharedPreferences.commit waits for its writer to reacquire the preference
    // monitor. Use a separate lock across bindings for read-modify-write.
    private static final Object BLOCKS = new Object();
    private static final String DEFAULT = "com.google.android.gms.auth.blockstore.DEFAULT_BYTES_DATA_KEY";
    private static final String API = "com.google.android.gms.auth.blockstore.internal.";
    private static final int MAX_BYTES = 1024, MAX_KEYS = 16;
    private static final int TOO_LARGE = 40000, TOO_MANY = 40001, UNSUPPORTED = 40002;
    private static final int BASE64 = Base64.NO_WRAP | Base64.URL_SAFE;

    Blockstore(Context context, ServiceSpec spec) { super(context, spec, spec.descriptor); }

    @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        if (code < 2 || code > 13) return false;
        IBinder callback = data.readStrongBinder();
        if (callback == null) throw new IllegalArgumentException("Missing Block Store callback");
        if (code >= 5 && code <= 9) return administration(code, data, callback);
        byte[] legacy = code == 3 ? data.createByteArray() : null;
        SafeParcel request = code == 10 || code >= 12 ? SafeParcel.required(data) : null;
        data.enforceNoDataAvail();
        SharedPreferences prefs = context.getSharedPreferences("shiraz.gms.blocks", Context.MODE_PRIVATE);
        switch (code) {
            case 2: case 4:
                String name = code == 2 ? "IRetrieveBytesCallback" : "IGetBlockstoreDataCallback";
                try (Callback c = new Callback(callback, API + name, 1)) {
                    byte[] value = selected(prefs, null).get(DEFAULT);
                    SafeParcel.status(c.out, SUCCESS);
                    c.out.writeByteArray(value == null ? new byte[0] : value);
                    c.send();
                }
                break;
            case 3: case 10: {
                byte[] value = code == 3 ? legacy : request.bytes(1);
                int status = code == 3 ? write(prefs, DEFAULT, value, false)
                        : write(prefs, request.string(3), value, request.flag(2, false));
                String descriptor = code == 3 ? "ISetBlockstoreDataCallback" : "IStoreBytesCallback";
                try (Callback c = new Callback(callback, API + descriptor, 1)) {
                    SafeParcel.status(c.out, status);
                    c.out.writeInt(status == SUCCESS ? value.length : 0);
                    c.send();
                }
                break;
            }
            case 11:
                try (Callback c = new Callback(callback, API + "IIsEndToEndEncryptionAvailableCallback", 1)) {
                    SafeParcel.status(c.out, SUCCESS);
                    c.out.writeInt(0);
                    c.send();
                }
                break;
            case 12:
                try (Callback c = new Callback(callback, API + "IRetrieveBytesCallback", 2)) {
                    Map<String, byte[]> values = selected(prefs, request);
                    SafeParcel.status(c.out, SUCCESS);
                    int object = SafeParcel.beginTyped(c.out);
                    int bundle = SafeParcel.begin(c.out, 1);
                    c.out.writeBundle(new Bundle());
                    SafeParcel.finish(c.out, bundle);
                    int list = SafeParcel.begin(c.out, 2);
                    c.out.writeInt(values.size());
                    for (Map.Entry<String, byte[]> entry : values.entrySet()) {
                        int item = SafeParcel.beginTyped(c.out);
                        SafeParcel.putBytes(c.out, 1, entry.getValue());
                        SafeParcel.putString(c.out, 2, entry.getKey());
                        SafeParcel.finish(c.out, item);
                    }
                    SafeParcel.finish(c.out, list);
                    SafeParcel.finish(c.out, object);
                    c.send();
                }
                break;
            case 13:
                try (Callback c = new Callback(callback, API + "IDeleteBytesCallback", 1)) {
                    boolean deleted, committed;
                    synchronized (BLOCKS) {
                        Map<String, byte[]> values = selected(prefs, request);
                        SharedPreferences.Editor editor = prefs.edit();
                        for (String key : values.keySet()) editor.remove(encode(key));
                        deleted = !values.isEmpty();
                        committed = !deleted || editor.commit();
                    }
                    SafeParcel.status(c.out, committed ? SUCCESS : INTERNAL_ERROR);
                    c.out.writeInt(committed && deleted ? 1 : 0);
                    c.send();
                }
                break;
            default: return false;
        }
        return true;
    }

    private boolean administration(int code, Parcel data, IBinder callback) throws RemoteException {
        // Cross-package access, restore signalling and backup flags require
        // privileges the in-process service does not have.
        if (code == 9) {
            data.createStringArrayList();
            data.readInt();
            SafeParcel.typed(data);
        } else {
            checkPackage(data.readString());
            if (code == 6 || code == 8) data.readInt();
        }
        data.enforceNoDataAvail();
        if (code == 5) {
            try (Callback c = new Callback(callback, API + "IGetAccessForPackageCallback", 1)) {
                SafeParcel.status(c.out, UNSUPPORTED);
                c.out.writeInt(0);
                c.send();
            }
        } else Callback.status(callback, UNSUPPORTED);
        return true;
    }

    private static String encode(String key) {
        return Base64.encodeToString(key.getBytes(StandardCharsets.UTF_8), BASE64);
    }

    private static int write(SharedPreferences prefs, String key, byte[] value, boolean cloud) {
        if (cloud) return UNSUPPORTED;
        if (key == null) key = DEFAULT;
        if (key.isEmpty() || value == null) return DEVELOPER_ERROR;
        if (value.length > MAX_BYTES || key.getBytes(StandardCharsets.UTF_8).length + value.length > MAX_BYTES) return TOO_LARGE;
        String encoded = encode(key);
        synchronized (BLOCKS) {
            if (!prefs.contains(encoded) && prefs.getAll().size() >= MAX_KEYS) return TOO_MANY;
            return prefs.edit().putString(encoded, Base64.encodeToString(value, BASE64)).commit()
                    ? SUCCESS : INTERNAL_ERROR;
        }
    }

    private static Map<String, byte[]> selected(SharedPreferences prefs, SafeParcel request) {
        List<String> keys = request == null ? null : request.strings(1);
        boolean all = request != null && request.flag(2, false);
        if (keys != null && (keys.size() > MAX_KEYS || keys.contains(null) || keys.contains("") || all && !keys.isEmpty())) {
            throw new IllegalArgumentException("Invalid Block Store selection");
        }
        Map<String, byte[]> result = new TreeMap<String, byte[]>();
        for (Map.Entry<String, ?> entry : prefs.getAll().entrySet()) {
            if (entry.getKey().length() > 2 * MAX_BYTES || !(entry.getValue() instanceof String)) continue;
            String value = (String) entry.getValue();
            if (value.length() > 2 * MAX_BYTES) continue;
            try {
                String key = new String(Base64.decode(entry.getKey(), BASE64), StandardCharsets.UTF_8);
                if (!encode(key).equals(entry.getKey())) continue;
                if (all || (request == null ? DEFAULT.equals(key) : keys != null && keys.contains(key))) {
                    byte[] bytes = Base64.decode(value, BASE64);
                    if (bytes.length <= MAX_BYTES) result.put(key, bytes);
                }
            } catch (IllegalArgumentException corrupt) {
                // The client owns this preference file. Ignore damaged records.
            }
            if (result.size() == MAX_KEYS) break;
        }
        return result;
    }
}
