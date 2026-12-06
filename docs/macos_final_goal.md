# Shiraz on macOS: final goal (native path)

This document defines what "Shiraz runs natively on macOS" means and lists every
host API that must be implemented natively to get there. It is the acceptance
target for the `feat/macos` work. Status boxes are updated as work lands; a box
is only ticked after the item is verified on a Mac, not when code compiles.
`[~]` means partly verified; the "Verified on macOS" section names the part.

## Decision and scope

- **Native only.** Shiraz runs as an ordinary macOS process. No virtual machine,
  Hypervisor.framework guest, Virtualization.framework micro-VM, container, or
  remote host. The Linux core rules in [AGENTS.md](../AGENTS.md) apply unchanged.
- **Metal is the GPU API.** App GLES runs on ANGLE's Metal backend, Shiraz's own
  canvas and composition run on Skia Ganesh-Metal, and buffers are IOSurfaces.
- **Apple Silicon (arm64) first.** `arm64-v8a` APK native code is the host ISA
  and runs without instruction translation. Intel Macs, `armeabi-v7a` (Apple
  Silicon has no AArch32) and `x86`/`x86_64` APK libraries are out of scope and
  must fail with an explicit error.
- **Baseline OS:** macOS 15 or later. Some items need newer releases and are
  marked (for example KosmicKrisp Vulkan needs macOS 26).
- **Same acceptance as Linux.** OsmAnd+ is the first target and must be fully
  functional through a real interactive walkthrough, with measured cold and warm
  startup, interactive portrait/landscape resizing, and persistence across
  restart. F-Droid apps follow only after OsmAnd+.

## Host facts that shape the design

Measured on an Apple M2 Pro running macOS 27.2:

