// SPDX-License-Identifier: GPL-3.0-only
package shiraz.runtime;
import android.app.Activity;
import android.app.ActivityManager;
import android.app.Application;
import android.content.Context;
import android.content.ContextWrapper;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.os.Bundle;
import android.view.View;
import java.io.File;
import java.io.FileInputStream;
import java.io.InputStreamReader;
import java.util.Properties;
import android.content.pm.PackageManager;
import android.content.pm.ApplicationInfo;
import java.io.FileOutputStream;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;

/** Initial host activity lifecycle and programmatic View startup frame. */
public final class ActivityRunner {
    private static final boolean MOBILE = "mobile".equalsIgnoreCase(System.getenv("SHIRAZ_FORM_FACTOR"))
            || "phone".equalsIgnoreCase(System.getenv("SHIRAZ_FORM_FACTOR"));
    static String activityProcessName(String pkg,String declared) {
        String value=declared==null?pkg:declared;
        String plain=value.startsWith(pkg+":")?value.substring(pkg.length()+1):value;
        if(value.length()>1024||!plain.matches("[A-Za-z_$][A-Za-z0-9_$]*(\\.[A-Za-z_$][A-Za-z0-9_$]*)*"))throw new IllegalArgumentException("Invalid activity process name");
        return value;
    }

