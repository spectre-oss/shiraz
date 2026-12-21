// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.content.Intent;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.Bundle;

/** Service lookup and read-only empty configuration sources. No remote module loading. */
final class ServiceProvider extends ContentProvider {
    static final String[] AUTHORITIES = ServiceCatalog.AUTHORITIES;
    private static final String CHIMERA = "com.google.android.gms.chimera";
    private final String authority;

    static int index(String name) {
        for (int i = 0; i < AUTHORITIES.length; i++) if (AUTHORITIES[i].equals(name)) return i;
        return -1;
    }

    ServiceProvider(Context context, String authority) {
        this.authority = authority;
        // Do not register a global authority or retain an app context after its session.
        attachInfo(context, null);
    }

    @Override public boolean onCreate() { return true; }

    @Override public Bundle call(String method, String argument, Bundle extras) {
        if (!CHIMERA.equals(authority) || !"serviceIntentCall".equals(method) || extras == null) return null;
        String action = extras.getString("serviceActionBundleKey");
        if (action == null || action.length() > 512) return null;
        Intent intent = new Intent(action).setPackage(PlayServices.PACKAGE);
        ServiceSpec spec = ServiceSpec.resolve(intent);
        if (spec == null) return null;
        Bundle reply = new Bundle();
        reply.putParcelable("serviceResponseIntentKey", intent.setComponent(spec.component));
        return reply;
    }

    @Override public Cursor query(Uri uri, String[] projection, String selection, String[] args, String order) {
        if (PlayFonts.AUTHORITY.equals(authority)) return PlayFonts.query(projection, args);
        if (CHIMERA.equals(authority)) {
            return new MatrixCursor(new String[]{"version", "moduleId", "modulePath"});
        }
        return new MatrixCursor(new String[]{"key", "value"});
    }

    @Override public String getType(Uri uri) { return PlayFonts.AUTHORITY.equals(authority) ? "font/ttf" : null; }
    @Override public android.os.ParcelFileDescriptor openFile(Uri uri, String mode) throws java.io.FileNotFoundException {
        if (PlayFonts.AUTHORITY.equals(authority)) return PlayFonts.open(uri, mode);
        return super.openFile(uri, mode);
    }
    @Override public Uri insert(Uri uri, ContentValues values) { throw new SecurityException("Read-only provider"); }
    @Override public int update(Uri uri, ContentValues values, String where, String[] args) { throw new SecurityException("Read-only provider"); }
    @Override public int delete(Uri uri, String where, String[] args) { throw new SecurityException("Read-only provider"); }
}
