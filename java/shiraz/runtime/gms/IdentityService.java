// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Context;
import android.content.SharedPreferences;
import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;
import java.util.Calendar;
import java.util.UUID;

/** All state is scoped to the current app's writable profile. */
final class IdentityService extends Endpoint {
    // SharedPreferences.commit waits for its writer to reacquire the preference
    // monitor. Use a separate lock across bindings for read-modify-write.
    private static final Object APP_SET = new Object();
    private static final String EMPTY_AD_ID = "00000000-0000-0000-0000-000000000000";
    private static final String PSEUDONYMOUS = "com.google.android.gms.pseudonymous.internal.IPseudonymousIdCallbacks";

    IdentityService(Context context, ServiceSpec spec) { super(context, spec, spec.descriptor); }

    private SharedPreferences preferences() {
        return context.getSharedPreferences("shiraz.gms.identity", Context.MODE_PRIVATE);
    }

    @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        switch (spec.name) {
            case "AdvertisingId": return advertising(code, data, response);
            case "AppSet": return appSet(code, data);
            case "PseudonymousId": return token(code, data);
            case "Common": return clearDefault(code, data);
            default: return false;
        }
    }

    private boolean advertising(int code, Parcel data, Parcel response) {
        if (response == null) return false;
        switch (code) {
            case 1:
            case 6:
            case 7:
                break;
            case 2:
                data.readInt();
                break;
            case 11:
                if (data.readInt() != android.os.Process.myUid()) throw new SecurityException("Foreign advertising ID");
                break;
            case 3: case 4: case 5: case 8: case 9: case 10:
                throw new SecurityException("Advertising identifiers are disabled");
            default:
                return false;
        }
        data.enforceNoDataAvail();
        response.writeNoException();
        if (code == 1 || code == 11) response.writeString(EMPTY_AD_ID);
        else response.writeInt(code == 6 ? 0 : 1);
        return true;
    }

    private boolean appSet(int code, Parcel data) throws RemoteException {
        if (code != 1) return false;
        SafeParcel request = SafeParcel.typed(data);
        if (request != null && request.string(2) != null) checkPackage(request.string(2));
        IBinder callback = data.readStrongBinder();
        data.enforceNoDataAvail();
        try (Callback c = new Callback(callback, "com.google.android.gms.appset.internal.IAppSetIdCallback", 1)) {
            String id;
            boolean saved;
            SharedPreferences prefs = preferences();
            synchronized (APP_SET) {
                Calendar now = Calendar.getInstance();
                long time = now.getTimeInMillis();
                now.add(Calendar.MONTH, -13);
                id = prefs.getString("app_set_id", null);
                if (id == null || prefs.getLong("last_access", 0) <= now.getTimeInMillis()) {
                    id = UUID.randomUUID().toString();
                }
                saved = prefs.edit().putString("app_set_id", id).putLong("last_access", time).commit();
            }
            SafeParcel.status(c.out, saved ? SUCCESS : INTERNAL_ERROR);
            if (saved) {
                int info = SafeParcel.beginTyped(c.out);
                SafeParcel.putString(c.out, 1, id);
                SafeParcel.putInt(c.out, 2, 1); // SCOPE_APP
                SafeParcel.finish(c.out, info);
            } else c.out.writeInt(0);
            c.send();
        }
        return true;
    }

    private boolean token(int code, Parcel data) throws RemoteException {
        if (code < 1 || code > 3) return false;
        IBinder callback = data.readStrongBinder();
        SafeParcel update = code == 2 ? SafeParcel.typed(data) : null;
        data.enforceNoDataAvail();
        SharedPreferences prefs = preferences();
        try (Callback c = new Callback(callback, PSEUDONYMOUS, code)) {
            if (code == 1) {
                SafeParcel.status(c.out, SUCCESS);
                int object = SafeParcel.beginTyped(c.out);
                SafeParcel.putString(c.out, 2, prefs.getString("token", null));
                SafeParcel.finish(c.out, object);
            } else if (code == 2) {
                String token = update == null ? null : update.string(2);
                if (token != null && token.length() > 4096) throw new IllegalArgumentException("Token size");
                SharedPreferences.Editor editor = prefs.edit().putLong("token_reset", System.currentTimeMillis());
                if (token == null) editor.remove("token"); else editor.putString("token", token);
                SafeParcel.status(c.out, editor.commit() ? SUCCESS : INTERNAL_ERROR);
            } else {
                SafeParcel.status(c.out, SUCCESS);
                c.out.writeLong(prefs.getLong("token_reset", 0));
            }
            c.send();
        }
        return true;
    }

    private boolean clearDefault(int code, Parcel data) throws RemoteException {
        if (code != 1) return false;
        IBinder callback = data.readStrongBinder();
        data.enforceNoDataAvail();
        try (Callback c = new Callback(callback, "com.google.android.gms.common.internal.service.ICommonCallbacks", 1)) {
            c.out.writeInt(preferences().edit().remove("default_account").commit() ? SUCCESS : INTERNAL_ERROR);
            c.send();
        }
        return true;
    }
}
