// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Context;
import android.content.IntentFilter;
import android.content.SharedPreferences;
import android.net.Uri;
import android.os.IBinder;
import android.os.RemoteException;
import android.util.Base64;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.TreeMap;
import java.util.UUID;

/** One app's local Wear data layer. URI paths are preference keys, never files. */
final class WearData {
    static final int NO_PEER = 4000, DUPLICATE = 4001, UNKNOWN = 4002, TOO_LARGE = 4003;
    static final int INVALID_NODE = 4004, NO_ASSET = 4005, DUPLICATE_CAP = 4006, UNKNOWN_CAP = 4007;
    static final int MAX_PAYLOAD = 100 * 1024;
    private static final int MAX_ITEMS = 128, MAX_TOTAL = 512 * 1024, MAX_LISTENERS = 32;
    private static final String NODE = "local-node", ENTRY = "item:", CAPABILITIES = "capabilities";
    private static final String ACTION = "com.google.android.gms.wearable.DATA_CHANGED";
    private static final String LISTENER = "com.google.android.gms.wearable.internal.IWearableListener";
    private final Context context;
    private final List<Subscription> listeners = new ArrayList<Subscription>();

    WearData(Context context) { this.context = context; }

    private SharedPreferences prefs() {
        return context.getSharedPreferences("shiraz.gms.wear", Context.MODE_PRIVATE);
    }

    synchronized String node() {
        SharedPreferences store = prefs();
        Object value = store.getAll().get(NODE);
        if (value instanceof String && ((String) value).matches("[a-f0-9]{32}")) return (String) value;
        String id = UUID.randomUUID().toString().replace("-", "");
        if (!store.edit().putString(NODE, id).commit()) throw new IllegalStateException("Cannot save local Wear ID");
        return id;
    }

    static boolean path(String path) {
        return path != null && path.startsWith("/") && !path.startsWith("//") && path.indexOf('\0') < 0
                && path.length() <= 256 && path.getBytes(StandardCharsets.UTF_8).length <= 256;
    }

    static boolean valid(Uri uri) {
        if (uri == null || !"wear".equals(uri.getScheme()) || !uri.isHierarchical()
                || uri.getEncodedQuery() != null || uri.getEncodedFragment() != null || !path(uri.getPath())) return false;
        String host = uri.getEncodedAuthority();
        return host == null || host.isEmpty() || "*".equals(host) || host.matches("[A-Za-z0-9._-]{1,128}");
    }

    static boolean local(Uri uri, String node, boolean wildcard) {
        String host = uri.getEncodedAuthority();
        return host == null || host.isEmpty() || "local".equals(host) || node.equals(host)
                || (wildcard && "*".equals(host));
    }

    static final class Item {
        final Uri uri;
        final byte[] data;
        Item(String node, String path, byte[] data) {
            uri = new Uri.Builder().scheme("wear").authority(node).path(path).build();
            this.data = data;
        }
    }

    private static String encode(byte[] bytes) {
        return bytes == null ? "-" : Base64.encodeToString(bytes, Base64.NO_WRAP);
    }

    private static byte[] decode(String value) {
        if ("-".equals(value)) return null;
        if (value.length() > 4 * ((MAX_PAYLOAD + 2) / 3)) throw new IllegalStateException("Wear item size");
        byte[] data = Base64.decode(value, Base64.NO_WRAP);
        if (data.length > MAX_PAYLOAD) throw new IllegalStateException("Wear item size");
        return data;
    }

    private static int size(byte[] bytes) { return bytes == null ? 0 : bytes.length; }

    private static TreeMap<String, byte[]> items(SharedPreferences store) {
        TreeMap<String, byte[]> result = new TreeMap<String, byte[]>();
        int total = 0;
        for (Map.Entry<String, ?> entry : store.getAll().entrySet()) {
            if (!entry.getKey().startsWith(ENTRY)) continue;
            String path = entry.getKey().substring(ENTRY.length());
            if (!path(path) || !(entry.getValue() instanceof String)) throw new IllegalStateException("Invalid Wear item");
            byte[] data = decode((String) entry.getValue());
            total += size(data);
            if (total > MAX_TOTAL || result.size() >= MAX_ITEMS) throw new IllegalStateException("Wear storage size");
            result.put(path, data);
        }
        return result;
    }

