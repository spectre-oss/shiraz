// SPDX-License-Identifier: GPL-3.0-only
package android.window;

public final class BackEvent {
    public static final int EDGE_LEFT = 0;
    public static final int EDGE_RIGHT = 1;

    private final float mTouchX;
    private final float mTouchY;
    private final float mProgress;
    private final int mSwipeEdge;
    private final long mFrameTimeMillis;

    public BackEvent(float touchX, float touchY, float progress, int swipeEdge) {
        this(touchX, touchY, progress, swipeEdge, 0L);
    }

    public BackEvent(float touchX, float touchY, float progress, int swipeEdge, long frameTimeMillis) {
        mTouchX = touchX;
        mTouchY = touchY;
        mProgress = progress;
        mSwipeEdge = swipeEdge;
        mFrameTimeMillis = frameTimeMillis;
    }

    public long getFrameTimeMillis() {
        return mFrameTimeMillis;
    }

    public float getProgress() {
        return mProgress;
    }

    public float getTouchX() {
        return mTouchX;
    }

    public float getTouchY() {
        return mTouchY;
    }

    public int getSwipeEdge() {
        return mSwipeEdge;
    }

    @Override
    public String toString() {
        return "BackEvent{mTouchX=" + mTouchX
                + ", mTouchY=" + mTouchY
                + ", mProgress=" + mProgress
                + ", mSwipeEdge=" + mSwipeEdge + "}";
    }
}
