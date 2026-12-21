// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import android.os.Parcel;
import android.os.RemoteException;
import java.util.List;
import shiraz.internal.zxing.Result;

/** Vision and ML Kit share the same local reader with different Binder layouts. */
public class BarcodeCreator extends Endpoint {
    static final String VISION = "com.google.android.gms.vision.barcode.internal.client.INativeBarcodeDetector";
    static final String MLKIT = "com.google.mlkit.vision.barcode.aidls.IBarcodeScanner";
    private final boolean mlKit;

    public BarcodeCreator() { this(false); }

    BarcodeCreator(boolean mlKit) {
        super((mlKit ? MLKIT : VISION) + "Creator");
        this.mlKit = mlKit;
    }

    @Override boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
        if (code != 1 || response == null) return false;
        LocalObject.caller(data.readStrongBinder());
        SafeParcel options = SafeParcel.typed(data);
        data.enforceNoDataAvail();
        int formats = options == null ? 0 : options.integer(mlKit ? 1 : 2, 0);
        // microG's all-potential mode expands the set of decodable formats.
        if (mlKit && options != null && options.flag(2, false)) formats = 0;
        response.writeNoException();
        response.writeStrongBinder(new Detector(mlKit, formats));
        return true;
    }

    private static final class Detector extends Endpoint {
        private final boolean mlKit;
        private final BarcodeReader reader;
        private boolean ready;

        Detector(boolean mlKit, int formats) {
            super(mlKit ? MLKIT : VISION);
            this.mlKit = mlKit;
            reader = new BarcodeReader(formats);
            ready = !mlKit;
        }

        @Override synchronized boolean dispatch(int code, Parcel data, Parcel response) throws RemoteException {
            if (code < 1 || code > 3) return false;
            if (code == (mlKit ? 2 : 3)) {
                data.enforceNoDataAvail();
                close();
                return true;
            }
            if (mlKit && code == 1) {
                data.enforceNoDataAvail();
                ready = true;
                return true;
            }
            if (!ready) throw new IllegalStateException("Initialize barcode scanner first");
            if (response == null) return false;
            Object image = LocalObject.unwrap(data.readStrongBinder(), Object.class);
            SafeParcel meta = SafeParcel.required(data);
            data.enforceNoDataAvail();
            List<Result> results = reader.decode(image, meta, mlKit, code);
            response.writeNoException();
            response.writeInt(results.size());
            for (Result result : results) BarcodeResult.write(response, result, mlKit);
            return true;
        }
    }
}
