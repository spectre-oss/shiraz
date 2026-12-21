// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Context;
import android.database.Cursor;
import android.os.Parcel;
import android.os.RemoteException;

/** Embedded implementation of IDynamiteLoader. No APK, path, native or network loader. */
public final class DynamiteLoader extends Endpoint {
    static final String ENTRY = "com.google.android.gms.chimera.container.DynamiteLoaderImpl";
    static final int VERSION = 2;

    public DynamiteLoader() { super("com.google.android.gms.dynamite.IDynamiteLoader"); }

    @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        if (code < 1 || code > 8 || response == null) return false;
        if (code == 6) {
            data.enforceNoDataAvail();
            response.writeNoException();
            response.writeInt(VERSION);
            return true;
        }
        Context caller = LocalObject.caller(data.readStrongBinder());
        String name = data.readString();
        ModuleSpec spec = ModuleSpec.find(name);
        if (code == 1 || code == 3 || code == 5 || code == 7) {
            if (code != 1) data.readInt(); // Staging requests use the same local registry.
            if (code == 7) data.readLong();
            data.enforceNoDataAvail();
            response.writeNoException();
            if (code == 7) response.writeStrongBinder(new LocalObject(ModuleSpec.versions(name)));
            else response.writeInt(spec == null ? 0 : spec.version);
        } else {
            int version = data.readInt();
            boolean present = spec != null && version >= 0 && version <= spec.version;
            if (code == 8) {
                Cursor cursor = LocalObject.unwrap(data.readStrongBinder(), Cursor.class);
                present &= cursor != null && !cursor.isClosed() && cursor.moveToFirst()
                        && cursor.getColumnCount() >= 2 && spec != null && spec.name.equals(cursor.getString(1))
                        && spec.version == cursor.getInt(0);
            }
            data.enforceNoDataAvail();
            response.writeNoException();
            response.writeStrongBinder(present ? new LocalObject(new PlayPackageContext(caller, true, spec)) : null);
        }
        return true;
    }
}
