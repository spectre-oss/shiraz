// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import static shiraz.runtime.gms.PlayServicesSmoke.*;

import android.content.res.Resources;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.os.RemoteException;
import java.io.ByteArrayInputStream;
import java.io.File;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;

public final class PlayClientSmoke {
    private static final String FIREBASE = "com.google.firebase.dynamiclinks.";
    private static final String URL = "https://links.example.invalid/open?";
    private static final String LONG = URL + "apn=" + APP + "&amv=45&link=https%3A%2F%2Fexample.invalid%2Fa%3Fq%3Db%2520c";

    private static final class TestResources extends Resources {
        TestResources() { super(PlayClientSmoke.class.getClassLoader()); }

        @Override public int getIdentifier(String name, String type, String pkg) {
            check(APP.equals(pkg) && "raw".equals(type), "application resources");
            if ("third_party_license_metadata".equals(name)) return 1;
            if ("third_party_licenses".equals(name)) return 2;
            throw new AssertionError("unexpected resource name");
        }

        @Override public InputStream openRawResource(int id) {
            String content = id == 1 ? "0:3 A\n3:4 Two words\r\n100:5 Bad\n0:300000 Oversized"
                    : "ABCüÖsuffix";
            return new ByteArrayInputStream(content.getBytes(StandardCharsets.UTF_8));
        }
    }

    private static void licenses(Client client) throws Exception {
        try (Link link = new Link(client, GMS + ".oss.licenses.service.START")) {
            IBinder service = connect(link.await(), 185, APP, 0, null);
            try (Call c = new Call(service)) {
                c.data.writeString("Two words");
                check("üÖ".equals(c.send(4).readString()), "metadata uses UTF-8 bytes");
            }
            for (String invalid : new String[]{"Bad", "Oversized", "Missing", "/outside"}) {
                try (Call c = new Call(service)) {
                    c.data.writeString(invalid);
                    check(c.send(4).readString() == null, "unavailable notice");
                }
            }
            try (Call c = new Call(service)) {
                c.data.writeInt(Integer.MAX_VALUE);
                c.send(5);
                throw new AssertionError("unbounded license list");
            } catch (IllegalArgumentException expected) { }
        }
    }

    private static void resolve(IBinder service, final String link, final int expected) throws RemoteException {
        Sink callback = new Sink(FIREBASE + "internal.IDynamicLinksCallbacks") {
            @Override void accept(int code, Parcel p) {
                check(code == 1, "link response");
                status(p, expected);
                if (expected != 0 || link == null) {
                    check(p.readInt() == 0, "no remote lookup");
                    return;
                }
                SafeParcel result = SafeParcel.required(p);
                check(link.equals(result.string(1)) && "https://example.invalid/a?q=b%20c".equals(result.string(2))
                        && result.integer(3, -1) == 45 && result.number(4, -1L) == 0L, "link and version");
            }
        };
        try (Call c = new Call(service)) {
            c.data.writeStrongBinder(callback);
            c.data.writeString(link);
            c.send(1);
            check(callback.calls == 1, "completed link");
        }
    }

    private static void links(Client client) throws Exception {
        try (Link link = new Link(client, FIREBASE + "service.START")) {
            IBinder service = connect(link.await(), 131, APP, 0, null);
            resolve(service, LONG, 0);
            resolve(service, LONG.replace(APP, "other.app"), 10);
            resolve(service, LONG + "&apn=" + APP, 10);
            resolve(service, LONG.replace("45", "-2"), 10);
            resolve(service, LONG.replace("https%3A", "file%3A"), 10);
            resolve(service, "https://example.invalid/short", 16);
            resolve(service, null, 0);
            Sink callback = new Sink(FIREBASE + "internal.IDynamicLinksCallbacks") {
                @Override void accept(int code, Parcel p) {
                    status(p, 16);
                    check(code == 2 && p.readInt() == 0, "no remote shortening");
                }
            };
            try (Call c = new Call(service)) {
                c.data.writeStrongBinder(callback);
                c.data.writeBundle(new Bundle());
                c.send(2);
                check(callback.calls == 1, "shorten response");
            }
        }
        try (Link link = new Link(client, GMS + ".appinvite.service.START")) {
            IBinder service = connect(link.await(), 77, APP, 0, null);
            Sink callback = new Sink(GMS + ".appinvite.internal.IAppInviteCallbacks") {
                @Override void accept(int code, Parcel p) {
                    status(p, 16);
                    if (code == 2) check(p.readInt() == 0, "no invitation");
                }
            };
            for (int i = 1; i <= 3; i++) try (Call c = new Call(service)) {
                c.data.writeStrongBinder(callback);
                if (i < 3) c.data.writeString("invite");
                c.send(i);
            }
            check(callback.calls == 3, "invite results");
        }
    }

