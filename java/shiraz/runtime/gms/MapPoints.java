// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.graphics.Path;
import android.os.Parcel;
import static shiraz.runtime.gms.MapCamera.*;

/** Maps uses a typed LatLng list for a path, but nested untyped lists for polygon holes. */
final class MapPoints {
    static final Coord[] EMPTY = new Coord[0];
    static final Coord[][] NO_HOLES = new Coord[0][];
    private static final String LAT_LNG = MapsCreator.MAPS + "model.LatLng";
    private static final int LIMIT = 8192;

    private MapPoints() { }

    private static Coord[] points(Parcel p, int end, boolean named) {
        int count = p.readInt();
        if (count < -1 || count > LIMIT || count > (end - p.dataPosition()) / 8) {
            throw new IllegalArgumentException("Invalid coordinate count");
        }
        if (count <= 0) return EMPTY;
        Coord[] points = new Coord[count];
        for (int i = 0; i < count; i++) {
            int length = p.readInt();
            if (named) {
                if (length != 4 || !LAT_LNG.equals(p.readString())) throw new IllegalArgumentException("Invalid map point");
                length = 1;
            }
            int start = p.dataPosition();
            points[i] = Coord.read(new SafeParcel(p, end));
            if (length != 1 && length != p.dataPosition() - start) throw new IllegalArgumentException("Map point size");
        }
        return points;
    }

    static final SafeParcel.Decoder<Coord[]> LINE = new SafeParcel.Decoder<Coord[]>() {
        public Coord[] decode(Parcel p, int end) { return points(p, end, false); }
    };

    static final SafeParcel.Decoder<Coord[][]> HOLES = new SafeParcel.Decoder<Coord[][]>() {
        public Coord[][] decode(Parcel p, int end) {
            int count = p.readInt();
            if (count < -1 || count > 256) throw new IllegalArgumentException("Invalid polygon holes");
            if (count <= 0) return NO_HOLES;
            int total = 0;
            Coord[][] rings = new Coord[count][];
            for (int i = 0; i < count; i++) {
                // Decode exactly a list of positions without resolving app-supplied classes.
                if (p.readInt() != 11) throw new IllegalArgumentException("Expected polygon ring");
                rings[i] = points(p, end, true);
                total += rings[i].length;
                if (total > LIMIT) throw new IllegalArgumentException("Too many polygon vertices");
            }
            return rings;
        }
    };

    static void list(Parcel out, Coord[] points) {
        out.writeInt(points.length);
        for (Coord p : points) p.typed(out);
    }

    static void holes(Parcel out, Coord[][] rings) {
        out.writeInt(rings.length);
        for (Coord[] ring : rings) {
            out.writeInt(11);
            out.writeInt(ring.length);
            for (Coord p : ring) {
                out.writeInt(4);
                out.writeString(LAT_LNG);
                p.write(out);
            }
        }
    }

    /** Great-circle midpoint on a unit sphere, then split long arcs within a fixed budget. */
    private static Coord midpoint(Coord a, Coord b) {
        double p = Math.toRadians(a.lat), q = Math.toRadians(b.lat), d = Math.toRadians(b.lon - a.lon);
        double x = Math.cos(p) + Math.cos(q) * Math.cos(d), y = Math.cos(q) * Math.sin(d);
        return new Coord(Math.toDegrees(Math.atan2(Math.sin(p) + Math.sin(q), Math.hypot(x, y))),
                a.lon + Math.toDegrees(Math.atan2(y, x)));
    }

    private static void arc(java.util.ArrayList<Coord> result, Coord a, Coord b, int depth) {
        if (depth > 0 && Math.max(Math.abs(delta(a.u - b.u)), Math.abs(a.v - b.v)) > 1.0 / 256) {
            Coord mid = midpoint(a, b);
            arc(result, a, mid, depth - 1);
            arc(result, mid, b, depth - 1);
        } else result.add(b);
    }

    static Coord[] geodesic(Coord[] points, boolean closed) {
        if (points.length < 2) return points;
        int depth = Math.min(7, Integer.numberOfLeadingZeros(points.length) - 18);
        if (depth <= 0) return points;
        java.util.ArrayList<Coord> result = new java.util.ArrayList<Coord>();
        result.add(points[0]);
        for (int i = 1; i < points.length; i++) arc(result, points[i - 1], points[i], depth);
        if (closed) arc(result, points[points.length - 1], points[0], depth);
        return result.toArray(new Coord[result.size()]);
    }

    static void append(Path target, MapPath geometry, Frame frame, Coord[] points, boolean fill) {
        if (points.length == 0) return;
        double u = frame.camera.target.u, dx = 0;
        for (Coord point : points) {
            dx += delta(point.u - u);
            geometry.add(dx, point.v - frame.camera.target.v);
            u = point.u;
        }
        geometry.finish(target, fill);
    }

    /** Test line distance and polygon winding in unwrapped coordinates near the pointer. */
    static boolean hit(Coord tap, Coord[] points, boolean fill, double threshold) {
        if (points.length < 2) return false;
        Coord a = points[fill ? points.length - 1 : 0];
        double x = delta(a.u - tap.u), y = a.v - tap.v;
        boolean inside = false;
        for (Coord b : points) {
            double dx = delta(b.u - a.u), dy = b.v - a.v;
            double norm = dx * dx + dy * dy;
            double t = norm == 0 ? 0 : Math.max(0, Math.min(1, -(x * dx + y * dy) / norm));
            if (Math.hypot(x + t * dx, y + t * dy) <= threshold) return true;
            if (fill && (y > 0) != (y + dy > 0) && x - y * dx / dy > 0) inside = !inside;
            x += dx; y += dy;
            a = b;
        }
        return inside;
    }
}
