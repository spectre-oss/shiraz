// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Point;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.os.RemoteException;
import android.view.Choreographer;
import java.util.Arrays;
import static shiraz.runtime.gms.MapCamera.*;
import static shiraz.runtime.gms.MapsCreator.API;

/** Maps v2 Binder facade. View state and listener lifetimes belong to one map. */
final class MapDelegate extends Endpoint {
    private static final String STATE = "shiraz.maps.state";
    final Context owner;
    final MapCanvas view;
    final MapEvents events = new MapEvents();
    final MapLocation location = new MapLocation(this);
    final MapScene scene = new MapScene(this);
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Projection projection = new Projection();
    private final UiSettings settings = new UiSettings();
    final int[] padding = new int[4];
    final boolean[] ui = new boolean[21];
    int type = 1, background = 0xfff0f1f3;
    private boolean lifecycle, resumed;
    private Bounds bounds;
    float minZoom = MIN_ZOOM, maxZoom = MAX_ZOOM;
    MapPalette colors = new MapPalette();
    MapCamera camera = new MapCamera(new Coord(0, 0), 2, 0, 0);
    private Motion animation;
    private boolean moving;

    MapDelegate(Context context, SafeParcel options) {
        super(API + "IGoogleMapDelegate");
        owner = context;
        view = new MapCanvas(owner, this);
        Arrays.fill(ui, 2, 8, true);
        ui[20] = true;
        configure(options);
    }

    private static boolean option(SafeParcel p, int id, boolean fallback) {
        int flag = p.integer(id, -1);
        return flag < 0 || flag == 255 ? fallback : flag != 0;
    }

    void configure(SafeParcel options) {
        if (options == null) return;
        lifecycle = option(options, 3, false);
        type = options.integer(4, 1) == 0 ? 0 : 1;
        SafeParcel initial = options.object(5);
        if (initial != null) camera = MapCamera.read(initial);
        ui[1] = option(options, 6, false);
        ui[2] = option(options, 7, true);
        for (int i = 4; i <= 7; i++) ui[i] = option(options, i + 4, true);
        ui[20] = option(options, 19, true);
        minZoom = clamp(options.decimal(16, 0), MIN_ZOOM, MAX_ZOOM);
        // AutoSafeParcelable clients use zero in both fields to mean unspecified.
        float requestedMax = options.decimal(17, MAX_ZOOM);
        maxZoom = requestedMax == 0 && minZoom == 0 ? MAX_ZOOM : clamp(requestedMax, minZoom, MAX_ZOOM);
        bounds = Bounds.read(options.object(18));
        background = options.integer(20, background);
        camera = limit(camera);
    }

    void save(Bundle out) {
        Bundle state = new Bundle();
        state.putDouble("lat", camera.target.lat);
        state.putDouble("lon", camera.target.lon);
        state.putFloat("zoom", camera.zoom);
        state.putFloat("bearing", camera.bearing);
        state.putFloat("tilt", camera.tilt);
        state.putInt("type", type);
        out.putBundle(STATE, state);
    }

    void restore(Bundle bundle) {
        Bundle state = bundle == null ? null : bundle.getBundle(STATE);
        if (state == null) return;
        type = state.getInt("type", type) == 0 ? 0 : 1;
        camera = limit(new MapCamera(new Coord(state.getDouble("lat"), state.getDouble("lon")),
                state.getFloat("zoom"), state.getFloat("tilt"), state.getFloat("bearing")));
        view.invalidate();
    }

    boolean foreground() { return isBinderAlive() && resumed && view.isAttachedToWindow(); }

    void resume() {
        resumed = true;
        location.start();
        view.invalidate();
    }

    void pause() {
        resumed = false;
        view.cancelGesture();
        stop();
        location.stop();
    }

    void trim() {
        scene.trim();
        view.world.clear();
    }

    @Override public void close() {
        if (!isBinderAlive()) return;
        super.close();
        pause();
        main.removeCallbacksAndMessages(null);
        events.clear();
        settings.close();
        projection.close();
        location.close();
        scene.clear();
        view.world.clear();
    }

    Frame frame() {
        return new Frame(camera, view.getWidth(), view.getHeight(), view.density(), padding);
    }

