// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import static shiraz.runtime.gms.PlayServicesSmoke.*;

import android.accounts.Account;
import android.content.ComponentName;
import android.content.Intent;
import android.os.BadParcelableException;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.Message;
import android.os.Messenger;
import android.os.Parcel;
import android.os.RemoteException;
import java.io.File;
import java.nio.file.Files;

/** Offline clients must finish their requests without leaking account, SIM or SMS information. */
public final class PlayAccountsSmoke {
    private static final String DATA = GMS + ".auth.account.data.";
    private static final String REGISTER = "com.google.android.c2dm.intent.REGISTER";

    private static void withOptions(IBinder service, int code, Sink callback) throws RemoteException {
        int count = callback.calls;
        try (Call c = new Call(service)) {
            c.data.writeStrongBinder(callback);
            int options = object(c.data);
            string(c.data, 5, "ignored");
            end(c.data, options);
            c.send(code);
        }
        check(callback.calls == count + 1, "callback must complete exactly once");
    }

    private static void signIn(Client client) throws Exception {
        try (Link link = new Link(client, GMS + ".signin.service.START")) {
            IBinder service = connect(link.await(), 44, APP, 0, null);
            Sink callback = new Sink(GMS + ".signin.internal.ISignInCallbacks") {
                @Override void accept(int code, Parcel p) {
                    check(code == 8, "sign in result");
                    SafeParcel response = SafeParcel.required(p);
                    check(response.object(2).integer(2, 0) == 4 && response.object(3) == null, "signed out");
                }
            };
            try (Call c = new Call(service)) {
                int request = object(c.data);
                integer(c.data, 1, 1);
                end(c.data, request);
                c.data.writeStrongBinder(callback);
                c.send(12);
                check(callback.calls == 1, "sign-in finished");
            }
        }
        try (Link link = new Link(client, GMS + ".auth.api.signin.service.START")) {
            IBinder service = connect(link.await(), 91, APP, 0, null);
            Sink callback = new Sink(GMS + ".auth.api.signin.internal.ISignInCallbacks") {
                @Override void accept(int code, Parcel p) {
                    check(code == 100 + calls, "auth callback");
                    if (code == 101) check(p.readInt() == 0, "no Google account");
                    status(p, code == 102 ? 0 : 4);
                }
            };
            for (int i = 101; i <= 103; i++) withOptions(service, i, callback);
        }
        try (Link link = new Link(client, GMS + ".auth.api.identity.service.signin.START")) {
            IBinder service = connect(link.await(), 212, APP, 0, "auth_api_credentials_sign_out");
            withOptions(service, 4, new Sink(GMS + ".auth.api.identity.internal.IGetPhoneNumberHintIntentCallback") {
                @Override void accept(int code, Parcel p) {
                    status(p, 16);
                    check(code == 1 && p.readInt() == 0, "no phone data");
                }
            });
        }
        try (Link link = new Link(client, GMS + ".auth.api.identity.service.authorization.START")) {
            IBinder service = connect(link.await(), 219, APP, 0, null);
            withOptions(service, 1, new Sink(GMS + ".auth.api.identity.internal.IAuthorizationCallback") {
                @Override void accept(int code, Parcel p) {
                    status(p, 4);
                    check(code == 1 && p.readInt() == 0, "no authorization");
                }
            });
        }
    }

