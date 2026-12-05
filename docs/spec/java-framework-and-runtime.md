# Shiraz Java Runtime & Android Framework Specification

**Version:** `0.363.2` · **Target Baseline:** Android 15 / API 35 (`platform-35_r02.zip`, `minSdkVersion=27`)  
**Primary Artifacts:** `build/shiraz-framework.jar` (multi-DEX), `build/shiraz-legacy-http.jar` (optional)

This specification documents the Shiraz Java runtime engine ([java/shiraz/](../../java/shiraz/)), the Android API 35 compatibility framework ([java/android/](../../java/android/), [java/com/android/](../../java/com/android/), [java/java/](../../java/java/), [java/javax/](../../java/javax/)), and optional overlays ([optional-java/](../../optional-java/)). It covers component execution lifecycles, the `HostContext` service registry, IPC/broker wire contracts, binary XML/resource/drawable inflation, the `Choreographer` view/input/overlay pipeline, the pure-Java `WebView`/`ShirazJsEngine` stack, and explicit boundaries between behavioral implementations and bounded/fail-explicit surfaces.

---

## 1. Scope & Architecture

Shiraz executes unmodified APK DEX bytecode directly on standalone ART (or OpenJDK for Java-only component smokes) without an Android system image, `system_server`, or kernel Binder driver. Process isolation, cross-app admission, and host OS integration are split across three layers:

1. **Java Runtime Engine (`shiraz.runtime`, `shiraz.net`)**: Process entrypoints (`ActivityRunner`, `ServiceRunner`, `ReceiverRunner`, `JobRunner`, `WarmPoolRunner`), component lifecycle/task managers, host adapters (`HostPackageManager`, `HostServices`, `HostPreferences`, `HostStorage`, `HostBroadcasts`, `HostConnectivity`, `HostLocation`), security/TLS providers, and pure-Java binary XML/overlay engines.
2. **Android API 35 Framework (`android.*`, `com.android.*`, `java.*`, `javax.*`)**: All **4,445** API 35 `android.*` classes across **49** areas (**4,266** compiled from [java/](../../java/) plus **179** from ART hostdex boot jars: `core-oj`, `core-libart`, `okhttp`, `bouncycastle`, `wolfssljni`), plus Khronos EGL 1.0/1.1, Conscrypt-to-wolfJSSE socket adapters, and Java 9+ bridges (`Cleaner`, `Flow`) missing from Android 8.1 `core-oj`.
3. **Native JNI & Host Broker Boundary**: JNI bridges (`libshiraz-jni.so`, `libshiraz-host.so`, `libshiraz-resources.so`, etc.) and a host-owned Unix `SEQPACKET`/socketpair daemon broker accessed via `ServiceBrokerClient` (`SHIRAZ_BROKER_FD`) and `BinderTransport`.

```mermaid
flowchart TD
    Daemon["Host Launcher / ShirazDaemon"] -->|SHIRAZ_BROKER_FD| BrokerClient["RuntimeBroker / ServiceBrokerClient"]
    Daemon -->|SEQPACKET fd| WarmPool["WarmPoolRunner (Zygote Standby)"]
    WarmPool -->|"attachAppPaths + main()"| ActivityEntry["ActivityRunner.main"]
    Daemon -->|spawn| ServiceEntry["ServiceRunner.main"]
    Daemon -->|spawn| ReceiverEntry["ReceiverRunner.main"]
    Daemon -->|spawn| JobEntry["JobRunner.main"]

    ActivityEntry --> HostCtx["ActivityRunner.HostContext"]
    ServiceEntry --> HostCtx
    ReceiverEntry --> HostCtx
    JobEntry --> HostCtx

    HostCtx --> AppInit["ProviderHost.attach -> Application.onCreate"]
    ActivityEntry --> Tasks["ActivityTasks -> ActivityStack -> ActivityLifecycle"]
    Tasks --> Choreo["Choreographer + NativeSurface SDL Loop"]
    Choreo --> ViewTree["View / ViewGroup Measure-Layout-Draw"]
    Choreo --> Overlays["DialogOverlay / PopupWindow / TooltipOverlay / ToastOverlay"]
    ViewTree --> WebView["WebView -> ShirazWebDom + ShirazJsEngine"]

    HostCtx -->|"Local / Remote Services"| HostServices["HostServices / ServiceProcess / SharedServiceHost"]
    HostCtx -->|"Local / Admitted Broadcasts"| HostBroadcasts["HostBroadcasts / ReceiverHost"]
    HostCtx -->|"APK Resources & Binary XML"| ResMgr["Resources + BinaryXml + DrawableXml"]
    HostCtx -->|"Encrypted-free Private Files & DBs"| Storage["HostStorage / HostPreferences / SQLiteDatabase"]
    HostServices <-->|"BinderTransport over Unix socketpair"| BrokerClient
    HostBroadcasts <-->|"SCM_RIGHTS + JSON frames"| BrokerClient
```

### Build & Packaging Invariants

Compiled by [build_framework.py](../../scripts/build_framework.py) and audited by [audit_framework_apis.py](../../scripts/audit_framework_apis.py):

- **No runtime `LambdaMetafactory`**: Android 8.1 ART `core-oj` lacks `java.lang.invoke.LambdaMetafactory` (`dx --min-sdk-version=27` emits `invoke-custom`, throwing `BootstrapMethodError`). All sources under `java/`, `optional-java/`, and `tests/java/` must use named or anonymous classes instead of `->` lambdas or `::` method references.
- **Two-pass `javac` for Java 9+ bridges**: `java/java/lang/ref/Cleaner.java`, `java/java/util/concurrent/Flow.java`, `java/android/system/SystemCleaner.java`, and `java/android/service/controls/ControlsProviderService.java` compile in a second pass with `-source 8 -target 8 -bootclasspath core-oj:core-libart:classes` because `--release 8` forbids adding types to `java.*`.
- **Multi-DEX & 4-byte ZIP alignment**: Full API 35 coverage totals **6,557** compiled classes and **57,737 / 65,536** method IDs in `classes.dex`. `dx --dex --core-library --multi-dex --min-sdk-version=27` emits `classes*.dex` shards packaged as `ZIP_STORED` with `0xFFFF` extra-field padding so every local-file payload starts on a 4-byte boundary for direct ART `mmap`.

---

## 2. File & Module Inventory

Total repository Java surface: **2,681** source files (`129` in `java/shiraz/`, `2,527` in `java/android/`, `16` across `java/com/`, `java/java/`, `java/javax/`, and `9` in `optional-java/`).

### 2.1 Shiraz Runtime Engine (`java/shiraz/`)

