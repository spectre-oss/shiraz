// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Intent;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;
import java.util.ArrayList;
import java.util.concurrent.atomic.AtomicLong;

/**
 * Local IAppMeasurementDynamiteService. Answer clients promptly while keeping
 * measurement and data collection disabled. No property, ID or event is saved.
 */
public final class MeasurementModule extends Endpoint {
    private static final String API = "com.google.android.gms.measurement.api.internal.";
    private final AtomicLong events = new AtomicLong();
    private volatile boolean initialized;

    public MeasurementModule() { super(API + "IAppMeasurementDynamiteService"); }

    private static void reply(IBinder callback, Bundle result) throws RemoteException {
        if (callback == null) return;
        try (Callback call = new Callback(callback, API + "IBundleReceiver", 1)) {
            call.out.writeBundle(result);
            call.send();
        }
    }

    private static Bundle testFlag(int type) {
        Bundle result = new Bundle();
        switch (type) {
            case 0: result.putString("r", "---"); break;
            case 1: result.putLong("r", -1L); break;
            case 2: result.putDouble("r", 3.0); break;
            case 3: result.putInt("r", -2); break;
            case 4: result.putBoolean("r", false); break;
            default: return null;
        }
        return result;
    }

    @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        if (code == 1 || code == 60) {
            LocalObject.caller(data.readStrongBinder());
            SafeParcel.typed(data); // InitializationParams
            data.readLong();
            if (code == 60) data.readLong();
            data.enforceNoDataAvail();
            initialized = true;
            return true;
        }
        if (!initialized) throw new IllegalStateException("Initialize measurement first");
        IBinder receiver = null;
        Bundle result = null;
        switch (code) {
            case 2: case 59: // logEvent
                data.readString(); data.readString(); data.readBundle();
                data.readInt(); data.readInt(); data.readLong();
                if (code == 59) data.readLong();
                break;
            case 3: // logEventAndBundle
                data.readString(); data.readString(); data.readBundle();
                receiver = data.readStrongBinder(); data.readLong();
                result = new Bundle();
                result.putByteArray("r", new byte[0]);
                break;
            case 4:
                data.readString(); data.readString(); data.readStrongBinder(); data.readInt(); data.readLong();
                break;
            case 5: case 10: // No user or conditional properties.
                data.readString(); data.readString();
                if (code == 5) data.readInt();
                receiver = data.readStrongBinder();
                result = new Bundle();
                if (code == 10) result.putParcelableArrayList("r", new ArrayList<Bundle>());
                break;
            case 6:
                data.readString(); receiver = data.readStrongBinder();
                result = new Bundle();
                result.putInt("r", 25);
                break;
            case 7: case 23: case 24:
                data.readString(); data.readLong();
                break;
            case 8: case 44: case 45:
                data.readBundle(); data.readLong();
                break;
            case 9:
                data.readString(); data.readString(); data.readBundle();
                break;
            case 11:
                data.readInt(); data.readLong();
                break;
            case 12: case 13: case 14: case 43:
                data.readLong();
                break;
            case 15: case 50:
                activity(code, data);
                data.readString(); data.readString(); data.readLong();
                break;
            case 16: case 17: case 19: case 20: case 21: case 46:
                // No current screen, instance, GMP app or session identifiers.
                receiver = data.readStrongBinder();
                break;
            case 18: case 34: case 35: case 36:
                data.readStrongBinder();
                break;
            case 22:
                receiver = data.readStrongBinder();
                result = new Bundle();
                result.putLong("r", events.incrementAndGet());
                break;
            case 25: case 26: case 27: case 28: case 29: case 30: case 31:
            case 51: case 52: case 53: case 54: case 55: case 56: case 57:
                activity(code, data);
                if (code == 27 || code == 53) data.readBundle();
                if (code == 31 || code == 57) {
                    receiver = data.readStrongBinder();
                    result = new Bundle();
                }
                data.readLong();
                break;
            case 32:
                data.readBundle(); receiver = data.readStrongBinder(); data.readLong();
                break;
            case 33:
                data.readInt(); data.readString();
                data.readStrongBinder(); data.readStrongBinder(); data.readStrongBinder();
                break;
            case 37:
                data.readHashMap(null);
                break;
            case 38:
                receiver = data.readStrongBinder();
                result = testFlag(data.readInt());
                break;
            case 39: // App preferences cannot enable telemetry.
                data.readInt();
                break;
            case 40:
                receiver = data.readStrongBinder();
                result = new Bundle();
                result.putBoolean("r", false);
                break;
            case 42:
                data.readBundle();
                break;
            case 48:
                data.readTypedObject(Intent.CREATOR);
                break;
            case 58:
                IBinder callback = data.readStrongBinder();
                data.enforceNoDataAvail();
                if (callback != null) {
                    try (Callback call = new Callback(callback, API + "IDynamiteUploadBatchesCallback", 1)) {
                        call.send();
                    }
                }
                return true;
            case 61:
                data.readLong(); data.readLong();
                break;
            default: return false;
        }
        data.enforceNoDataAvail();
        reply(receiver, result);
        return true;
    }

    private static void activity(int code, Parcel data) {
        if (code < 50) data.readStrongBinder();
        else SafeParcel.typed(data); // ScionActivityInfo
    }
}
