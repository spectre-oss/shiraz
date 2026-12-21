// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.PointF;
import android.graphics.RectF;
import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;
import static shiraz.runtime.gms.MapCamera.*;
import static shiraz.runtime.gms.MapsCreator.Icon;

/** A client-provided bitmap anchored to a metric rectangle or LatLngBounds. */
final class MapGround extends MapOverlay {
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG | Paint.FILTER_BITMAP_FLAG);
    private Bitmap image;
    private Coord position;
    private float width, height, bearing, transparency;
    private final float u, v;
    private Bounds bounds;

    MapGround(MapScene scene, SafeParcel p) throws RemoteException {
        super(scene, "GroundOverlay", "g", 83);
        image = image(p.binder(2));
        u = clamp(p.decimal(11, .5f), 0, 1);
        v = clamp(p.decimal(12, .5f), 0, 1);
        Bounds area = Bounds.read(p.object(6));
        if (area != null) area(area);
        else {
            position = Coord.read(p.object(3));
            dimensions(p.decimal(4, 0), p.decimal(5, -1));
        }
        bearing = (float) wrap(finite(p.decimal(7, 0)), 360);
        z = finite(p.decimal(8, 0));
        visible = p.flag(9, true);
        transparency = clamp(p.decimal(10, 0), 0, 1);
        clickable = p.flag(13, false);
    }

    private static Bitmap image(IBinder binder) throws RemoteException {
        Icon icon = Icon.read(binder);
        if (icon == null || icon.image == null) throw new IllegalArgumentException("Expected overlay image");
        return icon.image;
    }

    private void area(Bounds value) {
        if (value.width <= 0 || value.ne.v >= value.sw.v) throw new IllegalArgumentException("Empty overlay bounds");
        bounds = value;
        position = Coord.project(value.sw.u + u * value.width, value.ne.v + v * (value.sw.v - value.ne.v));
        width = (float) (value.width / position.units(1));
        height = (float) ((value.sw.v - value.ne.v) / position.units(1));
    }

    private void dimensions(float w, float h) {
        if (h == -1) h = w * ((float) image.getHeight() / image.getWidth());
        if (finite(w) <= 0 || finite(h) <= 0 || position.units(w) >= 1 || position.units(h) >= 1) {
            throw new IllegalArgumentException("Invalid overlay dimensions");
        }
        width = w;
        height = h;
        bounds = new Bounds(Coord.project(position.u - position.units(w) * u,
                position.v + position.units(h) * (1 - v)), Coord.project(position.u + position.units(w)
                * (1 - u), position.v - position.units(h) * v));
    }

    @Override void draw(Canvas canvas, Frame f) {
        if (image.isRecycled() || transparency == 1) return;
        PointF anchor = f.to(position);
        float w = (float) (bounds.width * f.span);
        float h = (float) ((bounds.sw.v - bounds.ne.v) * f.span);
        double radius = Math.hypot(w, h);
        if (anchor.x < -radius || anchor.y < -radius || anchor.x > f.width + radius || anchor.y > f.height + radius) return;
        // Crop to the viewport in source pixels before sending coordinates to Canvas.
        double angle = Math.toRadians(bearing - f.camera.bearing);
        double dx = f.width * .5 - anchor.x, dy = (f.height * .5 - anchor.y) / f.vertical;
        double x = dx * Math.cos(angle) + dy * Math.sin(angle);
        double y = dy * Math.cos(angle) - dx * Math.sin(angle);
        double margin = Math.hypot(f.width, f.height / f.vertical) * .5 + 2;
        if (x + margin < -u * w || y + margin < -v * h || x - margin > (1 - u) * w
                || y - margin > (1 - v) * h || w == 0 || h == 0) return;
        int saved = canvas.save();
        try {
            canvas.translate(f.width * .5f, f.height * .5f);
            canvas.scale(1, (float) f.vertical);
            canvas.rotate(bearing - f.camera.bearing);
            paint.setAlpha(Math.round((1 - transparency) * 255));
            float left = (float) (-x - u * w), top = (float) (-y - v * h);
            if (Math.max(w, h) <= 4000000) {
                canvas.drawBitmap(image, null, new RectF(left, top, left + w, top + h), paint);
            } else {
                // Very large ground overlays can have a single texel covering the whole screen.
                float sx = w / image.getWidth(), sy = h / image.getHeight();
                int x0 = Math.max(0, (int) Math.floor((-margin - left) / sx));
                int y0 = Math.max(0, (int) Math.floor((-margin - top) / sy));
                int x1 = Math.min(image.getWidth(), (int) Math.ceil((margin - left) / sx));
                int y1 = Math.min(image.getHeight(), (int) Math.ceil((margin - top) / sy));
                if (x0 >= x1 || y0 >= y1) return;
                for (int j = y0; j < y1; j++) for (int i = x0; i < x1; i++) {
                    int color = image.getPixel(i, j);
                    paint.setColor(color);
                    paint.setAlpha(Math.round((color >>> 24) * (1 - transparency)));
                    float m = (float) margin;
                    canvas.drawRect(Math.max(-m, left + i * sx), Math.max(-m, top + j * sy),
                            Math.min(m, left + (i + 1) * sx), Math.min(m, top + (j + 1) * sy), paint);
                }
                paint.setColor(0xffffffff);
            }
        } finally { canvas.restoreToCount(saved); }
    }

    @Override boolean hit(Frame f, float x, float y) {
        Coord tap = f.from(x, y);
        double a = Math.toRadians(bearing);
        double dx = delta(tap.u - position.u), dy = tap.v - position.v;
        double ax = Math.cos(a) * dx + Math.sin(a) * dy;
        double ay = Math.cos(a) * dy - Math.sin(a) * dx;
        double h = bounds.sw.v - bounds.ne.v;
        return ax >= -u * bounds.width && ax <= (1 - u) * bounds.width && ay >= -v * h && ay <= (1 - v) * h;
    }

    @Override boolean handle(int code, Parcel data, Parcel out) throws RemoteException {
        switch (code) {
            case 3: position = Coord.read(SafeParcel.required(data)); dimensions(width, height); break;
            case 4: position.typed(out); return true;
            case 5: dimensions(data.readFloat(), -1); break;
            case 6: dimensions(data.readFloat(), data.readFloat()); break;
            case 7: out.writeFloat(width); return true;
            case 8: out.writeFloat(height); return true;
            case 9: area(Bounds.read(SafeParcel.required(data))); break;
            case 10: out.writeInt(1); bounds.write(out); return true;
            case 11: bearing = (float) wrap(finite(data.readFloat()), 360); break;
            case 12: out.writeFloat(bearing); return true;
            case 13: zIndex(data.readFloat()); return true;
            case 14: out.writeFloat(z); return true;
            case 15: show(data.readInt() != 0); return true;
            case 16: bool(out, visible); return true;
            case 17: transparency = clamp(data.readFloat(), 0, 1); break;
            case 18: out.writeFloat(transparency); return true;
            case 21: image = image(data.readStrongBinder()); break;
            case 22: clickable = data.readInt() != 0; return true;
            case 23: bool(out, clickable); return true;
            case 24: tag = data.readStrongBinder(); return true;
            case 25: out.writeStrongBinder(tag); return true;
            default: return identity(code, 19, data, out);
        }
        invalidate();
        return true;
    }
}
