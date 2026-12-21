// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.ComponentName;
import android.content.Intent;
import java.util.Set;

/** One local binding contract from the shared, build-time registry. */
final class ServiceSpec {
    final String name;
    final int id;
    final String descriptor;
    final ComponentName component;
    final String[] actions;
    final String[] features;
    final long[] versions;
    final boolean disabled;

    static ServiceSpec disabled(int id, String[] actions) {
        return new ServiceSpec("Disabled" + id, id, Broker.BROKER, actions, new String[0], new long[0]);
    }

    ServiceSpec(String name, int id, String descriptor, String[] actions, String[] features, long[] versions) {
        this.name = name;
        this.id = id;
        this.descriptor = descriptor;
        this.disabled = Broker.BROKER.equals(descriptor);
        this.actions = actions;
        this.features = features;
        this.versions = versions;
        // Legacy GoogleAuthUtil targets the component by name, without an intent action.
        String componentName = "GetToken".equals(name) ? "com.google.android.gms.auth.GetToken"
                : "shiraz.runtime.gms." + name + "Service";
        this.component = new ComponentName(ServiceCatalog.PACKAGE, componentName);
    }

    private boolean matches(String action) {
        for (String candidate : actions) if (candidate.equals(action)) return true;
        return false;
    }

    static ServiceSpec resolve(Intent intent) {
        ComponentName target = intent.getComponent();
        if (intent.getPackage() != null && !ServiceCatalog.PACKAGE.equals(intent.getPackage())) return null;
        if (target == null) {
            if (intent.getData() != null || intent.getType() != null) return null;
            Set<String> categories = intent.getCategories();
            if (categories != null) for (String value : categories) {
                if (!Intent.CATEGORY_DEFAULT.equals(value)) return null;
            }
        }
        for (ServiceSpec spec : ServiceCatalog.SERVICES) {
            if (target != null && !spec.component.equals(target)) continue;
            if ((target != null && intent.getAction() == null) || spec.matches(intent.getAction())) return spec;
        }
        return null;
    }
}
