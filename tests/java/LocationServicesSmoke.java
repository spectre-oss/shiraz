// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.app.PendingIntent;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.location.Location;
import android.location.LocationManager;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.os.RemoteException;
import android.os.SystemClock;
import java.io.File;
import java.nio.file.Files;
import java.util.ArrayList;
import shiraz.runtime.TestLocationConfig;
import static shiraz.runtime.gms.PlayServicesSmoke.*;

public final class LocationServicesSmoke {
    static final String ACTION = "com.google.android.location.internal.GoogleLocationManagerService.START";
    static final String API = GMS + ".location.";
    static final String INTERNAL = API + "internal.";
    static final String EXTRA = "com.google.android.location.intent.extra.";
    static final double LAT = 29.61743, LON = 52.51234;

    static final class App extends Client {
        boolean granted;
        final LocationManager manager;
        final ArrayList<Intent> events = new ArrayList<Intent>();
        App(File dir, boolean gps) {
            super(dir);
            manager = LocationManager.shirazForTest(this,
                    gps ? TestLocationConfig.parse(LAT + "," + LON + ",6") : null);
        }
        @Override public Object getSystemService(String key) { return LOCATION_SERVICE.equals(key) ? manager : null; }
        @Override public ClassLoader getClassLoader() { return LocationServicesSmoke.class.getClassLoader(); }
        @Override public int checkCallingOrSelfPermission(String name) {
            return granted ? PackageManager.PERMISSION_GRANTED : PackageManager.PERMISSION_DENIED;
        }
        @Override public void sendBroadcast(Intent event) { events.add(event); }
        @Override public void close() { super.close(); manager.shirazClose(); }
    }

    static final class Status extends Sink {
        final int expected;
        Status(int expected) { super(GMS + ".common.api.internal.IStatusCallback"); this.expected = expected; }
        @Override void accept(int code, Parcel p) { check(code == 1, "status method"); status(p, expected); }
    }

    static final class Fix extends Sink {
        final int expected;
        Location value;
        Fix(int expected) { super(INTERNAL + "ILocationStatusCallback"); this.expected = expected; }
        @Override void accept(int code, Parcel p) {
            check(code == 1, "location method");
            status(p, expected);
            value = p.readTypedObject(Location.CREATOR);
        }
    }

    static final class Changes extends Sink {
        int locations, availability, completed;
        Changes() { super(API + "ILocationCallback"); }
        @Override void accept(int code, Parcel p) {
            if (code == 1) {
                locations++;
                // Decode independently as the location client would.
                check(p.readInt() == 1 && p.readInt() == 0xffff4f45, "LocationResult header");
                int length = p.readInt(), start = p.dataPosition();
                check(p.readInt() == 0xffff0001, "locations field");
                p.readInt();
                check(p.readInt() == 1, "location count");
                verify(p.readTypedObject(Location.CREATOR));
                p.setDataPosition(start + length);
            } else if (code == 2) {
                availability++;
                check(SafeParcel.required(p).integer(4, -1) == 0, "available");
            } else if (code == 3) completed++;
            else throw new AssertionError("unexpected listener method");
        }
    }

    static void number(Parcel p, int id, long value) { p.writeInt(8 << 16 | id); p.writeLong(value); }
    static void binder(Parcel p, int id, IBinder value) {
        int mark = start(p, id);
        p.writeStrongBinder(value);
        end(p, mark);
    }
    static void receiver(Parcel p, int type, IBinder value) {
        int mark = object(p);
        integer(p, 1, type);
        binder(p, 3, value);
        end(p, mark);
    }
    static void pump() {
        for (int i = 0; i < 3; i++) Looper.myLooper().shirazDispatchDueNow(100);
    }
    static void verify(Location value) {
        check(value != null && value.isMock() && "fused".equals(value.getProvider()), "source");
        check(value.getLatitude() == LAT && value.getLongitude() == LON && value.getAccuracy() == 6, "coordinates");
    }

    static Location last(IBinder service) throws RemoteException {
        try (Call c = new Call(service)) {
            c.data.writeString(APP);
            return c.send(21).readTypedObject(Location.CREATOR);
        }
    }

    static IBinder current(IBinder service, Fix sink, boolean modern, long duration) throws RemoteException {
        try (Call c = new Call(service)) {
            int request = object(c.data);
            number(c.data, 1, 0L);
            number(c.data, 4, duration);
            end(c.data, request);
            if (modern) receiver(c.data, 4, sink); else c.data.writeStrongBinder(sink);
            IBinder token = c.send(modern ? 92 : 87).readStrongBinder();
            check((GMS + ".common.internal.ICancelToken").equals(token.getInterfaceDescriptor()), "cancel token");
            return token;
        }
    }

