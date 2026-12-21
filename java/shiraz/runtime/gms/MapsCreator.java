// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.app.ActivityThread;
import android.content.Context;
import android.content.res.Resources;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.os.IBinder;
import android.os.Parcel;
import android.os.RemoteException;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;

/** Entry point for the in-process Maps v2 module and remote-context clients. */
public final class MapsCreator extends Endpoint {
    static final String MAPS = "com.google.android.gms.maps.";
    static final String API = MAPS + "internal.";
    static final String MODEL = MAPS + "model.internal.";
    static final String ENTRY = API + "CreatorImpl";

    private Context app;
    private Resources resources;

    public MapsCreator() { super(API + "ICreator"); }

    private void remember(Context caller) {
        Context application = caller.getApplicationContext();
        app = application != null ? application : caller;
        resources = app.getResources();
    }

    @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        if (code < 1 || code > 10 || response == null) return false;
        IBinder result = null;
        switch (code) {
            case 1: case 6:
                Object wrapped = LocalObject.unwrap(data.readStrongBinder(), Object.class);
                if (wrapped instanceof Resources && app == null) resources = (Resources) wrapped;
                if (code == 6) data.readInt();
                break;
            case 2: case 3:
                Context owner = LocalObject.caller(data.readStrongBinder());
                remember(owner);
                result = new MapSession(owner, code == 2, code == 3 ? SafeParcel.typed(data) : null);
                break;
            case 4: result = new CameraFactory(); break;
            case 5: result = new Images(); break;
            case 7: case 8:
                // No panorama service or online imagery. Do not retain location or options.
                data.readStrongBinder();
                if (code == 7) SafeParcel.typed(data);
                break;
            case 9: break;
            case 10:
                // logInitialization carries a renderer preference. Never log or transmit it.
                remember(LocalObject.caller(data.readStrongBinder()));
                data.readInt();
                break;
            default: return false;
        }
        data.enforceNoDataAvail();
        response.writeNoException();
        if (code == 9) response.writeInt(1); // legacy 2D
        else if (code != 1 && code != 6 && code != 10) response.writeStrongBinder(result);
        return true;
    }

    private static final class CameraFactory extends Endpoint {
        CameraFactory() { super(API + "ICameraUpdateFactoryDelegate"); }
        @Override boolean dispatch(int code, Parcel data, Parcel response) {
            if (code < 1 || code > 11 || response == null) return false;
            MapCamera.Change update = new MapCamera.Change(code, data);
            data.enforceNoDataAvail();
            response.writeNoException();
            response.writeStrongBinder(new LocalObject(update));
            return true;
        }
    }

    static final class Icon {
        final Bitmap image;
        final float hue;

        Icon(Bitmap image, float hue) {
            this.image = image;
            this.hue = (float) MapCamera.wrap(MapCamera.finite(hue), 360);
        }

        static Icon read(IBinder value) throws RemoteException {
            return LocalObject.unwrap(value, Icon.class);
        }
    }

    private final class Images extends Endpoint {
        Images() { super(MODEL + "IBitmapDescriptorFactoryDelegate"); }

        private Bitmap file(Context owner, String name, int code) {
            if (name == null || name.isEmpty() || name.length() > 4096 || name.indexOf('\\') >= 0
                    || name.indexOf('\0') >= 0 || name.contains("..")) return null;
            if (code == 7) {
                File path = new File(name);
                if (!path.isAbsolute() || owner == null || !owner.getFilesDir().equals(path.getParentFile())) {
                    return null;
                }
                name = path.getName();
            }
            if (name.startsWith("/") || (code != 2 && (owner == null || name.indexOf('/') >= 0))) return null;
            try (InputStream stream = code == 2 ? resources.getAssets().open(name) : owner.openFileInput(name)) {
                return BitmapFactory.decodeStream(stream);
            } catch (IOException | SecurityException e) {
                return null;
            }
        }

        @Override boolean dispatch(int code, Parcel data, Parcel response) {
            if (code < 1 || code > 7 || response == null) return false;
            Context owner = app != null ? app : ActivityThread.currentApplication();
            if (owner != null && app == null) remember(owner);
            Bitmap image = null;
            float hue = 0;
            switch (code) {
                case 1:
                    int id = data.readInt();
                    if (resources != null) {
                        try { image = BitmapFactory.decodeResource(resources, id); }
                        catch (Resources.NotFoundException ignored) { }
                    }
                    break;
                case 2: case 3: case 7:
                    String name = data.readString();
                    if (code != 2 || resources != null) image = file(owner, name, code);
                    break;
                case 4: break;
                case 5: hue = data.readFloat(); break;
                case 6: image = data.readTypedObject(Bitmap.CREATOR); break;
                default: return false;
            }
            data.enforceNoDataAvail();
            response.writeNoException();
            response.writeStrongBinder(image != null || code == 4 || code == 5
                    ? new LocalObject(new Icon(image, hue)) : null);
            return true;
        }
    }
}
