// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import static shiraz.runtime.gms.PlayServicesSmoke.*;

import android.accounts.Account;
import android.content.Context;
import android.content.Intent;
import android.database.Cursor;
import android.content.IntentFilter;
import android.net.Uri;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Looper;
import com.google.android.gms.appset.AppSetIdRequestParams;
import com.google.android.gms.appset.AppSetInfoParcel;
import com.google.android.gms.appdatasearch.*;
import com.google.android.gms.appdatasearch.internal.IAppDataSearch;
import com.google.android.gms.appdatasearch.internal.ILightweightAppDataSearch;
import com.google.android.gms.location.reporting.ReportingState;
import com.google.android.gms.location.reporting.UploadRequestResult;
import com.google.android.gms.location.reporting.internal.IReportingService;
import com.google.android.gms.appset.internal.IAppSetIdCallback;
import com.google.android.gms.appset.internal.IAppSetService;
import com.google.android.gms.auth.blockstore.DeleteBytesRequest;
import com.google.android.gms.auth.blockstore.RetrieveBytesRequest;
import com.google.android.gms.auth.blockstore.RetrieveBytesResponse;
import com.google.android.gms.auth.blockstore.StoreBytesData;
import com.google.android.gms.auth.blockstore.internal.IBlockstoreService;
import com.google.android.gms.auth.blockstore.internal.IDeleteBytesCallback;
import com.google.android.gms.auth.blockstore.internal.IGetAccessForPackageCallback;
import com.google.android.gms.auth.blockstore.internal.IGetBlockstoreDataCallback;
import com.google.android.gms.auth.blockstore.internal.IRetrieveBytesCallback;
import com.google.android.gms.auth.blockstore.internal.ISetBlockstoreDataCallback;
import com.google.android.gms.auth.blockstore.internal.IStoreBytesCallback;
import com.google.android.gms.common.Feature;
import com.google.android.gms.dynamic.IObjectWrapper;
import com.google.android.gms.dynamic.ObjectWrapper;
import com.google.android.gms.maps.GoogleMapOptions;
import com.google.android.gms.maps.internal.ICameraUpdateFactoryDelegate;
import com.google.android.gms.maps.internal.ICreator;
import com.google.android.gms.maps.internal.IGoogleMapDelegate;
import com.google.android.gms.maps.internal.IMapViewDelegate;
import com.google.android.gms.maps.internal.IOnMapReadyCallback;
import com.google.android.gms.maps.internal.IProjectionDelegate;
import com.google.android.gms.maps.internal.IUiSettingsDelegate;
import com.google.android.gms.maps.model.BitmapDescriptor;
import com.google.android.gms.maps.model.CameraPosition;
import com.google.android.gms.maps.model.CircleOptions;
import com.google.android.gms.maps.model.GroundOverlayOptions;
import com.google.android.gms.maps.model.LatLng;
import com.google.android.gms.maps.model.LatLngBounds;
import com.google.android.gms.maps.model.MarkerOptions;
import com.google.android.gms.maps.model.PolygonOptions;
import com.google.android.gms.maps.model.PolylineOptions;
import com.google.android.gms.maps.model.Tile;
import com.google.android.gms.maps.model.TileOverlayOptions;
import com.google.android.gms.maps.model.TileProvider;
import com.google.android.gms.maps.model.internal.IBitmapDescriptorFactoryDelegate;
import com.google.android.gms.maps.model.internal.ICircleDelegate;
import com.google.android.gms.maps.model.internal.IGroundOverlayDelegate;
import com.google.android.gms.maps.model.internal.IMarkerDelegate;
import com.google.android.gms.maps.model.internal.IPolygonDelegate;
import com.google.android.gms.maps.model.internal.IPolylineDelegate;
import com.google.android.gms.maps.model.internal.ITileOverlayDelegate;
import com.google.android.gms.dynamite.IDynamiteLoader;
import com.google.android.gms.measurement.api.internal.*;
import com.google.android.gms.vision.barcode.Barcode;
import com.google.android.gms.vision.barcode.internal.client.BarcodeDetectorOptions;
import com.google.android.gms.vision.barcode.internal.client.INativeBarcodeDetector;
import com.google.android.gms.vision.barcode.internal.client.INativeBarcodeDetectorCreator;
import com.google.android.gms.vision.internal.FrameMetadataParcel;
import com.google.mlkit.vision.barcode.aidls.IBarcodeScanner;
import com.google.mlkit.vision.barcode.aidls.IBarcodeScannerCreator;
import com.google.mlkit.vision.barcode.internal.BarcodeScannerOptions;
import com.google.mlkit.vision.barcode.internal.ImageMetadata;
import com.google.android.gms.common.data.DataHolder;
import com.google.android.gms.wearable.internal.*;
import org.microg.gms.wearable.BaseWearableCallbacks;
import com.google.android.gms.common.api.Status;
import com.google.android.gms.common.api.internal.IStatusCallback;
import com.google.android.gms.common.api.Scope;
import com.google.android.gms.common.internal.ConnectionInfo;
import com.google.android.gms.common.internal.GetServiceRequest;
import com.google.android.gms.common.internal.IGmsCallbacks;
import com.google.android.gms.common.internal.IGmsServiceBroker;
import org.microg.gms.common.GmsService;
import com.google.android.gms.ads.identifier.internal.IAdvertisingIdService;
import com.google.android.gms.auth.account.IWorkAccountCallback;
import com.google.android.gms.auth.account.IWorkAccountService;
import com.google.android.gms.checkin.internal.ICheckinService;
import com.google.android.gms.common.internal.service.ICommonCallbacks;
import com.google.android.gms.common.internal.service.ICommonService;
import com.google.android.gms.oss.licenses.IOSSLicenseService;
import com.google.android.gms.oss.licenses.License;
import java.io.File;
import java.nio.file.Files;
import java.util.Arrays;
import java.util.List;