| Module / Path | Role | Key Entrypoints / Symbols |
|---|---|---|
| [ActivityRunner.java](../../java/shiraz/runtime/ActivityRunner.java) | Primary GUI entrypoint, `HostContext` service registry, SDL frame/input loop, resize & IME viewport handling | `main`, `HostContext`, `ABSENT_SERVICES`, `renderFrame`, `routePointer` |
| [ActivityLifecycle.java](../../java/shiraz/runtime/ActivityLifecycle.java) | Single-activity state machine, Fragment dispatch, configuration recreation, `onSaveInstanceState` ordering | `start`, `pauseForLaunch`, `stopCovered`, `resumeFromBackStack`, `reconfigure`, `recreate` |
| [ActivityStack.java](../../java/shiraz/runtime/ActivityStack.java) | Per-task back stack (limit 32), `LAUNCH_MULTIPLE`/`SINGLE_TOP`/`SINGLE_TASK`, `CLEAR_TOP`/`REORDER_TO_FRONT` | `launch`, `finishTop`, `setVisible` |
| [ActivityTasks.java](../../java/shiraz/runtime/ActivityTasks.java) | Multi-task manager isolating `LAUNCH_SINGLE_INSTANCE` tasks (limit 16 tasks) | `launch`, `finishTop`, `current`, `currentLifecycle` |
| [ActivityLaunchResolver.java](../../java/shiraz/runtime/ActivityLaunchResolver.java) | Validates intent flags, resolves explicit/implicit components within APK | `resolve`, `Request` |
| [ActivityLaunchQueue.java](../../java/shiraz/runtime/ActivityLaunchQueue.java) | Queues validated launches (limit 128 / 16 MiB), delegates external URLs, dispatches cross-process activities via broker | `enqueue`, `poll`, `enterWindowless` |
| [ActivityConfigurationPolicy.java](../../java/shiraz/runtime/ActivityConfigurationPolicy.java) | Manifest `configChanges` / `screenOrientation` policy and resource size-qualifier threshold filtering | `significantChanges`, `requiresRecreation` |
| [WarmPoolRunner.java](../../java/shiraz/runtime/WarmPoolRunner.java) | Pre-warmed ART standby runner (Zygote model): preloads native libs/classes, strips warm-pool JAR from `PathClassLoader` | `main`, `prewarm`, `attachAppPaths`, `receiveAndPrepareNative` |
| [DedicatedProcess.java](../../java/shiraz/runtime/DedicatedProcess.java) | Fatal-error & cleanup exit boundary (`System.exit(0)` or `Runtime.getRuntime().halt(10)`) | `run` |
| [ServiceRunner.java](../../java/shiraz/runtime/ServiceRunner.java) | Headless entrypoint for dedicated service, receiver, job, and shared-worker processes | `main`, `launch`, `runService` |
| [ServiceProcess.java](../../java/shiraz/runtime/ServiceProcess.java) | Spawns declared non-isolated service child processes via `NativeIpc.spawn` and binds `BinderTransport` | `configure`, `start`, `external` |
| [SharedServiceHost.java](../../java/shiraz/runtime/SharedServiceHost.java) | Multiplexes broker-admitted `BinderTransport` clients, account/sync dispatches, and sticky/redelivery restarts | `SharedServiceHost`, `Admission`, `startSync` |
| [HostServices.java](../../java/shiraz/runtime/HostServices.java) | Main-looper local service lifecycle (`onStartCommand`, `bindService`, `startForeground` 5 s deadline, `JobService` dispatch) | `start`, `startForeground`, `bindUnavailable`, `promote`, `demote`, `runJob` |
| [ReceiverRunner.java](../../java/shiraz/runtime/ReceiverRunner.java) | Dedicated one-shot process entrypoint for admitted manifest `BroadcastReceiver` delivery | `main`, `deliver` |
| [ReceiverHost.java](../../java/shiraz/runtime/ReceiverHost.java) | Inbound broker channel dispatching explicit & dynamic broadcasts to an already-running process | `ReceiverHost`, `hasWork` |
| [HostBroadcasts.java](../../java/shiraz/runtime/HostBroadcasts.java) | Local/dynamic/broker-admitted broadcast queue (10 s `PendingResult` deadline, priority sort, 4 MiB parcel cap) | `register`, `unregister`, `send`, `receiveAdmitted`, `receiveDynamicAdmitted` |
| [JobRunner.java](../../java/shiraz/runtime/JobRunner.java) | Dedicated one-job process entrypoint decoding `JobDefinition.Launch` and reporting completion | `main`, `read`, `complete` |
| [JobDefinition.java](../../java/shiraz/runtime/JobDefinition.java) | Strict JSON schema encoder/decoder for `JobInfo` & `PersistableBundle` (32 KiB definition / 64 KiB launch) | `encode`, `decode`, `decodeLaunch`, `decodeQueryReply` |
| [JobControl.java](../../java/shiraz/runtime/JobControl.java) & [AdmittedJob.java](../../java/shiraz/runtime/AdmittedJob.java) | Multiplexed job stop-signal & `JobWorkItem` dequeue/complete channel and main-thread invocation loop | `AdmittedJob.run`, `JobControl.dequeue`, `JobControl.complete` |
| [ProviderHost.java](../../java/shiraz/runtime/ProviderHost.java) | Instantiates manifest `ContentProvider`s in current process before `Application.onCreate()`, sorted by `initOrder` | `attach` |
| [RuntimeBroker.java](../../java/shiraz/runtime/RuntimeBroker.java) & [ServiceBrokerClient.java](../../java/shiraz/runtime/ServiceBrokerClient.java) | Process-singleton broker attachment (`SHIRAZ_BROKER_FD`) and JSON+`SCM_RIGHTS` RPC client (1,387 lines) | `RuntimeBroker.attach`, `bind`, `start`, `stop`, `queryReceivers`, `scheduleSharedJob`, `accountOperation`, `obtainPendingIntent`, `packageMetadata` |
| [HostPackageManager.java](../../java/shiraz/runtime/HostPackageManager.java) | `PackageManager` backed by `metadata.properties` and broker queries; enforces query flag masks & APK cert reads | `getPackageInfo`, `getApplicationInfo`, `queryIntentActivities`, `queryIntentServices`, `resolveContentProvider` |
| [HostPreferences.java](../../java/shiraz/runtime/HostPreferences.java) | Binary `.spr` `SharedPreferences` cache + single-thread atomic `fsync` writer | `get`, `delete`, `move`, `encode`, `read` |
| [HostStorage.java](../../java/shiraz/runtime/HostStorage.java) & [HostProtectedStorageContext.java](../../java/shiraz/runtime/HostProtectedStorageContext.java) | Sandboxed `rwx------` app data/files/cache/databases/external directories and unencrypted `device-protected/` context | `files`, `cache`, `databasePath`, `externalFiles`, `primaryPath` |
| [HostLayoutInflater.java](../../java/shiraz/runtime/HostLayoutInflater.java) | Concrete `LayoutInflater` bound to `HostContext` | `cloneInContext` |
| [HostWindowManager.java](../../java/shiraz/runtime/HostWindowManager.java) | `WindowManager` implementing `addView`/`updateViewLayout`/`removeView` via `PopupWindow` overlays on attached root | `addView`, `updateViewLayout`, `removeView`, `getDefaultDisplay` |
| [DialogOverlay.java](../../java/shiraz/runtime/DialogOverlay.java), [ToastOverlay.java](../../java/shiraz/runtime/ToastOverlay.java), [TooltipOverlay.java](../../java/shiraz/runtime/TooltipOverlay.java) | In-window modal dialog stack (with 220 ms AOSP entrance animation), FIFO toast queue, and 2.5 s tooltip overlay | `DialogOverlay.prepare`/`draw`/`pointer`/`key`, `ToastOverlay.show`, `TooltipOverlay.show` |
| [BinaryXml.java](../../java/shiraz/runtime/BinaryXml.java), [CompiledXmlParser.java](../../java/shiraz/runtime/CompiledXmlParser.java), [DrawableXml.java](../../java/shiraz/runtime/DrawableXml.java) | Bounded AAPT2 compiled XML parser, `XmlResourceParser`/`AttributeSet` cursor, and XML drawable inflater | `BinaryXml.parse`, `CompiledXmlParser.shirazFork`, `DrawableXml.inflate` |
| [NativeSurface.java](../../java/shiraz/runtime/NativeSurface.java) & `Native*.java` | JNI bridges (`NativeBitmap`, `NativeCapture`, `NativeFd`, `NativeGpu`, `NativeGuestPath`, `NativeImage`, `NativeIpc`, `NativePath`, `NativePlayback`, `NativePower`, `NativeSound`, `NativeSpeech`, `NativeSqlite`, `NativeSurface`, `NativeText`, `NativeVideo`) | `NativeSurface.presentDispatched`, `NativeIpc.send`/`receive`, `NativeSqlite.open`/`query` |
| [HostOs.java](../../java/shiraz/runtime/HostOs.java) & [ExternalLauncher.java](../../java/shiraz/runtime/ExternalLauncher.java) | Cross-OS detection (`uname(2)` + `os.name`) and host opener dispatch (`xdg-open`, `/usr/bin/open`, `rundll32.exe`) | `HostOs.linux`/`darwin`/`windows`, `ExternalLauncher.open` |
| [HostConnectivity.java](../../java/shiraz/runtime/HostConnectivity.java) & [DarwinConnectivity.java](../../java/shiraz/runtime/DarwinConnectivity.java) | Passive host network snapshot (`/proc/net/*` + `/sys/class/net` on Linux; `libshiraz-network` on Darwin; `NetworkInterface` on Windows) | `activeNetwork`, `linkProperties`, `wifiEnabled` |
| [HostLocation.java](../../java/shiraz/runtime/HostLocation.java) & [DarwinLocation.java](../../java/shiraz/runtime/DarwinLocation.java) | Host location bridge (`libshiraz-location`: GeoClue2/XDG Portal on Linux, CoreLocation on macOS) | `authorizationStatus`, `start`, `pollFix`, `toLocation` |
| [HostNetworkPolicy.java](../../java/shiraz/runtime/HostNetworkPolicy.java), [HostTlsProvider.java](../../java/shiraz/runtime/HostTlsProvider.java), [HostTrustProvider.java](../../java/shiraz/runtime/HostTrustProvider.java), [HostKeyStoreProvider.java](../../java/shiraz/runtime/HostKeyStoreProvider.java) | Cleartext/`network_security_config` enforcement, wolfJSSE TLS provider (`ShirazTLS`), OS CA trust anchors (`ShirazTrust`), and properties-backed `AndroidKeyStore` | `HostNetworkPolicy.install`, `HostTlsProvider.install`, `HostTrustProvider.install`, `HostKeyStoreProvider.install` |
| [UnavailableUrlHandler.java](../../java/shiraz/net/UnavailableUrlHandler.java), [http/Handler.java](../../java/shiraz/net/http/Handler.java), [https/Handler.java](../../java/shiraz/net/https/Handler.java) | Fallback `URLStreamHandler` failing explicitly (`IOException`) when OkHttp/TLS is absent on Darwin libcore | `openConnection` |

