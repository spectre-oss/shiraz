// SPDX-License-Identifier: GPL-3.0-only
package org.shiraz.browserfixture;

import android.app.Activity;
import android.os.Bundle;
import android.view.KeyEvent;
import android.view.View;

public final class TapActivity extends Activity {
    private View square;

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        square = new View(this);
        square.setBackgroundColor(0xff1364ab);
        square.setOnClickListener(new View.OnClickListener() {
            public void onClick(View v) {
                v.setBackgroundColor(0xff29bd5c);
                System.out.println("BROWSER_TAPPED");
            }
        });
        setContentView(square);
        // This exercises ART's implicit null checks after SDL starts. Construct
        // a connection object only. No DNS lookup or connection is performed.
        try {
            if (new java.net.URL("https://example.invalid/").openConnection() == null) {
                throw new AssertionError("Missing URL connection");
            }
        } catch (java.io.IOException failure) {
            throw new AssertionError(failure);
        }
        System.out.println("BROWSER_CREATED");
    }

    @Override public boolean onKeyDown(int code, KeyEvent event) {
        if (code != KeyEvent.KEYCODE_DPAD_RIGHT) return super.onKeyDown(code, event);
        square.setBackgroundColor(0xffeb8642);
        return true;
    }
}
