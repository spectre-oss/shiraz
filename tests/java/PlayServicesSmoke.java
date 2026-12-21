// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.app.Application;
import android.content.ComponentName;
import android.content.ContentResolver;
import android.content.Context;
import android.content.ContextWrapper;
import android.content.Intent;
import android.content.ServiceConnection;
import android.content.SharedPreferences;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.os.Binder;
import android.os.Bundle;
import android.os.DeadObjectException;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.os.RemoteException;
import java.io.File;
import java.nio.file.Files;
import java.util.Arrays;
import java.util.Properties;
import java.util.UUID;
import shiraz.runtime.HostPackageManager;
import shiraz.runtime.HostPreferences;
import shiraz.runtime.HostServices;

/** Exercise discovery, lifecycle and the actual AIDL wire protocol without Google SDK dependencies. */
public final class PlayServicesSmoke {
    static final String GMS = "com.google.android.gms";
    static final String APP = "org.shiraz.test";
    static final String ADS = GMS + ".ads.identifier.service.START";
    static final String APP_SET = GMS + ".appset.service.START";
    static final String BLOCKS = GMS + ".auth.blockstore.service.START";
    static final String BLOCK_API = GMS + ".auth.blockstore.internal.";
    static final String CHIMERA = GMS + ".chimera";

    static void check(boolean value, String message) {
        if (!value) throw new AssertionError(message);
    }

    static class Client extends ContextWrapper implements AutoCloseable {
        final HostPreferences prefs;
        final HostServices services;
        final PackageManager manager;
        final File dir;
        Client(File dir) {
            super(null);
            this.dir = dir;
            Properties p = new Properties();
            p.setProperty("runtime.googleServices",
                    Boolean.toString("1".equals(System.getenv("SHIRAZ_INTERNAL_GOOGLE_SERVICES"))));
            PlayServices.initialize(p);
            p.setProperty("package", APP);
            p.setProperty("sourceDir", "/fixture/app.apk");
            p.setProperty("dataDir", dir.getPath());
            prefs = new HostPreferences(dir);
            manager = new HostPackageManager(p, this);
            services = new HostServices(this, new Application(), p);
        }
        @Override public android.content.res.Resources getResources() { return android.content.res.Resources.getSystem(); }
        @Override public android.content.res.Resources.Theme getTheme() { return getResources().newTheme(); }
        @Override public File getFilesDir() { return dir; }
        @Override public String getPackageName() { return APP; }
        @Override public Context getApplicationContext() { return this; }
        @Override public PackageManager getPackageManager() { return manager; }
        @Override public ContentResolver getContentResolver() { return new ContentResolver(this); }
        @Override public SharedPreferences getSharedPreferences(String name, int mode) { return prefs.get(name, mode); }
        @Override protected HostServices shirazServices() { return services; }
        @Override public void close() {
            services.close();
            prefs.close();
        }
    }

    static final class Link implements ServiceConnection, AutoCloseable {
        final Client client;
        final boolean bound;
        IBinder binder;
        Link(Client client, String action) {
            this(client, new Intent(action).setPackage(GMS));
        }
        Link(Client client, Intent intent) {
            this.client = client;
            bound = client.bindService(intent, this, Context.BIND_AUTO_CREATE);
            check(binder == null, "must deliver bind callback asynchronously");
        }
        @Override public void onServiceConnected(ComponentName name, IBinder service) {
            check(GMS.equals(name.getPackageName()) && binder == null, "bad service owner or duplicate callback");
            binder = service;
        }
        @Override public void onServiceDisconnected(ComponentName name) { throw new AssertionError("disconnect"); }
        IBinder await() {
            Looper.myLooper().shirazDispatchDue(100);
            check(bound && binder != null, "service connection");
            return binder;
        }
        @Override public void close() {
            client.unbindService(this);
            check(binder == null || !binder.isBinderAlive(), "root binder lifetime");
        }
    }

