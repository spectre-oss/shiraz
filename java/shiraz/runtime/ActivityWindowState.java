// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime;

/** Reconcile host mapping and input focus before advancing the activity lifecycle. */
public final class ActivityWindowState {
    private final boolean singleWindow;
    private boolean mapped = true;
    private boolean everFocused;
    private boolean focused;

    public ActivityWindowState(boolean singleWindow) { this.singleWindow = singleWindow; }

    public boolean visibility(boolean visible) {
        mapped = visible;
        return visible();
    }

    public boolean focus(boolean value) {
        focused = value;
        everFocused |= value;
        return visible();
    }

    private boolean visible() {
        // A Wayland client must commit its first buffer before it can gain
        // keyboard focus. A desktop window can stay visible without focus.
        return mapped && (!singleWindow || !everFocused || focused);
    }
}
