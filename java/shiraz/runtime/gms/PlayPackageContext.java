// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Context;
import android.content.SharedPreferences;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageManager;
import android.content.res.Resources;
import java.io.File;

/** Metadata and classes for one built-in module. No package APK, disk storage or permissions. */
final class PlayPackageContext extends Context {
    private final PackageManager manager;
    private final ClassLoader loader;
    private Resources.Theme theme;

    PlayPackageContext(Context caller, final boolean includeCode, final ModuleSpec module) {
        this.manager = caller.getPackageManager();
        this.loader = new ClassLoader(PlayPackageContext.class.getClassLoader()) {
            @Override public Class<?> loadClass(String name) throws ClassNotFoundException {
                if (name.startsWith("java.") || name.startsWith("android.")) return super.loadClass(name);
                if (includeCode) {
                    if (module != null) return module.entry(name);
                    if (DynamiteLoader.ENTRY.equals(name)) return DynamiteLoader.class;
                    // Older Maps clients predate the embedded module loader.
                    if (MapsCreator.ENTRY.equals(name)) return MapsCreator.class;
                }
                throw new ClassNotFoundException(name);
            }
        };
    }

    @Override public ClassLoader getClassLoader() { return loader; }
    @Override public String getPackageName() { return PlayServices.PACKAGE; }
    @Override public Context getApplicationContext() { return this; }
    @Override public PackageManager getPackageManager() { return manager; }
    @Override public ApplicationInfo getApplicationInfo() { return PlayServices.application(PackageManager.GET_META_DATA); }
    @Override public boolean isRestricted() { return true; }
    @Override public Object getSystemService(String name) { return null; }
    @Override public Resources getResources() { return Resources.getSystem(); }
    @Override public synchronized Resources.Theme getTheme() {
        if (theme == null) theme = getResources().newTheme();
        return theme;
    }
    @Override public void setTheme(int id) { getTheme().applyStyle(id, true); }

    private static SecurityException denied() { return new SecurityException("Play services has no shared storage"); }

    @Override public SharedPreferences getSharedPreferences(String name, int mode) { throw denied(); }
    @Override public File getDatabasePath(String name) { throw denied(); }
    @Override public String[] databaseList() { return new String[0]; }
    @Override public String[] fileList() { return new String[0]; }
    @Override public File getFilesDir() { throw denied(); }
    @Override public File getCacheDir() { throw denied(); }
    @Override public File getDataDir() { throw denied(); }
    @Override public File getCodeCacheDir() { throw denied(); }
    @Override public File getNoBackupFilesDir() { throw denied(); }
    @Override public File getDir(String name, int mode) { throw denied(); }
    @Override public File getExternalFilesDir(String type) { return null; }
    @Override public File getExternalCacheDir() { return null; }
    @Override public File getObbDir() { return null; }
    @Override public File[] getExternalMediaDirs() { return new File[0]; }
}
