// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime;

import android.app.Activity;
import android.content.Intent;
import android.net.Uri;
import android.os.Handler;
import android.os.Looper;
import android.os.ParcelFileDescriptor;
import java.io.DataInputStream;
import java.io.DataOutputStream;
import java.io.File;
import java.io.IOException;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.StandardOpenOption;
import java.util.ArrayList;

/** Receives a single read-only copy from the Linux launcher after desktop approval. */
public final class DesktopFilePicker {
    private static final long MAX_BYTES = 512L * 1024 * 1024;
    private static final ArrayList<File> imports = new ArrayList<File>();
    private static DesktopFilePicker pending;
    private static boolean closed;
    private final int requestCode;
    private final HostDocuments documents;
    private Activity owner;
    interface CameraSelection { void selected(int[] image, boolean failed); }
    private CameraSelection camera;
    private int[] image;
    private boolean invalidImage;

    private DesktopFilePicker(Activity activity, int request) {
        owner = activity;
        requestCode = request;
        documents = HostDocuments.forContext(activity);
    }

    public static boolean available() {
        return System.getenv("SHIRAZ_PICKER_FD") != null;
    }

    public static void launch(Activity activity, Intent intent, int requestCode) {
        start(activity, requestCode, HostContentPicker.unwrap(intent).getType(), null);
    }

    static void chooseImage(Activity activity, CameraSelection callback) {
        start(activity, -1, "image/*", callback);
    }

    private static void start(Activity activity, int requestCode, final String type, CameraSelection camera) {
        DialogOverlay.requireMain();
        final Handler main = new Handler(Looper.getMainLooper());
        final DesktopFilePicker picker = new DesktopFilePicker(activity, requestCode);
        picker.camera = camera;
        if (closed || pending != null) {
            main.post(new Runnable() {
                public void run() { picker.deliver(null); }
            });
            return;
        }
        pending = picker;
        Thread worker = new Thread(new Runnable() {
            public void run() {
                Uri result = null;
                boolean failed = false;
                try {
                    result = picker.request(type);
                } catch (IOException | RuntimeException error) {
                    // A partial response cannot be reused for a later request.
                    failed = true;
                    android.util.Log.w("ShirazDocuments", "Desktop selection unavailable");
                }
                final Uri selected = result;
                final boolean disconnected = failed;
                main.post(new Runnable() {
                    public void run() {
                        if (pending != picker) return;
                        pending = null;
                        closed = disconnected;
                        picker.deliver(selected);
                    }
                });
            }
        }, "Shiraz desktop file picker");
        worker.setDaemon(true);
        worker.start();
    }

    static void recreated(Activity oldActivity, Activity replacement) {
        if (pending != null && pending.owner == oldActivity) pending.owner = replacement;
    }

    private void deliver(Uri uri) {
        if (owner.isDestroyed() || owner.isFinishing()) return;
        if (camera != null) {
            camera.selected(image, invalidImage || closed);
            return;
        }
        Intent data = uri == null ? null : new Intent().setData(uri)
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        owner.onActivityResult(requestCode, uri == null ? Activity.RESULT_CANCELED : Activity.RESULT_OK,
                data, null);
    }

    private Uri request(String type) throws IOException {
        int fd = Integer.parseInt(System.getenv("SHIRAZ_PICKER_FD"));
        if (fd < 3) throw new IOException("Invalid desktop picker channel");
        if (type == null || type.length() > 255 || !type.matches("[a-zA-Z0-9][a-zA-Z0-9!#$&^_.+-]*/([*]|[a-zA-Z0-9][a-zA-Z0-9!#$&^_.+-]*)"))
            type = "*/*";
        byte[] mime = type.getBytes(StandardCharsets.US_ASCII);
        // Keep the original descriptor for subsequent chooser requests.
        try (DataInputStream input = new DataInputStream(
                    new ParcelFileDescriptor.AutoCloseInputStream(ParcelFileDescriptor.fromFd(fd)));
             DataOutputStream output = new DataOutputStream(
                    new ParcelFileDescriptor.AutoCloseOutputStream(ParcelFileDescriptor.fromFd(fd)))) {
            output.writeInt(mime.length);
            output.write(mime);
            output.flush();
            return receive(input);
        }
    }

    private Uri receive(DataInputStream input) throws IOException {
        int length = input.readInt();
        if (length == 0) return null;
        if (length < 0 || length > 255) throw new IOException("Invalid selection name length");
        byte[] bytes = new byte[length];
        input.readFully(bytes);
        String name = new String(bytes, StandardCharsets.UTF_8);
        if (name.equals(".") || name.equals("..") || name.indexOf('/') >= 0 || name.indexOf(0) >= 0)
            throw new IOException("Invalid selection name");
        long remaining = input.readLong();
        if (remaining < 0 || remaining > MAX_BYTES) throw new IOException("Invalid selection size");
        if (camera != null) {
            // A still camera needs only the rendered pixels, never a document
            // grant, private storage copy, directory listing or EXIF metadata.
            if (remaining > 16L * 1024 * 1024) {
                byte[] chunk = new byte[65536];
                while (remaining > 0) {
                    int count = (int) Math.min(chunk.length, remaining);
                    input.readFully(chunk, 0, count);
                    remaining -= count;
                }
            } else {
                byte[] encoded = new byte[(int) remaining];
                input.readFully(encoded);
                try { image = CameraInput.decode(encoded); }
                catch (RuntimeException unsupported) { image = null; }
            }
            invalidImage = image == null;
            return null;
        }
        File folder = Files.createTempDirectory(documents.volume().toPath(), ".picked-").toFile();
        File file = new File(folder, name);
        boolean granted = false;
        try {
            try (OutputStream out = Files.newOutputStream(file.toPath(), StandardOpenOption.CREATE_NEW,
                    StandardOpenOption.WRITE)) {
                byte[] buffer = new byte[65536];
                while (remaining > 0) {
                    int count = (int)Math.min(buffer.length, remaining);
                    input.readFully(buffer, 0, count);
                    out.write(buffer, 0, count);
                    remaining -= count;
                }
            }
            synchronized (imports) {
                if (closed) return null;
                Uri uri = documents.selectFile(file);
                imports.add(file);
                granted = true;
                return uri;
            }
        } finally {
            if (!granted) {
                file.delete();
                folder.delete();
            }
        }
    }

    static void shutdown() {
        pending = null;
        synchronized (imports) {
            closed = true;
            for (File file : imports) {
                file.delete();
                file.getParentFile().delete();
            }
            imports.clear();
        }
    }
}
