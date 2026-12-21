// SPDX-License-Identifier: GPL-3.0-only
package android.view;

import android.graphics.Bitmap;
import android.graphics.Canvas;
import java.util.IdentityHashMap;

/**
 * Retain the small transparent button layers above OsmAnd's moving map. The map
 * itself, labels, live widgets and arbitrary custom onDraw callbacks keep their
 * normal traversal. A child invalidation propagates up to its enclosing button.
 */
final class MapButtonLayers {
    private static final String PACKAGE = "net.osmand.plus.views.controls.maphudbuttons.";
    private static final int LIMIT = 16, MAX_EDGE = 192;
    private final IdentityHashMap<View, Bitmap> layers = new IdentityHashMap<>();

    static boolean handles(String name, Class<?> type) {
        return name.startsWith(PACKAGE) && (PACKAGE + "MapButton").equals(type.getSuperclass().getName());
    }

    void forget(View button) {
        Bitmap old = layers.remove(button);
        if (old != null) old.recycle();
    }

    boolean draw(View button, Canvas canvas, boolean stable) {
        int w = button.getWidth(), h = button.getHeight();
        if (!stable || w <= 0 || h <= 0 || w > MAX_EDGE || h > MAX_EDGE
                || button.isLayoutRequested() || button.isPressed() || button.hasTransientState()
                || !canvas.shirazCanCacheControl(w, h)) {
            forget(button);
            return false;
        }
        Bitmap layer = layers.get(button);
        if (layer != null && (button.shirazIsInvalidated() || layer.getWidth() != w
                || layer.getHeight() != h || layer.getDensity() != canvas.getDensity())) {
            forget(button);
            layer = null;
        }
        if (layer == null) {
            if (layers.size() >= LIMIT) return false;
            layer = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888);
            layer.setDensity(canvas.getDensity());
            button.draw(new Canvas(layer));
            if (button.isAttachedToWindow() && !button.shirazIsInvalidated()) layers.put(button, layer);
        }
        canvas.drawBitmap(layer, 0, 0, null);
        return true;
    }
}
