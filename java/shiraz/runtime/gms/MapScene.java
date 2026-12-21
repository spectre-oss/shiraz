// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.graphics.Canvas;
import android.os.RemoteException;
import java.util.ArrayList;
import java.util.Collections;
import static shiraz.runtime.gms.MapCamera.Frame;

final class MapScene {
    final MapDelegate map;
    private final ArrayList<MapOverlay> overlays = new ArrayList<MapOverlay>();
    int sequence;
    boolean dirty;
    MapMarker info;

    MapScene(MapDelegate owner) { map = owner; }

    MapOverlay add(int code, SafeParcel options) throws RemoteException {
        if (overlays.size() >= 1024) throw new IllegalStateException("Map overlay limit");
        MapOverlay item;
        switch (code) {
            case 9: case 10: case 35: item = new MapShape(this, code, options); break;
            case 11: item = new MapMarker(this, options); break;
            case 12: item = new MapGround(this, options); break;
            case 13: item = new MapTiles(this, options); break;
            default: throw new IllegalArgumentException("Invalid overlay");
        }
        overlays.add(item);
        dirty = true;
        map.view.invalidate();
        return item;
    }

    void remove(MapOverlay item) {
        if (!overlays.remove(item)) return;
        if (info == item) info(null);
        item.close();
        map.view.invalidate();
    }

    void clear() {
        ArrayList<MapOverlay> previous = new ArrayList<MapOverlay>(overlays);
        overlays.clear();
        info(null);
        for (MapOverlay item : previous) item.close();
        map.view.invalidate();
    }

    void info(MapMarker item) {
        MapMarker previous = info;
        info = item;
        if (previous != null && previous != item) {
            previous.hideInfo();
            map.events.fire(86, previous);
        }
        if (info != null) info.refreshInfo();
        map.view.invalidate();
    }

    void trim() {
        for (MapOverlay item : overlays) item.trim();
    }

    boolean ready() {
        for (MapOverlay item : overlays) if (item.visible && !item.ready()) return false;
        return true;
    }

    boolean marked(Frame frame, android.graphics.PointF place) {
        for (MapOverlay item : overlays) {
            if (!(item instanceof MapMarker) || !item.visible) continue;
            android.graphics.PointF tip = frame.to(((MapMarker) item).position);
            if (Math.hypot(place.x - tip.x, place.y - tip.y) < 11 * frame.density) return true;
        }
        return false;
    }

    private void order() {
        if (dirty) { Collections.sort(overlays); dirty = false; }
    }

    void draw(Canvas canvas, Frame frame) {
        order();
        for (MapOverlay item : overlays) if (item.visible) item.draw(canvas, frame);
        if (info != null) info.drawInfo(canvas, frame);
    }

    private MapOverlay hit(Frame f, float x, float y) {
        order();
        for (int i = overlays.size() - 1; i >= 0; i--) {
            MapOverlay item = overlays.get(i);
            if (item.visible && item.clickable && item.hit(f, x, y)) return item;
        }
        return null;
    }

    MapMarker draggable(Frame f, float x, float y) {
        MapOverlay item = hit(f, x, y);
        return item instanceof MapMarker && ((MapMarker) item).draggable ? (MapMarker) item : null;
    }

    boolean tap(Frame frame, float x, float y, boolean hold) {
        if (info != null && info.box.contains(x, y)) {
            map.events.fire(hold ? 84 : 32, info);
            return true;
        }
        if (hold) return false;
        MapOverlay item = hit(frame, x, y);
        if (item == null) { info(null); return false; }
        boolean consumed = map.events.fire(item.slot, item);
        if (!consumed && item instanceof MapMarker && item.isBinderAlive()) {
            MapMarker marker = (MapMarker) item;
            info(marker);
            MapCamera now = map.camera;
            map.move(new MapCamera(marker.position, now.zoom, now.tilt, now.bearing), 220, null, 2);
        }
        return true;
    }
}
