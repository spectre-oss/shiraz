// SPDX-License-Identifier: GPL-3.0-only
package net.osmand.plus.views.controls.maphudbuttons;

import android.content.Context;
import android.graphics.Canvas;
import android.widget.FrameLayout;

// Minimal test hierarchy for the scoped software layer optimization.
class MapButton extends FrameLayout {
    MapButton(Context context) { super(context); }
}

public final class TestMapButton extends MapButton {
    public int draws;
    public TestMapButton(Context context) { super(context); }
    @Override public void draw(Canvas canvas) {
        draws++;
        super.draw(canvas);
    }
}
