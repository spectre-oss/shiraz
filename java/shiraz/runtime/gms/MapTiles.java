// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.PointF;
import android.graphics.RectF;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.os.RemoteException;
import android.os.SystemClock;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.concurrent.ArrayBlockingQueue;
import java.util.concurrent.RejectedExecutionException;
import java.util.concurrent.ThreadFactory;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;
import static shiraz.runtime.gms.MapCamera.*;
import static shiraz.runtime.gms.MapsCreator.MODEL;

/** Fetch only through the APK's ITileProviderDelegate on bounded, non-UI workers. */
final class MapTiles extends MapOverlay {
    private static final int CAPACITY = 96;
    private static final ThreadPoolExecutor POOL = new ThreadPoolExecutor(2, 2, 10, TimeUnit.SECONDS,
            new ArrayBlockingQueue<Runnable>(64), new ThreadFactory() {
                public Thread newThread(Runnable task) {
                    Thread thread = new Thread(task, "Shiraz map tile");
                    thread.setDaemon(true);
                    return thread;
                }
            });
    static { POOL.allowCoreThreadTimeOut(true); }

    private static final class Tile {
        final Bitmap image;
        final long created = SystemClock.uptimeMillis();
        Tile(Bitmap image) { this.image = image; }
    }

    private final Paint paint = new Paint(Paint.FILTER_BITMAP_FLAG);
    private final Handler main = new Handler(Looper.getMainLooper());
    private final IBinder provider;
    private final LinkedHashMap<Long, Tile> cache = new LinkedHashMap<Long, Tile>(64, .75f, true);
    private final HashSet<Long> pending = new HashSet<Long>();
    private volatile long generation;
    private boolean fade, missed;
    private float transparency;

    MapTiles(MapScene scene, SafeParcel p) {
        super(scene, "TileOverlay", "t", 0);
        provider = p.binder(2);
        if (provider == null) throw new IllegalArgumentException("Expected a tile provider");
        visible = p.flag(3, true);
        z = finite(p.decimal(4, 0));
        fade = p.flag(5, true);
        transparency = clamp(p.decimal(6, 0), 0, 1);
    }

    private Bitmap load(int x, int y, int zoom) {
        Parcel result = Parcel.obtain();
        try (Callback request = new Callback(provider, MODEL + "ITileProviderDelegate", 1)) {
            request.out.writeInt(x);
            request.out.writeInt(y);
            request.out.writeInt(zoom);
            request.call(result);
            if (result.dataSize() > 2 * 1024 * 1024) return null;
            SafeParcel tile = SafeParcel.typed(result);
            if (tile == null || tile.integer(2, -1) <= 0 || tile.integer(3, -1) <= 0) return null;
            byte[] raw = tile.bytes(4);
            if (raw == null || raw.length == 0) return null;
            BitmapFactory.Options options = new BitmapFactory.Options();
            options.inJustDecodeBounds = true;
            BitmapFactory.decodeByteArray(raw, 0, raw.length, options);
            int size = Math.max(options.outWidth, options.outHeight);
            if (size <= 0 || size > 1024) return null;
            options.inJustDecodeBounds = false;
            options.inSampleSize = (size + 255) / 256;
            return BitmapFactory.decodeByteArray(raw, 0, raw.length, options);
        } catch (RemoteException | RuntimeException unavailable) {
            return null;
        } finally { result.recycle(); }
    }

    private void request(final long key, final int x, final int y, final int zoom) {
        missed = true;
        if (pending.size() >= 12 || !pending.add(key)) return;
        final long token = generation;
        try {
            POOL.execute(new Runnable() {
                public void run() {
                    if (token != generation || !isBinderAlive()) return;
                    final Bitmap result = load(x, y, zoom);
                    main.post(new Runnable() {
                        public void run() {
                            if (token != generation || !isBinderAlive()) {
                                if (result != null) result.recycle();
                                return;
                            }
                            pending.remove(key);
                            if (cache.size() >= CAPACITY) {
                                Tile old = cache.remove(cache.keySet().iterator().next());
                                if (old.image != null) old.image.recycle();
                            }
                            cache.put(key, new Tile(result));
                            invalidate();
                        }
                    });
                }
            });
        } catch (RejectedExecutionException full) {
            pending.remove(key);
            scene.map.view.postInvalidateDelayed(100);
        }
    }

    @Override boolean ready() { return !missed && pending.isEmpty(); }

    @Override void trim() {
        ++generation;
        pending.clear();
        for (Tile tile : cache.values()) if (tile.image != null) tile.image.recycle();
        cache.clear();
        missed = false;
    }

    @Override void draw(Canvas canvas, Frame f) {
        missed = false;
        int zoom = (int) f.camera.zoom;
        int n = 1 << zoom;
        // Keep a complete viewport even on a large, rotated display.
        while (zoom > 0 && (2 + (f.east - f.west) * n) * (2 + (f.south - f.north) * n) > CAPACITY) {
            n >>= 1;
            zoom--;
        }
        int first = Math.max(0, (int) Math.floor(f.north * n));
        int last = Math.min(n, (int) Math.ceil(f.south * n));
        int left = (int) Math.floor(f.west * n), right = (int) Math.ceil(f.east * n);
        float size = (float) (f.span / n);
        long now = SystemClock.uptimeMillis();
        boolean animate = false;
        for (int y = first; y < last; y++) {
            for (int i = left; i < right; i++) {
                int x = i & (n - 1);
                long key = ((long) zoom << 44) | ((long) y << 22) | x;
                Tile tile = cache.get(key);
                if (tile == null) { request(key, x, y, zoom); continue; }
                if (tile.image == null) continue;
                float alpha = fade ? clamp((now - tile.created) / 150f, 0, 1) : 1;
                animate |= alpha < 1;
                paint.setAlpha(Math.round(alpha * (1 - transparency) * 255));
                PointF p = f.screen(i / (double) n - f.camera.target.u, y / (double) n - f.camera.target.v);
                int saved = canvas.save();
                try {
                    canvas.translate(p.x, p.y);
                    canvas.scale(1, (float) f.vertical);
                    canvas.rotate(-f.camera.bearing);
                    canvas.drawBitmap(tile.image, null, new RectF(0, 0, size, size), paint);
                } finally { canvas.restoreToCount(saved); }
            }
        }
        if (animate) scene.map.view.postInvalidateOnAnimation();
    }

    @Override boolean handle(int code, Parcel data, Parcel out) {
        switch (code) {
            case 2: trim(); break;
            case 4: zIndex(data.readFloat()); return true;
            case 5: out.writeFloat(z); return true;
            case 6: show(data.readInt() != 0); return true;
            case 7: bool(out, visible); return true;
            case 10: fade = data.readInt() != 0; break;
            case 11: bool(out, fade); return true;
            case 12: transparency = clamp(data.readFloat(), 0, 1); break;
            case 13: out.writeFloat(transparency); return true;
            default: return identity(code, 8, data, out);
        }
        invalidate();
        return true;
    }
}
