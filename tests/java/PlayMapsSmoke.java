// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.PointF;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.os.Binder;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.text.TextPaint;
import android.view.MotionEvent;
import android.view.View;
import java.io.File;
import java.nio.file.Files;
import static shiraz.runtime.gms.MapCamera.*;
import static shiraz.runtime.gms.PlayServicesSmoke.*;

public final class PlayMapsSmoke {
    static void near(double a, double b) {
        check(Math.abs(a - b) < 1e-5, a + " != " + b);
    }

    static void geometry() {
        int[] padding = {20, 15, 42, 17};
        Bounds dateline = new Bounds(new Coord(-13, 175), new Coord(6, -171));
        near(dateline.width, 14.0 / 360);
        near(dateline.center().lon, -178);
        near(dateline.clampTarget(new Coord(43, 123)).lon, 175);
        near(dateline.clampTarget(new Coord(43, -165)).lat, 6);
        for (int bearing : new int[]{0, 62, 90, 177, 251}) {
            MapCamera now = new MapCamera(new Coord(32, 179), 5, 43, bearing);
            Frame frame = new Frame(now, 540, 430, 1.5f, padding);
            for (float x : new float[]{0, 28, frame.cx, 512}) {
                for (float y : new float[]{5, frame.cy, 370}) {
                    Coord point = frame.from(x, y);
                    PointF screen = frame.to(point);
                    near(screen.x, x);
                    near(screen.y, y);
                    MapCamera after = frame.focus(9.25f, x, y);
                    Frame zoomed = new Frame(after, 540, 430, 1.5f, padding);
                    Coord focused = zoomed.from(x, y);
                    near(focused.lat, point.lat);
                    near(focused.lon, point.lon);
                }
            }
            MapCamera fit = frame.fit(dateline, frame.availableWidth, frame.availableHeight, 30);
            near(fit.target.lon, -178);
            Frame view = new Frame(fit, 540, 430, 1.5f, padding);
            for (Coord p : new Coord[]{dateline.sw, dateline.ne}) {
                PointF s = view.to(p);
                check(s.x > 49 && s.x < 469 && s.y > 44 && s.y < 384, "fit padding");
            }
        }
        MapCamera start = new MapCamera(new Coord(0, 179.5), 1, 0, 355);
        MapCamera end = new MapCamera(new Coord(0, -179.5), 9, 20, 5);
        MapCamera at = start.blend(end, .5f);
        near(Math.abs(at.target.lon), 180);
        near(at.bearing, 0);
        near(at.zoom, 5);
        try {
            new Coord(Double.NaN, 0);
            throw new AssertionError("nonfinite latitude");
        } catch (IllegalArgumentException expected) { }
    }

    static void geography() {
        MapPalette style = MapPalette.parse("[{\"featureType\":\"water\",\"stylers\":[{\"color\":\"#79aacc\"}]},"
                + "{\"stylers\":[{\"visibility\":\"off\"}],\"elementType\":\"labels\"}]");
        check(style != null && style.water == 0xff79aacc && style.labels == 0, "palette");
        check(MapPalette.parse("[{}") == null, "truncated style");
        style.borders = style.rivers = 0; // Check the land mask in isolation from line work.
        MapGeography world = new MapGeography();
        Bitmap target = Bitmap.createBitmap(480, 340, Bitmap.Config.ARGB_8888);
        try {
            Canvas canvas = new Canvas(target);
            Coord sahara = new Coord(24, 10), atlantic = new Coord(31, -42);
            for (int zoom : new int[]{0, 2, 4, 6, 8, 11, 16, 22}) {
                for (Coord center : new Coord[]{sahara, atlantic}) {
                    Frame frame = new Frame(new MapCamera(center, zoom, 35, 29), 480, 340, 1, new int[4]);
                    canvas.drawColor(style.water);
                    world.draw(canvas, frame, style, null);
                    int pixel = target.getPixel(240, 170);
                    check(pixel == (center == atlantic ? style.water : style.land),
                            "land/sea mask z" + zoom + " " + Integer.toHexString(pixel));
                }
            }
            world.clear();
            Frame worldView = new Frame(new MapCamera(new Coord(45, 10), 4, 0, 0), 480, 340, 1, new int[4]);
            world.draw(canvas, worldView, new MapPalette(), null);
        } finally {
            target.recycle();
        }
    }

