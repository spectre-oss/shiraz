// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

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
            Endpoint endpoint = create(spec);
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
        if ("Phenotype".equals(spec.name)) return new Phenotype(context, spec);
        if ("UsageReporting".equals(spec.name) || "ClientTelemetry".equals(spec.name) || "Clearcut".equals(spec.name)) return new Diagnostics(context, spec);
        if ("ModuleInstall".equals(spec.name)) return new ModuleInstall(context, spec);
        if ("FusedLocation".equals(spec.name)) return new FusedLocation(context, spec);
        if ("Blockstore".equals(spec.name)) return new Blockstore(context, spec);
        return new IdentityService(context, spec);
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

    @Override public void close() {
        for (Link link : active) link.release();
        active.clear();
    }
}
