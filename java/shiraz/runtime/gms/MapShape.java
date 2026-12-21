// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.graphics.Canvas;
import android.graphics.Path;
import android.os.Parcel;
import static shiraz.runtime.gms.MapCamera.*;
import static shiraz.runtime.gms.MapPoints.*;

final class MapShape extends MapOverlay {
    private final MapBrush brush = new MapBrush();
    private final boolean circle, line;
    private Coord center;
    private double radius;
    private boolean geodesic;
    private Coord[] points = EMPTY, path;
    private Coord[][] holes = NO_HOLES;

    MapShape(MapScene scene, int code, SafeParcel p) {
        super(scene, code == 9 ? "Polyline" : code == 10 ? "Polygon" : "Circle",
                code == 9 ? "l" : code == 10 ? "p" : "c", code == 9 ? 87 : code == 10 ? 85 : 89);
        line = code == 9;
        circle = code == 35;
        if (circle) {
            center = Coord.read(p.object(2));
            radius = radius(p.real(3, 0));
        } else {
            points = p.read(2, EMPTY, LINE);
            if (!line) holes = p.read(3, NO_HOLES, HOLES);
            geodesic = p.flag(line ? 7 : 9, false);
        }
        brush.options(p, line, circle);
        visible = p.flag(line ? 6 : 8, true);
        z = finite(p.decimal(line ? 5 : 7, 0));
        clickable = p.flag(line ? 8 : circle ? 9 : 10, false);
    }

    private static double radius(double n) {
        if (!Double.isFinite(n) || n < 0 || n > WORLD_METERS / 2) throw new IllegalArgumentException("Invalid radius");
        return n;
    }

    private Coord[] vertices() {
        if (path != null) return path;
        if (!circle) return path = geodesic ? geodesic(points, !line) : points;
        if (radius == 0) return EMPTY;
        // Destination at each heading on a sphere. Longitude unwrapping happens on projection.
        double angle = radius * 2 * Math.PI / WORLD_METERS;
        double lat = Math.toRadians(center.lat), cos = Math.cos(lat), sin = Math.sin(lat);
        Coord[] ring = new Coord[144];
        for (int i = 0; i < ring.length; i++) {
            double heading = i * 2 * Math.PI / ring.length;
            double v = sin * Math.cos(angle) + cos * Math.sin(angle) * Math.cos(heading);
            double y = Math.asin(Math.max(-1, Math.min(1, v)));
            double x = Math.atan2(Math.sin(heading) * Math.sin(angle) * cos, Math.cos(angle) - sin * Math.sin(y));
            ring[i] = new Coord(Math.toDegrees(y), center.lon + Math.toDegrees(x));
        }
        return path = ring;
    }

    @Override void draw(Canvas canvas, Frame f) {
        Path shape = new Path();
        MapPath geometry = new MapPath(f);
        append(shape, geometry, f, vertices(), !line);
        if (!shape.isEmpty() && holes.length != 0) {
            shape.setFillType(Path.FillType.EVEN_ODD);
            for (Coord[] hole : holes) append(shape, geometry, f, hole, true);
        }
        brush.draw(canvas, shape);
    }

    @Override boolean hit(Frame f, float x, float y) {
        Coord tap = f.from(x, y);
        double threshold = Math.max(brush.width * .5f, 6 * f.density) / f.span;
        if (!MapPoints.hit(tap, vertices(), !line, threshold)) return false;
        for (Coord[] hole : holes) if (MapPoints.hit(tap, hole, true, 0)) return false;
        return true;
    }

    private boolean circle(int code, Parcel data, Parcel out) {
        switch (code) {
            case 3: center = Coord.read(SafeParcel.required(data)); path = null; break;
            case 4: center.typed(out); break;
            case 5: radius = radius(data.readDouble()); path = null; break;
            case 6: out.writeDouble(radius); break;
            case 17: case 18: return identity(code, 17, data, out);
            case 19: case 20: return common(code + 2, data, out);
            case 21: case 22: case 23: case 24: return common(code + 4, data, out);
            default: return code >= 7 && code <= 16 && common(code, data, out);
        }
        return true;
    }

    private boolean common(int code, Parcel data, Parcel out) {
        switch (code) {
            case 7: brush.width = clamp(data.readFloat(), 0, 1024); break;
            case 8: out.writeFloat(brush.width); break;
            case 9: brush.stroke = data.readInt(); break;
            case 10: out.writeInt(brush.stroke); break;
            case 11: brush.fill = data.readInt(); break;
            case 12: out.writeInt(brush.fill); break;
            case 13: zIndex(data.readFloat()); break;
            case 14: out.writeFloat(z); break;
            case 15: show(data.readInt() != 0); break;
            case 16: bool(out, visible); break;
            case 17: geodesic = data.readInt() != 0; path = null; break;
            case 18: bool(out, geodesic); break;
            case 19: case 20: return identity(code, 19, data, out);
            case 21: clickable = data.readInt() != 0; break;
            case 22: bool(out, clickable); break;
            case 27: tag = data.readStrongBinder(); break;
            case 28: out.writeStrongBinder(tag); break;
            default: return brush.transact(code, data, out);
        }
        return true;
    }

    @Override boolean handle(int code, Parcel data, Parcel out) {
        boolean ok = true;
        if (circle) ok = circle(code, data, out);
        else if (code == 3) { points = LINE.decode(data, data.dataSize()); path = null; }
        else if (code == 4) list(out, points);
        else if (!line && code == 5) holes = HOLES.decode(data, data.dataSize());
        else if (!line && code == 6) holes(out, holes);
        else if (line && code >= 5 && code <= 8) ok = common(code + 2, data, out);
        else if (line && code >= 9 && code <= 18) ok = common(code + 4, data, out);
        else if (line && code >= 19 && code <= 22) ok = brush.transact(code, data, out);
        else ok = common(code, data, out);
        if (ok && out.dataSize() == 4) invalidate();
        return ok;
    }
}
