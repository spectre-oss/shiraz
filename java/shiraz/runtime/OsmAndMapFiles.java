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
                // Include readers first opened while the background reload ran.
                for (Object reader : entry.readers.toArray()) {
                    if (reader == null) continue;
                    for (Field field : reader.getClass().getDeclaredFields()) {
                        if (Modifier.isStatic(field.getModifiers()) || field.getType() != RandomAccessFile.class) continue;
                        RandomAccessFile file = (RandomAccessFile) read(field, reader);
                        if (file != null && file.getClass() == RandomAccessFile.class && file.getFD().valid())
                            watch(reader, file);
                    }
                }
            }
        } catch (ReflectiveOperationException | IOException | LinkageError | RuntimeException failure) {
            Log.w(TAG, "Unable to track displaced map files", failure);
        } finally {
            previous.clear();
        }
    }

    // SystemCleaner is built with the Java 9 API overlay. The framework
    // itself targets Java 8. Hold just the file until its reader is gone.
    private static void watch(Object reader, final RandomAccessFile file) throws ReflectiveOperationException {
        Object cleaner = Class.forName("android.system.SystemCleaner").getMethod("cleaner").invoke(null);
        Method register = cleaner.getClass().getMethod("register", Object.class, Runnable.class);
        register.invoke(cleaner, reader, new Runnable() {
            @Override public void run() {
                try { file.close(); }
                catch (IOException failure) { Log.w(TAG, "Could not close retired map file", failure); }
            }
        });
    }
}
