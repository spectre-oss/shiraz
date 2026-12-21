// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.PointF;
import android.graphics.RectF;
import android.os.Parcel;
import android.os.RemoteException;
import android.graphics.Typeface;
import android.text.TextPaint;
import android.text.TextUtils;
import android.view.View;
import static shiraz.runtime.gms.MapCamera.*;
import static shiraz.runtime.gms.MapsCreator.Icon;

final class MapMarker extends MapOverlay {
    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG | Paint.FILTER_BITMAP_FLAG);
    final RectF box = new RectF();
    Coord position;
    boolean draggable;
    private Icon icon;
    private float u, v, infoU, infoV, alpha, rotation;
    private boolean flat, framed;
    private String title, snippet;
    private View custom;
    private Caption caption;

    MapMarker(MapScene scene, SafeParcel p) throws RemoteException {
        super(scene, "Marker", "m", 30);
        position = Coord.read(p.object(2));
        title = p.string(3);
        snippet = p.string(4);
        icon = Icon.read(p.binder(5));
        u = unit(p.decimal(6, .5f)); v = unit(p.decimal(7, 1));
        draggable = p.flag(8, false);
        visible = p.flag(9, true);
        flat = p.flag(10, false);
        rotation = (float) wrap(finite(p.decimal(11, 0)), 360);
        infoU = unit(p.decimal(12, .5f)); infoV = unit(p.decimal(13, 0));
        alpha = unit(p.decimal(14, 1));
        z = finite(p.decimal(15, 0));
        clickable = true;
    }

    private static float unit(float value) { return clamp(value, 0, 1); }
    private Bitmap image() { return icon == null ? null : icon.image; }
    private float width(Frame f) { return image() == null ? 28 * f.density : image().getWidth(); }
    private float height(Frame f) { return image() == null ? 38 * f.density : image().getHeight(); }
    private float angle(Frame f) { return rotation - (flat ? f.camera.bearing : 0); }

    @Override void draw(Canvas canvas, Frame f) {
        PointF p = f.to(position);
        float w = width(f), h = height(f), max = w + h;
        if (p.x < -max || p.y < -max || p.x > f.width + max || p.y > f.height + max || alpha == 0) return;
        int saved = canvas.save();
        try {
            canvas.translate(p.x, p.y);
            canvas.rotate(angle(f));
            canvas.translate(-u * w, -v * h);
            paint.setColor(Color.WHITE);
            paint.setAlpha(Math.round(alpha * 255));
            if (image() != null) {
                if (!image().isRecycled()) canvas.drawBitmap(image(), null, new RectF(0, 0, w, h), paint);
            } else {
                canvas.scale(f.density, f.density);
                Path pin = new Path();
                pin.moveTo(14, 38);
                pin.cubicTo(12, 31, 1, 23, 1, 14);
                pin.cubicTo(1, -3.2f, 27, -3.2f, 27, 14);
                pin.cubicTo(27, 23, 16, 31, 14, 38);
                pin.close();
                int rgb = icon == null ? 0xffce3440 : Color.HSVToColor(new float[]{icon.hue, .8f, .9f});
                paint.setColor(rgb);
                paint.setAlpha(Math.round(alpha * 255));
                canvas.drawPath(pin, paint);
                paint.setColor(Color.WHITE);
                paint.setAlpha(Math.round(alpha * 255));
                canvas.drawCircle(14, 14, 5, paint);
            }
        } finally { canvas.restoreToCount(saved); }
    }

    @Override boolean hit(Frame f, float x, float y) {
        PointF p = f.to(position);
        double angle = Math.toRadians(angle(f));
        double dx = (x - p.x) * Math.cos(angle) + (y - p.y) * Math.sin(angle);
        double dy = (y - p.y) * Math.cos(angle) - (x - p.x) * Math.sin(angle);
        float pad = 5 * f.density;
        return dx >= -u * width(f) - pad && dx <= (1 - u) * width(f) + pad
                && dy >= -v * height(f) - pad && dy <= (1 - v) * height(f) + pad;
    }

    void refreshInfo() {
        hideInfo();
        custom = scene.map.events.info(this, 1);
        framed = custom == null;
        if (framed) custom = scene.map.events.info(this, 2);
        if (custom == null && title == null && snippet == null && scene.info == this) scene.info = null;
    }

    void hideInfo() { custom = null; caption = null; box.setEmpty(); }

    private static TextPaint label(boolean heading) {
        TextPaint text = new TextPaint(Paint.ANTI_ALIAS_FLAG | Paint.SUBPIXEL_TEXT_FLAG);
        if (heading) text.setTypeface(Typeface.create("sans-serif-medium", Typeface.NORMAL));
        text.setColor(heading ? 0xff172332 : 0xff425265);
        return text;
    }

    private static String line(String value, TextPaint text, float size, float width) {
        if (value == null || value.isEmpty()) return "";
        text.setTextSize(Math.max(1, size));
        // Bound work for app-provided titles before computing cluster boundaries.
        // Keep a surrogate pair together at the prefix limit.
        boolean longer = value.length() > 4096;
        if (longer) value = value.substring(0, Character.isHighSurrogate(value.charAt(4095)) ? 4095 : 4096);
        boolean latin = true;
        for (int i = 0; i < value.length(); i++) {
            if (value.charAt(i) > 0x024f) { latin = false; break; }
        }
        // Separate discretionary Latin joins at small UI sizes. Preserve shaping
        // and spacing for script runs that need contextual glyphs.
        text.setFontFeatureSettings(latin ? "liga=0" : null);
        text.setLetterSpacing(latin ? .012f : 0);
        return TextUtils.shirazEllipsize(value, text, width, TextUtils.TruncateAt.END, longer);
    }

    // Panning changes the origin but not the shaping, baselines or line widths.
    // Cache these only for the open info window, never for every marker on a map.
    private final class Caption {
        final TextPaint heading = label(true), detail = label(false);
        final String first, second;
        final int width, height, titleY, detailY;
        final float limit, dp, sp;

        Caption(float limit, float dp, float sp) {
            this.limit = limit;
            this.dp = dp;
            this.sp = sp;
            first = line(title, heading, Math.round(16 * sp), limit);
            second = line(snippet, detail, Math.round(14 * sp), limit);
            width = (int) Math.ceil(Math.max(heading.measureText(first), detail.measureText(second)));
            Paint.FontMetricsInt a = heading.getFontMetricsInt(), b = detail.getFontMetricsInt();
            titleY = first.isEmpty() ? 0 : -a.ascent;
            int row = first.isEmpty() ? 0 : titleY + a.descent;
            detailY = Math.round(row + (first.isEmpty() ? 0 : 3 * dp)) - b.ascent;
            height = second.isEmpty() ? row : detailY + b.descent;
        }

        void draw(Canvas canvas) {
            if (!first.isEmpty()) canvas.drawText(first, 0, titleY, heading);
            if (!second.isEmpty()) canvas.drawText(second, 0, detailY, detail);
        }
    }

    void drawInfo(Canvas canvas, Frame f) {
        PointF p = f.to(position);
        float dp = f.density;
        float pinX = p.x + (infoU - u) * width(f), pinY = p.y + (infoV - v) * height(f);
        float pinBottom = p.y + (1 - v) * height(f);
        if (pinX < 0 || pinX > f.width || pinBottom < 0 || pinY > f.height) { box.setEmpty(); return; }
        float w, h, pad = framed ? Math.round(12 * dp) : 0;
        if (custom == null) {
            float sp = scene.map.owner.getResources().getDisplayMetrics().scaledDensity;
            if (!(sp > 0) || !Float.isFinite(sp)) sp = dp;
            float limit = Math.max(0, f.width - 2 * pad);
            if (caption == null || caption.dp != dp || caption.sp != sp || caption.limit != limit) {
                caption = new Caption(limit, dp, sp);
            }
            w = caption.width;
            h = caption.height;
        } else {
            custom.measure(View.MeasureSpec.makeMeasureSpec(f.width, View.MeasureSpec.AT_MOST),
                    View.MeasureSpec.makeMeasureSpec(f.height, View.MeasureSpec.AT_MOST));
            w = custom.getMeasuredWidth();
            h = custom.getMeasuredHeight();
            custom.layout(0, 0, (int) w, (int) h);
        }
        w = Math.min(f.width, w + 2 * pad);
        float left = Math.round(Math.max(0, Math.min(pinX - w / 2, f.width - w)));
        float height = h + 2 * pad;
        float bottom = Math.round(pinY - 5 * dp);
        // A wheel zoom can leave the pin near the top edge of the viewport.
        // Use the space below the marker when the usual position would clip.
        if (bottom < height) {
            float below = Math.round(pinBottom + 5 * dp);
            bottom = f.height - below >= height ? below + height : height;
        }
        box.set(left, bottom - height, left + w, bottom);
        int saved = canvas.save();
        try {
            if (framed) {
                paint.setColor(0x30192432);
                canvas.drawRoundRect(left, box.top + 2 * dp, box.right, bottom + 2 * dp, 9 * dp, 9 * dp, paint);
                paint.setColor(Color.WHITE);
                canvas.drawRoundRect(box, 9 * dp, 9 * dp, paint);
            }
            canvas.clipRect(box);
            canvas.translate(left + pad, box.top + pad);
            if (custom != null) custom.draw(canvas);
            else caption.draw(canvas);
        } finally { canvas.restoreToCount(saved); }
    }

    @Override boolean handle(int code, Parcel data, Parcel out) throws RemoteException {
        switch (code) {
            case 3: position = Coord.read(SafeParcel.required(data)); break;
            case 4: position.typed(out); return true;
            case 5: title = data.readString(); caption = null; break;
            case 6: out.writeString(title); return true;
            case 7: snippet = data.readString(); caption = null; break;
            case 8: out.writeString(snippet); return true;
            case 9: draggable = data.readInt() != 0; break;
            case 10: bool(out, draggable); return true;
            case 11: if (visible) scene.info(this); return true;
            case 12: if (scene.info == this) scene.info(null); return true;
            case 13: bool(out, scene.info == this); return true;
            case 14: show(data.readInt() != 0); return true;
            case 15: bool(out, visible); return true;
            case 18: icon = Icon.read(data.readStrongBinder()); break;
            case 19: u = unit(data.readFloat()); v = unit(data.readFloat()); break;
            case 20: flat = data.readInt() != 0; break;
            case 21: bool(out, flat); return true;
            case 22: rotation = (float) wrap(finite(data.readFloat()), 360); break;
            case 23: out.writeFloat(rotation); return true;
            case 24: infoU = unit(data.readFloat()); infoV = unit(data.readFloat()); break;
            case 25: alpha = unit(data.readFloat()); break;
            case 26: out.writeFloat(alpha); return true;
            case 27: zIndex(data.readFloat()); return true;
            case 28: out.writeFloat(z); return true;
            case 29: tag = data.readStrongBinder(); return true;
            case 30: out.writeStrongBinder(tag); return true;
            default: return identity(code, 16, data, out);
        }
        invalidate();
        return true;
    }
}
