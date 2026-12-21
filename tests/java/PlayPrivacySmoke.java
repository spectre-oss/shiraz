// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.accounts.Account;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import java.io.File;
import java.nio.file.Files;
import static shiraz.runtime.gms.PlayServicesSmoke.*;

public final class PlayPrivacySmoke {
    private static final String STATUS = GMS + ".common.api.internal.IStatusCallback";
    private static final String HISTORY = GMS + ".semanticlocationhistory.internal.ISemanticLocationHistoryCallbacks";
    private static final String SHARING = GMS + ".locationsharingreporter.internal.";

    private static void caller(Parcel p, String name) {
        int mark = object(p);
        string(p, 3, name);
        end(p, mark);
    }

    private static void state(SafeParcel result) {
        check(result.integer(2, 1) == -1 && result.integer(3, 1) == -1, "history or reporting enabled");
        check(!result.flag(4, true) && !result.flag(5, true), "reporting allowed");
        check(result.integer(7, 0) != 0 && result.integer(8, -1) == -1, "opt-in or device tag");
    }

    private static void reports(Client client) throws Exception {
        try (Link link = new Link(client, "com.google.android.location.reporting.service.START")) {
            IBinder service = connect(link.await(), 22, APP, 0, null);
            Account account = new Account("demo@example.invalid", "com.google");
            for (int method : new int[]{1, 2, 3, 4, 6, 7, 8, 1}) try (Call c = new Call(service)) {
                if (method <= 2) c.data.writeTypedObject(account, 0);
                else if (method == 4) c.data.writeLong(4L);
                else {
                    int mark = object(c.data);
                    if (method == 6) {
                        int field = start(c.data, 2);
                        account.writeToParcel(c.data, 0);
                        end(c.data, field);
                    } else if (method == 8) integer(c.data, 2, 0);
                    end(c.data, mark);
                }
                Parcel response = c.send(method);
                if (method == 1) state(SafeParcel.required(response));
                else if (method == 3) check(SafeParcel.required(response).integer(2, 0) == 16, "upload accepted");
                else check(response.readInt() == (method == 4 ? 0 : method == 7 ? 16 : method == 8 ? 7 : 3),
                        "reporting status");
                response.enforceNoDataAvail();
            }
        }
    }

    private static void sharing(Client client) throws Exception {
        try (Link link = new Link(client, GMS + ".locationsharingreporter.service.START")) {
            IBinder service = connect(link.await(), 277, APP, 0, "STOP_LOCATION_REPORTING");
            for (int i = 1; i <= 8; i++) {
                final int method = i;
                String descriptor = method == 1 ? SHARING + "ILocationUploadCallbacks"
                        : method == 2 ? SHARING + "ILocationReportingStatusCallbacks"
                        : method == 8 ? SHARING + "ILocationReportingIssuesCallback" : STATUS;
                Sink result = new Sink(descriptor) {
                    @Override void accept(int code, Parcel p) {
                        check(code == 1, "sharing callback");
                        status(p, method == 6 ? 0 : 4);
                        if (!STATUS.equals(this.descriptor)) {
                            check(p.readInt() == 0 && p.readInt() == 0, "sharing details exposed");
                        }
                    }
                };
                try (Call c = new Call(service)) {
                    c.data.writeStrongBinder(result);
                    c.data.writeTypedObject(new Account("missing", "com.google"), 0);
                    if (method != 2 && method != 3 && method != 8) end(c.data, object(c.data));
                    c.data.writeInt(0);
                    c.send(method).enforceNoDataAvail();
                    check(result.calls == 1, "missing sharing response");
                }
            }
        }
    }