/** Only compiled by play-interop-smoke, with generated proxies from the pinned microG checkout. */
public final class PlayMicrogSmoke {
    private static IBinder connectOriginal(IBinder broker, int id) throws Exception {
        return connectOriginal(broker, id, false);
    }

    private static IBinder connectOriginal(IBinder broker, int id, final boolean disabled) throws Exception {
        IGmsServiceBroker remote = IGmsServiceBroker.Stub.asInterface(broker);
        final IBinder[] target = new IBinder[1];
        final int[] failures = {0};
        GetServiceRequest request = new GetServiceRequest(id);
        request.packageName = APP;
        request.extras = new Bundle();
        request.extras.putString("client", "interop");
        request.apiFeatures = new Feature[]{new Feature("optional", 2L)};
        request.scopes = new Scope[]{new Scope("local")};
        request.supportsConnectionInfo = true;
        remote.getService(new IGmsCallbacks.Stub() {
            @Override public void onPostInitComplete(int status, IBinder service, Bundle params) {
                check(disabled && status == 23 && service == null && params == null, "unexpected status " + status);
                failures[0]++;
            }
            @Override public void onAccountValidationComplete(int status, Bundle params) {
                throw new AssertionError("Unexpected account validation");
            }
            @Override public void onPostInitCompleteWithConnectionInfo(int status, IBinder service, ConnectionInfo info) {
                check(status == 0 && service != null && target[0] == null && info != null, "connection");
                target[0] = service;
                check(info.params != null && info.params.isEmpty() && info.features != null, "connection metadata");
                for (ServiceSpec spec : ServiceCatalog.SERVICES) if (spec.id == id) {
                    check(info.features.length == spec.features.length, spec.name + " feature count");
                    for (int i = 0; i < info.features.length; i++) {
                        check(spec.features[i].equals(info.features[i].getName())
                                && info.features[i].getVersion() == spec.versions[i], spec.name + " features");
                    }
                }
            }
        }, request);
        check(disabled ? target[0] == null && failures[0] == 1
                : target[0] != null && failures[0] == 0, "missing or duplicated service callback");
        return target[0];
    }

    private static void broker(Client app) throws Exception {
        java.util.HashSet<String> seen = new java.util.HashSet<String>();
        for (ServiceSpec spec : ServiceCatalog.SERVICES) {
            for (String action : spec.actions) {
                try (Link link = new Link(app, action)) {
                    IBinder endpoint = link.await();
                    if (spec.id != 0) {
                        GmsService expected = GmsService.byAction(action);
                        check(expected != GmsService.UNKNOWN && expected.SERVICE_ID == spec.id, spec.name + " protocol ID");
                        check(seen.add(action), "duplicate action");
                        endpoint = connectOriginal(endpoint, expected.SERVICE_ID, spec.disabled);
                        if (spec.disabled) continue;
                    }
                    check(spec.descriptor.equals(endpoint.getInterfaceDescriptor()), spec.name + " interface");
                }
            }
        }
        for (GmsService service : GmsService.values()) {
            for (String action : service.SECONDARY_ACTIONS) {
                check(seen.remove(action), "missing upstream action " + action);
            }
        }
        check(seen.isEmpty(), "unknown broker actions");
    }

    private static void identifiersAndStorage(Client app) throws Exception {
        try (Link link = new Link(app, APP_SET)) {
            IBinder service = connectOriginal(link.await(), 300);
            final String[] id = {null};
            IAppSetService.Stub.asInterface(service).getAppSetIdInfo(
                    new AppSetIdRequestParams("1", APP), new IAppSetIdCallback.Stub() {
                        @Override public void onAppSetInfo(Status status, AppSetInfoParcel result) {
                            check(status.isSuccess() && result.scope == 1, "app scoped ID");
                            id[0] = result.id;
                        }
                    });
            check(appSet(service).equals(id[0]), "stable ID across clients");
        }
        try (Link link = new Link(app, BLOCKS)) {
            IBlockstoreService remote = IBlockstoreService.Stub.asInterface(connectOriginal(link.await(), 258));
            final byte[] bytes = {1, 2, -3};
            final int[] replies = {0};
            StoreBytesData item = new StoreBytesData.Builder().setKey("sample")
                    .setBytes(bytes).setShouldBackupToCloud(false).build();
            remote.storeBytes(new IStoreBytesCallback.Stub() {
                @Override public void onStoreBytesResult(Status status, int count) {
                    check(status.isSuccess() && count == bytes.length, "local store");
                    replies[0] |= 1;
                }
            }, item);
            remote.retrieveBytesWithRequest(new IRetrieveBytesCallback.Stub() {
                @Override public void onBytesResult(Status status, byte[] result) {
                    throw new AssertionError("incorrect retrieval callback");
                }
                @Override public void onResponseResult(Status status, RetrieveBytesResponse response) {
                    check(status.isSuccess() && response.getBlockstoreDataMap().size() == 1
                            && Arrays.equals(response.getBlockstoreDataMap().get("sample").getBytes(), bytes),
                            "app-local bytes");
                    replies[0] |= 2;
                }
            }, new RetrieveBytesRequest.Builder().setKeys(Arrays.asList("sample")).build());
            remote.deleteBytes(new IDeleteBytesCallback.Stub() {
                @Override public void onDeleteBytesResult(Status status, boolean deleted) {
                    check(status.isSuccess() && deleted, "local deletion");
                    replies[0] |= 4;
                }
            }, new DeleteBytesRequest.Builder().setDeleteAll(true).build());
            check(replies[0] == 7, "store callbacks");
            remote.setBlockstoreData(new ISetBlockstoreDataCallback.Stub() {
                @Override public void onSetBytesResult(Status status, int count) {
                    check(status.isSuccess() && count == bytes.length, "legacy write");
                    replies[0] |= 8;
                }
            }, bytes);
            remote.getBlockstoreData(new IGetBlockstoreDataCallback.Stub() {
                @Override public void onGetBlockstoreData(Status status, byte[] result) {
                    check(status.isSuccess() && Arrays.equals(bytes, result), "legacy read");
                    replies[0] |= 16;
                }
            });
            remote.getAccessForPackage(new IGetAccessForPackageCallback.Stub() {
                @Override public void onGetAccessResult(Status status, int result) {
                    check(!status.isSuccess() && result == 0, "no administrative access");
                    replies[0] |= 32;
                }
            }, APP);
            final int[] denied = {0};
            IStatusCallback administrator = new IStatusCallback.Stub() {
                @Override public void onResult(Status status) {
                    check(!status.isSuccess(), "no restore service");
                    denied[0]++;
                }
            };
            remote.setFlagWithPackage(administrator, APP, 1);
            remote.clearFlagForPackage(administrator, APP);
            remote.updateFlagForPackage(administrator, APP, 2);
            remote.reportAppRestore(administrator, Arrays.asList(APP), 3, null);
            check(denied[0] == 4 && replies[0] == 63, "legacy callbacks");
        }
    }

