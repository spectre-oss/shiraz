// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.graphics.Point;
import android.graphics.PointF;
import android.os.Parcel;
import static shiraz.runtime.gms.SafeParcel.*;

/** Normalized Web Mercator coordinates. Keep doubles until the final screen projection. */
final class MapCamera {
    static final double MAX_LAT = 85.0511287798066, WORLD_METERS = 40075016.68557849;
    static final float MIN_ZOOM = 0, MAX_ZOOM = 22;
    final Coord target;
    final float zoom, tilt, bearing;

    MapCamera(Coord target, float zoom, float tilt, float bearing) {
        this.target = target;
        this.zoom = clamp(zoom, MIN_ZOOM, MAX_ZOOM);
        this.tilt = clamp(tilt, 0, 60);
        this.bearing = (float) wrap(finite(bearing), 360);
    }

    static float finite(float n) {
        if (!Float.isFinite(n)) throw new IllegalArgumentException("Invalid map value");
        return n;
    }

    static float clamp(float n, float min, float max) {
        return Math.min(max, Math.max(min, finite(n)));
    }

    static double wrap(double n, double span) {
        double value = n % span;
        return value < 0 ? value + span : value;
    }

    static double delta(double normalized) {
        return normalized - Math.floor(normalized + .5);
    }

    static final class Coord {
        final double lat, lon, u, v;

        Coord(double lat, double lon) {
            if (!Double.isFinite(lat) || !Double.isFinite(lon)) throw new IllegalArgumentException("Invalid LatLng");
            this.lat = Math.min(90, Math.max(-90, lat));
            this.lon = lon >= -180 && lon < 180 ? lon : wrap(lon + 180, 360) - 180;
            double radians = Math.toRadians(Math.min(MAX_LAT, Math.max(-MAX_LAT, lat)));
            u = (this.lon + 180) / 360;
            v = .5 - Math.log(Math.tan(Math.PI / 4 + radians * .5)) / (2 * Math.PI);
        }

        static Coord project(double u, double v) {
            double latitude = Math.toDegrees(Math.atan(Math.sinh(Math.PI * (1 - 2 * Math.max(0, Math.min(1, v))))));
            return new Coord(latitude, wrap(u, 1) * 360 - 180);
        }

        static Coord read(SafeParcel p) {
            if (p == null) throw new IllegalArgumentException("Missing LatLng");
            return new Coord(p.real(2, 0), p.real(3, 0));
        }

        void write(Parcel out) {
            int obj = beginObject(out);
            putInt(out, 1, 1);
            putDouble(out, 2, lat);
            putDouble(out, 3, lon);
            finish(out, obj);
        }

        void put(Parcel out, int field) {
            int mark = begin(out, field);
            write(out);
            finish(out, mark);
        }

        void typed(Parcel out) { out.writeInt(1); write(out); }

        double units(double meters) {
            return meters / (WORLD_METERS * Math.cos(Math.toRadians(Math.max(-MAX_LAT, Math.min(MAX_LAT, lat)))));
        }
    }

    static final class Bounds {
        final Coord sw, ne;
        final double width;

        Bounds(Coord sw, Coord ne) {
            if (sw.lat > ne.lat) throw new IllegalArgumentException("Inverted map bounds");
            this.sw = sw;
            this.ne = ne;
            width = wrap(ne.u - sw.u, 1);
        }

        static Bounds read(SafeParcel p) {
            return p == null ? null : new Bounds(Coord.read(p.object(2)), Coord.read(p.object(3)));
        }

        void write(Parcel out) {
            int obj = beginObject(out);
            putInt(out, 1, 1);
            sw.put(out, 2);
            ne.put(out, 3);
            finish(out, obj);
        }

        Coord center() {
            return Coord.project(sw.u + width / 2, (sw.v + ne.v) / 2);
        }

        Coord clampTarget(Coord point) {
            double lon = point.lon;
            if (wrap(point.u - sw.u, 1) > width) {
                lon = Math.abs(delta(point.u - sw.u)) < Math.abs(delta(point.u - ne.u)) ? sw.lon : ne.lon;
            }
            return new Coord(Math.min(ne.lat, Math.max(point.lat, sw.lat)), lon);
        }
    }

    static MapCamera read(SafeParcel p) {
        return new MapCamera(Coord.read(p.object(2)), p.decimal(3, 0), p.decimal(4, 0), p.decimal(5, 0));
    }

    void typed(Parcel out) {
        int object = beginTyped(out);
        putInt(out, 1, 1);
        target.put(out, 2);
        putInt(out, 3, Float.floatToIntBits(zoom));
        putInt(out, 4, Float.floatToIntBits(tilt));
        putInt(out, 5, Float.floatToIntBits(bearing));
        finish(out, object);
    }

    MapCamera blend(MapCamera end, float t) {
        if (t >= 1) return end;
        Coord point = Coord.project(target.u + t * delta(end.target.u - target.u),
                target.v + t * (end.target.v - target.v));
        return new MapCamera(point, zoom + t * (end.zoom - zoom), tilt + t * (end.tilt - tilt),
                bearing + (float) (t * 360 * delta((end.bearing - bearing) / 360.0)));
    }

    /** Snapshot of one viewport. Y grows down, positive bearing rotates the map counterclockwise. */
    static final class Frame {
        final MapCamera camera;
        final float cx, cy, density;
        final int width, height, availableWidth, availableHeight;
        final double span, cos, sin, vertical;
        final double west, east, north, south;

