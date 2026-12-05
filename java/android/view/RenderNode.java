// SPDX-License-Identifier: GPL-3.0-only
package android.view;

import android.graphics.Bitmap;
import android.graphics.Matrix;
import android.graphics.Outline;
import android.graphics.Paint;
import android.graphics.RecordingCanvas;

/** API 23-28 DisplayList RenderNode wrapper delegating to android.graphics.RenderNode. */
public class RenderNode {
    private final android.graphics.RenderNode delegate;
    private DisplayListCanvas activeCanvas;
    private Paint layerPaint;
    private int layerType;
    private float cameraDistance = 8.0f;

    private RenderNode(String name) {
        this.delegate = new android.graphics.RenderNode(name);
    }

    public static RenderNode create(String name, View owningView) {
        return new RenderNode(name);
    }

    android.graphics.RenderNode shirazGraphicsNode() {
        return delegate;
    }

    public DisplayListCanvas start(int width, int height) {
        if (activeCanvas != null) {
            throw new IllegalStateException("Recording currently in progress — missing end()?");
        }
        if (width < 0 || height < 0) {
            throw new IllegalArgumentException("Recording dimensions must be non-negative");
        }
        int bw = Math.max(1, Math.min(4096, width));
        int bh = Math.max(1, Math.min(4096, height));
        Bitmap target = Bitmap.createBitmap(bw, bh, Bitmap.Config.ARGB_8888);
        activeCanvas = new DisplayListCanvas(this, target, width, height);
        return activeCanvas;
    }

    public void end(DisplayListCanvas canvas) {
        if (canvas == null) {
            throw new NullPointerException("canvas");
        }
        if (activeCanvas != canvas) {
            throw new IllegalStateException("No matching recording in progress");
        }
        Bitmap recorded = canvas.shirazFinish();
        activeCanvas = null;
        try {
            RecordingCanvas rc = delegate.beginRecording(canvas.getWidth(), canvas.getHeight());
            if (recorded != null && !recorded.isRecycled()) {
                rc.drawBitmap(recorded, 0f, 0f, null);
            }
            delegate.endRecording();
        } finally {
            if (recorded != null && !recorded.isRecycled()) {
                recorded.recycle();
            }
        }
    }

    public void discardDisplayList() {
        if (activeCanvas != null) {
            Bitmap recorded = activeCanvas.shirazFinish();
            activeCanvas = null;
            if (recorded != null && !recorded.isRecycled()) {
                recorded.recycle();
            }
        }
        delegate.discardDisplayList();
    }

    public boolean isValid() {
        return delegate.hasDisplayList();
    }

    public float getAlpha() {
        return delegate.getAlpha();
    }

    public boolean setAlpha(float alpha) {
        return delegate.setAlpha(alpha);
    }

    public int getAmbientShadowColor() {
        return delegate.getAmbientShadowColor();
    }

    public boolean setAmbientShadowColor(int color) {
        return delegate.setAmbientShadowColor(color);
    }

    public int getSpotShadowColor() {
        return delegate.getSpotShadowColor();
    }

    public boolean setSpotShadowColor(int color) {
        return delegate.setSpotShadowColor(color);
    }

    public float getCameraDistance() {
        return cameraDistance;
    }

    public boolean setCameraDistance(float distance) {
        if (!Float.isFinite(distance)) {
            throw new IllegalArgumentException("distance must be finite, got " + distance);
        }
        boolean changed = Float.compare(cameraDistance, distance) != 0;
        cameraDistance = distance;
        return delegate.setCameraDistance(Math.abs(distance)) || changed;
    }

    public boolean getClipToOutline() {
        return delegate.getClipToOutline();
    }

    public boolean setClipToOutline(boolean clipToOutline) {
        return delegate.setClipToOutline(clipToOutline);
    }

    public boolean setClipToBounds(boolean clipToBounds) {
        return delegate.setClipToBounds(clipToBounds);
    }

    public float getElevation() {
        return delegate.getElevation();
    }

    public boolean setElevation(float elevation) {
        return delegate.setElevation(elevation);
    }

    public void getMatrix(Matrix outMatrix) {
        delegate.getMatrix(outMatrix);
    }

    public float getPivotX() {
        return delegate.getPivotX();
    }

    public boolean setPivotX(float pivotX) {
        return delegate.setPivotX(pivotX);
    }

    public float getPivotY() {
        return delegate.getPivotY();
    }

    public boolean setPivotY(float pivotY) {
        return delegate.setPivotY(pivotY);
    }

    public float getRotation() {
        return delegate.getRotationZ();
    }

    public boolean setRotation(float rotation) {
        return delegate.setRotationZ(rotation);
    }

    public float getRotationX() {
        return delegate.getRotationX();
    }

    public boolean setRotationX(float rotationX) {
        return delegate.setRotationX(rotationX);
    }

    public float getRotationY() {
        return delegate.getRotationY();
    }

    public boolean setRotationY(float rotationY) {
        return delegate.setRotationY(rotationY);
    }

    public float getScaleX() {
        return delegate.getScaleX();
    }

    public boolean setScaleX(float scaleX) {
        return delegate.setScaleX(scaleX);
    }

    public float getScaleY() {
        return delegate.getScaleY();
    }

    public boolean setScaleY(float scaleY) {
        return delegate.setScaleY(scaleY);
    }

    public float getTranslationX() {
        return delegate.getTranslationX();
    }

    public boolean setTranslationX(float translationX) {
        return delegate.setTranslationX(translationX);
    }

    public float getTranslationY() {
        return delegate.getTranslationY();
    }

    public boolean setTranslationY(float translationY) {
        return delegate.setTranslationY(translationY);
    }

    public boolean hasOverlappingRendering() {
        return delegate.hasOverlappingRendering();
    }

    public boolean setHasOverlappingRendering(boolean hasOverlappingRendering) {
        return delegate.setHasOverlappingRendering(hasOverlappingRendering);
    }

    public boolean offsetLeftAndRight(int offset) {
        return delegate.offsetLeftAndRight(offset);
    }

    public boolean offsetTopAndBottom(int offset) {
        return delegate.offsetTopAndBottom(offset);
    }

    public boolean setLayerPaint(Paint paint) {
        layerPaint = paint;
        return delegate.setUseCompositingLayer(layerType != 0, paint);
    }

    public boolean setLayerType(int layerType) {
        boolean changed = this.layerType != layerType;
        this.layerType = layerType;
        return delegate.setUseCompositingLayer(layerType != 0, layerPaint) || changed;
    }

    public boolean setLeftTopRightBottom(int left, int top, int right, int bottom) {
        return delegate.setPosition(left, top, right, bottom);
    }

    public boolean setOutline(Outline outline) {
        return delegate.setOutline(outline);
    }
}
