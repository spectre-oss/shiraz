// SPDX-License-Identifier: GPL-3.0-only
import android.app.Activity;
import android.app.Application;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.Service;
import android.app.usage.StorageStatsManager;
import android.content.AttributionSource;
import android.content.ClipData;
import android.content.ComponentName;
import android.content.ContentResolver;
import android.content.Context;
import android.content.ContextWrapper;
import android.content.Intent;
import android.content.ServiceConnection;
import android.content.pm.InstallSourceInfo;
import android.content.pm.PackageManager;
import android.content.pm.ShortcutInfo;
import android.content.pm.ShortcutManager;
import android.content.res.Resources;
import android.graphics.Color;
import android.graphics.Matrix;
import android.graphics.Outline;
import android.graphics.Paint;
import android.net.Uri;
import android.os.Binder;
import android.os.Bundle;
import android.os.IBinder;
import android.os.Looper;
import android.os.Parcel;
import android.os.Parcelable;
import android.os.PersistableBundle;
import android.os.PowerManager;
import android.os.Process;
import android.os.StrictMode;
import android.os.storage.StorageManager;
import android.util.Size;
import android.util.SizeF;
import android.util.SparseArray;
import android.view.Display;
import android.view.DisplayListCanvas;
import android.view.MotionEvent;
import android.view.RenderNode;
import android.widget.RemoteViews;
import android.window.BackEvent;

import java.io.File;
import java.io.Serializable;
import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.Properties;
import java.util.concurrent.Executor;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;

import shiraz.runtime.HostPackageManager;
import shiraz.runtime.HostServices;
import shiraz.runtime.HostStorage;
import shiraz.runtime.ServiceRunner;

public final class FenixRuntimeSmoke {
    private static void check(boolean cond, String msg) {
        if (!cond) {
            throw new AssertionError("FenixRuntimeSmoke failed: " + msg);
        }
    }

    private static void drain() {
        Looper main = Looper.myLooper();
        if (main != null) {
            for (int i = 0; i < 8; i++) {
                main.shirazDispatchDue(64);
            }
        }
    }

    private static final class TestPayload implements Serializable {
        final String tag;
        final int count;

        TestPayload(String tag, int count) {
            this.tag = tag;
            this.count = count;
        }
    }

    public static final class LocalEchoService extends Service {
        private final Binder binder = new Binder();
        @Override public IBinder onBind(Intent intent) { return binder; }
    }

    private static final class TestActivity extends Activity {
        TestActivity(Context base) { attachBaseContext(base); }
    }

    private static Context makeContext(final HostServices[] hostRef, final Application app, final PackageManager pm) {
        final Resources res = new Resources(FenixRuntimeSmoke.class.getClassLoader());
        final android.content.pm.ApplicationInfo appInfo = new android.content.pm.ApplicationInfo();
        appInfo.packageName = "org.mozilla.fenix";
        return new Context() {
            @Override public android.content.SharedPreferences getSharedPreferences(String name, int mode) { return null; }
            @Override public void setTheme(int id) {}
            @Override public Resources.Theme getTheme() { return null; }
            @Override public Object getSystemService(String name) { return null; }
            @Override public Resources getResources() { return res; }
            @Override public PackageManager getPackageManager() { return pm; }
            @Override public android.content.pm.ApplicationInfo getApplicationInfo() { return appInfo; }
            @Override public String getPackageName() { return "org.mozilla.fenix"; }
            @Override public ClassLoader getClassLoader() { return FenixRuntimeSmoke.class.getClassLoader(); }
            @Override public Context getApplicationContext() { return app; }
            @Override public File getDatabasePath(String name) { return new File(name); }
            @Override public String[] databaseList() { return new String[0]; }
            @Override public File getFilesDir() { return new File("."); }
            @Override public File getCacheDir() { return new File("."); }
            @Override public File getDataDir() { return new File("."); }
            @Override public File getCodeCacheDir() { return new File("."); }
            @Override public File getNoBackupFilesDir() { return new File("."); }
            @Override public File getDir(String name, int mode) { return new File(name); }
            @Override public File getExternalFilesDir(String type) { return null; }
            @Override public File getExternalCacheDir() { return null; }
            @Override public File getObbDir() { return null; }
            @Override public File[] getExternalMediaDirs() { return new File[0]; }
            @Override public int checkSelfPermission(String name) { return PackageManager.PERMISSION_DENIED; }
            @Override protected HostServices shirazServices() { return hostRef[0]; }
        };
    }

