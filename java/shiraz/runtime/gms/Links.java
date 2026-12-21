// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Context;
import android.net.Uri;
import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;
import java.net.URI;
import java.util.List;

/** Only decode long dynamic links. A remote short code or install attribution has no local mapping. */
final class Links extends Endpoint {
    private static final String DYNAMIC = "com.google.firebase.dynamiclinks.internal.IDynamicLinksCallbacks";
    private static final String INVITE = "com.google.android.gms.appinvite.internal.IAppInviteCallbacks";

    Links(Context context, ServiceSpec spec) { super(context, spec, spec.descriptor); }

    private static String unique(Uri uri, String key) {
        List<String> values = uri.getQueryParameters(key);
        if (values.size() > 1) throw new IllegalArgumentException("Ambiguous link parameters");
        return values.isEmpty() ? null : values.get(0);
    }

    private void resolve(String link, Parcel out) {
        int status = SUCCESS;
        int version = 0;
        String deep = null;
        if (link != null && !link.isEmpty()) {
            try {
                if (link.length() > 16384) throw new IllegalArgumentException("Link size");
                URI wrapper = URI.create(link);
                if (!"https".equalsIgnoreCase(wrapper.getScheme()) || wrapper.getHost() == null
                        || wrapper.getRawUserInfo() != null) throw new IllegalArgumentException("Invalid link origin");
                Uri uri = Uri.parse(link);
                deep = unique(uri, "link");
                if (deep == null || deep.isEmpty()) {
                    status = API_UNAVAILABLE;
                } else {
                    if (!context.getPackageName().equals(unique(uri, "apn"))) {
                        throw new IllegalArgumentException("Wrong link package");
                    }
                    String minimum = unique(uri, "amv");
                    if (minimum != null && !minimum.isEmpty()) version = Integer.parseInt(minimum);
                    URI destination = URI.create(deep);
                    String scheme = destination.getScheme();
                    if (version < 0 || !("https".equalsIgnoreCase(scheme) || "http".equalsIgnoreCase(scheme))
                            || destination.getHost() == null || destination.getRawUserInfo() != null) {
                        throw new IllegalArgumentException("Invalid web destination");
                    }
                }
            } catch (IllegalArgumentException invalid) {
                status = DEVELOPER_ERROR;
            }
        }
        SafeParcel.status(out, status);
        if (status != SUCCESS || deep == null) {
            out.writeInt(0);
            return;
        }
        int result = SafeParcel.beginTyped(out);
        SafeParcel.putString(out, 1, link);
        SafeParcel.putString(out, 2, deep);
        SafeParcel.putInt(out, 3, version);
        SafeParcel.putLong(out, 4, 0); // No click history.
        SafeParcel.finish(out, result);
    }

    @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        boolean invite = "AppInvite".equals(spec.name);
        if (code < 1 || code > (invite ? 3 : 2)) return false;
        IBinder callback = data.readStrongBinder();
        String link = null;
        if (!invite && code == 2) data.readBundle();
        else if (code != 3) link = data.readString();
        data.enforceNoDataAvail();
        int method = invite ? (code == 3 ? 2 : 1) : code;
        try (Callback c = new Callback(callback, invite ? INVITE : DYNAMIC, method)) {
            if (invite) {
                SafeParcel.status(c.out, API_UNAVAILABLE);
                if (code == 3) c.out.writeInt(0);
            } else if (code == 1) {
                resolve(link, c.out);
            } else {
                SafeParcel.status(c.out, API_UNAVAILABLE);
                c.out.writeInt(0);
            }
            c.send();
        }
        return true;
    }
}