    static void checkLast(IBinder service, App app) throws RemoteException {
        try { last(service); throw new AssertionError("missing permission"); }
        catch (SecurityException denied) { }
        app.granted = true;
        verify(last(service));
        app.manager.shirazSetForeground(false);
        check(last(service) == null, "last location exposed in background");
        app.manager.shirazSetForeground(true);
        try (Call c = new Call(service)) {
            c.data.writeString("another.app");
            try { c.send(21); throw new AssertionError("foreign caller"); }
            catch (SecurityException denied) { }
        }
        try (Call c = new Call(service)) {
            Fix coarse = new Fix(0);
            int request = object(c.data);
            integer(c.data, 2, 1);
            end(c.data, request);
            receiver(c.data, 4, coarse);
            c.send(90);
            check(coarse.calls == 1 && coarse.value.getAccuracy() >= 2000 &&
                    coarse.value.getLatitude() != LAT && coarse.value.getLongitude() != LON, "coarse output");
        }
        try (Call c = new Call(service)) {
            Fix expired = new Fix(0);
            int request = object(c.data);
            number(c.data, 1, 0);
            end(c.data, request);
            c.data.writeStrongBinder(expired);
            c.send(82);
            check(expired.calls == 1 && expired.value == null, "must honor age");
        }
        try (Call c = new Call(service)) {
            int request = object(c.data);
            integer(c.data, 3, 1);
            end(c.data, request);
            c.data.writeStrongBinder(new Fix(0));
            try { c.send(82); throw new AssertionError("privileged bypass"); }
            catch (SecurityException denied) { }
        }
    }

    static void checkCurrent(IBinder service, App app) throws RemoteException {
        Fix denied = new Fix(16);
        IBinder token = current(service, denied, true, 5000);
        for (int i = 0; i < 2; i++) try (Call c = new Call(token)) { c.send(1); }
        pump();
        check(denied.calls == 1 && denied.value == null, "exactly one cancellation");
        Fix fix = new Fix(0);
        current(service, fix, false, 5000);
        pump();
        check(fix.calls == 1, "legacy current result");
        verify(fix.value);
        app.manager.shirazSetForeground(false);
        Fix timedOut = new Fix(0);
        current(service, timedOut, true, 5);
        SystemClock.sleep(15);
        pump();
        app.manager.shirazSetForeground(true);
        pump();
        check(timedOut.calls == 1 && timedOut.value == null, "timeout without a late result");
    }

    static void update(IBinder service, Changes sink, int count) throws RemoteException {
        try (Call c = new Call(service)) {
            receiver(c.data, 2, sink);
            if (count != 0) {
                int request = object(c.data);
                integer(c.data, 1, 100);
                number(c.data, 2, 0L);
                integer(c.data, 6, count);
                end(c.data, request);
            }
            Status status = new Status(0);
            c.data.writeStrongBinder(status);
            c.send(count == 0 ? 89 : 88);
            check(status.calls == 1, "stream registration");
        }
    }

    static void streams(IBinder service, App app) throws RemoteException {
        Changes changes = new Changes();
        update(service, changes, 1);
        pump();
        check(changes.locations == 1 && changes.availability == 1 && changes.completed == 1, "bounded stream");
        Changes cancelled = new Changes();
        update(service, cancelled, 10);
        update(service, cancelled, 0);
        pump();
        check(cancelled.calls == 0, "update delivered after removal");
        update(service, cancelled, 10);
        app.granted = false;
        pump();
        app.granted = true;
        check(cancelled.calls == 0, "revoked permission");
        Sink listener = new Sink(API + "ILocationListener") {
            @Override void accept(int code, Parcel p) {
                check(code == 1, "legacy listener");
                verify(p.readTypedObject(Location.CREATOR));
            }
        };
        try (Call c = new Call(service)) {
            int request = object(c.data);
            integer(c.data, 1, 102);
            end(c.data, request);
            c.data.writeStrongBinder(listener);
            c.send(8);
        }
        pump();
        try (Call c = new Call(service)) { c.data.writeStrongBinder(listener); c.send(10); }
        check(listener.calls == 1, "legacy updates");
    }

    static void settings(IBinder service, final boolean ready) throws RemoteException {
        Sink settings = new Sink(INTERNAL + "ISettingsCallbacks") {
            @Override void accept(int code, Parcel p) {
                SafeParcel value = SafeParcel.required(p);
                check(code == 1 && value.object(1).integer(1, -1) == (ready ? 0 : 8502), "settings");
                check(value.object(2).flag(1, false) == ready && !value.object(2).flag(3, false), "providers");
            }
        };
        try (Call c = new Call(service)) {
            int request = object(c.data);
            int list = start(c.data, 1);
            c.data.writeInt(1);
            int location = object(c.data);
            integer(c.data, 1, 100);
            end(c.data, location);
            end(c.data, list);
            end(c.data, request);
            c.data.writeStrongBinder(settings);
            c.data.writeString(APP);
            c.send(63);
        }
        check(settings.calls == 1, "settings callback");
        try (Call c = new Call(service)) {
            c.data.writeString(APP);
            check(SafeParcel.required(c.send(34)).integer(4, -1) == (ready ? 0 : 1000), "availability");
        }
    }

