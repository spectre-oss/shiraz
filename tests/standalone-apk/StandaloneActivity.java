// SPDX-License-Identifier: GPL-3.0-only
package org.shiraz.standalone;

import android.app.Activity;
import android.content.Intent;
import android.content.SharedPreferences;
import android.database.Cursor;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.net.Uri;
import android.os.Bundle;
import android.view.MotionEvent;
import android.view.View;
import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.InputStream;

/** A tap persists a counter. The next launch renders a different background. */
public final class StandaloneActivity extends Activity {
    private void checkDownloads() {
        if (System.getenv("SHIRAZ_PICK_FILE") != null || System.getenv("DBUS_SESSION_BUS_ADDRESS") != null)
            throw new AssertionError("Guest inherited desktop picker settings");
        File parent = new File(getPackageCodePath()).getParentFile();
        if (parent.list() != null) throw new AssertionError("APK directory is listable");
        String downloads = System.getenv("SHIRAZ_FIXTURE_DOWNLOADS");
        if (downloads != null) {
            if (getPackageCodePath().contains(downloads))
                throw new AssertionError("Host APK path is exposed");
            parent = new File(downloads);
            if (parent.list() != null) throw new AssertionError("Host downloads are listable");
        }
        for (String name : new String[]{"Private.txt", "Selected test.txt"}) {
            if (new File(parent, name).exists()) throw new AssertionError("Host metadata exposed");
            try (InputStream ignored = new FileInputStream(new File(parent, name))) {
                throw new AssertionError("Host file opened directly");
            } catch (IOException expected) {
                // The runtime imports a selected file through a private channel.
            }
        }
    }

    @Override protected void onActivityResult(int request, int code, Intent data) {
        checkDownloads();
        if (request == 41) {
            if (code != RESULT_CANCELED || data != null)
                throw new AssertionError("Chooser cancellation returned data");
            Intent open = new Intent(Intent.ACTION_OPEN_DOCUMENT).setType("text/plain");
            startActivityForResult(Intent.createChooser(open, "Test"), 42);
            return;
        }
        if (request != 42 || code != RESULT_OK || data == null || data.getData() == null
                || data.getFlags() != Intent.FLAG_GRANT_READ_URI_PERMISSION)
            throw new AssertionError("Expected one read-only result");
        Uri uri = data.getData();
        if (!"content".equals(uri.getScheme()) || uri.toString().contains("Downloads"))
            throw new AssertionError("Picker exposed a desktop path");
        try (Cursor metadata = getContentResolver().query(uri,
                new String[]{"_display_name", "_size", "flags"}, null, null, null)) {
            if (metadata == null || !metadata.moveToFirst() || metadata.getCount() != 1
                    || !"Selected test.txt".equals(metadata.getString(0))
                    || metadata.getLong(1) != 2 || metadata.getInt(2) != 0)
                throw new AssertionError("Wrong selected document metadata");
        }
        try (InputStream input = getContentResolver().openInputStream(uri)) {
            if (input == null || input.read() != 'o' || input.read() != 'k' || input.read() != -1)
                throw new AssertionError("Selected content changed");
        } catch (IOException error) { throw new AssertionError(error); }
        try (java.io.OutputStream ignored = getContentResolver().openOutputStream(uri)) {
            throw new AssertionError("Read-only file selection accepted a writer");
        } catch (SecurityException | IOException expected) {
            // Only the read grant is valid for this session.
        }
        System.out.println("SHIRAZ_STANDALONE_FILE_PICKER_OK");
    }

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        System.loadLibrary("shiraz-bionic-probe");
        System.out.println("SHIRAZ_STANDALONE_LIBRARY_OK");
        checkDownloads();
        LocalLocationClient.run(this);
        final SharedPreferences prefs = getSharedPreferences("smoke", MODE_PRIVATE);
        final int taps = prefs.getInt("taps", 0);
        setContentView(new View(this) {
            private final Paint paint = new Paint();
            { setFocusable(true); }

            @Override protected void onDraw(Canvas canvas) {
                if (hasFocus()) throw new AssertionError("Unexpected keyboard highlight on launch");
                canvas.drawColor(taps == 0 ? 0xff102030 : 0xff204060);
                paint.setColor(0xff881018);
                canvas.drawRect(0, 0, getWidth() / 2, getHeight() / 2, paint);
                paint.setColor(0xffffffff);
                paint.setTextSize(15);
                canvas.drawText("Shiraz", 8, 112, paint);
            }

            @Override public boolean onTouchEvent(MotionEvent event) {
                if (event.getActionMasked() == MotionEvent.ACTION_UP) {
                    if (!isInTouchMode()) throw new AssertionError("Pointer activated keyboard focus");
                    if (Math.abs(event.getX() - 32) > 1 || Math.abs(event.getY() - 40) > 1)
                        throw new AssertionError("Unexpected pointer coordinates");
                    if (!prefs.edit().putInt("taps", taps + 1).commit())
                        throw new AssertionError("Unable to persist tap");
                    System.out.println("SHIRAZ_STANDALONE_TAPS=" + (taps + 1));
                }
                return true;
            }
        });
        if (taps == 1) {
            startActivityForResult(new Intent(Intent.ACTION_GET_CONTENT).setType("*/*"), 41);
        }
    }
}