    private static void accounts(Client client) throws Exception {
        try (Link link = new Link(client, GMS + ".auth.account.authapi.START")) {
            IBinder service = connect(link.await(), 224, APP, 0, "google_auth_service_accounts");
            withOptions(service, 5, new Sink(DATA + "IGetAccountsCallback") {
                @Override void accept(int code, Parcel p) {
                    status(p, 0);
                    check(code == 2 && p.createTypedArrayList(Account.CREATOR).isEmpty(), "no accounts");
                }
            });
            withOptions(service, 4, new Sink(DATA + "IGetAccountChangeEventsCallback") {
                @Override void accept(int code, Parcel p) {
                    status(p, 0);
                    check(code == 2 && SafeParcel.required(p).objects(2).isEmpty(), "empty account history");
                }
            });
            Sink callback = new Sink(DATA + "IGetTokenWithDetailsCallback") {
                @Override void accept(int code, Parcel p) {
                    status(p, 4);
                    check(code == 2 && p.readBundle().isEmpty(), "no token");
                }
            };
            try (Call c = new Call(service)) {
                c.data.writeStrongBinder(callback);
                c.data.writeTypedObject(new Account("guest@example.invalid", "com.google"), 0);
                c.data.writeString("oauth2:email");
                Bundle request = new Bundle();
                request.putString("clientPackageName", APP);
                c.data.writeBundle(request);
                c.send(1);
                check(callback.calls == 1, "no account result");
            }
        }
        try (Link link = new Link(client, GMS + ".auth.account.data.service.START")) {
            IBinder service = connect(link.await(), 153, APP, 0, null);
            Sink callback = new Sink(DATA + "IDeviceManagementInfoCallback") {
                @Override void accept(int code, Parcel p) {
                    status(p, 0);
                    check(code == 1 && SafeParcel.required(p).integer(3, -1) == 0, "unmanaged");
                }
            };
            try (Call c = new Call(service)) {
                c.data.writeStrongBinder(callback);
                c.data.writeInt(0);
                c.send(1);
                check(callback.calls == 1, "management result");
            }
        }
        Intent token = new Intent().setComponent(new ComponentName(GMS, GMS + ".auth.GetToken"));
        try (Link link = new Link(client, token)) {
            IBinder service = link.await();
            check("com.google.android.auth.IAuthManagerService".equals(service.getInterfaceDescriptor()), "legacy auth");
            try (Call c = new Call(service)) {
                c.data.writeBundle(new Bundle());
                Bundle result = c.send(6).readBundle();
                check(result.getParcelableArray("accounts").length == 0, "no legacy accounts");
            }
            try (Call c = new Call(service)) {
                c.data.writeString("guest@example.invalid");
                c.data.writeString("oauth2:email");
                c.data.writeBundle(null);
                Bundle result = c.send(1).readBundle();
                check("BadAuthentication".equals(result.getString("Error")) && !result.containsKey("authtoken"), "no session");
            }
            try (Call c = new Call(service)) {
                Bundle forged = new Bundle();
                forged.putString("androidPackageName", "another.app");
                c.data.writeBundle(forged);
                c.send(6);
                throw new AssertionError("caller impersonation");
            } catch (SecurityException expected) { }
        }
    }

    private static void device(Client client) throws Exception {
        try (Link link = new Link(client, GMS + ".checkin.START")) {
            IBinder service = connect(link.await(), 130, APP, 0, null);
            try (Call c = new Call(service)) { check(c.send(1).readString() == null, "device info"); }
            try (Call c = new Call(service)) { check(c.send(2).readLong() == 0L, "last registration"); }
            try (Call c = new Call(service)) { check(c.send(3).readString() == null, "SIM operator"); }
        }
        try (Link link = new Link(client, GMS + ".auth.service.START")) {
            IBinder service = connect(link.await(), 16, APP, 0, null);
            withOptions(service, 1, new Sink(GMS + ".auth.api.internal.IAuthCallbacks") {
                @Override void accept(int code, Parcel p) {
                    SafeParcel result = SafeParcel.required(p);
                    check(code == 1 && result.integer(1, 0) == 4 && result.integer(3, -1) == 0
                            && result.bytes(5) == null, "refuse proxy");
                }
            });
        }
        try (Link link = new Link(client, GMS + ".auth.api.phone.service.SmsRetrieverApiService.START")) {
            IBinder service = connect(link.await(), 126, APP, 0, null);
            Sink callback = new Sink(GMS + ".auth.api.phone.internal.ISmsRetrieverResultCallback") {
                @Override void accept(int code, Parcel p) {
                    status(p, 36501);
                    check(code == 1, "SMS unavailable");
                }
            };
            for (int i = 1; i <= 2; i++) try (Call c = new Call(service)) {
                if (i == 2) c.data.writeString(null);
                c.data.writeStrongBinder(callback);
                c.send(i);
            }
            check(callback.calls == 2, "retriever complete");
        }
        try (Link link = new Link(client, GMS + ".auth.api.credentials.service.START")) {
            IBinder service = connect(link.await(), 68, APP, 0, null);
            Sink callback = new Sink(GMS + ".auth.api.credentials.internal.ICredentialsCallbacks") {
                String previous;
                @Override void accept(int code, Parcel p) {
                    if (code == 1) {
                        status(p, 4);
                        check(p.readInt() == 0, "no credential");
                    } else if (code == 2) {
                        status(p, 16);
                    } else {
                        status(p, 0);
                        String candidate = p.readString();
                        check(code == 3 && candidate.length() == 20 && !candidate.equals(previous)
                                && candidate.matches(".*[A-Z].*") && candidate.matches(".*[a-z].*")
                                && candidate.matches(".*[2-9].*") && candidate.matches(".*[-._!].*"), "local generator");
                        previous = candidate;
                    }
                }
            };
            for (int i : new int[]{1, 2, 5, 5}) withOptions(service, i, callback);
        }
    }

