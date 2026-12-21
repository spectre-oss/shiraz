// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.accounts.Account;
import android.app.PendingIntent;
import android.content.Context;
import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;

/**
 * Location reporting, timeline and sharing are separate from LocationManager
 * and its permissions. These endpoints never open a provider or persist data.
 */
final class LocationPrivacy extends Endpoint {
    private static final String SHARING = "com.google.android.gms.locationsharingreporter.internal.";
    private static final String HISTORY = "com.google.android.gms.semanticlocationhistory.internal.ISemanticLocationHistoryCallbacks";
    // Request transaction to ISemanticLocationHistoryCallbacks method. Zero
    // denotes a plain IStatusCallback instead.
    private static final int[] HISTORY_METHODS = {0, 5, 0, 0, 2, 3, 4, 6, 7, 8, 0, 9, 10, 0};
    private static final int MISSING_ACCOUNT = 2, INVALID_ACCOUNT = 3, NOT_ALLOWED = 7;

    LocationPrivacy(Context context, ServiceSpec spec) { super(context, spec, spec.descriptor); }

    @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        switch (spec.name) {
            case "LocationReporting": return reporting(code, data, response);
            case "LocationSharingReporter": return sharing(code, data);
            case "SemanticLocation": return semantic(code, data);
            case "LocationHistory": return history(code, data);
            default: return false;
        }
    }

    private static void writeState(Parcel out) {
        int mark = SafeParcel.beginObject(out);
        SafeParcel.putInt(out, 1, 2);
        SafeParcel.putInt(out, 2, -1); // disabled, as distinct from unknown (0)
        SafeParcel.putInt(out, 3, -1);
        SafeParcel.putInt(out, 4, 0);
        SafeParcel.putInt(out, 5, 0);
        SafeParcel.putInt(out, 6, 0);
        SafeParcel.putInt(out, 7, NOT_ALLOWED);
        // No device tag.
        SafeParcel.putInt(out, 9, NOT_ALLOWED);
        SafeParcel.putInt(out, 10, 0);
        SafeParcel.putInt(out, 11, 0);
        SafeParcel.finish(out, mark);
    }

    private static boolean reporting(int code, Parcel data, Parcel response) {
        if (response == null || code < 1 || code > 8 || code == 5) return false;
        Account account = null;
        SafeParcel request = null;
        if (code <= 2) account = data.readTypedObject(Account.CREATOR);
        else if (code == 4) data.readLong();
        else request = SafeParcel.typed(data);
        data.enforceNoDataAvail();
        response.writeNoException();
        switch (code) {
            case 1:
                response.writeInt(1);
                writeState(response);
                break;
            case 2: case 6:
                if (request != null) account = request.parcelable(2, Account.CREATOR);
                response.writeInt(account == null ? MISSING_ACCOUNT : INVALID_ACCOUNT);
                break;
            case 3:
                int result = SafeParcel.beginTyped(response);
                SafeParcel.putInt(response, 1, 1);
                SafeParcel.putInt(response, 2, API_UNAVAILABLE);
                SafeParcel.putLong(response, 3, 0L);
                SafeParcel.finish(response, result);
                break;
            case 4:
                response.writeInt(SUCCESS); // No upload pending.
                break;
            case 8:
                response.writeInt(request != null && request.flag(2, false) ? SUCCESS : NOT_ALLOWED);
                break;
            default:
                response.writeInt(API_UNAVAILABLE);
        }
        return true;
    }

    private static boolean sharing(int code, Parcel data) throws RemoteException {
        if (code < 1 || code > 8) return false;
        IBinder receiver = data.readStrongBinder();
        data.readTypedObject(Account.CREATOR);
        if (code != 2 && code != 3 && code != 8) SafeParcel.typed(data);
        SafeParcel.typed(data);
        data.enforceNoDataAvail();
        String type;
        switch (code) {
            case 1: type = "ILocationUploadCallbacks"; break;
            case 2: type = "ILocationReportingStatusCallbacks"; break;
            case 8: type = "ILocationReportingIssuesCallback"; break;
            default:
                // Stopping is idempotent and there is no remote account to update.
                Callback.status(receiver, code == 6 ? SUCCESS : SIGN_IN_REQUIRED);
                return true;
        }
        try (Callback callback = new Callback(receiver, SHARING + type, 1)) {
            SafeParcel.status(callback.out, SIGN_IN_REQUIRED);
            callback.out.writeInt(0);
            callback.out.writeInt(0);
            callback.send();
        }
        return true;
    }

    private void checkCaller(SafeParcel params) {
        String caller = params == null ? null : params.string(3);
        if (caller != null) checkPackage(caller);
    }

    private boolean semantic(int code, Parcel data) throws RemoteException {
        if (code != 1 && code != 2 && code != 5 && code != 6) return false;
        checkCaller(SafeParcel.typed(data));
        IBinder callback = data.readStrongBinder();
        boolean privacy;
        if (code < 3) {
            if (code == 1) SafeParcel.typed(data);
            data.readTypedObject(PendingIntent.CREATOR);
            privacy = code == 2;
        } else {
            privacy = data.readInt() != 0;
            if (code == 6) SafeParcel.typed(data);
        }
        data.enforceNoDataAvail();
        Callback.status(callback, privacy ? SUCCESS : API_UNAVAILABLE);
        return true;
    }

    private boolean history(int code, Parcel data) throws RemoteException {
        if (code < 1 || code >= HISTORY_METHODS.length) return false;
        IBinder receiver = data.readStrongBinder();
        checkCaller(SafeParcel.typed(data));
        switch (code) {
            case 1: SafeParcel.typed(data); break;
            case 3: case 10: data.readArrayList(null); break;
            case 6: SafeParcel.readObjects(data, data.dataSize()); break;
            case 7: data.readLong(); data.readLong(); break;
            case 13: SafeParcel.typed(data); SafeParcel.typed(data); break;
        }
        SafeParcel.typed(data); // ApiMetadata
        data.enforceNoDataAvail();
        int method = HISTORY_METHODS[code];
        if (method == 0) {
            Callback.status(receiver, code == 13 ? API_UNAVAILABLE : SIGN_IN_REQUIRED);
            return true;
        }
        try (Callback callback = new Callback(receiver, HISTORY, method)) {
            Parcel out = callback.out;
            if (code == 1) {
                int holder = SafeParcel.beginTyped(out);
                SafeParcel.putInt(out, 1000, 1);
                empty(out, 1); // columns
                empty(out, 2); // cursor windows
                SafeParcel.putInt(out, 3, SUCCESS);
                SafeParcel.finish(out, holder);
            } else {
                SafeParcel.status(out, code == 6 ? API_UNAVAILABLE : SUCCESS);
                switch (code) {
                    case 4: case 5: out.writeInt(0); break; // No inferred addresses.
                    case 8:
                        int profile = SafeParcel.beginTyped(out);
                        empty(out, 1);
                        empty(out, 2);
                        SafeParcel.finish(out, profile);
                        break;
                    case 9: out.writeInt(0); break; // No backups.
                    case 11:
                        int settings = SafeParcel.beginTyped(out);
                        SafeParcel.putInt(out, 1, 0);
                        int state = SafeParcel.begin(out, 3);
                        writeState(out);
                        SafeParcel.finish(out, state);
                        SafeParcel.finish(out, settings);
                        break;
                    case 12:
                        int visits = SafeParcel.beginTyped(out);
                        empty(out, 1);
                        SafeParcel.finish(out, visits);
                        break;
                }
            }
            out.writeInt(0); // No additional account metadata.
            callback.send();
        }
        return true;
    }

    private static void empty(Parcel out, int field) {
        int values = SafeParcel.begin(out, field);
        out.writeInt(0);
        SafeParcel.finish(out, values);
    }
}
