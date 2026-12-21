// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.app.PendingIntent;
import android.content.Intent;
import android.location.Location;
import android.location.LocationListener;
import android.location.LocationManager;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.os.RemoteException;
import android.os.SystemClock;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;

/** Session-scoped circular geofences fed by a single, permission-checked Android listener. */
final class Geofences implements LocationListener, AutoCloseable {
    private static final int ENTER = 1, EXIT = 2, DWELL = 4;
    private static final int UNAVAILABLE = 1000, TOO_MANY = 1001, TOO_MANY_INTENTS = 1002, DENIED = 1004;
    private static final int MAX_FENCES = 100, MAX_INTENTS = 5;
    private static final String EXTRA = "com.google.android.location.intent.extra.";
    private final FusedLocation owner;
    private final LocationManager manager;
    private final LinkedHashMap<String, Region> active = new LinkedHashMap<String, Region>();
    private boolean registered;

    Geofences(FusedLocation owner, LocationManager manager) {
        this.owner = owner;
        this.manager = manager;
    }

    private static final class Region {
        final String id;
        final PendingIntent target;
        final Location center;
        final float radius;
        final long expiration;
        final int transitions, initial, dwell, responsiveness;
        boolean seen, inside, dwelled;
        long entered;

        Region(SafeParcel data, PendingIntent target, int initial) {
            this.target = target;
            this.initial = initial;
            id = data.string(1);
            expiration = data.number(2, Long.MIN_VALUE);
            double lat = data.real(4, Double.NaN), lon = data.real(5, Double.NaN);
            radius = data.decimal(6, Float.NaN);
            transitions = data.integer(7, 0);
            responsiveness = data.integer(8, 0);
            dwell = data.integer(9, -1);
            if (id == null || id.isEmpty() || id.length() > 100 || expiration < -1
                    || data.integer(3, 0) != 1 || !Double.isFinite(lat) || Math.abs(lat) > 90
                    || !Double.isFinite(lon) || Math.abs(lon) > 180 || !Float.isFinite(radius) || radius <= 0
                    || transitions == 0 || (transitions & ~7) != 0 || responsiveness < 0
                    || ((transitions & DWELL) != 0 && dwell < 0)) {
                throw new IllegalArgumentException("Invalid circular geofence");
            }
            center = new Location(LocationManager.FUSED_PROVIDER);
            center.setLatitude(lat);
            center.setLongitude(lon);
        }

        boolean expired(long now) { return expiration != -1 && now >= expiration; }

        int evaluate(Location location, long now) {
            boolean near = center.distanceTo(location) <= radius;
            int change = 0;
            if (!seen || near != inside) {
                int transition = near ? ENTER : EXIT;
                if (seen || (initial & transition) != 0) change = transition;
                entered = now;
                dwelled = !seen && (initial & DWELL) == 0;
                seen = true;
                inside = near;
            }
            if (inside && !dwelled && now - entered >= dwell) {
                change |= DWELL;
                dwelled = true;
            }
            return change & transitions;
        }

        byte[] bytes() {
            Parcel p = Parcel.obtain();
            try {
                int object = SafeParcel.beginObject(p);
                SafeParcel.putString(p, 1, id);
                SafeParcel.putLong(p, 2, expiration);
                SafeParcel.putInt(p, 3, 1);
                SafeParcel.putDouble(p, 4, center.getLatitude());
                SafeParcel.putDouble(p, 5, center.getLongitude());
                SafeParcel.putInt(p, 6, Float.floatToIntBits(radius));
                SafeParcel.putInt(p, 7, transitions);
                SafeParcel.putInt(p, 8, responsiveness);
                SafeParcel.putInt(p, 9, dwell);
                SafeParcel.putInt(p, 1000, 1);
                SafeParcel.finish(p, object);
                return p.marshall();
            } finally { p.recycle(); }
        }

        void send(Location fix, int transition) throws PendingIntent.CanceledException {
            ArrayList<byte[]> regions = new ArrayList<byte[]>();
            regions.add(bytes());
            Location location = new Location(fix);
            location.setProvider(LocationManager.FUSED_PROVIDER);
            Intent fill = new Intent().putExtra("gms_error_code", -1)
                    .putExtra(EXTRA + "transition", transition)
                    .putExtra(EXTRA + "geofence_list", (java.io.Serializable) regions)
                    .putExtra(EXTRA + "triggering_location", location);
            target.shirazSend(fill);
        }
    }