| Fact | Consequence |
|---|---|
| Page size is 16 KiB. | ART's `kPageSize` is a compile-time 16384 on darwin-arm64 (`runtime.cc` checks it against `sysconf(_SC_PAGE_SIZE)` at startup). 4 KiB-aligned APK `.so` segments must be copy-loaded, not mapped from the file. |
| Nothing can be mapped below 4 GB (arm64 binaries need a hard 4 GB `__PAGEZERO`). | The Java heap lives in a fixed 4 GiB window at `0x10000000000`; a 32-bit reference is the low half of the address and decodes as `base | ref` (0 stays null). |
| The kernel rewrites `tpidr_el0` on context switch (a written value reverts to the kernel's CPU id). | Bionic-ABI code that reads `tpidr_el0` for TLS (stack guard, ELF TLS, GL slots) cannot run unmodified; the loader must rewrite those instructions. |
| RWX memory requires `MAP_JIT` plus per-thread `pthread_jit_write_protect_np`; plain RWX `mmap`/`mprotect` fails. | ART JIT and the ELF loader share one executable-memory allocator. |
| Apple arm64 ABI differs from AAPCS64: variadic arguments on the stack, `char*` `va_list`, 64-bit `long double`, signed `char`, caller-extended narrow arguments, `x18` reserved. | Every bionic-to-libSystem crossing goes through a thunk; variadic and `va_list` functions need hand-written argument marshalling. |
| `UNUserNotificationCenter` aborts in an unbundled process. | Notifications, location and camera permissions require a real `.app` bundle with `CFBundleIdentifier` and usage strings. |

## Target architecture

```
Shiraz.app (signed, hardened runtime, allow-jit)
└─ Contents/MacOS/Shiraz: embedding launcher, JNI_CreateJavaVM on thread 0
   ├─ ART (Mach-O, darwin-arm64) + unchanged boot DEX + shiraz-framework.jar
   ├─ Shiraz host libraries (Mach-O): platform layer over libSystem/AppKit/Metal
   ├─ Guest ELF loader (ART NativeBridge hook)
   │    APK lib/arm64-v8a/*.so → copy-load, rewrite tpidr_el0, bind imports
   │    bionic libc/libm/libdl personality → libSystem thunks
   │    libEGL/libGLESv*/libandroid/libOpenSLES/libvulkan → Shiraz host libraries
   └─ Presentation: SDL Cocoa window → CAMetalLayer
        Skia Ganesh-Metal canvas ← IOSurface textures from app GLES (ANGLE-Metal)
        NSView displayLink → Choreographer
```

## APIs to implement natively

Difficulty: **L** low, **M** medium, **H** high, **X** research-level.

### 1. Runtime hosting (ART on darwin-arm64)

| Status | Item | Repo / source | macOS implementation | Diff |
|---|---|---|---|---|
| [~] | ART builds as Mach-O for darwin-arm64 | `context/art_standalone`, `patches/art-darwin-*.patch`, `scripts/bootstrap_darwin.py` | Apple clang build of ART, libartbase, libdexfile, libnativehelper, libcore natives; Mach-O macros in arm64 `.S` files (underscore prefix, `.private_extern`, no `.type`/`.size`); static `.set` alias tables for asm-to-C symbols; `patches/art-darwin-mterp.patch` runs the ARM64 assembly `mterp` interpreter with `0x10000000000` heap-ref decompression (`make macos-mterp-smoke`). Release libart only | X |
| [x] | Page size | `art/libartbase/base/globals.h`, `runtime.cc` | `kPageSize` is `constexpr 16384` on darwin-arm64; monitor-pool chunks stay 4 KiB; stack-overflow gaps 16 KiB | X |
| [~] | Heap above 4 GB | `mem_map.cc`, `mirror/object_reference.h`, `lock_word.h` | `MemMap::Init` reserves `[0x10000000000, +4 GiB)` with `mach_vm_allocate(VM_FLAGS_FIXED)`; `low_4gb` maps come from that window; references decode as `base | ref`; forwarding addresses are window-relative. Boot images (`ART_BASE_ADDRESS`) and compiled code are not adapted yet | X |
| [x] | Executable memory | `jit_code_cache.cc`, `mem_map.cc`, `utils.cc`, `patches/art-darwin-jit-remap-fault.patch` | Contiguous reserve-and-trim + `MemMap::MapAnonymousJit` (`MAP_JIT`, no `MAP_FIXED`), nested thread-local `pthread_jit_write_protect_np`, and `sys_icache_invalidate`; verified live on Apple Silicon in both normal and Hardened Runtime `allow-jit` modes (`make macos-art-jit-remap-fault-check`) | H |
| [~] | Fault handling | `fault_handler.cc`, `fault_handler_arm64.cc`, `patches/art-darwin-jit-remap-fault.patch` | Darwin `SIGSEGV`/`SIGBUS` registration and ARM64 `ucontext_t` (`__ss.__pc/__sp/__lr/__x[0]`, `__es.__far`) `NullPointerHandler`/`StackOverflowHandler` trampoline redirection verified live (`make macos-art-jit-remap-fault-check`); `libsigchain` two-level namespace interposition and compiled-code implicit fault checks remain open | H |
| [x] | Memory remap | `art/libartbase/base/mem_map.h`, `mem_map.cc`, `patches/art-darwin-jit-remap-fault.patch` | `MemMap::kCanReplaceMapping = true` and `MemMap::ReplaceWith` via `mach_vm_remap(VM_FLAGS_FIXED \| VM_FLAGS_OVERWRITE, copy=FALSE)` across both general and low-4 GiB heap-window mappings; verified live (`make macos-art-jit-remap-fault-check`) | M |
| [~] | Interpreter-only first, JIT next, AOT last | `oat_file.cc`, `patches/art-darwin-mterp.patch`, `scripts/package_aot.py`, `src/shiraz/warm_pool.py`, `src/shiraz/spectre_daemon.py`, `scripts/benchmark_startup.py` | ARM64 assembly `mterp` (`-Xint`) runs live with `WarmArtPool` standby wired into `HostSession` and `ShirazDaemon` (Wave 7 `scripts/benchmark_startup.py` Metal/`skia-ganesh` first-frame medians: `2048` `406.46 ms` standby vs `2,560.15 ms` cold / `1,119.99 ms` warm; `F-Droid` `1,711.07 ms` vs `2,896.66 ms` / `2,627.69 ms`; `OsmAnd+` `4,575.33 ms` vs `10,978.10 ms` / `9,832.26 ms`, `0` failures); building `libart-compiler.so` JIT compiler and AOT OAT files remain open | H |
| [x] | Embedding launcher | `packaging/macos_app_run.cpp`, `scripts/build_macos_app.py`, `tests/darwin/main_thread_rule_test.cpp` | Native Mach-O `.app` main executable (`shiraz-app`), `_NSGetExecutablePath`, `JNI_CreateJavaVM` + `ActivityRunner` on primordial thread 0, `@rpath` dylib lookup, refuses `DYLD_INSERT_LIBRARIES`, verified in bundled & sidecar modes (`make macos-embedding-launcher-check`) | M |
| [x] | TLS trust store | `patches/art-host-trust-store.patch`, `native/darwin/trust.cpp`, `java/shiraz/runtime/HostTrustProvider.java` | Security.framework (`SecTrustCopyAnchorCertificates`) wired into Darwin ART via `HostTrustProvider` + `wolfJSSE` + `okhttp` (`make network-trust-smoke` 32/32, `make network-policy-smoke`, `make network-probe-smoke` 40/40, and live HTTPS index fetch in OsmAnd+) | M |
| [x] | Library name suffix | libcore `jvm_md.h`, `Runtime.java` | Keep `JNI_LIB_SUFFIX` as `.so` so `System.loadLibrary` finds APK `libfoo.so` | L |

### 2. Guest ELF loader and bionic ABI personality

The Darwin counterpart of ATL `bionic_translation`. ELF parsing, relocation and
symbol lookup are reusable; the host-facing layer is new.

| Status | Item | macOS implementation | Diff |
|---|---|---|---|
| [ ] | ELF loading on 16 KiB pages | Copy `PT_LOAD` segments into anonymous memory (bionic 16 KiB compat-mode layout rules), apply relocations, then flip to RX (or `MAP_JIT`); honour `GNU_RELRO` with per-page Bionic 16 KiB compat for non-executable RELRO boundary pages shared with mutable `.data`/`.bss` (`relro_boundary_fixture.c`, `make macos-guest-shared-page-check`); reject non-arm64 ELF | H |
| [ ] | TLS register | Rewrite every `mrs/msr xN, tpidr_el0` in loaded executable segments into a branch to a stub returning a per-thread bionic TLS block (host thread-local); detect and refuse code that generates such instructions at run time | X |
| [ ] | Raw syscalls | Scan for and trap `svc #0` (Linux numbering in `x8`); route known syscalls to libSystem, fail others explicitly | H |
| [ ] | Variadic and `va_list` thunks | Assembly thunks for `printf`/`scanf` families, `open`, `openat`, `fcntl`, `ioctl`, `syscall`, `prctl`, `execl*`; AAPCS64 `va_list` struct → Darwin `char*` | H |
| [ ] | Narrow-argument extension | Sign/zero-extend `char`, `short`, `bool` arguments in thunks (AAPCS64 leaves upper bits undefined) | M |
| [ ] | `long double` | binary128 `*l` math and conversions via compiler-rt `__*tf3` plus quad-precision libm | M |
| [ ] | errno | Darwin → Linux errno numbers, written to a bionic-ABI `__errno()` location | M |
| [ ] | Signals | Linux ↔ Darwin signal numbers, `sigaction` flag translation, `siginfo_t`/`ucontext_t` translation for guest handlers, no real-time signals | H |
| [ ] | Flags and constants | `O_*`, `MAP_*`, `PROT_*`, `AT_*`, `F_*`, `SOCK_*`, `MSG_*`, `SO_*`, `SCHED_*`, `CLOCK_*` (Linux `MONOTONIC` & `MONOTONIC_RAW` → `CLOCK_UPTIME_RAW`, `BOOTTIME` → Darwin `MONOTONIC`, plus `MONOTONIC_COARSE`, `REALTIME_COARSE`, `PROCESS_CPUTIME_ID`, `THREAD_CPUTIME_ID` for readable clock queries; `make macos-guest-sync-check`) | M |
| [ ] | Struct layouts | `stat`/`stat64`, `dirent`, `statfs`, `sockaddr` (`sa_len`, `AF_INET6` 10 ↔ 30), `addrinfo`, `msghdr`/`cmsghdr`, `timespec`, `rlimit`, `utsname`, `termios`, `pollfd`, `epoll_event` | H |
| [ ] | pthread objects | Out-of-line host objects for `pthread_mutex_t`/`cond_t`/`rwlock_t`/`once_t`/`key_t` (size and value differences); thread naming applied from the target thread; `pthread_setschedprio` emulation | H |
| [ ] | Linux-only calls used by apps | `epoll_*` → kqueue, `eventfd` → pipe/`EVFILT_USER`, `timerfd` → `EVFILT_TIMER`, `memfd_create` (libc export + Linux syscall `279` → unlinked `shm_open` + `FD_CLOEXEC`, `fstat` `S_IFREG` normalization, verified via `make macos-guest-procfs-memfd-check` & `sanitize-check`), `futex` → `os_sync_wait_on_address`, `prctl` subset, `getauxval`, `__system_property_get` | H |
| [ ] | malloc family | `malloc_usable_size` → `malloc_size`, `memalign` → `posix_memalign`, `mallopt`/`mallinfo` stubs | L |
| [ ] | Dynamic linker API | `dlopen`/`dlsym`/`dladdr`/`dl_iterate_phdr`/`android_dlopen_ext` over the loader's own module registry; ELF `.so` never reach dyld | M |
| [ ] | Debugger support | GDB JIT interface (`__jit_debug_descriptor` + `__jit_debug_register_code()` in `native/darwin/guest/gdb_jit.cpp`, default-visible in `libshiraz-guest.so`, emitting relocated ELF64 AArch64 symfiles in `Loader::link()` with RAII teardown; verified via `make macos-guest-gdb-jit-check` & `sanitize-check`) | M |
| [ ] | `/proc` and `/sys` views | Synthetic `/proc/self/maps`, `/proc/self/exe` + `/proc/<pid>/exe` (`readlink`/`readlinkat` + `_NSGetExecutablePath`), `/proc/cpuinfo`, and `/proc/meminfo` answers for guest `open`/`readlink`/`fstat` (`make macos-guest-procfs-memfd-check` & `sanitize-check`) | M |
| [ ] | NDK library map | All 15 guest libraries (`libc.so`, `libm.so`, `libdl.so`, `liblog.so`, `libz.so`, `libandroid.so`, `libEGL.so`, `libGLESv1_CM.so`, `libGLESv2.so`, `libGLESv3.so`, `libOpenSLES.so`, `libaaudio.so`, `libjnigraphics.so`, `libmediandk.so`, `libvulkan.so`) resolve to Shiraz host providers with validated callback bridges, 154 typed GLES2/3 exports (`guestegl_symbols.inc`), `AAsset_*` length/seek helpers, and explicit async-callback rejections (`make macos-guest-ndk-map-check`, `macos-guest-egl-check`, `macos-guest-asset-check`, `macos-guest-opensles-check`, `macos-live-vulkan-check`, plus unchanged `GGJ2025.apk` `libgodot_android.so` load) | M |
| [ ] | ART NativeBridge hook | Reuse `native/digitalis_bridge.cpp` shape; ARM64→ARM64 needs no register marshalling | M |

### 3. Graphics: presentation, canvas, EGL/GLES, buffers

| Status | Item | Repo files | macOS implementation | Diff |
|---|---|---|---|---|
| [x] | Window and layer | `native/presentation.cpp`, `native/darwin/metal_probe.mm`, `patches/sdl-cocoa-gles-layer-scale.patch` | SDL Cocoa window (`opengles2` ANGLE Metal or `metal` renderer), `CAMetalLayer` handle & backing scale reported via `darwin_window_metal_layer_info` (`SHIRAZ_METAL_LAYER handle=... scale=...`), `SHIRAZ_EGL_SURFACE match=1`, and live resize (`DarwinLiveResizeWatch`) verified (`make macos-metal-probe-check`, `macos-smoke`, `macos-smoke-gles2`, real APKs) | M |
| [x] | GPU capability probe | `native/presentation.cpp`, `native/darwin/metal_probe.mm` | `MTLCreateSystemDefaultDevice().name` (`SHIRAZ_GPU device=Apple M2 Pro vendor=Apple` under Metal; ANGLE GLES continues to report via `glGetString`; `make macos-metal-probe-check`) | L |
| [x] | Live resize | `native/presentation.cpp` | `SDL_AddEventWatch` callback (`DarwinLiveResizeWatch`) under `__APPLE__` repaints and resizes immediately on `SDL_WINDOWEVENT_RESIZED`/`SIZE_CHANGED`/`EXPOSED` during Cocoa modal live-resize loops (`test-presentation`, `shiraz-preview` Cocoa/Metal) | M |
| [x] | GPU canvas | `native/gpu.cpp`, `include/shiraz/gpu.hpp`, `scripts/bootstrap_skia.py` | M4a: unchanged `native/gpu.cpp`, Skia Ganesh GL on SDL's ANGLE Metal context (`SHIRAZ_CANVAS backend=skia-ganesh`, no fallback, checked by the opengles2 window smokes). Ganesh-Metal is not used (see GLES and GPU canvas (M4a)) | M |
| [x] | Symbol exports | `native/gpu.exports`, `native/darwin/*.exports`, `native/darwin/gpu.cxx-symbols` | ld64 `-exported_symbols_list`; each list is generated and checked by `scripts/darwin_jni_exports.py` against the sources before linking and against `nm -gU` after | L |
| [x] | EGL display | `native/egl_shim.cpp`, `native/gles_version.cpp`, `native/from_surface.cpp` | ANGLE Metal; reqGlEsVersion 3.0. The shim loads only an absolute `SHIRAZ_EGL_LIBRARY` on macOS (dyld would search the cwd for a leaf name) and stays loadable without ANGLE (weak libGLESv2, `make macos-egl-shim-no-angle-test`). `from_surface.cpp` uses its own keyed ANGLE display (`EGL_PLATFORM_ANGLE_DISPLAY_KEY_ANGLE`) that SDL's `eglTerminate` at teardown cannot end, and app contexts are unshared on macOS (two ANGLE contexts of one share group on two threads deadlocked in `glReadPixels`) | M |
| [x] | EGL window surfaces (zero copy) | `native/egl_shim.cpp`, `native/darwin/window_queue.cpp`, `native/darwin/shared_event.mm`, `native/darwin/gpu_iosurface.inc`, `src/shiraz/sandbox.py`, `src/shiraz/runtime.py`, `mk/darwin-zero-copy.mk` | M4b IOSurface swapchain (`EGL_METAL_TEXTURE_ANGLE` + `EGL_ANGLE_metal_shared_event_sync`) and direct Skia Ganesh GL `EGLImage` IOSurface presenter (`NativeGpu.window`) verified live on Apple Silicon Metal with zero CPU reads/publishes (`make macos-zero-copy-check`: T1–T4 pass, 1080×2340 swap `p50=0.127 ms` vs readback negative control `21.191 ms`, `T3s` `299/299`) and scoped Seatbelt shader cache/sample allowances | H |
| [x] | GLES 1/2/3 | `native/gles1_jni.cpp`, `native/gles2_jni.cpp`, `tests/darwin/gles/gles1_gaps_test.cpp` | ANGLE `libGLESv1_CM`/`libGLESv2` dylibs, unchanged JNI sources, plus once-per-capability `SHIRAZ_UNSUPPORTED gles1-*` reporting for ANGLE-Metal GLES1 gaps (logic op, paletted textures, smooth lines, two-sided lighting, matrix palette) verified via `make macos-gles1-gaps-check` (`GLES1_GAPS_PASS`) alongside sequential `macos-runtime-gles-*` smokes; zero-copy presentation tracked separately above | L |
| [x] | AHardwareBuffer | `native/hardware_buffer.cpp`, `include/shiraz/hardware_buffer.h`, `tests/darwin/ahb_mach_port_test.mm` | `IOSurfaceCreate`, `IOSurfaceLock`/`GetBaseAddress`/`GetBytesPerRow`, Metal import (`newTextureWithDescriptor:iosurface:plane:`), `shiraz_hardware_buffer_export_mach_port`/`import_mach_port` (`LOCAL_PEERPID == getpid()` same-process Unix socket transfer, explicit `-ENOTSUP` across `fork()`) verified via `make macos-ahb-mach-port-check`, `macos-ahb-egl-image-test`, `test-hardware-buffer` | H |
| [x] | EGLImage from native buffer | `native/egl_shim.cpp`, `native/hardware_buffer.cpp`, `native/darwin/shared_event.mm` | `EGL_NATIVE_BUFFER_ANDROID` → `IOSurface` → `MTLTexture` → `EGL_METAL_TEXTURE_ANGLE` (with `eglDestroyImageKHR` lifetime cleanup); verified live on Apple Silicon Metal (`make macos-ahb-egl-image-test`) | M |
| [x] | Sync fences | `native/sync_fence.cpp`, `native/darwin/shared_event.mm`, `native/egl_shim.cpp` | Shiraz-owned pollable pipe fd signalled asynchronously via `MTLSharedEventListener`; `EGL_ANDROID_native_fence_sync` (`eglCreateSyncKHR`, `eglDupNativeFenceFDANDROID`, `eglClientWaitSyncKHR`, `eglWaitSyncKHR`, `eglDestroySyncKHR`) + `sync_merge`/`sync_wait` + fd import verified live on Apple Silicon Metal (`make macos-ahb-egl-image-test`) | H |
| [x] | SurfaceTexture | `native/surface_texture.cpp`, `tests/darwin/zero_copy/surface_texture_test.cpp` | Zero-copy `IOSurface` / `MTLTexture` → `EGL_METAL_TEXTURE_ANGLE` → `GL_TEXTURE_2D` with `EGL_SYNC_METAL_SHARED_EVENT_ANGLE` GPU sync (reusing the M4b window queue) plus CPU-posted `ANativeWindow` `glTexImage2D` fallback; verified live on Apple Silicon Metal (`make macos-surface-texture-test`) | M |
| [x] | ImageReader | `native/image_reader.cpp`, `tests/darwin/zero_copy/image_reader_gpu_test.cpp` | Pooled IOSurface buffers, pipe fences (`AImage_deleteAsync` closed-fd guard and `Retirement::run()` `poll()` error/`POLLERR`/`POLLHUP` handling), and GPU producer delivery verified via `make macos-image-reader-gpu-test` (`IMAGE_READER_GPU_PRODUCER_PASS`, `IMAGE_READER_DELIVERY_LIFETIME_FENCES_OK`) | M |
| [x] | Shared window frames | `native/shared_frame.cpp`, `native/native_window.cpp` | Unlinked `shm_open` (no seals) or IOSurface pixels; robust mutex → seqlock or `os_sync_wait_on_address` (shared) with owner-PID recovery | M |
| [x] | Frame pacing / Choreographer vsync | `native/choreographer.cpp`, `native/darwin/display_pacing.mm` | CoreVideo `CVDisplayLink` hardware vsync phase-alignment & refresh period (`120.0 Hz` / `8,333,333 ns` on ProMotion) wired into `AChoreographer` via `dlopen` with CoreGraphics / 60 Hz kqueue headless fallback (`make macos-platform-extras-check`) | M |
| [x] | Headless verification | `native/darwin/display_pacing.mm`, `tests/darwin/platform_extras.cpp`, `mk/darwin.mk` | Automated headless surface & readback suite verified via `make macos-headless-check` (`MACOS_HEADLESS_VERIFICATION_PASS`): zero-copy `IOSurface` → Metal `MTLTexture` readback (`macos-platform-extras-check`), `AChoreographer` (`NDK_CHOREOGRAPHER_OK`), software headless surface smoke (`MACOS_RUNTIME_SMOKE_OK`), and GLES headless ANGLE-Metal smoke in single & `es2-pair` profiles (`MACOS_RUNTIME_SMOKE_OK profile=gles`) | M |
| [x] | Vulkan (after GLES) | `native/ndk_vulkan.cpp`, `include/shiraz/ndk/vulkan.h`, `include/shiraz/darwin/guest/vulkan_procs.inc`, `native/darwin/guest/vulkan.cpp`, `native/gles_version.cpp`, `scripts/bootstrap_vulkan_darwin.py` | Pinned in-tree KhronosGroup MoltenVK v1.4.2 (`make macos-vulkan-deps`, `LICENSES/MACOS-VULKAN-NOTICE.txt`, bundled in `MACOS_LAUNCHER_BUNDLE_LIBS`) auto-wired via `SHIRAZ_VULKAN_ICD` / `@loader_path` with `darwin_host_has_layer` guard avoiding unknown-layer crash; host GPU-backed `ANativeWindow` swapchain presentation & resize recreation + Vulkan 1.1/Surface2 (`vkGetDeviceQueue2`, `vkAcquireNextImage2KHR`, `VK_KHR_get_surface_capabilities2`), audited 370-entry dynamic Darwin guest ELF64 Vulkan thunk table (`vulkan_procs.inc`, 39 static exports + 370 dynamic procs), and live Apple Silicon hardware Vulkan 1.1/1.2/1.4.357 (`Apple M2 Pro`, 154 extensions) host & guest ELF GPU triangle rendering verified (`make macos-ndk-test`, `make macos-live-vulkan-check`, `make macos-guest-vulkan-check`, `F-Droid` startup, Java `PackageManager.FEATURE_VULKAN_HARDWARE_VERSION = 0x404165` / `LEVEL = 1`); unchanged Godot 4.3 `GGJ2025.apk` (`Abra-Ca Bubble`) passes live interactive splash, menu, cutscene, Level 1 gameplay, pause, portrait↔landscape resize, resume, and clean exit on `Apple M2 Pro` under `SHIRAZ_GUEST_LOADER=1` + `seatbelt-app-sandbox` (`0` unresolved symbols, `0` clock errors) | H |

### 4. Input and windowing

| Status | Item | Repo files | macOS implementation | Diff |
|---|---|---|---|---|
| [x] | Pointer mapping | `include/shiraz/pointer.hpp`, `display_geometry.hpp`, `tests/presentation.cpp` | Unchanged math; Retina 2× (320 dpi) and fractional 1.5×/1.75× (240/280 dpi) scaled display geometry and pointer mapping verified (`build/macos/test-presentation`) | L |
| [x] | Touch events | `native/presentation.cpp`, `include/shiraz/darwin/metal_probe.hpp` | Reject indirect trackpad devices (`SDL_TOUCH_DEVICE_INDIRECT_ABSOLUTE` / `SDL_TOUCH_DEVICE_INDIRECT_RELATIVE`) under `__APPLE__` so trackpad fingers never become Android touches; allow direct touchscreens (`make macos-metal-probe-check`) | L |
| [x] | Trackpad gestures | `native/presentation.cpp`, `include/shiraz/darwin/metal_probe.hpp` | Two-finger trackpad scroll via `SDL_MOUSEWHEEL` (`preciseX`/`preciseY`) and two-finger pinch/magnify (`SDL_MULTIGESTURE` via `darwin_pinch_scroll_delta`) translated into `PointerAction::Scroll` zoom events under `__APPLE__` (`make macos-metal-probe-check`, `test-presentation`) | M |
| [x] | Keyboard | `include/shiraz/sdl_keyboard.hpp`, `include/shiraz/keyboard.hpp`, `tests/presentation.cpp` | In-tree `KEY_*` table (provenance recorded) plus macOS Command-key shortcut policy (`Cmd` → Android `Ctrl` by default, `SHIRAZ_MACOS_CMD_AS_META=1` opt-out) verified in `test-presentation` | L |
| [x] | Gamepads, pointer capture & rumble | `include/shiraz/gamepad.hpp`, `native/presentation.cpp`, `native/jni_surface.cpp`, `native/ndk_input.cpp`, `java/android/view/{MotionEvent,InputDevice,View,ViewGroup,ViewTreeObserver,Window}.java`, `java/android/hardware/input/InputManager.java`, `java/android/os/VibrationEffect.java`, `java/shiraz/runtime/ActivityRunner.java`, `tests/gamepad.cpp`, `tests/java/GameInputSmoke.java` | Pinned SDL2 built with joystick, virtual controller & haptic support (Apple `GameController`, `CoreHaptics`, `ForceFeedback`, zero Homebrew linkage); live controller hotplug, D-Pad hat synthesis, L2/R2 trigger hysteresis, dual-motor rumble via `InputDevice.getVibrator()`, `View.requestPointerCapture()` (`SDL_SetRelativeMouseMode` / `SOURCE_MOUSE_RELATIVE`), non-left mouse buttons (`SOURCE_MOUSE`), 48-axis `MotionEvent.PointerCoords`, and NDK extended `AInputEvent` axes verified via `make macos-gamepad-check`, `macos-game-input-smoke`, `macos-input-device-range-smoke`, `macos-ndk-test`, and `macos-runtime-deps-audit` | M |
| [x] | IME | `native/presentation.cpp`, `native/jni_surface.cpp`, `InputMethodManager.java` | `NSTextInputClient` via SDL text input, including `SDL_TEXTEDITING` / `SDL_TEXTEDITING_EXT` preedit forwarding to `InputConnection.setComposingText` / `finishComposingText` (`test-presentation`) | M |
| [x] | Clipboard | `ClipboardManager.java`, `native/presentation.cpp`, `native/jni_surface.cpp` | `NSPasteboard` via SDL clipboard (`SDL_SetClipboardText`/`SDL_GetClipboardText` bridged to `ClipboardManager`, verified in `test-presentation`) | L |
| [x] | Main-thread rule | `native/presentation.cpp`, `native/jni_surface.cpp`, `packaging/macos_app_run.cpp`, `tests/darwin/main_thread_rule_test.cpp` | All Cocoa/SDL video work enforced on primordial thread 0 (`SHIRAZ_MAIN_THREAD pthread_main_np=1`, off-main-thread rejected cleanly, `MAIN_THREAD_RULE_PASS` in `make macos-embedding-launcher-check`) | M |
| [x] | App Nap | `native/presentation.cpp`, `native/darwin/metal_probe.mm` | RAII `DarwinAppNapGuard` (`NSProcessInfo beginActivityWithOptions:NSActivityUserInitiatedAllowingIdleSystemSleep \| NSActivityLatencyCritical`) held during interactive presentation (`make macos-metal-probe-check`) | L |

### 5. OS primitives

| Status | Item | Repo files | macOS implementation | Diff |
|---|---|---|---|---|
| [x] | ALooper | `native/looper.cpp` | kqueue: `EVFILT_READ`/`EVFILT_WRITE` per fd, `EVFILT_USER` wake, `EVFILT_TIMER`; `EV_EOF` → hangup | M |
| [x] | Choreographer timer fallback | `native/choreographer.cpp` | Private kqueue holding a one-shot relative `EVFILT_TIMER` (`NOTE_NSECONDS`), registered on the looper through `ALooper_addFd`; relative so deadlines stay on `CLOCK_MONOTONIC` | L |
| [x] | ASharedMemory | `native/shared_memory.cpp`, `MemoryFile.java` | `shm_open(O_CREAT|O_EXCL)` + immediate `shm_unlink` + single `ftruncate`; size side table; removing `PROT_WRITE` fails with `ENOTSUP` because Darwin cannot refuse new writable mappings | M |
| [x] | Clocks | `native/host_process.cpp`, `tests/darwin/os_primitives_test.cpp` | Linux MONOTONIC → `CLOCK_UPTIME_RAW`; BOOTTIME → Darwin `CLOCK_MONOTONIC`; CPU clocks verified in `make macos-os-primitives-check` | L |
| [x] | Process information | `native/host_process.cpp`, `tests/darwin/os_primitives_test.cpp` | `pthread_threadid_np`, `proc_pidinfo(PROC_PIDTBSDINFO)`, `_NSGetArgv`/`_NSGetArgc`, `host_statistics64`, thread priority round-trip, UID/GID & `statvfs` checks verified in `make macos-os-primitives-check` | L |
| [x] | IPC channel | `native/ipc_channel.cpp`, `native/ipc_jni.cpp` | `socketpair` + `FD_CLOEXEC`, `SO_NOSIGPIPE`, peer credentials via `LOCAL_PEERPID`/`LOCAL_PEERCRED` instead of `SCM_CREDENTIALS` | L |
| [x] | Process spawn | `native/ipc_spawn.cpp`, `tests/darwin/os_primitives_test.cpp` | `POSIX_SPAWN_CLOEXEC_DEFAULT` + `adddup2(fd, 3)` + `_NSGetEnviron()`, fd isolation verified with non-CLOEXEC canary pipe in `make macos-os-primitives-check` | L |
| [x] | libc interposition | `native/android_process_compat.c`, `native/android_font_files.c`, `tests/darwin/interpose_test.c` | Loader override table (`macos-guest-fonts-check`, `M5_FONTS_PASS`) for guest code; `__DATA,__interpose` host shims (`fopen`, `stat`, `lstat`, `access`, `open`) verified via `make macos-interpose-check` (`MACOS_INTERPOSE_PASS`) and `make macos-os-primitives-check` (`MACOS_OS_PRIMITIVES_PASS`) with unchanged Linux preprocessing | M |
| [x] | fd helpers, sqlite | `native/fds.cpp`, `native/sqlite.cpp`, `tests/darwin/os_primitives_test.cpp` | `FD_CLOEXEC` open/dup/detach/adopt/size/close + macOS SDK `libsqlite3` prepare/execute/query verified in `make macos-os-primitives-check` | L |

### 6. Media

| Status | Item | Repo files | macOS implementation | Diff |
|---|---|---|---|---|
| [x] | Audio output | `native/darwin/audio_output.cpp`, `native/darwin/audio_decode.cpp` | `libshiraz-audio.so` over AudioToolbox AudioQueue + AudioConverter decode/mix (`build/macos/test-audio`: `AUDIO_DECODE_MIX_OK`) | M |
| [x] | OpenSL ES | `native/opensles.cpp`, `native/darwin/guest/opensles.cpp`, `tests/darwin/opensles_recorder_effects_test.cpp` | Guest OpenSL ES bindings & AudioQueue playback/capture + effect interfaces verified (`make macos-opensles-check`: `MACOS_OPENSLES_RECORDER_EFFECTS_PASS`; `make macos-guest-opensles-check`: `M5_OPENSL_PASS` with `SLRecordItf` via `AudioQueueNewInput`/paced null backend, `SLBassBoostItf`, `SLEnvironmentalReverbItf`, `SLEffectSendItf`, `SLVolumeItf::GetMute`, and zero static destructors) | M |
| [x] | AAudio | `native/ndk_aaudio.cpp` | AudioToolbox `AudioQueue` hardware output (PCM_I16/PCM_FLOAT/PCM_I32, callback and blocking write modes, `SHIRAZ_AUDIO_BACKEND=null` opt-out), verified live with CoreAudio and null backend (`make macos-ndk-test`) | M |
| [x] | Media playback | `native/darwin/playback.cpp`, `java/android/media/MediaPlayer.java`, `java/android/media/MediaExtractor.java`, `native/darwin/video_codec.cpp`, `tests/java/DarwinMediaPlayerAvSmoke.java` | `libshiraz-playback.so` CoreAudio/AudioToolbox PCM/AAC decode plus MP4 `avcC`/`hvcC`/`esds`/`ctts` extraction and synchronized A/V `Surface` playback via VideoToolbox + `AudioTrack` playback-head clock (`make macos-playback-api-smoke`: `DARWIN_PLAYBACK_PCM_AAC_OK`, `DARWIN_MEDIA_PLAYER_AV_OK` on OpenJDK & pinned Darwin ART, `MEDIA_PLAYER_OK`) | M |
| [x] | Video decode (MediaCodec, NDK media) | `native/video_codec.cpp`, `native/darwin/video_codec.cpp`, `native/darwin/vp8_codec.cpp`, `include/shiraz/darwin/vp8_codec.hpp`, `scripts/bootstrap_macos_vpx.py`, `native/media_ndk.cpp` | `libshiraz-video.so` decodes H.264, HEVC, supplemental VP9, hardware-gated AV1 (`VideoToolbox`), and VP8 via pinned in-tree `libvpx v1.15.0` (`LICENSES/MACOS-VIDEO-NOTICE.txt`), outputting IOSurface-backed `32BGRA` `CVPixelBuffer` frames (`make macos-video-check`: `MACOS_VIDEO_CODEC_PASS`, `MACOS_VP8_CODEC_PASS`) alongside `test-media-ndk` / `ndk_mediandk` | M |
| [x] | Opus | `native/opus_codec.cpp`, `native/darwin/opus_codec.cpp` | AudioToolbox `AudioConverter` (`kAudioFormatOpus` -> 48 kHz PCM16) with RFC 7845 `OpusHead` pre-skip trimming (`make macos-video-check`) | L |
| [~] | Camera | `native/darwin/capture.mm`, `Camera.java`, `src/shiraz/darwin_app.py` | `libshiraz-capture.so` over `AVCaptureSession` + `AVCaptureVideoDataOutput`; `NSCameraUsageDescription` wired in `darwin_app.py` and `build_macos_app.py` (`macos-capture-api-smoke`) | M |
| [~] | Microphone | `native/darwin/capture.mm`, `src/shiraz/darwin_app.py` | `libshiraz-capture.so` AudioToolbox input capture; `NSMicrophoneUsageDescription` wired in `darwin_app.py` and `build_macos_app.py` | M |
| [x] | Text to speech | `native/speech.cpp`, `native/darwin/display_pacing.mm` | `AVSpeechSynthesisVoice` catalog (`180` voices), `CFRunLoop`-pumped `AVSpeechSynthesizer` `writeUtterance:` live PCM synthesis (`SHIRAZ_REQUIRE_LIVE_TTS=1 make macos-platform-extras-check`: `tts_rc=0 tts_frames=15800 tts_rate=22050.0`), and `make macos-tts-smoke` (`SPEECH_OK`, `SPEECH_PLAYBACK_OK`, `TTS_OK`) verified on Apple Silicon | L |
| [x] | DRM | `native/media_crypto.cpp` | Unsupported, explicit error | L |

### 7. Platform services

| Status | Item | Repo files | macOS implementation | Diff |
|---|---|---|---|---|
| [x] | Notifications | `native/notifications.cpp`, `native/darwin/notifications.mm`, `DesktopNotifications.java` | `libshiraz-notifications.so` over `UNUserNotificationCenter` with safe unbundled `.app` guard (`CFBundleIdentifier` check avoiding `NSInternalInconsistencyException` abort), urgency -> `interruptionLevel`, sound suppression, and active delivered-notification reconciliation (`make macos-notifications-check`) | M |
| [x] | Location | `native/darwin/location.mm`, `DarwinLocation.java`, `LocationManager.java` | `libshiraz-location.so` over `CLLocationManager` on a dedicated `CFRunLoop` worker thread with safe unbundled/`.app` + `NSLocationUsageDescription` guard, wired into `LocationManager` (`gps`/`network`/`fused`, fine vs coarse accuracy + permissions, idle/close teardown; `make macos-location-check`) | M |
| [x] | System fonts | `native/system_fonts.cpp` | CoreText enumeration (`CTFontManagerCopyAvailableFontURLs`, `.ttc` face index); bundled Android fonts first | M |
| [x] | Text shaping | `native/text.cpp` | In-tree FreeType, HarfBuzz, fontconfig and ICU (system ICU has no public headers); in-tree `fonts.conf` prefers the bundled Noto fonts | M |
| [x] | Connectivity | `native/darwin/job_network.cpp`, `native/darwin/network_jni.cpp`, `src/shiraz/job_network_darwin.py` | `libshiraz-network.so` over Darwin `SCNetworkReachability` / `getifaddrs` (`no /proc/net` or `/sys/class/net` assumptions) | L |
| [x] | Open URL / external apps | `ExternalLauncher.java`, `HostOs.java` | `/usr/bin/open` via `HostOs.darwin()` (strips `LD_*`/`DYLD_*` overrides) | L |
| [x] | Document picker | `HostContentPicker.java` | Native macOS chooser via `/usr/bin/osascript` (`choose file` / `choose folder`) under `HostOs.darwin()` | L |
| [x] | App storage | `src/shiraz/platform_paths.py`, `tests/test_platform_paths.py` | `~/Library/Application Support/Shiraz/<package>`, `~/Library/Caches/Shiraz/<package>` (preserving `SHIRAZ_HOST_XDG_*` overrides for isolated tests) | L |
| [x] | Sensors | `native/sensors.cpp` | Stubbed (no public accelerometer/gyroscope on macOS), reported as absent | L |
| [x] | Keystore | `HostKeyStoreProvider.java`, `HostEcKeyPairGenerator.java`, `HostRsaKeyPairGenerator.java`, `native/darwin/trust.cpp`, `tests/java/KeyStoreSmoke.java` | Software `AndroidKeyStore` (`HostKeyStoreProvider`: AES-GCM, RSA-2048, EC P-256/P-384/P-521, and HmacSHA256/384/512 + atomic restart persistence across OpenJDK and pinned Darwin ART via `make macos-keystore-smoke`) + Security.framework trust store (`native/darwin/trust.cpp`, `make network-trust-smoke`); non-exportable Keychain private keys remain optional | M |

### 8. Build, packaging, signing, CI

| Status | Item | Repo files | macOS implementation | Diff |
|---|---|---|---|---|
| [x] | Makefile platform split | `Makefile`, `mk/darwin.mk`, `scripts/darwin_linux_guard.py` | `include/darwin` JNI headers; `-dynamiclib -install_name @rpath/...`; `-Wl,-rpath,@loader_path` instead of `$ORIGIN`; ld64 default `-undefined error` instead of `-z,defs`; no `--wrap` (test seams instead); `-exported_symbols_list`; Linux build isolation enforced via `darwin_linux_guard.py` (`same`) and host checks (`make macos-check`, `make macos-headless-check`) | M |
| [x] | In-tree dependencies | `scripts/bootstrap_sdl.py`, `bootstrap_skia.py`, `bootstrap_angle.py`, `scripts/audit_darwin_runtime_deps.py` | Pinned SDL with Cocoa/Metal/EGL; ANGLE chromium/8127 Metal dylibs, Skia Ganesh-GL archives (`skia_use_metal=false`), MoltenVK v1.4.2, and `libvpx v1.15.0` built in-tree from clean, pinned checkouts; automated runtime linkage audit verified via `make macos-runtime-deps-audit` (`MACOS_RUNTIME_DEPS_AUDIT_PASS`: zero Homebrew/Cellar refs across built macOS artifacts). Metal's shader caches live outside the checkout, per user (see GLES and GPU canvas (M4a)) | M |
| [x] | Host ABI detection | `src/shiraz/architecture.py`, `tests/test_platform_paths.py` | `arm64` → `arm64-v8a`; `host_page_size` (16 KiB on Darwin arm64) and `elf_needs_copy_load` flag `p_align < 16384` libraries for copy-load | L |
| [x] | `.app` bundle builder | `scripts/build_macos_app.py`, `tests/test_build_macos_app.py` | `Contents/MacOS`, `Contents/Frameworks`, `Contents/Resources`, `Info.plist` (`CFBundleIdentifier`, `VERSION`, camera/microphone/location usage strings), PNG-to-`.icns` via `sips` + `iconutil`, recursive `otool -L` closure, `install_name_tool` `@rpath` rewriting (`make macos-app-bundle-check`) | M |
| [x] | Code signing | `scripts/build_macos_app.py`, `tests/test_build_macos_app.py` | Ad-hoc `codesign --force --sign - --options runtime` with `allow-jit` (`disable-library-validation` only for local ad-hoc bundled dylibs) and Developer ID signing (`--timestamp`, strict library validation, `verify_team_identifiers()` uniform Team ID audit, plus `--notarize`/`--notary-profile` `xcrun notarytool` + `stapler` flow), verified with `codesign --verify --deep --strict` and unit/bundle tests (`make macos-app-bundle-check`) | M |
| [~] | Browser Builder | `go-wasm/macos_app.go`, `scripts/make_macos_browser_base.py`, `scripts/package_browser_site.py`, `scripts/prepare_pages_runtime.py` | Emits a sidecar `.zip` holding an unmodified signed `Shiraz.app` base alongside untouched `AppData/original.apk`, `launch.properties`, and `manifest.json` (`shirazBuildMacAppFromApk`); end-to-end packaging, WASM assembly, signature preservation & headless boot verified via `make macos-browser-base-check` (`MACOS_BROWSER_BASE_PASS`); published macOS browser base releases on GitHub Releases remain open | H |
| [x] | Desktop integration | `src/shiraz/desktop_install.py`, `src/shiraz/cli.py`, `tests/test_desktop_install.py` | Per-APK wrapper `.app` in `~/Applications/<Label>.app` via `shiraz install-desktop` / `shiraz uninstall-desktop` (with `Info.plist`, privacy usage descriptions, `.icns` conversion, and default-on Seatbelt sandboxing with `--no-sandbox` opt-out and `--no-network`) | L |
| [x] | CI | `.github/workflows/macos.yml` | `macos-15` arm64 runner job: verifies 16 KiB page size and `MAP_JIT`, runs `macos-metal-probe-check`, `macos-video-check`, `macos-notifications-check`, `macos-location-check`, `macos-app-bundle-check`, `darwin_linux_guard.py`, and Python unit tests | M |
| [x] | Version exposure | `build/macos/shiraz-preview`, `src/shiraz/cli.py`, `scripts/build_macos_app.py`, `src/shiraz/darwin_app.py` | `--version` on macOS binaries (matching `VERSION`, e.g. `Shiraz 0.368.2`) and CLI, plus `CFBundleShortVersionString`/`CFBundleVersion` in `Info.plist` | L |

### 9. Licensing and provenance

Every vendored or bundled component keeps its original notices: ANGLE
(BSD-3-Clause plus its third-party dependencies), Skia (BSD-3-Clause), SDL
(zlib), KosmicKrisp (MIT) or MoltenVK (Apache-2.0), AOSP sources (Apache-2.0),
the Linux `KEY_*` table (GPL-2.0 WITH Linux-syscall-note), and rcodesign
(MPL-2.0) if used as a tool. Apple SDK headers are never vendored.
The macOS ANGLE and Skia builds are listed, with their pins and licenses, in
`LICENSES/MACOS-GPU-NOTICE.txt`; the install writes the license files and a
PROVENANCE file to `.local/share/licenses/{angle,skia}`.

## Verified on macOS

Host: Apple M2 Pro, macOS 27.2. Evidence: `make macos-check` (exit 0), which runs
every macOS test, the Metal smoke, `scripts/darwin_linux_guard.py` (Linux text
unchanged), the version check and the commit guard.

- Presentation (partial): `shiraz-preview` opens a Cocoa window and logs
  `SHIRAZ_PRESENTATION renderer=metal accelerated=1 vsync=1`. The Metal layer
  handle is not fetched yet, the GPU name probe still prints `device=unknown`,
  and live resize and the trackpad filter are open.
- `libandroid.so` links all fifteen Linux libandroid sources as a Mach-O dylib
  against CoreFoundation, CoreText and IOSurface only.
- Passing tests: native-window, shared-frame, choreographer, sensors (reported
  absent), shared-memory, image-reader, hardware-buffer (CPU path), system-fonts,
  media-crypto, media-ndk, ipc-channel, sync-fence, keyboard, pointer, compositor,
  archive-path, presentation and live-input (headless dummy/software).
- Partial rows:
  - AHardwareBuffer: IOSurface allocation, CPU lock and unlock pass. Cross-process
    export and the socket handle calls return `-ENOTSUP` with
    `SHIRAZ_UNSUPPORTED hardware-buffer-cross-process` until the Mach-port path lands.
  - Sync fences: pipe-backed fences pass `tests/darwin/sync_fence.cpp` (merge,
    wait, timeouts, writer close, merge of merges, descriptor leaks). The
    `MTLSharedEvent` and EGL producers wait for M4.
  - ImageReader: delivery, lifetime and fences pass on IOSurface buffers; there is
    no GPU producer yet.
  - Keyboard: the in-tree `KEY_*` table is in; the Command-key policy is not.
  - Makefile: `mk/darwin.mk` builds libandroid, the preview, the tests and the
    SDL-only dylibs (`make macos-build`, gated by `make macos-check`; no ART
    needed). `make runtime-art` (alias `macos-art`) builds the darwin-x86 ART host
    tree; `make macos-runtime-libs` then links `libshiraz-resources.so` against its
    libandroidfw, and `make macos-runtime-smoke` runs the fixture APK. The GPU
    canvas is a stub that reports no GPU until M4.
- Compiled only, not yet run on macOS: `native/host_process.cpp`,
  `native/ipc_spawn.cpp`, `native/ipc_jni.cpp` and `native/fds.cpp`. Their
  designed behaviour, still to be tested:
  - `Process.shirazSetDumpable(false)` lowers the soft `RLIMIT_CORE` to 0 and
    prints `SHIRAZ_UNSUPPORTED PR_SET_DUMPABLE` once. Same-user debugger attach is
    not blocked, because Darwin has no reversible control and the call runs on
    every launch.
  - Process spawn uses `POSIX_SPAWN_CLOEXEC_DEFAULT` and `_NSGetEnviron()`.
- Recorded macOS differences:
  - IPC peer pid comes from `LOCAL_PEERPID` at receive time. A packet whose sender
    already exited is rejected with `-EPROTO`; the gap is reported once.
  - kqueue descriptors are not inherited across `fork()`; Shiraz spawns children
    with `posix_spawn`.
  - CoreText lists 736 font faces here; Apple's hidden dot-prefixed UI fonts are
    not listed.
- Open review findings:
  - `getStartUptimeMillis` counts sleep, and `Process.getStartElapsedRealtime()`
    adds the sleep difference again. The flaw is shared with Linux but shows more
    on laptops that sleep often.
  - `RGBX_8888` maps to IOSurface `'RGBA'`, which loses "alpha ignored" for the
    M4 Metal/ANGLE import; BGRA may also be needed there.
  - The fence and image-reader workers spin if `poll()` fails with an error other
    than `EINTR`.
  - Pipes, socket pairs and received descriptors get `FD_CLOEXEC` after creation,
    not atomically. Shiraz's own spawn is safe; other fork/exec paths are not.

### ART on darwin-arm64 (M3 first exit)

`python3 scripts/bootstrap_runtime.py art` applies `patches/art-darwin-*.patch`
(Darwin hosts only, after the Linux patch chain), builds ICU4C 78.3, lz4 and
liblzma into `.local`, runs a cold ART make in about 2 min 20 s, stages the ICU
dylibs next to the ART natives and desugars the boot jars. `dalvikvm -Xint`
from `context/art_standalone/out/host/darwin-x86` then runs:

- a hello-world DEX: exit 0 in 20 of 20 runs under ASLR, about 80 ms wall each;
- a 22-check stress DEX: threads and monitor contention, wait/notify, interrupts,
  executors, 16 MiB of large objects across explicit GCs, NPE, bounds and
  stack-overflow errors, reflection, `java.lang.reflect.Proxy`, ICU text
  (Turkish casing, German number format, collation), UTF-8 file IO, 100k-entry
  maps, identity hashes across GC. All pass, with and without `-Xcheck:jni`, and
  under the CMS (default), SS, GSS and MS collectors;
- a JNI dylib loaded with `System.loadLibrary`, whose natives take 24 mixed-width
  arguments (narrow types and floats on the stack): results match the Java
  reference, so the Apple arm64 stack-argument packing in the generic JNI
  trampoline works.

`vmmap` of a running VM shows the reservation at `0x10000000000` (64 KiB guard)
and the main space at `0x10012c00000`.

Two adversarial review rounds and the fixes they prompted found 24 defects in
the port. Each now has a fix and a regression run that failed before it:

- Heap: Darwin `MADV_DONTNEED` does not zero pages. RosAlloc, `RosAllocSpace`
  clear/create and `BumpPointerSpace::Clear` now zero explicitly with
  `MADV_ZERO`, and only over writable pages. Before the fix, homogeneous-space
  compaction for OOM ended in `SIGBUS`, and so did zygote collector transitions,
  whose backup space is `PROT_NONE`. Also fixed: empty-range bitmap walks
  with a non-zero bitmap base, which crashed GSS with the map large-object
  space, and a 32-bit direct-buffer address in `VarHandle`.
- Time and sync: `NanoTime`/`MilliTime`, absolute `InitTimeSpec` and the futex
  shim all use `CLOCK_UPTIME_RAW` (`mach_absolute_time`), so a wall-clock step
  cannot fire a thread-suspension timeout. The futex shim also saturates
  timeout arithmetic, slices `FUTEX_CLOCK_REALTIME` waits to 1 s and treats a
  transient `EFAULT` as a spurious wake-up.
- Signals: XNU discards a blocked signal whose disposition is `SIG_IGN`. A VM
  started as a background job, where the shell ignores `SIGQUIT`, hung at exit
  waiting for its signal catcher. `SIGQUIT` and `SIGUSR1` are now reset to the
  default action before they are blocked.
- Loader: `dlopen` of a native library never passes a bare leaf name to dyld,
  which searches the current directory first. A `libjavacore.so` planted in the
  working directory ran before the fix.
- libcore: `SO_DOMAIN`/`SO_PROTOCOL` (emulated through `proc_pidfdinfo`) and
  `IP_MULTICAST_ALL` (0 is a no-op, other values fail with `ENOPROTOOPT`) are
  private sentinels on Darwin. Before the fix, every `ServerSocket.accept` and
  every `DatagramSocket` constructor failed. Further libcore fixes:
  - NIO socket options are translated from the Linux numbers to Darwin's.
  - `SO_LINGER` is `SO_LINGER_SEC`, so lingers last seconds as on Linux, not
    10 ms ticks.
  - `IP_TOS` on a dual-stack IPv6 socket that can carry IPv4 traffic throws
    `ENOPROTOOPT` instead of reporting a success that never reaches the wire.
  - The `IP_MULTICAST_ALL` emulation validates its descriptor.
  - Accepted sockets no longer inherit `O_NONBLOCK`.
  - `group_req` sockaddrs carry `ss_len`.
  - `prctl` never dereferences its argument.
  - A missing xattr reports `ENODATA`.
  - NIO file times keep nanoseconds.

The regression suite passes from the bootstrap output (logs kept outside the
repository). It covers hello, stress, JNI with and without `-Xcheck:jni`, every
collector, both large-object spaces, sockets, NIO options, xattrs, the OOM
compaction case, zygote collector transitions, a VM with `SIGQUIT` ignored, a
20 s park/wait/stack-walk run and the planted library.

Not done yet:
- Boot image: image reservations outside the window are refused.
- JIT and dex2oat/AOT (`mterp` is now enabled on `darwin-arm64` via `patches/art-darwin-mterp.patch`).
- The debug libart, so the window `DCHECK`s have never run.
- Signal interposition: libsigchain cannot interpose `sigaction` under
  two-level namespaces, so the fault manager stays off and implicit null and
  stack checks are disabled.
- Networking gaps:
  - IPv4 socket options on IPv6 sockets: XNU rejects `IPPROTO_IP` options on
    `AF_INET6` sockets. This breaks `MulticastSocket` TTL, loopback and
    interface, `DatagramSocket.setTrafficClass` and IPv4 multicast on dual-stack
    sockets. NIO IPv4 multicast works.
  - IPv6 multicast send fails with `EHOSTUNREACH`.
  - Linger values above 327 s fail with `EDOM`; Linux accepts up to 65535 s.
- The `SIGQUIT` thread dump hangs unless `-XX:DumpNativeStackOnSigQuit:false`
  is given (native stack unwinding of other threads is not ported).
- Working: `Selector` uses `poll`.
- Failing with `IOException: Function not implemented`: asynchronous channels
  (`epoll`) and `WatchService` (`inotify`).

### Shiraz framework in a Metal window (M3 second exit)

`PYTHONPATH=src python3 -m shiraz run build/macos-apk/minimal.apk` boots the
pure-Java fixture (`tests/macos-apk/`) through the Shiraz framework on darwin
ART and presents its first frame in an SDL2 Cocoa window with the Metal
renderer. The frame comes from the real path (ActivityRunner, the Activity,
`View.draw` into the software canvas, SDL presentation). The launcher writes no
pixels.

Build order on a fresh Apple Silicon checkout:

1. `make macos-deps`, then `make macos-check` (SDL only, no ART).
2. `make runtime-art` (alias `macos-art`).
3. `make fonts macos-graphics-deps` (python3 3.12+; `macos-runtime-libs` now
   links the text, path and image libraries, see "Text, paths and images").
4. `make macos-runtime-libs macos-framework macos-framework-resources macos-apk-fixture`.
5. `make macos-runtime-smoke` (headless) and `make macos-runtime-window-smoke` (Metal).

The smoke fails unless all of the following hold:
- the run exits 0;
- the content and `SHIRAZ_RUNTIME_CLEANUP_COMPLETE` markers appear;
- the SDL backend and renderer are the expected ones;
- the display geometry matches the requested size and density;
- the snapshot size matches the reported pixels;
- the centre pixel is `0x123456`.

What it needs and what it shows:

- **Native libraries:**
  - New macOS dylibs: libshiraz-host, -bitmap, -sqlite (SDK sqlite 3.54) and
    -resources (linked against the darwin libandroidfw).
  - libandroidfw now builds in the ART tree with a hidden in-tree libpng 1.6.59.
  - `ActivityManager` reports no GLES version (0) until M4.
- **Main thread:** `ActivityRunner.main` runs on the primordial thread. The logs
  show `pthread_main_np=1` for display preparation and presentation. The
  surface bridge refuses SDL video calls from any other thread.
- **Unavailable on macOS, failing explicitly:**
  - `http`/`https` `URL.openConnection` throws `IOException`, because okhttp and
    wolfJSSE are not ported. `art-darwin-url-handlers.patch` makes libcore fall
    back to `shiraz.net` handlers when the okhttp handler classes are absent.
    Apps can still set `java.protocol.handler.pkgs`.
  - `SSLContext` has no provider.
  - `MemoryFile` throws `IOException`.
- **Optional libraries not built yet:** -audio, -video, -gles1/-gles2 and the
  others (text, path and image are built since the next section). They are
  reported at launch with `SHIRAZ_HOST_UNAVAILABLE` and fail on first use with
  `UnsatisfiedLinkError`.
- **Runs, on a warm page cache:**
  - 10 of 10 headless runs exit 0, median 0.33 s.
  - 10 of 10 windowed Metal runs exit 0, median 0.79 s.
  - No VM process is left behind.
- **Window capture:** a window-only capture stores Display P3 `1b3353`, which is
  sRGB `0x123456`.
- **APK path:** the launcher now resolves the APK path before building the
  classpath. A relative path failed on every host, because ART runs with its
  working directory in the app data directory.
- **Downloads:** Google SDK downloads try the redirector.gvt1.com mirror after
  any dl.google.com failure (404, truncation, wrong bytes). Every candidate is
  checked against its pinned sha256 or content check before it is renamed into
  place.

Not done yet:
- Audio and the rest of the optional libraries (text, paths and images are done;
  see below).
- TLS and HTTP.
- An arm64 device profile: the shipped profile is the x86_64 emulator identity,
  so macOS rejects it.
- Resize and input on macOS.
- Cold-start timing.
- Linux `make check` on these changes.
- Cold ART builds are flaky on this host. In five from-pin
  `bootstrap_runtime.py art` runs (`checkout -- . && clean -fdx -e out`) there
  were three transient failures, and each one passed on rerun:
  - one dx failure for core-oj-hostdex (`trouble writing output: excess write
    of 8`);
  - two clang failures in different libart files (`'android-base/logging.h'
    file not found`), although the header exists and `import_includes` lists
    `libbase/include`.

  Six concurrent dx runs on the same input produced identical output. The
  cause is unknown.

### Text, paths and images

`libshiraz-text`, `libshiraz-path` and `libshiraz-image` build on macOS from the
unchanged `native/text.cpp`, `path.cpp`, `ripple.cpp` and `image.cpp`. An APK
draws Latin, Persian and Hebrew text, vector paths and decoded PNG, JPEG and
WebP images through the Activity/View path, headless and in a Metal window.

Build steps (python3 3.12+ is required for the tarball filter):

1. `make fonts macos-graphics-deps` (step 3 above) builds pinned FreeType 2.14.3, HarfBuzz
   15.1.0, fontconfig 2.18.3, pixman 0.46.4, cairo 1.18.6, libwebp 1.6.0 and
   libjpeg-turbo 3.2.1 as static arm64 archives in `.local` (Meson and Ninja in an
   in-tree venv). zlib and expat come from the SDK; libpng and ICU come from
   `make macos-art-deps`. Pins and licenses are in
   `LICENSES/MACOS-GRAPHICS-NOTICE.txt`.
2. `make macos-graphics-deps-check` links and runs one small C test per library.
3. `make macos-graphics-libs` (also a prerequisite of `macos-runtime-libs`) links
   the three dylibs. Each exports only the `Java_*` symbols that the Java
   classes declare (`native/darwin/{text,path,image}.exports`, checked by
   `scripts/darwin_jni_exports.py` before and after linking).
4. `make macos-apk-graphics-fixture`, then `make macos-runtime-graphics-smoke`
   and `make macos-runtime-graphics-window-smoke`.

fontconfig stays inside the checkout:
- `scripts/bootstrap_darwin_graphics.py` writes `.local/etc/fonts/fonts.conf`.
  It lists the bundled font directory and, as read-only fallback,
  `/System/Library/Fonts` and `/Library/Fonts`. Its cache is
  `.local/var/cache/fontconfig`.
- Strong aliases make sans-serif prefer Noto Sans, Noto Naskh Arabic and Noto
  Sans Hebrew (the bundled `android-fonts.xml` order). Without them the host's
  Supplemental Arial won for Arabic and Hebrew.
- The launcher strips inherited `FONTCONFIG_*`, sets `FONTCONFIG_FILE` and
  `FONTCONFIG_PATH` to the in-tree config, and refuses to start if that config
  is unreadable, lists per-user or relative paths, or points into another
  checkout.
- `~/.cache/fontconfig`, `~/.fontconfig`, `~/.config/fontconfig` and
  `~/Library/Caches/fontconfig` stay absent after the runs.

The graphics smoke (`tests/macos-apk-graphics/`) checks:
- exact pixels for the background, circle, round-rect stroke, PNG and WebP
  quadrants and the PNG/WebP round trips, and the JPEG within 8 per channel;
- the measured widths of the three strings against the bundled-font values,
  within 1.5 %;
- per-region ink bounding boxes and column/row ink profiles, which reject
  notdef boxes and reversed glyph order.

The windowed smoke checks the CPU-composited snapshot and that `renderer=metal`
was selected. It does not read back what Metal presented.

Runs on a warm page cache: 10 of 10 headless runs exit 0 (median 0.37 s) and
10 of 10 windowed Metal runs exit 0 (median 0.83 s).

The Android API probe (`make api-probe-apk`), which crashed at
`TextView.onMeasure` with `UnsatisfiedLinkError` for `libshiraz-text.so`,
now draws its controller UI headless and in a Metal window.

Not done yet:
- Upstream test suites of the pinned libraries are not run.
- The 720x1280 at density 320 case has not run on a real render.
- Bidi and shaping are checked by ink profiles and by eye, not by glyph IDs.

### GLES and GPU canvas (M4a)

OpenGL ES and the GPU canvas run on ANGLE's Metal backend. `native/gpu.cpp`,
`egl_shim.cpp`, `gles1_jni.cpp`, `gles2_jni.cpp` and `presentation.cpp`
compile from the Linux sources; macOS-only code is under `#if
defined(__APPLE__)` or in `native/darwin/`, and `scripts/darwin_linux_guard.py`
checks that the Linux text is unchanged.

Build order (after the text/path/image steps above):

1. `make macos-gpu-deps`: `scripts/bootstrap_angle.py` fetches ANGLE
   chromium/8127 and its DEPS-pinned checkouts with plain git, builds gn from
   source and ninja-builds `libEGL`, `libGLESv2` and `libGLESv1_CM` with Xcode
   clang into `.local/lib/angle`; then `scripts/bootstrap_skia.py` builds the
   Skia archives in `.deps/skia/out/shiraz-darwin`. Needs python3 3.11+.
   Checkouts must be clean at their pins (Chromium `build/` must equal its pin
   plus `patches/angle-build-apple-clang.patch`). A tree is reused only when
   its build record matches (pins, gn args, patch, clang, SDK, python3) or,
   with no record, when `ninja -n` prints "no work to do".
2. `make macos-gpu-deps-check` runs `tests/darwin/gles/angle_probe.c` on the
   installed dylibs.
3. `make macos-build`, `make macos-runtime-libs`, `make macos-apk-gles-fixture`.
4. Smokes: `make macos-smoke-gles2` (preview on opengles2),
   `macos-runtime-gles-smoke`, `macos-runtime-gles-window-smoke`,
   `macos-runtime-gles-es2-pair-smoke`, `macos-runtime-gles-es2-pair-window-smoke`,
   `macos-runtime-gles2-window-smoke`, `macos-runtime-graphics-gles2-window-smoke`,
   and the JVM GLES smokes (`make macos-gles-jvm-smokes`,
   `make macos-gpu-canvas-smoke`). `make macos-egl-shim-test` includes the
   no-ANGLE shim test.

Verified on the reference Mac (M2 Pro, 1x Odyssey G93SC main display):
- the gles fixture's ES 2 and ES 1 frames match the app's own `glReadPixels`
  results and the frame checks, headless and in a window; the text region
  has the "Shiraz GLES" ink shape;
- every windowed opengles2 run reports `accelerated=1`, an ANGLE Metal
  device, `SHIRAZ_CANVAS backend=skia-ganesh` without fallback, and
  `SHIRAZ_EGL_SURFACE ... match=1`. With an SDL built without
  `patches/sdl-cocoa-gles-layer-scale.patch` the same check fails
  (`output=360x640 ... egl=720x1280 match=0`; build/macos/m4/fix/f1);
- two ES 2 GL threads at once (`--gles-lower es2`): 10 of 10 headless and 10
  of 10 windowed runs pass after the contexts were unshared; before, 3 of 6
  headless runs hung in `glReadPixels` (build/macos/m4/fix/f2). A GL thread
  that throws or does not stop within 2 s now fails the app
  (`SHIRAZ_RUNTIME_FATAL`) instead of leaving a black view;
- `from_surface.cpp` contexts stay usable after SDL's renderer, window and
  video subsystem are torn down (build/macos/m4/fix/pa5).

Design choice: Ganesh-GL on ANGLE-Metal, not Ganesh-Metal. The canvas then
shares SDL's GL context and the Linux `native/gpu.cpp`, so the same Skia
code, flags and readback paths are tested on both hosts, and app GLES
frames, the canvas and the presenter all go through one ANGLE device. A
Ganesh-Metal canvas would need a second, macOS-only GPU backend
(`GrDirectContexts::MakeMetal`, a `CAMetalLayer` drawable) and a separate
composition path with the GLES frames, for no gain while app GLES frames
still come back by readback.

Metal caches: ANGLE compiles Metal shaders at run time, and Metal stores
compiled functions and libraries per user under `getconf
DARWIN_USER_CACHE_DIR`, outside the checkout: `com.apple.metal/` for
unbundled processes (preview, dalvikvm) and
`net.java.openjdk.java/com.apple.metal/` for the JVM smokes. They survive
`make clean` and rebuilds, so a cold-launch time must state whether this
cache was warm.

Not done yet:
- IOSurface zero-copy for app GLES frames (M4b); frames still go through
  `glReadPixels` and two CPU copies.
- `EGL_ANDROID_native_fence_sync` / `MTLSharedEvent` fences.
- SurfaceTexture and EGLImage from native buffers (no
  `GL_OES_EGL_image_external` on ANGLE Metal; fail explicitly).
- GLES1 gap reporting for ANGLE-Metal.
- Live resize of the GL window and the Metal-layer handle.
- A GL window that moves between displays of different backing scale was
  checked only with a standalone SDL/ANGLE probe (build/macos/m4/hidpi), not
  with a running app.

### Guest ELF and JNI foundations (M5, incomplete)

After building the Darwin ART runtime, the native-library fixture gates are:

```sh
make runtime-art
make macos-guest-check
make macos-guest-jni-adhoc-check
```

The first gate checks memory layout, bounded ELF parsing and malformed inputs,
four AArch64 RELA relocation forms, constructors/BSS, scalar argument marshalling,
generated closures and guest `va_list` decoding. It also runs dependency-group and
initial libc-personality fixtures, including version matching, breadth-first lookup,
`DT_SYMBOLIC`, global precedence, cycles, weak-null imports, failure rollback and
per-thread errno translation. A link-only API permits binding inspection without
executing constructors. Executable fixtures run ad-hoc
and hardened with only `allow-jit`; parser rejection tests use ASan/UBSan.
File-I/O fixtures cover real files, guarded guest stat/flock layouts, locks,
nanosecond timestamps, directory iteration, symlinks, pipe errno translation,
32-bit ioctl requests, checked-open/read failure, microsecond timestamps and
working-directory changes. Filesystem-space queries serialize the guest statvfs
layout with full-width host counters. Layouts and constants are derived
by compiling the pinned bionic headers. The host adapter also runs under ASan/UBSan.

The memory API gate checks anonymous and file-backed mappings, shared writeback,
private copies, offsets, partial unmaps, real protection faults, concurrent calls
and bounded reservations. Mapping/protection operations are restricted to memory
owned by this provider; fixed mappings cannot replace host or loader allocations.
Guest addresses and offsets use the host's 16 KiB page granularity. Executable
guest mappings, unknown flags and `MAP_FIXED_NOREPLACE` remain explicitly refused;
`mremap` is not yet implemented.

The pthread gate checks guest entry callbacks, attributes with guarded bionic
buffers, join/detach, thread identity, per-thread keys and repeated guest key
destructors. Returned pthread errors are translated separately from errno.
Thread/destructor code pointers require validation against resident ELF images.
An immutable executable-image snapshot lets constructor-created workers validate
callbacks without waiting on the constructor's loader lock.

The synchronization gate adds static/dynamic mutexes, recursion and error-checking
types, condition signal/broadcast, realtime/monotonic deadlines and contended
one-time initialization. It checks buffer guards, busy destruction and mutex
reacquisition after timeout. Host objects stay outside guest buffers; process-shared
attributes are explicitly unsupported. Guest monotonic time uses Darwin's awake
uptime clock. Default private rwlocks additionally check concurrent readers,
writer exclusion, guarded layouts and busy destruction. Non-default rwlock
attributes remain unsupported.

Unnamed semaphore adapters keep the full bionic count range in lock-free atomics
and use an immediately unlinked private POSIX semaphore only for coalesced
wakeups. Posting takes no registry mutex. Tests cover 40,000 posts, overflow,
four-byte guest alignment, reuse, posting from an actual host signal handler and
interrupted waits. Runtime entry points initialize guest errno before guest code
can use the error path from a signal handler. This does not establish Android
signal-handler or semaphore timed-wait support; those remain unfinished.

The compiler-emulated TLS gate builds unchanged, hash-pinned LLVM compiler-rt
under ignored `.deps`, retaining its Apache-2.0 WITH LLVM-exception license.
Real guest C++ and peer-DSO fixtures verify initialized/zero TLS, over-alignment,
thread isolation and LIFO thread-exit destructors, including registration during
destruction. Native per-thread storage supplies a nonzero process stack guard.
This gate does not rewrite TPIDR instructions or implement ELF `PT_TLS`; both
remain unfinished. The fixtures use freestanding cross-compilation, with no
claim that protected OsmAnd code has executed.

The separate TPIDR trampoline gate patches explicitly declared first-party code
sites into bounded branch islands. It checks full-width GPRs, all 32 vector
registers, NZCV/FPCR/FPSR, SP/LR, PAC instruction sequences and concurrent real
per-thread pointer reads. A rewritten two-read stack-guard pattern returns
normally and aborts after deliberate corruption. Reserved x18, malformed sites
and unreachable islands are rejected. Host thread-pointer registers are never
written. Automatic ELF code-site selection and guest unwind integration remain
unpassed; the gate reports both limits and does not enable native APK launch.

The ART gate loads a real freestanding AArch64 ELF with a virtual libc dependency through NativeBridge with
CheckJNI enabled. It checks `JNI_OnLoad`, symbol lookup and `RegisterNatives`,
packed narrow stack arguments and floating-point overflow arguments, Java
upcalls through ellipsis/V/A forms, objects, fields, arrays, reflected method IDs,
exceptions, registration replacement and calls from four Java threads. A native
file roundtrip and page-mapping/protection call check the providers through ART
and the shadow JNI table. A separate
Mach-O JNI library loads after the bridge is active, checking host-library routing.
The adapter inventories all 229 callable JNI table slots from ART's own header;
this inventory does not mean every slot has dedicated runtime coverage.
Four guest-created threads additionally exercise regular/daemon attachment,
Java calls, detach/GetEnv and reattachment through the shadow VM. A constructor
also creates and joins a guest worker with a guest key destructor. Thread fixtures
exercise the mutex/condition/once adapters around attachment and Java calls. They
do not establish instruction-based bionic TLS. Four thread-exit callbacks also
reattach, call Java and detach during cleanup. Shadow `JNIEnv` ownership uses a
native pthread key to support these late callbacks.

`make macos-guest-jni-check` additionally runs hardened ART with only `allow-jit`.
This gate remains unpassed: the ad-hoc ART dylibs fail library validation without
matching Team IDs. The harness verifies the runtime signing flag and exact
entitlements and retains per-mode results; it does not disable library validation.

These are synthetic compatibility fixtures. Native APK native-code execution remains unverified:
the remaining bionic services, guest TLS and instruction handling, FastNative/CriticalNative
handling and real OsmAnd native-library execution remain unfinished. No OsmAnd
or F-Droid execution is established by these gates.

Automatic thread-pointer rewriting now uses pinned AArch64 decoding, bounded
control-flow traversal, validated unwind entries and JNI registration tables.
All seven unchanged OsmAnd libraries pass this static site analysis. Protected
ELF fixtures exercise constructors, private callbacks and canary failure in
ad-hoc, hardened allow-jit-only and sanitizer modes; ART JNI additionally runs
with compiler-generated stack protection. This establishes instruction handling
for those tests, not complete CPU compatibility or OsmAnd execution.

Explicit native services now include opaque stdio handles and scalar libm
adapters. The ten printf-family adapters support scalar variadics and va_list; positional formats, %n and binary128 remain unsupported. Original
ELF unwind frames are validated and registered with Darwin libunwind; a native
backtrace traverses two guest frames across repeated image lifetimes. Guest
C++ exceptions, LSDA/personality interoperability and generated island unwinding
remain unverified.

Guest-only libdl, explicit zlib stream/callback adapters and bounded liblog
ellipsis/va_list formatting now pass ad-hoc, hardened allow-jit-only and sanitizer
tests. Dynamic images remain resident on logical close; RTLD_NEXT and new loads
during constructors remain unsupported. Abandoned zlib streams retain their
allocations and budget charges; pre-unmap cleanup is unfinished. Integrated ART
JNI still passes ad-hoc. The unchanged OsmAnd link-only gate reports unresolved
libc services and missing libjnigraphics; no real OsmAnd constructors or
JNI_OnLoad functions have executed.

## Acceptance on macOS

All of the following, on Apple Silicon, with retained evidence:

1. OsmAnd+ (arm64-v8a APK) is fully functional through an AI-guided walkthrough
   using app-scoped macOS interaction tools: setup, maps, search,
   routing/navigation, settings and persistence across restart.
2. Cold and warm startup to the first interactive frame are measured with a
   reproducible harness.
3. Interactive portrait/landscape resizing works repeatedly, with correct
   relayout, rendering, configuration updates and pointer coordinates.
4. App GLES frames reach the screen without CPU readback.
5. Unsupported features fail explicitly and are recorded.
6. `make check` passes on macOS and on Linux.

## Milestones

| Milestone | Exit criteria |
|---|---|
| M1 Host layer foundation | Makefile builds host targets on macOS; preview demo presents through Metal with live resize and correct pointer mapping; native unit tests pass on macOS |
| M2 Platform primitives | libandroid looper, choreographer, shared memory, shared frames, image reader, fences and hardware buffers implemented on kqueue/shm/IOSurface with tests |
| M3 ART on darwin-arm64 | `dalvikvm -Xint` runs a hello-world DEX with the heap above 4 GB; then the Shiraz framework boots a pure-Java fixture APK in a Metal window |
| M4 GPU path | M4a: Skia Ganesh-GL canvas and EGL/GLES on ANGLE-Metal, GLES fixture APKs render headless and windowed with `glReadPixels` readback. M4b: IOSurface zero-copy for app GLES frames, native fence sync, SurfaceTexture |
| M5 Native libraries | Guest ELF loader runs arm64-v8a JNI libraries, including TLS rewriting and variadic thunks; NDK fixtures pass |
| M6 OsmAnd+ | Full acceptance above |
| M7 Distribution | Signed `.app` per APK, Builder support, CI |


## Current native-service and startup evidence

DSO callbacks now finalize before image unmapping, with per-DSO LIFO, recursive
registration and concurrent-callback checks. Scalar libc adapters translate
Android unsigned UTF-32 buffers explicitly instead of aliasing Darwin signed
wchar_t. The property namespace follows the existing nominal API-27 framework
profile. All ten printf-family functions have bounded formatting and translated
errors. The JNI bitmap provider unwraps the checked shadow environment before
calling Shiraz's software bitmap implementation; the ART fixture verifies RGBA,
nested locks and writeback. These fixtures do not establish real OsmAnd JNI.

All seven unchanged OsmAnd native libraries now link and initialize through
ART's NativeBridge. The real-library gate observes 115 constructors, exercises
legacy JNI opening and closing the APK's exact basemap, runs OsmAndCore PointI
intersection/orientation and deletion, and checks 83 AndroidXPath iterator
create/destroy pairs against the API-27 Path view. The retained AndroidXPath
entrypoints are tested directly because this APK stripped its public wrappers.
Native library and basemap hashes are checked against the unchanged APK.
Per-library parse/map/rewrite/bind/init timings, independently counted constructor
metadata and three unique JNI_OnLoad provider/version results are recorded by the
real-library harness. Rewritten TLS accessor backtraces now retain the interrupted
guest PC and its caller for framed and frameless functions, with normal, hardened
and sanitizer checks. A purpose-built guest C++ fixture now verifies nested RAII cleanup,
rethrow and typed catches against the unchanged APK libc++ and a hash-pinned LLVM
guest libunwind archive, in normal and hardened allow-jit-only modes. This covers
guest exception/LSDA paths; exception propagation across host ABI frames remains
unsupported.

Explicit networking, event, signal, account, cleanup, memory-remap and filesystem
adapters have normal, hardened fixture and sanitizer coverage. Signal-mask changes
are restricted to guest-owned dispositions and must be restored before shutdown;
native ART masks remain protected. A portable ELF/DEX corpus now exercises TLS,
guards, actual NEON arithmetic, signals/masks and formatting on Darwin. The
identical real-Android reference run remains unperformed, so this is not yet
differential proof. Unsupported
operations still fail explicitly; APFS statfs, inotify and advanced signal modes
remain unavailable. Typed EGL/GLES providers cover the 93 observed direct GL
imports and pass real ANGLE pbuffer/readback checks. Strict hardened ART remains
unverified: the existing ad-hoc native libraries fail library validation. The
harness now prepares isolated native copies with checked dependency resolution;
`make macos-guest-jni-hardened-prepare` needs no signing identity or execution.
Running the strict gate requires a public `SHIRAZ_CODESIGN_IDENTITY` whose signed
copies all expose the same actual TeamIdentifier. Only allow-jit is permitted on
the main executable. Successful ad-hoc ART execution does not complete M5.

The missing macOS NativeSound library is now built by macos-runtime-libs. It
uses pinned Ogg Vorbis decoding and AudioToolbox/AudioQueue with real output;
all five OsmAnd sound assets decode, and output/control/release and unavailable
device tests pass. Linux audio source is unchanged after Apple preprocessing.
Darwin SensorManager service creation now reports no supported bridged sensors
instead of probing Linux /sys; subscriptions remain unavailable.

With `SHIRAZ_GUEST_LOADER=1` on Apple Silicon M2 Pro (ANGLE Metal + Skia Ganesh at
120 Hz, `SHIRAZ_EGL_ZERO_COPY=require`), the unchanged OsmAnd+ APK
(`context/apks/net.osmand.plus_541003.apk`) has now been walked interactively through
app-scoped `SHIRAZ_LIVE_INPUT` + `SHIRAZ_PRESENT_SNAPSHOT`:
- Native `libosmand.so` (4,090 TPIDR sites rewritten, 34 constructors, `JNI_OnLoad`)
  renders the full Tehran vector map with Persian RTL labels and POIs.
- Live offline search (`Azadi` → 185 results), map result selection with bottom-sheet
  actions, Configure Map settings sheet, and live HTTPS index fetch from
  `download.osmand.net` via `wolfJSSE` + `Security.framework` all succeeded.
- On 2026-11-24, live turn-by-turn routing and navigation (`SHIRAZ_TEST_LOCATION="35.7120,51.3900,5"`)
  ran end-to-end: native C++ `libosmand.so` calculated a Tehran pedestrian route
  (`499 ms`, 6 pts, `185 MB` peak), rendered the route polyline, yellow turn arrow, and
  maneuver distance widgets (`126 m` → `58 m`, `181 m` → `122 m`), emitted TTS prompts
  (start, off-route, arrival), updated across live mock GPS fixes, displayed
  `"You have arrived."`, and cleanly tore down `NavigationService`.
- On 2026-11-24, live HTTPS offline map downloads ran end-to-end: warm launch reached
  first GPU present in `9.84 s` (`12.17 s` settled map), fetched `get_indexes` over
  `wolfJSSE` + `Security.framework`, updated APFS `statvfs` free space (`49.66 GB` →
  `49.18 GB`), and downloaded, decompressed, indexed, and showed green installed badges
  for `World_basemap.obf` (`468 MB` / `490,731,257` bytes) and
  `World_altitude_correction_WW15MGH.extra` (`2.0 MB`).
- Interactive portrait (`540x960`) → landscape (`960x540`) → portrait (`540x960`)
  resizing relaid out the UI and map with `SHIRAZ_EGL_SURFACE match=1` at every step;
  tapping `+` in landscape zoomed from `500 m` → `200 m`, and the `200 m` zoom level
  persisted cleanly across restart.
- The pre-warmed ART standby pool (`native/warm_pool.cpp`, `src/shiraz/warm_pool.py`,
  `build/macos/libshiraz-warm-pool.so`) now runs on macOS, completing its live
  `READY` standby handshake in `2.197 s` (`DARWIN_WARM_POOL_LIVE_OK`). Direct warm
  launch under interpreter-only ART (`-Xint`) reached first GPU present in `9.84 s`–`10.29 s`
  with clean exit `0` (`SHIRAZ_RUNTIME_CLEANUP_COMPLETE`). Run:

```sh
SHIRAZ_GUEST_LOADER=1 make run APK=context/apks/net.osmand.plus_541003.apk
```

The loader remains explicitly opt-in while M5 hardened-runtime signing gates,
ART JIT (`MAP_JIT` / `0x10000000000` heap-base compiler decoding), and Linux/Waydroid
visual parity comparison remain open. Full M6 OsmAnd+ acceptance and F-Droid
compatibility are not claimed yet.

Additional service fixtures cover fortified memory/format operations, scanf,
locale and multibyte translation, time/system queries, bounded scalar helpers,
and nonlocal jumps that reject crossing native ABI frames. Binary128 conversions
and log2l use integer arithmetic with explicit rounding; their normal, hardened
allow-jit-only and sanitizer fixtures pass. Process services have the same three
fixture gates, but unsupported syscalls, including futex, still report ENOSYS.
These service fixtures do not establish unchanged-library or app execution.

### 2026-12-01 Apple Silicon verification & startup benchmarks (M2 Pro, macOS 27.2.1)

- **Native embedding & Cocoa main-thread gate:** `make macos-embedding-launcher-check` verifies `packaging/macos_app_run.cpp` (`shiraz-app`) bundled and sidecar `.app` launches on primordial thread 0, `--version`, `--diagnose`, `DYLD_INSERT_LIBRARIES` refusal, and `MAIN_THREAD_RULE_PASS`.
- **Metal, GLES1, AHB Mach IPC & ImageReader:**
  - `native/darwin/metal_probe.mm` reports live `CAMetalLayer` handles and backing scale (`SHIRAZ_METAL_LAYER`, `make macos-metal-probe-check`, `macos-smoke-gles2` with `SHIRAZ_EGL_SURFACE match=1`).
  - `native/gles1_jni.cpp` logs once-per-capability `SHIRAZ_UNSUPPORTED gles1-*` for ANGLE-Metal GLES1 gaps (`make macos-gles1-gaps-check`, plus sequential `macos-runtime-gles-*` smokes).
  - `native/hardware_buffer.cpp` transfers `AHardwareBuffer` `IOSurface` handles over same-process `AF_UNIX` sockets via `IOSurfaceCreateMachPort` / `LOCAL_PEERPID == getpid()` and returns explicit `-ENOTSUP` across `fork()` (`make macos-ahb-mach-port-check`, `macos-ahb-egl-image-test`, `test-hardware-buffer`).
  - `native/image_reader.cpp` closes the `AImage_deleteAsync` closed-fd guard and `Retirement::run()` `poll()` error/hangup handling and verifies the Metal GPU producer path (`make macos-image-reader-gpu-test`).
- **Properties, MoltenVK, media & keystore:**
  - `native/darwin/guest/properties.cpp` exposes the full 10-function `__system_property_*` Bionic layout (`make macos-guest-properties-check`, `macos-guest-admission-image-check`, `macos-guest-fonts-check`).
  - `native/ndk_vulkan.cpp` adds `darwin_host_has_layer` (`#if defined(__APPLE__)`), resolving a MoltenVK v1.4.2 `EXC_BAD_ACCESS` on unknown layer names; sequential `make macos-ndk-test` (all 10 NDK suites including `ndk_vulkan` and `ndk_aaudio`) and `make macos-live-vulkan-check` pass. Note: `make macos-ndk-test` can hit a 2s AudioQueue timeout under heavy `-j10` build contention and should run sequentially.
  - `make macos-tts-smoke`, `make macos-playback-api-smoke`, `make macos-video-check`, `make macos-audio-check`, `make macos-guest-opensles-check`, `make network-trust-smoke`, and `make macos-keystore-smoke` pass on Apple Silicon.
- **F-Droid Room/SQLite deadlock fix & live run (`org.fdroid.fdroid`, 12 MiB):**
  - Diagnosed post-`onDestroy` hang via ART `SIGQUIT` thread dump as an AB-BA lock inversion between `androidx.room.util.ProcessLock` and `SQLiteDatabase.lock`. Lock-free `volatile` state checks in `isReadOnly()`/`inTransaction()` plus bounded `disposeForShutdown()` (`java/android/database/sqlite/SQLiteDatabase.java`, `make macos-sqlite-deadlock-smoke`) eliminated the hang: both fresh and persisted `F-Droid.apk` Metal/`skia-ganesh` launches (`--frames 30`) completed cleanly (`rc=0`, `SHIRAZ_EGL_SURFACE match=1`, MoltenVK 1.4.2 initialized). `seatbelt-app-sandbox` (`network=1`) logged non-fatal `sandbox_extension_issue_file` warnings on Apple Metal shader helper paths.
- **Reproducible startup benchmarks (`scripts/benchmark_startup.py`, 2 runs/mode on Metal/`skia-ganesh`, `0` failures across 18 runs):**
  - `com.tpcstld.twozerogame` (`133-release.apk`, `--frames 3`): cold first-frame median `3,505.3 ms` (`min=2,351.16`, `p95=4,544.03`), warm `2,181.64 ms` (`min=2,161.59`), `WarmArtPool` `413.87 ms` (`min=380.63`, standby boot `1,535.0 ms`).
  - `org.fdroid.fdroid` (`F-Droid.apk`, `--frames 5`): cold median `10,311.62 ms` (`min=5,983.55`), warm `4,518.43 ms` (`min=4,386.06`), `WarmArtPool` `2,632.24 ms` (`min=2,452.17`, standby boot `581.03 ms`).
  - `net.osmand.plus` (`541003`, `--frames 3`): cold median `12,768.45 ms` (`min=12,710.01`), warm `13,176.46 ms` (`min=12,697.56`), `WarmArtPool` `8,133.42 ms` (`min=7,640.69`, standby boot `658.82 ms`).
- **Remaining open items:** `libart-compiler.so` JIT/AOT compilation, strict Developer ID + `allow-jit` M5 signing gate (`make macos-guest-jni-check`), Waydroid vs Shiraz visual parity comparison, published macOS GitHub Release browser bases, and real-app physical camera/mic/full F-Droid APK installation.

### 2026-12-02 Seatbelt zero-copy, live `AVSpeechSynthesizer` TTS & `libvpx` VP8 closures (M2 Pro, macOS 27.2.1)

- **Zero-copy EGL window surfaces & Seatbelt (`src/shiraz/runtime.py`, `src/shiraz/sandbox.py`, `tests/test_sandbox.py`, `mk/darwin-zero-copy.mk`):** Added scoped RW allowances for `SHIRAZ_PRESENT_SAMPLES` and Apple `_CS_DARWIN_USER_CACHE_DIR` (`os.confstr(65538)`) Metal shader cache directories plus `(allow file-issue-extension ...)` in Seatbelt SBPL profiles (eliminating sandbox denials during zero-copy GPU runs), and switched the `arm=0` readback sequence check to frame-id `T3f` for 2× Retina displays. `make macos-zero-copy-check` passed all T1–T4 gates (`WINDOW_QUEUE_TEST checks=49 failures=0`, `shim-test` failures=`0`, T1 zero CPU reads, T2 zero CPU publishes after initial frame, T3s `299/299` `p50=9.43 ms`, T3f `296/296`, T4 1080×2340 swap `p50=0.127 ms` vs readback negative control `21.191 ms`).
- **Live `AVSpeechSynthesizer` synthesis (`native/darwin/display_pacing.mm`, `tests/darwin/platform_extras.cpp`):** Pumped `CFRunLoopRunInMode` while awaiting `AVSpeechSynthesizer` `writeUtterance:` callbacks, raising strict live synthesis in `SHIRAZ_REQUIRE_LIVE_TTS=1 make macos-platform-extras-check` (`tts_rc=0 tts_frames=15800 tts_rate=22050.0`) alongside `make macos-tts-smoke`.
- **Pinned `libvpx v1.15.0` VP8 decoder (`scripts/bootstrap_macos_vpx.py`, `LICENSES/MACOS-VIDEO-NOTICE.txt`, `include/shiraz/darwin/vp8_codec.hpp`, `native/darwin/vp8_codec.cpp`, `native/darwin/video_codec.cpp`, `tests/darwin/vp8_codec_test.cpp`):** Added static in-tree `libvpx` VP8 decode producing IOSurface-backed `kCVPixelFormatType_32BGRA` frames through `libshiraz-video.so` (`video/x-vnd.on2.vp8`), verified via `make macos-video-check` (`MACOS_VIDEO_CODEC_PASS`, `MACOS_VP8_CODEC_PASS`) with unchanged Linux preprocessing (`darwin_linux_guard.py` `same`).

### 2026-12-04 Mach-O interpose, OpenSL ES recorder/effects, headless & runtime-deps audit closures

- **Mach-O `__DATA,__interpose` host shims (`native/android_font_files.c`, `native/android_process_compat.c`, `tests/darwin/interpose_test.c`, `mk/darwin.mk`):** Added `#if defined(__APPLE__)` `__DATA,__interpose` shims (`fopen` for fonts; `stat`, `lstat`, `access`, `open` for process compat) completing OS Primitives (`9/9`). Verified via `make macos-interpose-check` (`MACOS_INTERPOSE_PASS`), `make macos-os-primitives-check` (`MACOS_OS_PRIMITIVES_PASS`), and `make macos-guest-fonts-check` (`M5_FONTS_PASS`) with unchanged Linux preprocessing (`darwin_linux_guard.py` `same`).
- **OpenSL ES recorder & effect interfaces (`native/opensles.cpp`, `native/darwin/guest/opensles.cpp`, `tests/darwin/opensles_recorder_effects_test.cpp`, `tests/darwin/guest/opensles_probe.cpp`):** Added `SLRecordItf` capture (`AudioQueueNewInput` and paced `SHIRAZ_AUDIO_BACKEND=null`), `SLBassBoostItf`, `SLEnvironmentalReverbItf`, `SLEffectSendItf`, `SLVolumeItf::GetMute`, and `SL_ANDROID_KEY_RECORDING_PRESET`, plus Darwin guest AAPCS64 thunk tables and Khronos 1.0.1 IIDs with zero static destructors. Verified via `make macos-opensles-check` (`MACOS_OPENSLES_RECORDER_EFFECTS_PASS`), `make macos-guest-opensles-check` (`M5_OPENSL_PASS`), `make macos-guest-opensles-lifetime-local-check`, `make macos-guest-admission-opensles-check`, and `darwin_linux_guard.py` (`same`).
- **In-tree runtime dependency audit & headless verification (`scripts/audit_darwin_runtime_deps.py`, `tests/test_audit_darwin_runtime_deps.py`, `mk/darwin.mk`):** Added automated `otool -L`/`-D` inspection verifying zero `/opt/homebrew` or `/usr/local/Cellar` runtime linkage (`make macos-runtime-deps-audit` -> `MACOS_RUNTIME_DEPS_AUDIT_PASS`) alongside unified headless verification (`make macos-headless-check` -> `MACOS_HEADLESS_VERIFICATION_PASS`). Checklist totals stand at **62 verified / 10 partial / 19 open** (`91` items); `libart-compiler.so` JIT/AOT, strict Team-ID M5 hardened signing (`18` guest ELF rows), Waydroid visual parity, published macOS browser bases, and end-user camera/microphone/F-Droid install flows remain open.

### 2026-12-04 CI fix, Keystore (`10/10`), Developer ID notarization & macOS Browser Base round-trip

- **Cross-platform CI CRLF & cold TTS resilience (`.gitattributes`, `scripts/bootstrap_windows.py`, `native/darwin/display_pacing.mm`):** Pinned LF endings for `*.patch`/`*.sh` in `.gitattributes`, normalized CRLF checkouts in `verify_text_sha256()` (greening `Cross-platform matrix` / Windows CI on pushed `d1fa0fe`), and raised cold `AVSpeechSynthesizer` timeout to `8s`.
- **AndroidKeyStore EC & HMAC closures (`java/shiraz/runtime/HostEcKeyPairGenerator.java`, `HostKeyStoreProvider.java`, `tests/java/KeyStoreSmoke.java`):** Added EC (`P-256`/`P-384`/`P-521` + `SHA256withECDSA` X.509) and `HmacSHA256`/`384`/`512` generation/persistence alongside AES-GCM and RSA-2048, completing **Platform services (`10/10`)**. Verified via `make macos-keystore-smoke` across OpenJDK and pinned Darwin ART (`KEYSTORE_CRYPTO_OK`, `KEYSTORE_RESTART_OK`, `KEYSTORE_RESTART_OK openjdk`, `KEYSTORE_RESTART_OK art`) plus `make network-trust-smoke`.
- **Developer ID signing & notarization (`scripts/build_macos_app.py`, `tests/test_build_macos_app.py`):** Added `--timestamp`, strict library validation for non-ad-hoc identities, `verify_team_identifiers()` uniform Team ID enforcement, and `--notarize`/`--notary-profile` (`ditto` + `xcrun notarytool submit --wait` + `xcrun stapler`) verified via `make macos-app-bundle-check` and `macos-embedding-launcher-check`.
- **macOS Browser Base builder & WASM sidecar check (`scripts/make_macos_browser_base.py`, `scripts/package_browser_site.py`, `scripts/prepare_pages_runtime.py`, `mk/darwin.mk`):** Added deterministic ZIP packing/verification (`verify_macos_browser_base()`) and wired `macos-browser-base-check` (builds a real signed `Shiraz.app` base ZIP, runs `shirazBuildMacAppFromApk` in Go/WASM with `minimal.apk`, unpacks with `ditto`, verifies `codesign --verify --deep --strict`, and boots `--diagnose`/`--headless` -> `MACOS_BROWSER_BASE_PASS`).
- **Synchronized `MediaPlayer` A/V playback & MP4 codec-config extraction (`java/android/media/MediaExtractor.java`, `java/android/media/MediaPlayer.java`, `native/darwin/video_codec.cpp`, `tests/darwin/audio/make_av_mp4.mm`, `tests/java/DarwinMediaPlayerAvSmoke.java`, `mk/darwin.mk`):** Added MP4 `stsd` child-box extraction (`avcC`/`hvcC`/`esds`/`wave`), `ctts`/DTS-ordered sample emission, `!d->usingRawBoxConfig` Annex-B guard in VideoToolbox, and synchronized H.264+AAC `Surface` playback clocked against `AudioTrack.getPlaybackHeadPosition()` with seek/pause/resume and video-only support (`make macos-playback-api-smoke`: `DARWIN_PLAYBACK_PCM_AAC_OK`, `DARWIN_MEDIA_PLAYER_AV_OK` on OpenJDK & pinned Darwin ART, and `MEDIA_PLAYER_OK`). Checklist totals stand at **65 verified / 7 partial / 19 open** (`91` items; `Media & codecs` `8/2/0`); published macOS browser bases on GitHub Releases, `libart-compiler.so` JIT/AOT, M5 strict Team-ID signing (`18` guest ELF rows), Waydroid parity, and end-user camera/microphone/F-Droid install flows remain open.

### 2026-12-05 Darwin Guest ELF `memfd_create`, synthetic `/proc`, GDB/LLDB JIT & 15-library NDK map (M2 Pro, macOS 27.2.1)

- **`memfd_create` & synthetic `/proc/*` (`include/shiraz/darwin/guest/procfs.hpp`, `native/darwin/guest/{memory,process,io,fs}.cpp`):** Added atomic `/szm_<pid>_<seq>` unlinked `shm_open` + `FD_CLOEXEC` `memfd_create` (exported and mapped from Linux syscall `279`), `S_IFREG` `fstat` normalization for XNU POSIX shared memory, synthetic `/proc/self/exe` & `/proc/<pid>/exe` via `_NSGetExecutablePath`, and synthetic `/proc/cpuinfo` & `/proc/meminfo` streams. Verified in normal, hardened (`allow-jit`), and ASan+UBSan builds via `make macos-guest-procfs-memfd-check` & `make macos-guest-procfs-memfd-sanitize-check` (`M5_PROCFS_MEMFD_PASS`) with `darwin_linux_guard.py` reporting `same`.
- **GDB/LLDB JIT debug interface (`include/shiraz/darwin/guest/gdb_jit.hpp`, `native/darwin/guest/{gdb_jit,loader}.cpp`):** Exported default-visible `__jit_debug_descriptor` and `__jit_debug_register_code()` (present in `build/macos/libshiraz-guest.so`), building bounded relocated ELF64 AArch64 symfiles on `Loader::link()` with RAII teardown and zero static destructors (`make macos-guest-gdb-jit-check` & `make macos-guest-gdb-jit-sanitize-check`: `M5_GDB_JIT_PASS`).
- **Complete 15-library guest NDK provider map (`native/darwin/guest/{aaudio,mediandk,guestgles1,guestegl,bridge}.cpp`):** Added Darwin guest providers for `libaaudio.so` (65 exports, validated callbacks via `AdmissionDomain`/`Lifecycle`/`GuestTlsCleanupScope`, pre-unmap drain, and Linux `CLOCK_MONOTONIC`/`CLOCK_BOOTTIME` translation), `libmediandk.so` (132 `AMedia*`/`AImage*` exports with explicit rejection of unbridged async guest callbacks), and `libGLESv1_CM.so` (158 typed ANGLE GLES 1.1 exports loaded automatically alongside `libEGL_shim.so`). Verified live in normal and hardened builds via `make macos-guest-ndk-map-check` (`M5_NDK_MAP_PASS`) and `make macos-guest-egl-check`. Checklist totals remain **65 verified / 7 partial / 19 open** (keeping all `18` M5 guest rows `[ ]` until the strict Developer ID Team-ID ART signing gate passes).

### 2026-12-05 SDL2 Gamepad, Pointer Capture, Rumble & Extended MotionEvent Stack (M2 Pro, macOS 27.2.1)

- **SDL2 controller & haptics build (`scripts/bootstrap_sdl.py`):** Enabled `--enable-joystick`, `--enable-joystick-virtual`, and `--enable-haptic` (with `--disable-hidapi-libusb`), linking macOS `libSDL2.a` against Apple SDK `GameController`, `CoreHaptics`, and `ForceFeedback` frameworks with zero Homebrew dependencies (`make macos-runtime-deps-audit` -> `MACOS_RUNTIME_DEPS_AUDIT_PASS libraries=46 executables=2 homebrew_refs=0`).
- **Gamepad tracker, pointer capture & mouse buttons (`include/shiraz/gamepad.hpp`, `native/presentation.cpp`, `native/jni_surface.cpp`):** Added `GamepadTracker` (stick/trigger normalization, D-Pad hat synthesis, L2/R2 threshold hysteresis, `FLAG_CANCELED` detach/focus-loss release), `View.requestPointerCapture()` / `SDL_SetRelativeMouseMode` (`SOURCE_MOUSE_RELATIVE`), non-left mouse button events (`SOURCE_MOUSE`), dual-motor controller rumble (`request_gamepad_rumble`), and extended `AInputEvent` joystick/relative-mouse axes (`include/shiraz/ndk/input.h`, `native/ndk_input.cpp`).
- **Java framework & verification:** Updated `MotionEvent` (48-axis `PointerCoords`, `BUTTON_*`), `InputDevice`, `InputManager`, `VibrationEffect`, `View`, `ViewGroup`, `ViewTreeObserver`, `Window`, `Activity`, `DialogOverlay`, `PopupWindow`, and `ActivityRunner`. Verified `make macos-gamepad-check` (`GAMEPAD_TEST_PASS`), `make macos-game-input-smoke` (`GAME_INPUT_SMOKE_OK` on OpenJDK & ART), `make macos-input-device-range-smoke` (`INPUT_DEVICE_RANGE_OK`), `GenericMotionListenerSmoke` (`GENERIC_MOTION_LISTENER_OK`), `make macos-ndk-test`, `test-presentation`, `macos-runtime-jni-smoke` (`SHIRAZ_JNI_SURFACE_OK`), and `macos-runtime-smoke` (`MACOS_RUNTIME_SMOKE_OK`). Checklist totals stand at **66 verified / 7 partial / 19 open** (`92` items; `Input & windowing` `9/9`).

### 2026-12-05 Wave 3: 71 Guest Thunks, Readable Clock IDs, 16 KiB RELRO Compat & Live Godot 4.3 MoltenVK Gameplay (`0.370.0`)

- **71 non-Vulkan Darwin guest exports:** Added 49 verified ANGLE `<GLES3/gl3.h>` functions (`include/shiraz/darwin/guest/guestegl_symbols.inc`, `typed_gles=154` in `make macos-guest-egl-check`), `AAsset_getLength`/`AAsset_getRemainingLength{,64}`/`AAsset_isAllocated`/`AAsset_seek{,64}` (`native/darwin/guest/bitmap.cpp`, `macos-guest-asset-check`), `libm` (`asinf`, `nextafter`, `ilogb`, `ldexpf`, `ldexp`), wide-char (`wcscpy`, `wmemcpy`, `wmemset`), validated ASCII `*_l` POSIX locale helpers (`isalpha_l`..`toupper_l`), `if_nametoindex`, `pthread_gettid_np`, `mkfifo`, `mkstemp`, `popen`, `pclose`, and `setbuf`, verified across normal, hardened (`allow-jit`), and sanitized guest builds.
- **Bionic 16 KiB RELRO boundary compatibility & readable clocks (`native/darwin/guest/image.cpp`, `sync.cpp`, `scripts/generate_guest_io.py`):** Allowed non-executable 4 KiB-aligned `PT_GNU_RELRO` boundary pages shared with mutable `.data`/`.bss` to remain writable (`tests/darwin/guest/relro_boundary_fixture.c`, `make macos-guest-shared-page-check`: `relro_boundary_16k=1`) while sealing full RELRO-only 16 KiB pages `PROT_READ` and rejecting executable overlap; added readable `CLOCK_MONOTONIC_RAW`, `CLOCK_REALTIME_COARSE`, `CLOCK_MONOTONIC_COARSE`, `CLOCK_PROCESS_CPUTIME_ID`, and `CLOCK_THREAD_CPUTIME_ID` (`make macos-guest-sync-check`: `monotonic_raw=1 boottime=1 boottime_cond_rejected=1`).
- **Live Godot 4.3 `Abra-Ca Bubble` MoltenVK walkthrough & verification:** Unchanged `GGJ2025.apk` loaded `libgodot_android.so` (95 ctors, `43,924` `tpidr_el0` sites) + `libc++_shared.so` (1 ctor) with `0` unresolved symbols, initialized `Vulkan 1.2.357 - Forward Mobile` on `Apple M2 Pro` + `SHIRAZ_OPENSL_OUTPUT rate=44100 channels=2 bits=16` (`0` clock errors), and passed an interactive walkthrough (`SHIRAZ_LIVE_INPUT` + `SHIRAZ_PRESENT_SNAPSHOT` under `seatbelt-app-sandbox`) across Splash -> Main Menu -> *New Game* Cutscene -> Level 1 puzzle gameplay & pointer drag -> Pause -> live portrait (`840×1440`) ↔ landscape (`1280×720`) resize -> *Back to Game* resume -> clean `close` (`status: 0`). Closes `Vulkan (after GLES)` `[x]` (`Graphics & Metal/ANGLE` **17/17**), raising macOS totals to **67 verified / 6 partial / 19 open** (`92` items; keeping all `18` Section 2 M5 guest rows `[ ]` until the strict Developer ID Team-ID signing gate passes). All 18 `macos-guest-*`/`macos-live-vulkan-check` checks, `make macos-ndk-test`, `make macos-runtime-deps-audit`, `make macos-embedding-launcher-check`, host OS smoke (`--stubs` and full), `1323` Python tests (`skipped=32`), and `3`-OS CI (`Cross-platform matrix`, `macOS native checks`, `Code quality`, `Shiraz website`) passed.

### 2026-12-06 Wave 7: Darwin ARM64 `mterp`, Guest `FUTEX_WAKE_OP`, `CameraManager` + Seatbelt `device-camera` (`0.371.0`/`0.372.0`)

- **Darwin ARM64 ART `mterp` (`patches/art-darwin-mterp.patch`, `scripts/bootstrap_runtime.py`, `tests/java/MterpHeapRefSmoke.java`, `mk/darwin.mk`):** Removed `ART_USE_CXX_INTERPRETER=1`, enabled `kMterpImplKind` on `darwin-arm64`, added `DECOMPRESS_HEAP_REF`/`DECOMPRESS_HEAP_REF_NONNULL` (`orr xreg, xreg, #0x10000000000`) plus 64-bit `cbnz x...` exception checks across `mterp/arm64/*.S`, and fixed `art/runtime/Android.mk` wildcard prerequisites on `gen_mterp.py`. `make macos-mterp-smoke` passes on OpenJDK + ART (`MTERP_HEAP_REF_SMOKE_OK`) and direct `dalvikvm -Xcheck:jni -Xusejit:false -Xint` passes across all 4 collectors (`CMS`, `SS`, `GSS`, `MS`), alongside `network-probe-smoke` (`40/40 PASS`), `macos-keystore-smoke`, `macos-art-jit-remap-fault-check`, `macos_gpu_canvas_smoke.py` (`8/8`), `macos-headless-check`, `macos-embedding-launcher-check`, `macos-browser-base-check`, `macos-runtime-deps-audit`, and `1,325` Python unit tests (`skipped=31`). Promotes Row 4 (`Interpreter-only first, JIT next, AOT last`) to `[~]`: **67 verified / 7 partial / 18 open** (`92` items; Runtime hosting `6/4/0`; all `18` `[ ]` items are M5 guest signing gates).
- **Linux `FUTEX_WAKE_OP` for guest ELF code (`native/darwin/guest/process.cpp`, `tests/darwin/guest/process_probe.cpp`):** Implemented `command == 5` (`FUTEX_WAKE_OP` atomic CAS ops `SET`/`ADD`/`OR`/`ANDN`/`XOR`, `OPARG_SHIFT`, signed `EQ`/`NE`/`LT`/`LE`/`GT`/`GE` compare, and conditional `uaddr2` wakeups), unblocking contended Qt5 `QSemaphore::release` (`val3 = 0x21000000`) calls in `OsmAndCore` worker threads during warm teardown. Verified under normal, hardened (`allow-jit`), and ASan+UBSan (`make macos-guest-process-check`, `make macos-guest-process-sanitize-check`).
- **`CameraManager` host discovery & Seatbelt `device-camera` (`java/android/hardware/camera2/CameraManager.java`, `src/shiraz/sandbox.py`, `tests/java/CameraManagerSmoke.java`, `tests/test_sandbox.py`):** Wired `CameraManager.getCameraIdList()`/`getCameraCharacteristics()`/`getCameraExtensionCharacteristics()` to `NativeCapture.cameraCount()` (`make macos-capture-api-smoke`: `CAMERA_MANAGER_SMOKE_OK`) and added `(allow device-camera)` to Seatbelt SBPL profiles so `AVCaptureDevice` discovery works without weakening `android.permission.CAMERA` or macOS TCC capture gates.
- **Wave 7 startup benchmarks (`scripts/benchmark_startup.py` on Metal/`skia-ganesh`, `runs=2`, `0/18` failures) & live 239-case `api-probe` walkthrough:**
  - `2048` (`--frames 3`): cold median `2,560.15 ms` (`min=1,451.54`), warm `1,119.99 ms` (`min=1,112.75`), `WarmArtPool` `406.46 ms` (`min=392.78`, standby boot `1,738.56 ms`).
  - `F-Droid` (`--frames 5`): cold median `2,896.66 ms` (`min=2,847.46`), warm `2,627.69 ms` (`min=2,587.67`), `WarmArtPool` `1,711.07 ms` (`min=1,572.12`, standby boot `416.00 ms`).
  - `OsmAnd+` (`--frames 3`, `SHIRAZ_GUEST_LOADER=1`): cold median `10,978.10 ms` (`min=10,734.14`), warm `9,832.26 ms` (`min=9,787.29`), `WarmArtPool` `4,575.33 ms` (`min=4,552.50`, standby boot `457.53 ms`); sandboxed `F-Droid` (`--frames 10`) and `OsmAnd+` (`--frames 20`) snapshots exited `0`.
  - Live interactive 239-case `api-probe` (`7565cacc`, `SHIRAZ_GUEST_LOADER=1`, `seatbelt-app-sandbox`): **220 PASS**, **19 SKIPPED** (`17` manual + `2` absent: `hardware.sensors`, `hardware.vibrator`), **0 FAIL**, **0 UNSUPPORTED**, **0 TIMEOUT**, **0 NOT_RUN**, with `hardware.camera_inventory == PASS` (`446 ms`, sum of 239 case durations `6,296 ms`, wall clock `102.95 s`).
