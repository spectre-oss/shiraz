// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.os.RemoteException;
import java.io.File;
import java.nio.file.Files;
import java.util.List;
import static shiraz.runtime.gms.PlayServicesSmoke.*;

public final class PlayConfigurationSmoke {
    static final String MODULE = GMS + ".chimera.container.moduleinstall.ModuleInstallService.START";
    static final String INSTALL = GMS + ".common.moduleinstall.internal.IModuleInstallCallbacks";
    static final String USAGE = GMS + ".usagereporting.internal.IUsageReportingCallbacks";
    static final String CLEARCUT = GMS + ".clearcut.internal.IClearcutLoggerCallbacks";
    static final String CONFIG = GMS + ".phenotype.internal.IPhenotypeCallbacks";

    static void send(Call c, int code) throws RemoteException {
        check(c.remote.transact(code, c.data, null, IBinder.FLAG_ONEWAY), "one-way request " + code);
    }

    static void feature(Parcel request, String name, int min) {
        int mark = object(request);
        int field = start(request, 1);
        request.writeInt(1);
        int item = object(request);
        string(request, 1, name);
        integer(request, 2, min);
        end(request, item);
        end(request, field);
        string(request, 4, APP);
        end(request, mark);
    }

    static void module(IBinder service, final int method, String name, int min, final boolean ready)
            throws RemoteException {
        Sink callback = new Sink(INSTALL) {
            @Override void accept(int code, Parcel p) {
                check(method == code, "module callback");
                status(p, ready || method == 1 ? 0 : 46000);
                if (method == 1) {
                    SafeParcel result = SafeParcel.required(p);
                    check(result.flag(1, !ready) == ready, "feature availability");
                    check(result.integer(2, -1) == (ready ? 0 : 2), "unknown feature");
                } else if (ready) {
                    SafeParcel result = SafeParcel.required(p);
                    check(result.integer(1, -1) == 0 && result.flag(2, false), "already installed");
                } else check(p.readInt() == 0, "missing module should have no session");
            }
        };
        try (Call c = new Call(service)) {
            c.data.writeStrongBinder(callback);
            feature(c.data, name, min);
            if (method == 2) c.data.writeStrongBinder(null);
            c.send(method);
        }
        check(callback.calls == 1, "availability callback");
    }

    static void modules(Client client) throws RemoteException {
        try (Link link = new Link(client, MODULE)) {
            IBinder service = connect(link.await(), 308, APP, 0, "moduleinstall");
            module(service, 1, "app_set_id", 1, true);
            module(service, 1, "app_set_id", 2, false);
            module(service, 1, "missing", 1, false);
            module(service, 2, "location_updates_with_callback", 1, true);
            module(service, 2, "missing", 1, false);
        }
    }