    static void handles() {
        IBinder first = new Binder(), second = new Binder();
        Parcel parcel = Parcel.obtain();
        try {
            java.util.List<IBinder> expected = java.util.Arrays.asList(first, null, second);
            parcel.writeBinderList(null);
            parcel.writeBinderList(expected);
            parcel.writeBinderArray(new IBinder[]{second, null, first});
            parcel.writeBinderArray(null);
            parcel.writeBinderList(expected);
            parcel.setDataPosition(0);
            check(parcel.createBinderArrayList() == null, "null binder list");
            check(parcel.createBinderArrayList().equals(expected), "binder list entries");
            IBinder[] reply = new IBinder[3];
            parcel.readBinderArray(reply);
            check(reply[0] == second && reply[1] == null && reply[2] == first, "array identity");
            check(parcel.createBinderArray() == null, "null array");
            java.util.ArrayList<IBinder> out = new java.util.ArrayList<IBinder>();
            out.add(second);
            parcel.readBinderList(out);
            check(out.equals(expected), "replace list");
            parcel.enforceNoDataAvail();
        } finally { parcel.recycle(); }
        for (int count : new int[]{-2, 1, 2, 10000000}) {
            Parcel invalid = Parcel.obtain();
            try {
                invalid.writeInt(count);
                invalid.writeInt(0x42494e44);
                invalid.setDataPosition(0);
                invalid.createBinderArrayList();
                throw new AssertionError("invalid Binder count or attachment");
            } catch (IllegalArgumentException | android.os.BadParcelableException expected) {
            } finally { invalid.recycle(); }
        }
    }

    static final class TestApp extends Client {
        TestApp(File root) { super(root); }
        @Override public Object getSystemService(String key) { return null; }
        @Override public int checkCallingOrSelfPermission(String permission) { return -1; }
        @Override public ClassLoader getClassLoader() { return PlayMapsSmoke.class.getClassLoader(); }
    }

    static IBinder binder(IBinder remote, int method) throws Exception {
        try (Call call = new Call(remote)) {
            IBinder binder = call.send(method).readStrongBinder();
            call.reply.enforceNoDataAvail();
            return binder;
        }
    }

    static void send(IBinder remote, int method) throws Exception {
        try (Call call = new Call(remote)) { call.send(method).enforceNoDataAvail(); }
    }

    static void link(IBinder remote, int method, IBinder listener) throws Exception {
        try (Call call = new Call(remote)) {
            call.data.writeStrongBinder(listener);
            call.send(method).enforceNoDataAvail();
        }
    }

    static void set(IBinder remote, int method, int n) throws Exception {
        try (Call call = new Call(remote)) {
            call.data.writeInt(n);
            call.send(method).enforceNoDataAvail();
        }
    }

    static void touch(View view, int action, int x, int y) {
        long time = android.os.SystemClock.uptimeMillis();
        MotionEvent e = MotionEvent.obtain(time, time, action, x, y, 0);
        try { check(view.dispatchTouchEvent(e), "dispatch touch " + action); }
        finally { e.recycle(); }
    }

    static void tap(View view, int x, int y) {
        touch(view, MotionEvent.ACTION_DOWN, x, y);
        touch(view, MotionEvent.ACTION_UP, x, y);
    }

    static void drain() { Looper.myLooper().shirazDispatchDue(100); }

    static void frame(int ms) {
        android.view.Choreographer.getInstance().shirazDoFrame(System.nanoTime() + ms * 1000000L, null);
    }

    static void animate(IBinder map, IBinder change, IBinder callback) throws Exception {
        try (Call call = new Call(map)) {
            call.data.writeStrongBinder(change);
            call.data.writeInt(200);
            call.data.writeStrongBinder(callback);
            call.send(7);
        }
    }

