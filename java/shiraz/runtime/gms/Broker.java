// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Context;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;

/**
 * IGmsServiceBroker as used by microG GmsCore's AbstractGmsServiceBroker.
 * The bind action, requested service ID and Android package must agree.
 */
final class Broker extends Endpoint {
    static final String BROKER = "com.google.android.gms.common.internal.IGmsServiceBroker";
    private static final int API_DISABLED = 23;
    // Legacy IGmsServiceBroker transactions 1..24. These are method numbers,
    // distinct from the service ID supplied by modern GetServiceRequest.
    private static final int[] LEGACY = {0, 2, 3, 21, 4, 5, 22, 6, 23, 1, 7,
            24, 8, 25, 26, 27, 28, 9, 29, 10, 11, 19, 30, 31, 12};
    private static final String CALLBACKS = "com.google.android.gms.common.internal.IGmsCallbacks";
    private final Endpoint endpoint;

    Broker(Context context, ServiceSpec spec, Endpoint endpoint) {
        super(context, spec, BROKER);
        if (spec.disabled != (endpoint == null)) throw new IllegalArgumentException("Invalid service binding");
        this.endpoint = endpoint;
    }

    /** Consume old RPC arguments without using account names, scopes or client tokens. */
    private static void legacyArguments(int code, Parcel data) {
        switch (code) {
            case 3: case 4: case 21: case 22: case 24: case 42:
                return;
            case 1:
                data.readString();
                data.createStringArray();
                data.readString();
                break;
            case 9:
                data.readString();
                data.createStringArray();
                data.readString();
                data.readStrongBinder();
                data.readString();
                break;
            case 10:
                data.readString();
                data.createStringArray();
                return;
            case 19:
                data.readStrongBinder();
                break;
            case 20:
                data.createStringArray();
                data.readString();
                break;
        }
        if (data.readInt() != 0) Bundle.CREATOR.createFromParcel(data);
    }

    @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        if (code != 46 && code != 47 && code != 42 && (code <= 0 || code >= LEGACY.length)) return false;
        IBinder callbacks = data.readStrongBinder();
        if (code == 47) {
            SafeParcel.required(data);
            data.enforceNoDataAvail();
            try (Callback callback = new Callback(callbacks, CALLBACKS, 2)) {
                callback.out.writeInt(SIGN_IN_REQUIRED);
                callback.out.writeInt(0);
                callback.send();
            }
            return true;
        }
        int id;
        String caller;
        boolean requestInfo = false;
        if (code == 46) {
            SafeParcel request = SafeParcel.required(data);
            id = request.integer(2, -1);
            caller = request.string(4);
            requestInfo = request.flag(12, false);
        } else {
            id = code == 42 ? 4 : LEGACY[code];
            data.readInt();
            // Only the first-generation Wallet call omits a package name.
            caller = code == 4 ? null : data.readString();
            legacyArguments(code, data);
        }
        data.enforceNoDataAvail();
        if (code != 4) checkPackage(caller);
        int status = id != spec.id ? API_UNAVAILABLE : spec.disabled || code == 4 ? API_DISABLED : SUCCESS;
        boolean detailed = status == SUCCESS && requestInfo;
        try (Callback callback = new Callback(callbacks, CALLBACKS, detailed ? 3 : 1)) {
            callback.out.writeInt(status);
            callback.out.writeStrongBinder(status == SUCCESS ? endpoint : null);
            if (detailed) writeConnectionInfo(callback.out);
            else callback.out.writeInt(0);
            callback.send();
        }
        return true;
    }

    private void writeConnectionInfo(Parcel out) {
        int object = SafeParcel.beginTyped(out);
        int params = SafeParcel.begin(out, 1);
        out.writeBundle(new Bundle());
        SafeParcel.finish(out, params);
        int features = SafeParcel.begin(out, 2);
        out.writeInt(spec.features.length);
        for (int i = 0; i < spec.features.length; i++) {
            int feature = SafeParcel.beginTyped(out);
            SafeParcel.putString(out, 1, spec.features[i]);
            SafeParcel.putInt(out, 2, -1);
            SafeParcel.putLong(out, 3, spec.versions[i]);
            SafeParcel.putInt(out, 4, 1);
            SafeParcel.finish(out, feature);
        }
        SafeParcel.finish(out, features);
        SafeParcel.putInt(out, 3, 0);
        SafeParcel.finish(out, object);
    }

    @Override public void close() {
        super.close();
        if (endpoint != null) endpoint.close();
    }
}