    static abstract class Sink extends Binder {
        final String descriptor;
        int calls;
        Sink(String descriptor) { this.descriptor = descriptor; }
        @Override protected boolean onTransact(int code, Parcel data, Parcel response, int flags) {
            data.enforceInterface(descriptor);
            calls++;
            accept(code, data);
            data.enforceNoDataAvail();
            if (response != null) response.writeNoException();
            return true;
        }
        abstract void accept(int code, Parcel p);
    }

    static final class Call implements AutoCloseable {
        final IBinder remote;
        final Parcel data = Parcel.obtain(), reply = Parcel.obtain();
        Call(IBinder remote) throws RemoteException {
            this.remote = remote;
            data.writeInterfaceToken(remote.getInterfaceDescriptor());
        }
        Parcel send(int code) throws RemoteException {
            check(remote.transact(code, data, reply, 0), "method " + code);
            reply.readException();
            return reply;
        }
        @Override public void close() { data.recycle(); reply.recycle(); }
    }

    // Write field headers independently of the service's SafeParcelable encoder.
    static int start(Parcel p, int field) {
        p.writeInt(0xffff0000 | field);
        p.writeInt(0);
        return p.dataPosition();
    }
    static int object(Parcel p) { p.writeInt(1); return start(p, 20293); }
    static void end(Parcel p, int marker) {
        int position = p.dataPosition();
        p.setDataPosition(marker - 4);
        p.writeInt(position - marker);
        p.setDataPosition(position);
    }
    static void integer(Parcel p, int id, int value) { p.writeInt(4 << 16 | id); p.writeInt(value); }
    static void string(Parcel p, int id, String value) {
        int marker = start(p, id);
        p.writeString(value);
        end(p, marker);
    }
    static void status(Parcel p, int code) {
        check(SafeParcel.required(p).integer(1, -1) == code, "expected Status " + code);
    }

    static IBinder connect(IBinder broker, int id, String caller, final int expected,
                           final String feature) throws RemoteException {
        check((GMS + ".common.internal.IGmsServiceBroker").equals(broker.getInterfaceDescriptor()), "broker");
        final IBinder[] target = new IBinder[1];
        Sink sink = new Sink(GMS + ".common.internal.IGmsCallbacks") {
            @Override void accept(int code, Parcel p) {
                check(code == (feature == null ? 1 : 3) && p.readInt() == expected, "broker response");
                target[0] = p.readStrongBinder();
                check((target[0] != null) == (expected == 0), "success binder");
                if (feature == null) check(p.readInt() == 0, "resolution");
                else {
                    SafeParcel info = SafeParcel.required(p);
                    boolean found = false;
                    for (SafeParcel x : info.objects(2)) {
                        if (feature.equals(x.string(1)) && x.number(3, -1L) > 0) found = true;
                    }
                    check(found, "ConnectionInfo feature " + feature);
                }
            }
        };
        try (Call c = new Call(broker)) {
            c.data.writeStrongBinder(sink);
            int marker = object(c.data);
            integer(c.data, 1, 6);
            integer(c.data, 2, id);
            integer(c.data, 3, 240000000);
            string(c.data, 4, caller);
            integer(c.data, 12, feature == null ? 0 : 1);
            string(c.data, 199, "future extension");
            end(c.data, marker);
            c.send(46).enforceNoDataAvail();
            check(sink.calls == 1, "broker callback count");
            return target[0];
        }
    }

    static String appSet(IBinder service) throws RemoteException {
        check((GMS + ".appset.internal.IAppSetService").equals(service.getInterfaceDescriptor()), "app set");
        final String[] id = new String[1];
        Sink sink = new Sink(GMS + ".appset.internal.IAppSetIdCallback") {
            @Override void accept(int code, Parcel p) {
                check(code == 1, "app set method");
                status(p, 0);
                SafeParcel result = SafeParcel.required(p);
                check(result.integer(2, 0) == 1, "ID must be scoped to this app");
                id[0] = UUID.fromString(result.string(1)).toString();
            }
        };
        try (Call c = new Call(service)) {
            int marker = object(c.data);
            string(c.data, 2, APP);
            end(c.data, marker);
            c.data.writeStrongBinder(sink);
            c.send(1);
            check(sink.calls == 1, "app ID callback");
            return id[0];
        }
    }

