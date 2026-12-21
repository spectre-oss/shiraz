// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.graphics.Bitmap;
import android.location.Location;
import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;
import android.view.View;
import java.util.Arrays;
import static shiraz.runtime.gms.MapsCreator.API;

/** Listener slots use IGoogleMapDelegate's 1-based registration transaction numbers. */
final class MapEvents {
    private final IBinder[] listeners = new IBinder[108];

    private static String descriptor(int slot) {
        switch (slot) {
            case 27: return API + "IOnCameraChangeListener";
            case 28: return API + "IOnMapClickListener";
            case 29: return API + "IOnMapLongClickListener";
            case 30: return API + "IOnMarkerClickListener";
            case 31: return API + "IOnMarkerDragListener";
            case 32: return API + "IOnInfoWindowClickListener";
            case 33: return API + "IInfoWindowAdapter";
            case 36: return API + "IOnMyLocationChangeListener";
            case 37: return API + "IOnMyLocationButtonClickListener";
            case 42: return API + "IOnMapLoadedCallback";
            case 83: return API + "IOnGroundOverlayClickListener";
            case 84: return API + "IOnInfoWindowLongClickListener";
            case 85: return API + "IOnPolygonClickListener";
            case 86: return API + "IOnInfoWindowCloseListener";
            case 87: return API + "IOnPolylineClickListener";
            case 89: return API + "IOnCircleClickListener";
            case 96: return API + "IOnCameraMoveStartedListener";
            case 97: return API + "IOnCameraMoveListener";
            case 98: return API + "IOnCameraMoveCanceledListener";
            case 99: return API + "IOnCameraIdleListener";
            case 107: return API + "IOnMyLocationClickListener";
            default: return null;
        }
    }

    void clear() { Arrays.fill(listeners, null); }
    boolean has(int slot) { return listeners[slot] != null; }

    boolean register(int slot, Parcel in) {
        if (descriptor(slot) == null) return false;
        IBinder listener = in.readStrongBinder();
        in.enforceNoDataAvail();
        listeners[slot] = listener;
        return true;
    }

    boolean fire(int slot) { return fire(slot, 1, null); }
    boolean fire(int slot, Object value) { return fire(slot, 1, value); }

    boolean fire(int slot, int method, Object value) {
        IBinder target = listeners[slot];
        if (target == null) return false;
        if (slot == 42) listeners[slot] = null;
        try (Callback callback = new Callback(target, descriptor(slot), method)) {
            Parcel out = callback.out;
            switch (slot) {
                case 27: ((MapCamera) value).typed(out); break;
                case 28: case 29: ((MapCamera.Coord) value).typed(out); break;
                case 30: case 31: case 32: case 83: case 84: case 85: case 86: case 87: case 89:
                    out.writeStrongBinder((IBinder) value);
                    break;
                case 36: out.writeStrongBinder(new LocalObject(new Location((Location) value))); break;
                case 96: out.writeInt((Integer) value); break;
                case 107: out.writeTypedObject((Location) value, 0); break;
                default: break;
            }
            if (slot == 30 || slot == 37) {
                Parcel answer = Parcel.obtain();
                try {
                    callback.call(answer);
                    return answer.readInt() != 0;
                } finally { answer.recycle(); }
            }
            callback.send();
            return true;
        } catch (RemoteException unavailable) {
            if (target == listeners[slot]) listeners[slot] = null;
            return false;
        }
    }

    View info(IBinder marker, int method) {
        IBinder target = listeners[33];
        if (target == null) return null;
        Parcel answer = Parcel.obtain();
        try (Callback callback = new Callback(target, descriptor(33), method)) {
            callback.out.writeStrongBinder(marker);
            callback.call(answer);
            return LocalObject.unwrap(answer.readStrongBinder(), View.class);
        } catch (RemoteException unavailable) {
            return null;
        } finally { answer.recycle(); }
    }

    static void finished(IBinder target, boolean cancelled) {
        if (target == null) return;
        try (Callback callback = new Callback(target, API + "ICancelableCallback", cancelled ? 2 : 1)) {
            callback.send();
        } catch (RemoteException ignored) { }
    }

    static void snapshot(IBinder receiver, Bitmap image) {
        try (Callback callback = new Callback(receiver, API + "ISnapshotReadyCallback", 2)) {
            callback.out.writeStrongBinder(new LocalObject(image));
            callback.send();
        } catch (RemoteException ignored) { }
    }
}