### 2.2 Android API 35 Framework & Overlays (`java/android/`, `java/com/`, `java/java/`, `java/javax/`, `optional-java/`)

Audited by [audit_framework_apis.py](../../scripts/audit_framework_apis.py) against `platform-35_r02.zip`: **4,445 / 4,445** `android.*` classes across **49 areas** (0 missing).

| Area / Layer | Count / Scope | Representative Implementation & Backing |
|---|---|---|
| `android.app` | 343 / 343 | [Activity.java](../../java/android/app/Activity.java), [Service.java](../../java/android/app/Service.java), [ActivityThread.java](../../java/android/app/ActivityThread.java), [ContextImpl.java](../../java/android/app/ContextImpl.java), `NotificationManager`, `AlarmManager`, `DownloadManager`, `appsearch.*` (BM25 in-memory) |
| `android.content` & `android.content.res` | 178 / 178 | [ContentProvider.java](../../java/android/content/ContentProvider.java), [ContentResolver.java](../../java/android/content/ContentResolver.java), [Resources.java](../../java/android/content/res/Resources.java), `AssetManager`, `PackageManager`, `Intent`, `IntentFilter`, `res.loader.*` |
| `android.view` & `android.window` | 397 / 397 + 10 / 10 | [View.java](../../java/android/view/View.java), [ViewGroup.java](../../java/android/view/ViewGroup.java), [Choreographer.java](../../java/android/view/Choreographer.java), [LayoutInflater.java](../../java/android/view/LayoutInflater.java), `SurfaceView`, `Window`, `WindowInsets`, `OnBackInvokedDispatcher` |
| `android.widget` | 189 / 189 | [PopupWindow.java](../../java/android/widget/PopupWindow.java), `TextView`, `EditText`, `AbsListView`, `RecyclerView`-adjacent adapters, `GridLayout`, `RelativeLayout`, `DatePicker`/`TimePicker`, `SearchView`, `RemoteViews` |
| `android.graphics`, `android.text`, `android.animation`, `android.transition` | 197 + 159 + 29 + 26 | `Canvas`, `Bitmap` (`NativeBitmap`), `Paint`, `Path` (`NativePath`), `RenderNode`/`RuntimeShader` (CPU/AGSL), `pdf.*` (`%PDF-1.4`), `DynamicLayout`/`StaticLayout`, `ValueAnimator`/`AnimatorInflater`, `TransitionSet` |
| `android.database` | 58 / 58 | [SQLiteDatabase.java](../../java/android/database/sqlite/SQLiteDatabase.java), `SQLiteOpenHelper`, `CursorWindow`, `MatrixCursor`, `MergeCursor`, `SQLiteRawStatement` over `NativeSqlite` |
| `android.os` | 143 / 143 | [Looper.java](../../java/android/os/Looper.java), [BinderTransport.java](../../java/android/os/BinderTransport.java), `Handler`, `MessageQueue`, `Parcel`, `Process`, `Build`, `StrictMode`, `SharedMemory`, `StorageManager` |
| `android.webkit` | 60 / 60 | [WebView.java](../../java/android/webkit/WebView.java), [ShirazWebDom.java](../../java/android/webkit/ShirazWebDom.java), [ShirazJsEngine.java](../../java/android/webkit/ShirazJsEngine.java), `WebMessagePort`, `TracingController`, `WebViewDatabase` |
| `android.net`, `android.security`, `android.accounts`, `android.location`, `android.icu` | 317 + 59 + 13 + 41 + 214 | `ConnectivityManager`, `DnsResolver`, `HttpEngine` (over `HttpURLConnection`), `LocalSocket`, `LocationManager` (Vincenty + EGM96), `AccountManager`, `android.icu.*` (162 boot classes + 52 framework/overlay classes) |
| Hardware / Radio / Platform-scoped `android.*` | Remaining 23 areas | Pure-Java value/wire/codec models work (`NdefMessage`, `ScanFilter`, `SmsMessage`, `CameraCharacteristics`, `RenderScript` CPU kernels, `HealthConnect` records, `AdServices`); hardware/system boundaries fail explicitly or report desktop absence |
| `com.android.*` | 4 files | [AnimationScaleListDrawable.java](../../java/com/android/internal/graphics/drawable/AnimationScaleListDrawable.java), `OpenSSLSocketFactoryImpl`, `OpenSSLSocketImpl`, `SSLParametersImpl` (Conscrypt facade over wolfJSSE) |
| `java.*` (Java 9+ bridge) | 2 files | [Cleaner.java](../../java/java/lang/ref/Cleaner.java) (`PhantomReference` daemon), [Flow.java](../../java/java/util/concurrent/Flow.java) |
| `javax.microedition.khronos.*` | 10 files | [HostEgl10.java](../../java/javax/microedition/khronos/egl/HostEgl10.java), `EGL10`/`EGL11`, `GL10` (`HostGL10`) |
| `optional-java/icu-inner-overlay/` | 8 files | API 35 inner interfaces/classes (`UCharacter$IndicPositionalCategory`, `DateFormat`, `ListFormatter`, `ULocale`, etc.) compiled against framework classes and copied (`*$*.class`) into `build/framework/classes` |
| `optional-java/legacy-http/` | 1 file | [AndroidHttpClient.java](../../optional-java/legacy-http/android/net/http/AndroidHttpClient.java) packaged into `build/shiraz-legacy-http.jar` by [scripts/build_legacy_http.py](../../scripts/build_legacy_http.py) from user-supplied Apache HTTP jars |

