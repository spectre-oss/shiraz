// SPDX-License-Identifier: GPL-3.0-only
package android.graphics;
public class PorterDuffXfermode extends Xfermode {
    final BlendMode blend;
    final int nativeMode;

    public PorterDuffXfermode(PorterDuff.Mode mode) {
        if (mode == null) throw new NullPointerException("mode");
        blend = BlendMode.fromLegacy(mode);
        nativeMode = mode.ordinal();
    }

    PorterDuffXfermode(BlendMode mode) {
        blend = mode;
        nativeMode = mode.nativeMode();
    }
}
