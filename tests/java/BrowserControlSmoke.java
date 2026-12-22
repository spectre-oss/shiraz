// SPDX-License-Identifier: GPL-3.0-only
import android.content.Context;
import android.content.ContextWrapper;
import android.content.res.Resources;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.drawable.ColorDrawable;
import android.view.View;
import android.view.ViewTreeObserver;
import android.widget.TextView;

/** Check browser control reuse and the cases which require the normal traversal. */
final class BrowserControlSmoke {
    private static void check(boolean value, String reason) {
        if (!value) throw new AssertionError(reason);
    }

    private static final class Background extends ColorDrawable {
        int draws;
        Background() { super(Color.BLUE); }
        @Override public void draw(Canvas canvas) {
            draws++;
            super.draw(canvas);
        }
    }

    private static Bitmap draw(TextView view, int width) {
        view.measure(View.MeasureSpec.makeMeasureSpec(width, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(48, View.MeasureSpec.EXACTLY));
        view.layout(0, 0, width, 48);
        Bitmap bitmap = Bitmap.createBitmap(width, 48, Bitmap.Config.ARGB_8888);
        view.shirazDrawWithAlpha(new Canvas(bitmap));
        return bitmap;
    }

    private static void exercise(Context context) {
        ViewTreeObserver window = ViewTreeObserver.shirazCreateWindowObserver();
        TextView label = new TextView(context);
        Background background = new Background();
        label.setClickable(true);
        label.setText("7");
        label.setTextColor(Color.WHITE);
        label.setBackground(background);
        label.shirazAttachTree(window);
        Bitmap first = draw(label, 80);
        Bitmap second = draw(label, 80);
        check(background.draws == 1, "unchanged label redrawn");
        for (int y = 0; y < 48; y++) for (int x = 0; x < 80; x++) {
            check(first.getPixel(x, y) == second.getPixel(x, y), "cached label changed");
        }
        background.setColor(Color.GREEN);
        check(draw(label, 80).getPixel(79, 47) == Color.GREEN, "drawable invalidation");
        label.setText("8");
        draw(label, 80);
        check(background.draws == 3, "text invalidation");
        draw(label, 108);
        check(background.draws == 4, "resize");
        label.setPressed(true);
        draw(label, 108);
        draw(label, 108);
        check(background.draws == 6, "pressed state retained");
        label.setPressed(false);
        label.setHasTransientState(true);
        draw(label, 108);
        draw(label, 108);
        check(background.draws == 8, "transient animation retained");
        label.setHasTransientState(false);
        label.setFocusableInTouchMode(true);
        check(label.requestFocus(), "focus");
        draw(label, 108);
        draw(label, 108);
        check(background.draws == 10, "focused state retained");
        label.clearFocus();
        label.setText("8", TextView.BufferType.EDITABLE);
        draw(label, 108);
        draw(label, 108);
        check(background.draws == 12, "editable label retained");
        label.setText("9", TextView.BufferType.NORMAL);
        draw(label, 80);
        label.setClickable(false);
        background.setColor(Color.RED);
        draw(label, 80);
        label.setClickable(true);
        check(draw(label, 80).getPixel(79, 47) == Color.RED, "stale layer after clickable toggle");
        label.shirazDetachTree();

        int[] calls = {0};
        TextView custom = new TextView(context) {
            @Override protected void onDraw(Canvas canvas) { calls[0]++; }
        };
        custom.setClickable(true);
        custom.shirazAttachTree(window);
        draw(custom, 80);
        draw(custom, 80);
        check(calls[0] == 2, "custom draw skipped");
        custom.shirazDetachTree();
        window.shirazKill();
    }

    public static void main(String[] args) {
        android.os.Looper.prepareMainLooper();
        try {
            exercise(new ContextWrapper(null) {
                @Override public Resources.Theme getTheme() { return null; }
                @Override public Resources getResources() { return Resources.getSystem(); }
            });
            System.out.println("BROWSER_CONTROL_LAYERS_OK");
        } finally {
            android.os.Looper.shirazShutdownMain();
        }
    }
}
