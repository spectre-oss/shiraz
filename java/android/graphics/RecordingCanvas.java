// SPDX-License-Identifier: GPL-3.0-only
package android.graphics;

import android.graphics.fonts.Font;
import android.graphics.text.MeasuredText;

/** Display-list recording Canvas obtained from RenderNode.beginRecording(). */
public final class RecordingCanvas extends Canvas {
    private final RenderNode owner;
    private Bitmap backing;
    private final int recordedWidth;
    private final int recordedHeight;

    private boolean ended;
    RecordingCanvas(RenderNode owner, int bw, int bh, int width, int height) {
        super(bw, bh);
        this.owner = owner;
        recordedWidth = width;
        recordedHeight = height;
        commands = new DisplayList(bw, bh);
    }

    @Override Bitmap shirazAllocateTarget() {
        if (ended) throw new IllegalStateException("Recording has ended");
        backing = Bitmap.createBitmap(commands.width, commands.height, Bitmap.Config.ARGB_8888);
        backing.setDensity(getDensity());
        cleanGeneration = backing.getGenerationId();
        return backing;
    }

    // Only unsupported operations need raster storage. Keep those fragments
    // in the same order as the live children and accelerated commands.
    static final class DisplayList {
        private final java.util.ArrayList<Step> steps = new java.util.ArrayList<Step>();
        final int width, height;
        private long bytes;
        private static final long MAX_BYTES = 64L * 1024 * 1024;

        DisplayList(int width, int height) {
            this.width = width;
            this.height = height;
        }

        void add(Step step) {
            if (steps.size() >= 4096) throw new IllegalStateException("Display list operation limit");
            long cost = step.bytes();
            if (cost > MAX_BYTES - bytes) {
                throw new IllegalArgumentException("Display list exceeds 64 MiB");
            }
            bytes += cost;
            steps.add(step);
        }

        long bytes() { return bytes; }

        Bitmap singleImage() {
            if (steps.size() != 1 || !(steps.get(0) instanceof Raster)) return null;
            Raster image = (Raster) steps.get(0);
            return image.bounds == null ? image.image : null;
        }

        void replay(Canvas target) {
            int saved = target.save();
            try {
                for (Step step : steps) step.draw(target);
            } finally {
                target.restoreToCount(saved);
            }
        }

        void release() {
            for (Step step : steps) step.release();
            steps.clear();
            bytes = 0;
        }
    }

    private static final class Clip {
        final Path path;
        final Region.Op op;
        final Clip previous;
        final int depth;

        Clip(Path path, Matrix matrix, Region.Op op, Clip previous) {
            this.previous = previous;
            depth = previous == null ? 1 : previous.depth + 1;
            if (depth > 256) throw new IllegalArgumentException("Display list clip depth");
            this.path = new Path(path);
            this.path.transform(matrix);
            this.op = op;
        }

        void apply(Canvas canvas) {
            if (previous != null) previous.apply(canvas);
            canvas.clipPath(path, op);
        }
    }

    // Mutable child nodes are replayed live. Other operations snapshot their
    // arguments, so later changes to the caller's Paint or Path cannot leak in.
    private abstract static class Step {
        abstract void draw(Canvas target);
        long bytes() { return 128; }
        void release() {}
    }

    private static final class Raster extends Step {
        final Bitmap image;
        final Rect bounds;

        Raster(Bitmap image, Rect bounds) {
            this.image = image;
            this.bounds = bounds;
        }

        @Override void draw(Canvas target) {
            if (bounds == null) target.drawBitmap(image, 0f, 0f, null);
            else target.drawBitmap(image, null, bounds, null);
        }

        @Override long bytes() { return super.bytes() + 4L * image.width * image.height; }
        @Override void release() { image.recycle(); }
    }

    private static final class Layer extends Step {
        final Rect bounds;
        final Paint paint;

        Layer(RecordingCanvas recorder, Paint paint) {
            bounds = recorder.shirazRecordingBounds();
            this.paint = paint == null ? new Paint() : new Paint(paint);
        }

