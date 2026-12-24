# Tested applications

Shiraz is experimental. This list records bounded observations, not certification
or a guarantee that an application works completely. App versions and runtime
changes matter. New framework experiments run only in a separate test VM.

## Rust CLI on Linux x86-64

On 2026-12-24 the Rust source build launched unmodified APKs under standalone
ART with software EGL and app-only snapshots. The selected SDK controls the
runtime level. The app keeps its original target SDK. The table records the
furthest observed screen and any startup refusal across repeated tests.

| APK | SDK 27 | SDK 32 | SDK 33 |
| --- | --- | --- | --- |
| X 12.54.2-prod.01 | Requires 32 | Retry | Retry |
| Instagram 460.0.0.45.74 | Requires 28 | Page unavailable | Page unavailable |
| TikTok 48.3.3 | Terms | Terms and birthday picker on restart | Terms |
| Delta Chat 2.73.0 | Welcome | Welcome and profile recovery dialog | Welcome |
| OsmAnd 5.5.4 (`net.osmand`) | Welcome | Map, search and settings | Welcome |

The ARM64 builds ran through Digitalis. X used ARM64, English and mdpi
splits. Instagram used the mdpi split. OsmAnd used ARM64 and mdpi splits.
Delta Chat selected its native x86-64 libraries. The older X builds
10.48.0-release.0 and 11.0.0-release.0 accepted SDK 27 and stayed on Loading.