---

## 3. Detailed Specifications

### 3.1 Process Boot & Component Lifecycles

1. **Application Process Initialization (`ActivityRunner.run` / `ServiceRunner.runService`)**:
   - **Warm Pool (`WarmPoolRunner.main`)**: Pre-loads 15 native shared libraries (`shiraz-warm-pool` through `shiraz-notifications`), calls `prewarmGraphicsNative()`, installs `HostTlsProvider`, initializes `Resources.getSystem()`, warms `Paint` font metrics, and pre-initializes 37 core classes. On receiving a launch payload from `controlFd` (`receiveAndPrepareNative`), `attachAppPaths` removes `shiraz-warm-pool.jar` from `BaseDexClassLoader.pathList.dexElements` (preserving `RETAINED_WARM_ELEMENTS` against GC) so the `ClassLoaderContext` matches `PCL[shiraz-framework.jar]` for AOT `.odex` verification, prepends `appLibDir` to `nativeLibraryDirectories` / `nativeLibraryPathElements`, adds `cpApk` via `addDexPath`, and invokes `ActivityRunner.main`.
   - **Cold / Direct Boot (`ActivityRunner.main`)**: Wraps execution in `DedicatedProcess.run` (cleaning `ActivityThread`, `AsyncTask`, `SQLiteDatabase`, `SoundPool`, `TextToSpeech`, `PopupWindow`, `DialogOverlay`, `ToastOverlay`, `TooltipOverlay`, `Environment`, and main `Looper`), installs `HostTlsProvider`, calls `Looper.prepareMainLooper()`, attaches `RuntimeBroker`, and opens `NativeSurface.HostDisplay` before constructing `Application`.
   - **Binding Order**: `HostNetworkPolicy.install(metadata)` -> `HostStorage` + `Environment.shirazInitialize` -> `HostKeyStoreProvider.install` -> `ActivityThread.shirazPrepare` -> `Application` instantiation -> `ActivityThread.shirazBind` -> `attachBaseContext(HostContext)` -> `ProviderHost.attach` (sorted descending by `initOrder`, `provider.count <= 256`) -> `Application.onCreate()` -> `HostContext.startReceiverHost()`. For `targetSdk >= 11`, `ActivityRunner` installs `StrictMode` `detectNetwork().penaltyDeathOnNetwork()` on the main thread.

2. **Activity Lifecycle, Stack & Tasks**:
   - `ActivityLaunchResolver.resolve(Intent)` restricts launches to the loaded APK (`ActivityNotFoundException` for external packages or missing components) and rejects unsupported task flags (`~(FLAG_ACTIVITY_SINGLE_TOP | FLAG_ACTIVITY_CLEAR_TASK | FLAG_ACTIVITY_FORWARD_RESULT | FLAG_ACTIVITY_REORDER_TO_FRONT | FLAG_ACTIVITY_CLEAR_TOP | ignored)`).
   - `ActivityLaunchQueue.enqueue` intercepts `HostAppInstaller`, `ExternalLauncher`, `HostContentPicker` (warns `SHIRAZ_CONTENT_PICK_REQUIRES_FOR_RESULT` if not `forResult`), and `android.settings.*` / `ACTION_CHOOSER` before resolving. Cross-process activities in the same APK use `ServiceBrokerClient.resolveActivity` + `openActivity` (`ActivityLaunchEndpoint`).
   - `ActivityTasks` tracks up to **16** tasks: one shared task plus isolated tasks for `LAUNCH_SINGLE_INSTANCE` (`mode == 3`). Each `ActivityStack` caps depth at **32** entries and supports `LAUNCH_MULTIPLE (0)`, `LAUNCH_SINGLE_TOP (1)`, and `LAUNCH_SINGLE_TASK (2)`.
   - `ActivityLifecycle` drives callbacks reflectively on `Activity` (`onCreate` -> `onStart` -> `onRestoreInstanceState` -> `onPostCreate` -> `onResume` -> `onPostResume`), synchronizing fragment states (`shirazMoveFragments(2/3/4)`) and `shirazDispatchLifecycle`. On configuration change, `ActivityConfigurationPolicy.significantChanges` filters out `0x400` (`screenSize`) and `0x800` (`smallestScreenSize`) unless a resource qualifier threshold from `Resources.getSizeConfigurations()` is crossed; if un-handled bits remain, `replace()` saves state (`onSaveInstanceState` before `onStop` for `targetSdk < 28`, after `onStop` for `targetSdk >= 28`), retains `onRetainNonConfigurationInstance()`, destroys, and relaunches.
   - **Windowless Background Continuation**: If `frames == -1` and the last activity exits (`stack.current() == null`), `ActivityRunner` enters `enterWindowless()`, closes the SDL display, prints `SHIRAZ_BACKGROUND_ENTERED <pkg>`, and runs `Looper.myLooper().shirazLoopWhile(...)` until `HostServices`, `JobScheduler`, `HostBroadcasts`, and `ReceiverHost` all report no pending work.