        @Override void draw(Canvas target) { target.saveLayer(new RectF(bounds), paint); }
    }

    private static final Step RESTORE = new Step() {
        @Override void draw(Canvas target) { target.restore(); }
    };

    private abstract static class Draw extends Step {
        final Matrix transform;
        final Rect bounds;
        final Clip clip;

        Draw(RecordingCanvas recorder) {
            Matrix matrix = recorder.getMatrix();
            transform = matrix.isIdentity() ? null : matrix;
            bounds = recorder.shirazRecordingBounds();
            clip = recorder.clip;
        }

        @Override final void draw(Canvas target) {
            int saved = target.save();
            try {
                if (!target.clipRect(bounds)) return;
                if (clip != null) clip.apply(target);
                if (transform != null) target.concat(transform);
                paint(target);
            } finally {
                target.restoreToCount(saved);
            }
        }

        abstract void paint(Canvas target);
    }

    private static final class Child extends Draw {
        final RenderNode node;
        Child(RecordingCanvas recorder, RenderNode node) {
            super(recorder);
            this.node = node;
        }
        @Override void paint(Canvas target) { target.drawRenderNode(node); }
    }

    private static final class ColorFill extends Draw {
        final int color;
        final BlendMode mode;
        ColorFill(RecordingCanvas recorder, int color, BlendMode mode) {
            super(recorder);
            this.color = color;
            this.mode = mode;
        }
        @Override void paint(Canvas target) {
            if (mode == BlendMode.SRC_OVER) target.drawColor(color);
            else target.drawColor(color, mode);
        }
    }

    private static final class Label extends Draw {
        final Paint paint;
        final String text;
        final float x, y;
        Label(RecordingCanvas recorder, String text, float x, float y, Paint paint) {
            super(recorder);
            this.text = text;
            this.x = x;
            this.y = y;
            this.paint = new Paint(paint);
        }
        @Override long bytes() { return super.bytes() + 2L * text.length(); }
        @Override void paint(Canvas target) { target.drawText(text, x, y, paint); }
    }

    private static boolean canRecordShape(Paint paint) {
        Shader shader = paint.getShader();
        return shader == null || shader instanceof LinearGradient || shader instanceof RadialGradient;
    }

    private static Paint shapePaint(Paint source) {
        Paint copy = new Paint(source);
        Shader shader = source.getShader();
        if (shader == null) return copy;
        // The shader's local matrix can change between recording and replay.
        Shader snapshot;
        if (shader instanceof LinearGradient) {
            LinearGradient g = (LinearGradient) shader;
            snapshot = new LinearGradient(g.points[0], g.points[1], g.points[2], g.points[3],
                    g.colors, g.positions, g.tile);
        } else {
            RadialGradient g = (RadialGradient) shader;
            snapshot = new RadialGradient(g.points[0], g.points[1], g.points[2],
                    g.colors, g.positions, g.tile);
        }
        Matrix local = new Matrix();
        if (shader.getLocalMatrix(local)) snapshot.setLocalMatrix(local);
        copy.setShader(snapshot);
        return copy;
    }

    private static long shaderBytes(Paint paint) {
        Shader shader = paint.getShader();
        if (shader == null) return 0;
        int count = shader instanceof LinearGradient
                ? ((LinearGradient) shader).colors.length : ((RadialGradient) shader).colors.length;
        return 128L + 8L * count;
    }

    private static final class Vector extends Draw {
        final Paint paint;
        final Path path;
        Vector(RecordingCanvas recorder, Path path, Paint paint) {
            super(recorder);
            this.path = new Path(path);
            this.paint = shapePaint(paint);
        }
        @Override long bytes() { return super.bytes() + 4L * path.commands().length + shaderBytes(paint); }
        @Override void paint(Canvas target) { target.drawPath(path, paint); }
    }

