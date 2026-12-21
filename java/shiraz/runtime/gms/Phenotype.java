// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Context;
import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;
import android.util.Base64;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * Local experiment defaults. Only overrides explicitly supplied on this binding
 * can affect its snapshots. Never persist accounts, tokens or client properties.
 */
final class Phenotype extends Endpoint {
    private static final String CALLBACKS = "com.google.android.gms.phenotype.internal.IPhenotypeCallbacks";
    private static final int LIMIT = 128;
    private final Map<List<String>, Flag> flags = new LinkedHashMap<List<String>, Flag>();
    private long revision = 1;

    Phenotype(Context context, ServiceSpec spec) { super(context, spec, spec.descriptor); }

    private static String key(Parcel p) {
        String text = p.readString();
        if (text == null) return "";
        if (text.length() > 512) throw new IllegalArgumentException("Invalid feature configuration key");
        return text;
    }

    private static final class Flag {
        final String name;
        final int type, dataType;
        final Object value;

        Flag(String name, int type, int dataType, String text) {
            if (name.isEmpty() || text == null || text.length() > 2048) throw invalid();
            this.name = name;
            this.type = type;
            this.dataType = dataType;
            switch (dataType) {
                case 1: value = Long.parseLong(text); break;
                case 2:
                    if (!"true".equals(text) && !"false".equals(text)) throw invalid();
                    value = Boolean.valueOf(text);
                    break;
                case 3:
                    double number = Double.parseDouble(text);
                    if (!Double.isFinite(number)) throw invalid();
                    value = number;
                    break;
                case 4: value = text; break;
                case 5: value = Base64.decode(text, Base64.NO_WRAP); break;
                default: throw invalid();
            }
        }

        static IllegalArgumentException invalid() { return new IllegalArgumentException("Invalid flag value"); }

        void write(Parcel p) {
            int mark = SafeParcel.beginTyped(p);
            SafeParcel.putString(p, 2, name);
            switch (dataType) {
                case 1: SafeParcel.putLong(p, 3, (Long) value); break;
                case 2: SafeParcel.putInt(p, 4, (Boolean) value ? 1 : 0); break;
                case 3: SafeParcel.putDouble(p, 5, (Double) value); break;
                case 4: SafeParcel.putString(p, 6, (String) value); break;
                case 5: SafeParcel.putBytes(p, 7, (byte[]) value); break;
                default: throw invalid();
            }
            SafeParcel.putInt(p, 8, dataType);
            SafeParcel.putInt(p, 9, type);
            SafeParcel.finish(p, mark);
        }
    }

    private synchronized void clear(String namespace, String user, String name) {
        for (List<String> id : new ArrayList<List<String>>(flags.keySet())) {
            if (namespace.equals(id.get(0)) && (user == null || user.equals(id.get(1)))
                    && (name == null || name.equals(id.get(2)))) {
                flags.remove(id);
                revision++;
            }
        }
    }

    private synchronized int set(List<String> id, int type, int kind, String text) {
        if (!isBinderAlive()) return API_NOT_CONNECTED;
        if (flags.size() >= LIMIT && !flags.containsKey(id)) return INTERNAL_ERROR;
        try {
            flags.put(id, new Flag(id.get(2), type, kind, text));
            revision++;
            return SUCCESS;
        } catch (IllegalArgumentException invalid) { return DEVELOPER_ERROR; }
    }

    private synchronized void snapshot(Parcel p, String namespace, String user) {
        List<Flag> selected = new ArrayList<Flag>();
        for (Map.Entry<List<String>, Flag> item : flags.entrySet()) {
            List<String> key = item.getKey();
            if (namespace.equals(key.get(0)) && user.equals(key.get(1))) selected.add(item.getValue());
        }
        int snapshot = SafeParcel.beginTyped(p);
        SafeParcel.putString(p, 2, "local-" + revision);
        SafeParcel.putString(p, 3, "");
        int entries = SafeParcel.begin(p, 4);
        p.writeInt(selected.isEmpty() ? 0 : 1);
        if (!selected.isEmpty()) {
            int collection = SafeParcel.beginTyped(p);
            SafeParcel.putInt(p, 2, 0);
            int items = SafeParcel.begin(p, 3);
            p.writeInt(selected.size());
            for (Flag entry : selected) entry.write(p);
            SafeParcel.finish(p, items);
            SafeParcel.putInt(p, 4, 0); // No removed names in a full snapshot.
            SafeParcel.finish(p, collection);
        }
        SafeParcel.finish(p, entries);
        SafeParcel.putInt(p, 5, 0);
        SafeParcel.putLong(p, 7, revision);
        SafeParcel.finish(p, snapshot);
    }

