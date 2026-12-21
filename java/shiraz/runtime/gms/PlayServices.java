// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.ComponentName;
import android.content.ContentProvider;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.ProviderInfo;
import android.content.pm.ResolveInfo;
import android.content.pm.ServiceInfo;
import android.content.pm.Signature;
import android.content.pm.SigningInfo;
import android.os.Bundle;
import shiraz.runtime.HostPackageManager;
import shiraz.runtime.RuntimeVersion;

/**
 * Opt-in service package for explicit Android IPC. Clients keep their own SDK
 * classes. This package has no Google signing certificate or system privileges.
 */
public final class PlayServices {
    public static final String PACKAGE = ServiceCatalog.PACKAGE;
    public static final String LABEL = "Shiraz Play services";
    // Outside the host package registry's assignment range. This metadata
    // value is never used to authorize an IPC sender.
    public static final int UID = 20000;
    private static volatile Boolean hostPolicy;

    private PlayServices() {}

    /** Capture the launch decision before loading any application classes. The
     * process environment and application-owned preferences are not policy. */
    public static synchronized void initialize(java.util.Properties metadata) {
        if (hostPolicy == null) {
            hostPolicy = metadata != null && "true".equals(metadata.getProperty("runtime.googleServices"));
        }
    }

    public static boolean enabled() { return Boolean.TRUE.equals(hostPolicy); }

    public static boolean available(Context context) {
        if (!enabled() || PACKAGE.equals(context.getPackageName())) return false;
        PackageManager manager = context.getPackageManager();
        return manager instanceof HostPackageManager && ((HostPackageManager) manager).hasLocalPlayServices();
    }

    public static boolean targeted(Intent intent) {
        ComponentName component = intent.getComponent();
        return PACKAGE.equals(intent.getPackage()) || component != null && PACKAGE.equals(component.getPackageName());
    }

    public static Context packageContext(Context caller, int flags) throws PackageManager.NameNotFoundException {
        if (!available(caller)) throw new PackageManager.NameNotFoundException(PACKAGE);
        boolean code = (flags & Context.CONTEXT_INCLUDE_CODE) != 0;
        if (code && (flags & Context.CONTEXT_IGNORE_SECURITY) == 0) {
            throw new SecurityException("Play services uses a distinct application identity");
        }
        return new PlayPackageContext(caller, code, null);
    }

    public static ApplicationInfo application(int flags) {
        ApplicationInfo info = new ApplicationInfo();
        info.name = info.packageName = info.processName = PACKAGE;
        info.uid = UID;
        info.enabled = true;
        info.nonLocalizedLabel = LABEL;
        info.minSdkVersion = 21;
        info.targetSdkVersion = android.os.Build.VERSION.SDK_INT;
        if ((flags & PackageManager.GET_META_DATA) != 0) {
            info.metaData = new Bundle();
            info.metaData.putString("shiraz.services.implementation", "local");
            info.metaData.putString("shiraz.services.version", RuntimeVersion.get());
        }
        return info;
    }

    public static PackageInfo info(int flags) {
        PackageInfo info = new PackageInfo();
        info.packageName = PACKAGE;
        info.applicationInfo = application(flags);
        info.setLongVersionCode(ServiceCatalog.PROTOCOL);
        info.versionName = "Shiraz " + RuntimeVersion.get();
        if ((flags & PackageManager.GET_SIGNATURES) != 0) info.signatures = new Signature[0];
        if ((flags & PackageManager.GET_SIGNING_CERTIFICATES) != 0) info.signingInfo = new SigningInfo();
        if ((flags & PackageManager.GET_GIDS) != 0) info.gids = new int[0];
        if ((flags & PackageManager.GET_SERVICES) != 0) {
            info.services = new ServiceInfo[ServiceCatalog.SERVICES.length];
            for (int i = 0; i < info.services.length; i++) {
                info.services[i] = service(ServiceCatalog.SERVICES[i], flags);
            }
        }
        if ((flags & PackageManager.GET_PROVIDERS) != 0) {
            info.providers = new ProviderInfo[ServiceProvider.AUTHORITIES.length];
            for (int i = 0; i < info.providers.length; i++) {
                info.providers[i] = providerInfo(ServiceProvider.AUTHORITIES[i], flags);
            }
        }
        return info;
    }

    private static ServiceInfo service(ServiceSpec spec, int flags) {
        ServiceInfo info = new ServiceInfo();
        info.packageName = info.processName = PACKAGE;
        info.applicationInfo = application(flags);
        info.name = spec.component.getClassName();
        info.nonLocalizedLabel = LABEL;
        info.exported = true;
        if ((flags & PackageManager.GET_META_DATA) != 0) {
            info.metaData = new Bundle();
            info.metaData.putInt("shiraz.services.id", spec.id);
            info.metaData.putBoolean("shiraz.services.available", !spec.disabled);
            info.metaData.putString("shiraz.services.interface", spec.descriptor);
        }
        return info;
    }

    public static ServiceInfo service(ComponentName component, int flags) throws PackageManager.NameNotFoundException {
        ServiceSpec spec = ServiceSpec.resolve(new Intent().setComponent(component));
        if (spec == null) throw new PackageManager.NameNotFoundException(component.flattenToString());
        return service(spec, flags);
    }

    public static ResolveInfo resolve(Intent intent, int flags) {
        ServiceSpec spec = ServiceSpec.resolve(intent);
        if (spec == null || (flags & PackageManager.MATCH_SYSTEM_ONLY) != 0) return null;
        ResolveInfo result = new ResolveInfo();
        result.serviceInfo = service(spec, flags);
        result.isDefault = true;
        result.match = IntentFilter.MATCH_CATEGORY_EMPTY + IntentFilter.MATCH_ADJUSTMENT_NORMAL;
        if ((flags & PackageManager.GET_RESOLVED_FILTER) != 0) {
            result.filter = new IntentFilter();
            for (String action : spec.actions) result.filter.addAction(action);
            result.filter.addCategory(Intent.CATEGORY_DEFAULT);
        }
        return result;
    }

    public static ProviderInfo providerInfo(String authority, int flags) {
        int index = ServiceProvider.index(authority);
        if (index < 0) return null;
        ProviderInfo info = new ProviderInfo();
        info.name = "shiraz.runtime.gms.ServiceProvider" + index;
        info.authority = authority;
        info.packageName = info.processName = PACKAGE;
        info.exported = true;
        info.applicationInfo = application(flags);
        return info;
    }

    public static ProviderInfo providerInfo(ComponentName component, int flags) throws PackageManager.NameNotFoundException {
        for (String authority : ServiceProvider.AUTHORITIES) {
            ProviderInfo info = providerInfo(authority, flags);
            if (info.name.equals(component.getClassName())) return info;
        }
        throw new PackageManager.NameNotFoundException(component.flattenToString());
    }

    public static ContentProvider provider(Context context, String authority) {
        return ServiceProvider.index(authority) >= 0 && available(context)
                ? new ServiceProvider(context, authority) : null;
    }
}
