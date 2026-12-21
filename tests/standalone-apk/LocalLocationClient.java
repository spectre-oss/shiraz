// SPDX-License-Identifier: GPL-3.0-only
package org.shiraz.standalone;

import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.ServiceConnection;
import android.content.pm.PackageManager;
import android.location.Location;
import android.os.Binder;
import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;

/** An independent stock SDK client for a brokered Play service in the shipped binary. */
final class LocalLocationClient extends Binder implements ServiceConnection {
    static final String GMS = "com.google.android.gms";
    private static final String ACTION = "com.google.android.location.internal.GoogleLocationManagerService.START";
    private final Context app;
    private boolean called;

    private LocalLocationClient(Context app) {
        this.app = app;
    }

    static void run(Context context) {
        String mode = System.getenv("SHIRAZ_FIXTURE_PLAY");
        if (mode == null) return;
        boolean enabled = "on".equals(mode);
        LocalLocationClient client = new LocalLocationClient(context);
        Intent intent = new Intent(ACTION).setPackage(GMS);
        try {
            context.getPackageManager().getPackageInfo(GMS, 0);
            if (!enabled) throw new AssertionError("Play services visible by default");
        } catch (PackageManager.NameNotFoundException missing) {
            if (enabled) throw new AssertionError(missing);
        }
        if (context.bindService(intent, client, Context.BIND_AUTO_CREATE) != enabled)
            throw new AssertionError("Unexpected bind result");
        if (!enabled) {
            context.unbindService(client);
            System.out.println("SHIRAZ_STANDALONE_PLAY_OFF_OK");
        }
    }

    @Override public void onServiceConnected(ComponentName name, IBinder broker) {
        Parcel request = Parcel.obtain(), reply = Parcel.obtain();
        try {
            request.writeInterfaceToken(GMS + ".common.internal.IGmsServiceBroker");
            request.writeStrongBinder(this);
            request.writeInt(1);
            request.writeInt(0xffff4f45);
            int header = request.dataPosition();
            request.writeInt(0);
            request.writeInt(0x40001);
            request.writeInt(6);
            request.writeInt(0x40002);
            request.writeInt(23);
            request.writeInt(0xffff0004);
            int string = request.dataPosition();
            request.writeInt(0);
            request.writeString(app.getPackageName());
            int end = request.dataPosition();
            request.setDataPosition(header);
            request.writeInt(end - header - 4);
            request.setDataPosition(string);
            request.writeInt(end - string - 4);
            request.setDataPosition(end);
            if (!broker.transact(46, request, reply, 0)) throw new AssertionError("broker unavailable");
            reply.readException();
            if (!called) throw new AssertionError("no service callback");
        } catch (RemoteException error) {
            throw new AssertionError(error);
        } finally {
            reply.recycle();
            request.recycle();
            app.unbindService(this);
        }
    }

    @Override protected boolean onTransact(int code, Parcel data, Parcel response, int flags) throws RemoteException {
        data.enforceInterface(GMS + ".common.internal.IGmsCallbacks");
        if (code != 1 || data.readInt() != 0 || called) throw new AssertionError("broker status");
        called = true;
        IBinder location = data.readStrongBinder();
        Parcel request = Parcel.obtain(), reply = Parcel.obtain();
        try {
            request.writeInterfaceToken(GMS + ".location.internal.IGoogleLocationManagerService");
            if (!location.transact(7, request, reply, 0)) throw new AssertionError("last location unavailable");
            reply.readException();
            Location fix = reply.readInt() == 0 ? null : Location.CREATOR.createFromParcel(reply);
            if (fix == null || !fix.isFromMockProvider() || fix.getLatitude() != 29.61 || fix.getLongitude() != 52.51)
                throw new AssertionError("unexpected simulated location");
            response.writeNoException();
            System.out.println("SHIRAZ_STANDALONE_PLAY_ON_OK");
            return true;
        } finally {
            request.recycle();
            reply.recycle();
        }
    }

    @Override public void onServiceDisconnected(ComponentName name) { throw new AssertionError("service died"); }
}
