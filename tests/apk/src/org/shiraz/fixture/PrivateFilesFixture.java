// SPDX-License-Identifier: GPL-3.0-only
package org.shiraz.fixture;

import android.content.Context;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.file.Files;

/** Run from an actual APK with disposable host canaries supplied by the test. */
final class PrivateFilesFixture {
    static void check(Context context) {
        String paths = System.getenv("SHIRAZ_FIXTURE_PRIVATE_FILES");
        if (paths == null) return;
        try {
            if (System.getenv("PRIVATE_FILES_HOST_MARKER") != null
                    || System.getenv("SHIRAZ_PICK_FILE") != null
                    || System.getenv("DBUS_SESSION_BUS_ADDRESS") != null)
                throw new AssertionError("Unexpected host environment");
            File own = new File(context.getFilesDir(), "files-check");
            try (FileOutputStream stream = new FileOutputStream(own)) { stream.write(73); }
            try (FileInputStream stream = new FileInputStream(own)) {
                if (stream.read() != 73) throw new AssertionError("Private file unreadable");
            }
            if (!own.delete()) throw new AssertionError("Private file not removable");
            int checked = 0;
            for (String value : paths.split(File.pathSeparator)) {
                File outside = new File(value);
                if (!outside.isAbsolute() || !outside.getName().startsWith("shiraz-canary-"))
                    throw new AssertionError("Expected a disposable canary");
                if (outside.exists()) throw new AssertionError("Host file visible");
                String[] visible = outside.getParentFile().list();
                if (visible != null) {
                    for (String name : visible) if (name.equals(outside.getName()))
                        throw new AssertionError("Host directory entry visible");
                }
                denied(outside);
                File link = new File(context.getCacheDir(), "files-link");
                Files.deleteIfExists(link.toPath());
                Files.createSymbolicLink(link.toPath(), outside.toPath());
                try { denied(link); }
                finally { Files.delete(link.toPath()); }
                checked++;
            }
            System.out.println("SHIRAZ_FIXTURE_PRIVATE_FILES_OK denied=" + checked);
        } catch (IOException e) { throw new AssertionError(e); }
    }

    private static void denied(File path) {
        try (FileInputStream ignored = new FileInputStream(path)) {
            throw new AssertionError("Unexpected read access");
        } catch (IOException expected) { }
        try (FileOutputStream ignored = new FileOutputStream(path, true)) {
            throw new AssertionError("Unexpected write access");
        } catch (IOException expected) { }
    }
}
