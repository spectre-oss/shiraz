<script>
  // SPDX-License-Identifier: GPL-3.0-only
  // Shiraz beside the seven projects closest to it. Every competitor value was
  // verified directly against cloned source trees on 19 December 2026 (build
  // files, source code, patches, CI workflows, manifests, and committed test
  // artifacts — not READMEs alone); none was compiled or run. Shiraz values
  // come from v0.372.1 (eabab5cf, 6 December 2026), docs/competitor_comparison.md,
  // docs/cross_platform.md, docs/macos_final_goal.md, docs/windows_final_goal.md
  // and docs/tested.md.
  import { resolve } from '$app/paths';
  import Footer from '#lib/Footer.svelte';
  import SiteNav from '#lib/SiteNav.svelte';
  import hostPlatforms from '#lib/host-platforms.json';
  import { ROBOTS_INDEX, compareFaqs, compareJsonLd, serializeJsonLd } from '#lib/seo.js';
  import '../../styles.css';

  const home = resolve('/').replace(/\/$/, '') + '/';
  const macHost = hostPlatforms.platforms.find(p => p.id === 'macos') ?? hostPlatforms.platforms[1];
  const macTotal = macHost.progress.verified + macHost.progress.partial + macHost.progress.open;
  const winHost = hostPlatforms.platforms.find(p => p.id === 'windows') ?? hostPlatforms.platforms[2];
  const winTotal = winHost.progress.verified + winHost.progress.partial + winHost.progress.open;

  const families = [
    {
      id: 'app',
      name: 'Translation layers',
      line: 'Run the app on a rebuilt framework',
      footprint: 'App only · no OS image · no boot',
      text: 'Only the app runs. Its code executes on ART or a JVM, and a reimplemented framework maps Android™ APIs to the host. The lightest approach; every missing API has to be built.',
      who: 'Shiraz, ATL, ACL, a4l, Mac.apk'
    },
    {
      id: 'user',
      name: 'Rootless userspace',
      line: 'Android’s own pieces as host processes',
      footprint: 'Android userspace + emulated binder',
      text: 'Android’s libraries and services run as ordinary host processes, with binder emulated in userspace. More of real Android, without root or a kernel module.',
      who: 'apklayer, Innkeeper'
    },
    {
      id: 'os',
      name: 'Containers and VMs',
      line: 'Boot Android beside the desktop',
      footprint: 'Full OS image · container/VM boot',
      text: 'A full Android™ system runs in a container or virtual machine. High compatibility because it is real Android, but it has to boot and usually needs binder and root.',
      who: 'Waydroid, Lepton, Droidloom, emulators'
    }
  ];

  // rating: 'good' | 'warn' | 'bad' | undefined (no judgement)
  const rows = [
    ['host', 'Host OSes'],
    ['code', 'App code'],
    ['framework', 'Framework'],
    ['native', 'Native code'],
    ['arm', 'ARM on x86-64'],
    ['graphics', 'Graphics'],
    ['window', 'Window'],
    ['binder', 'Binder'],
    ['webview', 'WebView'],
    ['isolation', 'App isolation'],
    ['dist', 'Distribution'],
    ['license', 'License'],
    ['repo', 'Repository'],
    ['apps', 'Reported apps']
  ];

  // Nine comparable architectural capabilities for the visual heatmap and hero pillars.
  const matrixDims = [
    ['host', 'Multi-OS host'],
    ['binder', 'No binder / root'],
    ['window', 'Desktop freedom'],
    ['graphics', 'GPU & graphics'],
    ['webview', 'WebView'],
    ['isolation', 'App sandboxing'],
    ['arm', 'ARM translation'],
    ['dist', 'Per-app packaging'],
    ['apps', 'Verified real apps']
  ];

  const projects = [
    {
      id: 'shiraz',
      name: 'Shiraz',
      family: 'app',
      url: 'https://github.com/spectre-oss/shiraz',
      tagline: 'This project',
      stack: [
        { stage: 'App code', title: 'Standalone ART', detail: 'mterp + warm standby on Linux & macOS; MAP_JIT/remap' },
        { stage: 'Framework', title: '4,445 API 35 classes', detail: '49/49 packages in Java + JNI (bounded behavior)' },
        { stage: 'Native ABI', title: '15 NDK libs · 887 syms', detail: 'Host ELF, CLI Digitalis, macOS guest loader, Win32 NativeBridge v3' },
        { stage: 'Graphics', title: 'GLES · Metal · Vulkan', detail: 'Zero-copy GBM/IOSurface, live MoltenVK 1.4.2 Metal Vulkan' },
        { stage: 'Window', title: 'SDL2 on 3 OSes', detail: 'Linux, macOS Cocoa & Windows Win32 — no GTK' }
      ],
      scores: { host: 'good', binder: 'good', window: 'good', graphics: 'warn', webview: 'warn', isolation: 'good', arm: 'warn', dist: 'good', apps: 'warn' },
      host: [
        `Three native desktop OSes: Linux x86-64 & ARM64 (primary), Apple Silicon macOS (${macHost.progress.verified}/${macTotal} goal items verified, ${macHost.progress.partial} partial, ${macHost.progress.open} open), and Windows x64 & ARM64 (${winHost.progress.verified}/${winTotal} CI-verified, ${winHost.progress.partial} partial, ${winHost.progress.open} open).`,
        'good'
      ],
      code: ['Standalone ART with ARM64 assembly mterp on Apple Silicon (0x10000000000 heap-ref decompression), WarmArtPool standby daemon wired on both Linux and macOS (2.76× warm / 6.30× cold faster standby launch on 2048), AOT/page-cache pre-warming on Linux, and verified Darwin MAP_JIT, mach_vm_remap & ARM64 fault-handler primitives (libart-compiler.so JIT/AOT open on Darwin).'],
      framework: ['All 4,445 Android™ API 35 class surfaces across 49 packages in Java + C++ JNI (bounded subsystem behavior), plus attributed AOSP code.'],
      native: [
        'All 15 tracked API 35 NDK libraries (887/887 audited symbols) built for Linux and macOS ARM64; ALSA/PipeWire AAudio on Linux; opt-in macOS guest ELF/Bionic loader (FUTEX_WAKE_OP, memfd_create, synthetic /proc/*, GDB/LLDB __jit_debug_register_code, guest ASharedMemory_*/AHardwareBuffer_* exports, all 15 guest NDK providers including libaaudio.so, libmediandk.so, libGLESv1_CM.so & pinned MoltenVK v1.4.2 libvulkan.so) boots OsmAnd+, F-Droid v2.0.2, Math, Abra-Ca Bubble & Telegram (220 PASS / 19 SKIPPED / 0 FAIL across 239 API probe cases on 7565cacc, including hardware.camera_inventory); CoreAudio/AudioToolbox/VideoToolbox/libvpx VP8/CoreLocation/Metal + synchronized MediaPlayer A/V & Mach-O __DATA,__interpose shims on macOS; CI-verified Win32 WASAPI (AAudio & OpenSL ES), Media Foundation (decode + IMFSourceReader capture), DirectWrite, DXGI & Win32 ART NativeBridge v3 / guest ELF SysV↔Win64 thunks on Windows.'
      ],
      arm: ['Digitalis ARM64-on-x86_64 bridge is CLI-only today (CLI runs and CLI --digitalis AppImage/Flatpak builds); native ARM64 on Apple Silicon and Linux ARM64. No 32-bit ARM. Published browser bases do not ship Digitalis yet.', 'warn'],
      graphics: [
        'EGL/GLES + host-backed EGL14 + GLES20 (glIsEnabled/glGetBufferParameteriv) + Skia Ganesh + bundled libvulkan.so/.dll (VK_KHR_android_surface swapchain, AHB, and real-ICD PackageManager probe); zero-copy GBM/DMA-BUF swapchain & vsync choreographer on Linux; zero-copy IOSurface swapchain, MTLSharedEvent fences, 120 Hz CVDisplayLink vsync & pinned MoltenVK v1.4.2 live Metal Vulkan 1.4.357 on Apple M2 Pro (host/guest thunks, Java PackageManager level=1, and interactive Godot 4.3 Abra-Ca Bubble gameplay) on macOS; DXGI shared buffers, DwmFlush & Per-Monitor V2 DPI/ANGLE-D3D11 wiring on Windows. End-to-end Linux Vulkan games remain unverified.',
        'warn'
      ],
      window: ['SDL2 across Linux (Wayland & X11), macOS Cocoa (Retina, Cmd shortcuts, live resize, GameController/CoreHaptics/ForceFeedback) and Windows Win32 (Per-Monitor V2 DPI, IME, clipboard, Precision Touchpad), with full gamepads, View.requestPointerCapture(), controller rumble, and 45 named MotionEvent axes (48-slot array). Any desktop, no GTK.', 'good'],
      binder: ['None needed — no kernel binder module or root container.', 'good'],
      webview: ['Embedded pure-Java HTML5 DOM, CSS selectors, interactive contentEditable editing, Selection/Range, execCommand, MutationObserver, timers, DOM storage, step-budgeted JS evaluator & @JavascriptInterface bridge (5,815 LOC); not a full Blink/V8 layout engine yet.', 'warn'],
      isolation: [
        'On by default across CLI, desktop launchers, macOS Launcher, daemon, and Linux AppImages (--no-sandbox opt-out, --no-network/--no-internet): Linux Landlock LSM + PR_SET_NO_NEW_PRIVS + optional seccomp-BPF (no PID/network/mount/user namespaces yet — unlike ACL’s namespace split — and /tmp, /dev/shm & XDG_RUNTIME_DIR stay RW), macOS Seatbelt SBPL + App Sandbox entitlements, Windows Job Object + Restricted Token, plus Flatpak bubblewrap bundles.',
        'good'
      ],
      dist: ['Browser Go/WASM builder emits per-app Linux AppImages, sandboxed Flatpak (.flatpak) bundles & verified macOS .app sidecar zips (Digitalis ARM64 bundling is CLI-only until published browser bases ship it); CLI builds Developer ID signed/notarizable macOS .app, Windows portable/MSIX bundles & .deb (amd64); shiraz install-desktop on all 3 OSes; WebRTC browser streaming; unkernel in-browser aarch64 runner (shiraz.foo/run/).', 'good'],
      license: ['GPL-3.0-only.'],
      repo: [`spectre-oss/shiraz, version ${__SHIRAZ_VERSION__} (6 Dec 2026).`],
      apps: [
        '22 recorded apps across 8 engines (all Partial; 0 full/certified): live Apple Silicon walkthroughs of OsmAnd+ (vector maps, offline search, turn-by-turn routing/navigation, 468 MB HTTPS downloads, resize, zoom persistence), F-Droid v2.0.2 (Material 3 Compose + two-pane landscape), Abra-Ca Bubble (Godot 4.3 MoltenVK gameplay walkthrough), Math (ARM64 native), Editor, Crossword, SolitaireCG (restart persistence), 2048 (406 ms warm standby), Dodge, Patolli, BobBall, Bouncy, Telegram 13.2.1 auth, plus Obtainium, Joplin, Unciv, Mindustry, SuperTux, Tiny Crate, Ember Quest & more, with open limits documented.',
        'warn'
      ]
    },
    {
      id: 'atl',
      name: 'ATL',
      family: 'app',
      url: 'https://gitlab.com/android_translation_layer/android_translation_layer',
      tagline: 'Android™ Translation Layer',
      stack: [
        { stage: 'App code', title: 'Standalone ART', detail: 'AOT + JIT; fresh process per launch' },
        { stage: 'Framework', title: 'GTK4 + 418 AOSP files', detail: 'GTK widgets, Preference, gstub/ghax, UnifiedPush' },
        { stage: 'Native ABI', title: 'bionic_translation', detail: 'Linker bridge + WebKitGTK 6 opt-in' },
        { stage: 'Graphics', title: 'GLES · Vulkan · XR', detail: 'GTK4 offload + VA-API DRM_PRIME decode' },
        { stage: 'Window', title: 'GTK4 + Wayland OSK', detail: 'Linux desktop & phone distros' }
      ],
      scores: { host: 'warn', binder: 'good', window: 'warn', graphics: 'warn', webview: 'warn', isolation: 'bad', arm: 'bad', dist: 'good', apps: 'warn' },
      host: ['Linux only (glibc & musl): x86_64, i386, aarch64 & arm (SystemProperties maps x86_64/aarch64), including Linux on Apple Silicon (not macOS). No macOS or Windows.', 'warn'],
      code: ['Standalone ART (art-standalone), default AOT (~/.cache/art/) + JIT (-X overrides). Fresh process per launch; no Zygote or pre-warm.'],
      framework: ['Hybrid: GTK4 widgets (19 .c files) + 418 AOSP-derived Java files (incl. LinearLayout & android.preference.* added Nov 2026) + wolfSSL Conscrypt. gstub.jar/ghax.jar GMS stubs; KDE UnifiedPush; MPRIS, libsecret, speech-dispatcher & D-Bus Intents.'],
      native: ['bionic_translation + libandroid.so.0 (asset, bitmap, config, egl, input, looper, native_window+VK+XR); media.c and sensor.c are pure stubs. No in-tree OpenSL ES.'],
      arm: ['Native-arch only; unchecked dlopen("libnativebridge.so") hook in NativeActivity.c. No bundled translator.', 'bad'],
      graphics: ['EGL/GLES via triple-buffered ATLSurface → GdkGLTextureBuilder (or ATL_DIRECT_EGL subsurface hole-punch); also Vulkan (requires ATL_DIRECT_EGL), OpenXR meta-layer (Quest Beat Saber), and VA-API AV_PIX_FMT_DRM_PRIME DMA-BUF zero-copy video decode in MediaCodec.c. No Skia (GTK4 GSK 2D).', 'warn'],
      window: ['GTK4 ≥ 4.14 (Wayland & X11) with AOSP-like touch propagation refactor (Dec 2026) and Wayland InputMethodService OSK (zwp_virtual_keyboard_v1, gtk4-layer-shell). No rotation (getRotation()=0), no gamepads, no pointer capture.', 'warn'],
      binder: ['None needed.', 'good'],
      webview: ['WebKitGTK 6.0 (android_webkit_WebView.c), disabled by default and opt-in via ATL_UGLY_ENABLE_WEBVIEW=1; supports android-asset:// scheme.', 'warn'],
      isolation: ['None (per-app data dir + ATL_UGLY_ENABLE_* env gates for WebView/mic/location); bubblewrap is only a TODO comment.', 'bad'],
      dist: ['Source Meson build; --install uses DynamicLauncher portal for .desktop + D-Bus service. Alpine Edge, postmarketOS, Nix, AUR & Flatpak packaging live downstream (no Flatpak/AppImage/GUI in repo).', 'good'],
      license: ['GPL-3.0 (+ AOSP Apache-2.0 files).'],
      repo: ['GitLab (2db8158, 12 Dec 2026), since January 2021, 344 stars.'],
      apps: ['No in-repo matrix. README screenshots show Angry Birds, Worms 2, Gravity Defied & Quest Beat Saber; Dec 2026 commits prove active fixes on NewPipe, WhatsApp 2.26.43.72, Oeffi & Vector Pinball.', 'warn']
    },
    {
      id: 'acl',
      name: 'ACL',
      family: 'app',
      url: 'https://github.com/reveny/Android-Compatibility-Layer',
      tagline: 'Android Compatibility Layer',
      stack: [
        { stage: 'App code', title: 'AOSP master-art', detail: 'x86-64 Linux host libart.so (JIT/no AOT)' },
        { stage: 'Framework', title: 'API 34 Java + C++', detail: '310k LOC + CPU Rasterizer (no Skia)' },
        { stage: 'Native ABI', title: 'LLVM 20 AOT / LLJIT', detail: '64 MiB AOT cap + 4-worker hot-region JIT' },
        { stage: 'Graphics', title: 'Vulkan & GLES', detail: 'DMA-BUF + sync FD (CPU fence poll)' },
        { stage: 'Window', title: 'WindowHost split', detail: 'Unsandboxed Wayland parent + libdecor' }
      ],
      scores: { host: 'warn', binder: 'good', window: 'warn', graphics: 'good', webview: 'bad', isolation: 'good', arm: 'good', dist: 'warn', apps: 'bad' },
      host: ['x86-64 Linux with Wayland only (seccomp kills non-x86_64). Headless stub option.', 'warn'],
      code: ['AOSP master-art host libart.so (-Xnoimage-dex2oat, -Xusejit:true default). No Zygote, no pre-warm, no dex2oat AOT.'],
      framework: ['Reimplemented API 34 Java (310k LOC, 38 pkgs) + C++ JNI + AOSP androidfw/ICU 68/Roboto + FreeType, HarfBuzz, SQLite & PipeWire. No Skia/HWUI (custom CPU Rasterizer); no GMS / UnifiedPush.'],
      native: ['20 proxy sonames; GuestLibc 658 entries (34 stubs). MediaCodec, Camera, OpenSL ES, Sensors, Clipboard & Notifications are stubs or in-memory; no mediandk/camera2ndk/nn.'],
      arm: ['Custom ARM64→IR→LLVM 20 ORC LLJIT (hard-fails below LLVM 20). --aot is default with a 64 MiB pretranslation budget; --jit is tier-0 interpreter + 4-worker parallel hot-region LLJIT (4,096-slot TLS cache). No ARM32.', 'good'],
      graphics: ['Direct host Vulkan (HostedSwapchain) & GLES (394 entries, libgbm) with DMA-BUF + sync FD export (memfd/CPU fallback; WindowHost polls fence on CPU, no drm-syncobj). No Skia/HWUI (custom CPU Rasterizer).', 'good'],
      window: ['Wayland only via unsandboxed WindowHost parent (ControlChannel v2, libdecor native frames, DMA-BUF/GBM/Vulkan shared buffers). No rotation, gamepads, pointer capture, IME, or multi-window.', 'warn'],
      binder: ['None.', 'good'],
      webview: ['Missing / stub (createWebView() returns null; network URLs fail ERROR_INTERNET_DISCONNECTED).', 'bad'],
      isolation: ['Strongest Linux isolation (default-on, fails open if unavailable): user, mount (pivot_root), PID, IPC, UTS, cgroup & network namespaces + 44-syscall seccomp denylist + Landlock ABI 1–3 + post-translation execve lockout + unsandboxed WindowHost. Mounts /dev/nvidia* directly.', 'good'],
      dist: ['CMake dist/bundle → acl-0.1.0-linux-x86_64.tar.gz. CLI only; no GUI, .desktop, Flatpak, AppImage, or distro packages.', 'warn'],
      license: ['MIT.'],
      repo: ['GitHub (989ed8f, 21 Nov 2026), since October 2026, 68 stars.'],
      apps: ['Zero named real-world apps verified. Synthetic app-debug.apk fixture + 44 shell gate scripts + 69 CTest entries.', 'bad']
    },
    {
      id: 'a4l',
      name: 'a4l',
      family: 'app',
      url: 'https://github.com/android-4-linux/a4l',
      tagline: 'android-4-linux',
      stack: [
        { stage: 'App code', title: 'Real AOSP 13 ART', detail: 'Native glibc x86-64 & ARM64 + AOT tool' },
        { stage: 'Framework', title: 'AOSP API 33 + C++23', detail: 'Clean-room core, ModemManager, BlueZ' },
        { stage: 'Native ABI', title: 'Bionic in glibc', detail: '%fs/TP swap; zero binary translation' },
        { stage: 'Graphics', title: 'Skia Vulkan / GLES', detail: 'm150 + 60 fps Mali-T860 + Chromium WV' },
        { stage: 'Window', title: 'Wayland / ivi-shell', detail: 'Desktop, PinePhone Pro & car kiosks' }
      ],
      scores: { host: 'warn', binder: 'good', window: 'warn', graphics: 'good', webview: 'good', isolation: 'bad', arm: 'bad', dist: 'bad', apps: 'warn' },
      host: ['Linux only (Wayland/KMS): x86_64 & aarch64 (Pi 4/5, SA8155P, PinePhone Pro) with full native glibc ARM64 host ART (no longer Java-only) + tools/compile-app.sh ARM64 AOT. Automotive ivi-shell & agl_shell.', 'warn'],
      code: ['Real AOSP android-13.0.0_r84 host ART (linux_glibc on both x86_64 & arm64); legacy bionic split-ART; --vm=jvm fallback. ARM64 AOT tool (tools/compile-app.sh). No Zygote.'],
      framework: ['Clean-room C++23 core + build-time extracted AOSP API 33 Java + 146-file Java shims. ModemManager D-Bus (SMS/calls), GeoClue2/gpsd, BlueZ, libcamera, MPRIS, libsecret, Avahi, UPower & car VHAL. User-supplied GMS works per README (no bundle).'],
      native: ['In-process bionic-in-glibc (%fs/TP swap, 6,412 LOC). 22 files in src/ndk/bionic/ (libandroid, EGL/GLES, aaudio, opensles, mediandk, jnigraphics, libsync, webview_plat_support). No binder_ndk/camera2ndk.'],
      arm: ['None — native x86_64 or native arm64 only (zero binary translation, explicitly out of scope).', 'bad'],
      graphics: ['Skia Ganesh (m150) Vulkan → DMA-BUF zero-copy + Skia GLES fallback (gpu_gl.cpp, 60 fps on PinePhone Pro Mali-T860!) + direct Mesa GL (EGL_PRESENT_OPAQUE_EXT) + KMS atomic scanout & plane_stats.h. Note: acl_libvulkan.c is a stub unless ACL_WEBVIEW_VULKAN.', 'good'],
      window: ['Wayland xdg-toplevel, ivi-shell (auto), agl_shell & fullscreen-shell. wp_fractional_scale_v1, wp_presentation & zwp_text_input_v3 IME. No gamepads or pointer capture; clipboard outbound-only.', 'warn'],
      binder: ['None.', 'good'],
      webview: ['Real Chromium WebView Vulkan draw functor (AwDrawFn v3 + present feedback). Requires Vulkan (no GLES fallback yet).', 'good'],
      isolation: ['Unsandboxed by default. Opt-in --split uses bwrap (user/mount/PID/IPC/net) + binary-search seccomp allowlist (unreviewed) + fuzzed broker validation; no Landlock. APK v2/v3/v3.1 signature verifier (--verify=require).', 'bad'],
      dist: ['Source-only Meson build + tools/stage-runtime.sh (.tar.zst) + tools/compile-app.sh + .desktop helper. No binaries, Flatpak, AppImage, distro packages, or GUI.', 'bad'],
      license: ['Apache-2.0, with REUSE 3.3 clean-room policy & DCO.'],
      repo: ['GitHub (ea36bfd, 18 Dec 2026), since November 2026, 2 stars.'],
      apps: ['17 of 18 F-Droid apps reach headless layout (no pixel check); 20 apps drew first screen on PinePhone Pro (18 Dec 2026). README claims Maps, YouTube, Sonos, Spotify, WhatsApp, Telegram, Teams, Waze, Zwift, SuperTuxKart & Gems of War. 184–190 unit/integ tests (no ART in CI).', 'warn']
    },
    {
      id: 'macapk',
      name: 'Mac.apk',
      family: 'app',
      url: 'https://github.com/kksimp/Mac.apk',
      tagline: 'Apple Silicon Macs',
      stack: [
        { stage: 'App code', title: 'dex2jvm + OpenJDK 21', detail: 'Warm ConvertServer daemon (~55 MB jlink)' },
        { stage: 'Framework', title: 'API 36 + real GMS', detail: 'Wire-protocol GMS, Firebase & Play APKs' },
        { stage: 'Native ABI', title: 'ARM64 + arm32rc', detail: '70k-line bionic shim; zero-LLVM ARM32 AOT' },
        { stage: 'Graphics', title: 'ANGLE + MoltenVK', detail: 'Metal; CPU Canvas/AGSL readback caveats' },
        { stage: 'Window', title: 'AppKit + WKWebView', detail: 'Signed DMG, Touch ID, ScreenCaptureKit' }
      ],
      scores: { host: 'warn', binder: 'good', window: 'good', graphics: 'good', webview: 'good', isolation: 'bad', arm: 'good', dist: 'good', apps: 'good' },
      host: ['macOS 26.4+ (Tahoe), Apple Silicon (arm64) only; macOS 27 TPRO/dyld handled. No Intel, Linux, or Windows.', 'warn'],
      code: ['dex2jvm (8d96750) converts DEX to JVM bytecode via shared warm ConvertServer daemon; runs on stripped OpenJDK 21 (~55 MB). JDK 25 -XX:AOTCache off by default.'],
      framework: ['Custom API 36 Java (610k LOC) + 211 GMS, 122 Firebase & 61 Play classes. Real wire-protocol GMS (Checkin, OAuth, MCS/FCM, CoreLocation) + runs real GMS & Play Store APKs.'],
      native: ['70k-line bionic_shim.cpp + ARM64 ELF64 (custom-x18-abi-toggle + Capstone x18 rewriter) + zero-LLVM arm32rc static ARM32→AArch64 Mach-O recompiler. Silent stubs: libcamera2ndk.so unimplemented, NotificationManager.notify() no-op, requestPointerCapture() returns false.', 'good'],
      arm: ['Native ARM64 on Apple Silicon; zero-LLVM arm32rc statically recompiles ARM32 to AArch64 Mach-O dylibs.', 'good'],
      graphics: ['GLES via ANGLE Metal & Vulkan via MoltenVK on Metal. Caveats: Java2D Canvas overlay uses CPU IOSurfaceLock premultiply (not zero-copy) and Skiko m150 AGSL reads back synchronously.', 'good'],
      window: ['Native AppKit NSWindow/MTKView, Dock icon, chevron.backward button, orientation resize, ScreenCaptureKit PiP camera (screen_camera.mm), Touch ID, Unreal click-as-finger fix (#119) & GameController gamepads. No pointer capture (stub), no IME.', 'good'],
      binder: ['Cross-process Binder over Mach ports (binder_mach.cpp).', 'good'],
      webview: ['Real system WKWebView (webview_bridge.mm, 3.4k LOC) with macapk-asset://, sync JS bridge & CookieManager. Caveat: sibling NSView z-index 1.5 layering.', 'good'],
      isolation: ['None — no App Sandbox, no Seatbelt. Single 8-key hardened-runtime entitlements plist (disable-library-validation, allow-jit, custom-x18-abi-toggle); per-app .app stubs unsigned.', 'bad'],
      dist: ['Signed, notarized & stapled DMG; SwiftUI Mac.apk.app manager; per-app .app stubs; custom GitHub Releases updater.', 'good'],
      license: ['AGPL-3.0 + commercial dual-license (Voltare) & CLA.'],
      repo: ['GitHub (v1.0.2404 / 86d4005, 6 Dec 2026; private dev repo Mac.apk-private), since May 2026, ~4,400 stars.'],
      apps: ['COMPATIBILITY.md (v1.0.2404, 25 Nov 2026): 79 unique apps — 57 work, 14 partly, 7 fail, 1 untested (94 rows w/ versions; badge mistakenly says 78). Includes Minecraft, Subway Surfers & real GMS. Private test corpus.', 'good']
    },
    {
      id: 'apklayer',
      name: 'apklayer',
      family: 'user',
      url: 'https://github.com/erfanoabdi/apklayer',
      tagline: 'Real Android userspace',
      stack: [
        { stage: 'App code', title: 'dex2jvm + OpenJDK 25', detail: 'Spare warm JVM + RAM-aware heap tuning' },
        { stage: 'Framework', title: 'android-all-16 + GMS', detail: 'Robolectric 4.17, microG & opt. LiteGapps' },
        { stage: 'Native ABI', title: 'ARM64 + ARM32 JIT', detail: 'Berberis (3 tiers) + Dynarmic + x86-64-v3' },
        { stage: 'Graphics', title: 'SF + HWUI + Upscalers', detail: 'FSR1, SGSR1, neural, CMAA2 & ZeroFG' },
        { stage: 'Window', title: 'Wayland + Slint GUI', detail: '7 Linux package formats; opt-in sandbox' }
      ],
      scores: { host: 'warn', binder: 'warn', window: 'warn', graphics: 'warn', webview: 'good', isolation: 'bad', arm: 'good', dist: 'good', apps: 'good' },
      host: ['Linux only (glibc ≥ 2.30): ARM64 & tested x86_64 (dual baseline + x86-64-v3 launch dispatch!). Desktop + Ubuntu Touch & Sailfish OS 5.', 'warn'],
      code: ['dex2jvm (b563cf8) on OpenJDK 25 (C1 default, C2 per-app; CDS/AOT on) + spare warm JVM + apklayer hub + host-RAM-aware heap tuning.'],
      framework: ['android-all-16-robolectric (framework-patched.jar) + Robolectric 4.17 (32 patches) + LineageOS 24 (~509 native libs). microG supported + optional LiteGapps (cli/gapps.cpp).'],
      native: ['bionic_translation (+101 patches) + libapklayer-preload.so + LineageOS 24 libs. Full ARM32 NDK bridge (gl, ndk, looper, sles, aaudio, media, camera, vulkan, input/NativeActivity, dns). 794 .patch files total.'],
      arm: ['ARM64→x86_64: Digitalis/Berberis (default/lite/interpret modes). ARM32→x86_64: Dynarmic JIT bridge (4 GB window, 2 warm JITs, x86-64-v3 variant).', 'good'],
      graphics: ['SurfaceFlinger + HWUI + DMA-BUF + gfxstream GLES1 + ANGLE + Vulkan (real GPUs). FSR 1, SGSR 1 (iGPU default), neural upscaler, CMAA2/SMAA & ZeroFG/reallyzero framegen.', 'warn'],
      window: ['Wayland per-app (apklayer-shell), Halium android_wlegl & Sailfish qt_surface_extension. Mobile & desktop modes + nav bar, rotation restore, evdev gamepads + FF_RUMBLE, pointer lock, text-input-v3 + Maliit & ARM32 NativeActivity input.', 'warn'],
      binder: ['Userspace apklayer-binderd default (kernel binderfs optional).', 'warn'],
      webview: ['Real Android Chromium WebView (system-apps/webview.apk) via ShadowHostWebViewFactory. Caveat: runs with --no-sandbox --disable-seccomp-filter-sandbox.', 'good'],
      isolation: ['Opt-in only (APKLAYER_SANDBOX=1; reverted from default after breaking NVIDIA/debs): user+mount ns + NO_NEW_PRIVS + AppArmor userns unconfined; no Landlock/bwrap. Seccomp is syscall-trap only (spoofs Seccomp: 2). WebView runs --no-sandbox.', 'bad'],
      dist: ['.deb (arm64/amd64), Arch PKGBUILD, Fedora RPM, Sailfish RPM, Ubuntu Touch .click, Flatpak & Nix flake + Slint C++ manager GUI. No AppImage builder.', 'good'],
      license: ['AGPL-3.0-or-later + commercial dual-license (Navotpala Tech / Bliss Co-Labs).'],
      repo: ['GitHub (0.5.20 / 0664b1b, 18 Dec 2026), since October 2026, 27 stars.'],
      apps: ['STATUS.md reports ~60 apps: 59-row results.md (5 Nov) + 26-app regression (10 Nov) + Dec 2026 ARM32 games (Modern Combat 3, Luanti, Minetest, Yaga). Mostly launch + screenshot; 43/44 auto tests on UTM, real PC vulkan-present.', 'good']
    },
    {
      id: 'innkeeper',
      name: 'Innkeeper',
      family: 'user',
      url: 'https://github.com/sargunv/innkeeper',
      tagline: 'Android 17 in Flatpak',
      stack: [
        { stage: 'App code', title: 'Android 17 ART', detail: 'Unmodified AOSP + OpenHarmony 7.0' },
        { stage: 'Framework', title: 'Stock AOSP (1.16 GB)', detail: 'Zero AOSP patches; InnkeeperSystem.apk' },
        { stage: 'Native ABI', title: 'Bionic + NDK 30', detail: 'seccomp user_notif binder; no ARM yet' },
        { stage: 'Graphics', title: 'Mesa 26.2.5 HALs', detail: 'RADV, ANV, lavapipe + DRM syncobj' },
        { stage: 'Window', title: 'Wayland + portals', detail: 'Camera, AT-SPI, MPRIS, IME, gamepads' }
      ],
      scores: { host: 'warn', binder: 'warn', window: 'good', graphics: 'warn', webview: 'good', isolation: 'warn', arm: 'bad', dist: 'warn', apps: 'warn' },
      host: ['Linux Wayland only (Flatpak ≥ 1.15.6); hard kernel floor 5.14 (6.5 is PSI soft warning). x86_64 runnable; arm64 broker + NDK superbuild compile in CI only (unstaged).', 'warn'],
      code: ['Full Android 17 (ci-16644040) ART, zygote & system_server as host processes (no VM/root). Also boots OpenHarmony 7.0 (ArkCompiler). ~3 s warm boot (README).'],
      framework: ['Unmodified AOSP 17 CI (~1.16 GB), zero AOSP patch queue. RROs + LD_PRELOAD shim + privileged InnkeeperSystem.apk. No GMS, microG, or Play Integrity.'],
      native: ['Real Android 17 Bionic (x86_64-only) + out-of-tree NDK 30 API 37 superbuild (AIDL HALs). android-arm64 CMake preset builds cleanly, unstaged.'],
      arm: ['None — vendor.prop strips native-bridge advert and refuses ARM APKs. Planned only.', 'bad'],
      graphics: ['Mesa 26.2.5 (RADV, ANV, lavapipe fallback w/ 4×4 padding fix): Vulkan 1.4, GLES via ANGLE on Vulkan & OH Zink. Zero-copy udmabuf/Vulkan DMA-BUF + DRM syncobj.', 'warn'],
      window: ['Wayland per-app (VirtualDisplay, sctk-adwaita Back) + dynamic phone mode. PipeWire Camera portal + AIDL V1 HAL, Notifications, MPRIS, AT-SPI accessibility, Location, UPower, gamepads + FF_RUMBLE, pointer lock, zwp_text_input_v3 IME, stylus & rotation.', 'good'],
      binder: ['Userspace binder (seccomp user_notif, 70k–90k tx/s).', 'warn'],
      webview: ['Real AOSP 17 WebView (stock partition, untouched).', 'good'],
      isolation: ['Outer Flatpak sandbox (--device=input exposes host keyboards/mice for gamepads). Zero inter-app isolation (single host UID; virtual UIDs enforced only in innkeeper-brk userspace).', 'warn'],
      dist: ['Single-file dev.sargunv.Innkeeper.flatpak (no repo/auto-update). CalVer draft GitHub Releases. Rust GTK4/libadwaita manager GUI (innkeeper-manager).', 'warn'],
      license: ['AGPL-3.0-or-later.'],
      repo: ['GitHub (512b0fd, 10 Dec 2026), since October 2026, 4 stars.'],
      apps: ['33-app F-Droid tests/compat/corpus.toml (manual; no committed results.json). Strong CI: unit, 6-group e2e (incl. camera + phone mode) & e2e-ohos. No Play Integrity.', 'warn']
    },
    {
      id: 'droidloom',
      name: 'Droidloom',
      family: 'os',
      url: 'https://github.com/denialwm/droidloom',
      tagline: 'Android 17 container OS',
      stack: [
        { stage: 'App code', title: 'Android 17 ART', detail: 'zygote64, system_server & init in cell' },
        { stage: 'Framework', title: 'Stock AOSP 17 CI', detail: 'Vendor rebuild + LiteGapps + UnifiedPush' },
        { stage: 'Native ABI', title: '64-bit Bionic + Teto', detail: 'ARM64 translator; no ARM32; ARM64 HALs' },
        { stage: 'Graphics', title: 'Mesa + NV Vulkan', detail: 'ASTC/ETC2 compute; FRAME_LANES scanout' },
        { stage: 'Window', title: 'Wayland per task', detail: 'Denial insets v3, root daemon & binderfs' }
      ],
      scores: { host: 'warn', binder: 'bad', window: 'good', graphics: 'good', webview: 'good', isolation: 'bad', arm: 'warn', dist: 'warn', apps: 'warn' },
      host: ['Linux Wayland only (systemd + polkit/sudo, glibc ≥ 2.39): x86_64 & aarch64. Rejects X11; Nix flake is x86_64 only.', 'warn'],
      code: ['Full Android 17 (android-17.0.0_r1 / 15885347) ART, zygote64, system_server & init inside container (64-bit only). Per-app background execution toggle (80f4038).'],
      framework: ['Stock AOSP 17 CI system/system_ext/product + vendor-only rebuild + 13 framework & 44+ AOSP patches + custom SystemUI/Home/IME. Optional LiteGapps (droidloom-gapps); no microG. Native UnifiedPush distributor (37ad5e1).'],
      native: ['Full Android 17 Bionic (64-bit only) + Teto proxy libs (libc, EGL, GLESv2, vulkan). RenderScript excluded. ARM64-only HALs: Camera (braun), V4L2 Codec2, Haptics & GNSS (dmail) absent on x86_64.'],
      arm: ['ARM64→x86_64 via Teto (Berberis/Digitalis fork, 18e25b0, w/ in-APK duplicate-.so fix 36aa301; ro.enable.native.bridge.exec=0). No ARM32.', 'warn'],
      graphics: ['AMD/Intel Mesa 26.3.0; Qualcomm/ARM Freedreno/Turnip/Panfrost (ANGLE for games); custom NVIDIA Vulkan GPU forwarding + ASTC/ETC2 compute shader decode + Maxwell fallback. Direct FRAME_LANES scanout bypasses SurfaceFlinger.', 'good'],
      window: ['Wayland per-task (xdg_toplevel), desktop & mobile, Denial insets v3, transform hint, evdev gamepads, zwp_text_input_v3 + Denial panel, MPRIS, notifications & clipboard. No pointer capture.', 'good'],
      binder: ['Requires kernel binder / private binderfs and root daemon droidloomd.', 'bad'],
      webview: ['Real AOSP 17 WebView (stock partition, untouched).', 'good'],
      isolation: ['Weak host isolation (preview): mount/PID/cgroup/IPC/UTS/net ns, NO user namespace for cell (Android root = host root), selinux=permissive + stubbed selinux_compat, minimal fs-guard seccomp (no PR_SET_NO_NEW_PRIVS). Root daemon droidloomd.', 'bad'],
      dist: ['Pacman (Arch & ARM, unsigned), signed .deb, RPM (repo-signed, gpgcheck=0), NixOS flake (x86_64 only) & install.sh --gapps. CLI only (droidloomctl) + .desktop APK installer; no GUI, Flatpak, or AppImage.', 'warn'],
      license: ['GPL-3.0-or-later (Doctor Logix / Denial ecosystem).'],
      repo: ['GitHub (0.1.0-67 / 7fc42b5, 17 Dec 2026); Rust 156k LOC (44 crates, unsafe_code="forbid").'],
      apps: ['No public compat DB. README/screenshots name WhatsApp, Telegram, Discord, Firefox, TikTok, Arknights (+ Endfield), Brawl Stars, Clash of Clans, NTE, BanG Dream!, Fruit Ninja & Wuthering Waves. 810 Rust #[test]s.', 'warn']
    }
  ];

  const shiraz = projects[0];
  const peers = projects.slice(1);
  let picked = $state('atl');
  const rival = $derived(peers.find(p => p.id === picked));

  const countScores = p => {
    const vals = matrixDims.map(([k]) => p.scores[k]);
    return {
      good: vals.filter(v => v === 'good').length,
      warn: vals.filter(v => v === 'warn').length,
      bad: vals.filter(v => v === 'bad').length,
      none: vals.filter(v => v === 'none').length
    };
  };
  const shirazSummary = countScores(shiraz);
  const rivalSummary = $derived(countScores(rival));

  const notes = {
    atl: {
      summary: 'The oldest and best-known translation layer, and the project Shiraz learned from first. Shiraz ships ATL’s bionic translation linker under its original notice.',
      ahead: [
        'Five years of work, 418 AOSP-derived Java files (incl. android.preference.*), and an established community.',
        'VA-API DRM_PRIME zero-copy video decode, opt-in WebKitGTK 6.0, Wayland InputMethodService OSK, KDE UnifiedPush, MPRIS, and OpenXR.',
        'Packaged downstream across Alpine, postmarketOS, Nix, the AUR and Flatpak.'
      ],
      differs: [
        'No GTK in Shiraz, so one SDL2 runtime drives Linux, macOS Cocoa, Windows Win32, AppImages, WebRTC streaming, and unkernel in-browser execution.',
        'Shiraz ships per-app AppImages & Flatpaks, warm ART standby pre-warming on Linux and macOS, default-on 3-OS sandboxing, and native Apple Silicon + Windows ports.'
      ],
      learn: ['Its VA-API DRM_PRIME video path, Wayland OSK, and KDE UnifiedPush integration.', 'Its reach on Linux phone distributions.']
    },
    acl: {
      summary: 'Runs DEX on AOSP master-art host libart.so over a reimplemented API 34 framework, with games in mind. Uses an unsandboxed WindowHost parent and LLVM 20 ORC LLJIT.',
      ahead: [
        'Strongest Linux isolation in this cohort: user/mount(pivot_root)/PID/IPC/UTS/cgroup/net namespaces, 44-syscall seccomp denylist, Landlock ABI 1–3, and unsandboxed WindowHost (note: fails open if unavailable).',
        'LLVM 20 ORC LLJIT with a 64 MiB default AOT pretranslation cap and 4-worker parallel hot-region JIT.',
        'End-to-end host Vulkan and GLES forwarding with DMA-BUF + sync FD export.'
      ],
      differs: [
        'ACL has zero named real-world apps verified, a custom CPU Rasterizer (no Skia/HWUI), and stubbed WebView, MediaCodec, Camera, OpenSL ES, Sensors, Clipboard, and Notifications.',
        'ACL targets Wayland-only x86-64 Linux; Shiraz uses SDL2 across Linux, macOS and Windows with default-on 3-OS sandboxing, embedded DOM/JS WebView, and per-app AppImages & Flatpaks.'
      ],
      learn: ['Out-of-sandbox WindowHost split and full Linux PID/network/mount/user namespaces (failing closed).', 'Parallel hot-region LLVM JIT and isolated AOT translation caching.']
    },
    a4l: {
      summary: 'A clean-room C++23 layer running real AOSP 13 ART on both x86-64 and native glibc ARM64 (Pi 4/5, PinePhone Pro, car kiosks). Features a real Chromium WebView Vulkan draw functor.',
      ahead: [
        'Best-in-class Chromium WebView Vulkan draw functor; Shiraz’s pure-Java DOM/JS/contentEditable WebView is not yet Blink/V8.',
        'Skia Ganesh m150 Vulkan→DMA-BUF zero-copy plus 60 fps Mali-T860 GLES fallback (PinePhone Pro: 20 apps drew first screen).',
        'Native glibc ARM64 ART + AOT tool, ModemManager D-Bus, BlueZ, libcamera, automotive ivi-shell/agl_shell, and opt-in --split bwrap confinement.'
      ],
      differs: [
        'Unsandboxed by default, zero binary translation (no ARM64-on-x86_64 or ARM32), and Meson source builds only (no binaries, Flatpak, AppImage, or GUI); CI does not run ART.',
        'Shiraz records interactive walkthroughs across 22 Partial apps, 8 engines and 3 OSes with default-on sandboxing and browser-side packaging.'
      ],
      learn: ['Chromium WebView Vulkan draw functor for complex web editors.', 'Skia GLES fallback tuning for non-Vulkan Linux phones and ModemManager integration.']
    },
    macapk: {
      summary: 'The most polished consumer product here. Converts DEX to JVM bytecode (OpenJDK 21), executes ARM64 natively and recompiles ARM32 via zero-LLVM arm32rc, and ships a signed macOS DMG.',
      ahead: [
        '57 of 79 unique apps work (14 partial, 7 fail, 1 untested; 94 versioned rows), including Minecraft, Subway Surfers, and real GMS/Play Store APKs.',
        'Real system WKWebView, wire-protocol GMS + Firebase, ScreenCaptureKit PiP camera, Touch ID, Unreal click-as-finger fix (#119), and notarized DMG polish.',
        'Zero-LLVM arm32rc static ARM32→AArch64 Mach-O recompiler.'
      ],
      differs: [
        'Shiraz runs DEX directly on standalone ART (not dex2jvm) with default-on Seatbelt sandboxing under GPL-3.0-only (no AGPL/CLA) across Linux, macOS (zero-copy Metal/IOSurface + signed .app bundler), and Windows.',
        'Mac.apk has zero sandboxing, silent stubs (NotificationManager, requestPointerCapture, camera2ndk), CPU Canvas/AGSL readbacks, and requires macOS 26.4+ Apple Silicon only.'
      ],
      learn: ['Public multi-version compatibility table with sound/caveat columns.', 'Real WKWebView, Unreal click-as-finger compatibility heuristic, and notarized installer polish.']
    },
    apklayer: {
      summary: 'Runs LineageOS 24 native libraries (SurfaceFlinger, HWUI, Codec2) and patched android-all-16 over a userspace binder daemon, with tested dual baseline + x86-64-v3 bundles and Dynarmic ARM32 translation.',
      ahead: [
        '~60 apps reported (incl. ARM32 games like Modern Combat 3 & Luanti), real Chromium WebView, microG + optional LiteGapps, and FSR 1 / SGSR 1 / neural upscaling / ZeroFG framegen.',
        'Both ARM64 (Berberis, 3 tiers) and ARM32 (Dynarmic JIT) translation with dual baseline + x86-64-v3 dispatch.',
        'Broadest Linux packaging matrix (.deb, Arch, Fedora RPM, Sailfish RPM, Ubuntu Touch .click, Flatpak, Nix) plus Slint manager GUI.'
      ],
      differs: [
        'Sandbox is off by default (APKLAYER_SANDBOX=1, no Landlock/bwrap), WebView runs --no-sandbox, and proc_task.c spoofs Seccomp: 2. Carries a 794-patch maintenance queue and AGPL/commercial dual-licensing.',
        'Shiraz carries only the app without userspace binder, ships default-on sandboxing across 3 OSes, and builds local AppImages/Flatpaks in-browser.'
      ],
      learn: ['Dual baseline + x86-64-v3 runtime dispatch and Dynarmic ARM32 translation.', 'SGSR 1/FSR 1 upscaling and Slint desktop manager UX.']
    },
    innkeeper: {
      summary: 'Runs Google’s unmodified Android 17 CI userspace (~1.16 GB) inside Flatpak with zero AOSP patch queue and seccomp user_notif userspace binder. Also boots OpenHarmony 7.0.',
      ahead: [
        'Real Android 17 userspace & WebView with zero AOSP patch queue, Mesa 26.2.5 (RADV/ANV/lavapipe) + DRM syncobj.',
        'Exemplary Linux desktop integration: PipeWire Camera portal + AIDL V1 HAL, AT-SPI accessibility, MPRIS, Location, UPower, gamepads + rumble, pointer lock, and zwp_text_input_v3 IME.',
        'Strong automated CI (6-group e2e incl. camera + phone mode, e2e-ohos) and GTK4/libadwaita Rust manager GUI.'
      ],
      differs: [
        'Requires a 1.16 GB Android image and ~3 s boot, with zero inter-app isolation (single host UID) and zero ARM translation yet (arm64 is CI build-only).',
        'Linux Wayland Flatpak only (hard kernel floor 5.14); Shiraz spans Linux, macOS, and Windows with app-only warm ART launch.'
      ],
      learn: ['PipeWire Camera portal + AIDL V1 HAL, AT-SPI accessibility, and automated e2e CI.', 'Clean zero-AOSP-patch-queue vendor HAL separation.']
    },
    droidloom: {
      summary: 'A Rust (156k LOC, 44 crates) Android 17 shared-kernel container runtime built for the Denial Wayland compositor and Phonewave ecosystem. Runs stock Android 17 CI with a vendor-only rebuild, private binderfs, and root daemon droidloomd.',
      ahead: [
        'Custom NVIDIA Vulkan GPU forwarding with ASTC/ETC2 compute shader decode, Maxwell fallback, and FRAME_LANES direct scanout bypassing SurfaceFlinger.',
        'Real AOSP 17 WebView, optional LiteGapps, native UnifiedPush distributor (37ad5e1), and per-app background execution toggle (80f4038).',
        '810 Rust #[test]s and packages for Arch/ARM, Debian/Ubuntu, Fedora, and NixOS.'
      ],
      differs: [
        'Droidloom is a root-daemon container OS requiring kernel binderfs; its cell has no user namespace (Android root = host root) and runs selinux=permissive with stubbed selinux_compat and no PR_SET_NO_NEW_PRIVS. Shiraz runs rootless without binder and enables OS sandboxing by default on 3 OSes.',
        'Linux Wayland only (rejects X11), with ARM64-only HALs absent on x86_64; Shiraz runs on Linux (Wayland & X11), macOS, and Windows from one SDL2 codebase.'
      ],
      learn: ['Teto’s in-APK duplicate-.so fix (36aa301 — query guest linker before extracting APK .so files) directly informs Shiraz’s Digitalis maintenance.', 'ASTC/ETC2 compute decode for desktop GPUs, per-app background toggles, and UnifiedPush bridging.']
    }
  };
  const note = $derived(notes[picked]);

  const reasons = [
    ['Apps, not a second OS', 'Containers and VMs boot all of Android beside the desktop. Shiraz runs only the app, with a warm ART standby pool so it starts like a normal program.'],
    ['No kernel or root', 'Waydroid needs the binder driver and a root container. Shiraz needs no binder, no kernel module and no root.'],
    ['No toolkit lock-in', 'No GTK, no GNOME or KDE. SDL2 and EGL/GLES let one runtime drive Linux, macOS Cocoa, Windows Win32, AppImages and WebRTC streams.'],
    ['An APK becomes a native app', 'Browser Builder makes a Linux AppImage locally; CLI bundlers emit signed macOS .app and Windows portable/MSIX packages without altering the APK.'],
    ['Proof in real apps', 'OsmAnd+ and 21 other recorded apps are tested interactively across 8 engines: maps, search, resizing, persistence — with unfinished limits left visible.'],
    ['Free, toward Linux phones', 'GPL-3.0-only, with Linux phones as the long-term goal, so you can use the apps you need on hardware you control.']
  ];

  const leads = [
    `The only open project here natively spanning Linux (x86-64 & ARM64), Apple Silicon macOS (${macHost.progress.verified}/${macTotal} goal items verified, ${macHost.progress.partial} partial, ${macHost.progress.open} open) and Windows (${winHost.progress.verified}/${winTotal} CI-verified, ${winHost.progress.partial} partial, ${winHost.progress.open} open) in one codebase.`,
    'Default-on OS process sandboxing across CLI, desktop launchers, macOS Launcher, daemon, AppImages and Flatpaks (--no-sandbox opt-out) via Landlock/seccomp, Seatbelt, and Win32 Job Objects.',
    'Complete API 35 Java class surface (4,445/4,445 across 49 packages) and all 15 tracked NDK C/C++ libraries (887/887 audited symbols).',
    'The only one that packages an APK into a standalone Linux AppImage, sandboxed Flatpak (.flatpak), or unmodified signed macOS .app sidecar zip directly in the browser (Digitalis ARM64 bundling is CLI-only until published browser bases ship it), alongside Windows MSIX and cross-OS install-desktop.',
    'The only one that streams a running Android app to any browser over WebRTC or runs its unmodified aarch64 runtime in-browser via unkernel (shiraz.foo/run/), with zero-copy GBM/DMA-BUF & IOSurface graphics, live MoltenVK v1.4.2 Metal Vulkan on Apple Silicon, and Darwin ARM64 mterp + warm ART standby pool on Linux and macOS (406.46 ms 2048 / 1.71 s F-Droid / 4.58 s OsmAnd+ standby medians).',
    'No GTK, no Wayland-only lock-in, no kernel binder, and interactive walkthrough evidence across 22 recorded apps (all Partial) and 8 engines (Android, Flutter, React Native, Unity, libGDX, Godot, SDL, Arc).'
  ];
  const trails = [
    'Live Metal Vulkan 1.4.357 (MoltenVK v1.4.2) passes host, guest ELF64, Java PackageManager, and Godot 4.3 Abra-Ca Bubble gameplay on Apple Silicon, but end-to-end Linux Vulkan game titles remain unverified.',
    'WebView uses an embedded pure-Java DOM/JS/contentEditable engine (5,815 LOC) rather than a full Blink/V8 browser engine (Joplin CodeMirror 6 retesting remains open).',
    'Linux sandboxing enables Landlock + PR_SET_NO_NEW_PRIVS + optional seccomp, but lacks PID, network, mount, and user namespaces (unlike ACL’s namespace split and WindowHost isolation).',
    'No 32-bit ARM support, no Google Play Services/microG/UnifiedPush, published browser bases do not ship Digitalis or macOS signed bases yet, Darwin libart-compiler.so JIT / M5 signing remain open, and live Win32 libart.dll execution is still in progress.',
    'All 22 cataloged apps are Partial — fewer fully working real-world apps than Mac.apk (57/79 unique) or apklayer (~60) report.'
  ];

  const ratingLabel = { good: 'Strength', warn: 'Partial', bad: 'Gap', none: 'Not described' };
  const shortScore = { good: 'Strong', warn: 'Partial', bad: 'Gap', none: '—' };

  function pickPeer(id) {
    if (id !== 'shiraz') picked = id;
  }