3. **Service, Receiver, Job & ContentProvider Lifecycles**:
   - **Local & Remote Services (`HostServices`)**: Supports up to **64** active service `Record`s, **1,024** queued `Command`s (16 MiB cap), and **512** manifest service declarations. `bindService` requires `BIND_AUTO_CREATE` (`UnsupportedOperationException` otherwise) and rejects `isolated=true`. `startForegroundService` arms a **5,000 ms** `foregroundDeadline`; `promote()` checks `FOREGROUND_SERVICE` (`targetSdk >= 28`) and API 34 foreground service type permissions (`CAMERA`, `RECORD_AUDIO`, `ACCESS_*_LOCATION`, `ForegroundServicePermissions`). Multi-process services spawn via `ServiceProcess.start` (local child using `NativeIpc.spawn` and `/proc/self/cmdline` or `libshiraz-host` `_NSGetArgv` on Darwin) or broker-mediated `ServiceProcess.external` / `SharedServiceHost` (with up to 3 reconnect attempts at 250 ms, 1,000 ms, 4,000 ms backoff on remote death).
   - **Broadcasts (`HostBroadcasts`, `ReceiverRunner`, `ReceiverHost`)**: Local dynamic registrations cap at **256** records, **1,024** filters, **8 MiB** filter bytes; delivery queue caps at **4,096** pending deliveries / **16 MiB** queued bytes and **4** concurrent external deliveries, with a **10,000 ms** `PendingResult` timeout (4 MiB max marshalled `Intent` parcel). Manifest receivers in separate processes/packages go through `ServiceBrokerClient.openReceiver` (`ReceiverRunner`) or `ReceiverHost` (`register_receiver_host`) for live processes.
   - **Jobs (`JobRunner`, `AdmittedJob`, `JobControl`, `JobDefinition`)**: `JobRunner` reads a single `JobDefinition.Launch` packet, runs `AdmittedJob.run` on the main looper with `JobControl` multiplexing unsolicited stop frames (`{"stop_reason":9}` `STOP_REASON_CONSTRAINT_STORAGE_NOT_LOW` or `{"stop_reason":14}` `STOP_REASON_SYSTEM_PROCESSING`) and `work_dequeue` / `work_complete` RPCs, and emits `{"ok":true,"retry":<bool>,"stop_reason":<int>}` on exit.
   - **ContentProviders (`ProviderHost`, `ContentProvider`, `ContentResolver`)**: In-process only (`ConcurrentHashMap<String, ContentProvider>` keyed by `;`-delimited authority). `ContentResolver` handles `file://`, `android.resource://`, and local `content://` authorities (including `HostDocuments` and `DownloadManager`). Cross-package `ContentProvider` IPC is not implemented.

### 3.2 `HostContext` System Service Registry

`ActivityRunner.HostContext.getSystemService(String)` implements an explicit 3-way contract:

1. **Implemented / Host-Backed Services**:
   - `activity` (`ActivityManager`), `window` (`HostWindowManager`), `layout_inflater` (`HostLayoutInflater`), `notification` (`NotificationManager`), `audio` (`AudioManager`), `media_router` (`MediaRouter`), `sensor` (`HostSensorManager`), `display` (`DisplayManager`), `clipboard` (`ClipboardManager`), `telecom` (`TelecomManager`), `user` (`UserManager`), `jobscheduler` (`JobScheduler`), `alarm` (`AlarmManager`), `download` (`DownloadManager`), `storage` (`StorageManager`), `storagestats` (`StorageStatsManager`), `vibrator` (`Vibrator`), `uimode` (`UiModeManager`), `restrictions` (`RestrictionsManager`), `device_policy` (`DevicePolicyManager`), `keyguard` (`KeyguardManager`), `nfc` (`NfcManager`), `account` (`AccountManager`), `telephony_subscription_service` (`SubscriptionManager`), `phone` (`TelephonyManager`), `appops` (`AppOpsManager`), `wifi` (`WifiManager`), `connectivity` (`ConnectivityManager`), `input` (`InputManager`), `input_method` (`InputMethodManager`), `autofill` (`AutofillManager`), `location` (`LocationManager`), `shortcut` (`ShortcutManager`), `accessibility` (`AccessibilityManager`).
2. **Explicit `ABSENT_SERVICES` (returns `null` even if a type exists for direct lookup)**:
   `phone`, `wifip2p`, `bluetooth`, `vibrator`, `vibrator_manager`, `usb`, `nfc`, `camera`, `keyguard`, `power`, `batterymanager`, `storage`, `uimode`, `media_session`, `media_router`, `mediaprojection`, `launcherapps`, `restrictions`, `servicediscovery`, `wallpaper`, `search`, `textservices`, `textclassification`, `captioning`, `input`, `usagestats`, `role`, `print`, `dropbox`, `consumer_ir`, `tv_input`, `locale`, `persistent_data_block`.
   *(Note: `phone`, `vibrator`, `uimode`, `storage`, `nfc`, `keyguard`, `power`, `batterymanager`, `restrictions`, `media_router`, and `input` appear in earlier `if (...)` branches in `getSystemService()` and therefore return manager instances; the remaining 22 names in `ABSENT_SERVICES`—such as `bluetooth`, `camera`, `wifip2p`, `usb`, `media_session`, `mediaprojection`, `wallpaper`, `search`, `print`, `role`, `locale`, and `persistent_data_block`—fall through to `return null`.)*
3. **Unregistered Service Names**: Throw `UnsupportedOperationException("System service is not implemented: " + service)`—never silently returning `null`.

### 3.3 IPC Wire Formats & Persistence Schemas