    private static final class Box extends Draw {
        final Paint paint;
        final RectF rect;
        final float rx, ry;
        Box(RecordingCanvas recorder, RectF rect, float rx, float ry, Paint paint) {
            super(recorder);
            this.rect = rect;
            this.rx = rx;
            this.ry = ry;
            this.paint = shapePaint(paint);
        }
        @Override long bytes() { return super.bytes() + shaderBytes(paint); }
        @Override void paint(Canvas target) {
            if (rx == 0 && ry == 0) target.drawRect(rect, paint);
            else target.drawRoundRect(rect, rx, ry, paint);
        }
    }

    // A replacement display list is built before the previous one is
    // discarded. Share their immutable copy (and uploaded texture) when
    // recording the same source generation, rectangle and mask color.
    static final class Snapshot {
        final Bitmap pixels;
        private final int generation, left, top, tint;
        private final long thread=Thread.currentThread().getId();
        private int references=1;

        private Snapshot(Bitmap source, Rect region, int tint) {
            generation=source.getGenerationId();
            left=region.left;
            top=region.top;
            this.tint=tint;
            int w=region.width(), h=region.height();
            shiraz.runtime.AnimationProfile profile=shiraz.runtime.AnimationProfile.graphics();
            long start=profile==null ? 0 : System.nanoTime();
            pixels=Bitmap.createBitmap(w,h,Bitmap.Config.ARGB_8888);
            source.getPixels(pixels.pixels,0,w,left,top,w,h);
            if (tint!=0) {
                for (int i=0;i<pixels.pixels.length;++i) pixels.pixels[i]|=tint;
            }
            if (profile!=null) profile.copy(w,h,System.nanoTime()-start);
        }

        static Snapshot acquire(Bitmap source, Rect region, Paint paint) {
            int tint=source.getConfig()==Bitmap.Config.ALPHA_8 && paint!=null
                ? paint.getColor() & 0x00ffffff : 0;
            java.lang.ref.WeakReference<Snapshot> ref=source.recorded;
            Snapshot known=ref==null ? null : ref.get();
            if (known!=null && known.retain(source,region,tint)) return known;
            Snapshot next=new Snapshot(source,region,tint);
            source.recorded=new java.lang.ref.WeakReference<>(next);
            return next;
        }

        private synchronized boolean retain(Bitmap source, Rect region, int rgb) {
            if (references<=0 || thread!=Thread.currentThread().getId()
                    || generation!=source.getGenerationId() || tint!=rgb
                    || region.left!=left || region.top!=top
                    || region.width()!=pixels.width || region.height()!=pixels.height) return false;
            references++;
            return true;
        }

        synchronized void release() {
            if (--references==0) pixels.recycle();
        }
    }

    private static final class Image extends Draw {
        final Paint paint;
        final Snapshot snapshot;
        final RectF destination;
        Image(RecordingCanvas recorder, Bitmap source, Rect region, RectF destination, Paint paint) {
            super(recorder);
            this.destination = new RectF(destination);
            this.paint = paint == null ? null : new Paint(paint);
            snapshot=Snapshot.acquire(source,region,this.paint);
        }
        @Override long bytes() { return super.bytes() + 4L * snapshot.pixels.width * snapshot.pixels.height; }
        @Override void release() { snapshot.release(); }
        @Override void paint(Canvas target) { target.drawBitmap(snapshot.pixels, null, destination, paint); }
    }

    private void record(Step step) {
        flushPixels(true);
        commands.add(step);
    }

    private final DisplayList commands;
    private int cleanGeneration;
    private Clip clip;
    private final java.util.ArrayList<Clip> savedClips = new java.util.ArrayList<Clip>();
    private final java.util.BitSet layerDepths = new java.util.BitSet();