X, Instagram and TikTok had explicit Internet access. With
`--allow-network` alone on SDK 32, all three opened outbound connections
and exited cleanly. TikTok reported a successful resource update. Enabling
`--network-check` separately gave the same three screens. The guest HTTPS
check returned 200 from `www.instagram.com` and `www.tiktok.com` and 403
from `x.com`. X still showed Retry with a validated network. Instagram's
Refresh returned to the same error. These public responses do not establish
the status of any app's private API call. Separate SDK 32 test APKs using
OkHttp 4.12.0 and 5.2.1 negotiated TLS 1.3 and HTTP/2 for all three sites
and received the same statuses. The root of `api.x.com` returned 404.
Independent OkHttp tests on 27, 32 and 33 reached that root and
`www.instagram.com` with both the default trust manager and the public
`AndroidCAStore`, using PKIX and X509. The test network used an HTTP proxy.
In separate diagnostic runs X encountered TLS certificate verification
errors and Instagram failed its declared certificate pin checks. These
results are specific to this network. See the [launch commands and HTTPS
checks](DEVELOPMENT.md#check-online-launches).

TikTok fetched remote resources. Some runs on 32 and 33 encountered a
HandlerThread shutdown timeout after rendering the terms screen. Four
consecutive SDK 33 runs exited cleanly after the cancellation change.
One earlier SDK 33 run with that change still exceeded the deadline.
No accounts were used, terms accepted or birthday submitted. Sign-in,
feeds, video playback and posting remain unverified.

Delta Chat and OsmAnd ran offline. App-scoped input opened and dismissed the
Delta Chat dialog and resized the window. In OsmAnd the walkthrough skipped
downloads, zoomed the base map, resized to landscape, searched for Accra,
opened the location prompt, returned to portrait, visited Settings and
reopened the saved map. Location access, downloaded street data, navigation
and Waydroid visual parity were not verified in this run.

The test kernel lacked Landlock. The shipping helper refused to start on
that kernel. These tests used an independent supervisor with the Rust
private-root implementation, dedicated user, PID and mount namespaces,
capability removal, resource limits and the same seccomp filters. Online
tests added a separate user-mode network with host loopback disabled.
Separately, all five sandbox integration tests passed with the standard
helper on an isolated Debian 6.12 kernel with Landlock active. The same
kernel ran the standard Rust CLI with an offline test APK, an online HTTPS
test APK and the X, Instagram and TikTok ARM64 builds. X displayed Retry.
Instagram displayed the unavailable page and exited cleanly after the
process cleanup fix.
TikTok displayed terms and exited cleanly on the retest.

A separate guest probe resolved the 40 methods and 53 fields added between
the public SDK 31 and 32 signatures. It also checked the new resource
constants, Bundle parcel round trips, read-only CA store and SDK 33 window
Back dispatch. On SDKs 32 and 33 a second probe resolved all 235 public
and protected API 32 members checked across Parcel, BaseBundle, Bundle
and PersistableBundle. Its 19 test groups passed on both levels. The 11
groups applicable to SDK 27 passed there. They include collection and
geometry round trips, malformed data and, where available, Android XML
input, stream round trips and size limits. Resolving a signature does not
establish complete behavior. Full inherited Android API coverage remains
an open target.

With the optional [platform resources](DEVELOPMENT.md#platform-resources)
installed, a guest APK checked class metadata, numeric fields and
`Resources.getResourceName` against each local Android SDK. Every public
resource ID resolved to the expected name. The counts from SDK 27 through
33 were 2,462, 2,487, 2,522, 2,547, 2,663, 2,667 and 2,706. The test
also read the OK string, black color and content view ID. On the smaller
bundled table, the same SDK 32 lookup had 1,192 absent IDs and 92 names
that differed from the SDK. These checks cover resource identity and a
sample of values. They do not verify every theme or layout.

A second guest compared the types, modifiers and values of additional
public framework constants with the SDK class files. It checked 953
constants on API 27, 1,294 on API 32 and 1,357 on API 33. It also checked
that later additions stayed absent on earlier levels.

Another test APK exercised SDK 27 through 33 individually. It checked
configuration copying and merging, locale matching, link filters, storage
queries, package metadata, dialog content and callbacks, display timing
and parcel validation, vibration queries and the API 31 Wi-Fi copy bridge.
It looked up all 184 public permission names on SDK 32, verified the
metadata for an app-defined permission and confirmed that camera access
did not change.

A graphics test APK ran on all seven SDK levels. It exercised pixel
and alpha reads, immutable Picture snapshots where available, sRGB
conversions, resource density, EGL10 and EGL14 context queries and
descriptor ownership. It decoded images from a pipe and a seekable
file. Bounded asset streams returned the expected bytes after a mix
of single-byte reads, bulk reads and skips, including bytes above 127.

A separate WebView APK exercised local HTML, history and malformed
snapshots, per-view settings, URL decoding and download filenames on
SDKs 27 through 33. On 27, 32 and 33 an online test received page
titles and HTTPS certificates from the public Instagram and TikTok
sites. X returned HTTP 403 to the app's error callback. Returning to a
local page cleared the certificate. The SDK 32 offline run displayed
an app-provided page without executing its script, rejected an oversized
response and reported connection errors for the public URLs. These
results only cover the embedded view. The native app outcomes are in
the table above.

## Established app targets

| App | Evidence available | Limitations |
| --- | --- | --- |
| OsmAnd | On 2026-11-23–24, unchanged OsmAnd+ (`net.osmand.plus_541003.apk`) was walked interactively on Apple Silicon macOS (ANGLE Metal + Skia Ganesh at 120 Hz, zero-copy IOSurface): native `libosmand.so` rendered the Tehran vector map with Persian RTL labels and POIs, ran offline search (`Azadi` → 185 results) and result bottom-sheet actions, opened Configure Map, ran end-to-end turn-by-turn pedestrian routing & navigation (`499 ms` native C++ route, polyline + turn arrow + maneuver countdown `126 m` → `58 m`, live mock GPS updates, TTS prompts, arrival sheet, clean `NavigationService` teardown), completed live HTTPS offline map downloads from `download.osmand.net` via `wolfJSSE` + `Security.framework` (`World_basemap.obf` 468 MB and `World_altitude_correction_WW15MGH.extra` 2.0 MB with APFS free-space updates and green installed badges), relaid out across portrait (`540×960`) ↔ landscape (`960×540`) ↔ portrait resizes, and persisted zoom (`500 m` → `200 m`) across restart. On 2026-12-06 (Wave 7, after enabling `darwin-arm64` `mterp` and guest `FUTEX_WAKE_OP`), reproducible Metal/`skia-ganesh` benchmarks via `scripts/benchmark_startup.py` (`--frames 3`, `SHIRAZ_GUEST_LOADER=1`) measured first-frame medians of `10,978.10 ms` cold (`min=10,734.14 ms`), `9,832.26 ms` warm (`min=9,787.29 ms`), and `4,575.33 ms` (`min=4,552.50 ms`, standby boot `457.53 ms`) via `WarmArtPool` with `0/6` failures (down from 2026-12-01 switch-interpreter medians of `12,768.45 ms` cold / `13,176.46 ms` warm / `8,133.42 ms` standby). Earlier Linux walkthroughs also observed maps, navigation drawer, route details, and packaged landscape resizing. | Partial evidence; building `libart-compiler.so` for ART JIT (beyond `MAP_JIT` code cache/remap/fault primitives), M5 hardened-runtime signing gates, Linux/Waydroid parity comparison, and full Android visual parity remain open. See [macos_final_goal.md](macos_final_goal.md). |
| F-Droid | On 2026-11-24, unchanged F-Droid v2.0.2 (`org.fdroid.fdroid`, Jetpack Compose + WorkManager + Room SQLite + `arm64-v8a` native lib) was walked interactively on Apple Silicon macOS (ANGLE Metal + Skia Ganesh at 120 Hz) after enabling active-session `AlarmManager` wakeup delivery: rendered Material 3 Discover, Search, My apps, and Repositories screens (toggle + help dialog + `+` FAB), transitioned to two-pane tablet landscape (`844×412` with left navigation rail + detail pane) and back to portrait, and triggered `RepoUpdateWorker` via `Fetch repositories`. On 2026-12-01, fixing an AB-BA lock inversion between Room's `ProcessLock` and `SQLiteDatabase.lock` (`java/android/database/sqlite/SQLiteDatabase.java`, `macos-sqlite-deadlock-smoke`) eliminated the post-`onDestroy` hang, and on 2026-12-06 (Wave 7 under `darwin-arm64` `mterp`) sandboxed `F-Droid.apk` (`--frames 10`) exited `0` with `scripts/benchmark_startup.py` (`--frames 5`) measuring Metal/`skia-ganesh` first-frame medians of `2,896.66 ms` cold (`min=2,847.46 ms`), `2,627.69 ms` warm (`min=2,587.67 ms`), and `1,711.07 ms` (`min=1,572.12 ms`, standby boot `416.00 ms`) via `WarmArtPool` with `0/6` failures (down from `10,311.62 ms` / `4,518.43 ms` / `2,632.24 ms`). Earlier Linux web-runner testing also rendered the main screen. | Partial evidence. Full `index-v2` repository ingestion did not finish within 50 s under `-Xint` (and abrupt external kills mid-sync can still leave SQLite WAL files); APK installation via F-Droid remains unverified. |
| Math (`hpl.apps.android.math` v1.0.2) | On 2026-11-24, unchanged Math v1.0.2 (Material 3 scientific calculator & unit converter with 2 `arm64-v8a` native libraries) was walked interactively on Apple Silicon macOS (ANGLE Metal + Skia Ganesh): evaluated `7×6 = 42` via live pointer taps, switched to the Unit Converter tab, relaid out cleanly across 3-column portrait (`360×640`) ↔ 5-column landscape (`640×360`) ↔ portrait (`15–19 ms`), and exited cleanly (`rc=0`). | Partial evidence; full scientific/function-graphing coverage and restart persistence remain unverified. |
| Editor (`org.billthefarmer.editor` v1.98) | On 2026-11-24, unchanged Editor v1.98 was walked interactively on Apple Silicon macOS (ANGLE Metal + Skia Ganesh): dismissed the Files permission dialog, accepted live UTF-8 keyboard text entry (`Hello Shiraz on macOS!`), relaid out across portrait (`360×640`) ↔ landscape (`640×360`) ↔ portrait, and exited cleanly (`rc=0`). | Partial evidence; file save/open round-trips and full menu actions remain unverified. |
| Crossword (`org.billthefarmer.crossword` v1.26) | On 2026-11-24, unchanged Crossword v1.26 was walked interactively on Apple Silicon macOS (ANGLE Metal + Skia Ganesh): accepted pattern input (`123s567`), ran dictionary lookup returning matching words (`abasers`, `abashed`, `abashes`, `abasing`, `abusage`, `abusers`, `abusing`), relaid out across portrait ↔ landscape ↔ portrait, and exited cleanly (`rc=0`). | Partial evidence; anagram/clue solver modes and navigation drawer actions remain unverified. |
| SolitaireCG (`net.sourceforge.solitaire_cg` v4.1) | On 2026-11-24, unchanged SolitaireCG v4.1 was walked interactively on Apple Silicon macOS (ANGLE Metal + Skia Ganesh): dealt cards from the stock pile (`15` → `9`, `10♦ Q♣ 4♦` waste), advanced the game clock, relaid out across portrait (`360×640`) ↔ landscape (`640×360`) ↔ portrait, exited cleanly (`rc=0`), and visually restored the exact dealt cards, `9`-card stock counter, and running timer across restart. | Partial evidence; drag-and-drop card plays, completing a full game, and alternate game modes remain unverified. |
| Dodge (`com.dozingcatsoftware.dodge` v1.5.1) | On 2026-12-06, unchanged Dodge v1.5.1 (`com.dozingcatsoftware.dodge_10.apk`, zero native libs) was walked interactively on Apple Silicon macOS (ANGLE Metal + Skia Ganesh at 120 Hz): rendered the Welcome menu (`720×1280`), tapped `NEW GAME` into active Level 1 (`Lives: 9`), dragged the player dot into the obstacle field triggering a real collision reset (`Lives: 9` → `Lives: 8`), relaid out full-screen across landscape (`640×360` / `1280×720`) ↔ portrait (`360×640` / `720×1280`, `recreated=false elapsed_ms=1`), and closed cleanly (`rc=0`). | Partial evidence; completing higher levels, Preferences/Free Play modes, and audio remain unverified. |
| Patolli (`ru.henridellal.patolli` v1.1) | On 2026-12-06, unchanged Patolli v1.1 (`ru.henridellal.patolli_2.apk`, zero native libs) was walked interactively on Apple Silicon macOS (ANGLE Metal + Skia Ganesh at 120 Hz): rendered the main menu (`720×1280`), tapped `One player` into the yellow Patolli board (`1..4` piece selectors and bean cast), tapped stone button `1` to enter green stone #1 onto track space 4 followed by the AI opponent move and next bean cast (`4` → `2`), relaid out across landscape (`640×360` / `1280×720`) ↔ portrait (`360×640` / `720×1280` with standard config-change Activity recreation), and closed cleanly (`rc=0`). | Partial evidence; full match completion, Two players/Settings/How-to-play screens, and mid-game orientation-change state saving remain unverified (app recreates Activity without `configChanges` state persistence). |
| BobBall (`org.bobstuff.bobball` v1.17) | On 2026-12-06, unchanged BobBall v1.17 (`org.bobstuff.bobball_26.apk`, `versionCode 26`, SHA-256 `fd43009a7ffdfaf84963487e2b3502bef63775a4eedd60d7040da70e658b3241`, zero native libs) was walked interactively on Apple Silicon macOS (ANGLE Metal + Skia Ganesh at 120 Hz) after eliminating `RGB_565` per-draw full-bitmap opacity scans (`Bitmap.opacityDirty`): rendered the Main Menu (`720×1280`), navigated `Single Player` → `Start` into the JezzBall grid (`Time Left: 1069`, `Lives: 2`, two bouncing balls), drew an orange divider wall via horizontal swipe advancing `% Cleared` (`0` → `1`) and `Lives` (`2` → `1`) into the `You are dead` `DrawerLayout` overlay, survived 45 s landscape (`640×360` / `1280×720`, `recreated=false`, `elapsed_ms=6`) ↔ portrait resizes, and exited cleanly (`rc=0`). | Partial evidence; full level progression, multiplayer mode, settings persistence, and audio remain unverified. |
| Bouncy (`io.github.ebraminio.bouncy` v0.0.1) | On 2026-12-06, unchanged Bouncy v0.0.1 (`io.github.ebraminio.bouncy_1.apk`, `versionCode 1`, SHA-256 `a509db2afda544f6da9620eb473319b0a034c6ffc8b6536e2a8a7bcc0f407f54`, zero native libs) was walked interactively on Apple Silicon macOS (ANGLE Metal + Skia Ganesh at 120 Hz) after adding `AudioTrack.MODE_STATIC` and legacy mono/stereo channel masks: rendered its `720×1280` canvas circle, moved and bounced across repeated pointer drags/flings without crashing, relaid out across landscape (`640×360` / `1280×720`, `recreated=false`, `elapsed_ms=2`) ↔ portrait (`360×640` / `720×1280`, `recreated=false`, `elapsed_ms=1`), and closed cleanly (`rc=0`) on Shiraz's SDK 28 Canvas path. | Partial evidence; Bouncy executed on Shiraz's SDK 28 Canvas path (Skia Ganesh GPU `RuntimeShader` `SkRuntimeEffect` is verified separately in `GpuCanvasSmoke` rather than an SDK >= 33 path in Bouncy); speaker audio timing remains unverified. |

## Current framework experiments

The [experiment index](experiments/README.md) links platform and per-app reports.
Results are updated as the reproduce–fix–retest loop progresses; open issues must
remain explicit. No unrelated private experiments are included in this list.

| App | Framework | Current observation |
| --- | --- | --- |
| [Obtainium](experiments/flutter/OBTAINIUM.md) | Flutter | Settings, text entry, back navigation, and theme persistence verified. Add retrieves GitHub releases, displays package choices and reaches details; the app entry survives restart. Adaptive icons render with a circular host mask. Saved-entry landscape/portrait resizing and back navigation now work after GL routing fixes. Manual JSON export works through the app-storage folder picker, including repeated export after restart. Importing its own export reports one app plus settings restored, and the saved entry remains visible. This overwrites existing data; clean-state restoration is unverified. Release-asset download still encounters an Android storage-path assumption; installation remains unverified. |
| [Joplin](experiments/react-native/JOPLIN.md) | React Native | Notes list, Add menu, note screen, title input, and title persistence across restart verified after line-height fixes. Editor toolbar and notice render; Shiraz's pure-Java WebView now adds interactive `contentEditable` editing, `Selection`/`Range`, `execCommand`, `MutationObserver`, timers, and DOM storage (`WebViewDomJsSmoke`), but body editing in Joplin's real CodeMirror 6 APK has not yet been retested (and WebView is not a full Blink/V8 browser engine). |
| [SEN-214 Calculator](experiments/react-native/SEN_214_CALCULATOR.md) | React Native / Expo | Fixed explicit OpenType font-feature rejection. Basic keypad evaluates `7 + 5` to `12`; scientific mode evaluates `sin(30)` to `0.5`. Fixed numeric-input rejection; the permutation dialog accepts editing and computes `5P2 = 20`. Short-window controls overlap, and result text can disappear after resize until changed. Complete scientific functionality and persistence remain unverified. |
| [2048](experiments/unity/2048.md) | Unity | Release has only 32-bit native code; rejected by this 64-bit runtime. |
| [Lucas Doggiehood](experiments/unity/LUCAS_DOGGIEHOOD.md) | Unity | Animated scene, house/Settings input, camera drag, multitouch zoom, quest acceptance, item collection, and reward persistence across restarts verified in successful runs. A native buffer-default fix restores actual portrait rendering and Settings input across repeated resizes; some portrait UI remains clipped. Headless tests require an explicit focus event. Intermittent startup stalls and lifecycle timeouts, audio, longer progression, and app-requested termination reporting remain open. |
| [Unciv](experiments/libgdx/UNCIV.md) | libGDX | Offline map, unit exploration, city founding, save/reload, portrait relayout, six-turn progression, Pottery research completion and Worker production verified. Fixed rejection of finite over-full-scale samples and MPEG files with overestimated frame counts; downloaded music and pause/resume produce PCM through a VM file sink. Speaker output and timing remain unverified. Rendering stability and longer campaigns remain under test. |
| [Abra-Ca Bubble](experiments/godot/ABRA_CA_BUBBLE.md) | Godot | On Apple Silicon macOS (`0.370.0`, `SHIRAZ_GUEST_LOADER=1`, pinned MoltenVK v1.4.2, default `seatbelt-app-sandbox`), unchanged `GGJ2025.apk` loads `libgodot_android.so` (95 ctors, `43,924` `tpidr_el0` sites) + `libc++_shared.so` (1 ctor) with `0` unresolved symbols across host/guest Vulkan, 154 typed GLES 2/3 exports, `AAsset_*`, 19 Bionic/`*_l` helpers, readable `CLOCK_MONOTONIC_RAW`, and Bionic 16 KiB RELRO boundary compat; initializes `Vulkan 1.2.357 - Forward Mobile` (`Apple M2 Pro`) + `SHIRAZ_OPENSL_OUTPUT` and passes an interactive walkthrough (splash, Main Menu, *New Game* cutscene, Level 1 puzzle drag/placement, Pause overlay, live `840×1440` ↔ `1280×720` resize, resume, clean exit `0`). Earlier Linux Digitalis testing reached its Vulkan requirements warning; speaker timing, full multi-level progression, persistence, and Linux Vulkan rendering remain open. |
| [SuperTux](experiments/sdl/SUPERTUX.md) | SDL | ARM64 release renders an animated startup screen and reaches the main menu through touch input after runtime fixes. Repaired bitmap and cursor APIs allow Start Game, the intro, touch-driven world-map navigation, level rendering, pause, and landscape/portrait resize. Mouse hover, preference reload, and menu-driven exit also work; the native release-check resolver crash is fixed. Keyboard and touchscreen movement/jumping, scrolling through successive platform sections, coin collection, and restoration of the selected world-map node are verified. Enemy death/restart and mouse-driven level/world exit also work. Fixed an ARM64 thread-scheduling abort and unpaced OpenSL callbacks; menu music, a gameplay sound effect, and their separate toggles now produce PCM through a VM file sink. Level completion, campaign persistence and speaker output remain unverified; portrait controls overlap. |
| [Tiny Crate](experiments/godot/TINY_CRATE.md) | Godot | ARM64/OpenGL ES release renders its animated menu after adding a missing framework theme. Keyboard navigation, jumping, first two levels and two-star progress after restart verified; crate pickup/release also works. Added EGL11 and fixed capability-probe display lifetime, current-surface preservation and stale-frame handling. Repeated resizing now renders with portrait letterboxing; on-screen touch selection works. Music-volume control produces verified PCM through a VM file sink. Full touch gameplay, physical audio, clean shutdown and later levels remain unverified. |
| [Mindustry](experiments/arc/MINDUSTRY.md) | Arc | Fixed missing GLES30 vertex-array operations; assets load and the main menu renders. Fixed Java framebuffer routing that left Campaign gray. Planet previews, Serpulo selection and Ground Zero’s tutorial world now render; touch dragging, landscape resizing and copper mining (`0/15` to `6/15`) work. Mechanical Drill research/construction and restoration after Save & Quit plus process restart are verified. Conveyor research, long-press construction and resource delivery into the core work; the 100-copper and 25-lead objectives complete, reaching turret construction. Portrait redraws but tutorial text clips; tutorial completion, combat and audio remain under test. |
| [Ember Quest](experiments/flutter/EMBER_QUEST.md) | Flutter / Flame | Impeller OpenGLES renders the scene and menu. Fixed CLI native font setup to restore labels, instructions and score. Initial keyboard-focus assignment restores left/right movement and jumping; Game Over and Play Again work. Direct landscape launch shows the full player and ground; portrait-to-landscape resize clips the player. Collection, progression, persistence and audio remain unverified. |

## 2048 by tpcstld — separate app retest

The Play listing supplied for this test identifies `com.tpcstld.twozerogame`,
not the Unity app `com.starsep.game2048` above. These are separate applications.
The tested artifact is the unchanged upstream [GitHub 1.3.3 release](https://github.com/tpcstld/2048/releases/tag/1.3.3),
`133-release.apk`, SHA-256
`caed84eb0556cb5745da3cfaab8587244fc0122b49fe3df80d0caea3908f1f39`.
It has no native libraries. This is not a newly downloaded Google Play build.

On 2026-11-07, a bounded x86-64 standalone ART run with software SDL presentation,
390×720 dimensions, isolated app storage and no network reached `MainActivity`
and `MainView.createBitmapCells`. The first run rejected the tile's root
`android:padding` attribute. Android's GradientDrawable reads padding from its
`<padding>` child; this misplaced root attribute is ignored. Shiraz now accepts
it without applying padding and retains the child-padding behavior.

Retesting the unchanged APK rendered the real game board. After dismissing a
Google Play Services warning, pointer swipes moved the tiles. A subsequent swipe
merged two 2 tiles into a 4 tile, with score and high score increasing to 4.
Resizing to 720×390 recreated the activity, preserved the board and rendered the
landscape layout. A clean window close and restart back to 390×720 restored the
same board, score and high score. The Play Services warning recurs on recreation;
it can be dismissed to continue offline play. The Undo control also restored the
previous board and score while retaining the high score.

These are bounded gameplay observations, not complete app certification. On
2026-11-24 and 2026-12-01, `2048` v1.3.3 was measured on Apple Silicon macOS
on the Metal/`skia-ganesh` path via `scripts/benchmark_startup.py`: first-frame
medians of `3,505.3 ms` cold, `2,181.64 ms` warm, and `413.87 ms` (`min=380.63 ms`,
standby boot `1,535.0 ms`) via wired `WarmArtPool` (`0/6` failures). On
2026-12-06 (Wave 7, after enabling `darwin-arm64` `mterp`), Metal/`skia-ganesh`
first-frame medians measured `2,560.15 ms` cold (`min=1,451.54 ms`), `1,119.99 ms`
warm (`min=1,112.75 ms`), and `406.46 ms` (`min=392.78 ms`, standby boot `1,738.56 ms`)
via `WarmArtPool` (`0/6` failures).
Long games, reaching 2048, Play services features and the current Play Store
build remain unverified. The separate starsep Unity variant was removed from
the web catalog at the user's request; its older experiment report remains
historical.

## Subway Surfers 3.71.0 — ARM64 split, partial offline startup

The supplied `com.kiloo.subwaysurf` APKM (version code 97327) contains a base APK
and ARM64/ARM32 native splits. The unchanged base SHA-256 is
`b1a6f7a677d5e9687bb271c0efb32ac6e627d181ff854a5ec010fbb482c2c30b`;
the ARM64 split is
`f7ad8a95181332f5b116de628a4991e67603f407f587fce405e5a33f6bba15a2`.
The x86_64 development runtime loaded its 19 ARM64 libraries through the optional
pinned Digitalis bridge. This is not an AppImage compatibility result.

Startup exposed incomplete/stale proxy deployment, current-thread attribute and
signal/exit gaps, a missing NDK media bridge, missing debugger/orientation APIs,
package-query flags, and local Messenger parcel support. The corresponding
changes were exercised with the real APK and dedicated regression fixtures.
The media bridge forwards the existing host subset and explicitly rejects
unsupported calls; it does not provide every Android codec API.

In an isolated Linux network namespace, the game rendered its loading screen,
age confirmation, optional ad-personalization choice, title screen and 3D run.
A synthetic local adult test profile was used and ad personalization declined.
Normal input actions exercised lane movement, a roll animation, and pause/resume.
Resizing from 390×720 to 720×390 changed the rendered camera viewport. The initial
profile choices persisted across restart. No APK patch, Google account, purchase,
or online session was used. Both input APKs remain unchanged.

**Remaining blocker:** forward progress stalls around score 43–44 at the first
barrier. Full gameplay, jump progression, sound, rewards, and online features are
not verified. The stall also occurred using Digitalis's lite translation tier.
A separate read-only timing diagnostic reported time scale 1, approximately
0.016-second frame deltas and focused state; this does not identify the stall's
cause. Optional virtual mouse-to-touch input did not resolve it. Do not interpret
the rendered game screen as full compatibility.

## Telegram 13.2.1 — macOS ARM64, partial compatibility

Recorded on 2026-11-08 using the unchanged `org.telegram.messenger.web` APK,
version 13.2.1 (72919), SHA-256
`2b73067f429a5cc20cf060e84c9296a18a04b77f1aa02739fa6457c6b5a508d2`.
The environment was an Apple Silicon macOS host with standalone ARM64 ART, SDL
presentation and the experimental guest ELF/JNI loader. This is a development
checkout result on `feat/macos` (source baseline `be412cb`, VERSION 0.338.0,
with additional uncommitted compatibility changes), not a released build or
a Linux/AppImage acceptance result.

### Observed in the actual APK

- The Telegram native library initializes, runs all 18 expected constructors and
  completes `JNI_OnLoad`. This is native initialization evidence, not a claim
  that every native API or syscall is implemented.
- The welcome screen, login form, country picker, country search/selection and
  text input were exercised through normal app input. Portrait/landscape
  resizing and a restart were exercised; saved authenticated login was not.
- A user-controlled login reached successful `auth.sendCode` and authentication
  response callbacks. Phone numbers, codes and passwords stayed in the app.
  No account details, private screenshots or session data are published here.
- A missing `CLOCK_BOOTTIME` mapping was reproduced in a guest regression and
  repaired. Telegram uses this clock for network timing. Initial MTProto
  handshake probes also passed on both the host and the guest socket bridge;
  neither result alone establishes full messaging compatibility.
- Authentication was followed by a missing `MediaRouter` crash during media
  initialization. The local default-audio route API was added, its component
  tests pass, and the actual APK's media initializer passes a pre-login check.
  The signed-in chat screen has not yet been verified after this repair.

### Component results and remaining limits

OpenJDK and ART component tests cover PCM playback, WAV/AAC decoding, AAC
encoding, synthetic MPEG-4 output, playback timestamps, JPEG encoding/rotation,
local audio-route metadata and capture-consent rejection. These use synthetic
media or bounded bridge tests; they are not microphone/camera acceptance inside
Telegram. Audio-only recording APIs exist, while video recording and remote/cast
routing remain unsupported. Physical microphone/camera capture, voice messages,
calls and video calls remain unverified.

App storage is persistent per package, separate from per-APK build/run artifacts.
Synthetic preferences survive separate OpenJDK and ART processes, including
queued writes drained at clean shutdown. Telegram returning to its login screen
after the crash does not prove app data was erased: the crash occurred in a
login-success cleanup path that can run before the current user is saved.
**Telegram login persistence across restart remains unverified.**

Still required: reach the signed-in chat UI, verify saved login after a clean
restart, exercise messaging with an authorized test destination, and validate
actual microphone/camera use and calls. Earlier intro-animation gaps and
short-landscape keypad clipping also remain open. Public results must be updated
after those flows are observed; successful server authentication or component
tests must not be relabeled as full Telegram support.

## Android coverage tracker — measurement boundaries

The website's Android coverage table separates maintained subsystem notes from
class inventory and behavioral assertions. Its API 35 class inventory records
4,445 of 4,445 matching `android.*` class names against the pinned Android
15 / API 35 SDK, excluding resource classes. This is a class-name inventory,
not a percentage of Android behavior that works. The runtime advertises API 27;
that declaration does not establish certification at either API level.

The recorded development probe catalog defines 239 assertions. On 2026-12-06
(Wave 7, commit `7565cacc` / runtime `0.372.0`), the full 239-case `api-probe`
suite was executed live on Apple Silicon macOS under `darwin-arm64` `mterp`,
default Seatbelt isolation (including `(allow device-camera)`), and
`SHIRAZ_GUEST_LOADER=1` (`RUN ALL` interaction), recording **220 PASS**,
**19 SKIPPED** (`17` interactive manual assertions not batch-driven plus `2`
absent Darwin hardware probes: `hardware.sensors`, `hardware.vibrator`), **0 FAIL**,
**0 UNSUPPORTED**, **0 TIMEOUT**, and **0 NOT_RUN** across all 15 categories
(with `CameraManager` host camera enumeration via `NativeCapture.cameraCount()`
turning `hardware.camera_inventory` to **PASS**, guest Linux `FUTEX_WAKE_OP`,
and Wave 6's host-backed `EGL14`, `GLES20.glIsEnabled`/`glGetBufferParameteriv`,
`HostServerSocket`, `ApplicationTrustManager` cause propagation, Darwin
`Security.framework` RSA keygen, guest `ASharedMemory_*`/`AHardwareBuffer_*`,
Seatbelt `LocalSocket`, and `SeekBar` fixes). Sum of probe durations under
`mterp` measured `6.30 s` (`6,296 ms`; wall-clock `102.95 s` including
`ProbeActivity` polling). The website retains explicit `PASS`, `FAIL`,
`UNSUPPORTED`, `SKIPPED`, `TIMEOUT`, and `NOT_RUN` counts from each
fingerprint-verified export without collapsing them into a single platform
percentage.

Framework/API work should update the maintained support notes and regenerate
inventories using the workflow in `landing/README.md`. App-flow results stay in
the app directory and their reports. Physical capture, account persistence and
complete messaging/calling require their own real-app acceptance evidence.