    static void store(IBinder service, final byte[] value, boolean cloud, final int expected) throws RemoteException {
        Sink sink = new Sink(BLOCK_API + "IStoreBytesCallback") {
            @Override void accept(int code, Parcel p) {
                status(p, expected);
                check(code == 1 && p.readInt() == (expected == 0 ? value.length : 0), "byte count");
            }
        };
        try (Call c = new Call(service)) {
            c.data.writeStrongBinder(sink);
            int marker = object(c.data);
            int field = start(c.data, 1);
            c.data.writeByteArray(value);
            end(c.data, field);
            integer(c.data, 2, cloud ? 1 : 0);
            end(c.data, marker);
            c.send(10);
            check(sink.calls == 1, "store callback");
        }
    }

    static void blocks(Client client, boolean first) throws RemoteException {
        try (Link link = new Link(client, BLOCKS)) {
            IBinder service = connect(link.await(), 258, APP, 0, "auth_blockstore");
            final byte[] pattern = {(byte) 0xf2, 7, 0, -3};
            if (first) {
                store(service, pattern, false, 0);
                store(service, new byte[1025], false, 40000);
                store(service, new byte[]{9}, true, 40002);
            }
            Sink sink = new Sink(BLOCK_API + "IRetrieveBytesCallback") {
                @Override void accept(int code, Parcel p) {
                    status(p, 0);
                    check(code == 1 && Arrays.equals(pattern, p.createByteArray()), "persisted bytes");
                }
            };
            try (Call c = new Call(service)) {
                c.data.writeStrongBinder(sink);
                c.send(2);
                check(sink.calls == 1, "retrieve callback");
            }
        }
    }

    static void rejectTruncated(IBinder broker) throws RemoteException {
        try (Call c = new Call(broker)) {
            c.data.writeStrongBinder(new Binder());
            c.data.writeInt(1);
            c.data.writeInt(0xffff4f45);
            c.data.writeInt(Integer.MAX_VALUE);
            try {
                c.send(46);
                throw new AssertionError("accepted oversized parcel");
            } catch (IllegalArgumentException expected) { }
        }
    }

