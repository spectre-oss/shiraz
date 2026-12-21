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
        String internal = "SHIRAZ_INTERNAL_GOOGLE_SERVICES";
        if (System.getenv(internal) != null) throw new AssertionError("host switch leaked to app");
        try {
            android.system.Os.setenv(internal, enabled ? "0" : "1", true);
        } catch (android.system.ErrnoException error) { throw new AssertionError(error); }
        if (!"0".equals(System.getenv("SHIRAZ_SANDBOX_NETWORK"))) checkAppInternet();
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
        checkModule(app, enabled);
        int id = app.getResources().getIdentifier("shiraz_local_provider", "font", app.getPackageName());
        if (id == 0) throw new AssertionError("test font resource not packaged");
        try {
            android.graphics.Typeface local = app.getResources().getFont(id);
            if (!enabled || !local.isItalic() || !local.isBold()) throw new AssertionError("provider font");
        } catch (UnsupportedOperationException unavailable) {
            if (enabled) throw unavailable;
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

    private static final class Wrapper extends android.os.Binder {
        private final Context value;
        Wrapper(Context context) {
            value = context;
            attachInterface(null, PACKAGE + ".dynamic.IObjectWrapper");
        }
    }

    private static void checkModule(Context app, boolean enabled) {
        try {
            Context remote = app.createPackageContext(PACKAGE,
                    Context.CONTEXT_INCLUDE_CODE | Context.CONTEXT_IGNORE_SECURITY);
            if (!enabled || !remote.isRestricted()) throw new AssertionError("package context exposed");
            try {
                remote.getFilesDir();
                throw new AssertionError("shared files");
            } catch (SecurityException expected) { }
            String name = PACKAGE + ".measurement.dynamite";
            try (android.database.Cursor cursor = app.getContentResolver().query(
                    android.net.Uri.parse("content://" + PACKAGE + ".chimera/api/" + name), null, null, null, null)) {
                if (cursor == null || !cursor.moveToFirst() || cursor.getInt(0) != 186 || !cursor.isNull(2)) {
                    throw new AssertionError("module version or path");
                }
            }
            IBinder loader = (IBinder) remote.getClassLoader().loadClass(
                    PACKAGE + ".chimera.container.DynamiteLoaderImpl").newInstance();
            Parcel request = Parcel.obtain(), reply = Parcel.obtain();
            try {
                request.writeInterfaceToken(PACKAGE + ".dynamite.IDynamiteLoader");
                request.writeStrongBinder(new Wrapper(app));
                request.writeString(name);
                request.writeInt(1);
                if (!loader.transact(5, request, reply, 0)) throw new AssertionError("no local module loader");
                reply.readException();
                if (reply.readInt() != 186) throw new AssertionError("module unavailable");
            } finally { request.recycle(); reply.recycle(); }
        } catch (PackageManager.NameNotFoundException missing) {
            if (enabled) throw new AssertionError(missing);
        } catch (Exception error) { throw new AssertionError(error); }
        System.out.println("SHIRAZ_FIXTURE_MODULE_" + (enabled ? "LOCAL" : "OFF") + "_OK");
    }

    // Positive control for network traces. Shiraz's policy must not disable
    // ordinary APK sockets. No DNS, routable addresses or external peers.
    private static void checkAppInternet() {
        final Throwable[] error = new Throwable[1];
        Thread worker = new Thread(new Runnable() {
            @Override public void run() {
                try (java.net.ServerSocket local = new java.net.ServerSocket(0, 1, java.net.InetAddress.getLoopbackAddress());
                     java.net.Socket client = new java.net.Socket()) {
                    local.setSoTimeout(2000);
                    client.connect(local.getLocalSocketAddress(), 2000);
                    client.getOutputStream().write(42);
                    try (java.net.Socket received = local.accept()) {
                        received.setSoTimeout(2000);
                        if (received.getInputStream().read() != 42) throw new AssertionError("loopback payload");
                    }
                } catch (Throwable failure) { error[0] = failure; }
            }
        });
        worker.start();
        try { worker.join(6000); } catch (InterruptedException interrupted) { throw new AssertionError(interrupted); }
        if (worker.isAlive()) throw new AssertionError("loopback timeout");
        if (error[0] != null) throw new AssertionError(error[0]);
        System.out.println("SHIRAZ_FIXTURE_PLAY_LOOPBACK_OK");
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