    private MapCamera limit(MapCamera pos) {
        Coord point = bounds == null ? pos.target : bounds.clampTarget(pos.target);
        return new MapCamera(point, clamp(pos.zoom, minZoom, maxZoom), pos.tilt, pos.bearing);
    }

    void startMotion(int reason) {
        if (moving) return;
        moving = true;
        events.fire(96, reason);
    }

    void update(MapCamera pos) {
        camera = limit(pos);
        view.invalidate();
        events.fire(97);
    }

    void idle() {
        if (!moving) return;
        moving = false;
        events.fire(27, camera);
        if (!moving) events.fire(99);
    }

    void stop() {
        Motion old = animation;
        animation = null;
        if (old != null) {
            old.scheduler.removeFrameCallback(old);
            events.fire(98);
            MapEvents.finished(old.callback, true);
        }
        if (animation == null) idle();
    }

    void move(MapCamera target, int duration, IBinder callback, int reason) {
        stop();
        if (!isBinderAlive()) return;
        if (duration > 0) {
            animation = new Motion(limit(target), duration, callback);
            animation.scheduler.postFrameCallback(animation);
            startMotion(reason);
        } else {
            startMotion(reason);
            update(target);
            idle();
            MapEvents.finished(callback, false);
        }
    }

    private final class Motion implements Choreographer.FrameCallback {
        final Choreographer scheduler = Choreographer.getInstance();
        final MapCamera start = camera;
        final MapCamera end;
        final long nanos;
        final IBinder callback;
        long first = -1;

        Motion(MapCamera end, int millis, IBinder callback) {
            this.end = end;
            nanos = millis * 1000000L;
            this.callback = callback;
        }

        @Override public void doFrame(long now) {
            if (animation != this) return;
            if (first < 0) first = now;
            float t = clamp((float) ((now - first) / (double) nanos), 0, 1);
            update(start.blend(end, t * t * (3 - 2 * t)));
            if (animation != this) return;
            if (t >= 1) {
                animation = null;
                idle();
                MapEvents.finished(callback, false);
            } else scheduler.postFrameCallback(this);
        }
    }

    private final Runnable loaded = new Runnable() {
        public void run() {
            if (isBinderAlive() && scene.ready()) events.fire(42);
        }
    };

    void drawn() {
        if (events.has(42) && scene.ready()) {
            main.removeCallbacks(loaded);
            main.post(loaded);
        }
    }

