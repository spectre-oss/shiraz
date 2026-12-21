// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.os.Handler;
import java.util.ArrayList;
import java.util.concurrent.Executor;

/** Owned by one HostServices session. Dispatch is asynchronous even for local services. */
public final class PlayBindings implements AutoCloseable {
    private final Context context;
    private final Handler main;
    private final ArrayList<Link> active = new ArrayList<Link>();
    private WearData wear;
    private int registrations;
    private boolean closed;

    public PlayBindings(Context context, Handler main) {
        this.context = context;
        this.main = main;
    }

    private final class Link implements Runnable {
        final ServiceConnection connection;
        final Endpoint root;
        final Executor executor;

        Link(ServiceConnection connection, ServiceSpec spec, Executor executor) {
            this.connection = connection;
            this.executor = executor;
            Endpoint endpoint = spec.disabled ? null : create(spec);
            this.root = spec.id == 0 ? endpoint : new Broker(context, spec, endpoint);
        }

        @Override public void run() {
            if (!root.isBinderAlive()) return;
            if (executor == null) deliver();
            else executor.execute(new Runnable() {
                @Override public void run() { deliver(); }
            });
        }

        void deliver() {
            if (root.isBinderAlive()) connection.onServiceConnected(root.spec.component, root);
        }

        void release() {
            main.removeCallbacks(this);
            root.close();
        }
    }

    private Endpoint create(ServiceSpec spec) {
        switch (spec.name) {
            case "Wearable":
                if (wear == null) wear = new WearData(context);
                return new Wearable(context, spec, wear);
            case "Phenotype": return new Phenotype(context, spec);
            case "OssLicenses": return new Licenses(context, spec);
            case "DynamicLinks": case "AppInvite": return new Links(context, spec);
            case "Measurement": case "Feedback": case "BootCount": case "PlayLog":
            case "UsageReporting": case "ClientTelemetry": case "Clearcut":
                return new Diagnostics(context, spec);
            case "ModuleInstall": return new ModuleInstall(context, spec);
            case "FusedLocation": return new FusedLocation(context, spec);
            case "LocationReporting": case "LocationSharingReporter":
            case "LocationHistory": case "SemanticLocation": return new LocationPrivacy(context, spec);
            case "LightIndex": case "AppDataSearch": return new AppDataSearch(context, spec);
            case "Blockstore": return new Blockstore(context, spec);
            case "AdvertisingId": case "AppSet": case "PseudonymousId": case "Common":
                return new IdentityService(context, spec);
            case "CloudMessaging": return new CloudMessaging(context, spec);
            case "SignIn": case "GoogleSignIn": case "IdentitySignIn": case "Authorization":
            case "Credentials": case "AuthProxy": case "GoogleAuth": case "AccountData":
            case "GetToken": case "SmsRetriever": case "Checkin": case "LanguageProfile": case "WorkAccount":
                return new Accounts(context, spec);
            default: throw new IllegalStateException("Unknown service contract " + spec.name);
        }
    }

    /** Legacy Instance ID uses startService and a correlation ID instead of a binding. */
    public synchronized ComponentName start(Intent intent) {
        if (closed || !PlayServices.available(context) || !PlayServices.targeted(intent)) return null;
        ServiceSpec spec = ServiceSpec.resolve(intent);
        if (spec == null || !"CloudMessaging".equals(spec.name) || intent.getAction() == null) return null;
        if (registrations >= 128) throw new IllegalStateException("Registration queue limit");
        final CloudMessaging.Registration request = new CloudMessaging.Registration(context, intent, null);
        if (!main.postDelayed(new Runnable() {
            @Override public void run() {
                synchronized (PlayBindings.this) {
                    if (closed) return;
                    registrations--;
                }
                try { request.send(); }
                catch (android.os.RemoteException gone) { /* The requester has disconnected. */ }
            }
        }, this, 0)) throw new IllegalStateException("Play services main looper has stopped");
        registrations++;
        return spec.component;
    }

    public boolean bind(Intent intent, ServiceConnection connection, Executor executor) {
        if (!PlayServices.available(context) || !PlayServices.targeted(intent)) return false;
        ServiceSpec spec = ServiceSpec.resolve(intent);
        if (spec == null) return false;
        for (Link link : active) {
            if (link.connection == connection && link.root.spec == spec) return true;
        }
        if (active.size() >= 128) throw new IllegalStateException("Play services binding limit");
        Link link = new Link(connection, spec, executor);
        active.add(link);
        if (main.post(link)) return true;
        active.remove(link);
        link.release();
        throw new IllegalStateException("Play services main looper has stopped");
    }

    public boolean contains(ServiceConnection connection) {
        for (Link link : active) if (link.connection == connection) return true;
        return false;
    }

    public void unbind(ServiceConnection connection) {
        for (int i = active.size() - 1; i >= 0; i--) {
            if (active.get(i).connection == connection) active.remove(i).release();
        }
    }

    @Override public synchronized void close() {
        closed = true;
        main.removeCallbacksAndMessages(this);
        registrations = 0;
        for (Link link : active) link.release();
        active.clear();
    }
}