    private static void clients(Client app) throws Exception {
        try (Link link = new Link(app, ADS)) {
            IAdvertisingIdService ad = IAdvertisingIdService.Stub.asInterface(link.await());
            String id = "00000000-0000-0000-0000-000000000000";
            check(id.equals(ad.getAdvertisingId()), "advertising ID");
            check(ad.isAdTrackingLimited(true) && ad.isAdTrackingLimitedGlobally(), "opt out");
            check(!ad.isDebugLoggingEnabled(), "debug logging");
            check(id.equals(ad.getAdvertisingIdForApp(android.os.Process.myUid())), "per-app ID");
        }
        try (Link link = new Link(app, GMS + ".checkin.START")) {
            ICheckinService device = ICheckinService.Stub.asInterface(connectOriginal(link.await(), 130));
            check(device.getDeviceDataVersionInfo() == null && device.getLastCheckinSuccessTime() == 0L
                    && device.getLastSimOperator() == null, "device registration");
        }
        try (Link link = new Link(app, GMS + ".common.service.START")) {
            ICommonService common = ICommonService.Stub.asInterface(connectOriginal(link.await(), 39));
            final int[] result = {-1};
            common.clearDefaultAccount(new ICommonCallbacks.Stub() {
                @Override public void onClearDefaultAccountResult(int status) { result[0] = status; }
            });
            check(result[0] == 0, "clear account");
        }
        try (Link link = new Link(app, GMS + ".auth.account.workaccount.START")) {
            IWorkAccountService work = IWorkAccountService.Stub.asInterface(connectOriginal(link.await(), 120));
            final int[] replies = {0};
            IWorkAccountCallback callback = new IWorkAccountCallback.Stub() {
                @Override public void onAccountAdded(Account account) {
                    check(account == null, "no managed account");
                    replies[0] |= 1;
                }
                @Override public void onAccountRemoved(boolean success) {
                    check(!success, "no removal");
                    replies[0] |= 2;
                }
            };
            work.setWorkAuthenticatorEnabled(false);
            work.addWorkAccount(callback, null);
            work.removeWorkAccount(callback, new Account("local@example.invalid", "com.google"));
            check(replies[0] == 3, "managed account callbacks");
        }
        try (Link link = new Link(app, GMS + ".oss.licenses.service.START")) {
            IOSSLicenseService oss = IOSSLicenseService.Stub.asInterface(connectOriginal(link.await(), 185));
            check(APP.equals(oss.getListLayoutPackage(APP)) && APP.equals(oss.getLicenseLayoutPackage(APP)), "layout");
            List<License> result = oss.getLicenseList(Arrays.asList(
                    new License("Zero", 4700000000L, 24, "ignored"), new License("Another", 5L, 13, "")));
            check(result.size() == 2 && "Another".equals(result.get(0).getName())
                    && result.get(1).getOffset() == 4700000000L && result.get(1).getLength() == 24
                    && "ignored".equals(result.get(1).getPath()), "original License Parcelable");
        }
    }

