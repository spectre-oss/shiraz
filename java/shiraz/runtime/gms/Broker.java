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
    private static final String BROKER = "com.google.android.gms.common.internal.IGmsServiceBroker";
    private static final String CALLBACKS = "com.google.android.gms.common.internal.IGmsCallbacks";
    private final Endpoint endpoint;

    Broker(Context context, ServiceSpec spec, Endpoint endpoint) {
        super(context, spec, BROKER);
        this.endpoint = endpoint;
    }

    @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        if (code != 46 && code != 47 && code != 7 && code != 8) return false;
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
            // Legacy getLocationService and getGoogleLocationManagerService.
            id = code == 8 ? 23 : 6;
            data.readInt();
            caller = data.readString();
            if (data.readInt() != 0) Bundle.CREATOR.createFromParcel(data);
        }
        data.enforceNoDataAvail();
        checkPackage(caller);
        int status = id == spec.id ? SUCCESS : API_UNAVAILABLE;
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
        endpoint.close();
    }
}
