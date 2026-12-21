// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Context;
import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;

/** Embedded features cannot be downloaded, replaced or unloaded by an APK. */
final class ModuleInstall extends Endpoint {
    private static final String CALLBACKS = "com.google.android.gms.common.moduleinstall.internal.IModuleInstallCallbacks";
    private static final int UNKNOWN_MODULE = 46000;

    ModuleInstall(Context context, ServiceSpec spec) { super(context, spec, spec.descriptor); }

    private boolean available(SafeParcel request) {
        String caller = request.string(4);
        if (caller != null) checkPackage(caller);
        for (SafeParcel item : request.objects(1)) {
            String name = item.string(1);
            long version = item.number(3, -1);
            if (version == -1) version = item.integer(2, 0);
            if (name == null || version < 0 || !supports(name, version)) return false;
        }
        return true;
    }

    private static boolean supports(String name, long minimum) {
        for (ServiceSpec service : ServiceCatalog.SERVICES) {
            for (int i = 0; i < service.features.length; i++) {
                if (name.equals(service.features[i]) && service.versions[i] >= minimum) return true;
            }
        }
        return false;
    }

    @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        if (code < 1 || code > 6 || code == 5) return false;
        IBinder callback = data.readStrongBinder();
        boolean present = code == 6 || available(SafeParcel.required(data));
        if (code == 2 || code == 6) data.readStrongBinder(); // No pending install session.
        data.enforceNoDataAvail();
        if (code >= 4) {
            Callback.status(callback, SUCCESS);
            return true;
        }
        try (Callback c = new Callback(callback, CALLBACKS, code)) {
            int status = code == 1 ? SUCCESS : !present ? UNKNOWN_MODULE : code == 3 ? 16 : SUCCESS;
            SafeParcel.status(c.out, status);
            if (status != SUCCESS) {
                c.out.writeInt(0);
            } else {
                int result = SafeParcel.beginTyped(c.out);
                if (code == 1) {
                    SafeParcel.putInt(c.out, 1, present ? 1 : 0);
                    SafeParcel.putInt(c.out, 2, present ? 0 : 2);
                } else {
                    SafeParcel.putInt(c.out, 1, 0); // Already installed.
                    SafeParcel.putInt(c.out, 2, 1); // No status listener to keep.
                }
                SafeParcel.finish(c.out, result);
            }
            c.send();
        }
        return true;
    }
}