- **`BinderTransport` (`android.os.BinderTransport`)**: Bidirectional RPC over Unix `SEQPACKET`/socketpair (`NativeIpc`). Frame layout: 40-byte big-endian `DataOutputStream` header (`kind:int32 [1=REQUEST,2=REPLY]`, `request:int64`, `target:int64`, `code:int32`, `flags:int32 [0|FLAG_ONEWAY]`, `status:int32`, `length:int32`, `count:int32`) + `bytes[length]` + `count` object descriptors (`offset:int32`, `type:int32 [1=IBinder,2=FD_INDEX]`, `value:int64`), plus `SCM_RIGHTS` FDs (max 128 FDs/packet, 16 MiB packet cap, 32 MiB incoming buffer budget, 128 pending calls, 4,096 exported/proxy objects). Caller PID/UID comes from `SCM_CREDENTIALS`/`LOCAL_PEERPID` or trusted `registeredPeerUid` (`10000..19999`), never from message payload.
- **`ServiceBrokerClient` Protocol**: UTF-8 JSON requests/replies (max 64 KiB; `SO_RCVTIMEO`/`SO_SNDTIMEO` = 10,000 ms; receiver channels 35,000 ms) over `SHIRAZ_BROKER_FD`, carrying `SCM_RIGHTS` FDs for `open_service`, `open_service_for_start`, `open_service_for_stop`, `open_activity`, `open_receiver`, `open_dynamic_receiver`, `open_authenticator`, `open_add_account`, `register_receiver_host`, `pending_intent_host`, and `pending_intent_send`. Other ops: `register_dynamic_receiver`, `unregister_dynamic_receiver`, `query_receivers`, `query_dynamic_receivers`, `schedule_job`, `enqueue_job`, `cancel_job`, `cancel_all_jobs`, `list_job_ids`, `get_job`, `account_operation`, `list_authenticators`, `list_sync_adapters`, `list_selected_sync_adapters`, `request_sync`, `lookup_package`, `list_packages`, `package_metadata_stream` (paginated up to 512 pages / 8 MiB), `check_permission`, `compare_signatures`, `terminate_process`, `service_*` state updates, and `pending_intent_*` capability ops.
- **`SharedPreferences` Binary Format (`HostPreferences`)**: Stored under `<data>/preferences/n<utf16-hex>.spr` (30 chars per directory segment, `rwx------` dirs, `rw-------` temp files, atomic `fsync` + `renameTo`). Magic `0x53505231` (`"SPR1"`), big-endian `int32 count` (`<= 65536`), followed by entries (`utf16Key`, `uint8 type [1=String, 2=Int, 3=Long, 4=FloatBits, 5=Boolean, 6=StringSet]`, payload). Max **4 MiB** per store, **128** stores per session.
- **`JobDefinition` JSON Schema**: Version `1` (or `2` when `requires_storage_not_low=true`). Strictly validated keys: `version`, `id`, `component`, `persisted`, `minimum_latency_ms`, `deadline_ms`, `interval_ms` (`>= 900000` if periodic), `flex_ms` (`>= max(300000, interval/20)`), `initial_backoff_ms` (`>= 10000`), `backoff_policy` (`0|1`), `extras` (typed `PersistableBundle` nodes `{"type":..., "value":...}`, depth `<= 8`, budget `4096`).

### 3.4 View, Input, Choreographer & Overlay Pipeline

- **Frame Loop (`ActivityRunner` + `Choreographer` + `NativeSurface`)**:
  1. `NativeSurface.presentDispatched(frames, ResizeCallback)` pumps SDL events and invokes `onFrame()`, `onPointer()`, `onTouch()`, `onScroll()`, `onKey()`, `onText()`, `onComposingText()`, `onDisplayChanged()`.
  2. `onFrame()` drains up to `256` due messages (16 ms time budget) via `Looper.shirazDispatchDue(256)`, polls `NativeSurface.pollNativeLooper()`, processes pending `ActivityLaunchResolver.Request` or `recreate()`, and executes `Choreographer.shirazDoFrame(System.nanoTime(), traversal)`.
  3. `Choreographer` dispatches in order: `CALLBACK_INPUT (0)` -> `CALLBACK_ANIMATION (1)` -> `CALLBACK_TRAVERSAL (2)` -> `traversal.run()` (`renderFrame()`) -> `CALLBACK_COMMIT (3)`.
  4. `renderFrame()` runs `View.measure()`/`layout()` (with 16-entry `measureCache` per view) when `layoutRequested` or root changed, fires `OnGlobalLayout`, loops up to **16** times on `OnPreDraw` + `DialogOverlay.prepare()` + `PopupWindow.shirazPrepare()`, clears a shared `ARGB_8888` `Bitmap`, and composites in back-to-front Z-order:
     `Activity root View` -> `DialogOverlay` (with `FLAG_DIM_BEHIND` + 220 ms quintic scale/cubic alpha entrance) -> `PopupWindow` -> `TooltipOverlay` (2,500 ms timeout) -> `ToastOverlay` (FIFO max 32) -> `CapturePermissions` privacy banner.
  5. `bitmap.shirazPostToSurface(surface)` posts pixels to SDL (or `ActivityTransition` blends cached old/new activity surfaces). Optional Wayland OSK resize (`NativeSurface.usesWaylandTextInput()` with unchanged width & density while keyboard requested) resizes the surface viewport without firing an Android `Configuration` change.
- **Input Routing**: `ACTION_HOVER_MOVE` resolves `PointerIcon` and dispatches generic motion. Active pointers check `CapturePermissions` privacy indicator first, then `DialogOverlay` (if visible) -> `PopupWindow` -> `DialogOverlay` fallback -> `Activity` `Window`. Modal overlays cancel in-flight app pointers (`ACTION_CANCEL`) and preserve/restore focus via `modalInput()`.

### 3.5 Resources, Binary XML, Drawables & Layout Inflation

- **`Resources` (`android.content.res.Resources`)**: Backed by `libshiraz-resources` (`nativeOpen` / `nativeOpenSystem`), supporting base APK + up to **256** split APKs + framework APK (`shiraz.frameworkResources`). Maintains bounded LRU caches (`valueCache` <= 512, `styleCache` <= 1024, `identifiers` <= 512, `fontCache` <= 64, `Theme.resolved` <= 256, `Theme.styled` <= 128).
- **`BinaryXml` & `CompiledXmlParser`**: Strict bounds on AAPT2 compiled XML (`<= 4 MiB`, `<= 65,536` strings, `<= 2 MiB` chars, `<= 4,096` nodes, `<= 64` depth/attributes per node). Resolves stripped attribute names from `FrameworkAttributeNames` (generated from `src/shiraz/android_attributes.py`).
- **`DrawableXml` & `LayoutInflater`**: `DrawableXml` inflates `vector`, `animated-vector`, `adaptive-icon`, `shape`, `color`, `nine-patch`, `bitmap`, `AnimationScaleListDrawable`, `animation-list`, `selector`, `animated-selector`, `inset`, `rotate`, `animated-rotate` (drawn static at start angle), `scale`, `clip`, `ripple`, `transition`, and `layer-list` (bounded at 1,024 nodes, 32 MiB bytes, 16 Mpixels, 32 depth). `LayoutInflater` enforces `<= 4,096` views, `<= 64` tree depth, `<= 32` `<include>` depth, and `<= 16 MiB` XML budget.

