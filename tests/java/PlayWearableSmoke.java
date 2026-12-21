// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import static shiraz.runtime.gms.PlayServicesSmoke.*;
import android.content.IntentFilter;
import android.database.CursorWindow;
import android.net.Uri;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.os.PatternMatcher;
import java.io.File;
import java.nio.file.Files;
import java.util.Arrays;

public final class PlayWearableSmoke {
    private static final String BIND = GMS + ".wearable.BIND";
    private static final String API = GMS + ".wearable.internal.";
    private static final byte[] PAYLOAD = {12, 0, 3};

    private static class Reply extends Sink {
        final int method, expected;
        String node;
        int count;
        Uri uri;
        byte[] bytes;
        Reply(int method, int expected) {
            super(API + "IWearableCallbacks");
            this.method = method;
            this.expected = expected;
        }
        @Override void accept(int code, Parcel p) {
            check(code == method, "Wear result code");
            if (code == 11) { status(p, expected); return; }
            SafeParcel reply = SafeParcel.required(p);
            check(reply.integer(code == 5 ? 3 : 2, -1) == expected, "Wear status " + expected);
            if (code == 5) count = rows(reply, null, 0);
            else if (expected == 0 && code == 9) node = reply.object(3).string(2);
            else if (code == 6) count = reply.integer(3, -1);
            else if (code == 3 || code == 4) {
                SafeParcel item = reply.object(3);
                if (item != null) {
                    uri = item.parcelable(2, Uri.CREATOR);
                    bytes = item.bytes(5);
                }
            }
        }
        void done() { check(calls == 1, "Wear callback count"); }
    }

    private static int rows(SafeParcel holder, Uri uri, int event) {
        CursorWindow[] windows = holder.parcelables(2, CursorWindow.CREATOR, 1);
        check(windows != null, "typed cursor array");
        if (windows.length == 0) return 0;
        try (CursorWindow window = windows[0]) {
            if (uri != null) {
                check(window.getNumRows() == 1 && window.getLong(0, 0) == event, "event type");
                check(uri.toString().equals(window.getString(0, 1)), "event path");
                check(event == 2 ? window.isNull(0, 2) : Arrays.equals(PAYLOAD, window.getBlob(0, 2)), "event payload");
            }
            return window.getNumRows();
        }
    }

    private static Reply put(IBinder service, String raw, byte[] bytes, boolean asset, int status) throws Exception {
        Reply reply = new Reply(3, status);
        try (Call c = new Call(service)) {
            c.data.writeStrongBinder(reply);
            int marker = object(c.data);
            int field = start(c.data, 2);
            Uri.parse(raw).writeToParcel(c.data, 0);
            end(c.data, field);
            Bundle assets = new Bundle();
            if (asset) assets.putParcelable("photo", Uri.parse("file:///never-shared"));
            field = start(c.data, 4);
            c.data.writeBundle(assets);
            end(c.data, field);
            field = start(c.data, 5);
            c.data.writeByteArray(bytes);
            end(c.data, field);
            end(c.data, marker);
            c.send(6);
            reply.done();
            if (status != 0) check(reply.uri == null, "no item after failure");
            return reply;
        }
    }

    private static Reply query(IBinder service, int code, String raw, int filter, int status) throws Exception {
        Reply reply = new Reply(code == 7 ? 4 : code == 11 || code == 41 ? 6 : 5, status);
        try (Call c = new Call(service)) {
            c.data.writeStrongBinder(reply);
            if (code != 8) c.data.writeTypedObject(raw == null ? null : Uri.parse(raw), 0);
            if (code == 40 || code == 41) c.data.writeInt(filter);
            c.send(code);
            reply.done();
            return reply;
        }
    }

    private static String node(IBinder service) throws Exception {
        Reply reply = new Reply(9, 0);
        try (Call c = new Call(service)) {
            c.data.writeStrongBinder(reply);
            c.send(14);
            reply.done();
            check(reply.node != null && !reply.node.isEmpty(), "local Wear ID");
            return reply.node;
        }
    }

    private static void capability(IBinder service, boolean add, String name, int status) throws Exception {
        Reply reply = new Reply(add ? 26 : 27, status);
        try (Call c = new Call(service)) {
            c.data.writeStrongBinder(reply);
            c.data.writeString(name);
            c.send(add ? 46 : 47);
            reply.done();
        }
    }

    private static void listen(IBinder service, Sink listener, boolean add, int status) throws Exception {
        Reply reply = new Reply(11, status);
        try (Call c = new Call(service)) {
            c.data.writeStrongBinder(reply);
            int marker = object(c.data);
            int field = start(c.data, 2);
            c.data.writeStrongBinder(listener);
            end(c.data, field);
            if (add) {
                IntentFilter filter = new IntentFilter(GMS + ".wearable.DATA_CHANGED");
                filter.addDataScheme("wear");
                filter.addDataAuthority("*", null);
                filter.addDataPath("/in/", PatternMatcher.PATTERN_PREFIX);
                field = start(c.data, 3);
                c.data.writeTypedArray(new IntentFilter[]{filter}, 0);
                end(c.data, field);
            }
            end(c.data, marker);
            c.send(add ? 16 : 17);
            reply.done();
        }
    }