    private void snapshot(final IBinder receiver, final Bitmap reusable) {
        if (receiver == null) return;
        main.post(new Runnable() {
            public void run() {
                if (!isBinderAlive()) return;
                int width = view.getWidth(), height = view.getHeight();
                Bitmap result = null;
                if (width > 0 && height > 0 && width <= 8192 && height <= 8192
                        && (long) width * height <= 16L * 1024 * 1024) {
                    result = reusable != null && !reusable.isRecycled() && reusable.isMutable()
                            && reusable.getWidth() == width && reusable.getHeight() == height ? reusable
                            : Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888);
                    view.draw(new Canvas(result));
                }
                MapEvents.snapshot(receiver, result);
            }
        });
    }

    @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        if (response == null) return false;
        if (events.register(code, data)) {
            if (code == 42) view.invalidate();
            return true;
        }
        // Each getter writes its exception marker before the AIDL result.
        response.writeNoException();
        switch (code) {
            case 1: camera.typed(response); break;
            case 2: response.writeFloat(maxZoom); break;
            case 3: response.writeFloat(minZoom); break;
            case 4: case 5: case 6: case 7:
                Change update = LocalObject.unwrap(data.readStrongBinder(), Change.class);
                if (update == null) throw new IllegalArgumentException("Camera update is required");
                int duration = code == 4 ? 0 : code == 7 ? data.readInt() : 300;
                if (duration < 0 || code == 7 && duration == 0) throw new IllegalArgumentException("Animation duration");
                IBinder callback = code >= 6 ? data.readStrongBinder() : null;
                data.enforceNoDataAvail();
                move(update.apply(frame(), minZoom, maxZoom), duration, callback, 3);
                break;
            case 8: stop(); break;
            case 9: case 10: case 11: case 12: case 13: case 35:
                SafeParcel options = SafeParcel.required(data);
                data.enforceNoDataAvail();
                response.writeStrongBinder(scene.add(code, options));
                break;
            case 14: scene.clear(); break;
            case 15: response.writeInt(type); break;
            case 16:
                type = data.readInt() == 0 ? 0 : 1;
                view.invalidate();
                break;
            // Traffic, indoor imagery and 3D buildings are absent. Do not report them as active.
            case 17: case 19: case 40: response.writeInt(0); break;
            case 18: case 41: case 51: data.readInt(); break;
            case 20: data.readInt(); response.writeInt(0); break;
            case 21: response.writeInt(location.enabled() ? 1 : 0); break;
            case 22: location.enable(data.readInt() != 0); break;
            case 23: response.writeTypedObject(location.current(), 0); break;
            case 24: location.source(data.readStrongBinder()); break;
            case 25: response.writeStrongBinder(settings); break;
            case 26: response.writeStrongBinder(projection); break;
            case 34: response.writeStrongBinder(null); break;
            case 38: case 71:
                IBinder receiver = data.readStrongBinder();
                Bitmap reuse = code == 38 ? LocalObject.unwrap(data.readStrongBinder(), Bitmap.class) : null;
                snapshot(receiver, reuse);
                break;
            case 39:
                int[] next = new int[4];
                for (int i = 0; i < next.length; i++) {
                    next[i] = data.readInt();
                    if (next[i] < 0 || next[i] > 65536) throw new IllegalArgumentException("Map padding");
                }
                System.arraycopy(next, 0, padding, 0, 4);
                view.invalidate();
                break;
            case 54: restore(data.readBundle()); break;
            case 55: case 82: resume(); break;
            case 56: case 102: pause(); break;
            case 57: close(); break;
            case 58: trim(); break;
            case 59: response.writeInt(lifecycle ? 1 : 0); break;
            case 60:
                Bundle state = new Bundle();
                save(state);
                response.writeBundle(state);
                break;
            case 61: view.setContentDescription(data.readString()); break;
            case 81: data.readBundle(); pause(); break;
            case 91:
                SafeParcel style = SafeParcel.typed(data);
                MapPalette parsed = MapPalette.parse(style == null ? null : style.string(2));
                if (parsed != null) { colors = parsed; view.invalidate(); }
                response.writeInt(parsed == null ? 0 : 1);
                break;
            case 92: case 93: case 94: case 95:
                if (code == 92) minZoom = clamp(data.readFloat(), MIN_ZOOM, maxZoom);
                if (code == 93) maxZoom = clamp(data.readFloat(), minZoom, MAX_ZOOM);
                if (code == 94) { minZoom = MIN_ZOOM; maxZoom = MAX_ZOOM; }
                if (code == 95) bounds = Bounds.read(SafeParcel.typed(data));
                camera = limit(camera);
                view.invalidate();
                break;
            case 101: break;
            default: return false;
        }
        data.enforceNoDataAvail();
        return true;
    }

    private final class Projection extends Endpoint {
        Projection() { super(API + "IProjectionDelegate"); }
        @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
            if (response == null || code < 1 || code > 3) return false;
            Frame f = frame();
            response.writeNoException();
            if (code == 1) {
                Point point = LocalObject.unwrap(data.readStrongBinder(), Point.class);
                if (point == null) throw new IllegalArgumentException("Missing screen point");
                f.from(point.x, point.y).typed(response);
            } else if (code == 2) {
                Coord position = Coord.read(SafeParcel.required(data));
                response.writeStrongBinder(new LocalObject(f.rounded(position)));
            } else f.visible(response);
            data.enforceNoDataAvail();
            return true;
        }
    }

    private final class UiSettings extends Endpoint {
        UiSettings() { super(API + "IUiSettingsDelegate"); }
        @Override boolean dispatch(int code, Parcel data, Parcel response) {
            if (code < 1 || code > 21 || response == null) return false;
            if (code <= 8 || code == 16 || code == 18 || code == 20) {
                boolean flag = data.readInt() != 0;
                if (code == 8) Arrays.fill(ui, 4, 8, flag);
                else if (code != 16 && code != 18) ui[code] = flag;
                view.invalidate();
            } else {
                response.writeNoException();
                response.writeInt(ui[code < 16 ? code - 8 : code - 1] ? 1 : 0);
            }
            data.enforceNoDataAvail();
            return true;
        }
    }
}