### 3.6 Pure-Java WebView & JavaScript Engine

`android.webkit` provides a self-contained pure-Java engine without Chromium/Blink/V8:
- **`ShirazWebDom`** (917 lines): HTML5-style tokenizer/DOM tree (`NODE_DOCUMENT`, `NODE_ELEMENT`, `NODE_TEXT`, `NODE_COMMENT`), CSS selector matcher (`querySelector`/`All`, `matches`), `innerHTML`/`outerHTML` serialization, and text rendering.
- **`ShirazJsEngine`** (4,098 lines): Lexer, recursive-descent parser, and tree-walking evaluator capped at `MAX_STEPS = 200000` per turn. Implements `window`/`document` proxies, `localStorage`/`sessionStorage` (gated by `WebSettings.getDomStorageEnabled()`), `MutationObserver`, `Selection`/`Range`, `document.execCommand`, `Handler`-backed `setTimeout`/`requestAnimationFrame`/`queueMicrotask` (max 256 timers), `window.postMessage`, and `@JavascriptInterface` reflection (strictly exposing only `public` methods annotated with `@JavascriptInterface`).
- **`WebView`**: Bridges DOM output and interactive `contentEditable`/`<input>`/`<textarea>` editing to an internal `ScrollView` + `EditText` (`TextWatcher`), tracks multi-entry `WebBackForwardList`, `findAllAsync`, `WebMessagePort` channels (`createWebMessageChannel`), and `evaluateJavascript` JSON serialization.

### 3.7 Runtime Environment Variables & System Properties

| Variable / Property | Effect | Source |
|---|---|---|
| `SHIRAZ_BROKER_FD` | Inherited Unix socket FD (`>= 3`) attached by `RuntimeBroker` | [RuntimeBroker.java](../../java/shiraz/runtime/RuntimeBroker.java) |
| `SHIRAZ_ACTIVITY_FD`, `SHIRAZ_ACTIVITY_CALLER_UID` | Admitted cross-process activity `BinderTransport` FD & caller UID | [ActivityRunner.java](../../java/shiraz/runtime/ActivityRunner.java) |
| `SHIRAZ_PACKAGE_UID`, `SHIRAZ_SERVICE_CALLER_UID` | Package UID (`10000..19999`) & peer UID for `ServiceRunner`/`Process` | [ServiceRunner.java](../../java/shiraz/runtime/ServiceRunner.java) |
| `SHIRAZ_FORM_FACTOR` | `"mobile"` switches `Configuration` to `KEYBOARD_NOKEYS` + `TOUCHSCREEN_FINGER` | [ActivityRunner.java](../../java/shiraz/runtime/ActivityRunner.java) |
| `SHIRAZ_TRACE_FRAMES`, `SHIRAZ_TRACE_INPUT`, `SHIRAZ_TRACE_PREDRAW`, `SHIRAZ_TRACE_SURFACE`, `SHIRAZ_TRACE_LAYOUT_REQUESTS`, `SHIRAZ_TRACE_ACTIVITY_EXTRAS`, `SHIRAZ_TRACE_NOTIFICATIONS`, `SHIRAZ_TRACE_LOCATION`, `SHIRAZ_TRACE_SPEECH` | `"1"` enables structured stderr timing/routing diagnostics | `ActivityRunner`, `ViewDiagnostics`, `DialogOverlay`, `Looper`, etc. |
| `SHIRAZ_DUMP_VIEWS` | `"1"` dumps `ViewDiagnostics` trees after layout / input / exit | [ActivityRunner.java](../../java/shiraz/runtime/ActivityRunner.java) |
| `SHIRAZ_LIVE_SNAPSHOT`, `SHIRAZ_PROFILE_METHODS`, `SHIRAZ_PROFILE_RESIZE` | `"1"` captures atomic PPM snapshots per frame or ART `.trace` files | [ActivityRunner.java](../../java/shiraz/runtime/ActivityRunner.java) |
| `SHIRAZ_KEYBOARD_POINTER`, `SHIRAZ_SCROLL_MEASURE_HINT` | `"1"` enables keyboard pointer emulation or scroll-viewport measure hint | [ActivityRunner.java](../../java/shiraz/runtime/ActivityRunner.java), [View.java](../../java/android/view/View.java) |
| `SHIRAZ_DISABLE_HOST_LOCATION`, `SHIRAZ_DISABLE_HOST_TRUST`, `SHIRAZ_TEST_LOCATION`, `SHIRAZ_PICK_FILE`, `SHIRAZ_LOCAL_SOCKET_DIR`, `SHIRAZ_FONT_DIR` | Host adapter overrides / test injections / opt-outs | `HostLocation`, `HostTrustProvider`, `TestLocationConfig`, `LocalSocket` |
| `shiraz.frameworkResources`, `shiraz.activityProcess`, `shiraz.deviceProfile`, `shiraz.guestAbi`, `shiraz.tls`, `shiraz.timeFormat`, `shiraz.hostTrustStoreFallback` | JVM system properties for framework APK path, process name, profile, ABI, TLS unavailable mode, clock format, CA merge | `Resources`, `ActivityRunner`, `Build`, `HostTlsProvider`, `HostTrustProvider` |

---

## 4. Platform Behavior & Known Limits

### 4.1 Linux vs. macOS (Darwin) vs. Windows

- **OS Detection (`HostOs`)**: ART reports `os.name=Linux` on all Unix hosts, so `HostOs` queries `android.system.Os.uname().sysname` first (catching `LinkageError` on OpenJDK) and falls back to `os.name`. Shared library names map to `lib<stem>.so` on Linux/Darwin and `<stem>.dll` on Windows; null device maps to `/dev/null` or `NUL`.
- **Linux**: Primary baseline. `HostConnectivity` reads `/proc/net/route`, `/proc/net/ipv6_route`, `/sys/class/net`, and `/etc/resolv.conf`. `HostLocation` loads `libshiraz-location.so` (GeoClue2/XDG Portal). `ServiceProcess` reads `/proc/self/cmdline`. `ExternalLauncher` invokes `xdg-open` (stripping `LD_*`/`DYLD_*`). `HostTrustProvider` optionally loads host CA bundles.
- **macOS (Darwin)**: `DarwinConnectivity` reads `libshiraz-network` passive snapshots; `DarwinLocation` wraps CoreLocation via `libshiraz-location`. `ServiceProcess` calls `nativeCommandLine()` (`_NSGetArgv` cached in `libshiraz-host`). `HostTrustProvider` requires `Security.framework` anchors (throws `KeyStoreException` if empty). `HostTlsProvider` honors `-Dshiraz.tls=unavailable` on Darwin hosts built without `wolfJSSE`, falling back to `shiraz.net.http(s).Handler` (`UnavailableUrlHandler`). `ExternalLauncher` uses `/usr/bin/open`.
- **Windows**: `HostConnectivity` enumerates `java.net.NetworkInterface` (returns empty `LinkProperties` because `/etc/resolv.conf` does not exist). `ExternalLauncher` runs `rundll32.exe url.dll,FileProtocolHandler`. `HostStorage`/`HostPreferences` invoke `PosixFilePermissions` (`rwx------`/`rw-------`), and `ServiceProcess` reads `/proc/self/cmdline` without a Windows branch—live Win32 `libart.dll` runtime execution remains open (`docs/windows_final_goal.md`).

