// SPDX-License-Identifier: GPL-3.0-only
import android.content.Context;
import android.content.ContextWrapper;
import android.content.res.Resources;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.PixelFormat;
import android.graphics.ShirazWindowDraw;
import android.opengl.GLSurfaceView;
import android.os.Looper;
import android.view.Choreographer;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.ViewTreeObserver;
import java.lang.reflect.Field;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import javax.microedition.khronos.egl.EGLConfig;
import javax.microedition.khronos.opengles.GL10;
import shiraz.runtime.ActivityTransition;

public final class M2aPacingSmoke {
    private static void check(boolean ok, String why) {
        if (!ok) throw new AssertionError(why);
    }

    private static Context hostContext() {
        return new ContextWrapper(null) {
            @Override public Resources getResources() { return Resources.getSystem(); }
            @Override public Resources.Theme getTheme() { return getResources().newTheme(); }
        };
    }

    private static void testZeroCopyGate() {
        if (shiraz.runtime.HostOs.linux()) {
            check(!ShirazWindowDraw.MAC, "ShirazWindowDraw.MAC must be false on Linux");
            check(ShirazWindowDraw.ZERO_COPY_HOST, "ShirazWindowDraw.ZERO_COPY_HOST must be true on Linux");
        }
        Surface s = new Surface();
        s.shirazConfigure(4, 4, PixelFormat.RGBA_8888);
        Canvas c = s.lockCanvas(null);
        c.drawColor(0xff224466);
        s.unlockCanvasAndPost(c);
        Bitmap out = Bitmap.createBitmap(4, 4, Bitmap.Config.ARGB_8888);
        s.shirazDraw(new Canvas(out), 4, 4);
        check(out.getPixel(2, 2) == 0xff224466, "Software Surface.shirazDraw fallback keeps pixels");
        out.recycle();
        s.release();
    }

    private static void testSurfaceViewChoreographerAlignment() throws Exception {
        Context ctx = hostContext();
        SurfaceView sv = new SurfaceView(ctx);
        sv.layout(0, 0, 16, 16);
        ViewTreeObserver.shirazCreateWindowObserver();
        sv.shirazAttachTree(ViewTreeObserver.shirazCreateWindowObserver());
        try {
            // Clear initial invalidation from surface creation by resetting via reflection/draw.
            Field inv = android.view.View.class.getDeclaredField("invalidated");
            inv.setAccessible(true);
            inv.setBoolean(sv, false);
            check(!sv.shirazIsInvalidated(), "SurfaceView cleared before post");

            // Post a new frame on the surface; poll runs in CALLBACK_ANIMATION before traversal.
            SurfaceHolder holder = sv.getHolder();
            Canvas c = holder.lockCanvas();
            c.drawColor(Color.GREEN);
            holder.unlockCanvasAndPost(c);
            inv.setBoolean(sv, false);

            final boolean[] invalidatedInSameFrame = {false};
            Choreographer.getInstance().shirazDoFrame(System.nanoTime(), new Runnable() {
                @Override public void run() {
                    invalidatedInSameFrame[0] = sv.shirazIsInvalidated();
                }
            });
            check(invalidatedInSameFrame[0], "SurfaceView poll must run in Choreographer CALLBACK_ANIMATION before traversal");
        } finally {
            sv.shirazDetachTree();
        }
    }