    private static void legacy(Client app) throws Exception {
        final class Listener extends IGmsCallbacks.Stub {
            int calls, status;
            IBinder service;
            @Override public void onPostInitComplete(int code, IBinder endpoint, Bundle params) {
                status = code;
                service = endpoint;
                calls++;
            }
            @Override public void onAccountValidationComplete(int code, Bundle params) {
                throw new AssertionError("unexpected validation");
            }
            @Override public void onPostInitCompleteWithConnectionInfo(int code, IBinder endpoint, ConnectionInfo info) {
                throw new AssertionError("legacy call used new connection info");
            }
        }
        try (Link link = new Link(app, GMS + ".playlog.service.START")) {
            IGmsServiceBroker remote = IGmsServiceBroker.Stub.asInterface(link.await());
            Listener listener = new Listener();
            remote.getPlayLogService(listener, 1, APP, new Bundle());
            check(listener.calls == 1 && listener.status == 0 && listener.service != null, "legacy Play Log");
            try (Call call = new Call(listener.service)) {
                call.data.writeString(APP);
                call.data.writeInt(0);
                call.data.writeInt(0);
                call.send(2).enforceNoDataAvail();
            }
            remote.getGamesService(listener, 1, APP, null, new String[]{"test"}, APP, null, "en", new Bundle());
            check(listener.calls == 2 && listener.status == 16 && listener.service == null, "legacy ID mismatch");
            // Exercise the parameter layout of every legacy AIDL method against
            // one named broker. Only its own service ID may return a binder.
            int methods = 0;
            for (java.lang.reflect.Method method : IGmsServiceBroker.class.getDeclaredMethods()) {
                Class<?>[] params = method.getParameterTypes();
                if (params.length < 2 || params[1] != int.class) continue;
                Object[] values = new Object[params.length];
                values[0] = listener;
                values[1] = 1;
                for (int i = 2; i < params.length; i++) {
                    if (params[i] == String.class) values[i] = APP;
                    else if (params[i] == String[].class) values[i] = new String[]{"test"};
                    else if (params[i] == Bundle.class) values[i] = new Bundle();
                    else if (params[i] == IBinder.class) values[i] = listener.asBinder();
                    else throw new AssertionError(method.getName());
                }
                boolean valid = method.getName().equals("getPlayLogService");
                method.invoke(remote, values);
                methods++;
                check(listener.calls == 2 + methods && listener.status == (valid ? 0 : 16)
                        && valid == (listener.service != null), "legacy " + method.getName());
            }
            check(methods == 25, "missing legacy calls");
        }
        try (Link link = new Link(app, GMS + ".plus.service.internal.START")) {
            IGmsServiceBroker remote = IGmsServiceBroker.Stub.asInterface(link.await());
            Listener listener = new Listener();
            remote.getPlusService(listener, 1, APP, APP, new String[]{"one"}, "unused", new Bundle());
            check(listener.calls == 1 && listener.status == 23 && listener.service == null, "disabled Plus legacy");
            try {
                remote.getPlusService(listener, 1, "wrong.client", APP, null, null, null);
                throw new AssertionError("caller mismatch on disabled endpoint");
            } catch (SecurityException expected) { }
        }
        try (Link link = new Link(app, GMS + ".wallet.service.BIND")) {
            IGmsServiceBroker remote = IGmsServiceBroker.Stub.asInterface(link.await());
            Listener listener = new Listener();
            remote.getWalletService(listener, 1);
            check(listener.calls == 1 && listener.status == 23 && listener.service == null, "anonymous wallet call");
        }
    }

    private static void modules(Client app) throws Exception {
        String name = GMS + ".measurement.dynamite";
        Context remote = app.createPackageContext(GMS, Context.CONTEXT_INCLUDE_CODE | Context.CONTEXT_IGNORE_SECURITY);
        Class<?> entry = remote.getClassLoader().loadClass(GMS + ".chimera.container.DynamiteLoaderImpl");
        IDynamiteLoader loader = IDynamiteLoader.Stub.asInterface((IBinder) entry.newInstance());
        IObjectWrapper client = ObjectWrapper.wrap(app);
        int version = loader.getModuleVersion(client, name);
        check(loader.getIDynamiteLoaderVersion() == 2 && version == 186, "Dynamite version");
        check(loader.getModuleVersion2(client, name, true) == version
                && loader.getModuleVersionV2(client, name, false) == version, "version probes");
        check(loader.getModuleVersionV2(client, "unknown", true) == 0, "unknown module");
        check(loader.createModuleContextV2(client, name, version + 1) == null, "unsupported module version");
        check(ObjectWrapper.unwrap(loader.createModuleContext(client, name, version)) instanceof Context, "legacy loader");
        IObjectWrapper probe = loader.getModuleVersionV3(client, name, false, 1L);
        try (Cursor cursor = (Cursor) ObjectWrapper.unwrap(probe)) {
            check(cursor.moveToFirst() && cursor.getInt(0) == version && name.equals(cursor.getString(1)), "v3 probe");
            check(ObjectWrapper.unwrap(loader.createModuleContextV3(client, name, version, probe)) instanceof Context, "v3 loader");
        }
        Context module = (Context) ObjectWrapper.unwrap(loader.createModuleContextV2(client, name, version));
        IBinder service = (IBinder) module.getClassLoader().loadClass(
                GMS + ".measurement.internal.AppMeasurementDynamiteService").newInstance();
        IAppMeasurementDynamiteService api = IAppMeasurementDynamiteService.Stub.asInterface(service);
        class Receiver extends IBundleReceiver.Stub {
            int calls;
            Bundle last;
            @Override public void onBundle(Bundle bundle) { calls++; last = bundle; }
        }
        Receiver callback = new Receiver();
        InitializationParams params = new InitializationParams();
        api.initialize(client, params, 0L);
        api.setDataCollectionEnabled(true);
        api.setMeasurementEnabled(true, 1L);
        api.isDataCollectionEnabled(callback);
        check(callback.calls == 1 && !callback.last.getBoolean("r", true), "telemetry cannot be enabled");
        api.setUserId("never-kept", 1L);
        api.setUserProperty("app", "key", ObjectWrapper.wrap("discarded value"), false, 1L);
        api.getUserProperties("app", null, true, callback);
        check(callback.calls == 2 && callback.last.isEmpty(), "user property retained");
        api.getAppInstanceId(callback);
        check(callback.calls == 3 && callback.last == null, "tracking ID");
        api.getSessionId(callback);
        check(callback.calls == 4 && callback.last == null, "session ID");
        api.logEventAndBundle("app", "sample", new Bundle(), callback, 1L);
        check(callback.calls == 5 && callback.last.getByteArray("r").length == 0, "event payload returned");
        api.onActivitySaveInstanceStateByScionActivityInfo(new ScionActivityInfo(1, "test", new Intent("test")), callback, 1L);
        check(callback.calls == 6 && callback.last.isEmpty(), "lifecycle storage");
        api.generateEventId(callback);
        long first = callback.last.getLong("r");
        api.generateEventId(callback);
        check(callback.calls == 8 && callback.last.getLong("r") != first, "duplicate event number");
        // Check each argument layout using the upstream proxy on both VMs.
        int methods = 0;
        for (java.lang.reflect.Method method : IAppMeasurementDynamiteService.class.getDeclaredMethods()) {
            Class<?>[] types = method.getParameterTypes();
            Object[] values = new Object[types.length];
            for (int i = 0; i < types.length; i++) {
                if (types[i] == IBundleReceiver.class) values[i] = callback;
                else if (types[i] == IObjectWrapper.class) values[i] = client;
                else if (types[i] == int.class) values[i] = 0;
                else if (types[i] == long.class) values[i] = 1L;
                else if (types[i] == boolean.class) values[i] = true;
                else if (types[i] == String.class) values[i] = "test";
                else if (types[i] == Bundle.class) values[i] = new Bundle();
                else if (types[i] == InitializationParams.class) values[i] = params;
                else if (types[i] == ScionActivityInfo.class) values[i] = new ScionActivityInfo(2, "test", null);
                else if (types[i] == Intent.class) values[i] = new Intent("test");
                else if (types[i] == java.util.Map.class) values[i] = new java.util.HashMap<String,Object>();
            }
            method.invoke(api, values);
            methods++;
        }
        check(methods == 58, "measurement method count " + methods);
    }