        Frame(MapCamera camera, int width, int height, float scale, int[] padding) {
            this.camera = camera;
            this.width = width;
            this.height = height;
            availableWidth = Math.max(0, width - padding[0] - padding[2]);
            availableHeight = Math.max(0, height - padding[1] - padding[3]);
            cx = (width + padding[0] - padding[2]) * .5f;
            cy = (height + padding[1] - padding[3]) * .5f;
            density = clamp(scale, .5f, 8);
            span = 256 * density * Math.pow(2, camera.zoom);
            cos = Math.cos(Math.toRadians(camera.bearing));
            sin = Math.sin(Math.toRadians(camera.bearing));
            vertical = Math.cos(Math.toRadians(camera.tilt));
            double halfX = width * .5, halfY = height * .5;
            double dx = (Math.abs(cos) * halfX + Math.abs(sin) * halfY / vertical) / span;
            double dy = (Math.abs(sin) * halfX + Math.abs(cos) * halfY / vertical) / span;
            double u = camera.target.u + du(halfX - cx, halfY - cy);
            double v = camera.target.v + dv(halfX - cx, halfY - cy);
            west = u - dx; east = u + dx;
            north = v - dy; south = v + dy;
        }

        private double du(double x, double y) { return (cos * x - sin * y / vertical) / span; }
        private double dv(double x, double y) { return (sin * x + cos * y / vertical) / span; }

        Coord from(float x, float y) {
            return Coord.project(camera.target.u + du(x - cx, y - cy), camera.target.v + dv(x - cx, y - cy));
        }

        PointF to(Coord pos) {
            return screen(delta(pos.u - camera.target.u), pos.v - camera.target.v);
        }

        PointF screen(double dx, double dy) {
            return new PointF((float) (cx + span * (cos * dx + sin * dy)),
                    (float) (cy + span * vertical * (cos * dy - sin * dx)));
        }

        Point rounded(Coord pos) {
            PointF pt = to(pos);
            return new Point(Math.round(pt.x), Math.round(pt.y));
        }

        MapCamera scroll(float dx, float dy) {
            return new MapCamera(from(cx + dx, cy + dy), camera.zoom, camera.tilt, camera.bearing);
        }

        MapCamera focus(float zoom, float x, float y) {
            if (zoom == camera.zoom) return camera;
            if (x == cx && y == cy) return new MapCamera(camera.target, zoom, camera.tilt, camera.bearing);
            double fraction = 1 - Math.pow(2, camera.zoom - zoom);
            Coord next = Coord.project(camera.target.u + fraction * du(x - cx, y - cy),
                    camera.target.v + fraction * dv(x - cx, y - cy));
            return new MapCamera(next, zoom, camera.tilt, camera.bearing);
        }

        MapCamera fit(Bounds bounds, int w, int h, int margin) {
            if (w <= 0 || h <= 0 || margin < 0 || 2L * margin >= Math.min(w, h)) {
                throw new IllegalStateException("Map bounds require a measured viewport with room for padding");
            }
            double sx = (w - 2.0 * margin) / Math.max(1e-14, bounds.width);
            double sy = (h - 2.0 * margin) / Math.max(1e-14, bounds.sw.v - bounds.ne.v);
            return new MapCamera(bounds.center(), (float) (Math.log(Math.min(sx, sy) / (256 * density))
                    / Math.log(2)), 0, 0);
        }

        void visible(Parcel out) {
            int obj = beginTyped(out);
            putInt(out, 1, 1);
            from(0, height).put(out, 2);
            from(width, height).put(out, 3);
            from(0, 0).put(out, 4);
            from(width, 0).put(out, 5);
            // Bound the unwrapped viewport before normalizing across the date line.
            int field = begin(out, 6);
            boolean full = east - west >= 1;
            new Bounds(Coord.project(full ? 0 : west, south),
                    Coord.project(full ? 1 - 1e-12 : east, north)).write(out);
            finish(out, field);
            finish(out, obj);
        }
    }

    /** Camera updates can be created before a view has a size. Evaluate them at move time. */
    static final class Change {
        final int type;
        float x, y, value;
        int w, h, margin;
        MapCamera camera;
        Coord point;
        Bounds bounds;

        Change(int type, Parcel data) {
            this.type = type;
            switch (type) {
                case 1: case 2: break;
                case 3: x = finite(data.readFloat()); y = finite(data.readFloat()); break;
                case 4: case 5: value = finite(data.readFloat()); break;
                case 6: value = finite(data.readFloat()); x = data.readInt(); y = data.readInt(); break;
                case 7: camera = MapCamera.read(required(data)); break;
                case 8: case 9:
                    point = Coord.read(required(data));
                    if (type == 9) value = finite(data.readFloat());
                    break;
                case 10: case 11:
                    bounds = Bounds.read(required(data));
                    if (type == 11) { w = data.readInt(); h = data.readInt(); }
                    margin = data.readInt();
                    break;
                default: throw new IllegalArgumentException("Unknown camera update");
            }
        }

        MapCamera apply(Frame view, float min, float max) {
            MapCamera now = view.camera;
            switch (type) {
                case 1: return view.focus(clamp(now.zoom + 1, min, max), view.cx, view.cy);
                case 2: return view.focus(clamp(now.zoom - 1, min, max), view.cx, view.cy);
                case 3: return view.scroll(x, y);
                case 4: return view.focus(clamp(value, min, max), view.cx, view.cy);
                case 5: return view.focus(clamp(now.zoom + value, min, max), view.cx, view.cy);
                case 6: return view.focus(clamp(now.zoom + value, min, max), x, y);
                case 7: return camera;
                case 8: return new MapCamera(point, now.zoom, now.tilt, now.bearing);
                case 9: return new MapCamera(point, value, now.tilt, now.bearing);
                case 10: return view.fit(bounds, view.availableWidth, view.availableHeight, margin);
                default: return view.fit(bounds, w, h, margin);
            }
        }
    }
}