    private static void history(Client client) throws Exception {
        try (Link link = new Link(client, GMS + ".semanticlocationhistory.service.START")) {
            IBinder service = connect(link.await(), 314, APP, 0, "get_location_history_settings");
            int[] replies = {0, 5, 0, 0, 2, 3, 4, 6, 7, 8, 0, 9, 10, 0};
            for (int i = 1; i < replies.length; i++) {
                final int method = i, expected = replies[i];
                Sink result = new Sink(expected == 0 ? STATUS : HISTORY) {
                    @Override void accept(int code, Parcel p) {
                        if (expected == 0) {
                            check(code == 1, "backup callback");
                            status(p, method == 13 ? 16 : 4);
                            return;
                        }
                        check(code == expected, "history callback " + method);
                        if (method == 1) {
                            SafeParcel data = SafeParcel.required(p);
                            check(data.integer(3, -1) == 0 && data.objects(2).isEmpty(), "stored segments");
                        } else {
                            status(p, method == 6 ? 16 : 0);
                            if (method == 4 || method == 5 || method == 9) check(p.readInt() == 0, "inferred places");
                            if (method == 8) check(SafeParcel.required(p).objects(1).isEmpty(), "saved places");
                            if (method == 11) {
                                SafeParcel settings = SafeParcel.required(p);
                                check(!settings.flag(1, true), "timeline enabled");
                                state(settings.object(3));
                            }
                            if (method == 12) check(SafeParcel.required(p).objects(1).isEmpty(), "saved visits");
                        }
                        check(p.readInt() == 0, "history metadata");
                    }
                };
                try (Call c = new Call(service)) {
                    c.data.writeStrongBinder(result);
                    caller(c.data, APP);
                    if (i == 1 || i == 3 || i == 6 || i == 10) c.data.writeInt(0);
                    if (i == 7) { c.data.writeLong(0); c.data.writeLong(200); }
                    if (i == 13) { c.data.writeInt(0); c.data.writeInt(0); }
                    c.data.writeInt(0);
                    c.send(method).enforceNoDataAvail();
                    check(result.calls == 1, "history response missing");
                }
            }
            try (Call c = new Call(service)) {
                c.data.writeStrongBinder(null);
                caller(c.data, "foreign.app");
                c.data.writeInt(0);
                c.send(11);
                throw new AssertionError("foreign location history");
            } catch (SecurityException expected) { }
        }
    }

    private static void semantic(Client client) throws Exception {
        try (Link link = new Link(client, GMS + ".semanticlocation.service.START_ODLH")) {
            IBinder service = connect(link.await(), 173, APP, 0, null);
            for (final int code : new int[]{1, 2, 5, 6}) {
                Sink result = new Sink(STATUS) {
                    @Override void accept(int method, Parcel p) {
                        check(method == 1, "semantic callback");
                        status(p, code == 2 || code == 5 ? 0 : 16);
                    }
                };
                try (Call c = new Call(service)) {
                    caller(c.data, APP);
                    c.data.writeStrongBinder(result);
                    if (code == 1) c.data.writeInt(0);
                    c.data.writeInt(code == 5 ? 1 : 0);
                    if (code == 6) c.data.writeInt(0);
                    c.send(code);
                    check(result.calls == 1, "semantic response");
                }
            }
        }
    }

    private static void search(Client client) throws Exception {
        try (Link link = new Link(client, GMS + ".icing.INDEX_SERVICE")) {
            IBinder service = connect(link.await(), 21, APP, 0, null);
            try (Call c = new Call(service)) {
                c.data.writeString("test");
                c.data.writeString(APP);
                c.data.writeStringArray(new String[]{"demo@example.invalid"});
                c.data.writeInt(Integer.MAX_VALUE);
                c.data.writeInt(0);
                SafeParcel results = SafeParcel.required(c.send(2));
                check(results.strings(2).isEmpty() && results.strings(3).isEmpty(), "unexpected suggestions");
            }
            try (Call c = new Call(service)) {
                c.data.writeString("foreign.app");
                c.data.writeString(null);
                c.send(5);
                throw new AssertionError("foreign index");
            } catch (SecurityException expected) { }
        }
        try (Link link = new Link(client, GMS + ".icing.LIGHTWEIGHT_INDEX_SERVICE")) {
            IBinder service = connect(link.await(), 19, APP, 0, null);
            try (Call c = new Call(service)) {
                c.data.writeStrongBinder(null);
                c.data.writeString(APP);
                c.data.writeInt(1);
                int mark = object(c.data);
                string(c.data, 202, "never saved");
                end(c.data, mark);
                c.send(1).enforceNoDataAvail();
            }
        }
    }

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        File dir = Files.createTempDirectory(new File("build").toPath(), "play-privacy-").toFile();
        try (Client client = new Client(dir)) {
            reports(client);
            sharing(client);
            history(client);
            semantic(client);
            search(client);
            check(dir.list().length == 0, "unexpected profile data");
        } finally {
            Looper.shirazShutdownMain();
            Files.delete(dir.toPath());
        }
        System.out.println("PLAY_PRIVACY_OK");
    }
}
