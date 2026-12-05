# Shiraz Architecture & Technical Specification

> **Repository version:** `0.363.2` · **License:** `GPL-3.0-only` · **Platforms:** Linux (`x86_64`, `aarch64`), macOS (`arm64` Apple Silicon, exp.), Windows (`x64`, `arm64`, foundation)

This directory is the canonical engineering specification for **Shiraz** (`codes/shiraz-core`). It documents every subsystem, wire protocol, database schema, native bridge, Java runtime component, build/packaging flow, and known limitation verified directly from source—serving both as contributor reference and as the exact behavioral specification for incremental Rust migration ([Rust Refactor Blueprint](rust-refactor-blueprint.md)).

---

## 1. System Overview

Shiraz executes unmodified Android APKs directly on native desktop and mobile Linux hosts without booting an Android OS image, virtual machine, LXC container, kernel Binder driver, or GTK stack. It pairs a host control plane (APK inspection, package registry, multi-process service broker, warm ART standby daemon, and OS sandbox) with standalone **ART**, an Android API 35 Java framework subset, and native host adapters (SDL2, EGL/GLES, Vulkan, Skia Ganesh, PipeWire/ALSA/CoreAudio/WASAPI, FFmpeg/VideoToolbox/Media Foundation).

```mermaid
flowchart TD
    APK["Unmodified APK / Native Split"] --> INSPECT["Host Control Plane (src/shiraz): APK Inspect, AXML/ARSC, Registry SQLite, F-Droid"]
    INSPECT --> DAEMON["ShirazDaemon & HostSession: AOT Cache, MemoryWarmer, WarmArtPool, Sandbox"]
    DAEMON -->|"AF_UNIX SEQPACKET + SCM_RIGHTS or direct/sandboxed spawn"| ART["Standalone Host ART (dalvikvm): boot.art + framework.odex + app.odex"]
    ART <-->|"1ZHS 12B framed AF_UNIX (SHIRAZ_BROKER_FD)"| BROKER["ServiceBroker & Schedulers: Services, Receivers, Jobs, Sync, Accounts, PendingIntent"]
    ART --> JAVA["Java Runtime & Android API 35 Layer: java/shiraz/runtime + java/android (4,445 classes)"]
    JAVA -->|"JNI + LD_PRELOAD + Bionic / Guest Loaders"| NATIVE["Native Bridges & 15 NDK Libraries (native/): SDL2, Skia Ganesh, EGL/Vulkan, Audio, Media, SQLite"]
    NATIVE --> HOST["Host OS: Linux Wayland/X11 + GBM/DMA-BUF | macOS Metal/ANGLE | Windows Win32/DXGI"]
    COMP["Companion Surfaces: go-wasm Builder | go-server WebRTC | SwiftUI Launcher"] --> INSPECT
    COMP --> DAEMON
```

---

## 2. Specification Index

