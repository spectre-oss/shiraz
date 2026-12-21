// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;

/** Synchronous AIDL callback, including typed output and exception propagation. */
final class Callback implements AutoCloseable {
    private final IBinder remote;
    private final int code;
    final Parcel out;

    Callback(IBinder remote, String descriptor, int code) {
        if (remote == null) throw new IllegalArgumentException("Callback is required");
        this.remote = remote;
        this.code = code;
        out = Parcel.obtain();
        out.writeInterfaceToken(descriptor);
    }

    void call(Parcel response) throws RemoteException {
        if (!remote.transact(code, out, response, 0)) throw new RemoteException("Unsupported services callback");
        response.readException();
    }

    void send() throws RemoteException {
        Parcel response = Parcel.obtain();
        try {
            call(response);
        } finally {
            response.recycle();
        }
    }

    void sendOneWay() throws RemoteException {
        if (!remote.transact(code, out, null, IBinder.FLAG_ONEWAY)) {
            throw new RemoteException("Unsupported one-way services callback");
        }
    }

    static void status(IBinder callback, int status) throws RemoteException {
        try (Callback c = new Callback(callback, "com.google.android.gms.common.api.internal.IStatusCallback", 1)) {
            SafeParcel.status(c.out, status);
            c.send();
        }
    }

    @Override public void close() { out.recycle(); }
}
