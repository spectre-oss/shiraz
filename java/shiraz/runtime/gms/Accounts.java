// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.accounts.Account;
import android.content.Context;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;
import java.security.SecureRandom;

/**
 * Google account protocols in a profile with no Google account. These interfaces
 * never read apps' AccountManager records, forward proxy requests, persist
 * credentials or assert a successful remote sign-in.
 */
final class Accounts extends Endpoint {
    private static final String GMS = "com.google.android.gms.";
    private static final String IDENTITY = GMS + "auth.api.identity.internal.";
    private static final String ACCOUNTS = GMS + "auth.account.data.";
    private static final String SIGNIN = GMS + "signin.internal.ISignInCallbacks";
    private static final String SMS = GMS + "auth.api.phone.internal.";
    private static final int SMS_UNAVAILABLE = 36501;

    Accounts(Context context, ServiceSpec spec) { super(context, spec, spec.descriptor); }

    @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        switch (spec.name) {
            case "SignIn": return signIn(code, data);
            case "GoogleSignIn": return googleSignIn(code, data);
            case "IdentitySignIn": return identity(code, data, false);
            case "Authorization": return identity(code, data, true);
            case "Credentials": return credentials(code, data);
            case "AuthProxy": return proxy(code, data);
            case "AccountData": return accountData(code, data);
            case "GoogleAuth": return googleAuth(code, data);
            case "GetToken": return legacy(code, data, response);
            case "Checkin": return checkin(code, data, response);
            case "SmsRetriever": return sms(code, data);
            case "LanguageProfile": return languages(code, data, response);
            case "WorkAccount": return work(code, data);
            default: return false;
        }
    }

    private static boolean work(int code, Parcel data) throws RemoteException {
        if (code == 1) {
            boolean activate = data.readInt() != 0;
            data.enforceNoDataAvail();
            if (activate) throw new SecurityException("No managed account authenticator");
            return true;
        }
        if (code != 2 && code != 3) return false;
        IBinder callback = data.readStrongBinder();
        if (code == 2) data.readString(); else data.readTypedObject(Account.CREATOR);
        data.enforceNoDataAvail();
        try (Callback c = new Callback(callback, GMS + "auth.account.IWorkAccountCallback", code - 1)) {
            c.out.writeInt(0); // No new account, or false for removal.
            c.send();
        }
        return true;
    }

    private static boolean languages(int code, Parcel data, Parcel response) throws RemoteException {
        if (code < 1 || code > 6) return false;
        data.readString();
        if (code == 1) {
            data.enforceNoDataAvail();
            if (response == null) return false;
            response.writeNoException();
            response.writeString(null);
            return true;
        }
        if (code >= 3 && code <= 5) SafeParcel.typed(data);
        IBinder callback = data.readStrongBinder();
        data.enforceNoDataAvail();
        if (code >= 5) Callback.status(callback, code == 5 ? SIGN_IN_REQUIRED : SUCCESS);
        else {
            String descriptor = GMS + "languageprofile.internal.ILanguageProfileCallbacks";
            try (Callback c = new Callback(callback, descriptor, code - 1)) {
                SafeParcel.status(c.out, SUCCESS);
                if (code == 2) c.out.writeString(null); else c.out.writeInt(0);
                c.sendOneWay();
            }
        }
        return true;
    }

    private int clearSelection() {
        return context.getSharedPreferences("shiraz.gms.identity", Context.MODE_PRIVATE)
                .edit().remove("default_account").commit() ? SUCCESS : INTERNAL_ERROR;
    }

    private static void connection(Parcel p) {
        int result = SafeParcel.beginObject(p);
        SafeParcel.putInt(p, 1, 1);
        SafeParcel.putInt(p, 2, SIGN_IN_REQUIRED);
        SafeParcel.finish(p, result);
    }

    private boolean signIn(int code, Parcel data) throws RemoteException {
        switch (code) {
            case 2: case 5: case 10: case 12: case 14:
                SafeParcel.typed(data);
                break;
            case 7:
                data.readInt();
                data.enforceNoDataAvail();
                clearSelection();
                return true;
            case 8:
                data.readInt();
                data.readTypedObject(Account.CREATOR);
                break;
            case 11:
                break;
            case 3: case 4: case 9: case 13:
                throw new SecurityException("No signed-in Google account");
            default: return false;
        }
        IBinder callback = data.readStrongBinder();
        data.enforceNoDataAvail();
        if (code == 5 || code == 12) {
            String descriptor = code == 5 ? GMS + "common.internal.IResolveAccountCallbacks" : SIGNIN;
            try (Callback c = new Callback(callback, descriptor, code == 5 ? 2 : 8)) {
                int result = SafeParcel.beginTyped(c.out);
                SafeParcel.putInt(c.out, 1, 1);
                int field = SafeParcel.begin(c.out, code == 5 ? 3 : 2);
                connection(c.out);
                SafeParcel.finish(c.out, field);
                SafeParcel.finish(c.out, result);
                c.send();
            }
            return true;
        }
        int method = code == 2 ? 3 : code == 8 ? 4 : code == 10 ? 6 : code == 11 ? 7 : 9;
        try (Callback c = new Callback(callback, SIGNIN, method)) {
            if (code == 2) {
                c.out.writeInt(1);
                connection(c.out);
                c.out.writeInt(0);
            } else if (code == 14) {
                int result = SafeParcel.beginTyped(c.out);
                int field = SafeParcel.begin(c.out, 1);
                SafeParcel.writeStatus(c.out, SIGN_IN_REQUIRED);
                SafeParcel.finish(c.out, field);
                SafeParcel.finish(c.out, result);
            } else {
                SafeParcel.status(c.out, SIGN_IN_REQUIRED);
                if (code == 11) c.out.writeInt(0);
            }
            c.send();
        }
        return true;
    }

    private boolean googleSignIn(int code, Parcel data) throws RemoteException {
        if (code < 101 || code > 103) return false;
        IBinder callback = data.readStrongBinder();
        SafeParcel.typed(data);
        data.enforceNoDataAvail();
        try (Callback c = new Callback(callback, GMS + "auth.api.signin.internal.ISignInCallbacks", code)) {
            if (code == 101) c.out.writeInt(0);
            SafeParcel.status(c.out, code == 102 ? clearSelection() : SIGN_IN_REQUIRED);
            c.send();
        }
        return true;
    }

    private boolean identity(int code, Parcel data, boolean authorize) throws RemoteException {
        if (code < 1 || code > 4) return false;
        IBinder callback = data.readStrongBinder();
        if (code == 2 && !authorize) data.readString(); else SafeParcel.typed(data);
        data.enforceNoDataAvail();
        if (!authorize && code == 2) {
            Callback.status(callback, clearSelection());
        } else if (authorize && code >= 3) {
            Callback.status(callback, code == 4 ? SUCCESS : SIGN_IN_REQUIRED);
        } else {
            String name;
            if (authorize) name = code == 1 ? "IAuthorizationCallback" : "IVerifyWithGoogleCallback";
            else name = code == 1 ? "IBeginSignInCallback" : code == 3 ? "IGetSignInIntentCallback"
                    : "IGetPhoneNumberHintIntentCallback";
            try (Callback c = new Callback(callback, IDENTITY + name, 1)) {
                SafeParcel.status(c.out, !authorize && code == 4 ? API_UNAVAILABLE : SIGN_IN_REQUIRED);
                c.out.writeInt(0);
                c.send();
            }
        }
        return true;
    }

    private static String generatePassword() {
        // Only returned to the calling app in response to its explicit generate request.
        SecureRandom random = new SecureRandom();
        String[] classes = {"ABCDEFGHJKLMNPQRSTUVWXYZ", "abcdefghijkmnpqrstuvwxyz", "23456789", "-_.!"};
        String alphabet = classes[0] + classes[1] + classes[2] + classes[3];
        char[] result = new char[20];
        for (int i = 0; i < result.length; i++) {
            String choices = i < classes.length ? classes[i] : alphabet;
            int at = random.nextInt(i + 1);
            result[i] = result[at];
            result[at] = choices.charAt(random.nextInt(choices.length()));
        }
        return new String(result);
    }

    private static boolean credentials(int code, Parcel data) throws RemoteException {
        if (code < 1 || code > 5) return false;
        IBinder callback = data.readStrongBinder();
        if (code != 4) SafeParcel.typed(data);
        data.enforceNoDataAvail();
        int method = code == 1 ? 1 : code == 5 ? 3 : 2;
        try (Callback c = new Callback(callback, GMS + "auth.api.credentials.internal.ICredentialsCallbacks", method)) {
            int status = code == 1 ? SIGN_IN_REQUIRED : code == 2 ? API_UNAVAILABLE : SUCCESS;
            SafeParcel.status(c.out, status);
            if (code == 1) c.out.writeInt(0);
            if (code == 5) c.out.writeString(generatePassword());
            c.send();
        }
        return true;
    }

    private static boolean proxy(int code, Parcel data) throws RemoteException {
        if (code != 1 && code != 3) return false;
        IBinder callback = data.readStrongBinder();
        if (code == 1) SafeParcel.typed(data);
        data.enforceNoDataAvail();
        try (Callback c = new Callback(callback, GMS + "auth.api.internal.IAuthCallbacks", code == 1 ? 1 : 2)) {
            if (code == 1) {
                int result = SafeParcel.beginTyped(c.out);
                SafeParcel.putInt(c.out, 1, SIGN_IN_REQUIRED);
                SafeParcel.putInt(c.out, 3, 0);
                SafeParcel.putInt(c.out, 1000, 1);
                SafeParcel.finish(c.out, result);
            } else c.out.writeString(null);
            c.send();
        }
        return true;
    }

    private static boolean accountData(int code, Parcel data) throws RemoteException {
        if (code < 1 || code > 3) return false;
        IBinder callback = data.readStrongBinder();
        if (code < 3) data.readTypedObject(Account.CREATOR); else data.readString();
        if (code == 2) data.readInt();
        data.enforceNoDataAvail();
        if (code == 1) {
            try (Callback c = new Callback(callback, ACCOUNTS + "IDeviceManagementInfoCallback", 1)) {
                SafeParcel.status(c.out, SUCCESS);
                int info = SafeParcel.beginTyped(c.out);
                SafeParcel.putInt(c.out, 1, 1);
                SafeParcel.putInt(c.out, 3, 0);
                SafeParcel.finish(c.out, info);
                c.send();
            }
        } else Callback.status(callback, SIGN_IN_REQUIRED);
        return true;
    }

    private static void noChanges(Parcel p) {
        int result = SafeParcel.beginTyped(p);
        SafeParcel.putInt(p, 1, 1);
        SafeParcel.putInt(p, 2, 0); // Empty list of AccountChangeEvents.
        SafeParcel.finish(p, result);
    }

    private void caller(Bundle extras) {
        if (extras == null) return;
        for (String id : new String[]{"androidPackageName", "clientPackageName"}) {
            String name = extras.getString(id);
            if (name != null) checkPackage(name);
        }
    }

    private boolean googleAuth(int code, Parcel data) throws RemoteException {
        if (code < 1 || code > 8) return false;
        IBinder callback = data.readStrongBinder();
        String type;
        switch (code) {
            case 1:
                data.readTypedObject(Account.CREATOR);
                data.readString();
                caller(data.readBundle());
                type = "IGetTokenWithDetailsCallback";
                break;
            case 2:
                SafeParcel.typed(data);
                data.enforceNoDataAvail();
                Callback.status(callback, SUCCESS); // No cached token.
                return true;
            case 3: checkPackage(data.readString()); type = "IBundleCallback"; break;
            case 6: data.readTypedObject(Account.CREATOR); type = "IBundleCallback"; break;
            default:
                SafeParcel.typed(data);
                type = code == 4 ? "IGetAccountChangeEventsCallback" : code == 5 ? "IGetAccountsCallback"
                        : code == 7 ? "IHasCapabilitiesCallback" : "IGetHubTokenCallback";
                break;
        }
        data.enforceNoDataAvail();
        try (Callback c = new Callback(callback, ACCOUNTS + type, 2)) {
            SafeParcel.status(c.out, code == 4 || code == 5 ? SUCCESS : SIGN_IN_REQUIRED);
            if (code == 4) noChanges(c.out);
            else if (code == 5) c.out.writeInt(0); // Zero accounts.
            else if (code == 7) c.out.writeInt(1);
            else if (code == 8) c.out.writeInt(0);
            else c.out.writeBundle(new Bundle());
            c.send();
        }
        return true;
    }

    private boolean legacy(int code, Parcel data, Parcel response) {
        if (response == null || code < 1 || code > 10 || code == 4) return false;
        switch (code) {
            case 1: case 5:
                if (code == 1) data.readString(); else data.readTypedObject(Account.CREATOR);
                data.readString();
                caller(data.readBundle());
                break;
            case 2: data.readString(); caller(data.readBundle()); break;
            case 3: case 9: SafeParcel.typed(data); break;
            case 6: caller(data.readBundle()); break;
            case 7: data.readTypedObject(Account.CREATOR); break;
            case 8: checkPackage(data.readString()); break;
            case 10: SafeParcel.typed(data); caller(data.readBundle()); break;
            default: return false;
        }
        data.enforceNoDataAvail();
        response.writeNoException();
        if (code == 3) noChanges(response);
        else if (code == 9) response.writeInt(1);
        else if (code == 10) {
            int result = SafeParcel.beginTyped(response);
            SafeParcel.putString(response, 2, "BadAuthentication");
            SafeParcel.finish(response, result);
        } else {
            Bundle result = new Bundle();
            if (code == 6) result.putParcelableArray("accounts", new Account[0]);
            result.putBoolean("booleanResult", code == 2 || code == 6);
            result.putString("Error", code == 2 || code == 6 ? "Ok" : "BadAuthentication");
            response.writeBundle(result);
        }
        return true;
    }

    private static boolean checkin(int code, Parcel data, Parcel response) {
        if (response == null || code < 1 || code > 3) return false;
        data.enforceNoDataAvail();
        response.writeNoException();
        if (code == 2) response.writeLong(0L);
        else response.writeString(null);
        return true;
    }

    private boolean sms(int code, Parcel data) throws RemoteException {
        if (code < 1 || code > 6) return false;
        if (code == 2) data.readString();
        if (code == 5) checkPackage(data.readString());
        IBinder callback = data.readStrongBinder();
        data.enforceNoDataAvail();
        if (code == 3 || code == 6) Callback.status(callback, SMS_UNAVAILABLE);
        else {
            String type = code == 4 ? "IAutofillPermissionStateCallback" : code == 5 ? "IOngoingSmsRequestCallback"
                    : "ISmsRetrieverResultCallback";
            try (Callback c = new Callback(callback, SMS + type, 1)) {
                SafeParcel.status(c.out, code <= 2 ? SMS_UNAVAILABLE : SUCCESS);
                if (code == 4) c.out.writeInt(1);
                if (code == 5) c.out.writeInt(0);
                c.send();
            }
        }
        return true;
    }
}
