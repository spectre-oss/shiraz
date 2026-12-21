// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Context;
import android.os.Binder;
import android.os.DeadObjectException;
import android.os.Parcel;
import android.os.RemoteException;

/** A binder lives only for the lifetime of the binding that issued it. */
abstract class Endpoint extends Binder implements AutoCloseable {
    static final int SUCCESS = 0, SIGN_IN_REQUIRED = 4, INTERNAL_ERROR = 8, DEVELOPER_ERROR = 10;
    static final int API_UNAVAILABLE = 16, API_NOT_CONNECTED = 17;
    final Context context;
    final ServiceSpec spec;
    private volatile boolean closed;

    /** In-process Dynamite objects have no bound Android service. */
    Endpoint(String descriptor) {
        this(null, null, descriptor);
        if (!PlayServices.enabled()) throw new SecurityException("Local Play services are disabled");
    }

    Endpoint(Context context, ServiceSpec spec, String descriptor) {
        this.context = context;
        this.spec = spec;
        // A null local interface keeps the app's own SDK proxy and class loader.
        attachInterface(null, descriptor);
    }

    @Override public final boolean isBinderAlive() { return !closed; }
    @Override public final boolean pingBinder() { return !closed; }

    @Override protected final boolean onTransact(int code, Parcel data, Parcel response, int flags)
            throws RemoteException {
        if (closed) throw new DeadObjectException("Service connection was released");
        if (code < FIRST_CALL_TRANSACTION || code > LAST_CALL_TRANSACTION) {
            return super.onTransact(code, data, response, flags);
        }
        if (Binder.getCallingUid() != android.os.Process.myUid()) {
            throw new SecurityException("Foreign Play services caller");
        }
        if (data == null || data.dataSize() > 1024 * 1024) throw new IllegalArgumentException("Service request size");
        data.enforceInterface(getInterfaceDescriptor());
        boolean handled = dispatch(code, data, response);
        if (handled && response != null && response.dataSize() == 0) response.writeNoException();
        return handled;
    }

    abstract boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException;

    final void checkPackage(String name) {
        if (!context.getPackageName().equals(name)) throw new SecurityException("Play services caller package mismatch");
    }

    @Override public void close() { closed = true; }
}