    private void flushPixels(boolean more) {
        if (ended) throw new IllegalStateException("Recording has ended");
        if (backing == null) return;
        if (backing.getGenerationId() == cleanGeneration) {
            if (!more) backing.recycle();
            return;
        }
        if (!more && commands.steps.isEmpty()) {
            commands.add(new Raster(backing, null));
            return;
        }
        // A list can interleave dozens of tiny labels with child nodes. Keep
        // only non-transparent bounds and reuse the canvas for the next run.
        shiraz.runtime.AnimationProfile profile = shiraz.runtime.AnimationProfile.graphics();
        long began = profile == null ? 0 : System.nanoTime();
        int[] pixels = backing.pixels;
        int width = backing.width, height = backing.height;
        int left = width, top = height, right = 0, bottom = 0;
        for (int y = 0, row = 0; y < height; y++, row += width) {
            int x = 0;
            while (x < width && (pixels[row + x] >>> 24) == 0) x++;
            if (x == width) continue;
            left = Math.min(left, x);
            top = Math.min(top, y);
            int end = width;
            while ((pixels[row + end - 1] >>> 24) == 0) end--;
            right = Math.max(right, end);
            bottom = y + 1;
        }
        if (left < right) {
            Bitmap tile = Bitmap.createBitmap(right - left, bottom - top, Bitmap.Config.ARGB_8888);
            for (int y = top; y < bottom; y++) {
                int start = y * width + left;
                System.arraycopy(pixels, start, tile.pixels, (y - top) * tile.width, tile.width);
                if (more) java.util.Arrays.fill(pixels, start, start + tile.width, 0);
            }
            commands.add(new Raster(tile, new Rect(left, top, right, bottom)));
        }
        cleanGeneration = backing.getGenerationId();
        if (!more) backing.recycle();
        if (profile != null) profile.flush(width, height, System.nanoTime() - began);
    }

    DisplayList shirazFinish() {
        restoreToCount(1);
        flushPixels(false);
        ended = true;
        super.setBitmap(null);
        backing = null;
        return commands;
    }

    void shirazDiscard() {
        commands.release();
        if (backing != null) backing.recycle();
        ended = true;
        super.setBitmap(null);
        backing = null;
    }

    @Override public int save() {
        int count = super.save();
        savedClips.add(clip);
        return count;
    }

    @Override public void restore() {
        int depth = getSaveCount();
        if (layerDepths.get(depth)) {
            flushPixels(true);
            commands.add(RESTORE);
            layerDepths.clear(depth);
        }
        super.restore();
        clip = savedClips.remove(savedClips.size() - 1);
    }

    @Override public int saveLayer(RectF bounds, Paint paint) {
        flushPixels(true);
        int saved = save();
        if (bounds != null) clipRect(bounds);
        commands.add(new Layer(this, paint));
        layerDepths.set(getSaveCount());
        return saved;
    }

    @Override public int saveLayerAlpha(RectF bounds, int alpha) {
        if (alpha < 0 || alpha > 255) throw new IllegalArgumentException("Layer alpha");
        Paint paint = new Paint();
        paint.setAlpha(alpha);
        return saveLayer(bounds, paint);
    }

    @Override public boolean clipPath(Path path, Region.Op op) {
        if (op != Region.Op.INTERSECT && op != Region.Op.DIFFERENCE) {
            throw new UnsupportedOperationException("Hardware clip operation");
        }
        Clip recorded = new Clip(path, getMatrix(), op, clip);
        boolean visible = super.clipPath(path, op);
        clip = recorded;
        return visible;
    }

    @Override public boolean clipRect(float l, float t, float r, float b, Region.Op op) {
        if (op == Region.Op.INTERSECT) return super.clipRect(l, t, r, b, op);
        Path path = new Path();
        if (l < r && t < b) path.addRect(l, t, r, b, Path.Direction.CW);
        return clipPath(path, op);
    }

    @Override
    public void setDensity(int density) {
        super.setDensity(density);
    }

    @Override
    public boolean isHardwareAccelerated() {
        return true;
    }

    @Override
    public void setBitmap(Bitmap bitmap) {
        throw new UnsupportedOperationException("Cannot setBitmap on a RecordingCanvas");
    }

    @Override
    public boolean isOpaque() {
        return false;
    }

    @Override
    public int getWidth() {
        return recordedWidth;
    }

    @Override
    public int getHeight() {
        return recordedHeight;
    }

    @Override
    public int getMaximumBitmapWidth() {
        return 8192;
    }

    @Override
    public int getMaximumBitmapHeight() {
        return 8192;
    }