| # | Document | Subsystems Covered | Primary Source Roots |
|---|---|---|---|
| **01** | [APK Inspection & Package Registry](apk-and-package-registry.md) | Bounded ZIP/DEX inspection, AXML `BinaryXml` & `resources.arsc` `ResourceTable`, manifest flag normalization, icon extraction, APK v1/v2/v3 signing & `apksig` verification, ELF ABI/symbol scanning, SQLite `PackageRegistry` (`user_version=20`, 19 tables, UIDs `10000–19999`), F-Droid client | `src/shiraz/{apk,manifest,android_attributes,manifest_flags,app_icon,framework_resources,apk_signer,apk_verifier,elf,native_payload,package_registry,installed,fdroid}.py` |
| **02** | [Runtime Launch, Warm Pool & AOT Cache](runtime-launch-and-warm-pool.md) | ART command construction, `HostSession` supervision, Zygote-style `WarmArtPool` (`SOCK_SEQPACKET` + `SCM_RIGHTS`), persistent AOT cache (`boot.art`, framework/warm-pool/app `.odex`), `MemoryWarmer`, `ShirazDaemon` (`control.sock` + `status.json`), NixOS `stub-ld` self-healing (`nix_env.py`), BIG-core & GPU boosts, fast CLI IPC, XDG/macOS/Win32 launchers | `src/shiraz/{runtime,host_session,host_control,app_worker,process_control,launch_settings,foreground_admission,warm_pool,aot_cache,spectre_daemon,nix_env,cli,__main__,desktop_install,platform_paths,architecture,host_layout,darwin_app,darwin_maps}.py`, `WarmPoolRunner.java`, `native/warm_pool.cpp` |
| **03** | [Service Broker & Background IPC](service-broker-and-background-ipc.md) | `ServiceBroker` (~40 JSON ops), `1ZHS` socketpair framing, dedicated `Service`/`Receiver`/`Job` worker lifecycles, `JobScheduler` constraints/backoff/recovery, `SyncAdapter` dispatcher, `AccountManager` store & watchers, `PendingIntent` store & callback relay | `src/shiraz/{service_broker,broker_wire,service_*,live_receiver,dynamic_receivers,receiver_*,job_*,sync_*,account_*,authenticators,pending_intent_*}.py` |
| **04** | [Security Model & Sandboxing](security-and-sandboxing.md) | Threat model vs Android SELinux, `SandboxPolicy`, Linux Landlock LSM v1–v3 + `PR_SET_NO_NEW_PRIVS` + seccomp-BPF (`--no-network`/`--no-internet`), macOS Seatbelt SBPL & entitlements, Windows Job Object + Restricted Token, `HostTlsProvider`/`HostNetworkPolicy` (`networkSecurityConfig` + SPKI pinning), capture permission leases, `commit_guard.py` | `SECURITY.md`, `src/shiraz/{sandbox,sandbox_exec}.py`, `native/sandbox_linux.cpp`, `native/{darwin,win32}/`, `java/shiraz/runtime/Host*Policy/Tls/Trust*`, `scripts/commit_guard.py` |
| **05** | [Native Graphics, Presentation & Media](native-graphics-and-media.md) | SDL2 window/input/IME/HiDPI presentation, Skia Ganesh vs software Canvas, 4-slot `ANativeWindow` mailbox queue, zero-copy swapchains (GBM/DMA-BUF, IOSurface/Metal, DXGI), `egl_shim` & `ndk_vulkan`, Fontconfig/CoreText/DirectWrite + HarfBuzz/ICU text shaping, AAudio/OpenSL ES/SoundPool, FFmpeg/VideoToolbox/Media Foundation, MP4/WAV mux/demux, eSpeak-NG TTS, Camera2 | `native/{presentation,gpu,bitmap,text,path,image,ripple,shared_frame,egl_shim,ndk_vulkan,hardware_buffer,surface_texture,native_window,image_reader,from_surface,jni_surface,ndk_surface_control,gles*,choreographer,sync_fence,ndk_aaudio,opensles,audio*,playback,capture,video_codec,opus_codec,media_*,ndk_media_container,ndk_openmaxal,ndk_amidi,ndk_imagedecoder,ndk_camera2,speech*}.cpp`, `include/shiraz/`, `native/{darwin,win32}/` |
| **06** | [Core NDK, Guest Loaders & ART Patches](native-ndk-and-guest-loaders.md) | 15 API 35 NDK libraries (887 audited C symbols), `LD_PRELOAD` platform symbol model, Bionic linker shims, `AParcel`/`AIBinder`, `ASharedMemory`, `ALooper`, SQLite, Resources/Assets, Digitalis ARM64-on-`x86_64` proxies, macOS `MAP_JIT` & Win32 guest ELF loaders, categorized catalog of all `patches/` | `native/{resources,ndk_assets,ndk_configuration,ndk_binder,ndk_input,ndk_icu,ndk_log,ndk_native_activity,ndk_nnapi,ndk_system_services,system_fonts,android_*,sqlite,looper,shared_memory,fds,file_observer,host_process,ipc_*,notifications,power,sensors,trace,digitalis_*}.*`, `include/shiraz/darwin/guest/`, `native/{darwin,win32}/`, `patches/` |
| **07** | [Java Runtime & Android Framework](java-framework-and-runtime.md) | `shiraz.runtime.*` execution engine (`ActivityRunner`, `ActivityStack`, `HostContext`, `ServiceRunner`, `ReceiverRunner`, `JobRunner`, `ProviderHost`, `HostPackageManager`, `HostPreferences`, `DrawableXml`, `DialogOverlay`), 4,445 Android API 35 classes across 49 areas, pure-Java `WebView` (`ShirazWebDom` + `ShirazJsEngine`), `optional-java/` | `java/shiraz/`, `java/android/`, `java/com/android/`, `java/java/`, `java/javax/`, `optional-java/` |
| **08** | [Companions, Build, Packaging & Testing](companions-build-and-testing.md) | `go-wasm` Browser Builder (`SHIRAZ01` AppImage, `SHIRAZFP` Flatpak/OSTree/GVariant), `go-server` WebRTC streamer, macOS SwiftUI `ShirazLauncher`, `Makefile`/`mk/`/`flake.nix`, CI workflows, linters, 777-file test suite, smoke harnesses, Android API Probe | `go-wasm/`, `go-server/`, `macos/Launcher/`, `packaging/`, `landing/`, `Makefile`, `mk/`, `flake.nix`, `.github/workflows/`, `scripts/`, `tests/` |
| **09** | [Rust Refactor Blueprint](rust-refactor-blueprint.md) | Self-contained `rust/` Cargo workspace layout (`rust/crates/{core,apk,host,runtime,packaging,ffi}/` + `rust/apps/` + `rust/tests/parity/`), keeping all existing repository files untouched across Parts 1–8, with deferred Part 9 cutover and Step-2 planner + worker protocol | Cross-cutting refactor plan for Step 2 |

