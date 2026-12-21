// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.app.PendingIntent;
import android.content.Context;
import android.content.pm.PackageManager;
import android.location.Location;
import android.location.LocationListener;
import android.location.LocationManager;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.os.RemoteException;
import android.os.SystemClock;
import java.util.ArrayList;
import java.util.HashMap;

/**
 * IGoogleLocationManagerService. Delegate provider selection, simulated
 * fixes and foreground transitions to this app's LocationManager.
 * No check-in, remote Wi-Fi lookup, background wakeup or implicit permission.
 */
final class FusedLocation extends Endpoint {
    private static final String FUSED = LocationManager.FUSED_PROVIDER;
    private static final String GPS = LocationManager.GPS_PROVIDER;
    private static final String NETWORK = LocationManager.NETWORK_PROVIDER;
    private static final int CANCELED = 16, SETTINGS_CHANGE_UNAVAILABLE = 8502;
    private static final int MAX_REQUESTS = 100;
    private static final long CURRENT_LIMIT_MS = 30000L;
    private static final int HIGH_ACCURACY = 100, BALANCED = 102, LOW_POWER = 104, PASSIVE = 105;

    private final LocationManager manager;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final ArrayList<Current> oneShots = new ArrayList<Current>();
    private final HashMap<Object, Stream> streams = new HashMap<Object, Stream>();
    private final Geofences geofences;

    FusedLocation(Context context, ServiceSpec spec) {
        super(context, spec, spec.descriptor);
        manager = (LocationManager) context.getSystemService(Context.LOCATION_SERVICE);
        geofences = new Geofences(this, manager);
    }

    private boolean granted(String permission) {
        return context.checkCallingOrSelfPermission(permission) == PackageManager.PERMISSION_GRANTED;
    }

    private boolean fine() { return granted("android.permission.ACCESS_FINE_LOCATION"); }

    boolean coarse(int granularity) {
        if (granularity < 0 || granularity > 2) throw new IllegalArgumentException("Invalid location granularity");
        boolean precise = fine();
        if (!precise && (granularity == 2 || !granted("android.permission.ACCESS_COARSE_LOCATION"))) {
            throw new SecurityException("Location permission required");
        }
        return !precise || granularity == 1;
    }

    String provider(boolean coarse) { return provider(manager, fine(), coarse); }

    static String provider(LocationManager manager, boolean fine, boolean coarse) {
        if (manager == null || !manager.isLocationEnabled()) return null;
        if (coarse && manager.isProviderEnabled(NETWORK)) return NETWORK;
        if (manager.isProviderEnabled(FUSED)) return FUSED;
        if (fine && manager.isProviderEnabled(GPS)) return GPS;
        return manager.isProviderEnabled(NETWORK) ? NETWORK : null;
    }

    private static int priority(SafeParcel request, int field) {
        int value = request.integer(field, BALANCED);
        if (value != HIGH_ACCURACY && value != BALANCED && value != LOW_POWER && value != PASSIVE) {
            throw new IllegalArgumentException("Invalid location priority");
        }
        return value;
    }

    private static void ordinary(SafeParcel request, int bypass, int identity) {
        if (request.flag(bypass, false) || request.object(identity) != null) {
            throw new SecurityException("Privileged location request");
        }
    }

    private boolean available() {
        return provider(coarse(0)) != null && manager.shirazAllowsDelivery();
    }

    // Do not leak an exact fix in secondary fields when coarse output was requested.
    static Location result(Location source, boolean coarse) {
        if (source == null) return null;
        if (!coarse) {
            Location copy = new Location(source);
            copy.setProvider(FUSED);
            return copy;
        }
        double lat = Math.rint(source.getLatitude() * 50.0) / 50.0;
        double scale = Math.max(1.0, Math.rint(Math.cos(Math.toRadians(lat)) * 50.0));
        Location approximate = new Location(FUSED);
        approximate.setLatitude(lat);
        approximate.setLongitude(Math.rint(source.getLongitude() * scale) / scale);
        approximate.setTime(source.getTime());
        approximate.setElapsedRealtimeNanos(source.getElapsedRealtimeNanos());
        approximate.setAccuracy(Math.max(2200f, source.getAccuracy()));
        approximate.setMock(source.isMock());
        return approximate;
    }