</script>

<svelte:head>
  <title>Shiraz vs ATL, ACL, a4l, Mac.apk, apklayer, Innkeeper &amp; Droidloom — Shiraz</title>
  <meta
    name="description"
    content="Compare Shiraz beside ATL, ACL, a4l, Mac.apk, apklayer, Innkeeper and Droidloom: Linux/macOS/Windows support, runtime architecture, graphics, sandboxing, AppImage/Flatpak packaging, and reported apps."
  />
  <meta name="robots" content={ROBOTS_INDEX} />
  <link rel="canonical" href="https://shiraz.foo/compare/" />
  <meta property="og:title" content="Shiraz vs ATL, ACL, a4l, Mac.apk, apklayer, Innkeeper &amp; Droidloom" />
  <meta property="og:description" content="Eight open-source ways to run Android™ apps off Android, compared across nine capabilities and fourteen technical dimensions." />
  <meta property="og:url" content="https://shiraz.foo/compare/" />
  <meta property="og:type" content="website" />
  <meta property="og:locale" content="en_US" />
  <meta property="og:site_name" content="Shiraz" />
  <meta property="og:image" content="https://shiraz.foo/social-card.png" />
  <meta property="og:image:type" content="image/png" />
  <meta property="og:image:width" content="1200" />
  <meta property="og:image:height" content="630" />
  <meta property="og:image:alt" content="Eight open-source Android-on-desktop projects compared side by side with Shiraz." />
  <meta name="twitter:card" content="summary_large_image" />
  <meta name="twitter:title" content="Shiraz vs ATL, ACL, a4l, Mac.apk, apklayer, Innkeeper &amp; Droidloom" />
  <meta name="twitter:description" content="Eight open-source Android-on-desktop layers compared side by side: architecture, graphics, sandboxing, packaging, and tested apps." />
  <meta name="twitter:image" content="https://shiraz.foo/social-card.png" />
  <meta name="twitter:image:alt" content="Eight open-source Android-on-desktop projects compared side by side with Shiraz." />
  {@html serializeJsonLd(compareJsonLd({ version: __SHIRAZ_VERSION__, updated: '2026-12-19', projects }))}
