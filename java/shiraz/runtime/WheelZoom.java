// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime;

/** Translate high-resolution scroll samples for handlers that treat the sign as a zoom step. */
public final class WheelZoom {
    private static final long GESTURE_GAP_MS = 250;
    private double remainder;
    private long lastTime;

    public static boolean takesSteps(String viewClass) {
        // Both the OpenGL overlay and the software map consume the sign of
        // AXIS_VSCROLL. Menus and other scrollable views need the original fraction.
        return "net.osmand.plus.views.OsmAndMapLayersView".equals(viewClass)
                || "net.osmand.plus.views.OsmAndMapSurfaceView".equals(viewClass);
    }

    public boolean accept(float delta, long time) {
        if (!Float.isFinite(delta) || delta == 0) return false;
        if (time < lastTime || time - lastTime > GESTURE_GAP_MS || remainder * delta < 0)
            remainder = 0;
        lastTime = time;
        if (Math.abs(delta) >= 1) {
            remainder = 0;
            return true;
        }
        remainder += delta;
        // A Wayland wheel detent can be split into 120 floating-point samples.
        if (Math.abs(remainder) < 1 - 1e-6) return false;
        remainder -= Math.copySign(1.0, remainder);
        if (Math.abs(remainder) < 1e-6) remainder = 0;
        return true;
    }
}