    /** Return a status. Publish changes only after the private commit succeeds. */
    synchronized int put(Item item, List<Item> changed) {
        if (size(item.data) > MAX_PAYLOAD) return TOO_LARGE;
        String path = item.uri.getPath();
        SharedPreferences store = prefs();
        TreeMap<String, byte[]> entries = items(store);
        if (entries.containsKey(path) && java.util.Arrays.equals(entries.get(path), item.data)) return 0;
        entries.put(path, item.data);
        int total = 0;
        for (byte[] bytes : entries.values()) total += size(bytes);
        if (entries.size() > MAX_ITEMS || total > MAX_TOTAL) return TOO_LARGE;
        if (!store.edit().putString(ENTRY + path, encode(item.data)).commit()) return Endpoint.INTERNAL_ERROR;
        changed.add(item);
        return 0;
    }

    synchronized List<Item> select(Uri query, boolean prefix, boolean delete) {
        String node = node();
        List<Item> found = new ArrayList<Item>();
        if (query != null && !local(query, node, true)) return found;
        String path = query == null ? null : query.getPath();
        SharedPreferences store = prefs();
        SharedPreferences.Editor removal = delete ? store.edit() : null;
        for (Map.Entry<String, byte[]> entry : items(store).entrySet()) {
            String key = entry.getKey();
            if (path != null && !(prefix ? key.startsWith(path) : key.equals(path))) continue;
            found.add(new Item(node, key, delete ? null : entry.getValue()));
            if (delete) removal.remove(ENTRY + key);
        }
        if (delete && !found.isEmpty() && !removal.commit()) throw new IllegalStateException("Cannot delete Wear data");
        return found;
    }

    static boolean capability(String value) {
        return value != null && !value.isEmpty() && value.length() <= 256
                && value.indexOf('/') < 0 && value.indexOf('\0') < 0;
    }

    synchronized int setCapability(String name, boolean add) {
        if (!capability(name)) return Endpoint.DEVELOPER_ERROR;
        SharedPreferences store = prefs();
        Set<String> all = new HashSet<String>(store.getStringSet(CAPABILITIES, Collections.<String>emptySet()));
        if (add && !all.add(name)) return DUPLICATE_CAP;
        if (!add && !all.remove(name)) return UNKNOWN_CAP;
        if (all.size() > MAX_ITEMS) return TOO_LARGE;
        return store.edit().putStringSet(CAPABILITIES, all).commit() ? 0 : Endpoint.INTERNAL_ERROR;
    }

    private static final class Subscription {
        final Wearable owner;
        final IBinder listener;
        final IntentFilter[] filters;

        Subscription(Wearable owner, IBinder listener, IntentFilter[] filters) {
            this.owner = owner;
            this.listener = listener;
            this.filters = filters;
        }

        boolean accepts(Uri uri) {
            if (filters == null || filters.length == 0) return true;
            for (IntentFilter filter : filters) {
                if (filter.match(ACTION, null, "wear", uri, null, "Wear") >= 0) return true;
            }
            return false;
        }
    }

    synchronized int subscribe(Wearable owner, IBinder listener, IntentFilter[] filters, boolean add) {
        if (listener == null || !owner.isBinderAlive()) return Endpoint.DEVELOPER_ERROR;
        for (int i = 0; i < listeners.size(); i++) {
            Subscription active = listeners.get(i);
            if (active.listener != listener) continue;
            if (add) return DUPLICATE;
            if (active.owner != owner) return UNKNOWN;
            listeners.remove(i);
            return 0;
        }
        if (!add) return UNKNOWN;
        if (listeners.size() >= MAX_LISTENERS) return TOO_LARGE;
        listeners.add(new Subscription(owner, listener, filters));
        return 0;
    }

    synchronized void release(Wearable owner) {
        for (int i = listeners.size() - 1; i >= 0; i--) {
            if (listeners.get(i).owner == owner) listeners.remove(i);
        }
    }

    // Never call a guest binder under the storage lock. A listener may query
    // this same service or unregister itself while handling its callback.
    void publish(List<Item> items, boolean deleted) {
        if (items.isEmpty()) return;
        List<Subscription> snapshot;
        synchronized (this) { snapshot = new ArrayList<Subscription>(listeners); }
        for (Subscription sub : snapshot) {
            List<Item> matched = new ArrayList<Item>();
            for (Item item : items) if (sub.accepts(item.uri)) matched.add(item);
            if (matched.isEmpty()) continue;
            synchronized (this) {
                if (!listeners.contains(sub) || !sub.owner.isBinderAlive()) continue;
            }
            try (Callback callback = new Callback(sub.listener, LISTENER, 1)) {
                Wearable.writeRows(callback.out, 0, matched, deleted ? 2 : 1);
                callback.send();
            } catch (RemoteException | RuntimeException gone) {
                synchronized (this) { listeners.remove(sub); }
            }
        }
    }
}