    private static void metadata(Parcel p, String pkg) {
        int value = object(p);
        string(p, 2, pkg);
        end(p, value);
    }

    private static void analytics(Client client) throws Exception {
        try (Link link = new Link(client, GMS + ".measurement.START")) {
            IBinder service = connect(link.await(), 93, APP, 0, null);
            try (Call c = new Call(service)) {
                int event = object(c.data);
                string(c.data, 2, "local-test");
                end(c.data, event);
                metadata(c.data, APP);
                c.send(1).enforceNoDataAvail();
            }
            try (Call c = new Call(service)) {
                metadata(c.data, APP);
                c.data.writeInt(1);
                check(c.send(7).readInt() == 0, "no user properties");
            }
            try (Call c = new Call(service)) {
                metadata(c.data, APP);
                check(c.send(11).readString() == null, "no measurement ID");
            }
            try (Call c = new Call(service)) {
                metadata(c.data, "another.app");
                c.send(11);
                throw new AssertionError("foreign analytics identity");
            } catch (SecurityException expected) { }
            for (int i = 14; i <= 17; i++) try (Call c = new Call(service)) {
                if ((i & 1) != 0) c.data.writeString(APP);
                c.data.writeString(null);
                c.data.writeString(null);
                if (i <= 15) c.data.writeInt(1);
                if ((i & 1) == 0) metadata(c.data, APP);
                check(c.send(i).readInt() == 0, "no conditional property list");
            }
        }
        try (Link link = new Link(client, GMS + ".feedback.internal.IFeedbackService")) {
            IBinder service = connect(link.await(), 29, APP, 0, null);
            for (int code : new int[]{1, 3, 7}) try (Call c = new Call(service)) {
                int report = object(c.data);
                string(c.data, 4, "never send");
                end(c.data, report);
                check(c.send(code).readInt() == 0, "decline feedback");
            }
        }
        try (Link link = new Link(client, GMS + ".clearcut.bootcount.service.START")) {
            IBinder service = connect(link.await(), 124, APP, 0, null);
            Sink callback = new Sink(GMS + ".clearcut.internal.IBootCountCallbacks") {
                @Override void accept(int code, Parcel p) {
                    status(p, 16);
                    check(code == 1 && p.readInt() == 0, "host boot history unavailable");
                }
            };
            try (Call c = new Call(service)) {
                c.data.writeStrongBinder(callback);
                c.send(1);
                check(callback.calls == 1, "boot count response");
            }
        }
        try (Link link = new Link(client, GMS + ".languageprofile.service.START")) {
            IBinder service = connect(link.await(), 167, APP, 0, null);
            Sink callback = new Sink(GMS + ".languageprofile.internal.ILanguageProfileCallbacks") {
                @Override void accept(int code, Parcel p) {
                    status(p, 0);
                    check(code == calls + 1 && p.readInt() == 0, "no language profile");
                }
            };
            for (int i = 3; i <= 4; i++) try (Call c = new Call(service)) {
                c.data.writeString(null);
                c.data.writeInt(0);
                c.data.writeStrongBinder(callback);
                c.send(i);
            }
            check(callback.calls == 2, "no remote preferences");
        }
    }

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        File dir = Files.createTempDirectory(new File("build").toPath(), "play-client-").toFile();
        try (Client client = new Client(dir) {
            private final Resources resources = new TestResources();
            @Override public Resources getResources() { return resources; }
        }) {
            licenses(client);
            links(client);
            analytics(client);
            check(dir.listFiles().length == 0, "no retained reports");
        } finally {
            Looper.shirazShutdownMain();
            for (File f : dir.listFiles()) Files.delete(f.toPath());
            Files.delete(dir.toPath());
        }
        System.out.println("PLAY_CLIENT_OK");
    }
}