    static void interaction(TestApp app) throws Exception {
        MapsCreator creator = new MapsCreator();
        IBinder factory = binder(creator, 4);
        IBinder session;
        try (Call call = new Call(creator)) {
            call.data.writeStrongBinder(new LocalObject(app));
            call.data.writeInt(0);
            session = call.send(3).readStrongBinder();
        }
        set(session, 2, 0);
        IBinder map = binder(session, 1);
        IBinder ui = binder(map, 25);
        View view = LocalObject.unwrap(binder(session, 8), View.class);
        android.view.ViewTreeObserver observer = android.view.ViewTreeObserver.shirazCreateWindowObserver();
        view.shirazAttachTree(observer);
        view.layout(0, 0, 500, 300);
        send(session, 3);
        MapDelegate model = (MapDelegate) map;
        check(!model.location.enabled(), "no automatic location");
        try {
            set(map, 22, 1);
            throw new AssertionError("map without location permission");
        } catch (SecurityException expected) { }
        final IBinder[] locations = new IBinder[1];
        Sink source = new Sink(MapsCreator.API + "ILocationSourceDelegate") {
            @Override void accept(int code, Parcel p) {
                if (code == 1) locations[0] = p.readStrongBinder();
                else check(code == 2, "location source method");
            }
        };
        link(map, 24, source);
        set(map, 22, 1);
        check(source.calls == 1 && locations[0] != null, "location activation");
        try (Call fix = new Call(locations[0])) {
            android.location.Location point = new android.location.Location("app");
            point.setLatitude(22.75);
            point.setLongitude(-171.5);
            fix.data.writeTypedObject(point, 0);
            fix.send(2);
        }
        try (Call latest = new Call(map)) {
            near(latest.send(23).readTypedObject(android.location.Location.CREATOR).getLatitude(), 22.75);
        }
        send(session, 4);
        check(source.calls == 2 && !locations[0].isBinderAlive() && model.location.current() == null, "foreground");
        set(map, 22, 0);
        send(session, 3);
        check(source.calls == 2, "location did not restart");
        final int[] motion = new int[4];
        Sink started = new Sink(MapsCreator.API + "IOnCameraMoveStartedListener") {
            @Override void accept(int code, Parcel p) { motion[0]++; motion[1] = p.readInt(); }
        };
        Sink idle = new Sink(MapsCreator.API + "IOnCameraIdleListener") {
            @Override void accept(int code, Parcel p) { motion[2]++; }
        };
        Sink end = new Sink(MapsCreator.API + "ICancelableCallback") {
            @Override void accept(int code, Parcel p) { motion[3] = code; }
        };
        link(map, 96, started);
        link(map, 99, idle);
        IBinder zoom = binder(factory, 1);
        animate(map, zoom, end);
        frame(0);
        frame(110);
        check(model.camera.zoom > 2 && model.camera.zoom < 3, "animation midpoint");
        frame(260);
        near(model.camera.zoom, 3);
        check(motion[0] == 1 && motion[1] == 3 && motion[2] == 1 && motion[3] == 1, "animation events");
        animate(map, zoom, end);
        send(map, 8);
        frame(500);
        check(end.calls == 2 && motion[3] == 2, "exactly one cancellation");
        near(model.camera.zoom, 3);
        Coord before = model.frame().from(145, 75);
        MotionEvent wheel = MotionEvent.shirazScroll(50, 145, 75, 0, 1);
        try { check(view.onGenericMotionEvent(wheel), "wheel"); } finally { wheel.recycle(); }
        near(model.camera.zoom, 4);
        Coord after = model.frame().from(145, 75);
        near(before.lat, after.lat);
        near(before.lon, after.lon);
        set(ui, 1, 1);
        tap(view, 468, 220);
        frame(550); frame(830);
        near(model.camera.zoom, 5);
        check(motion[1] == 2, "zoom button event");
        double lon = model.camera.target.lon;
        touch(view, MotionEvent.ACTION_DOWN, 300, 100);
        touch(view, MotionEvent.ACTION_MOVE, 360, 100);
        touch(view, MotionEvent.ACTION_UP, 360, 100);
        check(model.camera.target.lon < lon && motion[1] == 1, "pan");
        set(ui, 8, 0);
        Sink click = new Sink(MapsCreator.API + "IOnMapClickListener") {
            @Override void accept(int code, Parcel p) {
                Coord c = Coord.read(SafeParcel.required(p));
                near(c.lat, model.camera.target.lat);
                near(c.lon, model.camera.target.lon);
            }
        };
        link(map, 28, click);
        tap(view, 250, 150);
        check(click.calls == 1, "tap");
        set(map, 16, 0);
        imageTest(map, view);
        tileTest(map, view);
        view.shirazDetachTree();
        observer.shirazKill();
        send(session, 5);
        check(!ui.isBinderAlive() && !map.isBinderAlive(), "destroy delegates");
        creator.close();
    }