    private Location last(int granularity, long maxAge) {
        boolean coarse = coarse(granularity);
        if (maxAge < 0) throw new IllegalArgumentException("Invalid maximum location age");
        String source = provider(coarse);
        if (source == null || !manager.shirazAllowsDelivery() || maxAge == 0) return null;
        Location value = manager.getLastKnownLocation(source);
        if (value == null || value.getElapsedRealtimeAgeMillis() > maxAge) return null;
        return result(value, coarse);
    }

    private void caller(Parcel p) {
        String name = p.readString();
        if (name != null) checkPackage(name);
    }

    @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        switch (code) {
            case 7: case 21: case 80: {
                if (code == 21) caller(data);
                if (code == 80) data.readString(); // Attribution tag on the legacy API.
                data.enforceNoDataAvail();
                if (response == null) return false;
                Location value = last(0, Long.MAX_VALUE);
                response.writeNoException();
                response.writeTypedObject(value, 0);
                return true;
            }
            case 34: {
                caller(data);
                data.enforceNoDataAvail();
                if (response == null) return false;
                boolean ready = available();
                response.writeNoException();
                LocationTarget.availability(response, ready);
                return true;
            }
            case 82: case 90: {
                SafeParcel request = SafeParcel.required(data);
                IBinder callback = code == 82 ? data.readStrongBinder()
                        : LocationTarget.readCallback(data, LocationTarget.STATUS);
                data.enforceNoDataAvail();
                ordinary(request, 3, 5);
                LocationTarget.onLocation(callback, SUCCESS, last(request.integer(2, 0), request.number(1, Long.MAX_VALUE)));
                return true;
            }
            case 91: {
                SafeParcel request = SafeParcel.required(data);
                IBinder callback = LocationTarget.readCallback(data, LocationTarget.AVAILABILITY);
                data.enforceNoDataAvail();
                ordinary(request, 1, 2);
                try (Callback c = new Callback(callback, LocationTarget.INTERNAL + "ILocationAvailabilityStatusCallback", 1)) {
                    SafeParcel.status(c.out, SUCCESS);
                    LocationTarget.availability(c.out, available());
                    c.send();
                }
                return true;
            }
            case 87: case 92: {
                if (response == null) return false;
                SafeParcel request = SafeParcel.required(data);
                IBinder callback = code == 87 ? data.readStrongBinder()
                        : LocationTarget.readCallback(data, LocationTarget.STATUS);
                data.enforceNoDataAvail();
                ordinary(request, 5, 9);
                Current current = new Current(callback, request);
                current.start();
                response.writeNoException();
                response.writeStrongBinder(current);
                return true;
            }
            case 88: case 89: {
                LocationTarget target = LocationTarget.decode(SafeParcel.required(data));
                SafeParcel request = code == 88 ? SafeParcel.required(data) : null;
                IBinder callback = data.readStrongBinder();
                data.enforceNoDataAvail();
                if (callback == null) throw new IllegalArgumentException("Missing registration callback");
                Callback.status(callback, update(target, request, null, null));
                return true;
            }
            case 59: {
                SafeParcel change = SafeParcel.required(data);
                data.enforceNoDataAvail();
                int op = change.integer(1, 0);
                if (op != 1 && op != 2) throw new IllegalArgumentException("Invalid location operation");
                SafeParcel wrapped = op == 1 ? change.object(2) : null;
                SafeParcel request = op == 1 ? unwrap(wrapped) : null;
                IBinder callback = change.binder(6);
                int status = update(LocationTarget.legacy(change), request, wrapped, callback);
                LocationTarget.fusedStatus(callback, status);
                return true;
            }
            case 8: case 9: case 10: case 11: case 20: case 52: case 53:
                legacy(code, data);
                return true;
            case 63:
                settings(data);
                return true;
            case 67: {
                IBinder callback = data.readStrongBinder();
                data.enforceNoDataAvail();
                coarse(0);
                // Host LocationManager delivers each result immediately. There is no batch to flush.
                LocationTarget.fusedStatus(callback, SUCCESS);
                return true;
            }
            case 95: {
                IBinder callback = data.readStrongBinder();
                data.enforceNoDataAvail();
                try (Callback c = new Callback(callback, LocationTarget.INTERNAL + "IBooleanStatusCallback", 1)) {
                    SafeParcel.status(c.out, SUCCESS);
                    c.out.writeInt(0); // Google Location Accuracy is never active.
                    c.send();
                }
                return true;
            }
            case 84: case 85: case 96: {
                if (code == 84) data.readInt();
                else if (code == 85) data.readTypedObject(Location.CREATOR);
                else SafeParcel.required(data);
                IBinder callback = data.readStrongBinder();
                data.enforceNoDataAvail();
                Callback.status(callback, API_UNAVAILABLE);
                return true;
            }
            case 12: case 13:
                throw new SecurityException("Changing the location source requires a host action");
            case 1: case 2: case 3: case 4: case 57: case 74: case 97: case 98:
                return geofences.dispatch(code, data);
            default: return false;
        }
    }

    private void settings(Parcel in) throws RemoteException {
        SafeParcel request = SafeParcel.typed(in);
        IBinder callback = in.readStrongBinder();
        caller(in);
        in.enforceNoDataAvail();
        boolean gpsPresent = manager != null && manager.hasProvider(GPS);
        boolean networkPresent = manager != null && (manager.hasProvider(NETWORK) || manager.hasProvider(FUSED));
        boolean gps = gpsPresent && manager.isProviderEnabled(GPS);
        boolean network = networkPresent && (manager.isProviderEnabled(NETWORK) || manager.isProviderEnabled(FUSED));
        boolean usable = request == null || !request.flag(3, false);
        if (request != null) {
            for (SafeParcel location : request.objects(1)) {
                int mode = priority(location, 1);
                if (mode == HIGH_ACCURACY && !gps) usable = false;
                if (mode != PASSIVE && !gps && !network) usable = false;
            }
        }
        try (Callback c = new Callback(callback, LocationTarget.INTERNAL + "ISettingsCallbacks", 1)) {
            int object = SafeParcel.beginTyped(c.out);
            int status = SafeParcel.begin(c.out, 1);
            SafeParcel.writeStatus(c.out, usable ? SUCCESS : SETTINGS_CHANGE_UNAVAILABLE);
            SafeParcel.finish(c.out, status);
            int settings = SafeParcel.begin(c.out, 2);
            int states = SafeParcel.beginObject(c.out);
            SafeParcel.putInt(c.out, 1, gps ? 1 : 0);
            SafeParcel.putInt(c.out, 2, network ? 1 : 0);
            SafeParcel.putInt(c.out, 3, 0);
            SafeParcel.putInt(c.out, 4, gpsPresent ? 1 : 0);
            SafeParcel.putInt(c.out, 5, networkPresent ? 1 : 0);
            SafeParcel.putInt(c.out, 6, 0);
            SafeParcel.putInt(c.out, 1000, 1);
            SafeParcel.finish(c.out, states);
            SafeParcel.finish(c.out, settings);
            SafeParcel.putInt(c.out, 1000, 1);
            SafeParcel.finish(c.out, object);
            c.send();
        }
    }

    private static SafeParcel unwrap(SafeParcel wrapped) {
        SafeParcel request = wrapped == null ? null : wrapped.object(1);
        if (request == null) throw new IllegalArgumentException("Missing internal location request");
        if (wrapped.flag(7, false) || wrapped.flag(9, false) || wrapped.flag(11, false)) {
            throw new SecurityException("Privileged internal location request");
        }
        return request;
    }

    private void legacy(int code, Parcel data) {
        boolean add = code != 10 && code != 11;
        boolean intent = code == 9 || code == 11 || code == 53;
        SafeParcel request = add ? SafeParcel.required(data) : null;
        SafeParcel wrapped = null;
        if (code == 52 || code == 53) {
            wrapped = request;
            request = unwrap(wrapped);
        }
        LocationTarget target = intent ? new LocationTarget(LocationTarget.INTENT, null, null,
                data.readTypedObject(PendingIntent.CREATOR)) : new LocationTarget(LocationTarget.LISTENER,
                data.readStrongBinder(), null, null);
        if (code == 20) caller(data);
        data.enforceNoDataAvail();
        if (update(target, request, wrapped, null) != SUCCESS) {
            throw new UnsupportedOperationException("Location provider unavailable");
        }
    }

    /** A cancellation token is tied to one request and cannot cancel a later request. */
    private final class Current extends Endpoint implements LocationListener, Runnable {
        final IBinder callback;
        final int granularity, mode;
        final long maxAge, duration;
        private Location cached;
        private boolean listening;

        Current(IBinder callback, SafeParcel request) {
            super(FusedLocation.this.context, FusedLocation.this.spec, "com.google.android.gms.common.internal.ICancelToken");
            if (callback == null) throw new IllegalArgumentException("Missing location callback");
            this.callback = callback;
            mode = priority(request, 3);
            granularity = request.integer(2, 0);
            maxAge = request.number(1, 60000L);
            duration = Math.min(request.number(4, CURRENT_LIMIT_MS), CURRENT_LIMIT_MS);
            if (duration < 1 || maxAge < 0) throw new IllegalArgumentException("Invalid current location timing");
        }

        void start() {
            String source = provider(coarse(granularity));
            cached = last(granularity, maxAge);
            synchronized (FusedLocation.this) {
                if (!FusedLocation.this.isBinderAlive() || oneShots.size() >= MAX_REQUESTS) {
                    throw new IllegalStateException("Current location request limit");
                }
                oneShots.add(this);
                try {
                    if (cached == null && source != null && mode != PASSIVE) {
                        manager.requestLocationUpdates(source, 0L, 0f, this, main.getLooper());
                        listening = true;
                    }
                    if (!main.postDelayed(this, listening ? duration : 0L)) {
                        throw new IllegalStateException("Main looper stopped");
                    }
                } catch (RuntimeException error) {
                    remove();
                    throw error;
                }
            }
        }

        private boolean remove() {
            synchronized (FusedLocation.this) {
                if (!oneShots.remove(this)) return false;
                main.removeCallbacks(this);
                if (listening) manager.removeUpdates(this);
                cached = null;
                return true;
            }
        }

        private void finish(int status, Location value) {
            if (!remove() || !FusedLocation.this.isBinderAlive()) return;
            try {
                Location deliver = null;
                if (value != null && manager.shirazAllowsDelivery()) {
                    try { deliver = result(value, coarse(granularity)); }
                    catch (SecurityException revoked) { status = CANCELED; }
                }
                LocationTarget.onLocation(callback, status, deliver);
            } catch (RemoteException disconnected) {
                // There is no live registration left to retry.
            }
        }

        @Override public void run() { finish(SUCCESS, cached); }
        @Override public void onLocationChanged(Location location) { finish(SUCCESS, location); }
        @Override boolean dispatch(int code, Parcel data, Parcel response) {
            if (code != 1) return false;
            data.enforceNoDataAvail();
            finish(CANCELED, null);
            return true;
        }

        @Override public void close() {
            super.close();
            remove();
        }
    }

    private synchronized void remove(Object key) {
        Stream previous = streams.remove(key);
        if (previous != null) {
            main.removeCallbacks(previous);
            manager.removeUpdates(previous);
        }
    }

    private synchronized int update(LocationTarget target, SafeParcel request, SafeParcel wrapped, IBinder fused) {
        target.validate(context);
        if (!isBinderAlive()) return API_NOT_CONNECTED;
        if (request == null) {
            remove(target.key());
            return SUCCESS;
        }
        ordinary(request, 15, 17);
        if (streams.size() >= MAX_REQUESTS && !streams.containsKey(target.key())
                && !streams.containsKey(target.previous)) return INTERNAL_ERROR;
        Stream stream = new Stream(target, request, wrapped, fused);
        String source = provider(coarse(stream.granularity));
        if (source == null) return API_UNAVAILABLE;
        if (stream.expires <= SystemClock.elapsedRealtime()) return CANCELED;
        // A failed replacement leaves the old subscription live.
        manager.requestLocationUpdates(source, stream.interval, stream.distance, stream, main.getLooper());
        if (target.previous != null) remove(target.previous);
        remove(target.key());
        streams.put(target.key(), stream);
        if (!main.post(stream)) {
            remove(target.key());
            return API_NOT_CONNECTED;
        }
        return SUCCESS;
    }

    private final class Stream implements LocationListener, Runnable {
        final LocationTarget target;
        final IBinder fused;
        final int granularity;
        final long interval, expires, maxAge;
        final float distance;
        int remaining;
        boolean notified, delivered;

        Stream(LocationTarget target, SafeParcel request, SafeParcel wrapped, IBinder fused) {
            this.target = target;
            this.fused = fused;
            granularity = wrapped != null && wrapped.flag(8, false) ? 1 : request.integer(12, 0);
            long requested = request.number(2, 3600000L);
            long fastest = request.number(3, -1L);
            interval = priority(request, 1) == PASSIVE ? Long.MAX_VALUE : Math.max(requested, fastest);
            remaining = request.integer(6, Integer.MAX_VALUE);
            distance = request.decimal(7, 0f);
            long duration = request.number(10, Long.MAX_VALUE);
            long now = SystemClock.elapsedRealtime();
            long until = duration > Long.MAX_VALUE - now ? Long.MAX_VALUE : now + duration;
            expires = Math.min(request.number(5, Long.MAX_VALUE), until);
            long age = request.number(11, -1);
            if (wrapped != null) age = wrapped.number(14, age);
            maxAge = age < 0 ? requested : age;
            if (duration <= 0 || requested < 0 || fastest < -1 || remaining < 1 || age < -1
                    || !Float.isFinite(distance) || distance < 0) {
                throw new IllegalArgumentException("Invalid location subscription");
            }
        }

        private boolean valid() {
            synchronized (FusedLocation.this) {
                return isBinderAlive() && streams.get(target.key()) == this;
            }
        }

        private void stop(boolean completed) {
            synchronized (FusedLocation.this) {
                if (!valid()) return;
                remove(target.key());
            }
            if (completed) {
                try { target.completed(fused); } catch (RemoteException disconnected) { }
            }
        }

        private void announce(boolean ready) throws RemoteException {
            if (notified) return;
            notified = true;
            target.onAvailability(ready);
        }

        @Override public void run() {
            if (!valid()) return;
            long left = expires - SystemClock.elapsedRealtime();
            if (left <= 0) { stop(true); return; }
            try {
                announce(available());
            } catch (RemoteException | SecurityException unavailable) {
                stop(false);
                return;
            }
            synchronized (FusedLocation.this) {
                if (valid() && expires != Long.MAX_VALUE && !main.postDelayed(this, left)) stop(false);
            }
        }

        @Override public void onLocationChanged(Location value) {
            if (!valid()) return;
            if (SystemClock.elapsedRealtime() >= expires) { stop(true); return; }
            if (!manager.shirazAllowsDelivery()) return;
            try {
                boolean coarse = coarse(granularity);
                if (!delivered && maxAge > 0 && value.getElapsedRealtimeAgeMillis() > maxAge) return;
                announce(true);
                if (!valid()) return;
                target.deliver(context, result(value, coarse));
                delivered = true;
                if (--remaining == 0) stop(true);
            } catch (RemoteException | PendingIntent.CanceledException | SecurityException unavailable) {
                stop(false);
            }
        }

        @Override public void onProviderDisabled(String provider) {
            if (valid()) try { target.onAvailability(false); } catch (RemoteException gone) { stop(false); }
        }

        @Override public void onProviderEnabled(String provider) {
            if (valid()) try { target.onAvailability(available()); }
            catch (RemoteException | SecurityException gone) { stop(false); }
        }
    }

    @Override public synchronized void close() {
        super.close();
        for (Current current : new ArrayList<Current>(oneShots)) current.close();
        for (Object key : new ArrayList<Object>(streams.keySet())) remove(key);
        geofences.close();
    }
}