    private static void testServicesAndContext() throws Exception {
        Method validate = ServiceRunner.class.getDeclaredMethod(
                "validateDeclaration",
                Properties.class,
                String.class,
                String.class,
                String.class,
                boolean.class);
        validate.setAccessible(true);

        Properties manifest = new Properties();
        manifest.setProperty("service.count", "3");
        manifest.setProperty("service.0.name", "org.mozilla.gecko.process.GeckoChildProcessServices$tab0");
        manifest.setProperty("service.0.exported", "false");
        manifest.setProperty("service.0.isolated", "true");
        manifest.setProperty("service.0.process", "org.mozilla.fenix:isolatedTab_disable_art_image_0");
        manifest.setProperty("service.1.name", "org.mozilla.gecko.process.GeckoChildProcessServices$gmplugin");
        manifest.setProperty("service.1.exported", "false");
        manifest.setProperty("service.1.isolated", "true");
        manifest.setProperty("service.1.process", "org.mozilla.fenix");
        manifest.setProperty("service.2.name", "mozilla.components.lib.crash.service.SendCrashReportService");
        manifest.setProperty("service.2.exported", "false");
        manifest.setProperty("service.2.process", "org.mozilla.fenix:crashReportingProcess");

        validate.invoke(null, manifest, "org.mozilla.fenix",
                "org.mozilla.gecko.process.GeckoChildProcessServices$tab0",
                "org.mozilla.fenix:isolatedTab_disable_art_image_0", false);
        validate.invoke(null, manifest, "org.mozilla.fenix",
                "org.mozilla.gecko.process.GeckoChildProcessServices$gmplugin",
                "org.mozilla.fenix:isolated.org.mozilla.gecko.process.GeckoChildProcessServices$gmplugin", false);
        validate.invoke(null, manifest, "org.mozilla.fenix",
                "mozilla.components.lib.crash.service.SendCrashReportService",
                "org.mozilla.fenix:crashReportingProcess", false);

        Method resolveProc = HostServices.class.getDeclaredMethod(
                "resolveServiceProcessName", String.class, String.class, String.class, boolean.class);
        resolveProc.setAccessible(true);
        String longResolved = (String) resolveProc.invoke(
                null, "org.mozilla.fenix", ".bad-component-name", "", true);
        check(longResolved.startsWith("org.mozilla.fenix:isolated.s")
                        && longResolved.length() == "org.mozilla.fenix:isolated.s".length() + 32,
                "sha256 fallback process name mismatch: " + longResolved);

        final HostServices[] hostRef = {null};
        final Application app = new Application();
        final Properties pmFacts = new Properties();
        pmFacts.setProperty("package", "org.mozilla.fenix");
        pmFacts.setProperty("targetSdk", "34");
        pmFacts.setProperty("sourceDir", "/data/app/org.mozilla.fenix/base.apk");
        pmFacts.setProperty("dataDir", "/data/data/org.mozilla.fenix");
        final Context baseCtx = makeContext(hostRef, app, null);
        final PackageManager pm = new HostPackageManager(pmFacts, baseCtx);
        final Context ctx = makeContext(hostRef, app, pm);

        Properties svcProps = new Properties();
        svcProps.setProperty("package", "org.mozilla.fenix");
        svcProps.setProperty("service.count", "3");
        svcProps.setProperty("service.0.name", "org.mozilla.fenix.LocalA");
        svcProps.setProperty("service.0.exported", "false");
        svcProps.setProperty("service.0.process", "org.mozilla.fenix:crashReportingProcess");
        svcProps.setProperty("service.1.name", "org.mozilla.fenix.LocalB");
        svcProps.setProperty("service.1.exported", "false");
        svcProps.setProperty("service.1.process", "org.mozilla.fenix:crashReportingProcess");
        svcProps.setProperty("service.2.name", "org.mozilla.fenix.IsoSvc");
        svcProps.setProperty("service.2.exported", "false");
        svcProps.setProperty("service.2.isolated", "true");
        svcProps.setProperty("service.2.process", "org.mozilla.fenix");

        final AtomicInteger execCount = new AtomicInteger();
        Executor countingExec = new Executor() {
            @Override public void execute(Runnable command) {
                execCount.incrementAndGet();
                command.run();
            }
        };
        ServiceConnection dummyConn = new ServiceConnection() {
            @Override public void onServiceConnected(ComponentName name, IBinder service) {}
            @Override public void onServiceDisconnected(ComponentName name) {}
        };

        hostRef[0] = new HostServices(ctx, app, svcProps);
        try {
            boolean sawLauncherError = false;
            try {
                ctx.bindService(
                        new Intent().setComponent(new ComponentName("org.mozilla.fenix", "org.mozilla.fenix.LocalA")),
                        Context.BIND_AUTO_CREATE,
                        countingExec,
                        dummyConn);
            } catch (UnsupportedOperationException e) {
                check(!e.getMessage().contains("Multiple components"), "unexpected multi-component error: " + e.getMessage());
                sawLauncherError = e.getMessage().contains("Separate service launcher")
                        || e.getMessage().contains("Isolated service launcher");
            }
            check(sawLauncherError, "expected remote process launcher unavailability when broker is not started");

            boolean sawIsoLauncherError = false;
            try {
                ctx.bindIsolatedService(
                        new Intent().setComponent(new ComponentName("org.mozilla.fenix", "org.mozilla.fenix.IsoSvc")),
                        Context.BIND_AUTO_CREATE,
                        "tab0",
                        countingExec,
                        dummyConn);
            } catch (UnsupportedOperationException e) {
                sawIsoLauncherError = e.getMessage().contains("launcher") || e.getMessage().contains("isolated");
            }
            check(sawIsoLauncherError, "expected isolated launcher unavailability when broker is not started");
            ctx.updateServiceGroup(dummyConn, 0, 1);
        } finally {
            hostRef[0].close();
            hostRef[0] = null;
        }

        // Context / ContextWrapper / Activity additions
        check(!ctx.isUiContext(), "plain Context should not be UI context");
        Display display = ctx.getDisplay();
        check(display != null, "getDisplay returned null");
        Context dispCtx = ctx.createDisplayContext(display);
        check(dispCtx != null && dispCtx.getDisplay() == display, "createDisplayContext mismatch");
        Context devCtx = ctx.createDeviceContext(0);
        check(devCtx != null, "createDeviceContext returned null");
        Context winCtx = ctx.createWindowContext(display, 0, null);
        check(winCtx != null && winCtx.isUiContext(), "createWindowContext should be UI context");
        AttributionSource attr = ctx.getAttributionSource();
        check(attr != null && "org.mozilla.fenix".equals(attr.getPackageName()), "AttributionSource mismatch");

        final AtomicBoolean listenerCalled = new AtomicBoolean();
        java.util.function.IntConsumer devListener = new java.util.function.IntConsumer() {
            @Override public void accept(int value) { listenerCalled.set(true); }
        };
        ctx.registerDeviceIdChangeListener(countingExec, devListener);
        ctx.unregisterDeviceIdChangeListener(devListener);
        check(!listenerCalled.get(), "listener should not fire unexpectedly");

        TestActivity act = new TestActivity(ctx);
        check(act.isUiContext(), "Activity should be UI context");
        ContextWrapper wrapper = new ContextWrapper(act);
        check(wrapper.getDisplay() != null, "ContextWrapper.getDisplay returned null");
        check(wrapper.createWindowContext(display, 0, null).isUiContext(), "ContextWrapper.createWindowContext should be UI context");

        // Local service bind with Executor + Activity binding release
        Properties localProps = new Properties();
        localProps.setProperty("package", "org.mozilla.fenix");
        localProps.setProperty("service.count", "1");
        localProps.setProperty("service.0.name", LocalEchoService.class.getName());
        localProps.setProperty("service.0.exported", "false");
        localProps.setProperty("service.0.process", "org.mozilla.fenix");
        hostRef[0] = new HostServices(ctx, app, localProps);
        try {
            final AtomicBoolean bound = new AtomicBoolean();
            ServiceConnection localConn = new ServiceConnection() {
                @Override public void onServiceConnected(ComponentName name, IBinder service) { bound.set(service != null); }
                @Override public void onServiceDisconnected(ComponentName name) {}
            };
            boolean ok = act.bindService(
                    new Intent().setComponent(new ComponentName("org.mozilla.fenix", LocalEchoService.class.getName())),
                    Context.BIND_AUTO_CREATE,
                    countingExec,
                    localConn);
            check(ok, "Executor bindService failed");
            drain();
            check(bound.get() && execCount.get() >= 1, "Executor ServiceConnection callback did not fire");
            act.updateServiceGroup(localConn, 0, 2);
            act.unbindService(localConn);
            drain();
        } finally {
            hostRef[0].close();
            hostRef[0] = null;
        }
    }