    static void register(IBinder service, PendingIntent target, int expected) throws RemoteException {
        try (Call c = new Call(service)) {
            int request = object(c.data);
            int list = start(c.data, 1);
            c.data.writeInt(1);
            int region = object(c.data);
            string(c.data, 1, "place");
            number(c.data, 2, -1L);
            integer(c.data, 3, 1);
            number(c.data, 4, Double.doubleToRawLongBits(LAT));
            number(c.data, 5, Double.doubleToRawLongBits(LON));
            integer(c.data, 6, Float.floatToRawIntBits(150f));
            integer(c.data, 7, 7);
            integer(c.data, 9, 0);
            end(c.data, region);
            end(c.data, list);
            integer(c.data, 2, 5);
            end(c.data, request);
            c.data.writeTypedObject(target, 0);
            Status status = new Status(expected);
            c.data.writeStrongBinder(status);
            c.send(97);
            check(status.calls == 1, "geofence registration");
        }
    }

    static void geofencing(IBinder service, App app) throws Exception {
        Intent event = new Intent("org.shiraz.test.GEOFENCE").setPackage(APP);
        PendingIntent target = PendingIntent.getBroadcast(app, 1, event, PendingIntent.FLAG_MUTABLE);
        Parcel p = Parcel.obtain();
        try {
            target.writeToParcel(p, 0);
            try { p.marshall(); throw new AssertionError("local capability serialized"); }
            catch (IllegalStateException expected) { }
            p.setDataPosition(0);
            check(target == PendingIntent.CREATOR.createFromParcel(p), "local identity");
        } finally { p.recycle(); }
        app.granted = false;
        register(service, target, 1004);
        app.granted = true;
        try {
            register(service, PendingIntent.getBroadcast(app, 2, event, PendingIntent.FLAG_IMMUTABLE), 0);
            throw new AssertionError("immutable geofence target");
        } catch (IllegalArgumentException expected) { }
        register(service, target, 0);
        pump();
        check(app.events.size() == 2, "initial enter and dwell");
        check(app.events.get(0).getIntExtra(EXTRA + "transition", 0) == 1, "enter");
        check(app.events.get(1).getIntExtra(EXTRA + "transition", 0) == 4, "dwell");
        verify(app.events.get(0).<Location>getParcelableExtra(EXTRA + "triggering_location"));
        ArrayList<?> list = (ArrayList<?>) app.events.get(0).getSerializableExtra(EXTRA + "geofence_list");
        check(list.size() == 1 && list.get(0) instanceof byte[], "region list");
        app.manager.shirazSetTestLocation(TestLocationConfig.parse("30,51,5"));
        SystemClock.sleep(1050);
        pump();
        check(app.events.size() == 3 && app.events.get(2).getIntExtra(EXTRA + "transition", 0) == 2, "exit");
        try (Call c = new Call(service)) {
            int request = object(c.data);
            int field = start(c.data, 2);
            target.writeToParcel(c.data, 0);
            end(c.data, field);
            end(c.data, request);
            Status status = new Status(0);
            c.data.writeStrongBinder(status);
            c.send(98);
            check(status.calls == 1, "geofence removal");
        }
        app.manager.shirazSetTestLocation(TestLocationConfig.parse(LAT + "," + LON + ",6"));
        SystemClock.sleep(1050);
        pump();
        check(app.events.size() == 3, "removed geofence");
        target.cancel();
    }

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        File dir = Files.createTempDirectory(new File("build").toPath(), "play-location-").toFile();
        try {
            try (App app = new App(dir, false); Link link = new Link(app, ACTION)) {
                app.granted = true;
                IBinder service = connect(link.await(), 23, APP, 0, "get_current_location");
                check(last(service) == null, "fabricated a fix");
                settings(service, false);
            }
            try (App app = new App(dir, true)) {
                Fix late = new Fix(0);
                Changes pending = new Changes();
                try (Link link = new Link(app, ACTION)) {
                    IBinder service = connect(link.await(), 23, APP, 0, "location_updates_with_callback");
                    checkLast(service, app);
                    settings(service, true);
                    checkCurrent(service, app);
                    streams(service, app);
                    geofencing(service, app);
                    current(service, late, true, 5000);
                    update(service, pending, 3);
                }
                pump();
                check(late.calls == 0 && pending.calls == 0, "callbacks after unbind");
            }
        } finally {
            Looper.shirazShutdownMain();
            Files.delete(dir.toPath());
        }
        System.out.println("PLAY_LOCATION_OK");
    }
}
