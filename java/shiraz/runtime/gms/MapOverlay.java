// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.graphics.Canvas;
import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;
import static shiraz.runtime.gms.MapCamera.*;
import static shiraz.runtime.gms.MapsCreator.MODEL;

/** Object identity belongs to a single map. Tags remain opaque local wrappers. */
abstract class MapOverlay extends Endpoint implements Comparable<MapOverlay> {
    final MapScene scene;
    final String id;
    final int slot;
    final int serial;
    boolean visible, clickable;
    float z;
    IBinder tag;

    MapOverlay(MapScene scene, String type, String prefix, int slot) {
        super(MODEL + "I" + type + "Delegate");
        this.scene = scene;
        this.slot = slot;
        serial = ++scene.sequence;
        id = prefix + serial;
    }

    @Override public int compareTo(MapOverlay other) {
        // Markers have a separate stack above surface overlays.
        if ((slot == 30) != (other.slot == 30)) return slot == 30 ? 1 : -1;
        int order = Float.compare(z, other.z);
        return order == 0 ? Integer.compare(serial, other.serial) : order;
    }

    abstract void draw(Canvas canvas, Frame frame);
    abstract boolean handle(int code, Parcel data, Parcel out) throws RemoteException;
    boolean hit(Frame frame, float x, float y) { return false; }
    boolean ready() { return true; }
    void trim() { }

    final void zIndex(float value) {
        z = finite(value);
        scene.dirty = true;
        invalidate();
    }

    final void show(boolean flag) {
        visible = flag;
        if (!flag && scene.info == this) scene.info(null);
        invalidate();
    }

    final void invalidate() { scene.map.view.invalidate(); }
    static void bool(Parcel out, boolean value) { out.writeInt(value ? 1 : 0); }

    final boolean identity(int code, int first, Parcel data, Parcel out) {
        if (code == first) bool(out, data.readStrongBinder() == this);
        else if (code == first + 1) out.writeInt(System.identityHashCode(this));
        else return false;
        return true;
    }

    @Override final boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        if (response == null) return false;
        response.writeNoException();
        if (code == 1) scene.remove(this);
        else if (code == (this instanceof MapTiles ? 3 : 2)) response.writeString(id);
        else if (!handle(code, data, response)) return false;
        data.enforceNoDataAvail();
        return true;
    }

    @Override public void close() {
        super.close();
        tag = null;
        trim();
    }
}
