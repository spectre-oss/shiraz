// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.graphics.Path;
import java.util.Arrays;
import static shiraz.runtime.gms.MapCamera.Frame;

/** Clip in doubles before narrowing to the drawing backend's bounded float coordinates. */
final class MapPath {
    private static final double MARGIN = 512;
    private double[] coords = new double[128], work = new double[128];
    private int count;
    private final Frame view;

    MapPath(Frame view) { this.view = view; }

    void add(double dx, double dy) {
        if (count + 2 > coords.length) coords = Arrays.copyOf(coords, coords.length * 2);
        coords[count++] = view.cx + view.span * (view.cos * dx + view.sin * dy);
        coords[count++] = view.cy + view.span * view.vertical * (view.cos * dy - view.sin * dx);
    }

    void finish(Path out, boolean closed) {
        if (closed && count >= 6) {
            edge(0, -MARGIN, 1);
            edge(0, view.width + MARGIN, -1);
            edge(1, -MARGIN, 1);
            edge(1, view.height + MARGIN, -1);
            if (count >= 6) {
                out.moveTo((float) coords[0], (float) coords[1]);
                for (int i = 2; i < count; i += 2) out.lineTo((float) coords[i], (float) coords[i + 1]);
                out.close();
            }
        } else if (!closed) {
            stroke(out);
        }
        count = 0;
    }

    // Sutherland-Hodgman keeps the winding of the outer ring and any holes.
    private void edge(int axis, double limit, int side) {
        if (count == 0) return;
        int n = 0;
        int prev = count - 2;
        boolean inside = side * (coords[prev + axis] - limit) >= 0;
        for (int i = 0; i < count; i += 2) {
            boolean keep = side * (coords[i + axis] - limit) >= 0;
            if (n + 4 > work.length) work = Arrays.copyOf(work, work.length * 2);
            if (inside != keep) {
                double t = (limit - coords[prev + axis]) / (coords[i + axis] - coords[prev + axis]);
                work[n++] = coords[prev] + t * (coords[i] - coords[prev]);
                work[n++] = coords[prev + 1] + t * (coords[i + 1] - coords[prev + 1]);
            }
            if (keep) {
                work[n++] = coords[i];
                work[n++] = coords[i + 1];
            }
            inside = keep;
            prev = i;
        }
        double[] tmp = coords; coords = work; work = tmp;
        count = n;
    }

    // Intersect each segment's parameter interval with both screen axes.
    private void stroke(Path path) {
        boolean connected = false;
        for (int i = 2; i < count; i += 2) {
            double from = 0, to = 1;
            for (int axis = 0; axis < 2; axis++) {
                double a = coords[i - 2 + axis], d = coords[i + axis] - a;
                double max = (axis == 0 ? view.width : view.height) + MARGIN;
                if (d == 0) {
                    if (a < -MARGIN || a > max) from = 2;
                } else {
                    double low = (-MARGIN - a) / d, high = (max - a) / d;
                    from = Math.max(from, Math.min(low, high));
                    to = Math.min(to, Math.max(low, high));
                }
            }
            if (from > to) { connected = false; continue; }
            double x = coords[i - 2], y = coords[i - 1], dx = coords[i] - x, dy = coords[i + 1] - y;
            if (!connected || from > 0) path.moveTo((float) (x + from * dx), (float) (y + from * dy));
            path.lineTo((float) (x + to * dx), (float) (y + to * dy));
            connected = to == 1;
        }
    }
}
