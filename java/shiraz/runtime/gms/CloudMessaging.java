// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.os.Bundle;
import android.os.Message;
import android.os.Messenger;
import android.os.Parcel;
import android.os.RemoteException;

/** Local GCM/Instance ID IPC. A device without a cloud connection has no registration token. */
final class CloudMessaging extends Endpoint {
    private static final String UNAVAILABLE = "SERVICE_NOT_AVAILABLE";
    private static final String REGISTRATION = "com.google.android.c2dm.intent.REGISTRATION";

    CloudMessaging(Context context, ServiceSpec spec) { super(context, spec, spec.descriptor); }

    static Intent unavailable(Context context, Intent request) {
        PendingIntent caller = request.getParcelableExtra("app");
        if (caller != null && (!context.getPackageName().equals(caller.getCreatorPackage())
                || caller.getCreatorUid() != android.os.Process.myUid())) {
            throw new SecurityException("Foreign registration request");
        }
        String id = request.getStringExtra("kid");
        String prefix = id != null && id.matches("\\|ID\\|[0-9a-zA-Z_.-]{1,128}\\|") ? id + ":" : "";
        return new Intent(REGISTRATION).setPackage(context.getPackageName()).putExtra("error", prefix + UNAVAILABLE);
    }

    // Keep only a bounded correlation ID and the return address. Do not retain client extras.
    static final class Registration {
        private final Context context;
        private final Messenger reply;
        private final Intent response;

        Registration(Context context, Intent request, Messenger reply) {
            this.context = context;
            this.response = unavailable(context, request);
            this.reply = reply != null ? reply : request.<Messenger>getParcelableExtra("google.messenger");
        }

        void send() throws RemoteException {
            if (reply == null) {
                context.sendBroadcast(response);
            } else {
                Message result = Message.obtain();
                result.obj = response;
                reply.send(result);
            }
        }
    }

    @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        if (code != 1) return false;
        Message request = data.readTypedObject(Message.CREATOR);
        data.enforceNoDataAvail();
        if (request == null) throw new IllegalArgumentException("Messaging request required");
        try {
            if (request.what == 0 && request.obj instanceof Intent) {
                new Registration(context, (Intent) request.obj, request.replyTo).send();
                return true;
            }
            Bundle envelope = request.getData();
            checkPackage(envelope.getString("pkg"));
            if (request.replyTo == null) throw new IllegalArgumentException("Messaging reply required");
            Message result = Message.obtain();
            result.what = request.what;
            result.arg1 = request.arg1;
            if (request.what == 1) {
                Bundle reply = new Bundle();
                reply.putString("error", UNAVAILABLE);
                result.getData().putBundle("data", reply);
            } else {
                // In particular, never report that a server acknowledged a message.
                result.getData().putBoolean("unsupported", true);
            }
            request.replyTo.send(result);
            return true;
        } finally {
            request.recycle();
        }
    }
}
