// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Context;
import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;
import java.util.HashSet;

/** Diagnostic data is never decoded into event objects, retained, logged or sent. */
final class Diagnostics extends Endpoint {
    private static final String USAGE = "com.google.android.gms.usagereporting.internal.IUsageReportingCallbacks";
    private static final String CLEARCUT = "com.google.android.gms.clearcut.internal.IClearcutLoggerCallbacks";
    private static final int OPTED_OUT = 2;
    private final HashSet<IBinder> listeners = new HashSet<IBinder>();

    Diagnostics(Context context, ServiceSpec spec) { super(context, spec, spec.descriptor); }

    @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        switch (spec.name) {
            case "ClientTelemetry":
                if (code != 1) return false;
                SafeParcel.typed(data);
                data.enforceNoDataAvail();
                return true;
            case "Clearcut": return logResult(code, data);
            case "UsageReporting": return optOut(code, data);
            default: return false;
        }
    }

    private boolean optOut(int code, Parcel data) throws RemoteException {
        if (code < 2 || code > 5) return false;
        SafeParcel request = code == 3 ? SafeParcel.required(data) : null;
        IBinder listener = code >= 4 ? data.readStrongBinder() : null;
        IBinder callback = data.readStrongBinder();
        data.enforceNoDataAvail();
        int status = request == null || request.integer(2, 0) == OPTED_OUT ? SUCCESS : API_UNAVAILABLE;
        try (Callback c = new Callback(callback, USAGE, code)) {
            if (code >= 4) {
                if (listener == null) throw new IllegalArgumentException("Usage listener required");
                synchronized (this) {
                    if (code == 5) listeners.remove(listener);
                    else if (!isBinderAlive()) status = API_NOT_CONNECTED;
                    else if (listeners.size() >= 64 && !listeners.contains(listener)) status = INTERNAL_ERROR;
                    else listeners.add(listener);
                }
            }
            SafeParcel.status(c.out, status);
            if (code == 2) {
                int options = SafeParcel.beginTyped(c.out);
                SafeParcel.putInt(c.out, 2, OPTED_OUT);
                SafeParcel.finish(c.out, options);
            }
            c.sendOneWay();
        }
        return true;
    }

    private static boolean logResult(int code, Parcel data) throws RemoteException {
        if (code < 1 || code > 7) return false;
        IBinder callback = data.readStrongBinder();
        if (code == 1) SafeParcel.typed(data);
        data.enforceNoDataAvail();
        if (callback == null) return true;
        try (Callback c = new Callback(callback, CLEARCUT, code == 6 ? 7 : code)) {
            if (code >= 6) {
                int holder = SafeParcel.beginTyped(c.out);
                SafeParcel.putInt(c.out, 1, 0); // Empty column-name array.
                SafeParcel.putInt(c.out, 2, 0); // No cursor windows.
                SafeParcel.putInt(c.out, 3, SUCCESS);
                SafeParcel.putInt(c.out, 1000, 1);
                SafeParcel.finish(c.out, holder);
            } else {
                // Receipt of a discarded event succeeds. A request to send data
                // or enable collection must never report an upload or consent.
                SafeParcel.status(c.out, code == 2 || code == 3 ? API_UNAVAILABLE : SUCCESS);
                if (code == 3 || code == 5) c.out.writeLong(0L);
            }
            c.sendOneWay();
        }
        return true;
    }

    @Override public synchronized void close() {
        super.close();
        listeners.clear();
    }
}