    private static void testStrictModeAndParcelBundle() {
        StrictMode.VmPolicy policy = new StrictMode.VmPolicy.Builder()
                .detectActivityLeaks()
                .detectContentUriWithoutPermission()
                .detectFileUriExposure()
                .detectLeakedRegistrationObjects()
                .detectLeakedSqlLiteObjects()
                .detectNonSdkApiUsage()
                .detectUnsafeIntentLaunch()
                .permitUnsafeIntentLaunch()
                .build();
        check(policy != null, "StrictMode.VmPolicy build failed");

        Parcel p = Parcel.obtain();
        try {
            List<String> names = Arrays.asList("alpha", "beta", "gamma");
            p.writeStringList(names);

            List<Object> mixed = new ArrayList<Object>();
            mixed.add("hello");
            mixed.add(Integer.valueOf(42));
            mixed.add(new Size(640, 480));
            mixed.add(new SizeF(1.5f, 2.5f));
            p.writeList(mixed);

            Intent[] intents = new Intent[] {
                    new Intent("org.mozilla.fenix.ONE"),
                    new Intent("org.mozilla.fenix.TWO")
            };
            p.writeParcelableArray(intents, 0);
            p.writeParcelable(new Intent("org.mozilla.fenix.THREE"), 0);
            p.writeSerializable(new TestPayload("ser", 99));
            p.writeValue(new Size(12, 34));

            p.setDataPosition(0);
            ArrayList<String> readStrings = p.createStringArrayList();
            check(names.equals(readStrings), "createStringArrayList mismatch: " + readStrings);

            ArrayList<Object> readMixed = new ArrayList<Object>();
            p.readList(readMixed, FenixRuntimeSmoke.class.getClassLoader());
            check(readMixed.size() == 4 && "hello".equals(readMixed.get(0)) && Integer.valueOf(42).equals(readMixed.get(1)),
                    "readList mismatch: " + readMixed);
            check(new Size(640, 480).equals(readMixed.get(2)), "Size mismatch in readList");

            Intent[] typedArr = p.readParcelableArray(Intent.class.getClassLoader(), Intent.class);
            check(typedArr != null && typedArr.length == 2 && "org.mozilla.fenix.TWO".equals(typedArr[1].getAction()),
                    "readParcelableArray(ClassLoader, Class) mismatch");

            Intent typedOne = p.readParcelable(Intent.class.getClassLoader(), Intent.class);
            check(typedOne != null && "org.mozilla.fenix.THREE".equals(typedOne.getAction()),
                    "readParcelable(ClassLoader, Class) mismatch");

            TestPayload payload = (TestPayload) p.readSerializable();
            check(payload != null && "ser".equals(payload.tag) && payload.count == 99, "readSerializable mismatch");

            Object v = p.readValue(FenixRuntimeSmoke.class.getClassLoader());
            check(new Size(12, 34).equals(v), "writeValue/readValue Size mismatch");
        } finally {
            p.recycle();
        }

        Bundle b = new Bundle();
        b.putSize("sz", new Size(100, 200));
        b.putSizeF("szf", new SizeF(3.25f, 4.5f));
        ArrayList<Intent> intentList = new ArrayList<Intent>();
        intentList.add(new Intent("org.mozilla.fenix.ITEM"));
        b.putParcelableArrayList("list", intentList);
        b.putParcelableArray("arr", new Parcelable[] { new Intent("org.mozilla.fenix.ARR") });
        SparseArray<Intent> sparse = new SparseArray<Intent>();
        sparse.put(7, new Intent("org.mozilla.fenix.SPARSE"));
        b.putSparseParcelableArray("sparse", sparse);

        Parcel bp = Parcel.obtain();
        try {
            b.writeToParcel(bp, 0);
            bp.setDataPosition(0);
            Bundle out = new Bundle();
            out.readFromParcel(bp);
            out.setClassLoader(Intent.class.getClassLoader());
            check(new Size(100, 200).equals(out.getSize("sz")), "Bundle Size mismatch");
            check(new SizeF(3.25f, 4.5f).equals(out.getSizeF("szf")), "Bundle SizeF mismatch");
            ArrayList<Intent> outList = out.getParcelableArrayList("list", Intent.class);
            check(outList != null && outList.size() == 1 && "org.mozilla.fenix.ITEM".equals(outList.get(0).getAction()),
                    "Bundle getParcelableArrayList(Class) mismatch");
            Intent[] outArr = out.getParcelableArray("arr", Intent.class);
            check(outArr != null && outArr.length == 1 && "org.mozilla.fenix.ARR".equals(outArr[0].getAction()),
                    "Bundle getParcelableArray(Class) mismatch");
            SparseArray<Intent> outSparse = out.getSparseParcelableArray("sparse", Intent.class);
            check(outSparse != null && outSparse.get(7) != null && "org.mozilla.fenix.SPARSE".equals(outSparse.get(7).getAction()),
                    "Bundle getSparseParcelableArray(Class) mismatch");
        } finally {
            bp.recycle();
        }
    }

