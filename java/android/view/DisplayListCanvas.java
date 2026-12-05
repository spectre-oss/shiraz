// SPDX-License-Identifier: GPL-3.0-only
package android.view;

import android.graphics.Bitmap;
import android.graphics.Canvas;

/** API 23-28 DisplayListCanvas recording into an android.view.RenderNode. */
public class DisplayListCanvas extends Canvas {
    private final RenderNode owner;
    private Bitmap backing;
    private final int recordedWidth;
    private final int recordedHeight;

    protected DisplayListCanvas() {
        super();
        this.owner = null;
        this.backing = null;
        this.recordedWidth = 0;
        this.recordedHeight = 0;
    }

    DisplayListCanvas(RenderNode owner, Bitmap backing, int width, int height) {
        super();
        super.setBitmap(backing);
        this.owner = owner;
        this.backing = backing;
        this.recordedWidth = width;
        this.recordedHeight = height;
    }

    Bitmap shirazFinish() {
        Bitmap result = backing;
        backing = null;
        return result;
    }

    @Override
    public boolean isHardwareAccelerated() {
        return true;
    }

    @Override
    public void setBitmap(Bitmap bitmap) {
        throw new UnsupportedOperationException("Cannot setBitmap on a DisplayListCanvas");
    }

    @Override
    public boolean isOpaque() {
        return false;
    }

    @Override
    public int getWidth() {
        return owner != null ? recordedWidth : super.getWidth();
    }

    @Override
    public int getHeight() {
        return owner != null ? recordedHeight : super.getHeight();
    }

    @Override
    public int getMaximumBitmapWidth() {
        return 8192;
    }

    @Override
    public int getMaximumBitmapHeight() {
        return 8192;
    }

    public void drawRenderNode(RenderNode renderNode) {
        if (renderNode == null) {
            throw new NullPointerException("renderNode");
        }
        super.drawRenderNode(renderNode.shirazGraphicsNode());
    }
}