    static void packageContext(Client client, boolean enabled) throws Exception {
        try {
            Context metadata = client.createPackageContext(GMS, 0);
            check(enabled && metadata.isRestricted() && GMS.equals(metadata.getPackageName()), "package context");
            check(metadata.getApplicationInfo().sourceDir == null && metadata.fileList().length == 0,
                    "unexpected package files");
            try {
                metadata.getSharedPreferences("private", 0);
                throw new AssertionError("exposed shared preferences");
            } catch (SecurityException expected) { }
            try {
                metadata.openFileInput("private");
                throw new AssertionError("exposed package storage");
            } catch (SecurityException expected) { }
            try {
                metadata.getClassLoader().loadClass(DynamiteLoader.ENTRY);
                throw new AssertionError("metadata context can load code");
            } catch (ClassNotFoundException expected) { }
            try {
                client.createPackageContext(GMS, Context.CONTEXT_INCLUDE_CODE);
                throw new AssertionError("code without explicit flag");
            } catch (SecurityException expected) { }
        } catch (PackageManager.NameNotFoundException missing) {
            if (enabled) throw missing;
            try {
                new DynamiteLoader();
                throw new AssertionError("loader while disabled");
            } catch (SecurityException expected) { }
            return;
        }
        Context context = client.createPackageContext(GMS, Context.CONTEXT_INCLUDE_CODE | Context.CONTEXT_IGNORE_SECURITY);
        ClassLoader loader = context.getClassLoader();
        for (String invalid : new String[]{GMS + ".googlecertificates", "shiraz.runtime.HostPreferences",
                "file:///tmp/module", "com.google.android.gms.measurement.internal.AppMeasurementDynamiteService"}) {
            try {
                loader.loadClass(invalid);
                throw new AssertionError("foreign class loaded " + invalid);
            } catch (ClassNotFoundException expected) { }
        }
        IBinder service = (IBinder) loader.loadClass(DynamiteLoader.ENTRY).newInstance();
        String name = GMS + ".measurement.dynamite";
        try (Call call = new Call(service)) {
            call.data.writeStrongBinder(new Binder());
            call.data.writeString(name);
            call.send(1);
            throw new AssertionError("untyped wrapper");
        } catch (IllegalArgumentException expected) { }
        for (String path : new String[]{"api/", "api_force_staging/"}) {
            for (String module : new String[]{name, "missing"}) {
                android.net.Uri uri = android.net.Uri.parse("content://" + CHIMERA + "/" + path + module);
                try (android.database.Cursor cursor = client.getContentResolver().query(uri, null, null, null, null)) {
                    check(cursor.moveToFirst() && cursor.getInt(0) == (module.equals(name) ? 186 : 0), "version");
                    check(cursor.isNull(2) && cursor.getInt(4) == 1, "no remote paths");
                    try (Call call = new Call(service)) {
                        call.data.writeStrongBinder(new LocalObject(client));
                        call.data.writeString(name);
                        call.data.writeInt(1);
                        call.data.writeStrongBinder(new LocalObject(cursor));
                        Context target = LocalObject.unwrap(call.send(8).readStrongBinder(), Context.class);
                        check((target != null) == module.equals(name), "cursor mismatch");
                        if (target != null) measurement(target, client);
                    }
                }
            }
        }
        check(client.dir.list().length == 0, "module wrote files");
    }

    static void measurement(Context module, Client client) throws Exception {
        String api = GMS + ".measurement.api.internal.";
        String entry = GMS + ".measurement.internal.AppMeasurementDynamiteService";
        IBinder binder = (IBinder) module.getClassLoader().loadClass(entry).newInstance();
        check((api + "IAppMeasurementDynamiteService").equals(binder.getInterfaceDescriptor()), "measurement interface");
        try (Call call = new Call(binder)) {
            call.data.writeStrongBinder(new LocalObject(client));
            call.data.writeInt(0);
            call.data.writeLong(1L);
            call.send(1);
        }
        Sink receiver = new Sink(api + "IBundleReceiver") {
            @Override void accept(int code, Parcel p) {
                check(code == 1, "callback");
                Bundle result = p.readBundle();
                if (calls == 1) check(!result.getBoolean("r", true), "collection active");
                else check(result == null, "identifier returned");
            }
        };
        try (Call call = new Call(binder)) {
            call.data.writeInt(1);
            call.send(39);
        }
        for (int code : new int[]{40, 19, 20, 46}) {
            try (Call call = new Call(binder)) {
                call.data.writeStrongBinder(receiver);
                call.send(code);
            }
        }
        check(receiver.calls == 4, "analytics client left waiting");
    }

