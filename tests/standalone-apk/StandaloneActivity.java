// SPDX-License-Identifier: GPL-3.0-only
package org.shiraz.standalone;

import android.app.Activity;
import android.content.SharedPreferences;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.os.Bundle;
import android.view.MotionEvent;
import android.view.View;

/** A tap persists a counter. The next launch renders a different background. */
public final class StandaloneActivity extends Activity {
    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        System.loadLibrary("shiraz-bionic-probe");
        System.out.println("SHIRAZ_STANDALONE_LIBRARY_OK");
        final SharedPreferences prefs = getSharedPreferences("smoke", MODE_PRIVATE);
        final int taps = prefs.getInt("taps", 0);
        setContentView(new View(this) {
            private final Paint paint = new Paint();

            @Override protected void onDraw(Canvas canvas) {
                canvas.drawColor(taps == 0 ? 0xff102030 : 0xff204060);
                paint.setColor(0xff881018);
                canvas.drawRect(0, 0, getWidth() / 2, getHeight() / 2, paint);
                paint.setColor(0xffffffff);
                paint.setTextSize(15);
                canvas.drawText("Shiraz", 8, 112, paint);
            }

            @Override public boolean onTouchEvent(MotionEvent event) {
                if (event.getActionMasked() == MotionEvent.ACTION_UP) {
                    if (Math.abs(event.getX() - 32) > 1 || Math.abs(event.getY() - 40) > 1)
                        throw new AssertionError("Unexpected pointer coordinates");
                    if (!prefs.edit().putInt("taps", taps + 1).commit())
                        throw new AssertionError("Unable to persist tap");
                    System.out.println("SHIRAZ_STANDALONE_TAPS=" + (taps + 1));
                }
                return true;
            }
        });
    }
}