    private static void testRenderNodeAndGraphics() {
        RenderNode parent = RenderNode.create("ComposeRoot", null);
        RenderNode child = RenderNode.create("ComposeChild", null);
        check(parent.setLeftTopRightBottom(0, 0, 32, 32), "setLeftTopRightBottom failed");
        child.setLeftTopRightBottom(4, 4, 28, 28);
        parent.setAlpha(0.9f);
        check(Math.abs(parent.getAlpha() - 0.9f) < 0.001f, "alpha getter mismatch");
        parent.setElevation(2f);
        parent.setCameraDistance(-16f);
        check(parent.getCameraDistance() != 0f, "cameraDistance should update");
        parent.setTranslationX(1f);
        parent.setTranslationY(2f);
        parent.setScaleX(1f);
        parent.setScaleY(1f);
        parent.setRotation(0f);
        parent.setRotationX(0f);
        parent.setRotationY(0f);
        parent.setPivotX(16f);
        parent.setPivotY(16f);
        parent.setClipToBounds(true);
        Outline outline = new Outline();
        outline.setRect(0, 0, 32, 32);
        parent.setOutline(outline);
        parent.setSpotShadowColor(Color.BLACK);
        parent.setAmbientShadowColor(Color.DKGRAY);

        Paint fill = new Paint();
        fill.setColor(Color.RED);
        DisplayListCanvas childCanvas = child.start(24, 24);
        childCanvas.drawRect(0, 0, 24, 24, fill);
        child.end(childCanvas);
        check(child.isValid(), "child RenderNode should be valid");

        DisplayListCanvas parentCanvas = parent.start(32, 32);
        parentCanvas.drawRenderNode(child);
        parent.end(parentCanvas);
        check(parent.isValid(), "parent RenderNode should be valid");

        parent.discardDisplayList();
        child.discardDisplayList();
        check(!parent.isValid(), "parent RenderNode should be invalid after discard");
    }

