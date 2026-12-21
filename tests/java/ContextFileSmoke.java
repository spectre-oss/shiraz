// SPDX-License-Identifier: GPL-3.0-only
import android.content.Context;
import android.content.ContextWrapper;
import java.io.File;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import shiraz.runtime.HostStorage;

/** Check the public calls as used by an app as well as the storage helper. */
public final class ContextFileSmoke {
    private static void check(boolean value, String reason) {
        if (!value) throw new AssertionError(reason);
    }

    private static void rejected(Context app, String name) throws Exception {
        try (InputStream ignored = app.openFileInput(name)) {
            throw new AssertionError("Invalid input accepted");
        } catch (IllegalArgumentException | SecurityException expected) { }
        try (OutputStream ignored = app.openFileOutput(name, Context.MODE_PRIVATE)) {
            throw new AssertionError("Invalid output accepted");
        } catch (IllegalArgumentException | SecurityException expected) { }
        try {
            app.deleteFile(name);
            throw new AssertionError("Invalid deletion accepted");
        } catch (IllegalArgumentException | SecurityException expected) { }
    }

    public static void main(String[] args) throws Exception {
        Path root = Files.createTempDirectory(Paths.get("build"), "context-files-").toRealPath();
        HostStorage storage = new HostStorage(root.toFile(), "org.shiraz.test");
        Context app = new ContextWrapper(null) {
            @Override public File getFilesDir() { return storage.files(); }
            @Override public File getFileStreamPath(String name) { return storage.filePath(name); }
        };
        Path sentinel = root.resolve("sibling");
        Path link = app.getFilesDir().toPath().resolve("link");
        Path local = app.getFilesDir().toPath().resolve("note");
        try {
            Files.write(sentinel, new byte[]{31});
            Files.createSymbolicLink(link, sentinel);
            rejected(app, "../sibling");
            rejected(app, "link");
            rejected(app, ".");
            rejected(app, "..");
            rejected(app, "");
            check(Files.readAllBytes(sentinel)[0] == 31 && Files.isSymbolicLink(link), "changed sibling");
            for (int mode : new int[]{1, 2, 2 | Context.MODE_APPEND}) {
                try (OutputStream ignored = app.openFileOutput("note", mode)) {
                    throw new AssertionError("non-private mode accepted");
                } catch (SecurityException expected) { }
            }
            check(!Files.exists(local), "rejected output created a file");
            try (OutputStream out = app.openFileOutput("note", 0)) { out.write(42); }
            try (OutputStream out = app.openFileOutput("note", Context.MODE_APPEND)) { out.write(43); }
            try (InputStream in = app.openFileInput("note")) {
                check(in.read() == 42 && in.read() == 43 && in.read() == -1, "private append/read");
            }
            check(java.util.Arrays.equals(app.fileList(), new String[]{"note"}), "list leaked link");
            check(app.deleteFile("note") && !app.deleteFile("note"), "private deletion");
            Files.delete(link);
            Files.delete(local.getParent());
            Files.createSymbolicLink(local.getParent(), root);
            rejected(app, "sibling");
            check(Files.readAllBytes(sentinel)[0] == 31, "followed files directory link");
            Files.delete(local.getParent());
        } finally {
            Files.deleteIfExists(link);
            Files.deleteIfExists(local);
            Files.deleteIfExists(sentinel);
            Files.deleteIfExists(root.resolve("files"));
            Files.deleteIfExists(root);
        }
        System.out.println("CONTEXT_FILE_OK");
    }
}