    private static void maps(Client app) throws Exception {
        Context remote = app.createPackageContext(GMS, Context.CONTEXT_INCLUDE_CODE | Context.CONTEXT_IGNORE_SECURITY);
        Class<?> entry = remote.getClassLoader().loadClass(GMS + ".chimera.container.DynamiteLoaderImpl");
        IDynamiteLoader loader = IDynamiteLoader.Stub.asInterface((IBinder) entry.newInstance());
        String name = GMS + ".maps_dynamite";
        IObjectWrapper context = ObjectWrapper.wrap(app);
        check(loader.getModuleVersion(context, name) == 1, "map module version");
        Context module = (Context) ObjectWrapper.unwrap(loader.createModuleContextV2(context, name, 1));
        String creator = GMS + ".maps.internal.CreatorImpl";
        Class<?> factory = module.getClassLoader().loadClass(creator);
        check(remote.getClassLoader().loadClass(creator) == factory, "legacy map loading");
        ICreator api = ICreator.Stub.asInterface((IBinder) factory.newInstance());
        api.initV2(ObjectWrapper.wrap(app.getResources()), 1);
        api.logInitialization(context, 1);
        check(api.getRendererType() == 1, "2D renderer");
        final LatLng center = new LatLng(47.7, 11.5);
        LatLng other = new LatLng(46, 14);
        LatLng third = new LatLng(48, 16);
        GoogleMapOptions options = new GoogleMapOptions().mapType(1).minZoomPreference(1)
                .maxZoomPreference(18).camera(new CameraPosition(center, 5, 0, 0)).zoomControlsEnabled(true);
        IMapViewDelegate view = api.newMapViewDelegate(context, options);
        final IGoogleMapDelegate[] result = {null};
        view.getMapAsync(new IOnMapReadyCallback.Stub() {
            @Override public void onMapReady(IGoogleMapDelegate delegate) { result[0] = delegate; }
        });
        check(result[0] == null, "asynchronous map callback");
        view.onCreate(null);
        view.onStart();
        view.onResume();
        Looper.myLooper().shirazDispatchDue(100);
        IGoogleMapDelegate map = result[0];
        check(map != null && map.asBinder() == view.getMap().asBinder(), "map instance");
        android.view.View v = (android.view.View) ObjectWrapper.unwrap(view.getView());
        v.layout(0, 0, 480, 320);
        IUiSettingsDelegate ui = map.getUiSettings();
        check(ui.isZoomControlsEnabled() && ui.isScrollGesturesEnabled(), "map options");
        ui.setAllGesturesEnabled(false);
        check(!ui.isRotateGesturesEnabled() && !ui.isZoomGesturesEnabled(), "map gesture flags");
        ui.setAllGesturesEnabled(true);
        CameraPosition initial = map.getCameraPosition();
        check(initial.target.equals(center) && initial.zoom == 5 && map.getMaxZoomLevel() == 18, "camera options");
        ICameraUpdateFactoryDelegate changes = api.newCameraUpdateFactoryDelegate();
        map.moveCamera(changes.newLatLngZoom(other, 6));
        map.moveCamera(changes.zoomIn());
        check(map.getCameraPosition().target.equals(other) && map.getCameraPosition().zoom == 7, "zoom");
        map.moveCamera(changes.newLatLngBounds(new LatLngBounds(new LatLng(45, 10), new LatLng(49, 17)), 8));
        map.moveCamera(changes.newCameraPosition(initial));
        IProjectionDelegate projection = map.getProjection();
        IObjectWrapper screen = projection.toScreenLocation(center);
        android.graphics.Point point = (android.graphics.Point) ObjectWrapper.unwrap(screen);
        LatLng roundTrip = projection.fromScreenLocation(screen);
        check(point.x == 240 && point.y == 160 && Math.abs(roundTrip.latitude - center.latitude) < 1e-6
                && projection.getVisibleRegion() != null, "visible projection");
        IBitmapDescriptorFactoryDelegate images = api.newBitmapDescriptorFactoryDelegate();
        check(images.fromPath("/etc/hosts") == null && images.fromFile("../index") == null, "private marker file");
        IMarkerDelegate marker = map.addMarker(new MarkerOptions().position(center).title("Local marker")
                .snippet("In memory").visible(true).draggable(true));
        check(marker.getTitle().equals("Local marker") && marker.isDraggable()
                && marker.getPosition().equals(center), "marker creation");
        marker.setIcon(images.defaultMarkerWithHue(129));
        marker.setTag(ObjectWrapper.wrap("local tag"));
        check("local tag".equals(ObjectWrapper.unwrap(marker.getTag())), "local marker tag");
        marker.showInfoWindow();
        check(marker.isInfoWindowShown(), "info window");
        // The reference writer calls getDeclaredField("CREATOR") on ButtCap,
        // whose creator lives on Cap. Omit those fields and check default caps on read.
        IPolylineDelegate line = map.addPolyline(new PolylineOptions().startCap(null).endCap(null)
                .add(center, other, third)
                .visible(true).geodesic(true).width(6).color(0xff2158d4));
        check(line.getPoints().size() == 3 && line.getWidth() == 6 && line.isGeodesic(), "polyline");
        check(line.getStartCap() instanceof com.google.android.gms.maps.model.ButtCap, "default stroke cap");
        line.setPoints(java.util.Arrays.asList(center, other));
        check(line.getPoints().size() == 2, "line update");
        IPolygonDelegate polygon = map.addPolygon(new PolygonOptions().add(center, other, third)
                .fillColor(0x447bc067).visible(true));
        check(polygon.getPoints().size() == 3 && polygon.getFillColor() == 0x447bc067, "polygon");
        polygon.setHoles(java.util.Collections.singletonList(java.util.Arrays.asList(center, other, third)));
        check(polygon.getHoles().size() == 1, "polygon holes");
        ICircleDelegate circle = map.addCircle(new CircleOptions().center(center).radius(9000).visible(true));
        check(circle.getRadius() == 9000 && circle.getCenter().equals(center), "circle");
        android.graphics.Bitmap image = android.graphics.Bitmap.createBitmap(8, 8, android.graphics.Bitmap.Config.ARGB_8888);
        image.eraseColor(0xff1266cc);
        BitmapDescriptor icon = new BitmapDescriptor(images.fromBitmap(image));
        IGroundOverlayDelegate ground = map.addGroundOverlay(new GroundOverlayOptions().image(icon)
                .position(center, 80000, 30000).visible(true));
        check(ground.getWidth() == 80000 && ground.getBounds().contains(center), "ground overlay");
        ITileOverlayDelegate tiles = map.addTileOverlay(new TileOverlayOptions().tileProvider(new TileProvider() {
            public Tile getTile(int x, int y, int zoom) { return NO_TILE; }
        }).fadeIn(false).visible(false));
        check(!tiles.getFadeIn() && !tiles.isVisible(), "tile overlay");
        android.graphics.Bitmap output = android.graphics.Bitmap.createBitmap(480, 320,
                android.graphics.Bitmap.Config.ARGB_8888);
        v.draw(new android.graphics.Canvas(output));
        check(output.getPixel(240, 160) != 0, "rendered map");
        image.recycle();
        output.recycle();
        map.clear();
        check(!marker.asBinder().isBinderAlive() && !ground.asBinder().isBinderAlive(), "clear overlays");
        view.onPause();
        Bundle saved = new Bundle();
        view.onSaveInstanceState(saved);
        view.onStop();
        view.onDestroy();
        check(!map.asBinder().isBinderAlive(), "map destroyed");
        IMapViewDelegate restored = api.newMapViewDelegate(context, null);
        restored.onCreate(saved);
        check(restored.getMap().getCameraPosition().target.equals(center), "map restoration");
        restored.onDestroy();
    }