    static final class HostContext extends Context {
        private final String name;
        private final TestLocationConfig testLocation;
        private final CapturePermissions capture;
        private final Properties permissionMetadata=new Properties();
        private final Application application;
        private ActivityManager activities;
        private android.media.AudioManager audio;
        private android.media.MediaRouter mediaRouter;
        private android.media.metrics.MediaMetricsManager mediaMetrics;
        private HostWindowManager windows;
        private HostSensorManager sensors;
        private android.hardware.display.DisplayManager displays;
        private android.content.ClipboardManager clipboard;
        private android.telecom.TelecomManager telecom;
        private android.os.UserManager users;
        private android.app.job.JobScheduler jobs;
        private android.app.AlarmManager alarms;
        private android.app.DownloadManager downloads;
        private android.os.storage.StorageManager storageManager;
        private android.app.usage.StorageStatsManager storageStatsManager;
        private android.view.accessibility.AccessibilityManager accessibility;
        private android.app.NotificationManager notifications;
        private android.content.pm.ShortcutManager shortcuts;
        private android.hardware.camera2.CameraManager cameraManager;
        private static final java.util.Set<String> ABSENT_SERVICES = new java.util.HashSet<String>(java.util.Arrays.asList("phone", "wifip2p", "bluetooth", "vibrator", "vibrator_manager", "usb", "nfc", "keyguard", "power", "batterymanager", "storage", "uimode", "media_session", "media_router", "mediaprojection", "launcherapps", "restrictions", "servicediscovery", "wallpaper", "search", "textservices", "textclassification", "captioning", "input", "usagestats", "role", "print", "dropbox", "consumer_ir", "tv_input", "locale", PERSISTENT_DATA_BLOCK_SERVICE));
        private HostBroadcasts broadcasts;
        final HostServices services;
        private final ActivityLaunchQueue launches;
        private final HostPackageManager packages;
        private final int width, height, densityDpi;
        private android.content.res.Resources resources;
        private android.content.res.Resources.Theme theme;
        private final HostPreferences preferences;
        private final HostStorage storage;
        private HostProtectedStorageContext deviceStorage;
        @Override public boolean isCredentialProtectedStorage(){return true;}
        @Override public Context createCredentialProtectedStorageContext(){return this;}
        @Override public synchronized Context createDeviceProtectedStorageContext(){
            if(deviceStorage==null)deviceStorage=new HostProtectedStorageContext(this);
            return deviceStorage;
        }
        private boolean foreground = true;
        HostContext(String name, File data, HostStorage storage, Application application, Properties metadata, int width, int height, int densityDpi) {
            this.densityDpi=densityDpi;
            testLocation=TestLocationConfig.fromEnvironment();permissionMetadata.putAll(metadata);
            capture=new CapturePermissions(data,metadata.getProperty("label",name),metadata);CapturePermissions.install(capture);
            this.width = width; this.height = height; this.name = name;
            this.application = application; this.packages = new HostPackageManager(metadata, this);
            this.preferences = new HostPreferences(new File(data, "preferences"));
            this.services = new HostServices(this,application,metadata);
            this.activities = ActivityManager.shirazForProcess(Application.getProcessName()==null?name:Application.getProcessName(),this);
            ActivityManager.shirazInstall(activities,new java.util.function.IntSupplier(){public int getAsInt(){return services.processImportance();}});
            this.launches = new ActivityLaunchQueue(new ActivityLaunchResolver(name,packages));
            this.storage = storage;
        }
        private boolean ownSignaturePermission(String permission){int count=Integer.parseInt(permissionMetadata.getProperty("ownSignaturePermission.count","0"));if(count<0||count>1024)throw new IllegalArgumentException("Own permission count");if(!permission.startsWith(name+"."))return false;for(int i=0;i<count;i++)if(permission.equals(permissionMetadata.getProperty("ownSignaturePermission."+i)))return true;return false;}
        private boolean declaredNormalPermission(String permission){
            if(!"android.permission.WAKE_LOCK".equals(permission)&&!"android.permission.INTERNET".equals(permission)&&!"android.permission.ACCESS_NETWORK_STATE".equals(permission)&&!ForegroundServicePermissions.isNormalPermission(permission))return false;
            int count=Integer.parseInt(permissionMetadata.getProperty("permission.count","0"));
            if(count<0||count>1024)throw new IllegalArgumentException("Permission count");
            for(int i=0;i<count;i++)if(permission.equals(permissionMetadata.getProperty("permission."+i)))return true;
            return false;
        }
        @Override public int checkPermission(String permission,int pid,int uid){
            if(permission==null)throw new IllegalArgumentException("permission");
            if("android.permission.ACCOUNT_MANAGER".equals(permission))return AuthenticatorEndpoint.permits(pid,uid)?PackageManager.PERMISSION_GRANTED:PackageManager.PERMISSION_DENIED;
            ServiceBrokerClient broker=RuntimeBroker.client();
            if(broker!=null&&!permission.startsWith("android.")){
                if(uid<0)return PackageManager.PERMISSION_DENIED;
                try{return broker.checkPermission(permission,"uid",Integer.valueOf(uid));}
                catch(java.io.IOException error){throw new IllegalStateException("Registered permission query unavailable",error);}
            }
            return pid==android.os.Process.myPid()&&uid==android.os.Process.myUid()&&(ownSignaturePermission(permission)||declaredNormalPermission(permission)||capture.granted(permission)||testLocation!=null&&testLocation.grants(permission,permissionMetadata))?PackageManager.PERMISSION_GRANTED:PackageManager.PERMISSION_DENIED;
        }
        @Override public void startActivity(android.content.Intent intent,android.os.Bundle options){if(options!=null&&!options.isEmpty())throw new UnsupportedOperationException("Activity options");launches.enqueue(intent);}
        @Override protected ActivityLaunchQueue shirazActivityLaunches(){return launches;}
        @Override protected HostServices shirazServices(){return services;}
        private ReceiverHost receiverHost;
        synchronized boolean hasInboundReceiverWork(){return receiverHost!=null&&receiverHost.hasWork();}
        synchronized void startReceiverHost()throws java.io.IOException {
            ServiceBrokerClient broker=RuntimeBroker.client();
            if(broker!=null&&receiverHost==null)receiverHost=new ReceiverHost(broker,name,shirazBroadcasts());
        }
        @Override protected synchronized HostBroadcasts shirazBroadcasts() { if (broadcasts == null) broadcasts = new HostBroadcasts(this); return broadcasts; }
        private android.view.inputmethod.InputMethodManager inputMethod;
        private android.view.autofill.AutofillManager autofill;
        private android.location.LocationManager locations;
        private android.net.ConnectivityManager connectivity;
        private android.net.wifi.WifiManager wifi;
        private android.view.LayoutInflater inflater;
        private android.os.PowerManager power;
        private android.os.BatteryManager battery;
        private android.telephony.SubscriptionManager subscriptions;
        private android.app.AppOpsManager appOps;
        private android.app.KeyguardManager keyguard;
        private android.app.admin.DevicePolicyManager devicePolicy;
        @Override public synchronized Object getSystemService(String service) {
            if(STORAGE_STATS_SERVICE.equals(service)){if(storageStatsManager==null)storageStatsManager=android.app.usage.StorageStatsManager.shirazForStorage(storage);return storageStatsManager;}
            if(STORAGE_SERVICE.equals(service)){if(storageManager==null)storageManager=android.os.storage.StorageManager.shirazForStorage(storage);return storageManager;}
            if(DOWNLOAD_SERVICE.equals(service)){if(downloads==null)downloads=android.app.DownloadManager.shirazForHost(this);return downloads;}
            if(VIBRATOR_SERVICE.equals(service))return new android.os.Vibrator();
            if("uimode".equals(service))return new android.app.UiModeManager(this);
            if(MEDIA_ROUTER_SERVICE.equals(service)){if(mediaRouter==null)mediaRouter=android.media.MediaRouter.shirazForHost(this);return mediaRouter;}
            if (MEDIA_METRICS_SERVICE.equals(service)) {
                if (mediaMetrics == null) mediaMetrics = new android.media.metrics.MediaMetricsManager();
                return mediaMetrics;
            }
            if(AUDIO_SERVICE.equals(service)){if(audio==null)audio=android.media.AudioManager.shirazForProcess();return audio;}
            if(BATTERY_SERVICE.equals(service)){if(battery==null)battery=android.os.BatteryManager.shirazForContext(this);return battery;}
            if(POWER_SERVICE.equals(service)){if(power==null)power=android.os.PowerManager.shirazForContext(this);return power;}
            if(RESTRICTIONS_SERVICE.equals(service))return new android.content.RestrictionsManager();
            if(DEVICE_POLICY_SERVICE.equals(service)){if(devicePolicy==null)devicePolicy=new android.app.admin.DevicePolicyManager();return devicePolicy;}
            if(KEYGUARD_SERVICE.equals(service)){if(keyguard==null)keyguard=new android.app.KeyguardManager();return keyguard;}
            if(NFC_SERVICE.equals(service))return new android.nfc.NfcManager(this);
            if(ACCOUNT_SERVICE.equals(service))return android.accounts.AccountManager.get(this);
            if(TELEPHONY_SUBSCRIPTION_SERVICE.equals(service)){if(subscriptions==null)subscriptions=new android.telephony.SubscriptionManager();return subscriptions;}
            if(TELEPHONY_SERVICE.equals(service))return new android.telephony.TelephonyManager();
            if(APP_OPS_SERVICE.equals(service)){if(appOps==null)appOps=new android.app.AppOpsManager(this);return appOps;}
            if(WIFI_SERVICE.equals(service)){capture.wifiAccess("service:requested");if(wifi==null)wifi=android.net.wifi.WifiManager.shirazForHost(capture);return wifi;}
            if(CONNECTIVITY_SERVICE.equals(service)){if(connectivity==null)connectivity=android.net.ConnectivityManager.shirazForHost();return connectivity;}
            if(INPUT_SERVICE.equals(service))return android.hardware.input.InputManager.getInstance();
            if(INPUT_METHOD_SERVICE.equals(service)){if(inputMethod==null)inputMethod=android.view.inputmethod.InputMethodManager.shirazHost(new android.view.inputmethod.InputMethodManager.KeyboardController(){public boolean setVisible(boolean visible){return NativeSurface.requestTextInput(visible);}});return inputMethod;}
            if(AUTOFILL_SERVICE.equals(service)){if(autofill==null)autofill=android.view.autofill.AutofillManager.shirazUnavailable();return autofill;}
            if(LOCATION_SERVICE.equals(service)){if(locations==null){locations=android.location.LocationManager.shirazForTest(this,testLocation);services.trackLocationManager(locations);}locations.shirazSetForeground(foreground);return locations;}
            if(SHORTCUT_SERVICE.equals(service)){if(shortcuts==null)shortcuts=android.content.pm.ShortcutManager.shirazForProcess(name);return shortcuts;}
            if(ACCESSIBILITY_SERVICE.equals(service)){if(accessibility==null)accessibility=android.view.accessibility.AccessibilityManager.shirazCreate();return accessibility;}
            if(LAYOUT_INFLATER_SERVICE.equals(service)){if(inflater==null)inflater=new HostLayoutInflater(this);return inflater;}
            if (NOTIFICATION_SERVICE.equals(service)) {
                if (notifications == null) {
                    android.os.StrictMode.ThreadPolicy old = android.os.StrictMode.allowThreadDiskWrites();
                    try { notifications = android.app.NotificationManager.shirazForProcess(name, storage.notificationPolicy()); }
                    finally { android.os.StrictMode.setThreadPolicy(old); }
                }
                return notifications;
            }
            if (SENSOR_SERVICE.equals(service)) {
                if (sensors == null) sensors = new HostSensorManager();
                return sensors;
            }
            if (CAMERA_SERVICE.equals(service)) {
                if (cameraManager == null) {
                    cameraManager = new android.hardware.camera2.CameraManager(this);
                }
                return cameraManager;
            }
            if (CLIPBOARD_SERVICE.equals(service)) {
                if (clipboard == null) clipboard = new android.content.ClipboardManager();
                return clipboard;
            }
            if (DISPLAY_SERVICE.equals(service)) {
                if (displays == null) displays = new android.hardware.display.DisplayManager(getResources());
                return displays;
            }
            if (WINDOW_SERVICE.equals(service)) {
                if (windows == null) windows = new HostWindowManager(getResources());
                return windows;
            }
            if (USER_SERVICE.equals(service)) {
                if (users == null) users = new android.os.UserManager(this);
                return users;
            }
            if (ALARM_SERVICE.equals(service)) {
                if (alarms == null) alarms = new android.app.AlarmManager();
                return alarms;
            }
            if (JOB_SCHEDULER_SERVICE.equals(service)) {
                if (jobs == null) jobs = new android.app.job.JobScheduler(services);
                return jobs;
            }
            if (TELECOM_SERVICE.equals(service)) {
                if (telecom == null) telecom = new android.telecom.TelecomManager();
                return telecom;
            }
            if (ABSENT_SERVICES.contains(service)) return null;
            if (!ACTIVITY_SERVICE.equals(service)) throw new UnsupportedOperationException("System service is not implemented: " + service);
            if (activities == null) {
                activities = ActivityManager.shirazForProcess(Application.getProcessName()==null?name:Application.getProcessName(),this);
                activities.shirazSetForeground(foreground);
            }
            return activities;
        }
        synchronized void foreground(boolean value) {
            foreground = value;capture.setForeground(value);
            if(locations!=null)locations.shirazSetForeground(value);
            if (activities != null) activities.shirazSetForeground(value);
        }
        @Override public synchronized android.content.res.Resources getResources() {
            if (resources == null) {
                resources = android.content.res.Resources.shirazOpen(getPackageCodePath(), getApplicationInfo().splitSourceDirs, width, height, densityDpi);
                // Desktop sessions supply a hardware keyboard via SDL; mobile shells
                // (SpectreOS/Wisp with Stevia OSK) report no hardware keyboard so text fields
                // open the Wayland zwp_text_input_v3 on-screen keyboard automatically.
                android.content.res.Configuration input=new android.content.res.Configuration();
                if (MOBILE) {
                    input.keyboard=android.content.res.Configuration.KEYBOARD_NOKEYS;
                    input.keyboardHidden=android.content.res.Configuration.KEYBOARDHIDDEN_YES;
                    input.hardKeyboardHidden=android.content.res.Configuration.HARDKEYBOARDHIDDEN_YES;
                    input.touchscreen=android.content.res.Configuration.TOUCHSCREEN_FINGER;
                } else {
                    input.keyboard=android.content.res.Configuration.KEYBOARD_QWERTY;
                    input.keyboardHidden=android.content.res.Configuration.KEYBOARDHIDDEN_NO;
                    input.hardKeyboardHidden=android.content.res.Configuration.HARDKEYBOARDHIDDEN_NO;
                }
                resources.updateConfiguration(input,null);
            }
            return resources;
        }
        void close() {try{closeServices();}finally{if(power!=null)power.shirazClose();}}
        private void closeServices() {
            if(connectivity!=null)connectivity.shirazClose();
            if(receiverHost!=null)receiverHost.close();
            if(jobs!=null)jobs.shirazClose();
            if(alarms!=null)alarms.shirazClose();
            if(downloads!=null)downloads.shirazClose();
            launches.close();
            if(locations!=null)locations.shirazClose();
            try { try { services.close(); } finally { try { if (broadcasts != null) broadcasts.close(); } finally { if (notifications != null) notifications.shirazClose(); } } }
            finally {
                if(accessibility!=null)accessibility.shirazClose();
                // Services have ended and the windowless lifetime is over. Join
                // guest handlers before closing resources they may still read.
                // On timeout keep resources alive until DedicatedProcess exits.
                shirazSyncAdapters().close(5000);
                shirazContentObservers().close();
                android.os.HandlerThread.shirazShutdown(5000);
                try{try{preferences.finishProcess();}finally{if(deviceStorage!=null)deviceStorage.finishProcess();}}finally{if(resources!=null)resources.shirazClose();}
            }
        }
        @Override public synchronized void setTheme(int id) { getTheme().applyStyle(id, true); }
        @Override public synchronized android.content.res.Resources.Theme getTheme() {
            if (theme == null) theme = getResources().newTheme();
            return theme;
        }
        @Override public android.content.SharedPreferences getSharedPreferences(String name, int mode) { return preferences.get(name, mode); }
        @Override public boolean deleteSharedPreferences(String name) { return preferences.delete(name); }
        @Override public PackageManager getPackageManager() { return packages; }
        @Override public ApplicationInfo getApplicationInfo() {
            try { return packages.getApplicationInfo(name, 0); }
            catch (PackageManager.NameNotFoundException error) { throw new IllegalStateException(error); }
        }
        @Override public String getPackageName() { return name; }
        @Override public Context getApplicationContext() { return application; }
        @Override public File getDatabasePath(String name) { return storage.databasePath(name); }
        @Override public String[] databaseList() { return storage.databases(); }
        @Override public File getFileStreamPath(String name){return storage.filePath(name);}
        @Override public File getFilesDir() { return storage.files(); }
        @Override public File getCacheDir() { return storage.cache(); }
        @Override public File getDataDir() { return storage.data(); }
        @Override public File getCodeCacheDir() { return storage.codeCache(); }
        @Override public File getNoBackupFilesDir() { return storage.noBackup(); }
        @Override public File getDir(String name, int mode) { return storage.named(name, mode); }
        @Override public File getExternalFilesDir(String type) { return storage.externalFiles(type); }
        @Override public File getExternalCacheDir() { return storage.externalCache(); }
        @Override public File getObbDir() { return storage.obb(); }
        @Override public File[] getExternalMediaDirs() { return new File[]{storage.media()}; }
    }
    static void attach(ContextWrapper object, Context context) throws Exception {
        Method attach = ContextWrapper.class.getDeclaredMethod("attachBaseContext", Context.class);
        attach.setAccessible(true); attach.invoke(object, context);
    }
    private static void snapshot(File path, Bitmap bitmap) throws Exception {
        java.nio.file.Path target=path.toPath().toAbsolutePath();
        java.nio.file.Path temporary=java.nio.file.Files.createTempFile(target.getParent(),".shiraz-frame-",".ppm");
        try {
            writeSnapshot(temporary.toFile(),bitmap);
            java.nio.file.Files.move(temporary,target,java.nio.file.StandardCopyOption.ATOMIC_MOVE,java.nio.file.StandardCopyOption.REPLACE_EXISTING);
        } finally {java.nio.file.Files.deleteIfExists(temporary);}
    }
    private static void writeSnapshot(File path, Bitmap bitmap) throws Exception {
        int width=bitmap.getWidth(),height=bitmap.getHeight();
        try (FileOutputStream stream = new FileOutputStream(path)) {
            stream.write(("P6\n" + width + " " + height + "\n255\n").getBytes(StandardCharsets.US_ASCII));
            bitmap.shirazWriteRgb(stream);
        }
    }
    private static void startupStage(String stage){
        System.err.println("SHIRAZ_MOTION event="+stage+" t_us="+System.nanoTime()/1000);
    }
    public static void main(final String[] args) {
        if ("1".equals(System.getenv("SHIRAZ_ANIMATION_PROFILE"))){
            long start=System.nanoTime()/1000, request=0;
            String stamp=System.getenv("SHIRAZ_REQUEST_US");
            if(stamp!=null)try{request=Long.parseLong(stamp);}catch(NumberFormatException ignored){}
            System.err.println("SHIRAZ_MOTION event=start t_us="+start
                +(request>0&&request<=start?" request_us="+request:""));
        }
        DedicatedProcess.run(new DedicatedProcess.Task(){public void run() throws Throwable {
            HostTlsProvider.install();
            android.os.Looper.prepareMainLooper();
            AnimationProfile.startSampling(args);
            boolean profile="1".equals(System.getenv("SHIRAZ_PROFILE_METHODS"));
            if(profile){
                if(args.length!=9)throw new IllegalArgumentException("Profiling requires normal activity arguments");
                File directory=new File(args[6],"cache");
                if(!directory.isDirectory()&&!directory.mkdirs())throw new java.io.IOException("Cannot create method trace directory");
                dalvik.system.VMDebug.startMethodTracing(new File(directory,"shiraz-methods.trace").getAbsolutePath(),8*1024*1024,0,true,1000);
            }
            try {
                RuntimeBroker.attach();
                String launchFd=System.getenv("SHIRAZ_ACTIVITY_FD"),launchUid=System.getenv("SHIRAZ_ACTIVITY_CALLER_UID");
                if(launchFd==null&&launchUid==null)ActivityRunner.run(args,null);
                else {
                    if(args.length!=9||RuntimeBroker.client()==null||launchFd==null||launchUid==null)throw new SecurityException("Incomplete admitted activity channel");
                    int fd=Integer.parseInt(launchFd),uid=Integer.parseInt(launchUid);
                    if(fd<3||launchFd.equals(System.getenv("SHIRAZ_BROKER_FD")))throw new SecurityException("Invalid activity descriptor");
                    try(ActivityLaunchEndpoint endpoint=new ActivityLaunchEndpoint(args[0],args[2],uid);
                        android.os.BinderTransport transport=new android.os.BinderTransport(fd,endpoint,uid)){
                        transport.remoteRoot().linkToDeath(endpoint,0);
                        android.content.Intent initial=endpoint.await(30,java.util.concurrent.TimeUnit.SECONDS);
                        ActivityRunner.run(args,initial);
                        // Keep callback capabilities alive while the peer receives the
                        // terminal result and closes its endpoint, with bounded teardown.
                        if(!transport.awaitClosed(5,java.util.concurrent.TimeUnit.SECONDS))throw new java.io.IOException("Activity launch peer teardown timed out");
                    }
                }
            }
            finally { AnimationProfile.stopSampling();try{RuntimeBroker.close();}finally{if(profile)dalvik.system.VMDebug.stopMethodTracing();} }
        }},new DedicatedProcess.Task(){public void run() throws Throwable {
            android.app.ActivityThread.shirazClear();
            DesktopFilePicker.shutdown();
            try { android.os.AsyncTask.shirazShutdown(); }
            finally {
                try { try { android.database.sqlite.SQLiteDatabase.shirazShutdown(); } finally { try { android.media.SoundPool.shirazShutdown(); } finally { android.speech.tts.TextToSpeech.shirazShutdown(); } } }
                finally {
                    try { try { android.widget.PopupWindow.shirazClear();DialogOverlay.clear(); } finally { ToastOverlay.clear();TooltipOverlay.clear(); } }
                    finally { try { android.os.Environment.shirazShutdown(); } finally { android.os.Looper.shirazShutdownMain(); } }
                }
            }
        }});
    }
    private static void run(String[] args,android.content.Intent initialIntent) throws Exception {
        if (args.length != 9) throw new IllegalArgumentException("package application activity width height frames data snapshot metadata");
        final boolean traceFrames="1".equals(System.getenv("SHIRAZ_TRACE_FRAMES"));
        final boolean traceInput="1".equals(System.getenv("SHIRAZ_TRACE_INPUT"));
        final boolean profileMotion="1".equals(System.getenv("SHIRAZ_ANIMATION_PROFILE"));
        final boolean singleWindow=MOBILE&&"1".equals(System.getenv("SHIRAZ_SINGLE_WINDOW"));
        final boolean traceNav=traceFrames||traceInput||profileMotion||"1".equals(System.getenv("SHIRAZ_NAV_TIMING"));
        final boolean liveSnapshot="1".equals(System.getenv("SHIRAZ_LIVE_SNAPSHOT"));
        if(liveSnapshot&&"-".equals(args[7]))throw new IllegalArgumentException("Live capture requires a snapshot path");
        String name = args[0];
        final String processName=activityProcessName(name,System.getProperty("shiraz.activityProcess"));
        Application.shirazSetProcessName(processName);ServiceProcess.configure(args);
        int width = Integer.parseInt(args[3]), height = Integer.parseInt(args[4]), frames = Integer.parseInt(args[5]);
        if (width <= 0 || height <= 0 || width > 8192 || height > 8192 || (long) width * height > 16 * 1024 * 1024 || (frames != -1 && (frames < 1 || frames > 600)))
            throw new IllegalArgumentException("Invalid activity geometry/frame limit");
        try(final NativeSurface.HostDisplay display=NativeSurface.prepareDisplay(width,height)) {
        NativeSurface.prepareNativeLooper();
        if(profileMotion)startupStage("display_ready");
        width=display.width;height=display.height;
        final int startupDensity=display.densityDpi;
        HostInput.updateTouchscreen(NativeSurface.hasTouchscreen());
        android.content.res.Resources.shirazSetSystemDisplay(width,height,startupDensity);
        Properties metadata = new Properties();
        try (InputStreamReader reader = new InputStreamReader(new FileInputStream(args[8]), StandardCharsets.UTF_8)) { metadata.load(reader); }
        if (!name.equals(metadata.getProperty("package"))) throw new IllegalArgumentException("Package metadata identity mismatch");
        // ServiceProcess has already saved the ART command for child launches.
        // Set the native name before loading app classes, as Android does when
        // binding the application. Some host launchers lack writable argv space;
        // keep those applications runnable and report that limitation explicitly.
        try { android.os.Process.setArgV0(processName); }
        catch (IllegalArgumentException unsupported) {
            System.err.println("SHIRAZ_UNSUPPORTED process-name: native argv storage unavailable or name too long");
        }
        HostNetworkPolicy.install(metadata);
        HostStorage storage = new HostStorage(new File(args[6]), name);
        android.os.Environment.shirazInitialize(storage);
        HostKeyStoreProvider.install(storage.files());
        android.os.Process.shirazSetDumpable("true".equals(metadata.getProperty("debuggable")));
        android.app.ActivityThread.shirazPrepare(name, metadata);
        if(profileMotion)startupStage("process_ready");
        Application app = Class.forName(args[1]).asSubclass(Application.class).newInstance();
        HostContext context = new HostContext(name, new File(args[6]), storage, app, metadata, width, height, startupDensity);
        android.os.StrictMode.ThreadPolicy oldPolicy = android.os.StrictMode.getThreadPolicy();
        if (context.getApplicationInfo().targetSdkVersion >= 11)
            android.os.StrictMode.setThreadPolicy(new android.os.StrictMode.ThreadPolicy.Builder().detectNetwork().penaltyDeathOnNetwork().build());
        try {
            android.app.ActivityThread.shirazBind(app, name);
            attach(app, context);if(context.getApplicationInfo().theme!=0)context.setTheme(context.getApplicationInfo().theme);context.capture.setAppName(context.packages.getApplicationLabel(context.getApplicationInfo()));
            if(profileMotion)startupStage("app_attached");
            ProviderHost.attach(context, metadata);
            if(profileMotion)startupStage("providers_ready");
            app.onCreate();context.startReceiverHost();
            if(profileMotion)startupStage("app_created");
            final android.view.ViewTreeObserver[] windowObserver={android.view.ViewTreeObserver.shirazCreateWindowObserver()};
            final View[] attachedRoot={null};
            final java.util.IdentityHashMap<Activity,OrientationRequest> orientations=new java.util.IdentityHashMap<Activity,OrientationRequest>();
            final java.util.IdentityHashMap<Activity,android.content.res.Configuration> configurations=new java.util.IdentityHashMap<Activity,android.content.res.Configuration>();
            final boolean[] backgroundEligible={false};
            ActivityTasks stack=new ActivityTasks(new ActivityStack.Factory(){public ActivityLifecycle create(final android.content.Intent launch){
                final android.content.pm.ActivityInfo launchInfo;
                try{launchInfo=context.getPackageManager().getActivityInfo(launch.getComponent(),0);}
                catch(android.content.pm.PackageManager.NameNotFoundException missing){throw new android.content.ActivityNotFoundException(launch.getComponent().flattenToString());}
                final String className=launchInfo.targetActivity!=null?launchInfo.targetActivity:launchInfo.name;
                ActivityConfigurationPolicy policy=new ActivityConfigurationPolicy(metadata,className,context.getApplicationInfo().targetSdkVersion);
                policy.setSizeConfigurations(context.getResources().getSizeConfigurations());
                android.util.DisplayMetrics metrics=context.getResources().getDisplayMetrics();
                final OrientationRequest orientation=new OrientationRequest(policy.requestedOrientation(),metrics.widthPixels,metrics.heightPixels);
                return new ActivityLifecycle(new ActivityLifecycle.Factory(){public Activity create(){
                    try{Activity instance=Class.forName(className).asSubclass(Activity.class).newInstance();instance.shirazBindComponent(launch.getComponent(),className);instance.setIntent(launch.shirazBroadcastCopy());instance.shirazBindOrientation(orientation);attach(instance,context);android.content.pm.ActivityInfo info=context.getPackageManager().getActivityInfo(instance.getComponentName(),0);if(info.getThemeResource()!=0)instance.setTheme(info.getThemeResource());
                        CharSequence title=info.nonLocalizedLabel!=null?info.nonLocalizedLabel:info.labelRes!=0?instance.getString(info.labelRes):context.getPackageManager().getApplicationLabel(info.applicationInfo);instance.shirazBindTitle(title);instance.getLayoutInflater().setPrivateFactory(instance);orientations.put(instance,orientation);configurations.put(instance,new android.content.res.Configuration(instance.getResources().getConfiguration()));return instance;}
                    catch(Exception error){throw new IllegalStateException("Cannot construct activity",error);}
                }},new ActivityLifecycle.Cleanup(){public void detached(Activity old){orientations.remove(old);configurations.remove(old);if(attachedRoot[0]!=null&&attachedRoot[0]==old.shirazContentView()){try{android.widget.PopupWindow.shirazClear();DialogOverlay.clear();}finally{attachedRoot[0].shirazDetachTree();attachedRoot[0]=null;windowObserver[0].shirazKill();windowObserver[0]=android.view.ViewTreeObserver.shirazCreateWindowObserver();}}}},policy,context.getApplicationInfo().targetSdkVersion);
            }},new ActivityStack.Activation(){public void prepare(ActivityLifecycle lifecycle){
                Activity previous=lifecycle.current();android.content.res.Configuration before=configurations.get(previous),next=new android.content.res.Configuration(previous.getResources().getConfiguration());
                int changed=new android.content.res.Configuration(before).updateFrom(next);
                if(changed!=0)lifecycle.reconfigure(before,next,changed,new Runnable(){public void run(){}});
                configurations.put(lifecycle.current(),new android.content.res.Configuration(lifecycle.current().getResources().getConfiguration()));
            }});
            Throwable activityFailure=null;
            try {
                android.content.Intent firstLaunch=initialIntent!=null?initialIntent:new android.content.Intent(android.content.Intent.ACTION_MAIN).addCategory(android.content.Intent.CATEGORY_LAUNCHER).setComponent(new android.content.ComponentName(name,args[2]));
                stack.launch(firstLaunch,context.getPackageManager().getActivityInfo(firstLaunch.getComponent(),0).launchMode);
                if(profileMotion)startupStage("activity_created");
                final Activity activity=stack.current();
                if (stack.current()!=null) {
                    activity.shirazTakeTransition();
                    final Bitmap[] bitmap = {Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)};
                    bitmap[0].setDensity(startupDensity);
                    final ActivityTransition navigation=new ActivityTransition();
                    try (final NativeSurface surface = new NativeSurface(width, height)) {
                        if(profileMotion)startupStage("surface_ready");
                        View.shirazSetPointerCaptureHost(new View.ShirazPointerCaptureHost() {
                            @Override public void onPointerCaptureChanged(View view, boolean captured) {
                                NativeSurface.requestPointerCapture(captured);
                                Activity current = stack.current();
                                if (current != null) current.getWindow().shirazDispatchPointerCaptureChanged(captured);
                            }
                        });
                        surface.presentDispatched(frames, new NativeSurface.ResizeCallback() {
                            private int width=surface.getWidth(),height=surface.getHeight();
                            private int densityDpi=startupDensity;
                            private int keyboardFullHeight,resizeTraceCount;
                            private Activity activity=stack.current();
                            @Override public void onResize(final int newWidth,final int newHeight){onDisplayChanged(newWidth,newHeight,densityDpi);}
                            @Override public void onDisplayChanged(final int newWidth,final int newHeight,final int newDensity){
                                if(width==newWidth&&height==newHeight&&densityDpi==newDensity)return;
                                navigation.close();navDonePending=false;navFirstFramePending=-1;
                                final long resizeStarted=android.os.SystemClock.uptimeMillis();
                                cancelApplicationPointer(resizeStarted);
                                // A hardware keyboard also requests text input on focus. A desktop
                                // height drag must still update the Android display and resources.
                                boolean requested=(MOBILE||HostInput.hasTouchscreen())&&context.inputMethod!=null
                                        &&context.inputMethod.shirazKeyboardRequested();
                                boolean wayland=NativeSurface.usesWaylandTextInput();
                                if(wayland&&newDensity==densityDpi&&newWidth==width&&
                                        (keyboardFullHeight>0&&newHeight<=keyboardFullHeight||requested&&newHeight<height)){
                                    if(keyboardFullHeight==0)keyboardFullHeight=height;
                                    Bitmap replacement=Bitmap.createBitmap(newWidth,newHeight,Bitmap.Config.ARGB_8888);replacement.setDensity(newDensity);
                                    surface.resize(newWidth,newHeight);Bitmap previous=bitmap[0];bitmap[0]=replacement;previous.recycle();
                                    width=newWidth;height=newHeight;if(newHeight==keyboardFullHeight)keyboardFullHeight=0;
                                    rendered=null;overlayRevision=dialogRevision=-1;
                                    View root=activity.shirazContentView();if(root!=null){root.requestLayout();root.invalidate();}
                                    System.err.println("SHIRAZ_IME_VIEWPORT "+newWidth+"x"+newHeight);return;
                                }
                                keyboardFullHeight=0;
                                final android.content.res.Resources resources=context.getResources();
                                final android.content.res.Configuration next=resources.shirazPreviewDisplay(newWidth,newHeight,newDensity);
                                final int appChanged=resources.getConfiguration().updateFrom(next);
                                final android.content.res.Configuration activityNext=activity.getResources().shirazPreviewInheritedConfiguration(next);
                                final android.content.res.Configuration before=activity.getResources().getConfiguration();
                                int changed=new android.content.res.Configuration(before).updateFrom(activityNext);
                                final Bitmap replacement=Bitmap.createBitmap(newWidth,newHeight,Bitmap.Config.ARGB_8888);replacement.setDensity(newDensity);
                                boolean resizeTracing=false;
                                if("1".equals(System.getenv("SHIRAZ_PROFILE_RESIZE"))&&!"1".equals(System.getenv("SHIRAZ_PROFILE_METHODS"))&&resizeTraceCount<4){
                                    try{
                                        File directory=new File(args[6],"cache");
                                        if(!directory.isDirectory()&&!directory.mkdirs())throw new IllegalStateException("Cannot create resize trace directory");
                                        File trace=new File(directory,"shiraz-resize-"+(++resizeTraceCount)+".trace");
                                        dalvik.system.VMDebug.startMethodTracing(trace.getAbsolutePath(),8*1024*1024,0,true,1000);
                                        resizeTracing=true;System.err.println("SHIRAZ_RESIZE_TRACE start="+trace.getName());
                                    }catch(RuntimeException|LinkageError error){System.err.println("SHIRAZ_RESIZE_TRACE unavailable="+error.getClass().getName());}
                                }
                                try{
                                    Runnable apply=new Runnable(){public void run(){
                                        surface.resize(newWidth,newHeight);resources.shirazResizeDisplay(newWidth,newHeight,newDensity);
                                        android.content.res.Resources.shirazSetSystemDisplay(newWidth,newHeight,newDensity);
                                        Bitmap previous=bitmap[0];bitmap[0]=replacement;previous.recycle();
                                        width=newWidth;height=newHeight;densityDpi=newDensity;
                                        if(appChanged!=0)app.onConfigurationChanged(new android.content.res.Configuration(next));
                                    }};
                                    ActivityLifecycle life=stack.currentLifecycle();
                                    boolean recreated=wayland?life.resize(before,activityNext,changed,apply,resizeStarted)
                                            :life.reconfigure(before,activityNext,changed,apply);
                                    System.err.println("SHIRAZ_RESIZE applied="+newWidth+"x"+newHeight+" changes=0x"+Integer.toHexString(changed)+" recreated="+recreated+" elapsed_ms="+(android.os.SystemClock.uptimeMillis()-resizeStarted));
                                    activity=stack.current();configurations.put(activity,new android.content.res.Configuration(activity.getResources().getConfiguration()));rendered=null;overlayRevision=dialogRevision=-1;if(recreated){priorFocus=null;modalFocus=false;}
                                    View root=activity.shirazContentView();if(root!=null){if(!recreated)root.dispatchConfigurationChanged(new android.content.res.Configuration(activity.getResources().getConfiguration()));root.requestLayout();root.invalidate();}
                                    if(!recreated){DialogOverlay.configurationChanged(new android.content.res.Configuration(next));android.widget.PopupWindow.shirazConfigurationChanged(new android.content.res.Configuration(next));}
                                }finally{
                                    if(resizeTracing)try{dalvik.system.VMDebug.stopMethodTracing();System.err.println("SHIRAZ_RESIZE_TRACE complete="+resizeTraceCount);}
                                    catch(RuntimeException|LinkageError error){System.err.println("SHIRAZ_RESIZE_TRACE stop_failed="+error.getClass().getName());}
                                    if(bitmap[0]!=replacement)replacement.recycle();
                                }
                            }
                            @Override public void onTestLocation(double latitude,double longitude,float accuracy){
                                android.location.LocationManager manager=(android.location.LocationManager)context.getSystemService(android.content.Context.LOCATION_SERVICE);
                                manager.shirazSetTestLocation(TestLocationConfig.parse(Double.toString(latitude)+","+Double.toString(longitude)+","+Float.toString(accuracy)));
                            }
                            // A desktop pointer should not select a keyboard target on launch.
                            // Navigation keys switch to keyboard mode. Editors remain focusable.
                            private boolean hostFocused,touchMode=true,hostVisible=true;
                            private final ActivityWindowState windowState=new ActivityWindowState(singleWindow);
                            private void effectiveVisibility(boolean visible){
                                if(hostVisible!=visible){
                                    hostVisible=visible;
                                    context.foreground(visible);
                                    stack.setVisible(visible);
                                    if(profileMotion)System.err.println("SHIRAZ_MOTION event="+(visible?"shown":"hidden")+" t_us="+System.nanoTime()/1000);
                                    if(!visible){
                                        navigation.close();
                                        navDonePending=false;
                                        navFirstFramePending=-1;
                                        app.onTrimMemory(android.content.ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN);
                                    }else{
                                        rendered=null;
                                        View root=activity.shirazContentView();
                                        if(root!=null)root.invalidate();
                                    }
                                }
                                context.capture.setForeground(visible&&hostFocused);
                                android.widget.PopupWindow.shirazWindowState(hostFocused,hostVisible,touchMode);
                                DialogOverlay.windowVisibility(activity.shirazContentView(),visible);
                            }
                            @Override public void onWindowVisibility(boolean visible){
                                effectiveVisibility(windowState.visibility(visible));
                            }
                            private void touchMode(boolean value){touchMode=value;android.widget.PopupWindow.shirazWindowState(hostFocused,hostVisible,touchMode);DialogOverlay.touchMode(activity.shirazContentView(),value);}
                            @Override public void onWindowFocus(boolean focused){
                                hostFocused=focused;
                                effectiveVisibility(windowState.focus(focused));
                                DialogOverlay.windowFocus(activity.shirazContentView(),focused&&hostVisible);
                            }
                            private String lastTitle;
                            // The browser runner explains its IndexedDB storage next to the canvas.
                            // Guest paths would obscure controls and do not exist on the user's desktop.
                            private boolean showStorage = frames < 0 && System.getenv("SHIRAZ_APPDIR") != null
                                    && !"1".equals(System.getenv("SHIRAZ_BROWSER_RUNTIME"));
                            private View rendered;
                            private void attach(View view){if(attachedRoot[0]!=view){if(attachedRoot[0]!=null)attachedRoot[0].shirazDetachTree();if(view!=null){view.shirazAttachTree(windowObserver[0]);view.shirazSetWindowVisibility(hostVisible?View.VISIBLE:View.GONE);}attachedRoot[0]=view;((HostWindowManager)context.getSystemService(android.content.Context.WINDOW_SERVICE)).shirazSetRoot(view);}}
                            private void finishNavigation(){if(navigation.isRunning()){if(traceNav&&navDonePending){System.err.println("SHIRAZ_NAV_TIMING phase=transition_done cancelled=1 total_ms="+(android.os.SystemClock.uptimeMillis()-navStartMs));navDonePending=false;}navigation.close();View root=activity.shirazContentView();if(root!=null)root.invalidate();}}
                            private long downTime, capturedDownTime;
                            private long lastDownUptimeMs=-1,lastUpUptimeMs=-1,navStartMs=-1,navLaunchMs=-1,navFirstFramePending=-1,navDownMs=-1,navUpMs=-1;
                            private boolean navDonePending;
                            // Monotonic numeric samples only. No pointer positions, text,
                            // app/window identifiers or view hierarchy in a motion profile.
                            private long frameStarted,dispatchDone,traversalStarted;
                            private int profileSubmissions;
                            private void profileFrame(boolean cached,long setup,long layout,long draw,
                                                      long compose,long post,long end){
                                if(profileSubmissions>=20000)return;
                                profileSubmissions++;
                                int progress=navigation.progressPermille();
                                System.err.println("SHIRAZ_MOTION event=submit t_us="+end/1000
                                    +" cached="+(cached?1:0)+" running="+(navigation.isRunning()?1:0)
                                    +(progress<0?"":" progress="+progress)
                                    +" dispatch_us="+(dispatchDone-frameStarted)/1000
                                    +" callbacks_us="+(traversalStarted-dispatchDone)/1000
                                    +" setup_us="+setup/1000+" layout_us="+layout/1000
                                    +" draw_us="+draw/1000+" compose_us="+compose/1000+" post_us="+post/1000
                                    +AnimationProfile.samples());
                            }
                            private final KeyboardPointer keyboardPointer="1".equals(System.getenv("SHIRAZ_KEYBOARD_POINTER"))?new KeyboardPointer():null;
                            private long overlayRevision = -1, dialogRevision = -1;
                            private boolean applicationPointer, modalFocus, dumpAfterLayout;private View priorFocus;private android.view.MotionEvent lastApplicationEvent;
                            private void cancelApplicationPointer(long time){if(applicationPointer){applicationPointer=false;android.view.MotionEvent event=lastApplicationEvent==null?android.view.MotionEvent.shirazObtain(downTime,time,android.view.MotionEvent.ACTION_CANCEL,0,0,0x1002):android.view.MotionEvent.obtain(lastApplicationEvent);event.setAction(android.view.MotionEvent.ACTION_CANCEL);try{activity.getWindow().shirazDispatchTouchEvent(event);}finally{event.recycle();}}}
                            private void settleResize(boolean force){
                                long now=android.os.SystemClock.uptimeMillis();
                                if(!stack.currentLifecycle().settleResize(now,force))return;
                                activity=stack.current();
                                configurations.put(activity,activity.getResources().getConfiguration());
                                rendered=null;overlayRevision=dialogRevision=-1;priorFocus=null;modalFocus=false;lastTitle=null;
                                System.err.println("SHIRAZ_RESIZE settled="+width+"x"+height+" recreated=true elapsed_ms="+(android.os.SystemClock.uptimeMillis()-now));
                            }
                            private void drainGestureCallbacks(){settleResize(true);android.os.Looper looper=android.os.Looper.myLooper();if(looper!=null)looper.shirazDispatchDueNow(64);}
                            private void modalInput(long time){if(DialogOverlay.hasVisible()||android.widget.PopupWindow.shirazCapturesApplicationPointer()){cancelApplicationPointer(time);if(!modalFocus){View root=activity.shirazContentView();if(root!=null){priorFocus=root.findFocus();root.clearFocus();}modalFocus=true;}}else if(modalFocus){modalFocus=false;if(priorFocus!=null&&priorFocus.isAttachedToWindow())priorFocus.requestFocus();priorFocus=null;}}
                            @Override public void onKey(int action, int key, int scan, int repeat, int meta, int flags, long down, long time) {
                                if(action==android.view.KeyEvent.ACTION_DOWN)drainGestureCallbacks();
                                if (activity.isFinishing()) return;
                                android.view.KeyEvent event = new android.view.KeyEvent(down,time,action,key,repeat,meta,0,scan,flags,0x101);
                                if(action==android.view.KeyEvent.ACTION_DOWN&&(key>=19&&key<=23||key==61||key==66||key==92||key==93||key==122||key==123)){
                                    boolean entering=touchMode;
                                    touchMode(false);
                                    View root=activity.shirazContentView();
                                    if(entering&&key!=android.view.KeyEvent.KEYCODE_TAB&&!modalFocus&&root!=null&&!root.hasFocus()){
                                        if(root.restoreDefaultFocus()&&key>=19&&key<=22)return;
                                    }
                                }
                                // KeyEvents may be retained for asynchronous dispatch by applications.
                                if(event.getKeyCode()==android.view.KeyEvent.KEYCODE_P&&event.isCtrlPressed()&&event.isShiftPressed()){if(event.getAction()==0&&event.getRepeatCount()==0)context.capture.showPrivacy(activity);return;}modalInput(time); if(!android.widget.PopupWindow.shirazKey(event)&&!DialogOverlay.key(event))activity.getWindow().shirazDispatchKeyEvent(event);
                                if(action==android.view.KeyEvent.ACTION_UP){drainGestureCallbacks();modalInput(time);}
                            }
                            @Override public void onText(String text, long time) {
                                settleResize(true);
                                if (activity.isFinishing()) return;
                                modalInput(time);
                                if(context.inputMethod!=null&&context.inputMethod.shirazCommitText(text))return;
                                touchMode(false);
                                android.view.KeyEvent event = new android.view.KeyEvent(time,text,0,android.view.KeyEvent.FLAG_FROM_SYSTEM);
                                // KeyEvents may be retained for asynchronous dispatch by applications.
                                if(event.getKeyCode()==android.view.KeyEvent.KEYCODE_P&&event.isCtrlPressed()&&event.isShiftPressed()){if(event.getAction()==0&&event.getRepeatCount()==0)context.capture.showPrivacy(activity);return;}modalInput(time); if(!android.widget.PopupWindow.shirazKey(event)&&!DialogOverlay.key(event))activity.getWindow().shirazDispatchKeyEvent(event);
                            }
                            @Override public void onComposingText(String text, int start, int length, long time) {
                                settleResize(true);
                                if (activity.isFinishing()) return;
                                modalInput(time);
                                if(context.inputMethod!=null)context.inputMethod.shirazSetComposingText(text,start,length);
                            }
                            @Override public void onScroll(float x,float y,float horizontal,float vertical,long time){
                                settleResize(true);
                                if(activity.isFinishing())return;finishNavigation();
                                android.view.MotionEvent event=android.view.MotionEvent.shirazScroll(time,x,y,horizontal,vertical);
                                try{if(!DialogOverlay.genericMotion(event)&&!android.widget.PopupWindow.shirazGenericMotion(event))activity.getWindow().shirazDispatchGenericMotionEvent(event);}finally{event.recycle();}
                            }
                            @Override public void onGamepadDevice(int deviceId,int controllerNumber,int vendorId,int productId,boolean hasRumble,String name,String descriptor,boolean added){
                                if(added){
                                    android.view.InputDevice.shirazRegisterGamepad(deviceId,controllerNumber,vendorId,productId,hasRumble,name,descriptor,new android.view.InputDevice.ShirazRumbleSink(){
                                        @Override public boolean rumble(int id,int lowFreq,int highFreq,int durationMs){
                                            return NativeSurface.requestGamepadRumble(id,lowFreq,highFreq,durationMs);
                                        }
                                    });
                                    android.hardware.input.InputManager.getInstance().shirazNotifyDeviceAdded(deviceId);
                                }else{
                                    android.view.InputDevice.shirazUnregisterDevice(deviceId);
                                    android.hardware.input.InputManager.getInstance().shirazNotifyDeviceRemoved(deviceId);
                                }
                            }
                            @Override public void onGamepadButton(int deviceId,int source,int action,int keyCode,int scanCode,int flags,long down,long time){
                                if(action==android.view.KeyEvent.ACTION_DOWN)drainGestureCallbacks();
                                if(activity.isFinishing())return;
                                if(action==android.view.KeyEvent.ACTION_DOWN)touchMode(false);
                                android.view.KeyEvent event=new android.view.KeyEvent(down,time,action,keyCode,0,0,deviceId,scanCode,flags,source);
                                modalInput(time);
                                if(!android.widget.PopupWindow.shirazKey(event)&&!DialogOverlay.key(event))activity.getWindow().shirazDispatchKeyEvent(event);
                                if(action==android.view.KeyEvent.ACTION_UP){drainGestureCallbacks();modalInput(time);}
                            }
                            @Override public void onGamepadMotion(int deviceId,float lx,float ly,float rx,float ry,float lt,float rt,float hatX,float hatY,long time){
                                if(activity.isFinishing())return;
                                android.view.MotionEvent event=android.view.MotionEvent.shirazJoystick(time,deviceId,lx,ly,rx,ry,lt,rt,hatX,hatY);
                                try{if(!DialogOverlay.genericMotion(event)&&!android.widget.PopupWindow.shirazGenericMotion(event))activity.getWindow().shirazDispatchGenericMotionEvent(event);}finally{event.recycle();}
                            }
                            @Override public void onCapturedPointer(int action,float x,float y,float scrollX,float scrollY,int buttonState,int actionButton,long eventTime){
                                if(activity.isFinishing())return;
                                if((action&255)==android.view.MotionEvent.ACTION_DOWN)capturedDownTime=eventTime;
                                View view=activity.shirazContentView();attach(view);
                                View target=view!=null?view.shirazCapturedPointerView():null;
                                if(target==null)return;
                                android.view.MotionEvent event=android.view.MotionEvent.shirazCapturedPointer(capturedDownTime,eventTime,action,x,y,scrollX,scrollY,buttonState,actionButton);
                                try{target.dispatchCapturedPointerEvent(event);}finally{event.recycle();}
                            }
                            @Override public void onPointerCaptureChanged(boolean captured){
                                if(!captured){
                                    View view=activity.shirazContentView();
                                    View target=view!=null?view.shirazCapturedPointerView():null;
                                    if(target!=null)target.releasePointerCapture();
                                }
                            }
                            @Override public void onMouseButton(int action,float x,float y,int buttonState,int actionButton,long eventTime){
                                if(activity.isFinishing())return;finishNavigation();
                                android.view.MotionEvent event=android.view.MotionEvent.shirazMouseButton(eventTime,eventTime,action,x,y,buttonState,actionButton);
                                try{if(!DialogOverlay.genericMotion(event)&&!android.widget.PopupWindow.shirazGenericMotion(event))activity.getWindow().shirazDispatchGenericMotionEvent(event);}finally{event.recycle();}
                            }
                            @Override public void onPointer(int action, float x, float y, int source, long eventTime) {
                                if((action&255)==android.view.MotionEvent.ACTION_DOWN)downTime=eventTime;
                                android.view.MotionEvent event=android.view.MotionEvent.shirazObtain(downTime,eventTime,action,x,y,source);
                                try{routePointer(event);}finally{event.recycle();}
                            }
                            @Override public void onTouch(int action,int[] ids,float[] xs,float[] ys,float[] pressures,long eventTime){
                                if((action&255)==android.view.MotionEvent.ACTION_DOWN)downTime=eventTime;
                                android.view.MotionEvent event=android.view.MotionEvent.shirazTouch(downTime,eventTime,action,ids,xs,ys,pressures);
                                try{routePointer(event);}finally{event.recycle();}
                            }
                            private void routePointer(android.view.MotionEvent event) {
                                int action=event.getActionMasked();float x=event.getX(),y=event.getY();long eventTime=event.getEventTime();
                                if(profileMotion&&(action==android.view.MotionEvent.ACTION_DOWN||action==android.view.MotionEvent.ACTION_UP))
                                    System.err.println("SHIRAZ_MOTION event="+(action==android.view.MotionEvent.ACTION_DOWN?"down":"up")+" t_us="+System.nanoTime()/1000);
                                if(action==android.view.MotionEvent.ACTION_DOWN)drainGestureCallbacks();
                                if(profileMotion&&action==android.view.MotionEvent.ACTION_UP)
                                    ViewDiagnostics.settledControls(activity.shirazContentView(),name);
                                if (activity.isFinishing()) return;
                                if(action==android.view.MotionEvent.ACTION_HOVER_MOVE){
                                    View root=activity.shirazContentView();
                                    android.view.PointerIcon icon=DialogOverlay.hasVisible()?DialogOverlay.pointerIcon(x,y):root==null?null:root.shirazPointerIcon(x,y);
                                    surface.requestPointerIcon(icon);
                                    // Cursor resolution must not consume the app's mouse motion.
                                    if(!DialogOverlay.genericMotion(event)&&!android.widget.PopupWindow.shirazGenericMotion(event)){
                                        View decor=activity.getWindow().getDecorView();
                                        if(decor!=null)decor.dispatchGenericMotionEvent(event);
                                    }
                                    return;
                                }
                                if(action==android.view.MotionEvent.ACTION_DOWN){if(traceNav)lastDownUptimeMs=android.os.SystemClock.uptimeMillis();finishNavigation();}
                                else if(action==android.view.MotionEvent.ACTION_UP&&traceNav)lastUpUptimeMs=android.os.SystemClock.uptimeMillis();
                                if(context.capture.pointer(action,x,y,width,height,activity)){cancelApplicationPointer(eventTime);return;}
                                if(action==android.view.MotionEvent.ACTION_DOWN)touchMode(true);
                                boolean routed=false;
                                if(DialogOverlay.hasVisible()){
                                 if("1".equals(System.getenv("SHIRAZ_TRACE_INPUT"))&&action==android.view.MotionEvent.ACTION_DOWN){System.err.println("SHIRAZ_POINTER_ROUTE dialog x="+x+" y="+y);if("1".equals(System.getenv("SHIRAZ_DUMP_VIEWS")))DialogOverlay.dumpVisible(System.err);}
                                 routed=DialogOverlay.pointer(event,width,height);
                                }else if(android.widget.PopupWindow.shirazPointer(event,width,height)){
                                 if("1".equals(System.getenv("SHIRAZ_TRACE_INPUT"))&&action==android.view.MotionEvent.ACTION_DOWN)System.err.println("SHIRAZ_POINTER_ROUTE popup x="+x+" y="+y);
                                 routed=true;
                                }else if(DialogOverlay.pointer(event,width,height)){
                                 if("1".equals(System.getenv("SHIRAZ_TRACE_INPUT"))&&action==android.view.MotionEvent.ACTION_DOWN)System.err.println("SHIRAZ_POINTER_ROUTE dialog2 x="+x+" y="+y);
                                 routed=true;
                                }
                                if(routed){
                                    if(action==android.view.MotionEvent.ACTION_UP)drainGestureCallbacks();
                                    modalInput(eventTime);
                                    return;
                                }
                                modalInput(eventTime);
                                if("1".equals(System.getenv("SHIRAZ_TRACE_INPUT"))&&action==android.view.MotionEvent.ACTION_DOWN)System.err.println("SHIRAZ_POINTER_ROUTE activity x="+x+" y="+y);
                                View view = activity.shirazContentView();
                                attach(view);DialogOverlay.touchMode(view,touchMode);DialogOverlay.windowVisibility(view,hostVisible);DialogOverlay.windowFocus(view,hostFocused);if(view!=null){view.shirazUpdateSystemUiVisibility();view.shirazApplyWindowInsets(width,height);}
                                if (view != null && (view.isLayoutRequested() || view.getWidth() != width || view.getHeight() != height)) {
                                    view.measure(View.MeasureSpec.makeMeasureSpec(width,View.MeasureSpec.EXACTLY),View.MeasureSpec.makeMeasureSpec(height,View.MeasureSpec.EXACTLY));
                                    view.layout(0,0,width,height);
                                    view.getViewTreeObserver().dispatchOnGlobalLayout();
                                }
                                long now = eventTime;
                                if (action == android.view.MotionEvent.ACTION_DOWN) {ViewDiagnostics.inputTree(view);downTime = now;applicationPointer=true;}
                                if(action==android.view.MotionEvent.ACTION_UP||action==android.view.MotionEvent.ACTION_CANCEL)applicationPointer=false;
                                if(lastApplicationEvent!=null)lastApplicationEvent.recycle();lastApplicationEvent=android.view.MotionEvent.obtain(event);
                                if(keyboardPointer!=null){touchMode(false);keyboardPointer.dispatch(activity.getWindow(),view,event);}
                                else activity.getWindow().shirazDispatchTouchEvent(event);
                                if(action==android.view.MotionEvent.ACTION_UP)drainGestureCallbacks();
                                modalInput(now);
                            }
                            private boolean keepFrame;
                            private final Runnable traversal=new Runnable(){public void run(){keepFrame=renderFrame();}};
                            @Override public boolean onFrame() {
                                settleResize(false);
                                HostInput.updateTouchscreen(NativeSurface.hasTouchscreen());
                                if(context.inputMethod!=null)context.inputMethod.shirazCheckEditor();
                                long frameStart=(traceFrames||profileMotion)?System.nanoTime():0;
                                if(profileMotion){
                                    frameStarted=frameStart;
                                    AnimationProfile.beginFrame();
                                }
                                // Give a visible transition room to draw. Input still runs on
                                // every tick and ordinary app callbacks stay in queue order.
                                long until = singleWindow && hostVisible && !applicationPointer
                                        ? navigation.firstFrameDeadline() : 0;
                                context.services.deferColdBindingsUntil(until);
                                boolean moving = until > android.os.SystemClock.uptimeMillis();
                                android.os.Looper.myLooper().shirazDispatchDue(
                                        256, moving ? 2_500_000L : 16_000_000L);
                                keepFrame=true;
                                NativeSurface.pollNativeLooper();
                                ActivityLaunchResolver.Request launch=context.launches.poll();
                                if(launch!=null||activity.isFinishing()){
                                    settleResize(true);
                                    Activity previousActivity=activity;boolean back=launch==null;
                                    long launchBeginMs=android.os.SystemClock.uptimeMillis();
                                    long launchBeginNs=profileMotion?System.nanoTime():0;
                                    cancelApplicationPointer(launchBeginMs);
                                    configurations.put(activity,new android.content.res.Configuration(activity.getResources().getConfiguration()));
                                    android.widget.PopupWindow.shirazClear();DialogOverlay.clear();attach(null);windowObserver[0].shirazKill();windowObserver[0]=android.view.ViewTreeObserver.shirazCreateWindowObserver();
                                    if(launch!=null)stack.launch(launch.intent(),launch.launchMode);
                                    while(stack.finishTop()){}
                                    activity=stack.current();if(activity==null){backgroundEligible[0]=true;navigation.close();navDonePending=false;navFirstFramePending=-1;return false;}
                                    int[] oldTransition=previousActivity.shirazTakeTransition(),newTransition=activity.shirazTakeTransition();
                                    if(activity!=previousActivity){
                                        navigation.start(bitmap[0],activity,newTransition!=null?newTransition:oldTransition,back,launch!=null&&(launch.intent().getFlags()&android.content.Intent.FLAG_ACTIVITY_NO_ANIMATION)!=0,launchBeginMs);
                                        if(profileMotion)System.err.println("SHIRAZ_MOTION event=launch t_us="+launchBeginNs/1000
                                            +" launch_us="+(System.nanoTime()-launchBeginNs)/1000+" back="+(back?1:0)
                                            +" animated="+(navigation.isRunning()?1:0));
                                        if(traceNav){
                                            navStartMs=android.os.SystemClock.uptimeMillis();
                                            navLaunchMs=navStartMs-launchBeginMs;
                                            navDownMs=lastDownUptimeMs;
                                            navUpMs=lastUpUptimeMs;
                                            navFirstFramePending=navStartMs;
                                            navDonePending=navigation.isRunning();
                                        }
                                    }
                                    rendered=null;overlayRevision=dialogRevision=-1;priorFocus=null;modalFocus=false;lastTitle=null;
                                    if("1".equals(System.getenv("SHIRAZ_DUMP_VIEWS")))dumpAfterLayout=true;
                                }
                                if(activity.shirazTakeRecreationRequest()){
                                    navigation.close();navDonePending=false;navFirstFramePending=-1;cancelApplicationPointer(android.os.SystemClock.uptimeMillis());
                                    stack.currentLifecycle().recreate();activity=stack.current();
                                    configurations.put(activity,new android.content.res.Configuration(activity.getResources().getConfiguration()));
                                    rendered=null;overlayRevision=dialogRevision=-1;priorFocus=null;modalFocus=false;lastTitle=null;
                                    System.err.println("SHIRAZ_ACTIVITY_RECREATED requested=true");
                                }
                                // Keep messages, service work, launches and finish requests
                                // flowing in the background. Stop scheduling display frames
                                // for a covered mobile window until focus returns.
                                if(singleWindow&&!hostVisible)return true;
                                long dispatched=(traceFrames||profileMotion)?System.nanoTime():0;
                                if(profileMotion)dispatchDone=dispatched;
                                android.view.Choreographer.getInstance().shirazDoFrame(System.nanoTime(),traversal);
                                if(traceFrames)System.err.println("SHIRAZ_FRAME_TIMING dispatch_ms="+(dispatched-frameStart)/1000000+" traversal_ms="+(System.nanoTime()-dispatched)/1000000);
                                if(profileMotion)AnimationProfile.sampleFrame(launch!=null);
                                return keepFrame;
                            }
                            private boolean renderFrame(){
                                if (showStorage && hostVisible) {
                                    showStorage = false;
                                    // Start on the first frame so cold startup cannot consume the notice.
                                    String path = context.getDataDir().getAbsolutePath();
                                    if (path.length() > 4000) path = path.substring(0, 4000) + "…";
                                    android.widget.Toast.makeText(context, "App data  ·  Ctrl+Shift+P\n" + path,
                                            android.widget.Toast.LENGTH_LONG).show();
                                }
                                String deviceNotice = context.capture.takeDeviceNotice();
                                if (deviceNotice != null) {
                                    android.widget.Toast.makeText(context, deviceNotice, android.widget.Toast.LENGTH_LONG).show();
                                }
                                boolean measureFrames=traceFrames||profileMotion||activity.getWindow().shirazObservesFrames();
                                long renderStart=measureFrames?System.nanoTime():0;
                                if(profileMotion)traversalStarted=renderStart;
                                modalInput(android.os.SystemClock.uptimeMillis());
                                if (activity.isFinishing()) return false;
                                String title=activity.getWindow().shirazGetTitle()+" — Privacy: Ctrl+Shift+P";String captureSummary=context.capture.activeSummary();if(!captureSummary.isEmpty())title+=" — "+captureSummary;String progress=context.notifications==null?"":context.notifications.shirazForegroundSummary();if(!progress.isEmpty())title+=" — "+progress;if(!title.equals(lastTitle)){surface.requestWindowTitle(title);lastTitle=title;}
                                int[] requested=orientations.get(activity).take(width,height);if(requested!=null){surface.requestWindowSize(requested[0],requested[1]);return true;}
                                View view = activity.shirazContentView();
                                attach(view);DialogOverlay.touchMode(view,touchMode);DialogOverlay.windowVisibility(view,hostVisible);DialogOverlay.windowFocus(view,hostFocused);if(view!=null){view.shirazUpdateSystemUiVisibility();view.shirazApplyWindowInsets(width,height);}
                                if (view == null) throw new UnsupportedOperationException("Activity has no supported programmatic content View");
                                surface.requestKeepScreenOn(view.shirazRequestsKeepScreenOn());
                                // Animate the two captured surfaces when incoming views are clean;
                                // dirty/relayout incoming frames fall through to render into incoming.
                                if(navigation.hasCachedContent()&&!view.isLayoutRequested()&&!view.shirazIsInvalidated()&&context.capture.revision()+ToastOverlay.revision()+TooltipOverlay.revision()+android.widget.PopupWindow.shirazRevision(width,height)==overlayRevision&&DialogOverlay.revision()==dialogRevision){
                                    long composeStarted=measureFrames?System.nanoTime():0;
                                    if(navigation.composeCached(bitmap[0],android.os.SystemClock.uptimeMillis())){
                                        long composed=profileMotion?System.nanoTime():0;
                                        bitmap[0].shirazPostToSurface(surface);
                                        if(profileMotion){long end=System.nanoTime();profileFrame(true,composeStarted-renderStart,0,0,composed-composeStarted,end-composed,end);}
                                        activity.getWindow().shirazReportFrame(0,0);
                                        if(liveSnapshot){try{snapshot(new File(args[7]),bitmap[0]);}catch(Exception failure){throw new IllegalStateException("Cannot capture live app frame",failure);}System.err.println("SHIRAZ_FRAME_CAPTURE "+width+"x"+height+" uptime="+android.os.SystemClock.uptimeMillis());}
                                        if(traceFrames)System.err.println("SHIRAZ_NAVIGATION_FRAME compose_present_ms="+(System.nanoTime()-composeStarted)/1000000);
                                        return true;
                                    }
                                    if(traceNav&&navDonePending){System.err.println("SHIRAZ_NAV_TIMING phase=transition_done cancelled=0 total_ms="+(android.os.SystemClock.uptimeMillis()-navStartMs));navDonePending=false;}
                                    if(rendered==view&&!view.isLayoutRequested()&&!view.shirazIsInvalidated()){
                                        long composed=profileMotion?System.nanoTime():0;
                                        bitmap[0].shirazPostToSurface(surface);
                                        if(profileMotion){long end=System.nanoTime();profileFrame(true,composeStarted-renderStart,0,0,composed-composeStarted,end-composed,end);}
                                        activity.getWindow().shirazReportFrame(0,0);
                                        if(liveSnapshot){try{snapshot(new File(args[7]),bitmap[0]);}catch(Exception failure){throw new IllegalStateException("Cannot capture live app frame",failure);}System.err.println("SHIRAZ_FRAME_CAPTURE "+width+"x"+height+" uptime="+android.os.SystemClock.uptimeMillis());}
                                        return true;
                                    }
                                    if(rendered!=view||view.shirazIsInvalidated())view.invalidate();
                                }
                                long prepared=measureFrames?System.nanoTime():0;
                                boolean changed = rendered != view;
                                if (changed || view.isLayoutRequested()) {
                                    ViewDiagnostics.layoutPass(true);try{
                                    view.measure(View.MeasureSpec.makeMeasureSpec(width,View.MeasureSpec.EXACTLY),View.MeasureSpec.makeMeasureSpec(height,View.MeasureSpec.EXACTLY));
                                    view.layout(0,0,width,height); rendered=view;
                                    view.getViewTreeObserver().dispatchOnGlobalLayout();
                                    }finally{ViewDiagnostics.layoutPass(false);}
                                    if(profileMotion){
                                        ViewDiagnostics.controls(view);
                                        if(changed)ViewDiagnostics.settledControls(view,name);
                                    }
                                    if(dumpAfterLayout){dumpAfterLayout=false;ViewDiagnostics.dump(view,System.err);DialogOverlay.dumpVisible(System.err);}
                                }
                                // A newly laid-out window needs an initial keyboard target.
                                // Preserve app-selected focus and avoid focusing behind modal windows.
                                if(changed&&!touchMode&&!modalFocus&&!view.hasFocus())view.restoreDefaultFocus();
                                long laidOut=measureFrames?System.nanoTime():0;
                                android.widget.PopupWindow.shirazWindowState(hostFocused,hostVisible,touchMode);
                                long overlays = context.capture.revision()+ToastOverlay.revision()+TooltipOverlay.revision()+android.widget.PopupWindow.shirazRevision(width,height), dialogs=DialogOverlay.revision();
                                boolean redraw=changed || view.shirazIsInvalidated() || overlays != overlayRevision || dialogs != dialogRevision;
                                if (redraw || navigation.isRunning()) {
                                    android.view.ViewTreeObserver observer=view.getViewTreeObserver();
                                    boolean ready=false;
                                    int layoutRetries=0;
                                    for(int attempt=0;attempt<8;attempt++){
                                     boolean cancelled=observer.dispatchOnPreDraw();
                                     if(!cancelled&&(!DialogOverlay.prepare(width,height)||!android.widget.PopupWindow.shirazPrepare()))cancelled=true;
                                     if(view.isLayoutRequested()&&layoutRetries<4){
                                      layoutRetries++;
                                      view.invalidate();
                                      ViewDiagnostics.layoutPass(true);try{
                                      view.measure(View.MeasureSpec.makeMeasureSpec(width,View.MeasureSpec.EXACTLY),View.MeasureSpec.makeMeasureSpec(height,View.MeasureSpec.EXACTLY));
                                      view.layout(0,0,width,height);
                                      observer.dispatchOnGlobalLayout();
                                      }finally{ViewDiagnostics.layoutPass(false);}
                                      continue;
                                     }
                                     if(cancelled){
                                      view.invalidate();
                                      continue;
                                     }
                                     ready=true;break;
                                    }
                                    if(!ready){DialogOverlay.prepare(width,height);android.widget.PopupWindow.shirazPrepare();}
                                    long drawStart=measureFrames?System.nanoTime():0;
                                    if(redraw || view.shirazIsInvalidated()){
                                    observer.dispatchOnDraw();
                                    Bitmap content=navigation.drawingSurface(bitmap[0]);content.shirazClearScreen(0);
                                    Canvas canvas = Canvas.shirazScreen(content);
                                    view.shirazDrawWithAlpha(canvas);
                                    DialogOverlay.draw(canvas,width,height);
                                    android.widget.PopupWindow.shirazDraw(canvas);
                                    TooltipOverlay.draw(canvas, width, height);
                                    ToastOverlay.draw(canvas, width, height);context.capture.draw(canvas,width,height);
                                    overlayRevision = overlays; dialogRevision=dialogs;
                                    }
                                    long composeStart=profileMotion?System.nanoTime():0;
                                    navigation.composeCached(bitmap[0],android.os.SystemClock.uptimeMillis());
                                    long drawn=measureFrames?System.nanoTime():0;
                                    bitmap[0].shirazPostToSurface(surface);
                                    long posted=measureFrames?System.nanoTime():0;
                                    if(profileMotion)profileFrame(false,prepared-renderStart,drawStart-prepared,
                                        composeStart-drawStart,drawn-composeStart,posted-drawn,posted);
                                    if(traceNav){
                                     long nowMs=android.os.SystemClock.uptimeMillis();
                                     if(navFirstFramePending>=0){
                                      long upToFirst=(navUpMs>=0&&nowMs>=navUpMs)?(nowMs-navUpMs):-1;
                                      long downToFirst=(navDownMs>=0&&nowMs>=navDownMs)?(nowMs-navDownMs):-1;
                                      long upToLaunch=(navUpMs>=0&&navStartMs-navLaunchMs>=navUpMs)?(navStartMs-navLaunchMs-navUpMs):-1;
                                      System.err.println("SHIRAZ_NAV_TIMING phase=first_frame down_to_first_ms="+downToFirst+" up_to_first_ms="+upToFirst+" up_to_launch_ms="+upToLaunch+" launch_ms="+navLaunchMs+" layout_draw_ms="+(nowMs-navStartMs)+" transition_running="+navigation.isRunning());
                                      navFirstFramePending=-1;
                                     }
                                     if(navDonePending&&!navigation.isRunning()){
                                      System.err.println("SHIRAZ_NAV_TIMING phase=transition_done cancelled=0 total_ms="+(nowMs-navStartMs));
                                      navDonePending=false;
                                     }
                                    }
                                    activity.getWindow().shirazReportFrame(laidOut-prepared,drawn-drawStart);
                                    if(liveSnapshot){
                                        try{snapshot(new File(args[7]),bitmap[0]);}
                                        catch(Exception failure){throw new IllegalStateException("Cannot capture live app frame",failure);}
                                        System.err.println("SHIRAZ_FRAME_CAPTURE "+width+"x"+height+" uptime="+android.os.SystemClock.uptimeMillis());
                                    }
                                    if(traceFrames)System.err.println("SHIRAZ_DRAW_TIMING draw_ms="+(drawn-drawStart)/1000000+" setup_ms="+(prepared-renderStart)/1000000+" layout_ms="+(laidOut-prepared)/1000000+" predraw_ms="+(drawStart-laidOut)/1000000+" post_ms="+(posted-drawn)/1000000+" snapshot_ms="+(System.nanoTime()-posted)/1000000);
                                }
                                return true;
                            }
                        });
                        if ("1".equals(System.getenv("SHIRAZ_DUMP_VIEWS"))&&stack.current()!=null) ViewDiagnostics.dump(stack.current().shirazContentView(),System.out);
                        if (!"-".equals(args[7])) snapshot(new File(args[7]),bitmap[0]);
                    } finally { View.shirazSetPointerCaptureHost(null);NativeSurface.requestPointerCapture(false);android.view.InputDevice.shirazClearDynamicDevices();navigation.close();bitmap[0].recycle(); }
                }
            } catch(Throwable error){activityFailure=error;android.util.Log.e("ActivityRunner","Activity failed before teardown",error);throw error;} finally {
                context.foreground(false);
                try{stack.close();app.onTrimMemory(android.content.ComponentCallbacks2.TRIM_MEMORY_UI_HIDDEN);}
                catch(Throwable cleanup){if(activityFailure==null)throw cleanup;if(cleanup!=activityFailure)activityFailure.addSuppressed(cleanup);}
                finally{windowObserver[0].shirazKill();}
            }
            if(frames==-1&&backgroundEligible[0]&&(context.services.hasWork()||context.jobs!=null&&context.jobs.shirazHasWork()||context.broadcasts!=null&&context.broadcasts.hasWork()||context.hasInboundReceiverWork())) {
                context.launches.enterWindowless();
                display.close();
                System.out.println("SHIRAZ_BACKGROUND_ENTERED " + name);
                android.os.Looper.myLooper().shirazLoopWhile(new java.util.function.BooleanSupplier(){
                    public boolean getAsBoolean(){
                        return context.services.hasWork()||context.jobs!=null&&context.jobs.shirazHasWork()||context.broadcasts!=null&&context.broadcasts.hasWork()||context.hasInboundReceiverWork();
                    }
                });
            }
        } finally {
            context.foreground(false);
            try { context.close(); } finally { android.os.StrictMode.setThreadPolicy(oldPolicy); }
        }
        System.out.println("SHIRAZ_ACTIVITY_EXITED " + name + " " + args[2]);
        }
    }
}
