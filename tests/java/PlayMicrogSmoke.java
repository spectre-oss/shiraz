// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime.gms;

import static shiraz.runtime.gms.PlayServicesSmoke.*;

import android.accounts.Account;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Looper;
import com.google.android.gms.appset.AppSetIdRequestParams;
import com.google.android.gms.appset.AppSetInfoParcel;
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
        IGmsServiceBroker remote = IGmsServiceBroker.Stub.asInterface(broker);
        final IBinder[] target = new IBinder[1];
        GetServiceRequest request = new GetServiceRequest(id);
        request.packageName = APP;
        request.extras = new Bundle();
        request.extras.putString("client", "interop");
        request.apiFeatures = new Feature[]{new Feature("optional", 2L)};
        request.scopes = new Scope[]{new Scope("local")};
        request.supportsConnectionInfo = true;
        remote.getService(new IGmsCallbacks.Stub() {
            @Override public void onPostInitComplete(int status, IBinder service, Bundle params) {
                throw new AssertionError("Missing connection info, status " + status);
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
        check(target[0] != null, "no service callback");
        return target[0];
    }

    private static void broker(Client app) throws Exception {
        for (ServiceSpec spec : ServiceCatalog.SERVICES) {
            for (String action : spec.actions) {
                try (Link link = new Link(app, action)) {
                    IBinder endpoint = link.await();
                    if (spec.id != 0) {
                        GmsService expected = GmsService.byAction(action);
                        check(expected != GmsService.UNKNOWN && expected.SERVICE_ID == spec.id, spec.name + " protocol ID");
                        endpoint = connectOriginal(endpoint, expected.SERVICE_ID);
                    }
                    check(spec.descriptor.equals(endpoint.getInterfaceDescriptor()), spec.name + " interface");
                }
            }
        }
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

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        File dir = Files.createTempDirectory(new File("build").toPath(), "play-interop-").toFile();
        try (Client app = new LocationServicesSmoke.App(dir, false)) {
            broker(app);
            clients(app);
            identifiersAndStorage(app);
        } finally {
            Looper.shirazShutdownMain();
            for (File f : dir.listFiles()) Files.delete(f.toPath());
            Files.delete(dir.toPath());
        }
        System.out.println("PLAY_MICROG_CLIENT_OK");
    }
}