    private static void testFrameworkApis() throws Exception {
        check(IBinder.getSuggestedMaxIpcSizeBytes() == 65536, "IBinder max IPC size mismatch");
        Process.sendSignal(Process.myPid(), 0);

        NotificationChannel ch = new NotificationChannel("conv", "Conv", NotificationManager.IMPORTANCE_DEFAULT);
        ch.setConversationId("parent_ch", "conv_123");
        ch.setImportantConversation(true);
        check("parent_ch".equals(ch.getParentChannelId()) && "conv_123".equals(ch.getConversationId()) && ch.isImportantConversation(),
                "NotificationChannel conversation mismatch");
        Method encode = NotificationChannel.class.getDeclaredMethod("encode");
        encode.setAccessible(true);
        Method decode = NotificationChannel.class.getDeclaredMethod("decode", byte[].class);
        decode.setAccessible(true);
        NotificationChannel decoded = (NotificationChannel) decode.invoke(null, (byte[]) encode.invoke(ch));
        check("conv_123".equals(decoded.getConversationId()) && decoded.isImportantConversation(),
                "NotificationChannel encode/decode lost conversation metadata");

        final Properties pmFacts = new Properties();
        pmFacts.setProperty("package", "org.mozilla.fenix");
        pmFacts.setProperty("targetSdk", "34");
        pmFacts.setProperty("sourceDir", "/data/app/org.mozilla.fenix/base.apk");
        pmFacts.setProperty("dataDir", "/data/data/org.mozilla.fenix");
        final Context dummyCtx = makeContext(new HostServices[] {null}, new Application(), null);
        PackageManager pm = new HostPackageManager(pmFacts, dummyCtx);
        InstallSourceInfo isi = pm.getInstallSourceInfo("org.mozilla.fenix");
        check(isi != null, "getInstallSourceInfo returned null");
        check(pm.queryIntentContentProviders(new Intent("android.intent.action.MAIN"), PackageManager.ResolveInfoFlags.of(0)) != null,
                "queryIntentContentProviders returned null");

        Intent restart = Intent.makeRestartActivityTask(new ComponentName("org.mozilla.fenix", "org.mozilla.fenix.App"));
        check((restart.getFlags() & Intent.FLAG_ACTIVITY_NEW_TASK) != 0, "makeRestartActivityTask flags mismatch");
        String uriStr = restart.toUri(Intent.URI_INTENT_SCHEME);
        Intent parsed = Intent.parseUri(uriStr, Intent.URI_INTENT_SCHEME);
        check(parsed.getComponent() != null && "org.mozilla.fenix.App".equals(parsed.getComponent().getClassName()),
                "Intent.toUri/parseUri round-trip mismatch: " + uriStr);
        Intent norm = new Intent().setDataAndTypeAndNormalize(Uri.parse("HTTP://EXAMPLE.COM/path"), "TEXT/PLAIN");
        check("http://EXAMPLE.COM/path".equals(norm.getDataString()) && "text/plain".equals(norm.getType()),
                "setDataAndTypeAndNormalize mismatch: " + norm.getDataString() + " " + norm.getType());

        MotionEvent.PointerProperties[] props = new MotionEvent.PointerProperties[] { new MotionEvent.PointerProperties() };
        props[0].id = 0;
        props[0].toolType = MotionEvent.TOOL_TYPE_FINGER;
        MotionEvent.PointerCoords[] coords = new MotionEvent.PointerCoords[] { new MotionEvent.PointerCoords() };
        coords[0].setAxisValue(MotionEvent.AXIS_X, 10f);
        coords[0].setAxisValue(MotionEvent.AXIS_Y, 20f);
        coords[0].setAxisValue(MotionEvent.AXIS_PRESSURE, 0.5f);
        check(Math.abs(coords[0].getAxisValue(MotionEvent.AXIS_PRESSURE) - 0.5f) < 0.001f, "PointerCoords axis mismatch");
        MotionEvent ev = MotionEvent.obtain(100L, 100L, MotionEvent.ACTION_MOVE, 1, props, coords,
                0, 0, 1f, 1f, 0, 0, 0x1002, 0, 0, MotionEvent.CLASSIFICATION_NONE);
        MotionEvent.PointerCoords[] batch = new MotionEvent.PointerCoords[] { new MotionEvent.PointerCoords() };
        batch[0].setAxisValue(MotionEvent.AXIS_X, 30f);
        batch[0].setAxisValue(MotionEvent.AXIS_Y, 40f);
        ev.addBatch(116L, batch, 0);
        check(ev.getHistorySize() == 1 && ev.getHistoricalEventTime(0) == 100L, "MotionEvent history mismatch");
        check(Math.abs(ev.getRawX(0) - 30f) < 0.001f && Math.abs(ev.getRawY(0) - 40f) < 0.001f, "getRawX/Y(0) mismatch");
        Matrix m = new Matrix();
        m.setTranslate(5f, 10f);
        ev.transform(m);
        check(Math.abs(ev.getX(0) - 35f) < 0.001f && Math.abs(ev.getY(0) - 50f) < 0.001f, "MotionEvent.transform mismatch");
        ev.recycle();

        RemoteViews rv = new RemoteViews("org.mozilla.fenix", 101);
        rv.setTextViewText(1, "Tab");
        rv.setViewVisibility(1, 0);
        rv.setBoolean(1, "setEnabled", true);
        check(rv.getPackage().equals("org.mozilla.fenix") && rv.getLayoutId() == 101, "RemoteViews mismatch");

        ContentResolver cr = dummyCtx.getContentResolver();
        ClipData clip = ClipData.newUri(cr, "label", Uri.parse("https://mozilla.org"));
        clip.getDescription().setExtras(new PersistableBundle());
        check(clip.getItemCount() == 1 && clip.getDescription().getExtras() != null, "ClipData.newUri/setExtras mismatch");

        ShortcutManager sm = ShortcutManager.shirazForProcess("org.mozilla.fenix");
        ShortcutInfo si = new ShortcutInfo.Builder(dummyCtx, "s1").setShortLabel("New Tab").setIntent(new Intent("android.intent.action.VIEW")).build();
        sm.pushDynamicShortcut(si);
        check(sm.updateShortcuts(Collections.singletonList(si)), "updateShortcuts failed");
        check(!sm.getShortcuts(ShortcutManager.FLAG_MATCH_DYNAMIC).isEmpty(), "getShortcuts mismatch");

        HostStorage hostStorage = new HostStorage(new File("build"), "org.mozilla.fenix");
        StorageManager stm = StorageManager.shirazForStorage(hostStorage);
        check(stm.getStorageVolumes() != null, "StorageManager.getStorageVolumes null");
        StorageStatsManager ssm = StorageStatsManager.shirazForStorage(hostStorage);
        check(ssm.getFreeBytes(StorageManager.UUID_DEFAULT) >= 0L, "StorageStatsManager.getFreeBytes negative");

        check(dummyCtx.getDisplay().getHdrSdrRatio() >= 1.0f, "getHdrSdrRatio invalid");
        PowerManager pmgr = new PowerManager();
        check(!pmgr.isDeviceLightIdleMode(), "isDeviceLightIdleMode unexpected");
        BackEvent be = new BackEvent(1f, 2f, 0.5f, BackEvent.EDGE_LEFT, 1234L);
        check(be.getFrameTimeMillis() == 1234L, "BackEvent.getFrameTimeMillis mismatch");
    }

    public static void main(String[] args) throws Exception {
        Looper.prepareMainLooper();
        try {
            testServicesAndContext();
            testStrictModeAndParcelBundle();
            testRenderNodeAndGraphics();
            testFrameworkApis();
            System.out.println("FENIX_RUNTIME_SMOKE_OK");
        } finally {
            Looper.shirazShutdownMain();
        }
    }
}
