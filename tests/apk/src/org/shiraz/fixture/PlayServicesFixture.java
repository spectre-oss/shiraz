// SPDX-License-Identifier: GPL-3.0-only
package org.shiraz.fixture;

import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.content.pm.PackageManager;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;

/** Stock Android SDK client, with no compile-time reference to Shiraz or Play libraries. */
final class PlayServicesFixture implements ServiceConnection {
    private static final String PACKAGE = "com.google.android.gms";
    private static final String ACTION = PACKAGE + ".ads.identifier.service.START";
    private final Context app;
    private PlayServicesFixture(Context app) { this.app = app; }

    static void check(Context app) {
        String mode = System.getenv("SHIRAZ_FIXTURE_PLAY");
        if (mode == null) return;
        boolean enabled = "on".equals(mode);
        PackageManager manager = app.getPackageManager();
        try {
            if (manager.getPackageInfo(PACKAGE, PackageManager.GET_SIGNATURES).signatures.length != 0 || !enabled) {
                throw new AssertionError("Unexpected Play services identity");
            }
        } catch (PackageManager.NameNotFoundException missing) {
            if (enabled) throw new AssertionError(missing);
        }
        Intent intent = new Intent(ACTION).setPackage(PACKAGE);
        if ((manager.resolveService(intent, 0) != null) != enabled) throw new AssertionError("service discovery");
        if ((manager.resolveContentProvider(PACKAGE + ".chimera", 0) != null) != enabled) {
            throw new AssertionError("provider discovery");
        }
        if (enabled) {
            Bundle request = new Bundle();
            request.putString("serviceActionBundleKey", ACTION);
            Bundle result = app.getContentResolver().call(android.net.Uri.parse("content://" + PACKAGE + ".chimera"),
                    "serviceIntentCall", null, request);
            intent = result.getParcelable("serviceResponseIntentKey");
            if (intent == null || intent.getComponent() == null) throw new AssertionError("dynamic resolution");
        }
        PlayServicesFixture connection = new PlayServicesFixture(app);
        if (app.bindService(intent, connection, Context.BIND_AUTO_CREATE) != enabled) {
            throw new AssertionError("binding policy");
        }
        if (!enabled) {
            app.unbindService(connection);
            System.out.println("SHIRAZ_FIXTURE_PLAY_OFF_OK");
        }
    }

    @Override public void onServiceConnected(ComponentName name, IBinder service) {
        Parcel request = Parcel.obtain(), reply = Parcel.obtain();
        try {
            request.writeInterfaceToken(PACKAGE + ".ads.identifier.internal.IAdvertisingIdService");
            if (!PACKAGE.equals(name.getPackageName()) || !service.transact(1, request, reply, 0)) {
                throw new AssertionError("unavailable service");
            }
            reply.readException();
            if (!"00000000-0000-0000-0000-000000000000".equals(reply.readString())) {
                throw new AssertionError("unexpected ad identifier");
            }
        } catch (RemoteException failure) {
            throw new AssertionError(failure);
        } finally {
            request.recycle();
            reply.recycle();
            app.unbindService(this);
        }
        System.out.println("SHIRAZ_FIXTURE_PLAY_ON_OK");
    }

    @Override public void onServiceDisconnected(ComponentName name) { throw new AssertionError("unexpected death"); }
}
