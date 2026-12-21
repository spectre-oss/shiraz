// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Context;
import android.content.IntentFilter;
import android.database.CursorWindow;
import android.net.Uri;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/** Local subset of IWearableService. No hardware, peer or cloud authority. */
final class Wearable extends Endpoint {
    private static final String CALLBACKS = "com.google.android.gms.wearable.internal.IWearableCallbacks";
    private static final String[] COLUMNS = {"host", "path", "data", "tags", "asset_key", "asset_id"};
    private static final String[] EVENT_COLUMNS = {"event_type", "path", "data", "tags", "asset_key", "asset_id"};
    private final WearData wear;

    Wearable(Context context, ServiceSpec spec, WearData wear) {
        super(context, spec, spec.descriptor);
        this.wear = wear;
    }

    @Override public void close() {
        super.close();
        wear.release(this);
    }

    // Most IWearableCallbacks responses start with versionCode and statusCode.
    private static final class Result implements AutoCloseable {
        final Parcel out;
        private final Callback callback;
        private final int object;
        Result(IBinder binder, int code, int status) {
            callback = new Callback(binder, CALLBACKS, code);
            out = callback.out;
            object = SafeParcel.beginTyped(out);
            SafeParcel.putInt(out, 1, 1);
            SafeParcel.putInt(out, 2, status);
        }
        void send() throws RemoteException {
            SafeParcel.finish(out, object);
            callback.send();
        }
        public void close() { callback.close(); }
    }

    private static void status(IBinder binder, int status) throws RemoteException {
        try (Callback callback = new Callback(binder, CALLBACKS, 11)) {
            SafeParcel.status(callback.out, status);
            callback.send();
        }
    }

    private static void emptyList(Parcel out) {
        int field = SafeParcel.begin(out, 3);
        out.writeInt(0);
        SafeParcel.finish(out, field);
    }

    private void localNode(IBinder callback) throws RemoteException {
        String node = wear.node();
        try (Result result = new Result(callback, 9, SUCCESS)) {
            int field = SafeParcel.begin(result.out, 3);
            int object = SafeParcel.beginObject(result.out);
            SafeParcel.putInt(result.out, 1, 1);
            SafeParcel.putString(result.out, 2, node);
            SafeParcel.putString(result.out, 3, "Shiraz");
            SafeParcel.putInt(result.out, 4, 0);
            SafeParcel.putInt(result.out, 5, 0);
            SafeParcel.finish(result.out, object);
            SafeParcel.finish(result.out, field);
            result.send();
        }
    }

    private static void item(Parcel out, WearData.Item value) {
        int field = SafeParcel.begin(out, 3);
        int object = SafeParcel.beginObject(out);
        SafeParcel.putInt(out, 1, 1);
        int uri = SafeParcel.begin(out, 2);
        value.uri.writeToParcel(out, 0);
        SafeParcel.finish(out, uri);
        int assets = SafeParcel.begin(out, 4);
        out.writeBundle(new Bundle());
        SafeParcel.finish(out, assets);
        SafeParcel.putBytes(out, 5, value.data);
        SafeParcel.finish(out, object);
        SafeParcel.finish(out, field);
    }

    /** Encode DataHolder in the format consumed by the client's DataItem and DataEvent buffers. */
    static void writeRows(Parcel out, int status, List<WearData.Item> items, int event) {
        int holder = SafeParcel.beginTyped(out);
        SafeParcel.putInt(out, 1000, 1);
        int columns = SafeParcel.begin(out, 1);
        String[] names = event == 0 ? COLUMNS : EVENT_COLUMNS;
        out.writeStringArray(names);
        SafeParcel.finish(out, columns);
        int windows = SafeParcel.begin(out, 2);
        out.writeInt(items.isEmpty() ? 0 : 1);
        if (!items.isEmpty()) {
            try (CursorWindow window = new CursorWindow("Wear")) {
                window.setNumColumns(names.length);
                int row = 0;
                for (WearData.Item item : items) {
                    if (!window.allocRow()
                            || !(event == 0 ? window.putString(item.uri.getHost(), row, 0) : window.putLong(event, row, 0))
                            || !window.putString(item.uri.toString(), row, 1)
                            || (item.data != null && !window.putBlob(item.data, row, 2))
                            || !window.putString("", row, 3)) {
                        throw new IllegalStateException("Wear item window limit");
                    }
                    row++;
                }
                out.writeTypedObject(window, 0);
            }
        }
        SafeParcel.finish(out, windows);
        SafeParcel.putInt(out, 3, status);
        SafeParcel.finish(out, holder);
    }

    private void put(IBinder callback, Parcel data) throws RemoteException {
        SafeParcel request = SafeParcel.required(data);
        data.enforceNoDataAvail();
        Uri uri = request.parcelable(2, Uri.CREATOR);
        WearData.Item value = null;
        int status;
        List<WearData.Item> changed = new ArrayList<WearData.Item>();
        if (!WearData.valid(uri)) status = DEVELOPER_ERROR;
        else if (!request.emptyBundle(4)) status = WearData.NO_ASSET;
        else {
            String node = wear.node();
            if (!WearData.local(uri, node, false)) status = WearData.INVALID_NODE;
            else {
                value = new WearData.Item(node, uri.getPath(), request.bytes(5));
                status = wear.put(value, changed);
            }
        }
        try (Result result = new Result(callback, 3, status)) {
            if (status == SUCCESS) item(result.out, value);
            result.send();
        } finally { wear.publish(changed, false); }
    }