    // Check both rows against an independently typeset label at 1x. The user-
    // visible regression was a merged ffl and uneven advances in "Offline map".
    static void label(Bitmap actual, RectF box, String text, boolean latin) {
        int flags = Paint.ANTI_ALIAS_FLAG | Paint.SUBPIXEL_TEXT_FLAG;
        TextPaint name = new TextPaint(flags), detail = new TextPaint(flags);
        name.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        name.setColor(0xff172332);
        name.setTextSize(16);
        name.setFontFeatureSettings("liga=0");
        name.setLetterSpacing(.012f);
        detail.setTextSize(14);
        detail.setColor(0xff425265);
        if (latin) {
            detail.setFontFeatureSettings("liga=0");
            detail.setLetterSpacing(.012f);
        }
        Paint.FontMetricsInt a = name.getFontMetricsInt(), b = detail.getFontMetricsInt();
        int width = (int) Math.ceil(Math.max(name.measureText("Vienna"), detail.measureText(text)));
        int line = a.descent - a.ascent + 3;
        int height = line - b.ascent + b.descent;
        check(box.left == Math.round(box.left) && box.top == Math.round(box.top), "aligned info window");
        check(box.width() == width + 24 && box.height() == height + 24, "measured label size");
        Bitmap sample = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888);
        try {
            sample.eraseColor(Color.WHITE);
            Canvas rows = new Canvas(sample);
            rows.drawText("Vienna", 0, -a.ascent, name);
            rows.drawText(text, 0, line - b.ascent, detail);
            int ink = 0;
            for (int y = 0; y < height; y++) for (int x = 0; x < width; x++) {
                int expected = sample.getPixel(x, y);
                if (y >= line && expected != Color.WHITE) ink++;
                if (expected != actual.getPixel(12 + (int) box.left + x, 12 + (int) box.top + y))
                    throw new AssertionError("label pixel " + x + "," + y);
            }
            check(ink > 50, "visible detail text");
        } finally { sample.recycle(); }
    }

    static void imageTest(IBinder map, View view) throws Exception {
        final Bitmap target = Bitmap.createBitmap(500, 300, Bitmap.Config.ARGB_8888);
        MapDelegate model = (MapDelegate) map;
        final IBinder pin;
        try (Call create = new Call(map)) {
            int obj = object(create.data);
            model.camera.target.put(create.data, 2);
            string(create.data, 3, "Vienna");
            string(create.data, 4, "Offline map");
            integer(create.data, 8, 1);
            end(create.data, obj);
            pin = create.send(11).readStrongBinder();
        }
        final Sink screenshot = new Sink(MapsCreator.API + "ISnapshotReadyCallback") {
            @Override void accept(int code, Parcel p) {
                try {
                    check(code == 2 && LocalObject.unwrap(p.readStrongBinder(), Bitmap.class) == target, "reuse image");
                } catch (android.os.RemoteException e) { throw new AssertionError(e); }
            }
        };
        try (Call snap = new Call(map)) {
            snap.data.writeStrongBinder(screenshot);
            snap.data.writeStrongBinder(new LocalObject(target));
            snap.send(38);
        }
        drain();
        check(screenshot.calls == 1, "snapshot delivery");
        check(target.getPixel(250, 140) == 0xffce3440 && target.getPixel(0, 0) == model.background,
                "visible pin");
        final int[] clicked = {0};
        link(map, 30, new Binder() {
            @Override protected boolean onTransact(int code, Parcel p, Parcel out, int flags) {
                p.enforceInterface(MapsCreator.API + "IOnMarkerClickListener");
                check(p.readStrongBinder() == pin, "marker identity");
                clicked[0]++;
                out.writeNoException();
                out.writeInt(1);
                return true;
            }
        });
        tap(view, 249, 143);
        check(clicked[0] == 1, "marker touch");
        send(pin, 11);
        view.draw(new Canvas(target));
        check(model.scene.info == pin && !model.scene.info.box.isEmpty(), "info drawn");
        label(target, model.scene.info.box, "Offline map", true);
        model.scene.info.position = model.frame().from(242, 46);
        view.draw(new Canvas(target));
        check(model.scene.info.box.top > 46 && model.scene.info.box.bottom <= 300, "top edge label");
        label(target, model.scene.info.box, "Offline map", true);
        model.scene.info.position = model.camera.target;
        try (Call update = new Call(pin)) {
            update.data.writeString("نقشه آفلاین");
            update.send(7);
        }
        view.draw(new Canvas(target));
        label(target, model.scene.info.box, "نقشه آفلاین", false);
        try (Call update = new Call(pin)) {
            char[] chars = new char[33000];
            java.util.Arrays.fill(chars, 'f');
            chars[4095] = '\ud83d';
            chars[4096] = '\ude00';
            update.data.writeString(new String(chars));
            update.send(7);
        }
        view.draw(new Canvas(target));
        check(model.scene.info.box.width() <= 500, "bounded long label");
        send(pin, 1);
        check(!pin.isBinderAlive() && model.scene.info == null, "removed marker");
        try (Call line = new Call(map)) {
            Parcel p = line.data;
            int obj = object(p), field = start(p, 2);
            p.writeInt(560);
            for (int i = 0; i < 560; i++) model.frame().from(i - 30, 180).typed(p);
            end(p, field);
            integer(p, 4, 0xff2362e3);
            end(p, obj);
            IBinder route = line.send(9).readStrongBinder();
            view.draw(new Canvas(target));
            check(target.getPixel(250, 180) == 0xff2362e3, "polyline pixels");
            try (Call read = new Call(route)) { check(read.send(4).readInt() == 560, "route length"); }
            send(route, 1);
        }
        try (Call circle = new Call(map)) {
            Parcel p = circle.data;
            int obj = object(p);
            model.camera.target.put(p, 2);
            SafeParcel.putDouble(p, 3, 90000);
            integer(p, 6, 0xfff0a000);
            end(p, obj);
            IBinder disc = circle.send(35).readStrongBinder();
            view.draw(new Canvas(target));
            check(target.getPixel(250, 150) == 0xfff0a000, "circle fill");
            send(disc, 1);
        }
        target.recycle();
    }

    static void tileTest(IBinder map, View view) throws Exception {
        Bitmap source = Bitmap.createBitmap(16, 16, Bitmap.Config.ARGB_8888);
        source.eraseColor(0xffabd237);
        java.io.ByteArrayOutputStream bytes = new java.io.ByteArrayOutputStream();
        check(source.compress(Bitmap.CompressFormat.PNG, 100, bytes), "tile image");
        source.recycle();
        final byte[] png = bytes.toByteArray();
        final Thread ui = Thread.currentThread();
        final java.util.concurrent.atomic.AtomicInteger hits = new java.util.concurrent.atomic.AtomicInteger();
        Binder provider = new Binder() {
            @Override protected boolean onTransact(int code, Parcel p, Parcel out, int flags) {
                p.enforceInterface(MapsCreator.MODEL + "ITileProviderDelegate");
                int x = p.readInt(), y = p.readInt(), z = p.readInt();
                check(Thread.currentThread() != ui && x >= 0 && x < (1 << z) && y >= 0 && y < (1 << z), "tile thread");
                hits.incrementAndGet();
                out.writeNoException();
                int obj = object(out);
                integer(out, 2, 16);
                integer(out, 3, 16);
                SafeParcel.putBytes(out, 4, png);
                end(out, obj);
                return true;
            }
        };
        IBinder tiles;
        try (Call create = new Call(map)) {
            int obj = object(create.data);
            int field = start(create.data, 2);
            create.data.writeStrongBinder(provider);
            end(create.data, field);
            integer(create.data, 5, 0);
            end(create.data, obj);
            tiles = create.send(13).readStrongBinder();
        }
        Bitmap target = Bitmap.createBitmap(500, 300, Bitmap.Config.ARGB_8888);
        Canvas canvas = new Canvas(target);
        for (int round = 0; round < 2; round++) {
            int initial = hits.get();
            if (round > 0) send(tiles, 2);
            for (int t = 0; t < 300; t++) {
                drain();
                view.draw(canvas);
                if (((MapTiles) tiles).ready()) break;
                Thread.sleep(5);
            }
            check(hits.get() > initial && ((MapTiles) tiles).ready(), "client tiles ready");
            check(target.getPixel(238, 141) == 0xffabd237, "provider pixel");
            int loaded = hits.get();
            view.draw(canvas);
            check(((MapTiles) tiles).ready() && hits.get() == loaded, "cached tiles");
        }
        send(tiles, 1);
        view.draw(canvas);
        check(target.getPixel(238, 141) != 0xffabd237, "no retained tiles");
        target.recycle();
    }

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        File dir = Files.createTempDirectory(new File("build").toPath(), "play-map-").toFile();
        try (TestApp app = new TestApp(dir)) {
            handles();
            geometry();
            geography();
            interaction(app);
        } finally {
            Looper.shirazShutdownMain();
            for (File file : dir.listFiles()) Files.delete(file.toPath());
            Files.delete(dir.toPath());
        }
        System.out.println("PLAY_MAPS_OK");
    }
}