    @Override
    public void enableZ() {
        super.enableZ();
    }

    @Override
    public void disableZ() {
        super.disableZ();
    }

    @Override
    public void drawRenderNode(RenderNode renderNode) {
        if (renderNode == owner) {
            throw new IllegalArgumentException("Cannot draw a RenderNode into itself");
        }
        if (renderNode == null) throw new NullPointerException("renderNode");
        record(new Child(this, renderNode));
    }

    @Override
    public final void drawTextOnPath(
            char[] text, int index, int count, Path path, float hOffset, float vOffset, Paint paint) {
        super.drawTextOnPath(text, index, count, path, hOffset, vOffset, paint);
    }

    @Override
    public final void drawTextOnPath(
            String text, Path path, float hOffset, float vOffset, Paint paint) {
        super.drawTextOnPath(text, path, hOffset, vOffset, paint);
    }

    @Override
    public final void drawPosText(
            char[] text, int index, int count, float[] pos, Paint paint) {
        super.drawPosText(text, index, count, pos, paint);
    }

    @Override
    public final void drawPosText(String text, float[] pos, Paint paint) {
        super.drawPosText(text, pos, paint);
    }

    @Override
    public final void drawOval(float left, float top, float right, float bottom, Paint paint) {
        super.drawOval(left, top, right, bottom, paint);
    }

    @Override
    public final void drawOval(RectF oval, Paint paint) {
        super.drawOval(oval, paint);
    }

    @Override
    public final void drawDoubleRoundRect(
            RectF outer, float outerRx, float outerRy,
            RectF inner, float innerRx, float innerRy, Paint paint) {
        super.drawDoubleRoundRect(outer, outerRx, outerRy, inner, innerRx, innerRy, paint);
    }

    @Override
    public final void drawDoubleRoundRect(
            RectF outer, float[] outerRadii, RectF inner, float[] innerRadii, Paint paint) {
        super.drawDoubleRoundRect(outer, outerRadii, inner, innerRadii, paint);
    }

    @Override
    public final void drawPoint(float x, float y, Paint paint) {
        super.drawPoint(x, y, paint);
    }

    @Override
    public final void drawPatch(NinePatch patch, Rect dst, Paint paint) {
        super.drawPatch(patch, dst, paint);
    }

    @Override
    public final void drawPatch(NinePatch patch, RectF dst, Paint paint) {
        super.drawPatch(patch, dst, paint);
    }

    @Override
    public final void drawBitmap(Bitmap bitmap, float left, float top, Paint paint) {
        super.drawBitmap(bitmap, left, top, paint);
    }

    @Override
    public final void drawBitmap(Bitmap bitmap, Matrix matrix, Paint paint) {
        super.drawBitmap(bitmap, matrix, paint);
    }

    @Override
    public final void drawBitmap(Bitmap bitmap, Rect src, Rect dst, Paint paint) {
        super.drawBitmap(bitmap, src, dst, paint);
    }

    @Override
    public final void drawBitmap(Bitmap bitmap, Rect src, RectF dst, Paint paint) {
        if (bitmap == null || dst == null) throw new NullPointerException("source/destination");
        bitmap.requireLive();
        Rect region = src == null ? new Rect(0, 0, bitmap.width, bitmap.height) : src;
        if (region.left < 0 || region.top < 0 || region.right > bitmap.width
                || region.bottom > bitmap.height) throw new IllegalArgumentException("Bitmap source bounds");
        if (region.isEmpty() || dst.isEmpty()) return;
        Bitmap.Config config = bitmap.getConfig();
        if ((config == Bitmap.Config.ARGB_8888 || config == Bitmap.Config.RGB_565 || config == Bitmap.Config.ALPHA_8)
                && (paint == null || paint.getShader() == null)
                && (long) region.width() * region.height() <= 1024 * 1024) {
            record(new Image(this, bitmap, region, dst, paint));
        } else {
            super.drawBitmap(bitmap, src, dst, paint);
        }
    }