    private void query(IBinder callback, Parcel data, int code) throws RemoteException {
        Uri uri = code == 8 ? null : data.readTypedObject(Uri.CREATOR);
        int filter = code == 40 || code == 41 ? data.readInt() : 0;
        data.enforceNoDataAvail();
        boolean delete = code == 11 || code == 41;
        boolean valid = (code == 8 || WearData.valid(uri))
                && (filter == 0 || filter == 1) && (code != 7 || !"*".equals(uri.getEncodedAuthority()));
        int status = valid ? SUCCESS : DEVELOPER_ERROR;
        List<WearData.Item> items = valid ? wear.select(uri, filter == 1, delete)
                : Collections.<WearData.Item>emptyList();
        if (code == 7) {
            try (Result result = new Result(callback, 4, status)) {
                if (!items.isEmpty()) item(result.out, items.get(0));
                result.send();
            }
        } else if (delete) {
            try (Result result = new Result(callback, 6, status)) {
                SafeParcel.putInt(result.out, 3, items.size());
                result.send();
            } finally { wear.publish(items, true); }
        } else {
            try (Callback result = new Callback(callback, CALLBACKS, 5)) {
                writeRows(result.out, status, items, 0);
                result.send();
            }
        }
    }

    private void capabilities(IBinder callback, Parcel data, int code) throws RemoteException {
        String name = code == 43 ? null : data.readString();
        int filter = code == 42 || code == 43 ? data.readInt() : 0;
        data.enforceNoDataAvail();
        if (code == 46 || code == 47) {
            try (Result reply = new Result(callback, code == 46 ? 26 : 27, wear.setCapability(name, code == 46))) {
                reply.send();
            }
            return;
        }
        boolean valid = (filter == 0 || filter == 1) && (code == 43 || WearData.capability(name));
        // A node must never include itself in the list of peers advertising a capability.
        try (Result result = new Result(callback, code == 42 ? 22 : 23, valid ? SUCCESS : DEVELOPER_ERROR)) {
            if (code == 43) emptyList(result.out);
            else if (valid) {
                int field = SafeParcel.begin(result.out, 3);
                int object = SafeParcel.beginObject(result.out);
                SafeParcel.putInt(result.out, 1, 1);
                SafeParcel.putString(result.out, 2, name);
                emptyList(result.out);
                SafeParcel.finish(result.out, object);
                SafeParcel.finish(result.out, field);
            }
            result.send();
        }
    }

    @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        if (!((code >= 6 && code <= 17 && code != 10) || code == 22 || (code >= 40 && code <= 43)
                || (code >= 46 && code <= 48) || code == 50 || code == 51)) return false;
        IBinder callback = data.readStrongBinder();
        if (callback == null) throw new IllegalArgumentException("Missing Wear callback");
        switch (code) {
            case 6: put(callback, data); break;
            case 7: case 8: case 9: case 11: case 40: case 41:
                query(callback, data, code);
                break;
            case 12: {
                String peer = data.readString(), path = data.readString();
                byte[] payload = data.createByteArray();
                data.enforceNoDataAvail();
                int failure = peer == null || peer.isEmpty() || !WearData.path(path) ? DEVELOPER_ERROR
                        : payload != null && payload.length > WearData.MAX_PAYLOAD ? WearData.TOO_LARGE : WearData.NO_PEER;
                try (Result result = new Result(callback, 7, failure)) {
                    SafeParcel.putInt(result.out, 3, -1);
                    result.send();
                }
                break;
            }
            case 13:
                SafeParcel.typed(data);
                data.enforceNoDataAvail();
                try (Result result = new Result(callback, 8, WearData.NO_ASSET)) { result.send(); }
                break;
            case 14:
                data.enforceNoDataAvail();
                localNode(callback);
                break;
            case 15: case 22:
                data.enforceNoDataAvail();
                try (Result result = new Result(callback, code == 15 ? 10 : 13, SUCCESS)) {
                    emptyList(result.out);
                    result.send();
                }
                break;
            case 16: case 17: {
                SafeParcel request = SafeParcel.required(data);
                data.enforceNoDataAvail();
                IntentFilter[] filters = code == 16 ? request.parcelables(3, IntentFilter.CREATOR, 16) : null;
                int value = code == 16 && request.string(4) != null ? API_UNAVAILABLE
                        : wear.subscribe(this, request.binder(2), filters, code == 16);
                status(callback, value);
                break;
            }
            case 42: case 43: case 46: case 47:
                capabilities(callback, data, code);
                break;
            case 48: case 50: {
                boolean enable = data.readInt() != 0;
                data.enforceNoDataAvail();
                status(callback, enable ? API_UNAVAILABLE : SUCCESS);
                break;
            }
            case 51:
                data.enforceNoDataAvail();
                try (Result result = new Result(callback, 29, SUCCESS)) {
                    SafeParcel.putInt(result.out, 3, 0);
                    result.send();
                }
                break;
            default:
                // No privileged device configuration, calls, notifications, file or channel operations.
                return false;
        }
        return true;
    }
}
