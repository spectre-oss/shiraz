// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Context;
import android.os.Parcel;

/** Empty private corpus. No service-side file access, query log or background indexing. */
final class AppDataSearch extends Endpoint {
    AppDataSearch(Context context, ServiceSpec spec) { super(context, spec, spec.descriptor); }

    @Override boolean dispatch(int code, Parcel data, Parcel response) {
        if ("LightIndex".equals(spec.name)) {
            if (code != 1) return false;
            data.readStrongBinder(); // The lightweight callback declares no methods.
            checkPackage(data.readString());
            SafeParcel.readObjects(data, data.dataSize());
            data.enforceNoDataAvail();
            return true;
        }
        if (response == null) return false;
        switch (code) {
            case 2:
                data.readString(); // Query
                checkPackage(data.readString());
                data.createStringArray();
                data.readInt();
                SafeParcel.typed(data);
                break;
            case 4:
                checkPackage(data.readString());
                data.readString(); data.readLong();
                SafeParcel.typed(data);
                break;
            case 5:
                checkPackage(data.readString());
                data.readString();
                break;
            case 35:
                data.readString(); data.readString(); data.readInt(); data.createByteArray();
                break;
            default: return false;
        }
        data.enforceNoDataAvail();
        response.writeNoException();
        if (code == 4) {
            response.writeInt(0); // No job queued.
            return true;
        }
        int result = SafeParcel.beginTyped(response);
        SafeParcel.putInt(response, 1000, code == 35 ? 1 : 2);
        if (code == 2) {
            for (int field : new int[]{2, 3}) {
                int empty = SafeParcel.begin(response, field);
                response.writeStringArray(new String[0]);
                SafeParcel.finish(response, empty);
            }
        } else if (code == 5) {
            SafeParcel.putInt(response, 1, 0);
            SafeParcel.putLong(response, 2, 0);
            SafeParcel.putLong(response, 3, 0);
            SafeParcel.putLong(response, 4, 0);
        } else {
            int updates = SafeParcel.begin(response, 3);
            response.writeInt(0);
            SafeParcel.finish(response, updates);
        }
        SafeParcel.finish(response, result);
        return true;
    }
}