</svelte:head>

<a class="skip-link" href="#compare-main">Skip to the comparison</a>
<header id="top" class="compat-header wrap">
  <a class="brand" href={resolve('/')}>
    <img src={home + 'spectre.svg'} width="42" height="42" alt="" />
    <span>shiraz</span>
  </a>
  <SiteNav />
</header>

<main id="compare-main">
  <nav class="breadcrumbs wrap" aria-label="Breadcrumb">
    <ol>
      <li><a href={resolve('/')}>Home</a></li>
      <li aria-current="page">Compare</li>
    </ol>
  </nav>
  <section class="peers-hero wrap">
    <div class="hero-copy">
      <p class="eyebrow">Shiraz v{__SHIRAZ_VERSION__} and its peers · audited 19 December 2026</p>
      <h1>
        Run the app.
        <br />
        <span>Not the phone.</span>
      </h1>
      <p class="lede">
        Eight open projects want Android™ apps on your desktop. Here is how far Shiraz has come across Linux, macOS and Windows — and where each peer is ahead of us.
      </p>
      <ul class="hero-facts" aria-label="Shiraz current milestones">
        <li><strong>3 OSes</strong><span>Linux · macOS · Windows</span></li>
        <li><strong>4,445</strong><span>API 35 classes</span></li>
        <li><strong>15 / 887</strong><span>NDK libs &amp; symbols</span></li>
        <li><strong>22</strong><span>Recorded apps (all Partial)</span></li>
      </ul>
      <div class="hero-actions">
        <a class="button primary" href="#capability-map">See capability map</a>
        <a class="button secondary" href="#head-to-head">Compare head to head</a>
      </div>
    </div>

    <figure class="hero-glass-wrap">
      <div class="hero-glass" role="group" aria-label="Evaluated capability profile across nine dimensions for all eight projects">
        {#each projects as p, i (p.id)}
          {@const stats = countScores(p)}
          <button
            type="button"
            class="pillar-col"
            class:me={p.id === 'shiraz'}
            class:is-picked={p.id === picked}
            onclick={() => {
              if (p.id !== 'shiraz') {
                picked = p.id;
                document.getElementById('head-to-head')?.scrollIntoView({ behavior: 'smooth' });
              }
            }}
            aria-label={`${p.name}: ${stats.good} strengths, ${stats.warn} partial, ${stats.bad} gaps across 9 dimensions${p.id === 'shiraz' ? '' : '. Activate to compare head to head.'}`}
          >
            <span class="pillar-stack" style="--i:{i}" aria-hidden="true">
              {#each matrixDims as [dimKey]}
                <i class="pillar-seg seg-{p.scores[dimKey]}"></i>
              {/each}
            </span>
            <span class="pillar-score" aria-hidden="true">{stats.good}/9</span>
            <span class="pillar-name">{p.name}</span>
          </button>
        {/each}
      </div>
      <figcaption class="hero-glass-caption">
        <span><i class="cap-dot good" aria-hidden="true"></i>Strength</span>
        <span><i class="cap-dot warn" aria-hidden="true"></i>Partial</span>
        <span><i class="cap-dot bad" aria-hidden="true"></i>Gap</span>
        <span>9 evaluated dimensions · click a peer to duel</span>
      </figcaption>
    </figure>
  </section>

  <section class="block wrap" aria-labelledby="families-title">
    <header class="block-head">
      <p class="eyebrow">Three approaches</p>
      <h2 id="families-title">
        Three ways in.
        <br />
        <span>Very different costs.</span>
      </h2>
    </header>
    <div class="families">
      {#each families as f (f.id)}
        <article class="family {f.id}">
          <p class="family-line">{f.line}</p>
          <h3>{f.name}</h3>
          <p class="family-footprint">{f.footprint}</p>
          <p>{f.text}</p>
          <p class="family-who">{f.who}</p>
        </article>
      {/each}
    </div>
  </section>

  <section class="block wrap" id="capability-map" aria-labelledby="map-title">
    <header class="block-head">
      <p class="eyebrow">At a glance</p>
      <h2 id="map-title">
        Nine capabilities,
        <br />
        <span>eight projects in one view.</span>
      </h2>
      <p>Every tile encodes status by both shape and color. Select any peer column to inspect its full head-to-head breakdown below.</p>
    </header>

    <!-- svelte-ignore a11y_no_noninteractive_tabindex (keyboard access to horizontally scrollable heatmap) -->
    <div class="heatmap-scroll" role="region" aria-label="Capability comparison heatmap" tabindex="0">
      <table class="heatmap">
        <caption class="visually-hidden">Nine architectural capabilities rated across Shiraz and seven peer projects</caption>
        <thead>
          <tr>
            <th scope="col"><span class="visually-hidden">Capability</span></th>
            {#each projects as p (p.id)}
              {@const stats = countScores(p)}
              <th scope="col" class:me={p.id === 'shiraz'} class:is-picked={p.id === picked}>
                {#if p.id === 'shiraz'}
                  <span class="hm-project-name">{p.name}</span>
                {:else}
                  <button
                    type="button"
                    class="hm-pick-btn"
                    aria-pressed={picked === p.id}
                    onclick={() => pickPeer(p.id)}
                  >
                    {p.name}
                  </button>
                {/if}
                <small class="hm-tally">{stats.good} strong · {stats.warn} partial</small>
              </th>
            {/each}
          </tr>
        </thead>
        <tbody>
          {#each matrixDims as [dimKey, dimLabel]}
            <tr>
              <th scope="row">{dimLabel}</th>
              {#each projects as p (p.id)}
                {@const score = p.scores[dimKey]}
                <td class:me={p.id === 'shiraz'} class:is-picked={p.id === picked}>
                  <span class="hm-tile {score}" title={`${p.name} — ${dimLabel}: ${ratingLabel[score]}`}>
                    {#if score === 'none'}
                      <span class="mark none" aria-hidden="true"></span>
                      <span class="visually-hidden">Not described</span>
                    {:else}
                      <span class="mark {score}" aria-hidden="true"></span>
                      <span>{shortScore[score]}</span>
                    {/if}
                  </span>
                </td>
              {/each}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    <p class="legend">
      <span><span class="mark good" aria-hidden="true"></span>Strength</span>
      <span><span class="mark warn" aria-hidden="true"></span>Partial / opt-in</span>
      <span><span class="mark bad" aria-hidden="true"></span>Gap / missing</span>
      <span><span class="mark none" aria-hidden="true"></span>Not described</span>
    </p>
  </section>

  <section class="block wrap" aria-labelledby="why-title">
    <header class="block-head">
      <p class="eyebrow">Why we built Shiraz</p>
      <h2 id="why-title">
        An Android™ app should be
        <br />
        <span>just another program.</span>
      </h2>
    </header>
    <ol class="reasons">
      {#each reasons as [title, text], idx}
        <li>
          <span class="reason-num">0{idx + 1}</span>
          <h3>{title}</h3>
          <p>{text}</p>
        </li>
      {/each}
    </ol>
  </section>

  <section class="block wrap" aria-labelledby="layers-title">
    <header class="block-head">
      <p class="eyebrow">Layer by layer</p>
      <h2 id="layers-title">
        What sits between
        <br />
        <span>the APK and your screen.</span>
      </h2>
      <p>Follow each project’s five-stage runtime pipeline from bytecode to desktop window. The glowing edge marks the family.</p>
    </header>

    <div class="pipelines" aria-label="Runtime pipeline per project">
      {#each projects as p (p.id)}
        <article class="pipeline-row {p.family}" class:me={p.id === 'shiraz'}>
          <div class="pipeline-head">
            <h3><a href={p.url}>{p.name}</a></h3>
            <small>{p.tagline}</small>
          </div>
          <ol class="pipeline-stages">
            {#each p.stack as node, idx}
              <li class="pipeline-node">
                <span class="stage-label">0{idx + 1} · {node.stage}</span>
                <strong>{node.title}</strong>
                <span>{node.detail}</span>
              </li>
            {/each}
          </ol>
        </article>
      {/each}
    </div>
  </section>

  <section class="block wrap" id="head-to-head" aria-labelledby="h2h-title">
    <header class="block-head">
      <p class="eyebrow">Head to head</p>
      <h2 id="h2h-title">
        Shiraz against
        <br />
        <span>one project at a time.</span>
      </h2>
    </header>
    <div class="picker" role="group" aria-label="Choose a project to compare with Shiraz">
      {#each peers as p (p.id)}
        <button type="button" class={p.family} aria-pressed={picked === p.id} onclick={() => (picked = p.id)}>{p.name}</button>
      {/each}
    </div>

    <div class="duel-scorecard" aria-label={`Capability score summary: Shiraz versus ${rival.name}`}>
      <div class="score-side">
        <div class="score-head">
          <strong>Shiraz</strong>
          <span>{shirazSummary.good} strong · {shirazSummary.warn} partial · {shirazSummary.bad} gaps</span>
        </div>
        <div class="score-bar" aria-hidden="true">
          <i class="seg-good" style:width={(100 * shirazSummary.good) / 9 + '%'}></i>
          <i class="seg-warn" style:width={(100 * shirazSummary.warn) / 9 + '%'}></i>
          <i class="seg-bad" style:width={(100 * shirazSummary.bad) / 9 + '%'}></i>
          <i class="seg-none" style:width={(100 * shirazSummary.none) / 9 + '%'}></i>
        </div>
      </div>
      <div class="score-side">
        <div class="score-head">
          <strong>{rival.name}</strong>
          <span>{rivalSummary.good} strong · {rivalSummary.warn} partial · {rivalSummary.bad} gaps</span>
        </div>
        <div class="score-bar" aria-hidden="true">
          <i class="seg-good" style:width={(100 * rivalSummary.good) / 9 + '%'}></i>
          <i class="seg-warn" style:width={(100 * rivalSummary.warn) / 9 + '%'}></i>
          <i class="seg-bad" style:width={(100 * rivalSummary.bad) / 9 + '%'}></i>
          <i class="seg-none" style:width={(100 * rivalSummary.none) / 9 + '%'}></i>
        </div>
      </div>
    </div>

    <div class="duel">
      <div class="duel-head">
        <span></span>
        <p class="me-name">Shiraz<small>{shiraz.tagline}</small></p>
        <p>
          <a href={rival.url}>
            {rival.name}
            <svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="m4.5 19.5 15-15m0 0H8.25m11.25 0v11.25" /></svg>
          </a>
          <small>{rival.tagline}</small>
        </p>
      </div>
      {#each rows as [key, label]}
        <div class="duel-row">
          <p class="duel-label">{label}</p>
          {#each [shiraz, rival] as p}
            <div class="duel-cell">
              {#if p[key][1]}
                <span class="rating-pill {p[key][1]}"><span class="mark {p[key][1]}" aria-hidden="true"></span>{ratingLabel[p[key][1]]}</span>
              {/if}
              <p>{p[key][0]}</p>
            </div>
          {/each}
        </div>
      {/each}
    </div>
    <div class="verdict">
      <p class="verdict-summary">{note.summary}</p>
      <div class="verdict-cols">
        <div><h3>Where {rival.name} is ahead</h3><ul>{#each note.ahead as item}<li>{item}</li>{/each}</ul></div>
        <div><h3>Where Shiraz differs</h3><ul>{#each note.differs as item}<li>{item}</li>{/each}</ul></div>
        <div><h3>What we take from it</h3><ul>{#each note.learn as item}<li>{item}</li>{/each}</ul></div>
      </div>
    </div>
    <p class="legend">
      <span><span class="mark good" aria-hidden="true"></span>Strength</span>
      <span><span class="mark warn" aria-hidden="true"></span>Partial</span>
      <span><span class="mark bad" aria-hidden="true"></span>Gap</span>
      <span>Unmarked: described, not judged.</span>
    </p>
  </section>

  <section class="block wrap" id="all" aria-labelledby="all-title">
    <header class="block-head">
      <p class="eyebrow">All eight</p>
      <h2 id="all-title">
        Every project,
        <br />
        <span>every dimension.</span>
      </h2>
      <p>Full reference table across all fourteen dimensions. Scroll sideways on smaller screens. Competitor capabilities were verified from cloned source trees on 19 December 2026; runtime figures are their own recorded evidence.</p>
    </header>
    <!-- svelte-ignore a11y_no_noninteractive_tabindex (keyboard access to horizontally scrollable region) -->
    <div class="all-scroll" role="region" aria-labelledby="all-title" tabindex="0">
      <table class="all">
        <caption class="visually-hidden">Eight projects compared across fourteen dimensions</caption>
        <thead>
          <tr>
            <th scope="col"><span class="visually-hidden">Dimension</span></th>
            {#each projects as p (p.id)}
              <th scope="col" class:me={p.id === 'shiraz'}>
                <a href={p.url}>{p.name}</a>
                <small>{families.find(f => f.id === p.family).name}</small>
              </th>
            {/each}
          </tr>
        </thead>
        <tbody>
          {#each rows as [key, label]}
            <tr>
              <th scope="row">{label}</th>
              {#each projects as p (p.id)}
                <td class:me={p.id === 'shiraz'}>
                  {#if p[key][1]}
                    <span class="mark {p[key][1]}" title={ratingLabel[p[key][1]]}><span class="visually-hidden">{ratingLabel[p[key][1]]}: </span></span>
                  {/if}
                  {p[key][0]}
                </td>
              {/each}
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    <p class="fineprint">Source-verified against each repository’s build files, code, patches, CI workflows, manifests, and committed test artifacts — not READMEs alone.</p>
  </section>

  <section class="block wrap" aria-labelledby="stand-title">
    <header class="block-head">
      <p class="eyebrow">Where Shiraz stands</p>
      <h2 id="stand-title">Honest about both sides.</h2>
    </header>
    <div class="stand">
      <div class="lead"><h3>Where Shiraz leads</h3><ul>{#each leads as item}<li>{item}</li>{/each}</ul></div>
      <div class="trail"><h3>Where Shiraz trails</h3><ul>{#each trails as item}<li>{item}</li>{/each}</ul></div>
    </div>
    <div class="stand-cta">
      <a class="button primary" href={home + '#builder'}>Try the builder</a>
      <a class="button secondary" href={resolve('/compatibility/')}>See compatibility tracker</a>
    </div>
  </section>

  <section class="block wrap" aria-labelledby="compare-faq-title">
    <header class="block-head">
      <p class="eyebrow">Comparison questions</p>
      <h2 id="compare-faq-title">Quick answers.</h2>
    </header>
    <div class="faq-block faq-wide">
      {#each compareFaqs as item (item.q)}
        <details class="source-build faq-item">
          <summary>{item.q}<span class="disclosure-icon" aria-hidden="true"><svg class="icon" viewBox="0 0 24 24" aria-hidden="true"><path d="M5 12h14" /><path d="M12 5v14" /></svg></span></summary>
          <div class="build-content"><p>{item.a}</p></div>
        </details>
      {/each}
    </div>
  </section>

  <section class="block wrap sources" aria-labelledby="sources-title">
    <h2 id="sources-title">Sources and method</h2>
    <p>
      Shiraz facts come from its source tree, cross-platform host specifications, and tested-apps reports at version {__SHIRAZ_VERSION__} (baseline <code>eabab5cf</code>, 6 December 2026). All seven peer projects were verified directly from cloned source trees on 19 December 2026 (build files, source code, patches, CI workflows, manifests, and committed test artifacts — not READMEs alone). None of the competitors was compiled or run, so compatibility figures reflect each project’s own recorded evidence. Corrections are welcome as
      <a href="https://github.com/spectre-oss/shiraz/issues">issues</a>.
    </p>
    <ul>
      {#each projects as p}<li><a href={p.url}>{p.name}</a></li>{/each}
      <li><a href="https://github.com/kksimp/Mac.apk/wiki/How-Mac.apk-Works">How Mac.apk works</a></li>
    </ul>
  </section>
</main>
<Footer />

<style>
  .peers-hero { position: relative; display: grid; grid-template-columns: minmax(0, 1.1fr) minmax(0, .95fr); gap: clamp(32px, 5vw, 72px); align-items: center; padding-block: clamp(32px, 6vw, 80px) clamp(56px, 8vw, 112px); }
  .peers-hero > * { min-width: 0; }
  .peers-hero h1 { font-size: clamp(2.5rem, 7.6vw, 7rem); line-height: .9; }
  .peers-hero h1 span, .block-head h2 span { color: var(--ink-soft); }
  .lede { max-width: 54ch; margin-top: 24px; font-size: clamp(17px, 1.5vw, 20px); color: var(--ink-soft); }
  .hero-facts { list-style: none; margin: 26px 0 0; padding: 0; display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: 10px; max-width: 560px; }
  .hero-facts li { padding: 12px 14px; border: 1px solid var(--line); border-radius: 14px; background: var(--wine-deep); }
  .hero-facts strong { display: block; font-family: var(--display); font-stretch: 78%; font-size: 24px; line-height: 1.05; color: var(--ink); font-variant-numeric: tabular-nums; }
  .hero-facts span { display: block; margin-top: 4px; font-size: 12px; color: var(--ink-faint); }
  .hero-actions, .stand-cta { display: flex; flex-wrap: wrap; gap: 12px; margin-top: 28px; }

  /* Eight stained-glass data pillars: each segment is one of the 9 evaluated capabilities. */
  .hero-glass-wrap { margin: 0; display: grid; gap: 14px; }
  .hero-glass { overflow: hidden; display: grid; grid-template-columns: repeat(8, minmax(0, 1fr)); gap: 6px; height: clamp(320px, 34vw, 460px); padding: 54px 16px 16px; border-radius: 50% 50% 20px 20px / 18% 18% 20px 20px; background: radial-gradient(90% 60% at 50% 0%, #3d1429 0%, #12050b 68%); box-shadow: 0 0 0 1px #ffffff1f, 0 0 110px #4f6df02e; }
  .pillar-col { display: grid; grid-template-rows: 1fr auto auto; gap: 7px; min-width: 0; padding: 6px 4px; border: 1px solid transparent; border-radius: 12px; background: transparent; color: inherit; transition: border-color .2s ease, background-color .2s ease; }
  .pillar-col:hover { border-color: #ffffff28; background: #ffffff08; }
  .pillar-col.is-picked { border-color: var(--saffron); background: #f4b63f14; }
  .pillar-col.me { cursor: default; background: linear-gradient(180deg, #ff5d8f1c, #ff5d8f08); border-color: #ff5d8f55; }
  .pillar-stack { display: grid; grid-template-rows: repeat(9, 1fr); gap: 4px; height: 100%; align-self: stretch; padding: 4px; border-radius: 999px 999px 6px 6px; background: #ffffff08; }
  .pillar-seg { display: block; border-radius: 3px; }
  .pillar-seg.seg-good { background: var(--glass-emerald); box-shadow: 0 0 12px color-mix(in srgb, var(--glass-emerald) 45%, transparent); }
  .pillar-seg.seg-warn { background: var(--glass-saffron); opacity: .9; }
  .pillar-seg.seg-bad { background: var(--glass-rose); opacity: .78; }
  .pillar-seg.seg-none { background: #ffffff14; }
  .pillar-score { font-family: var(--mono); font-size: 11px; color: var(--ink-faint); text-align: center; font-variant-numeric: tabular-nums; }
  .pillar-name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; text-align: center; font-family: var(--display); font-stretch: 72%; font-size: 12px; font-weight: 700; color: var(--ink-soft); }
  .me .pillar-name, .me .pillar-score { color: var(--ink); }
  .hero-glass-caption { display: flex; flex-wrap: wrap; justify-content: center; gap: 8px 18px; font-size: 13px; color: var(--ink-faint); }
  .cap-dot { display: inline-block; width: 9px; height: 9px; margin-right: 6px; vertical-align: middle; }
  .cap-dot.good { border-radius: 50%; background: var(--glass-emerald); }
  .cap-dot.warn { border-radius: 2px; background: var(--glass-saffron); }
  .cap-dot.bad { border-radius: 1px; background: var(--glass-rose); transform: rotate(45deg); }

  .block { padding-block: clamp(56px, 8vw, 108px) 0; }
  .block-head { max-width: 820px; margin-bottom: clamp(28px, 4vw, 48px); }
  .block-head h2, .sources h2 { font-size: clamp(2.3rem, 5vw, 4.4rem); line-height: .95; }
  .block-head > p:last-child:not(.eyebrow) { margin-top: 18px; font-size: 18px; color: var(--ink-soft); }

  .families { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 16px; }
  .family { --c: var(--glass-teal); position: relative; display: grid; gap: 10px; align-content: start; padding: 28px; border: 1px solid var(--line); border-top: 3px solid var(--c); border-radius: 20px; background: var(--wine-deep); overflow: hidden; }
  .family-line { display: flex; align-items: center; gap: 10px; font-size: 14px; font-weight: 500; color: var(--ink-faint) !important; }
  .family-line::before { content: ""; flex: none; width: 10px; height: 10px; border-radius: 50%; background: var(--c); box-shadow: 0 0 16px var(--c); }
  .family.user { --c: var(--glass-saffron); }
  .family.os { --c: var(--glass-lapis); }
  .family h3 { font-size: 30px; }
  .family-footprint { font-family: var(--mono); font-size: 12px; color: var(--ink) !important; padding: 5px 10px; border-radius: 8px; background: var(--wine); width: fit-content; }
  .family p { color: var(--ink-soft); }
  .family-who { margin-top: 6px; padding-top: 14px; border-top: 1px solid var(--line); color: var(--ink) !important; font-weight: 500; }

  /* Capability heatmap matrix. */
  .heatmap-scroll { position: relative; overflow-x: auto; border: 1px solid var(--line); border-radius: 20px; background: var(--wine-deep); }
  .heatmap { width: 100%; min-width: 980px; border-collapse: collapse; text-align: left; font-size: 14px; }
  .heatmap th, .heatmap td { padding: 14px 12px; border-bottom: 1px solid var(--line); text-align: center; vertical-align: middle; }
  .heatmap thead th { padding-block: 18px; background: var(--wine-raised); }
  .heatmap tbody th { position: sticky; left: 0; z-index: 1; text-align: left; width: 170px; padding-left: 20px; background: var(--wine-deep); font-weight: 600; color: var(--ink); }
  .heatmap .me { background: color-mix(in srgb, var(--glass-rose) 8%, var(--wine-raised)); }
  .heatmap thead th.me { border-top: 3px solid var(--glass-rose); }
  .heatmap .is-picked { background: color-mix(in srgb, var(--saffron) 7%, var(--wine-deep)); }
  .hm-project-name { display: block; font-family: var(--display); font-stretch: 78%; font-size: 21px; font-weight: 700; color: var(--ink); }
  .hm-pick-btn { display: inline-flex; align-items: center; justify-content: center; min-height: 36px; padding: 4px 12px; border: 1px solid transparent; border-radius: 999px; background: transparent; color: var(--ink); font-family: var(--display); font-stretch: 78%; font-size: 20px; font-weight: 700; transition: border-color .2s ease, background-color .2s ease, color .2s ease; }
  .hm-pick-btn:hover { border-color: var(--line-strong); }
  .hm-pick-btn[aria-pressed='true'] { background: var(--saffron); color: var(--on-saffron); }
  .hm-tally { display: block; margin-top: 4px; font-size: 12px; font-weight: 400; color: var(--ink-faint); font-variant-numeric: tabular-nums; }
  .hm-tile { display: inline-flex; align-items: center; justify-content: center; gap: 6px; min-width: 82px; padding: 6px 10px; border-radius: 10px; font-size: 13px; font-weight: 600; }
  .hm-tile .mark { margin-right: 0; }
  .hm-tile.good { background: #1f3a34; color: #bfe9d3; }
  .hm-tile.warn { background: #3f2f17; color: #fce0a2; }
  .hm-tile.bad { background: #4d1f2c; color: #ffc9d2; }
  .hm-tile.none { background: transparent; color: var(--ink-faint); font-weight: 400; }

  .reasons { list-style: none; margin: 0; padding: 0; display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 0 40px; }
  .reasons li { display: grid; gap: 8px; align-content: start; padding-block: 24px; border-top: 1px solid var(--line); }
  .reason-num { font-family: var(--mono); font-size: 12px; color: var(--saffron); }
  .reasons h3 { font-size: 26px; }
  .reasons p { color: var(--ink-soft); }

  /* Visual 5-stage runtime pipelines (replaces dense text table). */
  .pipelines { display: grid; gap: 14px; }
  .pipeline-row { --c: var(--glass-teal); display: grid; grid-template-columns: 165px minmax(0, 1fr); gap: 16px; align-items: stretch; padding: 18px 20px; border: 1px solid var(--line); border-left: 4px solid var(--c); border-radius: 18px; background: var(--wine-deep); }
  .pipeline-row.user { --c: var(--glass-saffron); }
  .pipeline-row.os { --c: var(--glass-lapis); }
  .pipeline-row.me { --c: var(--glass-rose); background: var(--wine-raised); border-color: color-mix(in srgb, var(--glass-rose) 40%, var(--line)); border-left-color: var(--glass-rose); }
  .pipeline-head { display: flex; flex-direction: column; justify-content: center; gap: 4px; }
  .pipeline-head h3 { font-size: 24px; line-height: 1.1; }
  .pipeline-head a:hover { text-decoration: underline; text-underline-offset: 4px; }
  .pipeline-head small { font-size: 13px; color: var(--ink-faint); }
  .pipeline-stages { list-style: none; margin: 0; padding: 0; display: grid; grid-template-columns: repeat(5, minmax(0, 1fr)); gap: 10px; }
  .pipeline-node { display: grid; gap: 4px; align-content: start; padding: 12px 14px; border: 1px solid var(--line); border-radius: 12px; background: var(--wine); }
  .pipeline-row.me .pipeline-node { background: var(--wine-deep); border-color: color-mix(in srgb, var(--glass-rose) 28%, var(--line)); }
  .stage-label { font-family: var(--mono); font-size: 11px; color: var(--ink-faint); }
  .pipeline-node strong { font-size: 14px; line-height: 1.25; color: var(--ink); }
  .pipeline-node > span:last-child { font-size: 12.5px; line-height: 1.4; color: var(--ink-soft); }

  .picker { display: flex; flex-wrap: wrap; gap: 8px; margin-bottom: 18px; }
  .picker button { min-height: 44px; padding: 0 18px; border: 1px solid var(--line); border-radius: 999px; background: transparent; color: var(--ink-soft); font-weight: 600; transition: border-color .2s ease, background-color .2s ease, color .2s ease; }
  .picker button:hover { border-color: var(--line-strong); color: var(--ink); }
  .picker button[aria-pressed='true'] { background: var(--saffron); border-color: var(--saffron); color: var(--on-saffron); }

  /* Side-by-side scorecard above head-to-head duel. */
  .duel-scorecard { display: grid; grid-template-columns: 1fr 1fr; gap: 14px; margin-bottom: 16px; }
  .score-side { display: grid; gap: 10px; padding: 16px 20px; border: 1px solid var(--line); border-radius: 16px; background: var(--wine-deep); }
  .score-side:first-child { background: var(--wine-raised); border-color: color-mix(in srgb, var(--glass-rose) 35%, var(--line)); }
  .score-head { display: flex; justify-content: space-between; align-items: baseline; flex-wrap: wrap; gap: 8px; }
  .score-head strong { font-family: var(--display); font-stretch: 78%; font-size: 22px; }
  .score-head span { font-size: 13px; color: var(--ink-soft); font-variant-numeric: tabular-nums; }
  .score-bar { display: flex; height: 10px; gap: 2px; border-radius: 999px; overflow: hidden; background: var(--line); }
  .score-bar i { display: block; height: 100%; }
  .score-bar .seg-good { background: var(--glass-emerald); }
  .score-bar .seg-warn { background: var(--glass-saffron); }
  .score-bar .seg-bad { background: var(--glass-rose); }
  .score-bar .seg-none { background: #4a2335; }

  .duel { border: 1px solid var(--line); border-radius: 20px; background: var(--wine-deep); overflow: hidden; }
  .duel-head, .duel-row { display: grid; grid-template-columns: 170px minmax(0, 1fr) minmax(0, 1fr); }
  .duel-head p, .duel-row > * { padding: 16px 20px; min-width: 0; overflow-wrap: anywhere; }
  .duel-head { border-bottom: 1px solid var(--line-strong); }
  .duel-head p { font-family: var(--display); font-stretch: 78%; font-size: 28px; font-weight: 700; line-height: 1.1; }
  .duel-head small { display: block; margin-top: 4px; font-family: var(--body); font-stretch: normal; font-size: 13px; font-weight: 400; color: var(--ink-faint); }
  .duel-head a { display: inline-flex; align-items: center; gap: 8px; }
  .duel-head a:hover { text-decoration: underline; text-underline-offset: 5px; }
  .duel-head a .icon { width: 15px; height: 15px; }
  .me-name, .duel-row .duel-cell:nth-child(2) { background: var(--wine-raised); }
  .duel-row { border-bottom: 1px solid var(--line); }
  .duel-row:last-child { border-bottom: 0; }
  .duel-label { font-size: 13px; font-weight: 500; color: var(--ink-faint); }
  .duel-cell { display: grid; gap: 8px; align-content: start; font-size: 15px; line-height: 1.5; color: var(--ink-soft); }
  .rating-pill { display: inline-flex; align-items: center; gap: 7px; width: fit-content; padding: 3px 10px; border-radius: 999px; font-size: 12px; font-weight: 600; }
  .rating-pill .mark { margin-right: 0; width: 8px; height: 8px; }
  .rating-pill.good { background: #1f3a34; color: #bfe9d3; }
  .rating-pill.warn { background: #3f2f17; color: #fce0a2; }
  .rating-pill.bad { background: #4d1f2c; color: #ffc9d2; }

  .mark { display: inline-block; width: 10px; height: 10px; margin-right: 9px; vertical-align: .05em; }
  .mark.good { border-radius: 50%; background: var(--glass-emerald); box-shadow: 0 0 10px var(--glass-emerald); }
  .mark.warn { border-radius: 2px; background: var(--glass-saffron); }
  .mark.bad { border-radius: 1px; background: var(--glass-rose); transform: rotate(45deg) scale(.85); }
  .mark.none { width: 10px; height: 2px; border-radius: 2px; background: var(--ink-faint); vertical-align: middle; }

  .verdict { margin-top: 16px; padding: 28px; border: 1px solid var(--line); border-radius: 20px; }
  .verdict-summary { max-width: 72ch; font-size: 18px; }
  .verdict-cols { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 28px; margin-top: 24px; }
  .verdict h3, .stand h3 { font-size: 22px; margin-bottom: 10px; }
  ul { margin: 0; padding-left: 18px; display: grid; gap: 6px; color: var(--ink-soft); }
  .legend { display: flex; flex-wrap: wrap; gap: 8px 22px; margin-top: 16px; font-size: 14px; color: var(--ink-faint); }

  .all-scroll { position: relative; overflow-x: auto; border: 1px solid var(--line); border-radius: 20px; background: var(--wine-deep); }
  table { width: 100%; border-collapse: collapse; text-align: left; font-size: 15px; line-height: 1.5; }
  .all { min-width: 1720px; font-size: 14px; }
  .all th, .all td { padding: 18px; border-bottom: 1px solid var(--line); vertical-align: top; }
  .all thead th { font-family: var(--display); font-stretch: 78%; font-size: 22px; line-height: 1.1; }
  .all thead th a:hover { text-decoration: underline; text-underline-offset: 5px; }
  .all thead small { display: block; margin-top: 4px; font-family: var(--body); font-stretch: normal; font-size: 13px; font-weight: 500; color: var(--ink-faint); }
  .all tbody th { position: sticky; left: 0; z-index: 1; width: 130px; background: var(--wine-deep); font-size: 13px; font-weight: 500; color: var(--ink-faint); }
  .all td { color: var(--ink-soft); }
  .all .me { background: var(--wine-raised); color: var(--ink); }
  tbody tr:last-child > * { border-bottom: 0; }
  .fineprint { margin-top: 16px; font-size: 14px; color: var(--ink-faint); }

  .stand { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 16px; }
  .stand > div { min-width: 0; overflow-wrap: anywhere; padding: 28px; border: 1px solid var(--line); border-radius: 20px; background: var(--wine-deep); }
  .stand h3 { display: flex; align-items: center; gap: 12px; }
  .stand h3::before { content: ""; flex: none; width: 10px; height: 10px; border-radius: 50%; background: var(--glass-emerald); box-shadow: 0 0 12px var(--glass-emerald); }
  .stand .trail h3::before { border-radius: 1px; background: var(--glass-rose); box-shadow: none; transform: rotate(45deg) scale(.85); }

  .sources { padding-bottom: clamp(56px, 8vw, 112px); }
  .sources h2 { font-size: clamp(1.8rem, 3vw, 2.6rem); margin-bottom: 16px; }
  .sources p { max-width: 72ch; color: var(--ink-soft); }
  .sources a { text-decoration: underline; text-underline-offset: 4px; }
  .sources ul { display: flex; flex-wrap: wrap; gap: 6px 22px; margin-top: 16px; padding: 0; list-style: none; }

  @media (prefers-reduced-motion: no-preference) {
    .pillar-stack { animation: pillar-rise .85s var(--ease-out) both; animation-delay: calc(.12s + var(--i) * 65ms); transform-origin: bottom; }
  }
  @keyframes pillar-rise { from { transform: scaleY(.25); opacity: 0; } }

  @media (max-width: 1120px) {
    .pipeline-row { grid-template-columns: 1fr; }
    .pipeline-stages { grid-template-columns: repeat(auto-fit, minmax(min(100%, 160px), 1fr)); }
  }
  @media (max-width: 900px) {
    .peers-hero { grid-template-columns: 1fr; }
    .hero-glass { height: 260px; padding-top: 28px; }
    .hero-facts { grid-template-columns: repeat(2, minmax(0, 1fr)); }
    .families, .reasons, .verdict-cols, .stand, .duel-scorecard { grid-template-columns: 1fr; }
    .duel-head, .duel-row { grid-template-columns: 1fr 1fr; }
    .duel-head > span, .duel-label { grid-column: 1 / -1; }
    .duel-head > span { display: none; }
    .duel-label { padding-bottom: 0 !important; }
  }
  @media (max-width: 520px) {
    .hero-glass { gap: 4px; padding: 38px 14px 12px; }
    .pillar-name { font-size: 11px; }
    .duel-head, .duel-row { grid-template-columns: 1fr; }
  }
</style>
