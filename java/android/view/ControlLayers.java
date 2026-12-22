// SPDX-License-Identifier: GPL-3.0-only
package android.view;

import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.widget.TextView;
import java.util.IdentityHashMap;

/**
 * Retain small transparent controls above OsmAnd's map and static, clickable
 * text in the browser's emulated CPU renderer. Each window owns its layers.
 * A child invalidation propagates up to its enclosing control.
 */
final class ControlLayers {
    private static final String PACKAGE = "net.osmand.plus.views.controls.maphudbuttons.";
    private static final boolean BROWSER = "1".equals(System.getenv("SHIRAZ_BROWSER_RUNTIME"));
    private static final int LIMIT = BROWSER ? 32 : 16, MAX_EDGE = 192;
    private final IdentityHashMap<View, Bitmap> layers = new IdentityHashMap<>();
    private final IdentityHashMap<Class<?>, Boolean> plainLabels = new IdentityHashMap<>();

    static boolean handles(String name, View view) {
        return (BROWSER && view instanceof TextView && view.isClickable())
                || (name.startsWith(PACKAGE)
                    && (PACKAGE + "MapButton").equals(view.getClass().getSuperclass().getName()));
    }

    // AppCompat often subclasses TextView solely to configure its appearance.
    // Keep calling app-defined drawing code every frame, even when it did
    // not explicitly call invalidate(). Resolve a class only once per window.
    private boolean plainLabel(Class<?> type) {
        Boolean known = plainLabels.get(type);
        if (known != null) return known;
        if (plainLabels.size() >= LIMIT) return false;
        boolean plain = true;
        try {
            for (Class<?> c = type; c != TextView.class && plain; c = c.getSuperclass()) {
                for (String method : new String[]{"draw", "onDraw", "onDrawForeground", "dispatchDraw"}) {
                    try {
                        c.getDeclaredMethod(method, Canvas.class);
                        plain = false;
                        break;
                    } catch (NoSuchMethodException inherited) {
                        // Continue checking the rest of the paint path.
                    }
                }
            }
        } catch (LinkageError | SecurityException unavailable) {
            plain = false;
        }
        plainLabels.put(type, plain);
        return plain;
    }

    void forget(View button) {
        Bitmap old = layers.remove(button);
        if (old != null) old.recycle();
    }

    boolean draw(View button, Canvas canvas, boolean stable) {
        int w = button.getWidth(), h = button.getHeight();
        if (!stable || w <= 0 || h <= 0 || w > MAX_EDGE || h > MAX_EDGE
                || button.isLayoutRequested() || button.isPressed() || button.hasTransientState()
                || !canvas.shirazCanCacheControl(w, h)
                || (button instanceof TextView && (button.isFocused()
                    || !((TextView) button).shirazCanCacheLabel() || !plainLabel(button.getClass())))) {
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