### Related Existing Guides
- [Documentation Index](../README.md) · [Development Guide](../DEVELOPMENT.md) · [Cross-Platform Architecture](../cross_platform.md)
- [Framework APIs Goal](../framework_final_goal.md) · [NDK Libraries Goal](../ndk_final_goal.md) · [Missing Android Libraries](../MISSING_ANDROID_LIBRARIES.md)
- [macOS Goal](../macos_final_goal.md) · [Windows Goal](../windows_final_goal.md) · [Tested Applications](../tested.md)
- [Browser Builder](../BUILDER.md) · [Web Runner](../WEB.md) · [AI Contributing](../AI_CONTRIBUTING.md) · [Security Policy](../../SECURITY.md)

---

## 3. Codebase Inventory Summary

| Layer | Directory | Language(s) | Scale | Role |
|---|---|---|---|---|
| Host control plane & tooling | `src/shiraz/` | Python 3 | ~72 files, ~21,740 LOC | APK/AXML/ARSC inspection, SQLite registry, ServiceBroker, Job/Sync schedulers, ART launcher, WarmArtPool, AOT cache, SpectreOS daemon, NixOS loader, sandbox, CLI |
| Native host & NDK bridges | `native/`, `include/` | C++17 / C11 / ObjC++ | ~85 core files (~32,820 LOC) + `darwin/` + `win32/` + headers | 15 NDK libs (887 symbols), SDL2 presentation, Skia Ganesh, EGL/GLES/Vulkan, audio/media, SQLite, IPC, Landlock, Digitalis proxies, Darwin/Win32 guest ELF loaders |
| Java runtime & Android APIs | `java/`, `optional-java/` | Java 8 bytecode (ART) | 2,672 `.java` files (4,445 API 35 classes across 49 areas) | `shiraz.runtime.*` lifecycle engine, `android.*` framework, pure-Java `WebView`/`ShirazWebDom`/`ShirazJsEngine`, optional legacy Apache HTTP |
| Browser packager | `go-wasm/` | Go (WASM) + JS | ~15 source files | In-browser AppImage (`SHIRAZ01`) and Flatpak/OSTree (`SHIRAZFP`) assembly |
| Web streaming host | `go-server/` | Go | ~10 source files | Headless APK execution + WebRTC VP8/DataChannel browser streaming |
| macOS desktop app | `macos/Launcher/` | SwiftUI / Swift | SwiftPM package | Native Apple Silicon APK shelf, console, icon badging, Dock integration |
| Runtime patches | `patches/` | Unified diff | ~57 patch files | Standalone ART (Linux/Darwin/TLS/resources), Bionic linker, SDL2 fixes |
| Build, packaging & tests | `Makefile`, `mk/`, `scripts/`, `tests/`, `packaging/` | Make, Nix, Python, Java, C++ | 777 test files + smoke & audit scripts | Dependency bootstrap, multi-OS builds, API/NDK audits, Android API Probe, regression & CI checks |

---

## 4. Cross-Cutting Wire Protocols & Storage Formats

Every binary/IPC/storage boundary that must stay byte-compatible across Python, Java, C++, Go, and Rust components is cataloged below:

