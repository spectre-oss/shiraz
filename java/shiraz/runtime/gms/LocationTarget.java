// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.location.Location;
import android.os.IBinder;
import android.os.Parcel;
import android.os.Parcelable;
import android.os.RemoteException;
import android.os.SystemClock;
import java.util.Collections;

/** Both generations of the location AIDL use the same listener, callback and PendingIntent targets. */
final class LocationTarget {
    static final String LOCATION = "com.google.android.gms.location.";
    static final String INTERNAL = LOCATION + "internal.";
    static final int LISTENER = 1, CALLBACK = 2, INTENT = 3, STATUS = 4, AVAILABILITY = 5;
    final int type;
    final IBinder remote;
    final IBinder previous;
    final PendingIntent intent;

    LocationTarget(int type, IBinder remote, IBinder previous, PendingIntent intent) {
        this.type = type;
        this.remote = remote;
        this.previous = previous;
        this.intent = intent;
        if (type == INTENT) {
            if (intent == null || remote != null || previous != null) throw invalid();
        } else if (type < LISTENER || type > AVAILABILITY || remote == null || intent != null) {
            throw invalid();
        }
    }

    private static IllegalArgumentException invalid() {
        return new IllegalArgumentException("Invalid location receiver");
    }

    static LocationTarget decode(SafeParcel receiver) {
        return new LocationTarget(receiver.integer(1, 0), receiver.binder(3), receiver.binder(2),
                receiver.parcelable(4, PendingIntent.CREATOR));
    }

    static LocationTarget legacy(SafeParcel update) {
        IBinder listener = update.binder(3);
        IBinder callback = update.binder(5);
        PendingIntent target = update.parcelable(4, PendingIntent.CREATOR);
        if (listener != null && callback != null) throw invalid();
        if (target != null) return new LocationTarget(INTENT, listener != null ? listener : callback, null, target);
        return new LocationTarget(listener == null ? CALLBACK : LISTENER, listener == null ? callback : listener, null, null);
    }

    static IBinder readCallback(Parcel data, int type) {
        LocationTarget target = decode(SafeParcel.required(data));
        if (target.type != type) throw invalid();
        return target.remote;
    }

    static void validateIntent(Context context, PendingIntent intent) {
        if (intent == null || !context.getPackageName().equals(intent.getCreatorPackage())
                || intent.getCreatorUid() != android.os.Process.myUid()) {
            throw new SecurityException("Location updates require an app-owned PendingIntent");
        }
        if (intent.isImmutable()) throw new IllegalArgumentException("Location updates require a mutable PendingIntent");
    }

    void validate(Context context) {
        if (type == INTENT) validateIntent(context, intent);
        else if (type != LISTENER && type != CALLBACK) throw invalid();
    }

    Object key() { return type == INTENT ? intent : remote; }

    static void availability(Parcel out, boolean available) {
        int object = SafeParcel.beginTyped(out);
        SafeParcel.putInt(out, 1, 1);
        SafeParcel.putInt(out, 2, 1);
        SafeParcel.putLong(out, 3, SystemClock.elapsedRealtimeNanos());
        SafeParcel.putInt(out, 4, available ? 0 : 1000);
        SafeParcel.putInt(out, 6, available ? 1 : 0);
        SafeParcel.putInt(out, 1000, 1);
        SafeParcel.finish(out, object);
    }

    void onAvailability(boolean available) throws RemoteException {
        if (type != CALLBACK) return;
        try (Callback c = new Callback(remote, LOCATION + "ILocationCallback", 2)) {
            availability(c.out, available);
            c.sendOneWay();
        }
    }

    static void onLocation(IBinder callback, int status, Location value) throws RemoteException {
        try (Callback c = new Callback(callback, INTERNAL + "ILocationStatusCallback", 1)) {
            SafeParcel.status(c.out, status);
            c.out.writeTypedObject(value, 0);
            c.send();
        }
    }

    static void fusedStatus(IBinder callback, int status) throws RemoteException {
        if (callback == null) return;
        try (Callback c = new Callback(callback, INTERNAL + "IFusedLocationProviderCallback", 1)) {
            int object = SafeParcel.beginTyped(c.out);
            int field = SafeParcel.begin(c.out, 1);
            SafeParcel.writeStatus(c.out, status);
            SafeParcel.finish(c.out, field);
            SafeParcel.putInt(c.out, 1000, 1);
            SafeParcel.finish(c.out, object);
            c.sendOneWay();
        }
    }

    private static void writeResult(Parcel out, Location location) {
        int object = SafeParcel.beginObject(out);
        int field = SafeParcel.begin(out, 1);
        out.writeTypedList(Collections.singletonList(location));
        SafeParcel.finish(out, field);
        SafeParcel.putInt(out, 1000, 1);
        SafeParcel.finish(out, object);
    }

    private static Intent resultIntent(Context context, Location value) {
        Intent fill = new Intent().putExtra(android.location.LocationManager.KEY_LOCATION_CHANGED, value);
        Parcel p = Parcel.obtain();
        try {
            writeResult(p, value);
            fill.putExtra(LOCATION + "EXTRA_LOCATION_RESULT_BYTES", p.marshall());
            // The SDK expects its own Parcelable. Resolve only the standard class in
            // this app's loader and keep the raw bytes for clients without that class.
            Class<?> clazz = Class.forName(LOCATION + "LocationResult", false, context.getClassLoader());
            Object creator = clazz.getField("CREATOR").get(null);
            if (creator instanceof Parcelable.Creator<?>) {
                p.setDataPosition(0);
                Object result = ((Parcelable.Creator<?>) creator).createFromParcel(p);
                if (clazz.isInstance(result) && result instanceof Parcelable) {
                    fill.putExtra(LOCATION + "EXTRA_LOCATION_RESULT", (Parcelable) result);
                }
            }
        } catch (ReflectiveOperationException | LinkageError missingClient) {
            // An Android-only receiver can still consume the standard location extra.
        } finally {
            p.recycle();
        }
        return fill;
    }

    void deliver(Context context, Location value) throws RemoteException, PendingIntent.CanceledException {
        if (type == INTENT) {
            intent.send(context, 0, resultIntent(context, value));
        } else if (type == CALLBACK) {
            try (Callback c = new Callback(remote, LOCATION + "ILocationCallback", 1)) {
                c.out.writeInt(1);
                writeResult(c.out, value);
                c.sendOneWay();
            }
        } else {
            try (Callback c = new Callback(remote, LOCATION + "ILocationListener", 1)) {
                c.out.writeTypedObject(value, 0);
                c.sendOneWay();
            }
        }
    }

    void completed(IBinder fused) throws RemoteException {
        if (type == INTENT) return;
        String contract = fused != null ? INTERNAL + "IFusedLocationProviderCallback"
                : LOCATION + (type == CALLBACK ? "ILocationCallback" : "ILocationListener");
        try (Callback c = new Callback(fused != null ? fused : remote, contract,
                fused == null && type == CALLBACK ? 3 : 2)) {
            c.sendOneWay();
        }
    }
}