### 4.2 Honest Behavioral Boundaries & Stubbed/Bounded Surfaces

1. **Class Presence != Full CTS Parity**: All **4,445** `android.*` API 35 classes exist and pass Java-level smoke tests, but hardware/system-server domains (cellular baseband, eUICC, NFC RF, Bluetooth radios, Secure Element OMAPI, Camera2 physical streams on all hosts, host print spooling, cross-app `ContentProvider`s, multi-user profiles, `device-protected` encryption) are bounded in-process models or fail explicitly with `UnsupportedOperationException` / `SecurityException`.
2. **UI & Graphics**: Root rendering composites into a single `ARGB_8888` CPU `Bitmap` (with selective EGL/GLES `SurfaceView` and zero-copy swapchain paths). `PopupWindow` and `DialogOverlay` render inside the single SDL window without real OS sub-windows or drop shadows; `animated-rotate` draws statically at its start angle; `LayoutInflater` only accepts compiled `XmlResourceParser`s; `HostWindowManager.addView` wraps views in `PopupWindow`s on the attached root.
3. **WebView**: `WebView` is **not** Blink/Chromium/V8. `loadUrl` with `http:`/`https:` and custom headers throws `UnsupportedOperationException("WebView HTTP requests require a web engine")`; complex SPAs, WebGL, and full CSS box layout are unsupported.
4. **TLS & Keystore**: `HostTlsProvider` explicitly disables TLS session resumption (`setSessionCacheSize(0)` and `NoResumptionContext`) due to `wolfJSSE` ALPN/TLS 1.3 binder issues. `HostKeyStoreProvider` stores software keys in plaintext `shiraz-keystore.properties` (`rw-------`) and rejects StrongBox, user authentication, and attestation.
5. **Single-Process/Single-APK Limits**: `ActivityLaunchResolver` rejects cross-APK activity launches; `HostServices` forbids `isolated=true` services and multiple components sharing one secondary service process; `BinderTransport` is a private socketpair RPC, not kernel `/dev/binder`.

---

## 5. Refactoring & Rust Migration Notes

### 5.1 Coupling & Pain Points

- **`ActivityRunner` Monolith**: [ActivityRunner.java](../../java/shiraz/runtime/ActivityRunner.java) (728 lines) mixes process bootstrap, `HostContext` service locator, `StrictMode` setup, SDL frame/resize/IME loop, pointer/key routing across overlays, and windowless background looping. Extracting `HostContext` and a dedicated `FramePresenter` / `InputRouter` would decouple lifecycle from rendering.
- **Reflection & Global Static State**: `DialogOverlay`, `PopupWindow`, `ToastOverlay`, `TooltipOverlay`, `ContentProvider.local`, and `RuntimeBroker` rely on process-global static fields, preventing multi-window or multi-instance embedding inside one JVM (explicitly noted in `DedicatedProcess`).
- **Property-File Manifest Serialization**: `HostPackageManager` and `HostServices` parse flat `Properties` keys (`activity.<i>.*`, `service.<i>.*`) with repeated linear scans and ad-hoc integer/boolean parsing.

### 5.2 Ideal Rust Crate Boundaries (Pure-Logic vs. OS-Adapter Split)

Java framework classes (`android.*`) must remain in Java/DEX for guest bytecode compatibility, while `shiraz.runtime` host infrastructure and wire codecs map cleanly to Rust crates behind JNI or broker IPC:

| Proposed Crate | Pure Logic vs. OS Adapter | Replaces / Backs |
|---|---|---|
| `shiraz-axml` | **Pure logic** (zero OS calls) | `BinaryXml`, `DrawableXml` XML validation, `NetworkSecurityConfig` parser |
| `shiraz-ipc` | **Pure codec + OS socket adapter** (`UnixSeqpacket` / Named Pipe + `SCM_RIGHTS`) | `NativeIpc`, `BinderTransport` framing, `JobDefinition`, `PendingIntentWire`, `ServiceBrokerClient` |
| `shiraz-pm` | **Pure manifest/intent-filter matcher** | `HostPackageManager` resolution & `ActivityLaunchResolver` |
| `shiraz-prefs` | **Pure binary codec + atomic file adapter** | `HostPreferences` `.spr` format & `HostStorage` path confinement |
| `shiraz-web` | **Pure HTML5/CSS/JS** (or Rust `html5ever`/`boa` behind JNI) | `ShirazWebDom` & `ShirazJsEngine` |

### 5.3 Parity Oracles & Verification Suites

Existing repository test suites act as behavioral parity oracles across both **OpenJDK** and **standalone ART**:

- **API 35 Coverage & DEX Integrity**: `python3 scripts/audit_framework_apis.py` + `tests/test_compatibility_tracker.py` (verifies `4,445 / 4,445` `android.*` classes, `ZIP_STORED` 4-byte DEX alignment, and `<= 65,536` method IDs/shard).
- **Milestone Java Smoke Suites (`scripts/java_framework_smoke.py`)**: `FrameworkMilestoneF1Smoke` through `FrameworkMilestoneF7Smoke` (`--framework-res build/framework-res/framework-res.apk`), `WebViewDomJsSmoke`, `ValueAnimatorSmoke`, `AccountsSmoke`, plus **21,446** lines of targeted `tests/java/*Smoke.java` fixtures.
- **Python Host/Broker/Lifecycle Suites**: `tests/test_service_broker.py`, `tests/test_service_broker_art.py`, `tests/test_broker_wire.py`, `tests/test_job_*.py`, `tests/test_sync_*.py`, `tests/test_pending_intent_*.py`, `tests/test_manifest*.py`, `tests/test_framework_resources.py`, `tests/test_worker_lifetime.py`, `tests/test_android_process.py`.
- **Optional Legacy HTTP**: `python3 scripts/build_legacy_http.py --smoke` (`tests/java/AndroidHttpClientSmoke.java`).