| Protocol / Format | Magic / Framing | Producers ↔ Consumers | Spec |
|---|---|---|---|
| **WarmPool handoff** | `AF_UNIX` `SOCK_SEQPACKET`, `READY\n`, big-endian `u32` lengths + `SCM_RIGHTS` `[broker_fd, stdout_fd, stderr_fd]` | `warm_pool.py` ↔ `native/warm_pool.cpp` / `WarmPoolRunner.java` | [Spec 02](runtime-launch-and-warm-pool.md) |
| **Daemon control IPC** | Newline-delimited JSON on `$XDG_RUNTIME_DIR/shiraz/control.sock` + atomic `status.json` | Wisp / `shiraz-ctl` / `shiraz-launch` ↔ `spectre_daemon.py` | [Spec 02](runtime-launch-and-warm-pool.md) |
| **Launcher session IPC** | Newline-delimited JSON (`protocol: 1`, 4096 B cap) over stdin/stdout (`serve-session`) | `go-server` / macOS `ShirazLauncher` ↔ `host_control.py` | [Spec 02](runtime-launch-and-warm-pool.md), [Spec 08](companions-build-and-testing.md) |
| **ServiceBroker IPC (`1ZHS`)** | 12-byte LE header (`1ZHS` + flags + payload len + fd count) + `SCM_RIGHTS` + peer creds | `ServiceBrokerClient.java` / `native/ipc_channel.cpp` ↔ `service_broker.py` | [Spec 03](service-broker-and-background-ipc.md), [Spec 06](native-ndk-and-guest-loaders.md) |
| **BinderTransport RPC** | 40-byte big-endian Unix `SOCK_SEQPACKET` frame + `SCM_RIGHTS` | `BinderTransport.java` ↔ `ServiceRunner` / `ActivityRunner` | [Spec 07](java-framework-and-runtime.md) |
| **Package Registry DB** | SQLite `registry.sqlite` (`PRAGMA user_version = 20`, 19 tables, 5 triggers, `flock` leases) | `package_registry.py`, `job_store.py`, `account_store.py`, `pending_intent_store.py` | [Spec 01](apk-and-package-registry.md), [Spec 03](service-broker-and-background-ipc.md) |
| **App Metadata & Prefs** | Java `Properties.load` (`application.properties`), binary `.spr` (`0x53505231` atomic fsync) | `runtime.py` ↔ `ActivityRunner.java` / `HostPreferences.java` | [Spec 01](apk-and-package-registry.md), [Spec 07](java-framework-and-runtime.md) |
| **Shared Frame & Embed** | `SHZFRAM1` (`0x53485a4652414d31`) sealed memfd, `SHZF` (`0x465a4853`) 4 KiB header + BGRA mmap, `SHB1` (`0x53484231`) DMA-BUF | `native/shared_frame.cpp`, `presentation.cpp`, `hardware_buffer.cpp` ↔ `go-server` / `ShirazLauncher` | [Spec 05](native-graphics-and-media.md), [Spec 08](companions-build-and-testing.md) |
| **AppImage / Flatpak Bundles** | `SHIRAZ01` 48 B trailer (SHA-256 + `u64` size + magic); `SHIRAZFP` header + OSTree static-delta (`0xE5890001`) | `scripts/build_{appimage,flatpak}.py` & `go-wasm/` ↔ AppImage launcher / Flatpak | [Spec 08](companions-build-and-testing.md) |

---

## 5. Key Architectural Constraints & Known Cross-Cutting Gaps

1. **Python control-plane bottlenecks & duplication:** ~21.7k LOC in `src/shiraz/` causes high cold CLI/daemon startup latency on mobile ARM64, blocks native Windows execution via POSIX `fcntl.flock` and `SCM_RIGHTS` assumptions, and duplicates AXML/ARSC/OSTree parsing between Python and `go-wasm`.
2. **Sandbox vs. WarmArtPool trade-off:** `HostSession._start` currently disables `direct_launch` (and `WarmArtPool`) whenever `settings['sandbox']` is `True`, forcing sandboxed launches through a cold `app_worker.py` + `sandbox_exec.py` Python subprocess chain.
3. **NDK & Framework depth vs. breadth:** All 4,445 API 35 classes and 15/15 NDK libraries (887 symbols) are present and audited, but hardware/system-server domains (`AMediaCodec`, `AMediaDrm`, `camera2ndk`, sensors, `OpenMAXAL`, cross-process `libbinder_ndk`, `isolatedProcess` services) fail explicitly or remain bounded in-process models.
4. **Windows & macOS maturity:** Linux is the primary platform (`x86_64`, `aarch64`); Apple Silicon macOS is active/interactive (`-Xint`, ANGLE/Metal, `MAP_JIT` guest loader) with JIT and hardened signing open; Windows has verified Win32 presentation/DXGI/WASAPI/Vulkan foundations, while live Win32 `libart.dll`, full guest `dlopen`, and 11/15 NDK DLL targets remain open.
5. **Security boundary:** Default-on OS sandboxing confines writes to app data/cache/temp directories, but does not provide Android's per-UID/SELinux kernel isolation or block shared `/tmp`/`XDG_RUNTIME_DIR` access; Linux `rlimit` enforcement and Win32 `CreateRestrictedToken` wiring remain open.