    private static void empty(Parcel p, boolean experiments) {
        int object = SafeParcel.beginTyped(p);
        if (experiments) {
            SafeParcel.putString(p, 2, "");
            for (int i = 4; i <= 11; i++) SafeParcel.putInt(p, i, 0);
        }
        SafeParcel.finish(p, object);
    }

    private static int method(int code) {
        switch (code) {
            case 1: case 2: case 3: case 4: case 5: case 6: case 7: case 8: case 9: case 10:
                return code;
            case 11: case 13: return 4;
            case 12: case 24: return 11;
            case 14: case 18: return 12;
            case 15: case 16: return 13;
            case 19: return 1;
            case 20: return 14;
            case 22: return 16;
            case 23: return 6;
            default: return 0;
        }
    }

    @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        int method = method(code);
        if (method == 0 && code != 25) return false;
        IBinder callback = data.readStrongBinder();
        if (callback == null) throw new IllegalArgumentException("Missing configuration callback");
        String namespace = "", user = "", name = "", text = null;
        int type = 0, kind = 0;
        long version = 0;
        switch (code) {
            case 1: case 2: case 13:
                namespace = key(data);
                data.readInt();
                data.createStringArray();
                if (code == 2) data.createIntArray();
                data.createByteArray();
                if (code == 13) { user = key(data); key(data); }
                break;
            case 3: case 10: namespace = key(data); break;
            case 4: case 11: case 18:
                namespace = key(data);
                user = key(data);
                if (code == 11) key(data);
                break;
            case 5: text = key(data); break;
            case 6: case 23:
                key(data);
                key(data);
                if (code == 23) {
                    key(data);
                    String client = key(data);
                    if (!client.isEmpty()) checkPackage(client);
                }
                break;
            case 8: data.createByteArray(); break;
            case 9: namespace = key(data); name = key(data); type = data.readInt(); break;
            case 12: case 24:
                if (code == 12) key(data);
                version = data.readLong();
                break;
            case 14: case 15: case 16:
                namespace = key(data);
                user = key(data);
                name = key(data);
                if (code == 14) {
                    type = data.readInt();
                    kind = data.readInt();
                    text = data.readString();
                }
                break;
            case 19:
                for (SafeParcel info : SafeParcel.readObjects(data, data.dataSize())) {
                    if (info.string(7) != null) checkPackage(info.string(7));
                }
                break;
            case 20: case 25:
                key(data);
                data.createByteArray();
                break;
            default: break;
        }
        data.enforceNoDataAvail();
        if (code == 25) {
            Callback.status(callback, SUCCESS);
            return true;
        }
        int status = SUCCESS;
        synchronized (this) {
            if (code == 3) clear(namespace, null, null);
            if (code == 5 && !("local-" + revision).equals(text)) status = DEVELOPER_ERROR;
            if (code == 8) status = API_UNAVAILABLE;
            if (code == 14) status = set(Arrays.asList(namespace, user, name), type, kind, text);
            if (code == 15) clear(namespace, user, name);
            if (code == 18) clear(namespace, user, null);
            if (code == 22) version = revision;
        }
        try (Callback c = new Callback(callback, CALLBACKS, method)) {
            SafeParcel.status(c.out, status);
            switch (method) {
                case 4: case 10:
                    snapshot(c.out, namespace, user);
                    break;
                case 6: case 7: case 13:
                    empty(c.out, method == 6);
                    break;
                case 9:
                    Flag flag;
                    synchronized (this) { flag = flags.get(Arrays.asList(namespace, "", name)); }
                    if (flag == null || flag.type != type) c.out.writeInt(0); else flag.write(c.out);
                    break;
                case 11: case 16: c.out.writeLong(version); break;
                default: break;
            }
            c.sendOneWay();
        }
        return true;
    }

    @Override public synchronized void close() {
        super.close();
        flags.clear();
    }
}