    private static String first(Client client) throws Exception {
        try (Link link = new Link(client, BIND)) {
            IBinder service = connect(link.await(), 14, APP, 0, null);
            final String node = node(service);
            final Uri local = Uri.parse("wear://" + node + "/in/a");
            check(query(service, 8, null, 0, 0).count == 0, "initial data");
            Sink listener = new Sink(API + "IWearableListener") {
                @Override void accept(int code, Parcel p) {
                    check(code == 1 && calls <= 2, "listener lifetime");
                    check(rows(SafeParcel.required(p), local, calls) == 1, "event window");
                }
            };
            try (Link listenerLink = new Link(client, BIND)) {
                IBinder other = connect(listenerLink.await(), 14, APP, 0, null);
                listen(other, listener, true, 0);
                listen(other, listener, true, 4001);
                Reply put = put(service, "wear:/in/a", PAYLOAD, false, 0);
                check(local.equals(put.uri) && Arrays.equals(PAYLOAD, put.bytes), "canonical node");
                put(service, "wear://local/in/a", PAYLOAD, false, 0);
                put(service, "wear:/other", PAYLOAD, false, 0);
                check(listener.calls == 1, "filter and unchanged writes");
                check(query(service, 8, null, 0, 0).count == 2, "all items");
                check(query(service, 40, "wear://*/in/", 1, 0).count == 1, "wildcard prefix");
                check(query(service, 9, "wear://other/in/a", 0, 0).count == 0, "no peer data");
                check(query(service, 41, "wear://*/in/", 1, 0).count == 1 && listener.calls == 2, "bulk delete");
                check(query(service, 7, local.toString(), 0, 0).uri == null, "missing item");
                listen(other, listener, false, 0);
                listen(other, listener, false, 4002);
                listen(other, listener, true, 0);
            }
            put(service, "wear:/in/a", PAYLOAD, false, 0);
            check(listener.calls == 2, "released observer");
            put(service, "wear:/in/a", new byte[102401], false, 4003);
            put(service, "wear:/in/a", PAYLOAD, true, 4005);
            put(service, "wear://remote/in/a", PAYLOAD, false, 4004);
            for (String invalid : new String[]{"file:///a", "content://picker/item", "wear://a@b/in",
                    "wear:opaque", "wear:/in/a?query", "wear:/in/a#part", "wear://a:83/x", "wear:////in"}) {
                put(service, invalid, PAYLOAD, false, 10);
            }
            query(service, 41, "wear:/", 2, 10);
            query(service, 7, null, 0, 10);
            query(service, 7, "wear://*/in/a", 0, 10);
            check(query(service, 8, null, 0, 0).count == 2, "rejected requests preserved data");
            capability(service, true, "notes", 0);
            capability(service, true, "notes", 4006);
            capability(service, true, "invalid/name", 10);
            return node;
        }
    }

    private static void restart(File dir, String id, boolean same) throws Exception {
        try (Client client = new Client(dir); Link link = new Link(client, BIND)) {
            IBinder service = connect(link.await(), 14, APP, 0, null);
            check(id.equals(node(service)) == same, "Wear ID profile boundary");
            Reply reply = query(service, 7, "wear:/in/a", 0, 0);
            if (same) {
                check(Arrays.equals(PAYLOAD, reply.bytes), "data survives restart");
                capability(service, false, "notes", 0);
                check(query(service, 11, "wear://local/other", 0, 0).count == 1, "single deletion");
                for (int i = 0; i < 5; i++) put(service, "wear:/quota/" + i, new byte[102400], false, 0);
                put(service, "wear:/quota/over", new byte[16384], false, 4003);
                check(query(service, 40, "wear:/quota/", 1, 0).count == 5, "quota list");
                check(query(service, 41, "wear:/", 1, 0).count == 6, "clear own data");
            } else check(reply.uri == null, "no cross-profile data");
            capability(service, false, "notes", 4007);
        }
    }

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        File dir = Files.createTempDirectory(new File("build").toPath(), "wear-test-").toFile();
        File other = Files.createTempDirectory(new File("build").toPath(), "wear-other-").toFile();
        try {
            String id;
            try (Client client = new Client(dir)) { id = first(client); }
            restart(other, id, false);
            restart(dir, id, true);
        } finally {
            Looper.shirazShutdownMain();
            for (File root : new File[]{dir, other}) {
                for (File file : root.listFiles()) Files.delete(file.toPath());
                Files.delete(root.toPath());
            }
        }
        System.out.println("PLAY_WEARABLE_OK");
    }
}
