// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.database.MatrixCursor;
import android.net.Uri;
import java.util.List;

/** Only statically linked entries from the host catalog may be instantiated. */
final class ModuleSpec {
    final String name;
    final int version;
    private final String[] entries;
    private final Class<?>[] classes;

    ModuleSpec(String name, int version, String[] entries, Class<?>[] classes) {
        this.name = name;
        this.version = version;
        this.entries = entries;
        this.classes = classes;
    }

    static ModuleSpec find(String name) {
        for (ModuleSpec spec : ServiceCatalog.MODULES) if (spec.name.equals(name)) return spec;
        return null;
    }

    Class<?> entry(String name) throws ClassNotFoundException {
        for (int i = 0; i < entries.length; i++) if (entries[i].equals(name)) return classes[i];
        throw new ClassNotFoundException(name);
    }

    static MatrixCursor versions(String name) {
        MatrixCursor cursor = new MatrixCursor(new String[]{"version", "moduleId", "modulePath",
                "loaderVersion", "disableStandaloneDynamiteLoader"}, 1);
        ModuleSpec spec = find(name);
        // No APK or code path. Direct clients should use the embedded loader.
        if (name != null && name.length() <= 256) {
            cursor.addRow(new Object[]{spec == null ? 0 : spec.version, name, null, DynamiteLoader.VERSION, 1});
        }
        return cursor;
    }

    static MatrixCursor query(Uri uri) {
        List<String> path = uri.getPathSegments();
        if (path.size() == 2 && ("api".equals(path.get(0)) || "api_force_staging".equals(path.get(0)))) {
            return versions(path.get(1));
        }
        return versions(null);
    }
}