    private synchronized int add(List<Region> regions) {
        if (!owner.isBinderAlive() || regions.isEmpty()) return UNAVAILABLE;
        try { owner.coarse(2); } catch (SecurityException denied) { return DENIED; }
        String provider = owner.provider(false);
        if (provider == null) return UNAVAILABLE;
        LinkedHashMap<String, Region> updated = new LinkedHashMap<String, Region>(active);
        long now = SystemClock.elapsedRealtime();
        for (Region entry : regions) {
            if (entry.expired(now)) return Endpoint.DEVELOPER_ERROR;
            updated.put(entry.id, entry);
        }
        if (updated.size() > MAX_FENCES) return TOO_MANY;
        HashSet<PendingIntent> targets = new HashSet<PendingIntent>();
        for (Region region : updated.values()) targets.add(region.target);
        if (targets.size() > MAX_INTENTS) return TOO_MANY_INTENTS;
        if (!registered) {
            manager.requestLocationUpdates(provider, 1000L, 0f, this, Looper.getMainLooper());
            registered = true;
        }
        active.clear();
        active.putAll(updated);
        return Endpoint.SUCCESS;
    }

    private synchronized boolean current(Region region) {
        return owner.isBinderAlive() && active.get(region.id) == region;
    }

    @Override public void onLocationChanged(Location location) {
        List<Region> snapshot;
        synchronized (this) { snapshot = new ArrayList<Region>(active.values()); }
        for (Region region : snapshot) {
            int changes;
            synchronized (this) {
                if (!current(region) || !manager.shirazAllowsDelivery()) continue;
                try { owner.coarse(2); } catch (SecurityException revoked) { close(); return; }
                long now = SystemClock.elapsedRealtime();
                if (region.expired(now)) {
                    active.remove(region.id);
                    stopIfIdle();
                    continue;
                }
                changes = region.evaluate(location, now);
            }
            // Never call application code while holding the geofence monitor.
            try {
                for (int flag = ENTER; flag <= DWELL; flag <<= 1) {
                    if ((changes & flag) != 0 && current(region)) region.send(location, flag);
                }
            } catch (PendingIntent.CanceledException canceled) {
                remove(region.target, null);
            }
        }
    }

    private synchronized void remove(PendingIntent intent, List<String> ids) {
        if (intent != null) {
            LocationTarget.validateIntent(owner.context, intent);
            for (Region entry : new ArrayList<Region>(active.values())) {
                if (intent.equals(entry.target)) active.remove(entry.id);
            }
        } else {
            for (String id : ids) active.remove(id);
        }
        stopIfIdle();
    }

    private void stopIfIdle() {
        if (registered && active.isEmpty()) {
            manager.removeUpdates(this);
            registered = false;
        }
    }

    @Override public synchronized void close() {
        active.clear();
        stopIfIdle();
    }

    boolean dispatch(int code, Parcel data) throws RemoteException {
        boolean add = code == 1 || code == 57 || code == 97;
        boolean modern = code == 97 || code == 98;
        List<SafeParcel> descriptions = null;
        int initial = ENTER | DWELL;
        PendingIntent target = null;
        List<String> ids = new ArrayList<String>();
        if (add) {
            if (code == 1) descriptions = SafeParcel.readObjects(data, data.dataSize());
            else {
                SafeParcel request = SafeParcel.required(data);
                descriptions = request.objects(1);
                initial = request.integer(2, initial);
            }
            if ((initial & ~7) != 0 || descriptions.isEmpty()) throw invalid();
            target = data.readTypedObject(PendingIntent.CREATOR);
            LocationTarget.validateIntent(owner.context, target);
        } else if (code == 2) {
            target = data.readTypedObject(PendingIntent.CREATOR);
        } else if (code == 3) {
            String[] keys = data.createStringArray();
            if (keys == null) throw invalid();
            ids = Arrays.asList(keys);
        } else if (code != 4) {
            SafeParcel request = SafeParcel.required(data);
            ids = request.strings(1);
            target = request.parcelable(2, PendingIntent.CREATOR);
        }
        IBinder callback = data.readStrongBinder();
        if (code <= 4) owner.checkPackage(data.readString());
        data.enforceNoDataAvail();
        if (callback == null) throw invalid();
        int status = Endpoint.SUCCESS;
        if (add) {
            List<Region> regions = new ArrayList<Region>();
            for (SafeParcel description : descriptions) {
                Region region = new Region(description, target, initial);
                if (ids.contains(region.id)) throw invalid();
                regions.add(region);
                ids.add(region.id);
            }
            status = add(regions);
        } else if (code == 4) {
            synchronized (this) { ids.addAll(active.keySet()); close(); }
        } else {
            if ((target == null) == ids.isEmpty() || ids.size() > MAX_FENCES) throw invalid();
            for (String id : ids) if (id == null || id.length() > 100) throw invalid();
            remove(target, ids);
        }
        if (modern) Callback.status(callback, status);
        else {
            int method = add ? 1 : target == null ? 2 : 3;
            try (Callback c = new Callback(callback, LocationTarget.INTERNAL + "IGeofencerCallbacks", method)) {
                c.out.writeInt(status);
                if (method == 3) c.out.writeTypedObject(target, 0);
                else c.out.writeStringArray(ids.toArray(new String[ids.size()]));
                c.sendOneWay();
            }
        }
        return true;
    }

    private static IllegalArgumentException invalid() {
        return new IllegalArgumentException("Invalid geofence request");
    }
}