    private static void testGLSurfaceViewDeadlinePacing() throws Exception {
        Context ctx = hostContext();
        GLSurfaceView glv = new GLSurfaceView(ctx);
        glv.setEGLContextClientVersion(2);
        final AtomicInteger draws = new AtomicInteger(0);
        final long[] tWarmup = {0}, tDone = {0};
        final CountDownLatch targetFrames = new CountDownLatch(1);
        glv.setRenderer(new GLSurfaceView.Renderer() {
            @Override public void onSurfaceCreated(GL10 gl, EGLConfig config) {}
            @Override public void onSurfaceChanged(GL10 gl, int width, int height) {}
            @Override public void onDrawFrame(GL10 gl) {
                try { Thread.sleep(8); } catch (InterruptedException ignored) {}
                int n = draws.incrementAndGet();
                if (n == 2) tWarmup[0] = System.nanoTime();
                if (n == 12) {
                    tDone[0] = System.nanoTime();
                    targetFrames.countDown();
                }
            }
        });
        glv.setRenderMode(GLSurfaceView.RENDERMODE_CONTINUOUSLY);
        glv.layout(0, 0, 32, 32);
        glv.shirazAttachTree(ViewTreeObserver.shirazCreateWindowObserver());
        try {
            check(targetFrames.await(3, TimeUnit.SECONDS), "GLSurfaceView did not render 12 frames in time");
            double avgMs = (tDone[0] - tWarmup[0]) / 1_000_000.0 / 10.0;
            // With old Thread.sleep(16) after 8ms draw + swap, avgMs was >= 24ms.
            // With deadline pacing at 60Hz, avgMs should be ~16.7ms (< 22.0ms).
            check(avgMs < 22.0, "GLSurfaceView continuous pacing too slow (avgMs=" + avgMs + ")");

            glv.onPause();
            Thread.sleep(35);
            int pausedCount = draws.get();
            Thread.sleep(50);
            check(draws.get() == pausedCount, "GLSurfaceView kept drawing after onPause");

            long stopStart = System.nanoTime();
            glv.shirazDetachTree();
            long stopMs = (System.nanoTime() - stopStart) / 1_000_000L;
            check(stopMs < 500, "GLSurfaceView detach took too long: " + stopMs + "ms");
        } finally {
            if (glv.isAttachedToWindow()) glv.shirazDetachTree();
        }
    }

    private static void testActivityTransitionReuseAndEarlyBlend() throws Exception {
        Context ctx = hostContext();
        Bitmap frame = Bitmap.createBitmap(100, 100, Bitmap.Config.ARGB_8888);
        ActivityTransition motion = new ActivityTransition();
        Field outField = ActivityTransition.class.getDeclaredField("outgoing");
        Field inField = ActivityTransition.class.getDeclaredField("incoming");
        outField.setAccessible(true);
        inField.setAccessible(true);
        try {
            frame.eraseColor(Color.RED);
            motion.start(frame, ctx, null, false, false);
            Object firstOut = outField.get(motion);
            Object firstIn = inField.get(motion);
            check(firstOut != null && firstIn != null, "Transition buffers allocated");

            frame.eraseColor(Color.BLUE);
            check(motion.compose(frame, 1000), "t=0 running");
            frame.eraseColor(Color.BLUE);
            check(motion.compose(frame, 1050), "t=50 running");
            int early = frame.getPixel(50, 50);
            check((early & 255) > 0 && ((early >>> 16) & 255) > 0, "t=50 blends incoming without startOffset");
            frame.eraseColor(Color.BLUE);
            check(!motion.compose(frame, 1250) && !motion.isRunning(), "t=250 completes snappy transition");

            // Second & third transitions at same dimensions must reuse exact Bitmap instances.
            frame.eraseColor(Color.GREEN);
            motion.start(frame, ctx, null, false, false);
            check(outField.get(motion) == firstOut && inField.get(motion) == firstIn,
                    "ActivityTransition must reuse outgoing/incoming bitmaps across matching-size transitions");
            frame.eraseColor(Color.BLUE);
            check(motion.compose(frame, 2000), "Second transition starts");
            frame.eraseColor(Color.BLUE);
            check(!motion.compose(frame, 2250) && !motion.isRunning(), "Second transition completes");

            // Different dimensions reallocate cleanly.
            Bitmap small = Bitmap.createBitmap(64, 48, Bitmap.Config.ARGB_8888);
            try {
                small.eraseColor(Color.YELLOW);
                motion.start(small, ctx, null, false, false);
                check(outField.get(motion) != firstOut && inField.get(motion) != firstIn,
                        "Dimension change reallocates transition buffers");
            } finally {
                small.recycle();
            }
        } finally {
            motion.close();
            frame.recycle();
        }
    }

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        try {
            testZeroCopyGate();
            testSurfaceViewChoreographerAlignment();
            testGLSurfaceViewDeadlinePacing();
            testActivityTransitionReuseAndEarlyBlend();
            System.out.println("M2A_PACING_SMOKE_OK");
        } finally {
            Looper.shirazShutdownMain();
        }
    }
}