    private static final class Receiver extends Handler {
        int calls;
        Message last;
        @Override public void handleMessage(Message incoming) {
            calls++;
            last = Message.obtain(incoming);
            check(last.sendingUid == android.os.Process.myUid(), "verified sender");
        }
        void checkCount(int count) {
            Looper.myLooper().shirazDispatchDue(100);
            check(calls == count, "message delivery " + calls + " vs " + count);
        }
    }

    private static void messaging(Client client, Receiver receiver) throws Exception {
        Messenger inbound = new Messenger(receiver);
        Message forged = Message.obtain();
        forged.arg1 = 90;
        forged.sendingUid = 123;
        forged.replyTo = inbound;
        try (Call c = new Call(inbound.getBinder())) {
            c.data.writeTypedObject(forged, 0);
            check(c.remote.transact(1, c.data, null, IBinder.FLAG_ONEWAY), "messenger transport");
        }
        receiver.checkCount(1);
        check(receiver.last.arg1 == 90 && inbound.equals(receiver.last.replyTo), "sender reply address");
        Message cycle = Message.obtain();
        cycle.obj = cycle;
        Parcel p = Parcel.obtain();
        try {
            p.writeParcelable(cycle, 0);
            throw new AssertionError("cycle not rejected");
        } catch (BadParcelableException expected) { }
        finally { p.recycle(); }
        Intent request = new Intent(REGISTER).setPackage(GMS).putExtra("google.messenger", inbound)
                .putExtra("kid", "|ID|19|");
        try (Link link = new Link(client, REGISTER)) {
            Messenger channel = new Messenger(link.await());
            Message rpc = Message.obtain();
            rpc.arg1 = 490;
            rpc.what = 1;
            rpc.replyTo = inbound;
            rpc.getData().putString("pkg", APP);
            rpc.getData().putBundle("data", new Bundle());
            channel.send(rpc);
            receiver.checkCount(2);
            Bundle result = receiver.last.getData().getBundle("data");
            check("SERVICE_NOT_AVAILABLE".equals(result.getString("error")) && result.size() == 1
                    && receiver.last.arg1 == 490, "cloud registration unavailable");
            rpc.what = 2;
            channel.send(rpc);
            receiver.checkCount(3);
            check(receiver.last.getData().getBoolean("unsupported"), "no cloud acknowledgement");
            rpc.getData().putString("pkg", "another.app");
            try {
                channel.send(rpc);
                throw new AssertionError("registration impersonation");
            } catch (SecurityException expected) { }
            Message legacy = Message.obtain();
            legacy.obj = request;
            channel.send(legacy);
            receiver.checkCount(4);
            check("|ID|19|:SERVICE_NOT_AVAILABLE".equals(((Intent) receiver.last.obj).getStringExtra("error")), "legacy correlation");
        }
        check(client.startService(request) != null && receiver.calls == 4, "legacy start");
        request.putExtra("kid", "|ID|20|");
        receiver.checkCount(5);
        Intent response = (Intent) receiver.last.obj;
        check("|ID|19|:SERVICE_NOT_AVAILABLE".equals(response.getStringExtra("error"))
                && APP.equals(response.getPackage()) && !response.hasExtra("registration_id"), "legacy response snapshot");
        check(client.startService(request) != null, "registration pending at shutdown");
    }

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        File dir = Files.createTempDirectory(new File("build").toPath(), "play-account-").toFile();
        Receiver receiver = new Receiver();
        try {
            try (Client client = new Client(dir)) {
                signIn(client);
                accounts(client);
                device(client);
                messaging(client, receiver);
            }
            receiver.checkCount(5);
        } finally {
            Looper.shirazShutdownMain();
            for (File f : dir.listFiles()) Files.delete(f.toPath());
            Files.delete(dir.toPath());
        }
        System.out.println("PLAY_ACCOUNTS_OK");
    }
}
