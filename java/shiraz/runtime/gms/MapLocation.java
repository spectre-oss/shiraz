// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Context;
import android.content.pm.PackageManager;
import android.location.Location;
import android.location.LocationListener;
import android.location.LocationManager;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.os.RemoteException;
import static shiraz.runtime.gms.MapsCreator.API;

/** Foreground map dot. An app-supplied source never starts a system listener. */
final class MapLocation implements LocationListener {
    private final MapDelegate map;
    private IBinder source;
    private Endpoint callback;
    private LocationManager manager;
    private Location last;
    private boolean enabled;

    MapLocation(MapDelegate map) { this.map = map; }

    private boolean granted(String kind) {
        return map.owner.checkCallingOrSelfPermission("android.permission.ACCESS_" + kind + "_LOCATION")
                == PackageManager.PERMISSION_GRANTED;
    }

    private boolean precise() { return granted("FINE"); }
    private boolean permitted() { return source != null || precise() || granted("COARSE"); }

    boolean enabled() { return enabled && permitted(); }

    void enable(boolean requested) {
        if (requested && !permitted()) throw new SecurityException("Location permission required");
        enabled = requested;
        if (enabled) start();
        else stop();
        map.view.invalidate();
    }

    void source(IBinder value) {
        if (source == value) return;
        stop();
        source = value;
        if (enabled && !permitted()) enabled = false;
        start();
    }

    Location current() {
        if (last == null || !enabled() || !map.foreground()) return null;
        if (source != null) return new Location(last);
        if (manager == null || !manager.shirazAllowsDelivery()) return null;
        return FusedLocation.result(last, !precise());
    }

    void start() {
        if (!enabled || !map.foreground() || callback != null || manager != null) return;
        if (source != null) {
            callback = new Endpoint(API + "IOnLocationChangeListener") {
                @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
                    Location next;
                    if (code == 2) next = data.readTypedObject(Location.CREATOR);
                    else if (code == 1) next = LocalObject.unwrap(data.readStrongBinder(), Location.class);
                    else return false;
                    data.enforceNoDataAvail();
                    if (callback == this) onLocationChanged(next);
                    return true;
                }
            };
            try (Callback request = new Callback(source, API + "ILocationSourceDelegate", 1)) {
                request.out.writeStrongBinder(callback);
                request.send();
            } catch (RemoteException unavailable) {
                if (callback != null) callback.close();
                callback = null;
            }
        } else if (permitted()) {
            LocationManager candidate = (LocationManager) map.owner.getSystemService(Context.LOCATION_SERVICE);
            boolean fine = precise();
            String provider = FusedLocation.provider(candidate, fine, !fine);
            if (provider == null || !candidate.shirazAllowsDelivery()) return;
            manager = candidate;
            try {
                candidate.requestLocationUpdates(provider, 1000L, 0f, this, Looper.getMainLooper());
                onLocationChanged(candidate.getLastKnownLocation(provider));
            } catch (RuntimeException error) {
                stop();
                throw error;
            }
        }
    }

    @Override public void onLocationChanged(Location location) {
        if (!map.foreground() || !enabled() || location == null || !Double.isFinite(location.getLatitude())
                || !Double.isFinite(location.getLongitude())) return;
        if (source == null && (manager == null || !manager.shirazAllowsDelivery())) return;
        last = source != null ? new Location(location) : FusedLocation.result(location, !precise());
        map.view.invalidate();
        map.events.fire(36, last);
    }

    void stop() {
        last = null;
        if (manager != null) {
            manager.removeUpdates(this);
            manager = null;
        }
        if (callback != null) {
            callback.close();
            callback = null;
            try (Callback request = new Callback(source, API + "ILocationSourceDelegate", 2)) {
                request.send();
            } catch (RemoteException ignored) { }
        }
    }

    void close() {
        enabled = false;
        stop();
        source = null;
    }
}