    private static void privacy(Client app) throws Exception {
        try (Link link = new Link(app, GMS + ".location.reporting.service.START")) {
            IReportingService api = IReportingService.Stub.asInterface(connectOriginal(link.await(), 22));
            Account account = new Account("test@example.invalid", "com.google");
            ReportingState state = api.getReportingState(account);
            check(state.reportingEnabled == -1 && state.historyEnabled == -1 && !state.allowed
                    && !state.active && !state.canAccessSettings, "location reporting defaults");
            try {
                state.getDeviceTag();
                throw new AssertionError("exposed device tag");
            } catch (SecurityException expected) { }
            check(api.tryOptInAccount(account) == 3 && api.tryOptIn(null) == 2, "location opt-in without account");
            UploadRequestResult result = api.requestUpload(null);
            check(result.resultCode != 0 && result.requestId == 0, "queued upload");
            check(api.sendData(null) != 0 && api.requestPrivateMode(null) != 0, "reporting accepted");
            check(api.cancelUploadRequest(1L) == 0, "cancel pending request");
        }
        try (Link link = new Link(app, GMS + ".icing.INDEX_SERVICE")) {
            IAppDataSearch search = IAppDataSearch.Stub.asInterface(connectOriginal(link.await(), 21));
            SuggestionResults results = search.getSuggestions("demo", APP, new String[0], 10, null);
            check(results.errorMessage == null && results.s1.length == 0 && results.s2.length == 0, "suggestions");
            check(!search.requestIndexing(APP, "", 77L, null), "indexing job");
            CorpusStatus status = search.getStatus(APP, "");
            check(!status.found && status.committedNumDocuments == 0, "indexed data");
            check(search.requestPIMEUpdate(APP, "", 0, new byte[4]).updates.length == 0, "private update");
        }
        try (Link link = new Link(app, GMS + ".icing.LIGHTWEIGHT_INDEX_SERVICE")) {
            ILightweightAppDataSearch api = ILightweightAppDataSearch.Stub.asInterface(connectOriginal(link.await(), 19));
            api.view(null, APP, new UsageInfo[]{new UsageInfo()});
            try {
                api.view(null, "another.app", new UsageInfo[0]);
                throw new AssertionError("usage package mismatch");
            } catch (SecurityException expected) { }
        }
    }