    @Override
    public final void drawBitmap(
            int[] colors, int offset, int stride, float x, float y,
            int width, int height, boolean hasAlpha, Paint paint) {
        super.drawBitmap(colors, offset, stride, x, y, width, height, hasAlpha, paint);
    }

    @Override
    public final void drawBitmap(
            int[] colors, int offset, int stride, int x, int y,
            int width, int height, boolean hasAlpha, Paint paint) {
        super.drawBitmap(colors, offset, stride, x, y, width, height, hasAlpha, paint);
    }

    @Override
    public final void drawColor(int color) {
        record(new ColorFill(this, color, BlendMode.SRC_OVER));
    }

    @Override
    public final void drawColor(int color, PorterDuff.Mode mode) {
        super.drawColor(color, mode);
    }

    @Override
    public final void drawColor(int color, BlendMode mode) {
        if (mode == null) throw new NullPointerException("mode");
        mode.nativeMode(); // Reject unsupported modes at record time.
        record(new ColorFill(this, color, mode));
    }

    @Override
    public final void drawColor(long color, BlendMode mode) {
        super.drawColor(color, mode);
    }

    @Override
    public final void drawPoints(float[] pts, int offset, int count, Paint paint) {
        super.drawPoints(pts, offset, count, paint);
    }

    @Override
    public final void drawPoints(float[] pts, Paint paint) {
        super.drawPoints(pts, paint);
    }

    @Override
    public final void drawRoundRect(
            float left, float top, float right, float bottom, float rx, float ry, Paint paint) {
        if (paint == null) throw new NullPointerException("paint");
        if (!canRecordShape(paint) || !Float.isFinite(rx) || !Float.isFinite(ry)
                || !Float.isFinite(left) || !Float.isFinite(top)
                || !Float.isFinite(right) || !Float.isFinite(bottom)) {
            super.drawRoundRect(left, top, right, bottom, rx, ry, paint);
            return;
        }
        if (left < right && top < bottom) {
            record(new Box(this, new RectF(left, top, right, bottom), rx, ry, paint));
        }
    }

    @Override
    public final void drawRoundRect(RectF rect, float rx, float ry, Paint paint) {
        super.drawRoundRect(rect, rx, ry, paint);
    }

    @Override
    public final void drawPaint(Paint paint) {
        super.drawPaint(paint);
    }

    @Override
    public final void drawBitmapMesh(
            Bitmap bitmap, int meshWidth, int meshHeight,
            float[] verts, int vertOffset, int[] colors, int colorOffset, Paint paint) {
        super.drawBitmapMesh(bitmap, meshWidth, meshHeight, verts, vertOffset, colors, colorOffset, paint);
    }

    @Override
    public final void drawTextRun(
            char[] text, int index, int count, int contextIndex, int contextCount,
            float x, float y, boolean isRtl, Paint paint) {
        super.drawTextRun(text, index, count, contextIndex, contextCount, x, y, isRtl, paint);
    }

    @Override
    public final void drawTextRun(
            CharSequence text, int start, int end, int contextStart, int contextEnd,
            float x, float y, boolean isRtl, Paint paint) {
        super.drawTextRun(text, start, end, contextStart, contextEnd, x, y, isRtl, paint);
    }

    @Override
    public void drawTextRun(
            MeasuredText text, int start, int end, int contextStart, int contextEnd,
            float x, float y, boolean isRtl, Paint paint) {
        super.drawTextRun(text, start, end, contextStart, contextEnd, x, y, isRtl, paint);
    }

    @Override
    public final void drawMesh(Mesh mesh, BlendMode blendMode, Paint paint) {
        super.drawMesh(mesh, blendMode, paint);
    }

    @Override
    public final void drawCircle(float cx, float cy, float radius, Paint paint) {
        super.drawCircle(cx, cy, radius, paint);
    }

    @Override
    public final void drawText(char[] text, int index, int count, float x, float y, Paint paint) {
        super.drawText(text, index, count, x, y, paint);
    }

    @Override
    public final void drawText(
            CharSequence text, int start, int end, float x, float y, Paint paint) {
        super.drawText(text, start, end, x, y, paint);
    }

