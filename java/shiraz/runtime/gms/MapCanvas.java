// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.PointF;
import android.location.Location;
import android.os.Handler;
import android.os.Looper;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewConfiguration;
import static shiraz.runtime.gms.MapCamera.*;

/** A real Android view for both MapView and MapFragment. All hit testing uses the drawing projection. */
final class MapCanvas extends View {
    private final MapDelegate map;
    final MapGeography world = new MapGeography();
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG | Paint.SUBPIXEL_TEXT_FLAG);
    private final Handler main = new Handler(Looper.getMainLooper());
    private boolean down, moved, held;
    private float startX, startY, lastX, lastY, distance, angle, pointerX, pointerY;
    private MapMarker dragging;
    private long tapTime = -1;
    private float tapX, tapY;
    private int button;

    MapCanvas(Context context, MapDelegate map) {
        super(context);
        this.map = map;
        setClickable(true);
        setContentDescription("Map");
    }

    float density() {
        float value = getResources().getDisplayMetrics().density;
        return value > 0 ? value : 1;
    }

    @Override protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        map.location.start();
    }

    @Override protected void onDetachedFromWindow() {
        cancelGesture();
        map.stop();
        map.location.stop();
        super.onDetachedFromWindow();
    }

    @Override protected void onDraw(Canvas canvas) {
        if (!map.isBinderAlive()) return;
        Frame f = map.frame();
        paint.setStyle(Paint.Style.FILL);
        paint.setColor(map.type == 0 || map.colors.water == 0 ? map.background : map.colors.water);
        canvas.drawRect(0, 0, f.width, f.height, paint);
        if (map.type != 0) world.draw(canvas, f, map.colors, map.scene);
        map.scene.draw(canvas, f);
        Location current = map.location.current();
        if (current != null) {
            PointF p = f.to(new Coord(current.getLatitude(), current.getLongitude()));
            if (p.x > -24 && p.x < f.width + 24 && p.y > -24 && p.y < f.height + 24) {
                paint.setColor(0x302a7fe4);
                canvas.drawCircle(p.x, p.y, 18 * f.density, paint);
                paint.setColor(0xffffffff);
                canvas.drawCircle(p.x, p.y, 9 * f.density, paint);
                paint.setColor(0xff2671d8);
                canvas.drawCircle(p.x, p.y, 6.5f * f.density, paint);
            }
        }
        if (map.type != 0 && f.width > 140 * f.density && f.height > 64 * f.density) {
            int inset = Math.round(8 * f.density);
            float x = map.padding[0] + inset, y = f.height - map.padding[3] - inset;
            paint.setTextSize(Math.max(1, Math.round(11 * f.density)));
            paint.setColor(0xcfffffff);
            canvas.drawRoundRect(x - 4 * f.density, y - 12 * f.density,
                    x + paint.measureText("Natural Earth") + 4 * f.density,
                    y + 4 * f.density, 3 * f.density, 3 * f.density, paint);
            paint.setColor(0xff475968);
            canvas.drawText("Natural Earth", x, y, paint);
        }
        for (int i = 1; i <= 4; i++) if (visible(i, f)) control(canvas, f, i);
        map.drawn();
    }

    private boolean visible(int id, Frame f) {
        if (id <= 2) return map.ui[1] && f.availableHeight >= 110 * f.density;
        if (id == 3) return map.ui[2] && (f.camera.bearing != 0 || f.camera.tilt != 0);
        return map.ui[3] && map.location.enabled();
    }

    private float buttonX(int id, Frame f) {
        return id == 3 ? map.padding[0] + 32 * f.density : f.width - map.padding[2] - 32 * f.density;
    }

    private float buttonY(int id, Frame f) {
        return id > 2 ? map.padding[1] + 32 * f.density
                : f.height - map.padding[3] - (id == 1 ? 80 : 32) * f.density;
    }

    private int button(Frame f, float x, float y) {
        for (int i = 1; i <= 4; i++) {
            if (visible(i, f) && Math.hypot(x - buttonX(i, f), y - buttonY(i, f)) <= 23 * f.density) return i;
        }
        return 0;
    }

    private void control(Canvas canvas, Frame f, int id) {
        int saved = canvas.save();
        try {
            canvas.translate(buttonX(id, f), buttonY(id, f));
            canvas.scale(f.density, f.density);
            paint.setColor(0x22051925);
            canvas.drawCircle(0, 1.5f, 20.5f, paint);
            paint.setColor(0xfffefefe);
            canvas.drawCircle(0, 0, 20, paint);
            paint.setColor(0xff334654);
            if (id <= 2) {
                canvas.drawRoundRect(-8, -1.2f, 8, 1.2f, 1, 1, paint);
                if (id == 1) canvas.drawRoundRect(-1.2f, -8, 1.2f, 8, 1, 1, paint);
            } else if (id == 3) {
                canvas.rotate(-f.camera.bearing);
                Path needle = new Path();
                needle.moveTo(-5, 0); needle.lineTo(0, -13); needle.lineTo(5, 0); needle.close();
                paint.setColor(0xffc63543);
                canvas.drawPath(needle, paint);
                canvas.rotate(180);
                paint.setColor(0xff758492);
                canvas.drawPath(needle, paint);
            } else {
                canvas.drawCircle(0, 0, 9, paint);
                paint.setColor(0xffffffff);
                canvas.drawCircle(0, 0, 7, paint);
                paint.setColor(0xff2671d8);
                canvas.drawCircle(0, 0, 4, paint);
            }
        } finally { canvas.restoreToCount(saved); }
    }

    private void press(int id, Frame frame) {
        MapCamera now = frame.camera;
        if (id <= 2) {
            float zoom = clamp(now.zoom + (id == 1 ? 1 : -1), map.minZoom, map.maxZoom);
            map.move(frame.focus(zoom, frame.cx, frame.cy), 200, null, 2);
        } else if (id == 3) {
            map.move(new MapCamera(now.target, now.zoom, 0, 0), 200, null, 2);
        } else if (!map.events.fire(37)) {
            Location location = map.location.current();
            if (location != null) {
                Coord dot = new Coord(location.getLatitude(), location.getLongitude());
                map.move(new MapCamera(dot, Math.max(now.zoom, 15), now.tilt, now.bearing), 240, null, 2);
            }
        }
    }

    private final Runnable wheelIdle = new Runnable() {
        public void run() { map.idle(); }
    };

    @Override public boolean onGenericMotionEvent(MotionEvent event) {
        if (map.isBinderAlive() && map.ui[5] && event.getActionMasked() == MotionEvent.ACTION_SCROLL) {
            float amount = event.getAxisValue(MotionEvent.AXIS_VSCROLL);
            if (amount == 0 || !Float.isFinite(amount)) return false;
            if (!main.hasCallbacks(wheelIdle)) {
                map.stop();
                map.startMotion(1);
            }
            main.removeCallbacks(wheelIdle);
            Frame frame = map.frame();
            float zoom = clamp(frame.camera.zoom + amount, map.minZoom, map.maxZoom);
            map.update(frame.focus(zoom, event.getX(), event.getY()));
            main.postDelayed(wheelIdle, 120);
            return true;
        }
        return super.onGenericMotionEvent(event);
    }

    private final Runnable hold = new Runnable() {
        public void run() {
            if (!down || moved || button > 0) return;
            held = true;
            Frame frame = map.frame();
            dragging = map.scene.draggable(frame, startX, startY);
            if (dragging != null) map.events.fire(31, 1, dragging);
            else if (!map.scene.tap(frame, startX, startY, true)) map.events.fire(29, frame.from(startX, startY));
        }
    };

    private final Runnable single = new Runnable() {
        public void run() {
            tapTime = -1;
            map.events.fire(28, map.frame().from(tapX, tapY));
        }
    };

    void cancelGesture() {
        main.removeCallbacksAndMessages(null);
        down = false;
        tapTime = -1;
        finishDrag();
    }

    private void finishDrag() {
        MapMarker marker = dragging;
        dragging = null;
        if (marker != null && marker.isBinderAlive()) map.events.fire(31, 3, marker);
    }

    private void tap(Frame frame, float x, float y, long time) {
        if (button > 0) {
            if (button == button(frame, x, y)) press(button, frame);
            return;
        }
        Location location = map.location.current();
        if (location != null && map.events.has(107)) {
            PointF dot = frame.to(new Coord(location.getLatitude(), location.getLongitude()));
            if (Math.hypot(dot.x - x, dot.y - y) < 20 * frame.density) {
                map.events.fire(107, location);
                return;
            }
        }
        if (map.scene.tap(frame, x, y, false)) return;
        if (map.ui[5] && tapTime >= 0 && time >= tapTime && time - tapTime <= ViewConfiguration.getDoubleTapTimeout()
                && Math.hypot(tapX - x, tapY - y) < 32 * frame.density) {
            main.removeCallbacks(single);
            tapTime = -1;
            map.move(frame.focus(clamp(frame.camera.zoom + 1, map.minZoom, map.maxZoom), x, y), 200, null, 2);
            return;
        }
        if (tapTime != -1) { main.removeCallbacks(single); single.run(); }
        tapX = x; tapY = y; tapTime = time;
        if (map.ui[5]) main.postDelayed(single, ViewConfiguration.getDoubleTapTimeout());
        else single.run();
    }

    private void pinch(MotionEvent event, boolean start) {
        main.removeCallbacks(hold);
        moved = true;
        float dx = event.getX(1) - event.getX(), dy = event.getY(1) - event.getY();
        float length = Math.max(1, (float) Math.hypot(dx, dy));
        float dir = (float) Math.toDegrees(Math.atan2(dy, dx));
        float x = event.getX() + dx * .5f, y = event.getY() + dy * .5f;
        if (!start && distance > 0 && dragging == null && (map.ui[5] || map.ui[6] || map.ui[7])) {
            Frame frame = map.frame();
            MapCamera now = frame.camera;
            float zoom = now.zoom, bearing = now.bearing, tilt = now.tilt;
            float turn = (float) (360 * delta((dir - angle) / 360.0));
            boolean tiltGesture = map.ui[6] && Math.abs(y - pointerY) > 2 * Math.abs(x - pointerX)
                    && Math.abs(length - distance) < 3 * frame.density && Math.abs(turn) < 2;
            if (tiltGesture) tilt -= (y - pointerY) / (3 * frame.density);
            else {
                if (map.ui[5]) zoom += (float) (Math.log(length / distance) / Math.log(2));
                if (map.ui[7]) bearing -= turn;
            }
            MapCamera next = new MapCamera(now.target, clamp(zoom, map.minZoom, map.maxZoom), tilt, bearing);
            boolean pan = map.ui[4] && map.ui[20] && !tiltGesture;
            Frame changed = new Frame(next, frame.width, frame.height, frame.density, map.padding);
            Coord old = frame.from(pointerX, pointerY), current = changed.from(pan ? x : pointerX, pan ? y : pointerY);
            Coord target = Coord.project(now.target.u + delta(old.u - current.u), now.target.v + old.v - current.v);
            map.startMotion(1);
            map.update(new MapCamera(target, next.zoom, next.tilt, next.bearing));
        }
        distance = length;
        angle = dir;
        pointerX = x;
        pointerY = y;
    }

    @Override public boolean onTouchEvent(MotionEvent event) {
        if (!map.isBinderAlive() || !isEnabled()) return false;
        float x = event.getX(), y = event.getY();
        switch (event.getActionMasked()) {
            case MotionEvent.ACTION_DOWN:
                main.removeCallbacks(wheelIdle);
                map.stop();
                down = true;
                held = moved = false;
                startX = lastX = x;
                startY = lastY = y;
                button = button(map.frame(), x, y);
                main.postDelayed(hold, ViewConfiguration.getLongPressTimeout());
                break;
            case MotionEvent.ACTION_POINTER_DOWN:
                if (event.getPointerCount() >= 2) pinch(event, true);
                break;
            case MotionEvent.ACTION_POINTER_UP:
                int remaining = event.getActionIndex() == 0 ? 1 : 0;
                if (remaining < event.getPointerCount()) {
                    lastX = event.getX(remaining);
                    lastY = event.getY(remaining);
                }
                distance = 0;
                break;
            case MotionEvent.ACTION_MOVE:
                if (!down) return false;
                if (event.getPointerCount() >= 2) { pinch(event, false); break; }
                if (!moved && Math.hypot(x - startX, y - startY) > 5 * density()) {
                    moved = true;
                    main.removeCallbacks(hold);
                }
                if (!moved) break;
                if (dragging != null && dragging.isBinderAlive()) {
                    dragging.position = map.frame().from(x, y);
                    map.events.fire(31, 2, dragging);
                    invalidate();
                } else if (button == 0 && map.ui[4] && !held) {
                    map.startMotion(1);
                    map.update(map.frame().scroll(lastX - x, lastY - y));
                }
                lastX = x; lastY = y;
                break;
            case MotionEvent.ACTION_UP:
                if (!down) return false;
                down = false;
                main.removeCallbacks(hold);
                finishDrag();
                if (moved) map.idle();
                else if (!held) tap(map.frame(), x, y, event.getEventTime());
                break;
            case MotionEvent.ACTION_CANCEL:
                cancelGesture();
                map.idle();
                break;
            default: return false;
        }
        return true;
    }
}