    private static void codes(Client app) throws Exception {
        Context remote = app.createPackageContext(GMS, Context.CONTEXT_INCLUDE_CODE | Context.CONTEXT_IGNORE_SECURITY);
        Class<?> entry = remote.getClassLoader().loadClass(GMS + ".chimera.container.DynamiteLoaderImpl");
        IDynamiteLoader loader = IDynamiteLoader.Stub.asInterface((IBinder) entry.newInstance());
        IObjectWrapper client = ObjectWrapper.wrap(app);
        BarcodeDetectorOptions options = new BarcodeDetectorOptions();
        options.formats = Barcode.QR_CODE;
        BarcodeScannerOptions policy = new BarcodeScannerOptions();
        policy.supportedFormats = Barcode.QR_CODE;
        for (String id : new String[]{".vision.dynamite", ".vision.dynamite.barcode", ".vision.barcode"}) {
            Context module = (Context) ObjectWrapper.unwrap(loader.createModuleContextV2(client, GMS + id, 1));
            ClassLoader classes = module.getClassLoader();
            String name = id.endsWith(".dynamite") ? ".vision.client.DynamiteNativeBarcodeDetectorCreator"
                    : ".vision.barcode.ChimeraNativeBarcodeDetectorCreator";
            INativeBarcodeDetectorCreator creator = INativeBarcodeDetectorCreator.Stub.asInterface(
                    (IBinder) classes.loadClass(GMS + name).newInstance());
            INativeBarcodeDetector reader = creator.create(client, options);
            PlayBarcodeSmoke.Frame qr = PlayBarcodeSmoke.FRAMES[8];
            FrameMetadataParcel frame = new FrameMetadataParcel();
            frame.width = qr.width;
            frame.height = qr.height;
            Barcode[] hits = reader.detectBytes(ObjectWrapper.wrap(qr.buffer()), frame);
            check(hits.length == 1 && qr.text.equals(hits[0].rawValue) && hits[0].format == Barcode.QR_CODE,
                    "Vision result");
            check(hits[0].valueFormat == Barcode.URL && qr.text.equals(hits[0].url.url)
                    && hits[0].cornerPoints.length >= 3 && hits[0].getBoundingBox().width() > 0, "Vision link");
            reader.close();
            if (!id.equals(".vision.barcode")) continue;
            IBarcodeScannerCreator factory = IBarcodeScannerCreator.Stub.asInterface((IBinder) classes.loadClass(
                    GMS + ".vision.barcode.mlkit.BarcodeScannerCreator").newInstance());
            IBarcodeScanner scanner = factory.create(client, policy);
            scanner.init();
            ImageMetadata image = new ImageMetadata();
            image.format = android.graphics.ImageFormat.NV21;
            for (int i : new int[]{8, 13, 14, 15, 16, 17, 18, 19, 20}) {
                qr = PlayBarcodeSmoke.FRAMES[i];
                image.width = qr.width;
                image.height = qr.height;
                java.util.List<com.google.mlkit.vision.barcode.internal.Barcode> list =
                        scanner.detect(ObjectWrapper.wrap(qr.buffer()), image);
                check(list.size() == 1, "ML Kit count");
                com.google.mlkit.vision.barcode.internal.Barcode hit = list.get(0);
                check(hit.format == Barcode.QR_CODE && qr.text.equals(hit.rawValue)
                        && hit.cornerPoints.length >= 3 && hit.rawBytes.length > 0, "ML Kit result");
                if (i == 8) check(hit.valueType == 8 && qr.text.equals(hit.urlBookmark.url), "ML Kit link");
                if (i == 13) check(hit.valueType == 9 && hit.wifi.encryptionType == 2, "ML Kit WiFi");
                if (i == 14) check(hit.valueType == 4 && hit.phone.number.startsWith("+"), "ML Kit phone");
                if (i == 16) check(hit.email.address.equals("local@example.invalid"), "ML Kit email");
                if (i == 17) check(hit.geoPoint.lat == 48.2 && hit.geoPoint.lng == 16.3, "ML Kit coordinates");
                if (i == 18) check(hit.sms.message.equals("hello"), "ML Kit SMS");
                if (i == 19) check(hit.contactInfo.name.formattedName.equals("Local Example")
                        && hit.contactInfo.emails[0].address.equals("demo@example.invalid"), "ML Kit contact");
                if (i == 20) check(hit.calendarEvent.start.year == 2025 && hit.calendarEvent.start.isUtc,
                        "ML Kit date");
            }
            scanner.close();
        }
    }