    static void discovery(Client client, boolean enabled) throws Exception {
        packageContext(client, enabled);
        PackageManager manager = client.manager;
        Intent launch = new Intent(APP_SET).setPackage(GMS);
        ResolveInfo result = manager.resolveService(launch, 0);
        check((result != null) == enabled, "service visibility");
        check((manager.resolveContentProvider(CHIMERA, 0) != null) == enabled, "authority visibility");
        check(manager.resolveService(new Intent(launch).setPackage("elsewhere.test"), 0) == null, "foreign target");
        check(manager.resolveService(new Intent(launch).addCategory("elsewhere.test"), 0) == null, "category mismatch");
        Bundle b = new Bundle();
        b.putString("serviceActionBundleKey", APP_SET);
        try {
            Bundle response = client.getContentResolver().call(CHIMERA, "serviceIntentCall", null, b);
            check(enabled && response != null, "provider disabled");
            Intent resolved = response.getParcelable("serviceResponseIntentKey");
            check(result.serviceInfo.name.equals(resolved.getComponent().getClassName()), "dynamic intent");
        } catch (IllegalArgumentException missing) {
            if (enabled) throw missing;
        }
        try {
            PackageInfo p = manager.getPackageInfo(GMS, PackageManager.GET_SIGNATURES | PackageManager.GET_SERVICES);
            check(enabled && p.signatures.length == 0 && p.services.length >= 5, "unsigned local service metadata");
            check(manager.checkSignatures(GMS, APP) == PackageManager.SIGNATURE_NO_MATCH, "no platform signature");
        } catch (PackageManager.NameNotFoundException missing) {
            if (enabled) throw missing;
        }
        for (ServiceSpec spec : ServiceCatalog.SERVICES) {
            if (!spec.disabled) continue;
            for (String action : spec.actions) {
                Intent intent = new Intent(action).setPackage(GMS);
                ResolveInfo item = manager.resolveService(intent, PackageManager.GET_META_DATA);
                check((item != null) == enabled, "disabled broker discovery gate");
                if (enabled) {
                    check(!item.serviceInfo.metaData.getBoolean("shiraz.services.available", true), "false advertisement");
                    try (Link link = new Link(client, intent)) {
                        connect(link.await(), spec.id, APP, 23, null);
                        connect(link.await(), 999999, APP, 16, null);
                    }
                }
            }
        }
        Link cancelled = new Link(client, ADS);
        check(cancelled.bound == enabled, "bind gate");
        cancelled.close();
        Looper.myLooper().shirazDispatchDue(100);
        check(cancelled.binder == null, "callback after unbind");
    }

    static String exercise(Client client, boolean first) throws Exception {
        try (Link ads = new Link(client, ADS)) {
            IBinder service = ads.await();
            try (Call c = new Call(service)) {
                check("00000000-0000-0000-0000-000000000000".equals(c.send(1).readString()), "ad ID");
            }
            try (Call c = new Call(service)) {
                c.data.writeInt(0);
                check(c.send(2).readInt() == 1, "limit ad tracking");
            }
        }
        IBinder service;
        String id;
        try (Link link = new Link(client, APP_SET)) {
            IBinder broker = link.await();
            rejectTruncated(broker);
            connect(broker, 258, APP, 16, null);
            try {
                connect(broker, 300, "other.test", 0, null);
                throw new AssertionError("spoofed caller");
            } catch (SecurityException expected) { }
            service = connect(broker, 300, APP, 0, "app_set_id");
            id = appSet(service);
        }
        check(!service.isBinderAlive(), "endpoint lifetime");
        try {
            appSet(service);
            throw new AssertionError("stale handle");
        } catch (DeadObjectException expected) { }
        blocks(client, first);
        return id;
    }

    public static void main(String[] args) throws Exception {
        boolean enabled = "1".equals(System.getenv("SHIRAZ_INTERNAL_GOOGLE_SERVICES"));
        check(!PlayServices.enabled(), "services must be off before host initialization");
        Looper.prepareMainLooper();
        File dir = Files.createTempDirectory(new File("build").toPath(), "play-test-").toFile();
        try {
            String id = null;
            try (Client client = new Client(dir)) {
                Properties forged = new Properties();
                forged.setProperty("runtime.googleServices", Boolean.toString(!enabled));
                PlayServices.initialize(forged);
                check(PlayServices.enabled() == enabled, "policy cannot be reinitialized by the app");
                discovery(client, enabled);
                if (enabled) id = exercise(client, true);
            }
            if (enabled) {
                try (Client client = new Client(dir)) {
                    check(id.equals(exercise(client, false)), "app ID survives restarts");
                }
            }
        } finally {
            Looper.shirazShutdownMain();
            for (File file : dir.listFiles()) Files.delete(file.toPath());
            Files.delete(dir.toPath());
        }
        System.out.println(enabled ? "PLAY_SERVICES_LOCAL_OK" : "PLAY_SERVICES_OFF_OK");
    }
}