    @Override
    public final void drawText(String text, float x, float y, Paint paint) {
        if (text == null || paint == null) throw new NullPointerException("text/paint");
        if (text.isEmpty() || !Float.isFinite(x) || !Float.isFinite(y)) return;
        if (paint.getShader() != null || text.length() > 8192) {
            super.drawText(text, x, y, paint);
            return;
        }
        record(new Label(this, text, x, y, paint));
    }

    @Override
    public final void drawText(String text, int start, int end, float x, float y, Paint paint) {
        super.drawText(text, start, end, x, y, paint);
    }

    @Override
    public final void drawArc(
            float left, float top, float right, float bottom,
            float startAngle, float sweepAngle, boolean useCenter, Paint paint) {
        super.drawArc(left, top, right, bottom, startAngle, sweepAngle, useCenter, paint);
    }

    @Override
    public final void drawArc(
            RectF oval, float startAngle, float sweepAngle, boolean useCenter, Paint paint) {
        super.drawArc(oval, startAngle, sweepAngle, useCenter, paint);
    }

    @Override
    public final void drawLine(float startX, float startY, float stopX, float stopY, Paint paint) {
        super.drawLine(startX, startY, stopX, stopY, paint);
    }

    @Override
    public final void drawVertices(
            VertexMode mode, int vertexCount, float[] verts, int vertOffset,
            float[] texs, int texOffset, int[] colors, int colorOffset,
            short[] indices, int indexOffset, int indexCount, Paint paint) {
        super.drawVertices(
                mode, vertexCount, verts, vertOffset, texs, texOffset,
                colors, colorOffset, indices, indexOffset, indexCount, paint);
    }

    @Override
    public final void drawRGB(int r, int g, int b) {
        super.drawRGB(r, g, b);
    }

    @Override
    public final void drawLines(float[] pts, int offset, int count, Paint paint) {
        super.drawLines(pts, offset, count, paint);
    }

    @Override
    public final void drawLines(float[] pts, Paint paint) {
        super.drawLines(pts, paint);
    }

    @Override
    public void drawRegion(Region region, Paint paint) {
        super.drawRegion(region, paint);
    }

    @Override
    public final void drawPicture(Picture picture) {
        super.drawPicture(picture);
    }

    @Override
    public final void drawPicture(Picture picture, Rect dst) {
        super.drawPicture(picture, dst);
    }

    @Override
    public final void drawPicture(Picture picture, RectF dst) {
        super.drawPicture(picture, dst);
    }

    @Override
    public void drawGlyphs(
            int[] glyphIds, int glyphIdOffset, float[] positions, int positionOffset,
            int glyphCount, Font font, Paint paint) {
        super.drawGlyphs(glyphIds, glyphIdOffset, positions, positionOffset, glyphCount, font, paint);
    }

    @Override
    public final void drawARGB(int a, int r, int g, int b) {
        super.drawARGB(a, r, g, b);
    }

    @Override
    public final void drawPath(Path path, Paint paint) {
        if (path == null || paint == null) throw new NullPointerException("path/paint");
        if (!path.shirazIsFinite()) return;
        if (!canRecordShape(paint) || path.commands().length > 65536) {
            super.drawPath(path, paint);
            return;
        }
        record(new Vector(this, path, paint));
    }

    @Override
    public final void drawRect(float left, float top, float right, float bottom, Paint paint) {
        if (paint == null) throw new NullPointerException("paint");
        if (!canRecordShape(paint) || !Float.isFinite(left) || !Float.isFinite(top)
                || !Float.isFinite(right) || !Float.isFinite(bottom)) {
            super.drawRect(left, top, right, bottom, paint);
            return;
        }
        if (left < right && top < bottom) {
            record(new Box(this, new RectF(left, top, right, bottom), 0, 0, paint));
        }
    }

    @Override
    public final void drawRect(Rect r, Paint paint) {
        super.drawRect(r, paint);
    }

    @Override
    public final void drawRect(RectF rect, Paint paint) {
        super.drawRect(rect, paint);
    }
}
