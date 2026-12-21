// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.content.Context;
import android.os.Bundle;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.os.RemoteException;
import java.util.ArrayList;
import static shiraz.runtime.gms.MapsCreator.API;

/** MapView and MapFragment have distinct AIDL lifecycle method numbers. */
final class MapSession extends Endpoint {
    private final MapDelegate map;
    private final boolean fragment;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final ArrayList<IBinder> ready = new ArrayList<IBinder>();
    private boolean created;
    private final Runnable deliver = new Runnable() {
        public void run() {
            if (!created || !map.isBinderAlive()) return;
            ArrayList<IBinder> pending = new ArrayList<IBinder>(ready);
            ready.clear();
            for (IBinder target : pending) {
                if (!created || !map.isBinderAlive()) return;
                try (Callback callback = new Callback(target, API + "IOnMapReadyCallback", 1)) {
                    callback.out.writeStrongBinder(map);
                    callback.send();
                } catch (RemoteException ignored) { }
            }
        }
    };

    MapSession(Context owner, boolean fragment, SafeParcel options) {
        super(API + (fragment ? "IMapFragmentDelegate" : "IMapViewDelegate"));
        this.fragment = fragment;
        map = new MapDelegate(owner, options);
    }

    private void create(Bundle state) {
        if (!created) map.restore(state);
        created = true;
        if (!ready.isEmpty()) main.post(deliver);
    }

    private void request(IBinder callback) {
        if (callback == null || ready.size() >= 128) throw new IllegalArgumentException("Invalid map ready callback");
        ready.add(callback);
        if (created && ready.size() == 1) main.post(deliver);
    }

    private void save(Parcel data, Parcel response) {
        Bundle state = data.readBundle();
        if (state == null) state = new Bundle();
        map.save(state);
        response.writeNoException();
        response.writeBundle(state);
    }

    @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        if (response == null) return false;
        if (fragment) {
            switch (code) {
                case 2:
                    LocalObject.caller(data.readStrongBinder());
                    map.configure(SafeParcel.typed(data));
                    map.restore(data.readBundle());
                    break;
                case 3: create(data.readBundle()); break;
                case 4:
                    data.readStrongBinder(); data.readStrongBinder();
                    create(data.readBundle());
                    response.writeNoException();
                    response.writeStrongBinder(new LocalObject(map.view));
                    break;
                case 7:
                    created = false;
                    main.removeCallbacks(deliver);
                    map.pause();
                    map.trim();
                    break;
                case 11:
                    response.writeNoException();
                    response.writeInt(created ? 1 : 0);
                    break;
                default:
                    int viewCode = code == 1 ? 1 : code <= 6 ? code - 2 : code - 3;
                    if (code < 1 || code > 16 || !view(viewCode, data, response)) return false;
            }
        } else if (!view(code, data, response)) return false;
        data.enforceNoDataAvail();
        return true;
    }

    private boolean view(int code, Parcel data, Parcel response) {
        switch (code) {
            case 1:
                response.writeNoException();
                response.writeStrongBinder(map);
                break;
            case 2: create(data.readBundle()); break;
            case 3: map.resume(); break;
            case 4: case 13: map.pause(); break;
            case 5: close(); break;
            case 6: map.trim(); break;
            case 7: save(data, response); break;
            case 8:
                response.writeNoException();
                response.writeStrongBinder(new LocalObject(map.view));
                break;
            case 9: request(data.readStrongBinder()); break;
            case 10: data.readBundle(); map.pause(); break;
            case 11: map.resume(); break;
            case 12: break;
            default: return false;
        }
        return true;
    }

    @Override public void close() {
        super.close();
        created = false;
        main.removeCallbacks(deliver);
        ready.clear();
        map.close();
    }
}