    static void diagnostics(Client client) throws Exception {
        try (Link link = new Link(client, GMS + ".playlog.service.START")) {
            IBinder service = connect(link.await(), 24, APP, 0, null);
            for (int code : new int[]{2, 3}) try (Call c = new Call(service)) {
                c.data.writeString(APP);
                int context = object(c.data);
                string(c.data, 2, APP);
                end(c.data, context);
                if (code == 3) c.data.writeInt(2);
                int event = object(c.data);
                string(c.data, 19, "never logged");
                end(c.data, event);
                if (code == 3) end(c.data, object(c.data));
                send(c, code);
            }
            try (Call c = new Call(service)) {
                c.data.writeString("another.app");
                c.data.writeInt(0);
                c.data.writeInt(0);
                send(c, 2);
                throw new AssertionError("foreign Play Log caller");
            } catch (SecurityException expected) { }
        }
        try (Link link = new Link(client, GMS + ".usagereporting.service.START")) {
            IBinder service = connect(link.await(), 41, APP, 0, "usage_and_diagnostics_consents");
            Sink options = new Sink(USAGE) {
                @Override void accept(int code, Parcel p) {
                    if (code == 2) {
                        status(p, 0);
                        check(SafeParcel.required(p).integer(2, 0) == 2, "usage reporting enabled");
                    } else {
                        check(code == 3, "unexpected method");
                        status(p, 16);
                    }
                }
            };
            for (int code : new int[]{2, 3, 2}) try (Call c = new Call(service)) {
                if (code == 3) {
                    int object = object(c.data);
                    integer(c.data, 2, 1);
                    end(c.data, object);
                }
                c.data.writeStrongBinder(options);
                send(c, code);
            }
            check(options.calls == 3, "usage responses");
        }
        try (Link link = new Link(client, GMS + ".common.telemetry.service.START")) {
            IBinder service = connect(link.await(), 270, APP, 0, "CLIENT_TELEMETRY");
            try (Call c = new Call(service)) {
                int object = object(c.data);
                string(c.data, 23, "discarded event");
                end(c.data, object);
                send(c, 1);
            }
        }
        try (Link link = new Link(client, GMS + ".clearcut.service.START")) {
            IBinder service = connect(link.await(), 40, APP, 0, null);
            Sink log = new Sink(CLEARCUT) {
                @Override void accept(int code, Parcel p) {
                    if (code == 7) {
                        SafeParcel holder = SafeParcel.required(p);
                        check(holder.integer(1, -1) == 0 && holder.integer(2, -1) == 0, "log retained");
                    } else {
                        status(p, code == 2 || code == 3 ? 16 : 0);
                        if (code == 3 || code == 5) check(p.readLong() == 0, "debug enabled");
                    }
                }
            };
            for (int code = 1; code <= 7; code++) try (Call c = new Call(service)) {
                c.data.writeStrongBinder(log);
                if (code == 1) {
                    int object = object(c.data);
                    string(c.data, 3, "test event");
                    end(c.data, object);
                }
                send(c, code);
            }
            check(log.calls == 7, "Clearcut responses");
        }
        check(client.dir.list().length == 0, "wrote diagnostics to private storage");
    }

    static void snapshot(IBinder service, final boolean value) throws RemoteException {
        Sink response = new Sink(CONFIG) {
            @Override void accept(int code, Parcel p) {
                check(code == 4, "configuration method");
                status(p, 0);
                SafeParcel snapshot = SafeParcel.required(p);
                check(snapshot.string(2).startsWith("local-") && snapshot.number(7, 0) > 0, "local revision");
                List<SafeParcel> sets = snapshot.objects(4);
                if (!value) check(sets.isEmpty(), "foreign or stale flags");
                else {
                    SafeParcel flag = sets.get(0).objects(3).get(0);
                    check("demo".equals(flag.string(2)) && flag.flag(4, false), "flag value");
                }
            }
        };
        try (Call c = new Call(service)) {
            c.data.writeStrongBinder(response);
            c.data.writeString("local.namespace");
            c.data.writeString("");
            send(c, 4);
        }
        check(response.calls == 1, "snapshot");
    }

    static void config(Client client) throws RemoteException {
        try (Link link = new Link(client, GMS + ".phenotype.service.START")) {
            IBinder service = connect(link.await(), 51, APP, 0, null);
            snapshot(service, false);
            Sink changed = new Sink(CONFIG) {
                @Override void accept(int code, Parcel p) {
                    check(code == 12, "flag callback");
                    status(p, 0);
                }
            };
            try (Call c = new Call(service)) {
                c.data.writeStrongBinder(changed);
                c.data.writeString("local.namespace");
                c.data.writeString("");
                c.data.writeString("demo");
                c.data.writeInt(0);
                c.data.writeInt(2);
                c.data.writeString("true");
                send(c, 14);
            }
            snapshot(service, true);
            try (Link other = new Link(client, GMS + ".phenotype.service.START")) {
                snapshot(connect(other.await(), 51, APP, 0, null), false);
            }
            try (Call c = new Call(service)) {
                c.data.writeStrongBinder(changed);
                c.data.writeString("local.namespace");
                c.data.writeString("");
                send(c, 18);
            }
            check(changed.calls == 2, "flag changes");
            snapshot(service, false);
        }
    }

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        File dir = Files.createTempDirectory(new File("build").toPath(), "play-config-").toFile();
        try (Client client = new Client(dir)) {
            modules(client);
            diagnostics(client);
            config(client);
        } finally {
            Looper.shirazShutdownMain();
            Files.delete(dir.toPath());
        }
        System.out.println("PLAY_CONFIGURATION_OK");
    }
}
