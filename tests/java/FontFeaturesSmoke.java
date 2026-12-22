// SPDX-License-Identifier: GPL-3.0-only
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Rect;
import java.util.Arrays;

public final class FontFeaturesSmoke {
    private static void require(boolean value, String message) {
        if (!value) throw new AssertionError(message);
    }
    private static int[] render(Paint paint) {
        return render(paint, "ffi");
    }
    private static int[] render(Paint paint, String text) {
        Bitmap bitmap = Bitmap.createBitmap(300, 100, Bitmap.Config.ARGB_8888);
        new Canvas(bitmap).drawText(text, 10, 75, paint);
        int[] pixels = new int[300 * 100];
        bitmap.getPixels(pixels, 0, 300, 0, 0, 300, 100);
        bitmap.recycle();
        return pixels;
    }
    private static boolean hasColor(int[] pixels) {
        for (int p : pixels) if ((p & 0x00ffffff) != 0) return true;
        return false;
    }
    private static void symbolFallback() {
        Paint regular = new Paint(Paint.ANTI_ALIAS_FLAG);
        regular.setTextSize(34);
        regular.setColor(0xff000000);
        Paint direct = new Paint(regular);
        direct.setTypeface(android.graphics.Typeface.createFromFile(
                ".local/share/shiraz/fonts/NotoSansSymbols2-Regular.ttf"));
        int[] mark = render(regular, "✓");
        require(Arrays.equals(mark, render(direct, "✓")), "check mark must use the bundled glyph");
        require(!Arrays.equals(mark, render(regular, "✘")), "distinct symbols must not turn into boxes");
        require(!hasColor(render(regular, "✔\ufe0e")), "text selector must retain the paint color");
        require(hasColor(render(regular, "✔\ufe0f")), "emoji selector must choose the color face");
        for (String emoji : new String[]{"😀", "👩‍💻", "🇦🇹", "👍🏽", "1\ufe0f\u20e3"}) {
            String mixed = "✓" + emoji + "✘";
            float separate = regular.measureText("✓") + regular.measureText(emoji) + regular.measureText("✘");
            require(Math.abs(regular.measureText(mixed) - separate) < .02f, "fallback advance " + emoji);
            float[] clusters = regular.shirazTextClusters(mixed);
            require(clusters.length == 15 && clusters[5] == 1 && clusters[6] == 1 + emoji.length(),
                    "keep the emoji cluster intact " + emoji);
            require(hasColor(render(regular, mixed)), "mixed symbol and color emoji " + emoji);
        }
    }
    public static void main(String[] args) {
        symbolFallback();
        Paint enabled = new Paint(Paint.ANTI_ALIAS_FLAG);
        enabled.setTypeface(android.graphics.Typeface.createFromFile(".local/share/shiraz/fonts/NotoSerif-Regular.ttf"));
        enabled.setTextSize(64);
        enabled.setFontFeatureSettings("'liga' 1, 'clig' 1");
        Paint disabled = new Paint(enabled);
        disabled.setFontFeatureSettings("'liga' 0, 'clig' 0");
        require("'liga' 1, 'clig' 1".equals(enabled.getFontFeatureSettings()), "copy must keep independent state");
        float joined = enabled.measureText("ffi"), separate = disabled.measureText("ffi");
        require(Math.abs(joined - separate) > .1f, "ligature must affect measured advance");
        require(enabled.shirazTextClusters("ffi").length < disabled.shirazTextClusters("ffi").length, "ligature cluster boundaries");
        require(!Arrays.equals(render(enabled), render(disabled)), "feature must affect Canvas pixels");
        float[] width = new float[1];
        require(disabled.breakText("ffi", true, separate + .01f, width) == 3 && Math.abs(width[0] - separate) < .01f, "breakText must use features");
        Rect a = new Rect(), b = new Rect();
        enabled.getTextBounds("ffi", 0, 3, a);
        disabled.getTextBounds("ffi", 0, 3, b);
        require(a.right != b.right || a.left != b.left, "bounds must use features");
        Paint copy = new Paint(); copy.set(disabled);
        require(Arrays.equals(render(copy), render(disabled)), "Paint.set must copy features");
        copy.reset(); require(copy.getFontFeatureSettings() == null, "reset features");
        disabled.setFontFeatureSettings(""); require(disabled.getFontFeatureSettings() == null, "empty resets features");
        disabled.setFontFeatureSettings("'liga' 1");
        require(Math.abs(disabled.measureText("ffi") - joined) < .01f, "feature change must invalidate shaping state");
        try { disabled.setFontFeatureSettings(new String(new char[4097])); throw new AssertionError("feature bound"); }
        catch (IllegalArgumentException expected) { }
        System.out.println("FONT_FEATURES_OK");
    }
}
