// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.graphics.Canvas;
import android.graphics.DashPathEffect;
import android.graphics.Paint;
import android.graphics.Path;
import android.os.IBinder;
import android.os.Parcel;
import java.util.ArrayList;
import java.util.List;
import static shiraz.runtime.gms.MapCamera.*;
import static shiraz.runtime.gms.SafeParcel.*;

/** Shared polygon, circle and line paint. Pattern entries are copied before recycling Binder parcels. */
final class MapBrush {
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    float width;
    int stroke, fill, joint;
    private Cap start = new Cap(null), end = new Cap(null);
    private final ArrayList<Pattern> pattern = new ArrayList<Pattern>();

    private static final class Cap {
        final int type;
        final IBinder icon;
        final float size;

        Cap(SafeParcel p) {
            type = p == null ? 0 : p.integer(2, 0);
            icon = p == null ? null : p.binder(3);
            size = p == null ? 0 : finite(p.decimal(4, 0));
        }

        void write(Parcel out) {
            int object = beginTyped(out);
            putInt(out, 2, type);
            if (icon != null) {
                int field = begin(out, 3);
                out.writeStrongBinder(icon);
                finish(out, field);
            }
            if (size > 0) putInt(out, 4, Float.floatToIntBits(size));
            finish(out, object);
        }
    }

    private static final class Pattern {
        final int kind;
        final float length;
        Pattern(SafeParcel p) {
            kind = p.integer(2, 0);
            length = clamp(p.decimal(3, 0), 0, 100000);
        }

        void write(Parcel out) {
            int object = beginTyped(out);
            putInt(out, 2, kind);
            if (kind != 1) putInt(out, 3, Float.floatToIntBits(length));
            finish(out, object);
        }
    }

    void options(SafeParcel p, boolean line, boolean circle) {
        width = clamp(p.decimal(line ? 3 : 4, 10), 0, 1024);
        stroke = p.integer(line ? 4 : 5, 0xff000000);
        if (!line) fill = p.integer(6, 0);
        if (line) {
            start = new Cap(p.object(9));
            end = new Cap(p.object(10));
        }
        if (!circle) joint = p.integer(11, 0);
        pattern(p.objects(circle ? 10 : 12));
    }

    private void pattern(List<SafeParcel> values) {
        if (values.size() > 128) throw new IllegalArgumentException("Map pattern length");
        ArrayList<Pattern> next = new ArrayList<Pattern>();
        for (SafeParcel p : values) next.add(new Pattern(p));
        pattern.clear();
        pattern.addAll(next);
        if (pattern.isEmpty()) { paint.setPathEffect(null); return; }
        float[] intervals = new float[pattern.size() * 2];
        int i = 0;
        for (Pattern part : pattern) {
            boolean gap = part.kind == 2;
            if (gap != (i % 2 != 0)) i++;
            intervals[i++] = part.kind == 1 ? .5f : Math.max(.5f, part.length);
        }
        if ((i & 1) != 0) intervals[i++] = 0;
        paint.setPathEffect(new DashPathEffect(java.util.Arrays.copyOf(intervals, i), 0));
    }

    void writePattern(Parcel out) {
        out.writeInt(pattern.isEmpty() ? -1 : pattern.size());
        for (Pattern part : pattern) part.write(out);
    }

    boolean transact(int code, Parcel data, Parcel out) {
        switch (code) {
            case 19: start = new Cap(typed(data)); break;
            case 20: start.write(out); break;
            case 21: end = new Cap(typed(data)); break;
            case 22: end.write(out); break;
            case 23: joint = data.readInt(); break;
            case 24: out.writeInt(joint); break;
            case 25: pattern(readObjects(data, data.dataSize())); break;
            case 26: writePattern(out); break;
            default: return false;
        }
        return true;
    }

    void draw(Canvas canvas, Path path) {
        if (path.isEmpty()) return;
        if ((fill >>> 24) != 0) {
            paint.setStyle(Paint.Style.FILL);
            paint.setColor(fill);
            canvas.drawPath(path, paint);
        }
        if (width > 0 && (stroke >>> 24) != 0) {
            paint.setStyle(Paint.Style.STROKE);
            paint.setColor(stroke);
            paint.setStrokeWidth(width);
            paint.setStrokeJoin(joint == 2 ? Paint.Join.ROUND : joint == 1 ? Paint.Join.BEVEL : Paint.Join.MITER);
            paint.setStrokeCap(start.type == 2 || end.type == 2 ? Paint.Cap.ROUND
                    : start.type == 1 || end.type == 1 ? Paint.Cap.SQUARE : Paint.Cap.BUTT);
            canvas.drawPath(path, paint);
        }
    }
}
