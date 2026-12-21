// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime;

import android.app.ActivityThread;
import android.os.AsyncTask;
import android.util.Log;
import java.io.File;
import java.io.IOException;
import java.io.RandomAccessFile;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentMap;

/**
 * An OsmAnd index reload can replace a BinaryMapReaderResource without
 * closing the extra readers opened by POI, transport or drawing work.
 * Snapshot the old holders for the duration of that reload only. A map
 * layer can still be using an individual reader after it leaves the map.
 */
public final class OsmAndMapFiles {
    private static final String TAG = "OsmAndMapFiles";
    private static volatile Class<?> indexTask;
    private final Map<Object, Entry> previous = new IdentityHashMap<>();

    private static final class Entry {
        final Map<?, ?> index;
        final String key;
        final List<?> readers;

        Entry(Map<?, ?> index, String key, List<?> readers) {
            this.index = index;
            this.key = key;
            this.readers = readers;
        }
    }

    private OsmAndMapFiles() {}

    public static OsmAndMapFiles beforeReload(AsyncTask<?, ?, ?> task) {
        String pkg = ActivityThread.currentPackageName();
        if (!"net.osmand.plus".equals(pkg) && !"net.osmand".equals(pkg)) return null;
        // A process hosts just one APK. Avoid further reflection on ordinary
        // tasks (including search and map drawing) once the type is known.
        Class<?> known = indexTask;
        if (known != null && known != task.getClass()) return null;
        Object app = ActivityThread.currentApplication();
        if (app == null) return null;
        // The release APK shrinks class and field names. Match the resource
        // manager's task type and its concurrent map of .obf reader lists.
        try {
            for (Field member : app.getClass().getDeclaredFields()) {
                if (Modifier.isStatic(member.getModifiers())
                        || !member.getType().getName().startsWith("net.osmand.plus.resources.")) continue;
                Object manager = read(member, app);
                if (manager == null) continue;
                Field[] fields = manager.getClass().getDeclaredFields();
                for (Field taskField : fields) {
                    if (Modifier.isStatic(taskField.getModifiers()) || taskField.getType() != task.getClass()) continue;
                    OsmAndMapFiles snapshot = new OsmAndMapFiles();
                    for (Field map : fields) {
                        if (Modifier.isStatic(map.getModifiers()) || !Map.class.isAssignableFrom(map.getType())) continue;
                        Object index = read(map, manager);
                        if (index instanceof ConcurrentMap) snapshot.capture((Map<?, ?>) index);
                    }
                    if (snapshot.previous.isEmpty()) continue;
                    indexTask = task.getClass();
                    return snapshot;
                }
            }
        } catch (ReflectiveOperationException | LinkageError | RuntimeException unsupported) {
            // An unrecognized APK layout must never prevent an index reload.
            Log.d(TAG, "Unrecognized index layout " + unsupported.getClass().getSimpleName());
        }
        return null;
    }

    private static Object read(Field field, Object owner) throws IllegalAccessException {
        field.setAccessible(true);
        return field.get(owner);
    }

    private void capture(Map<?, ?> index) throws IllegalAccessException {
        for (Map.Entry<?, ?> item : index.entrySet()) {
            if (!(item.getKey() instanceof String)) continue;
            String name = (String) item.getKey();
            Object value = item.getValue();
            if (!name.endsWith(".obf") || value == null || value instanceof File
                    || value instanceof String || previous.containsKey(value)) continue;
            File file = null;
            List<?> readers = null;
            for (Field field : value.getClass().getDeclaredFields()) {
                if (Modifier.isStatic(field.getModifiers())) continue;
                if (field.getType() == File.class) file = (File) read(field, value);
                if (List.class.isAssignableFrom(field.getType())) readers = (List<?>) read(field, value);
            }
            if (file != null && name.equals(file.getName()) && readers != null)
                previous.put(value, new Entry(index, name, readers));
        }
    }

    public void afterReload() {
        try {
            for (Map.Entry<Object, Entry> prior : previous.entrySet()) {
                Entry entry = prior.getValue();
                if (entry.index.get(entry.key) == prior.getKey()) continue;
                // A draw or initialization worker may still have the old
                // holder and open its reader after this method returns. A
                // plain ArrayList has no back-reference to the holder. Keep
                // just that list until nobody can add readers to it anymore.
                if (entry.readers.getClass() == java.util.ArrayList.class)
                    watch(prior.getKey(), new RetiredReaders(entry.readers));
                else
                    new RetiredReaders(entry.readers).run();
            }
        } catch (ReflectiveOperationException | LinkageError | RuntimeException failure) {
            Log.w(TAG, "Unable to track displaced map files", failure);
        } finally {
            previous.clear();
        }
    }

    private static final class RetiredReaders implements Runnable {
        private final List<?> readers;
        RetiredReaders(List<?> readers) { this.readers = readers; }

        @Override public void run() {
            for (Object reader : readers.toArray()) {
                if (reader == null) continue;
                try {
                    // A previously acquired reader may outlive its holder.
                    // Give its descriptor a separate lifetime as well.
                    for (Field field : reader.getClass().getDeclaredFields()) {
                        if (Modifier.isStatic(field.getModifiers()) || field.getType() != RandomAccessFile.class) continue;
                        final RandomAccessFile file = (RandomAccessFile) read(field, reader);
                        if (file == null || file.getClass() != RandomAccessFile.class || !file.getFD().valid()) continue;
                        watch(reader, new CloseFile(file));
                    }
                } catch (ReflectiveOperationException | IOException | LinkageError | RuntimeException failure) {
                    Log.w(TAG, "Unable to track retired map reader", failure);
                }
            }
        }
    }

    private static final class CloseFile implements Runnable {
        private final RandomAccessFile file;
        CloseFile(RandomAccessFile file) { this.file = file; }
        @Override public void run() {
            try { file.close(); }
            catch (IOException failure) { Log.w(TAG, "Could not close retired map file", failure); }
        }
    }
    // SystemCleaner is built with the Java 9 API overlay. The framework
    // itself targets Java 8. The callback must never retain its owner.
    private static void watch(Object owner, Runnable cleanup) throws ReflectiveOperationException {
        Object cleaner = Class.forName("android.system.SystemCleaner").getMethod("cleaner").invoke(null);
        Method register = cleaner.getClass().getMethod("register", Object.class, Runnable.class);
        register.invoke(cleaner, owner, cleanup);
    }
}