    private static void wear(Client app) throws Exception {
        try (Link link = new Link(app, GMS + ".wearable.BIND")) {
            IWearableService remote = IWearableService.Stub.asInterface(connectOriginal(link.await(), 14));
            final byte[] payload = {9, 0, -30, 4};
            final String[] node = {null};
            final Uri[] uri = {null};
            final int[] flags = {0}, events = {0}, registrations = {0};
            final String path = "/notes/پیام";
            BaseWearableCallbacks callback = new BaseWearableCallbacks() {
                @Override public void onGetLocalNodeResponse(GetLocalNodeResponse reply) {
                    check(reply.statusCode == 0 && "Shiraz".equals(reply.node.getDisplayName()), "Wear node");
                    node[0] = reply.node.getId();
                    flags[0] |= 1;
                }
                @Override public void onGetConnectedNodesResponse(GetConnectedNodesResponse reply) {
                    check(reply.statusCode == 0 && reply.nodes.isEmpty(), "Wear connected peers");
                    flags[0] |= 2;
                }
                @Override public void onGetCloudSyncSettingResponse(GetCloudSyncSettingResponse reply) {
                    check(reply.statusCode == 0 && !reply.cloudSyncEnabled, "Wear cloud sync off");
                    flags[0] |= 4;
                }
                @Override public void onPutDataResponse(PutDataResponse reply) {
                    check(reply.statusCode == 0 && reply.dataItem != null, "Wear write");
                    uri[0] = reply.dataItem.getUri();
                    check(node[0].equals(uri[0].getHost()) && path.equals(uri[0].getPath()), "Wear URI");
                    check(reply.dataItem.getAssets().isEmpty() && Arrays.equals(payload, reply.dataItem.getData()), "Wear fields");
                    flags[0] |= 8;
                }
                @Override public void onGetDataItemResponse(GetDataItemResponse reply) {
                    check(reply.statusCode == 0 && reply.dataItem != null
                            && Arrays.equals(payload, reply.dataItem.getData()), "Wear read");
                    flags[0] |= 16;
                }
                @Override public void onDataItemChanged(DataHolder rows) {
                    try {
                        check(rows.getStatusCode() == 0 && rows.getCount() == 1, "Wear row count");
                        check(uri[0].equals(rows.parseUri("path", 0, 0))
                                && node[0].equals(rows.getString("host", 0, 0)), "Wear row identity");
                        check(Arrays.equals(payload, rows.getByteArray("data", 0, 0)), "Wear row data");
                        flags[0] |= 32;
                    } finally { rows.close(); }
                }
                @Override public void onDeleteDataItemsResponse(DeleteDataItemsResponse reply) {
                    check(reply != null, "Wear deletion");
                    flags[0] |= 64;
                }
                @Override public void onSendMessageResponse(SendMessageResponse reply) {
                    check(reply.statusCode == 4000, "Wear disconnected result");
                    flags[0] |= 128;
                }
                @Override public void onStatus(Status reply) {
                    check(reply.isSuccess(), "Wear listener status");
                    registrations[0]++;
                }
                @Override public void onGetAllCapabilitiesResponse(GetAllCapabilitiesResponse reply) {
                    check(reply.statusCode == 0 && reply.capabilities.isEmpty(), "Wear peer capabilities");
                    flags[0] |= 256;
                }
            };
            IWearableListener listener = new IWearableListener.Stub() {
                @Override public void onDataChanged(DataHolder rows) {
                    try {
                        int expected = ++events[0];
                        check(rows.getCount() == 1 && uri[0].equals(rows.parseUri("path", 0, 0)), "Wear event URI");
                        check(rows.getInteger("event_type", 0, 0) == expected, "Wear event type");
                        if (expected == 1) check(Arrays.equals(payload, rows.getByteArray("data", 0, 0)), "Wear change");
                        else check(rows.hasNull("data", 0, 0), "Wear removed");
                    } finally { rows.close(); }
                }
                public void onMessageReceived(MessageEventParcelable event) { throw new AssertionError(); }
                public void onPeerConnected(NodeParcelable node) { throw new AssertionError(); }
                public void onPeerDisconnected(NodeParcelable node) { throw new AssertionError(); }
                public void onConnectedNodes(List<NodeParcelable> nodes) { throw new AssertionError(); }
                public void onNotificationReceived(AncsNotificationParcelable event) { throw new AssertionError(); }
                public void onChannelEvent(ChannelEventParcelable event) { throw new AssertionError(); }
                public void onConnectedCapabilityChanged(CapabilityInfoParcelable info) { throw new AssertionError(); }
                public void onEntityUpdate(AmsEntityUpdateParcelable update) { throw new AssertionError(); }
            };
            remote.getLocalNode(callback);
            remote.getConnectedNodes(callback);
            remote.getCloudSyncSetting(callback);
            remote.getAllCapabilities(callback, 0);
            IntentFilter filter = new IntentFilter(GMS + ".wearable.DATA_CHANGED");
            filter.addDataScheme("wear");
            filter.addDataAuthority("*", null);
            filter.addDataPath("/notes/", android.os.PatternMatcher.PATTERN_PREFIX);
            remote.addListener(callback, new AddListenerRequest(listener, new IntentFilter[]{filter}, null));
            remote.putData(callback, PutDataRequest.create(path).setData(payload));
            remote.getDataItem(callback, uri[0]);
            remote.getDataItemsByUriWithFilter(callback, Uri.parse("wear://*/notes/"), 1);
            remote.sendMessage(callback, "missing", path, payload);
            remote.deleteDataItems(callback, uri[0]);
            remote.removeListener(callback, new RemoveListenerRequest(listener));
            check(flags[0] == 511 && registrations[0] == 2 && events[0] == 2, "Wear client callbacks");
        }
    }

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        File dir = Files.createTempDirectory(new File("build").toPath(), "play-interop-").toFile();
        try (Client app = new LocationServicesSmoke.App(dir, false)) {
            broker(app);
            legacy(app);
            modules(app);
            maps(app);
            codes(app);
            privacy(app);
            clients(app);
            identifiersAndStorage(app);
            wear(app);
        } finally {
            Looper.shirazShutdownMain();
            for (File f : dir.listFiles()) Files.delete(f.toPath());
            Files.delete(dir.toPath());
        }
        System.out.println("PLAY_MICROG_CLIENT_OK");
    }
}
