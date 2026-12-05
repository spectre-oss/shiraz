# Native NDK Libraries, OS Bridges, Guest Loaders & Patch Catalog

Technical specification for Shiraz `0.363.2` ([VERSION](../../VERSION)) covering the 15 tracked Android API 35 NDK shared libraries (887 audited C symbols), host OS JNI/IPC/Looper/SQLite/resource bridges, Linux `LD_PRELOAD` + Bionic linker integration, Digitalis ARM64-on-`x86_64` `NativeBridge` v3 proxies, macOS Apple Silicon and Windows guest ELF64 loaders/OS shims, and the 58-patch `patches/` tree.

---

## 1. Scope & Architecture

Shiraz executes unmodified Android APKs on desktop hosts without a kernel Binder driver, Android system image, or VM. Host Java/ART processes invoke JNI bridges and platform NDK entrypoints compiled directly against host ABIs, while foreign-ABI or Bionic-linked native `.so` libraries (`armeabi-v7a` excluded; `arm64-v8a` and `x86_64` targeted) enter through one of four loading mechanisms:

1. **Linux Host + Bionic Linker**: Host `x86_64`/`aarch64` ART preloads four platform libraries (`LD_PRELOAD` or private glibc `--preload`), while Bionic-linked guest `.so` files resolve through `.local/lib/libc_bio.so` / `libdl_bio.so` / `libpthread_bio.so` (`BIONIC_LD_LIBRARY_PATH`).
2. **Linux `x86_64` + Digitalis (`NativeBridge` v3)**: `art_standalone` delegates `arm64-v8a` ELF `ET_DYN` DSOs via `-XX:NativeBridge=.../libberberis_arm64.so`, which translates ARM64 instructions to `x86_64` and dispatches NDK/libc calls through `libberberis_proxy_*.so` thunks.
3. **macOS Apple Silicon (`darwin/arm64`) Guest Loader**: A self-contained Mach-O-hosted ELF64 `ET_DYN` loader maps AArch64 Bionic DSOs into `MAP_JIT` regions, rewrites `mrs/msr tpidr_el0` and `svc #0` instructions to jump islands, optionally gates indirect transfers via `AdmissionDomain`, and binds imports to AAPCS64 closure providers.
4. **Windows (`win32`) Guest Loader & OS Shims**: Same-ISA ELF64 parser/relocator (`EM_X86_64` / `EM_AARCH64`), SysV↔Win64 machine-code thunk emitter, AArch64 `tpidr_el0`/`svc`/`x18` scanner, and `shiraz-win32-host.dll` backing Win32-targeted NDK libraries.

```mermaid
flowchart TD
    ART["Standalone ART / DalvikVM"] -->|"JNI Host Bridges"| HostBridges["Host OS Bridges (SQLite, IPC, Resources, Power, D-Bus)"]
    ART -->|"Linux LD_PRELOAD / --preload"| Preload["libandroid.so + libshiraz-android-process.so + libshiraz-resources.so + libshiraz-android-fonts.so"]
    ART -->|"Linux Bionic dlopen"| Bionic["Bionic Linker (libc_bio.so, libdl_bio.so, libpthread_bio.so)"]
    ART -->|"Linux x86_64 NativeBridge v3"| Digitalis["Digitalis (libberberis_arm64.so + digitalis_*_proxy.cpp)"]
    ART -->|"macOS arm64 NativeBridge"| DarwinGuest["Darwin Guest ELF Loader (MAP_JIT + TPIDR/SVC rewrite + Providers)"]
    WinHost["Windows Host / mingw-w64"] -->|"shiraz-win32-host.dll + Win32 ELF Loader"| WinShims["Win32 OS Shims (WASAPI, Named Pipes, DWrite, Job Objects)"]
    Preload --> NDK["15 API-35 NDK Libraries (887 Audited Symbols)"]
    Digitalis -->|"Proxy Thunks"| NDK
    DarwinGuest -->|"AAPCS64 Closures"| NDK
    WinShims -->|"SHIRAZ_EXPORT"| NDK
```

---

## 2. File & Module Inventory

### 2.1 Core NDK Libraries & Host OS Bridges (`native/`)

| Path | Role | Key Entrypoints / Exports |
|---|---|---|
| [resources.cpp](../../native/resources.cpp) | APK/framework resource & theme bridge over `libandroidfw.so` (`libshiraz-resources.so`) | `Java_android_content_res_Resources_nativeOpen`, `nativeOpenSystem`, `nativeConfigure`, `nativeValue`, `nativeThemeResolve`, `AssetManager_nativeRead` |
| [ndk_assets.cpp](../../native/ndk_assets.cpp) | Directory-backed NDK asset reader (`libandroid.so`) | `shiraz_asset_manager_from_dir`, `AAssetManager_fromJava`, `AAssetManager_openDir`, `AAssetManager_open`, `AAsset_read`, `AAsset_openFileDescriptor64` |
| [ndk_configuration.cpp](../../native/ndk_configuration.cpp) | NDK `AConfiguration` state & diff engine (`libandroid.so`) | `AConfiguration_new`, `AConfiguration_fromAssetManager`, `AConfiguration_diff`, getters/setters (`Mcc`, `Language`, `Density`, `ScreenWidthDp`) |
| [ndk_binder.cpp](../../native/ndk_binder.cpp) | In-process `libbinder_ndk.so` engine (83 symbols) | `AIBinder_Class_define`, `AIBinder_new`, `AIBinder_transact`, `AIBinder_Weak_*`, `AIBinder_DeathRecipient_*`, `AParcel_*`, `AStatus_*` |
| [ndk_input.cpp](../../native/ndk_input.cpp) | `AInputEvent` / `AInputQueue` pipe-backed queue (`libandroid.so`) | `AInputEvent_*`, `AKeyEvent_*`, `AMotionEvent_getHistorical*`, `AInputQueue_attachLooper`, `AInputQueue_getEvent`, `AInputQueue_finishEvent` |
| [ndk_icu.cpp](../../native/ndk_icu.cpp) | Unversioned NDK `libicu.so` ABI shim over host ICU4C (91 symbols) | `u_*`, `ubrk_*`, `ucnv_*`, `ucol_*`, `udat_*`, `uloc_*`, `unorm2_*`, `unum_*`, `ubidi_*`, `uscript_*`, `utext_*`, `utrans_*`, `ucal_*` |
| [ndk_log.cpp](../../native/ndk_log.cpp) | Standalone `liblog.so` with pluggable logger/aborter (18 symbols) | `__android_log_write`, `__android_log_print`, `__android_log_assert`, `__android_log_set_logger`, `__android_log_set_aborter`, `__android_log_is_loggable` |
| [ndk_native_activity.cpp](../../native/ndk_native_activity.cpp) | `ANativeActivity` host state registry (`libandroid.so`) | `shiraz_native_activity_create`, `ANativeActivity_finish`, `_setWindowFormat`, `_setWindowFlags`, `_showSoftInput`, `_hideSoftInput` |
| [ndk_nnapi.cpp](../../native/ndk_nnapi.cpp) | CPU reference NNAPI tensor engine (`libneuralnetworks.so`, 43 symbols) | `ANeuralNetworks_getDeviceCount`, `ANeuralNetworksModel_*`, `ANeuralNetworksCompilation_*`, `ANeuralNetworksExecution_compute` |
| [ndk_system_services.cpp](../../native/ndk_system_services.cpp) | Performance hint, thermal, OBB storage (`libandroid.so`) | `APerformanceHint_*`, `AWorkDuration_*`, `ASessionCreationConfig_*`, `AThermal_*`, `AStorageManager_*`, `AObbScanner_getObbInfo` |
| [system_fonts.cpp](../../native/system_fonts.cpp) | NDK font catalog via Fontconfig / CoreText (`libandroid.so`) | `ASystemFontIterator_open`, `ASystemFontIterator_next`, `AFont_getFontFilePath`, `AFont_getWeight`, `AFont_isItalic`, `AFont_getCollectionIndex` |
| [android_font_files.c](../../native/android_font_files.c) | `LD_PRELOAD` `fopen`/`fopen64` font redirector (`libshiraz-android-fonts.so`) | `fopen`, `fopen64` (maps `/system/etc/fonts.xml` & 18 `/system/fonts/*.ttf` to `SHIRAZ_ANDROID_FONT_DIR`) |
| [android_process_compat.c](../../native/android_process_compat.c) | `LD_PRELOAD` process & Bionic heap/stat bridge (`libshiraz-android-process.so`) | `__system_property_get`, `bionic_malloc`, `bionic_calloc`, `bionic_realloc`, `bionic_free`, `stat64`, `lstat64`, `access`, `open64` |
| [sqlite.cpp](../../native/sqlite.cpp) | Thread-safe SQLite3 JNI driver (`libshiraz-sqlite.so`) | `Java_shiraz_runtime_NativeSqlite_open`, `_close`, `_prepare`, `_execute`, `_query`, `_scalarString`, `_isReadOnly`, `_autocommit` |
| [looper.cpp](../../native/looper.cpp) | `ALooper` event loop over `epoll`+`eventfd` / `kqueue` (`libandroid.so`) | `ALooper_forThread`, `ALooper_prepare`, `ALooper_acquire`, `ALooper_release`, `ALooper_pollOnce`, `ALooper_pollAll`, `ALooper_wake`, `ALooper_addFd`, `ALooper_removeFd` |
| [shared_memory.cpp](../../native/shared_memory.cpp) | `ASharedMemory` & `MemoryFile` over `memfd_create` / Darwin POSIX shm | `ASharedMemory_create`, `ASharedMemory_getSize`, `ASharedMemory_setProt`, `Java_android_os_MemoryFile_nativeCreate` |
| [fds.cpp](../../native/fds.cpp) | `java.io.FileDescriptor` JNI bridge (`libshiraz-host.so`) | `Java_shiraz_runtime_NativeFd_adopt`, `_open`, `_duplicate`, `_duplicateNumber`, `_number`, `_detach`, `_close`, `_size`, `_readRegion` |
| [file_observer.cpp](../../native/file_observer.cpp) | `inotify` / `libinotify` directory watch bridge (`libshiraz-host.so`) | `Java_android_os_FileObserver_nativeOpen`, `nativeRead`, `nativeClose` |
| [host_process.cpp](../../native/host_process.cpp) | Process identity, `argv[0]`, nice/priority, clocks, memory (`libshiraz-host.so`) | `Java_android_os_Process_setArgV0`, `myTid`, `getStartUptimeMillis`, `setThreadPriority`, `shirazSetDumpable`, `ActivityManager_nativeMemoryInfo`, `Debug_getNativeHeap*` |
| [ipc_channel.cpp](../../native/ipc_channel.cpp) | Framed `AF_UNIX` `SCM_RIGHTS` + peer-cred wire engine ([ipc_channel.hpp](../../include/shiraz/ipc_channel.hpp)) | `shiraz::ipc_pair`, `shiraz::ipc_send`, `shiraz::ipc_receive` |
| [ipc_jni.cpp](../../native/ipc_jni.cpp) | JNI wrapper over `shiraz::ipc_*` (`libshiraz-host.so`) | `Java_shiraz_runtime_NativeIpc_pair`, `send`, `receive`, `shutdown` |
| [ipc_spawn.cpp](../../native/ipc_spawn.cpp) | Isolated child process launcher (`libshiraz-host.so`) | `Java_shiraz_runtime_NativeIpc_spawnNative`, `Java_shiraz_runtime_NativeIpc_waitFor` |
| [notifications.cpp](../../native/notifications.cpp) | `org.freedesktop.Notifications` D-Bus client (`libshiraz-notifications.so`) | `Java_shiraz_runtime_DesktopNotifications_open`, `close`, `capabilities`, `post`, `cancel`, `closed` |
| [power.cpp](../../native/power.cpp) | Idle-sleep inhibition via `systemd-logind` / macOS `IOPMAssertion` (`libshiraz-power.so`) | `Java_shiraz_runtime_NativePower_acquire`, `active`, `release` |
| [sensors.cpp](../../native/sensors.cpp) | Explicit empty-queue NDK sensor surface (`libandroid.so`) | `ASensorManager_getInstance`, `_getSensorList` (returns 0), `_createEventQueue`, `ASensorEventQueue_enableSensor` (`-ENODEV`) |
| [trace.cpp](../../native/trace.cpp) | Disabled-session `ATrace_*` contract (`libandroid.so`) | `ATrace_isEnabled` (`false`), `ATrace_beginSection`, `ATrace_endSection`, `ATrace_beginAsyncSection`, `ATrace_endAsyncSection`, `ATrace_setCounter` |
| [sync_fence.cpp](../../native/sync_fence.cpp) | Sync fence ABI (`libsync.so`, 4 symbols) | `sync_wait`, `sync_merge`, `sync_file_info`, `sync_file_info_free` |
| [ndk_aaudio.cpp](../../native/ndk_aaudio.cpp) | Low-latency audio (`libaaudio.so`, 65 symbols; ALSA/CoreAudio/WASAPI) | `AAudio_createStreamBuilder`, `AAudioStreamBuilder_*`, `AAudioStream_*` |
| [ndk_amidi.cpp](../../native/ndk_amidi.cpp) | Virtual loopback MIDI queues (`libamidi.so`, 14 symbols) | `AMidiDevice_*`, `AMidiInputPort_*`, `AMidiOutputPort_*` |
| [ndk_camera2.cpp](../../native/ndk_camera2.cpp) | Typed Camera2 tag store & explicit disconnected boundary (`libcamera2ndk.so`, 45 symbols) | `ACameraManager_*`, `ACameraMetadata_*`, `ACameraDevice_*`, `ACaptureRequest_*`, `ACameraCaptureSession_*` |
| [ndk_openmaxal.cpp](../../native/ndk_openmaxal.cpp) | OpenMAX AL 1.0.1 COM engine & `XA_IID_*` constants (`libOpenMAXAL.so`, 13 symbols) | `xaCreateEngine`, `xaQueryNumSupportedEngineInterfaces`, `xaQuerySupportedEngineInterfaces`, `XA_IID_*` |
| [ndk_vulkan.cpp](../../native/ndk_vulkan.cpp) | Dynamic host ICD loader + Android surface/AHB extensions (`libvulkan.so`, 32 symbols) | `vkGetInstanceProcAddr`, `vkCreateAndroidSurfaceKHR`, `vkCreateSwapchainKHR`, `vkGetAndroidHardwareBufferPropertiesANDROID` |
| [ndk_surface_control.cpp](../../native/ndk_surface_control.cpp), [ndk_imagedecoder.cpp](../../native/ndk_imagedecoder.cpp), [ndk_media_container.cpp](../../native/ndk_media_container.cpp), [media_ndk.cpp](../../native/media_ndk.cpp), [opensles.cpp](../../native/opensles.cpp) | SurfaceControl/Transaction state, PNG/JPEG/WebP `AImageDecoder`, WAV/MP4 `AMediaExtractor`/`AMediaMuxer`, `AMediaFormat`/`AMediaCodec` fallback, OpenSL ES 1.0.1 COM | `ASurfaceControl_*`, `ASurfaceTransaction_*`, `AImageDecoder_*`, `AMediaExtractor_*`, `AMediaMuxer_*`, `AMediaDataSource_*`, `slCreateEngine` |

### 2.2 Digitalis ARM64-on-`x86_64` Proxies & Headers (`native/`)

| Path | Role | Key Entrypoints / Structs |
|---|---|---|
| [digitalis_bridge.cpp](../../native/digitalis_bridge.cpp) | `NativeBridgeCallbacks` v3 adapter over `berberis::GuestLoader` | `NativeBridgeItf`, `berberis::ShirazRegisterGuestNatives`, `berberis::GetJMethodShorty`, `berberis::ShirazTraceJniObjectResult` |
| [digitalis_guest_tls.cpp](../../native/digitalis_guest_tls.cpp) | Experimental AOSP16 guest Bionic TLS & pthread registry | `ShirazRetainCreatedGuestThread`, `ShirazCompleteGuestThreadCreation`, `ShirazGuestJoinThread`, `ShirazGuestKillThread`, `ShirazAttachedGuestStack` |
| [digitalis_file_profile.cpp](../../native/digitalis_file_profile.cpp) | Guest syscall path virtualization & instruction/fault tracers | `ShirazGuestProfilePath`, `ShirazGuestProfileStat`, `ShirazTraceGuestFile`, `ShirazTraceGuestFaultMaps`, `ShirazTraceGuestPc` |
| [digitalis_libc_proxy.cpp](../../native/digitalis_libc_proxy.cpp) | Guest `libc.so.6` trampoline proxy (Bionic structs → glibc) | `InitProxyLibrary`, `PropertiesInit`, `CloneForFork`, `ThreadCreate`, `ThreadJoin`, `KeyCreate`, `CurrentThreadAttributes`, `Unsupported` |
| [digitalis_libm_proxy.cpp](../../native/digitalis_libm_proxy.cpp) | Guest `libm.so.6` math trampolines | `InitProxyLibrary` (exports 82 `float`/`double` `cmath` thunks) |
| [digitalis_android_runtime_proxy.cpp](../../native/digitalis_android_runtime_proxy.cpp) | `libnativehelper.so` JNI `FileDescriptor` proxy | `InitProxyLibrary` (`AFileDescriptor_create`, `AFileDescriptor_getFd`, `AFileDescriptor_setFd`) |
| [digitalis_nativewindow_proxy.cpp](../../native/digitalis_nativewindow_proxy.cpp) | `libandroid.so` window & hardware-buffer proxy (17 symbols) | `InitProxyLibrary` (`ANativeWindow_*`, `AHardwareBuffer_*`) |
| [digitalis_egl_proxy.cpp](../../native/digitalis_egl_proxy.cpp) | `libEGL_shiraz.so.1` proxy + dynamic `eglGetProcAddress` wrapper | `InitProxyLibrary`, `lookup` (delegates GLES1 lookup to `ShirazLookupGuestGles1`) |
| [digitalis_gles1_proxy.cpp](../../native/digitalis_gles1_proxy.cpp) | `libGLESv1_CM.so.1` proxy from `digitalis-gles1.inc` | `InitProxyLibrary`, `ShirazLookupGuestGles1` |
| [digitalis_mediandk_proxy.cpp](../../native/digitalis_mediandk_proxy.cpp) | `libmediandk.so` proxy bridge (`dlsym` from `libandroid.so` / `UnsupportedMedia`) | `InitProxyLibrary`, `UnsupportedMedia` |
| [guest_pthread_attributes.h](../../native/guest_pthread_attributes.h) | 56-byte LP64 Bionic `pthread_attr_t` ↔ glibc converter | `ShirazGuestPthreadAttributes`, `shiraz_guest_attr::*`, `ShirazHostPthreadAttributes` |
| [guest_resolver.h](../../native/guest_resolver.h) | 48-byte LP64 Bionic `addrinfo` & `EAI_*` mapper | `ShirazGuestAddrInfo`, `ShirazGuestGetAddrInfo`, `ShirazGuestFreeAddrInfo`, `ShirazGuestGaiStrerror` |
| [guest_stack_environment.h](../../native/guest_stack_environment.h) | Bounded `environ` frame injector above guest SP | `shiraz_stack_environment` |

### 2.3 macOS (`darwin/arm64`) Guest ELF Loader (`include/shiraz/darwin/guest/`, `native/darwin/guest/`)

| Path Group | Role | Key Entrypoints / Types |
|---|---|---|
| [elf.hpp](../../include/shiraz/darwin/guest/elf.hpp), [elf.cpp](../../native/darwin/guest/elf.cpp) | Sectionless ELF64 AArch64 `ET_DYN` parser | `shiraz::guest::parse_elf`, `Elf`, `Segment`, `Symbol`, `Relocation`, `Version` |
| [decode.hpp](../../include/shiraz/darwin/guest/decode.hpp), [decode.cpp](../../native/darwin/guest/decode.cpp) | Capstone ARM64 CFG analyzer for `tpidr_el0`, `svc`/`hvc`/`smc`, `BR`/`BLR`/`RET` | `analyze_thread_pointers`, `inspect_thread_pointers`, `classify_indirect_transfer` |
| [image.hpp](../../include/shiraz/darwin/guest/image.hpp), [image.cpp](../../native/darwin/guest/image.cpp) | `MAP_JIT` image mapper, `JitWriteScope`, relocation verifier, island patcher | `Image::Image`, `Image::relocate`, `Image::seal`, `Image::initialize`, `Image::finalize` |
| [loader.hpp](../../include/shiraz/darwin/guest/loader.hpp), [loader.cpp](../../native/darwin/guest/loader.cpp) | Namespace dependency resolver (`DT_NEEDED`, symbol versioning, lifecycle hooks) | `Loader::link`, `Loader::open`, `Loader::symbol`, `Loader::finalize_images` |
| [bridge.cpp](../../native/darwin/guest/bridge.cpp) | Darwin `NativeBridge` entry + `SHIRAZ_ISOLATED_ADMISSION_PROBE` sandbox | `guest_admission_transfer`, `load`, `ProcessNamespace` |
| [admission_domain.hpp](../../include/shiraz/darwin/guest/admission_domain.hpp), `admission_*.cpp` | Experimental indirect-CFG transfer validation & staged image admission | `AdmissionDomain`, `AdmissionDomain::Invocation`, `AdmissionDomain::route`, `StagedExtension` |
| [tls.hpp](../../include/shiraz/darwin/guest/tls.hpp), [tls.cpp](../../native/darwin/guest/tls.cpp), `tpidr.S`, `bionic_thread_objects.hpp` | Prepared guest TLS, `GuestImageReservation` / `GuestHeapReservation`, cached self tables | `prepare_guest_tls`, `shiraz_guest_cached_pthread_self`, `GuestTlsCleanupScope` |
| [providers.hpp](../../include/shiraz/darwin/guest/providers.hpp), [providers.cpp](../../native/darwin/guest/providers.cpp), `dynamic.cpp`, `stdio.cpp`, `io.cpp`, `memory.cpp`, `sync.cpp`, `signals.cpp`, `thread.cpp`, `networking.cpp`, `math.cpp`, `cxx.cpp`, `zlib.cpp`, `log.cpp`, `guestegl.cpp`, `bitmap.cpp`, `opensles.cpp`, `vulkan.cpp`, `jni.cpp`, `path.cpp` | Darwin guest personality SONAME providers (`libc.so`, `libdl.so`, `libm.so`, `libstdc++.so`, `libz.so`, `liblog.so`, `libandroid.so`, `libjnigraphics.so`, `libEGL.so`, `libGLESv2.so`, `libGLESv3.so`, `libOpenSLES.so`, `libvulkan.so`) | `core_personality`, `dynamic_personality`, `native_personality`, `fixed_export`, `explicit_noreturn_export`, `guest_graphics_providers`, `android_provider`, `bitmap_provider`, `opensles_provider`, `guest_vulkan_provider` |

### 2.4 Windows Guest Loader & OS Shims (`include/shiraz/win32/`, `native/win32/`)

| Path | Role | Key Entrypoints / Exports |
|---|---|---|
| [elf_loader.hpp](../../include/shiraz/win32/guest/elf_loader.hpp), [elf_loader.cpp](../../native/win32/guest/elf_loader.cpp) | Win32 ELF64 parser/relocator, SysV↔Win64 thunks, W^X `ExecutablePage`, ARM64 scanner | `parse_elf64_image`, `apply_rela_relocations`, `emit_sysv_to_win64_thunk`, `emit_win64_to_sysv_thunk`, `scan_aarch64_code`, `ExecutablePage::publish`, `win32_bionic_personality_libraries` |
| [audio_output.cpp](../../native/win32/audio_output.cpp) | WASAPI audio output (`IAudioClient`, `IAudioRenderClient`) | `shiraz_win32_audio_probe_default`, `_open`, `_write`, `_close` |
| [choreographer.cpp](../../native/win32/choreographer.cpp) | `DwmFlush` + `CREATE_WAITABLE_TIMER_HIGH_RESOLUTION` vsync pacing | `shiraz_win32_choreographer_refresh_hz`, `_period_ns`, `_wait_vsync` |
| [d3d11_probe.cpp](../../native/win32/d3d11_probe.cpp), [d3d11_probe.hpp](../../include/shiraz/win32/d3d11_probe.hpp) | DXGI adapter probe & Per-Monitor v2 DPI awareness | `win32_enable_per_monitor_v2_dpi`, `win32_window_dpi_density` |
| [gpu_stub.cpp](../../native/win32/gpu_stub.cpp) | Software-canvas `shiraz::gpu_*` stub for Windows presentation tests | `shiraz::gpu_initialize` (returns `false`), `gpu_present` (returns `false`) |
| [hardware_buffer.cpp](../../native/win32/hardware_buffer.cpp) | `CreateFileMapping` `AHardwareBuffer` (`shiraz_win32_hwbuf_*`) | `AHardwareBuffer_*`, `shiraz_win32_hwbuf_*`, `shiraz_hardware_buffer_export` |
| [host_process.cpp](../../native/win32/host_process.cpp) | Process/thread ID, QPC monotonic, `GetTickCount64` boottime, memory | `shiraz_win32_pid`, `_tid`, `_monotonic_ns`, `_boottime_ns`, `_memory_info`, `_page_size` |
| [ipc_channel.cpp](../../native/win32/ipc_channel.cpp) | Length-prefixed Named Pipes `\\.\pipe\shiraz-*` (`PIPE_REJECT_REMOTE_CLIENTS`) | `shiraz_win32_ipc_listen`, `_accept`, `_connect`, `_peer_pid`, `_send`, `_recv`, `_close` |
| [location.cpp](../../native/win32/location.cpp) | Windows location availability & coordinate bridge | `shiraz_win32_location_status`, `shiraz_win32_location_last_known` |
| [looper.cpp](../../native/win32/looper.cpp) | `WaitForMultipleObjects` looper (capped at `MAXIMUM_WAIT_OBJECTS - 1`) | `shiraz_win32_looper_for_thread`, `_prepare`, `_acquire`, `_release`, `_wake`, `_add_handle`, `_remove_handle`, `_poll_once` |
| [native_window.cpp](../../native/win32/native_window.cpp) | Software `ANativeWindow` double-buffered RGBA/ARGB surface | `shiraz_window_create`, `ANativeWindow_*`, `shiraz_window_copy_argb`, `shiraz_window_post_argb*` |
| [notifications.cpp](../../native/win32/notifications.cpp) | Win32 desktop notifications backend | `shiraz_win32_notifications_available`, `_post`, `_cancel`, `_active_count` |
| [platform_services.cpp](../../native/win32/platform_services.cpp) | IP Helper connectivity, DPAPI, SAPI5 TTS, WASAPI capture, Clipboard, Camera probes | `shiraz_win32_connectivity_summary`, `_dpapi_protect`, `_dpapi_unprotect`, `_tts_probe`, `_audio_capture_probe`, `_clipboard_*`, `_camera_probe` |
| [process_spawn.cpp](../../native/win32/process_spawn.cpp) | `CreateProcessW` (`CREATE_SUSPENDED \| CREATE_NO_WINDOW`) + `KILL_ON_JOB_CLOSE` | `shiraz_win32_spawn_process`, `_wait_process`, `_close_process` |
| [sandbox.cpp](../../native/win32/sandbox.cpp) | Job Object memory/process/UI limits + `CreateRestrictedToken` | `shiraz_win32_sandbox_create_job`, `_create_restricted_token`, `_close` |
| [shared_memory.cpp](../../native/win32/shared_memory.cpp) | `CreateFileMapping` anonymous shared regions (`0x4000+` handle table) | `shiraz_win32_shm_create`, `_get_size`, `_set_prot`, `_map`, `_unmap`, `_dup`, `_close` |
| [sync_fence.cpp](../../native/win32/sync_fence.cpp) | Manual-reset `HANDLE` event fences (`0x6000+` handle table) | `shiraz_win32_fence_create`, `_signal`, `_wait`, `_merge`, `_dup`, `_close` |
| [system_fonts.cpp](../../native/win32/system_fonts.cpp) | DirectWrite `IDWriteFactory` system font file enumerator | `shiraz_win32_enumerate_system_fonts` |
| [video_codec.cpp](../../native/win32/video_codec.cpp) | Media Foundation decoder availability probe (H.264/HEVC/VP9/AV1) | `shiraz_win32_video_has_decoder` |

---

## 3. Detailed Specifications

### 3.1 API 35 NDK Library Inventory (15 Libraries, 887 Audited Symbols)

Verified by [audit_ndk_apis.py](../../scripts/audit_ndk_apis.py) (`--require-complete`, via `nm -D --defined-only` on Linux and `nm -gU` on macOS) and defined in [ndk.mk](../../mk/ndk.mk) and [ndk_final_goal.md](../../docs/ndk_final_goal.md):

| Library | Tracked Symbols | API Families | Backing Implementation |
|---|---:|---|---|
| `libandroid.so` | 316 | 18 (`ANativeWindow`, `AHardwareBuffer`, `ASharedMemory`, `ALooper`, `AChoreographer`, `ASensor`, `AFont`, `ATrace`, `AConfiguration`, `AInput`, `ANativeActivity`, `AAsset`, `ASurfaceControl`, `ASurfaceTexture`, `AImageDecoder`, `APerformanceHint`, `AThermal`, `AStorageManager`) | `native_window.cpp`, `hardware_buffer.cpp`, `shared_memory.cpp`, `looper.cpp`, `choreographer.cpp`, `sensors.cpp`, `system_fonts.cpp`, `trace.cpp`, `ndk_*.cpp`, `media_ndk.cpp` |
| `libmediandk.so` | 132 | 8 (`AMediaFormat`, `AMediaCodec`, `AMediaExtractor`, `AMediaMuxer`, `AMediaDataSource`, `AMediaCrypto`, `AMediaDrm`, `AImageReader`) | `media_ndk.cpp`, `ndk_media_container.cpp`, `media_crypto.cpp`, `image_reader.cpp` |
| `libicu.so` | 91 | 1 (`ICU4C` unversioned `u_*`, `ubrk_*`, `ucnv_*`, `ucol_*`, `udat_*`, `uloc_*`, `unorm2_*`, `unum_*`, `ubidi_*`, `uscript_*`, `utext_*`, `utrans_*`, `ucal_*`) | `ndk_icu.cpp` forwarding to `U_ICU_ENTRY_POINT_RENAME(...)` in host `libicuuc` + `libicui18n` |
| `libbinder_ndk.so` | 83 | 3 (`AIBinder`, `AParcel`, `AStatus`) | `ndk_binder.cpp` (in-process transactions, weak/death links, binary parcel) |
| `libaaudio.so` | 65 | 1 (`AAudio`) | `ndk_aaudio.cpp` (ring buffer + callback thread → ALSA / CoreAudio / WASAPI) |
| `libcamera2ndk.so` | 45 | 1 (`ACamera2`) | `ndk_camera2.cpp` (full typed tag store; `ACameraManager_openCamera` → `ACAMERA_ERROR_CAMERA_DISCONNECTED`) |
| `libneuralnetworks.so` | 43 | 1 (`ANeuralNetworks`) | `ndk_nnapi.cpp` (CPU reference engine supporting 18 ops: `ADD`, `SUB`, `MUL`, `DIV`, `FULLY_CONNECTED`, `RELU{,1,6}`, `LOGISTIC`, `TANH`, `SOFTMAX`, `RESHAPE`, `CONCATENATION`, `MEAN`, `ARGMAX`, `ARGMIN`, `TRANSPOSE`, `CAST`) |
| `libvulkan.so` | 32 | 1 (`Vulkan`) | `ndk_vulkan.cpp` (dynamic host ICD loader + `VK_KHR_android_surface` + `AHardwareBuffer` extensions) |
| `liblog.so` | 18 | 1 (`log`) | `ndk_log.cpp` |
| `libamidi.so` | 14 | 1 (`AMidi`) | `ndk_amidi.cpp` (virtual loopback `std::deque<MidiPacket>`) |
| `libnativewindow.so` | 14 | 1 (`ANativeWindow` + `AHardwareBuffer`) | Symlink to `libandroid.so` |
| `libOpenMAXAL.so` | 13 | 1 (`OpenMAXAL`) | `ndk_openmaxal.cpp` (COM vtables + 10 `XA_IID_*`; unbridged media ops return `XA_RESULT_FEATURE_UNSUPPORTED`) |
| `libOpenSLES.so` | 11 | 1 (`OpenSLES`) | `opensles.cpp` (symlinked from `libOpenSLES.so.1` on Linux) |
| `libjnigraphics.so` | 6 | 1 (`AndroidBitmap`) | `android_bitmap.cpp` |
| `libsync.so` | 4 | 1 (`sync`) | `sync_fence.cpp` (`SYNC_IOC_WAIT`/`MERGE`/`FILE_INFO` on Linux; pipe-backed on macOS) |

### 3.2 `LD_PRELOAD` Platform Symbol Export Model & Bionic Linker Integration

In [runtime.py](../../src/shiraz/runtime.py), Linux launches expose Android platform symbols in process-wide global scope by prepending four libraries to `LD_PRELOAD` (because ART's `System.load` uses `RTLD_LOCAL`, which would hide `AAssetManager_*` and `ANativeWindow_*` from guest DSOs):
1. `build/libshiraz-android-process.so` ([android_process_compat.c](../../native/android_process_compat.c))
2. `build/libandroid.so`
3. `build/libshiraz-resources.so` ([resources.cpp](../../native/resources.cpp))
4. `build/libshiraz-android-fonts.so` ([android_font_files.c](../../native/android_font_files.c))

When `SHIRAZ_RUNTIME_LOADER` is set (private glibc `ld.so` for older hosts lacking required `libstdc++` symbols), `runtime.py` pops `LD_LIBRARY_PATH` and `LD_PRELOAD` from `env` and passes them as `--library-path` and `--preload` directly to the loader binary so spawned child host tools remain isolated. On macOS, `LD_PRELOAD` is not used; `dyld` resolves libraries via `-Djava.library.path` and `@rpath`.

**Bionic Compatibility Shims (`.local/lib/libc_bio.so`, `libdl_bio.so`, `libpthread_bio.so`)**:
- `android_process_compat.c` exports `bionic_malloc`/`bionic_calloc`/`bionic_realloc`/`bionic_free` (searched by Bionic's `dlsym`) and `__system_property_get` (serving `ro.build.version.sdk="27"`, `SHIRAZ_ANDROID_RELEASE`, `SHIRAZ_ANDROID_DISPLAY_ID`, and the 17 properties in [android_profile_properties.h](../../native/android_profile_properties.h), capped at 91 chars before `RTLD_NEXT`).
- `stat64`, `lstat64`, `access`, and `open64` map `/sys/fs/selinux/enforce` and `/proc/self/attr/current` read-only (`EROFS` on write) to `SHIRAZ_GUEST_SELINUX_ENFORCE_FILE` / `SHIRAZ_GUEST_SELINUX_CONTEXT_FILE`, optionally overriding `st_*tim` via `SHIRAZ_GUEST_METADATA_EPOCH` ([virtual_file_metadata.h](../../native/virtual_file_metadata.h)).
- `android_font_files.c` intercepts `fopen`/`fopen64` for `/system/etc/fonts.xml` (`android-fonts.xml`) and 18 allowlisted `/system/fonts/*.ttf` files under `SHIRAZ_ANDROID_FONT_DIR` (64 MiB max, `O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC`, `EROFS` on non-read modes).
- `BIONIC_LD_LIBRARY_PATH` configures Bionic's search path for guest JNI `.so` files.

### 3.3 Wire Formats, Binary Layouts & Protocols

#### `ipc_channel.cpp` Framed Socket Wire Format
- Transport: `AF_UNIX` `SOCK_STREAM` (`ipc_pair` sets `SOCK_CLOEXEC` + `SO_PASSCRED` on Linux; `FD_CLOEXEC` + `SO_NOSIGPIPE` on macOS).
- Packet header (12 bytes, little-endian): `[0..3] magic = 0x315a4853 ("SHZ1")`, `[4..7] payload_size (<= 16 MiB)`, `[8..11] fd_count (<= 128)`.
- Ancillary data: `SCM_RIGHTS` carrying `fd_count` descriptors (`MSG_CMSG_CLOEXEC` on Linux; `fcntl(FD_CLOEXEC)` on macOS) and `SCM_CREDENTIALS` (`ucred.pid`, `ucred.uid`) on Linux or `LOCAL_PEERPID`/`LOCAL_PEERCRED` on macOS.
- On invalid magic, length/fd mismatch, truncated ancillary (`MSG_TRUNC | MSG_CTRUNC`), or `pid < 1`/`uid < 0`, `ipc_receive` shuts down the socket (`SHUT_RDWR`) and returns `-EPROTO`.
- `ipc_spawn.cpp` duplicates the IPC endpoint to fd `3`, preserves fds `0..2`, and isolates fds `>= 4` via `posix_spawn_file_actions_addclosefrom_np` (Linux, failing explicitly if absent) or `POSIX_SPAWN_CLOEXEC_DEFAULT` + `addinherit_np` (macOS).

#### `ndk_binder.cpp` `AParcel` Binary Layout & `AIBinder` Invariants
- `AParcel` stores a contiguous byte vector (`pos` cursor), an `std::vector<AIBinder*>` table (strong-ref incremented on write), and an `std::vector<int>` fd table (`dup()`ed on write, closed on parcel destruction).
- Primitives (`int32`, `uint32`, `int64`, `uint64`, `float`, `double`, `bool` as 1 byte, `uint16`, `int8`) serialize raw host-endian POD bytes without 4-byte padding.
- Strings and byte arrays serialize `[int32 length]` (`-1` for `nullptr`) followed by raw `length` bytes (`int32` arrays write `length * 4` bytes). Strong binders and FDs write `[int32 index]` into their sidecar vectors (`-1` for null/invalid).
- `AIBinder_prepareTransaction` writes the interface descriptor header unless `AIBinder_Class_disableInterfaceTokenHeader` was called; `AIBinder_transact` consumes `in` (always deleting it), verifies the header token (`STATUS_BAD_TYPE` on mismatch), invokes `clazz->onTransact` synchronously in-process, and rewinds `out->pos = 0`. `AIBinder_isRemote` always returns `false`; `AIBinder_fromJavaBinder` / `toJavaBinder` return `nullptr`.

#### `ASharedMemory` Darwin Size-Encoded Name Protocol (`shared_memory.cpp`)
Because macOS `fstat()` on unlinked POSIX `shm_open` objects rounds `st_size` up to 16 KiB (`pageSlack = 16384`) and reports zero `st_dev`/`st_ino`, `create_region(size)` encodes a 64-bit random nonce and the exact 64-bit requested size in 5-bit base-32 (`0-9a-v`, 13 chars each) into a 30-byte name `/shz<13-char-nonce><13-char-size>` (`<= PSHMNAMLEN`), calls `shm_unlink` immediately, and recovers the exact requested size across `dup()`/`SCM_RIGHTS`/child processes via `proc_pidfdinfo(..., PROC_PIDFDPSHMINFO, ...)`.

#### `AObbScanner_getObbInfo` OBB v1 Footer (`ndk_system_services.cpp`)
Reads the final 8 bytes `[uint32_le footer_size][uint32_le magic = 0x01039983]`, then parses `footer_payload` (`sig_version == 1`, `package_version`, `flags`, `pkg_len`, `pkg[pkg_len]`). Directory-backed `AStorageManager_mountObb` succeeds; raw encrypted loop images fail with `AOBB_STATE_ERROR_COULD_NOT_MOUNT`.

#### `sqlite.cpp` Bounds & `notifications.cpp` D-Bus Rules
- `NativeSqlite`: `SQLITE_OPEN_FULLMUTEX`, `busy_timeout=2500`, `SQLITE_LIMIT_LENGTH=16 MiB`, `SQLITE_LIMIT_SQL_LENGTH=2 MiB`, `SQLITE_LIMIT_VARIABLE_NUMBER=4096`, `SQLITE_LIMIT_COLUMN=256`, `SQLITE_LIMIT_EXPR_DEPTH=256`, max 128 connections, max 4096 statements, `Progress` handler aborting after `>50000` VM callbacks or `10s`, and `query()` snapshots capped at `100000` rows / `32 MiB` returning `shiraz/runtime/NativeSqlite$Result(String[], Object[][])`.
- `DesktopNotifications`: Private session D-Bus connection (`max_message_size=128 KiB`, `max_received_size=256 KiB`, `timeout=1500 ms`), subscribes to `NameOwnerChanged` and `NotificationClosed`, validates `GetCapabilities` (`<=64` caps, `[A-Za-z0-9-]`), XML-escapes `&`/`<`/`>` when `body-markup` is supported, and caps active notifications at `256`.

### 3.4 Digitalis (`NativeBridge` v3) & Darwin/Win32 Guest Loader Specs

#### Digitalis Guest TLS & Struct Translation ([build.py](../../scripts/digitalis/build.py), [compile.py](../../scripts/digitalis/compile.py))
- `compile.py` injects hooks into `berberis` sources: `arm64/syscall_emulation.cc` (`ShirazGuestProfilePath`, `ShirazGuestProfileStat`, `ShirazTraceGuestFile`), `interpreter-main.cc` (`ShirazTraceGuestPc`), `guest_signal_handling.cc` (`ShirazTraceGuestFaultMaps`), `jni_trampolines.cc` (`ShirazRegisterGuestNatives`, `ShirazTraceJniObjectResult`), `guest_thread.cc` (`ShirazGuestPthread`, `ShirazGuestBionicTls`), `guest_thread_manager.cc` (`ShirazAttachedGuestStack`), and `guest_thread_pthread_create*.cc` (`ShirazRetainCreatedGuestThread` / `ShirazCompleteGuestThreadCreation`).
- `GuestBionicThreadStorage` mirrors AOSP16 Bionic offsets: `tid` at `+16`, `pid` at `+20`, `bionic_tls` pointer at `+760` inside a 4096-byte `pthread_record`, backed by a 32768-byte `tls_record`.
- `ShirazGuestPthreadAttributes` (`sizeof == 56`, `stack_base@8`, `sched_policy@32`) and `ShirazGuestAddrInfo` (`sizeof == 48`, `canonname@24`, `addr@32`) translate LP64 Bionic layouts to glibc without passing guest pointers directly to glibc.
- `digitalis_libc_proxy.cpp` explicitly aborts (`Unsupported`) on unbridged calls (`__pthread_cleanup_push/pop`, `android_getaddrinfofornet*`, `native_bridge_mallinfo`, `pthread_gettid_np`, etc.).

#### Darwin Guest ELF Loader (`native/darwin/guest/`)
- **Parser (`elf.cpp`)**: Accepts little-endian ELF64 `ET_DYN` `EM_AARCH64` (`183`) without requiring section headers. Caps: file `<= 256 MiB`, image span `<= 512 MiB`, PHDRs `<= 128`, symbols `<= 1 Mi`, relocations `<= 2 Mi`, names `<= 4096` bytes. Namespace totals capped at `1 GiB` span, `2 Mi` symbols, `128 MiB` strings, `128` modules, dependency depth `128`.
- **Decode & Patch (`decode.cpp`, `image.cpp`)**: Uses Capstone (`CS_ARCH_ARM64`) from defined symbols/constructors to trace reachable instructions, rejects unresolved/ambiguous `tpidr_el0` (`0xd53bd040`/`0xd51bd040`) or exception-control (`svc`/`hvc`/`smc`) words, and rewrites reachable sites into `64`-byte jump islands (`8 MiB` island reservation in `AdmissionDeferred` mode). Executable pages use `MAP_JIT` + `pthread_jit_write_protect_np` (`JitWriteScope`).
- **Admission Mode**: If `SHIRAZ_GUEST_ADMISSION=1` or `Loader::link` detects indirect CFG (`"ambiguous unreachable TPIDR/SVC/system-control word"`), `bridge.cpp` switches to `Loader::Mode::AdmissionFixture`, routing indirect `BR`/`BLR`/`RET` transfers through `AdmissionDomain::route` and rejecting callback installation in `SignalRuntime`.
- **Environment Variables**: `SHIRAZ_GUEST_ADMISSION` (`0`/`1`), `SHIRAZ_GUEST_EGL_SHIM`, `SHIRAZ_GUEST_ANDROID_LIB_DIR`, `SHIRAZ_GUEST_VULKAN_LIB`, `SHIRAZ_GUEST_CACHE_CATALOG_FD`, `SHIRAZ_GUEST_TRACE_IMAGES`, `SHIRAZ_GUEST_BINDING_REPORT`.

#### Windows Guest ELF Loader ([elf_loader.cpp](../../native/win32/guest/elf_loader.cpp))
- `parse_elf64_image`: Enforces ELF64 LE `ET_DYN`, `expectedArch` match (`EM_X86_64=62` or `EM_AARCH64=183`), `<= 256 MiB` file, `<= 64` PHDRs, strict W^X (no `PF_W | PF_X`), non-overlapping page-aligned `PT_LOAD` ranges, and `reservationBytes` aligned to `kWin32AllocGranularity` (`65536`, capped at `512 MiB`).
- `apply_rela_relocations`: Supports `R_X86_64_{64=1, GLOB_DAT=6, JUMP_SLOT=7, RELATIVE=8}` and `R_AARCH64_{ABS64=257, GLOB_DAT=1025, JUMP_SLOT=1026, RELATIVE=1027}`.
- `emit_sysv_to_win64_thunk` / `emit_win64_to_sysv_thunk`: Emits position-independent `x86_64` stubs mapping `(RDI,RSI,RDX,RCX,R8,R9)` ↔ `(RCX,RDX,R8,R9,[rsp+32/40],[rsp+40/48])` with 32-byte Win64 shadow space and 16-byte stack alignment; `ExecutablePage::publish` allocates `PAGE_READWRITE`, copies bytes, transitions to `PAGE_EXECUTE_READ`, and calls `FlushInstructionCache`.
- `scan_aarch64_code`: Counts `mrs xN, tpidr_el0` (`0xD53BD040`), `msr tpidr_el0, xN` (`0xD51BD040`), `svc #0` (`0xD4000001`), and writes to `x18` (reserved for Win64 ARM64 TEB).

### 3.5 `patches/` Catalog (58 Patches)

| Category | Count | Target Upstream & Purpose | Patch Files |
|---|---:|---|---|
| **Bionic Linker & Libc** | 10 | `apkenv`/Bionic meson & wrapper: keep `HOME` env, route `sigaction` via `sigchain_sigaction`, add `bionic___memchr_chk`, LP64 `readdir` per-`DIR` storage + TLS fallback, `dladdr` `si->fullpath`, `libc-elf-exports.c` + `guest-exports.map` version script, `_r_debug_ptr = &_r_debug` constructor, signal mask bounds (`32..34` reserved), atomic static `pthread_*` init, XSI `strerror_r` | `bionic-app-home`, `bionic-art-sigchain`, `bionic-checked-memchr`, `bionic-dirent-storage`, `bionic-dladdr-path`, `bionic-elf-exports`, `bionic-host-debug-init`, `bionic-signal-mask`, `bionic-static-sync-init`, `bionic-xsi-strerror-r` |
| **ART Darwin ARM64 Port** | 13 | `HOST_darwin-arm64.mk`, Mach-O underscore symbol aliases & asm fixes, 16 KiB page / `mem_map` heap adjustments, `mterp`/interpreter invoke & branch fastpaths, `libcore` Darwin sockopt/poll/process/nanotime/URL handlers, musl `elf.h`, `futex_darwin.h`, `dl_bio_darwin.cc`, `sigchain`, `NativeBridge` Darwin hook, `SIGPIPE` suppression | `art-darwin-asm`, `art-darwin-build`, `art-darwin-guest-bridge`, `art-darwin-heap`, `art-darwin-interpreter-fastpath`, `art-darwin-interpreter-invoke`, `art-darwin-libcore`, `art-darwin-nanotime`, `art-darwin-network`, `art-darwin-runtime`, `art-darwin-socket-sigpipe`, `art-darwin-support`, `art-darwin-url-handlers` |
| **ART TLS, WolfSSL & OkHttp** | 13 | ALPN API (`SSLParameters`/`SSLSocket`), WolfSSL session cache lifetime, Darwin `SIGPIPE`, EOF/stream reads/lifetime, optional client auth, verify mask, peer cert chain ordering (`WolfSSLX509StoreCtx.c` + Java legacy/reset), OkHttp IP-address hostname verifier, `$JAVA_HOME` trust store | `art-tls-alpn-api`, `art-tls-cache-lifetime`, `art-tls-darwin-sigpipe`, `art-tls-eof`, `art-tls-ip-addresses`, `art-tls-optional-client-auth`, `art-tls-peer-chain-order`, `art-tls-peer-chain-order-java-legacy`, `art-tls-peer-chain-order-java-reset`, `art-tls-stream-lifetime`, `art-tls-stream-reads`, `art-tls-verify-mask`, `art-host-trust-store` |
| **ART Resources (`libandroidfw`)** | 4 | Identifier lookup status, `AssetManager2` `^attr-private` attribute IO, `androidfw_c_api` lifetime & configuration count/size | `art-resource-identifier-status`, `art-resource-lifetime`, `art-resource-private-attribute-io`, `art-resource-size-configurations` |
| **ART Core Runtime, `dx` & XML** | 15 | Alt signal stack size (`MINSIGSTKSZ`), boot classpath resource paths, `dx` bash/method-handle lock, JNI `RegisterNatives` unload, imageless DEX / short APK path / in-memory DEX cookie, `fake_log_device.c` C compat, linkage/managed/reflection/`NativeBridge` diagnostics, `low4g` `mem_map` fallback, `KXmlParser` entity limits | `art-alt-signal-stack-ownership`, `art-boot-resource-paths`, `art-dx-host-bash`, `art-dx-method-handle-lock`, `art-host-unload`, `art-imageless-dex-load`, `art-in-memory-dex-cookie`, `art-liblog-c-compat`, `art-linkage-diagnostics`, `art-low4g-fallback`, `art-managed-diagnostics`, `art-native-bridge-load-error`, `art-reflection-diagnostics`, `art-short-apk-path`, `art-xml-entity-limits` |
| **SDL2** | 2 | Cocoa HiDPI GLES layer drawable scale & offscreen window resize support | `sdl-cocoa-gles-layer-scale`, `sdl-offscreen-resize` |
| **ANGLE** | 1 | Apple Clang GN build flags compatibility | `angle-build-apple-clang` |

*(Exact `patches/*.patch` count: `10` `bionic-*` + `45` `art-*` [13 Darwin + 13 TLS/trust + 4 resources + 15 runtime/dx/xml] + `2` `sdl-*` + `1` `angle-*` = **58**.)*

---

## 4. Platform Behavior & Known Limits

| Subsystem | Linux (`x86_64` / `aarch64`) | macOS (`darwin/arm64`) | Windows (`win32`) |
|---|---|---|---|
| **NDK Build & Audit** | All 15 libs (`build/lib*.so`), 887/887 symbols | All 15 libs (`build/macos/lib*.so`), 887/887 symbols | Partial: `shiraz-win32-host.dll`, `libaaudio.dll`, `libOpenSLES.dll`, `libvulkan.dll` via [windows.mk](../../mk/windows.mk); remaining 11 NDK `.dll` targets not built |
| **`ALooper`** | `epoll_create1` + `eventfd` | `kqueue` + `EVFILT_USER` round-robin level-triggered | `WaitForMultipleObjects` (`<= MAXIMUM_WAIT_OBJECTS - 1` handles) |
| **`ASharedMemory`** | `memfd_create` + `F_SEAL_GROW \| F_SEAL_SHRINK \| F_SEAL_FUTURE_WRITE` | Unlinked `shm_open` with base-32 size name; write removal fails explicitly with `ENOTSUP` | `CreateFileMapping` handle table (`0x4000+`); no cross-process fd seals |
| **`libsync.so`** | `SYNC_IOC_WAIT` / `SYNC_IOC_MERGE` / `SYNC_IOC_FILE_INFO` | Non-blocking pipe + background `Merger` poll thread | Manual-reset `HANDLE` event table (`0x6000+`) |
| **`FileObserver`** | `inotify_init1` | `libinotify` (`FIONREAD`); rejects `IN_ACCESS\|IN_OPEN\|IN_CLOSE_*` with `UnsupportedOperationException` | Not implemented |
| **`ipc_channel` & Spawn** | `AF_UNIX` + `SCM_CREDENTIALS` + `closefrom_np` | `LOCAL_PEERPID`/`LOCAL_PEERCRED` (fails `EPROTO` if sender exits before `LOCAL_PEERPID` read) + `POSIX_SPAWN_CLOEXEC_DEFAULT` | Length-prefixed Named Pipes `\\.\pipe\shiraz-*` + `CreateProcessW` Job Object |
| **Power & Notifications** | `systemd-logind` inhibit fd & `org.freedesktop.Notifications` D-Bus | `IOPMAssertionCreateWithName` (`PR_SET_DUMPABLE` falls back to `RLIMIT_CORE=0` only) & `notifications.mm` | `notifications.cpp` (`shiraz_win32_notifications_*`); no idle-sleep inhibit shim |
| **Guest ELF Loader** | Bionic linker (`c_bio`) + Digitalis `NativeBridge` v3 (`x86_64` host, experimental) | Self-contained `MAP_JIT` AArch64 ELF loader + `Providers` (`AdmissionDomain` experimental, `unload` not implemented) | Same-ISA `parse_elf64_image` + SysV↔Win64 thunks + `scan_aarch64_code`; full Win32 `dlopen`/personality runtime not yet wired |
| **Explicit Hardware Boundaries** | `sensors.cpp` (0 sensors, `-ENODEV`), `trace.cpp` (disabled), `ndk_camera2.cpp` (0 cameras, `CAMERA_DISCONNECTED`), `media_ndk.cpp` (`AMediaCodec` unsupported fallback), `ndk_openmaxal.cpp` (`XA_RESULT_FEATURE_UNSUPPORTED`), `ndk_binder.cpp` (in-process only, no Java binder interop), `ndk_vulkan.cpp` (`VK_ERROR_INCOMPATIBLE_DRIVER` if host ICD absent) | Same NDK boundaries + no `dex2oat` (`-Xnoimage-dex2oat`) | Same NDK boundaries + `gpu_stub.cpp` returns `false` |

---

## 5. Refactoring & Rust Migration Notes

### Coupling & Pain Points
1. **Duplicate `ANativeWindow` / `AHardwareBuffer` / `ALooper` / `ASharedMemory` definitions**: `native/win32/` re-implements `ANativeWindow` and `AHardwareBuffer` ABI structs independently from `native/native_window.cpp` and `native/hardware_buffer.cpp`, and `native/win32/looper.cpp` exposes `shiraz_win32_looper_*` rather than the standard `ALooper_*` ABI.
2. **String-substitution codegen in Digitalis**: [compile.py](../../scripts/digitalis/compile.py) and [build_nativewindow_proxy.py](../../scripts/digitalis/build_nativewindow_proxy.py) patch upstream `berberis` and `digitalis-native-bridge-support` C++ sources with regex/string replacements at build time, coupling proxy builds to exact upstream formatting.
3. **Bionic struct layout coupling**: `digitalis_guest_tls.cpp` hardcodes AOSP16 `pthread_record` offsets (`tid@+16`, `pid@+20`, `bionic_tls@+760`), while `guest_pthread_attributes.h` and `guest_resolver.h` mirror Bionic LP64 structs via `static_assert`s.
4. **Global mutable handle maps**: `resources.cpp`, `sqlite.cpp`, `notifications.cpp`, `power.cpp`, `ndk_native_activity.cpp`, and `native/win32/{shared_memory,sync_fence}.cpp` each duplicate `std::mutex` + `std::unordered_map<Handle, std::shared_ptr<T>>` registries and JNI UTF-8/UTF-16 exception helpers.

### Ideal Rust Crate Boundaries (Pure Logic vs OS Adapters)

| Proposed Crate | Pure Logic (No OS Syscalls) | Thin OS-Adapter Boundary |
|---|---|---|
| `shiraz-elf-loader` | ELF64 parser (`parse_elf` / `parse_elf64_image`), `PT_LOAD` overlap/W^X validator, `RELA` resolver, OBB v1 footer parser, Win64↔SysV & AArch64 instruction scanner/thunk emitter | `mmap`/`MAP_JIT`/`VirtualAlloc`/`VirtualProtect` + `FlushInstructionCache` trait |
| `shiraz-binder-parcel` | `AParcel` binary cursor, `AStatus`, `AIBinder_Class`, strong/weak/death-link state machine | `dup()`/`close()` fd lifecycle adapter |
| `shiraz-ndk-media-core` | `AMediaFormat` variant map, `AMediaExtractor`/`AMediaMuxer` WAV & ISO-BMFF/MP4 parsers/writers, `ndk_nnapi` CPU tensor graph executor, `AConfiguration` & `AInputEvent` models | File descriptor / `pread` reader & `AAudio`/`OpenSLES` audio sinks |
| `shiraz-ipc-wire` | 12-byte `SHZ1` frame codec, header bounds checking, `EPROTO` state machine | `sendmsg`/`recvmsg` (`SCM_RIGHTS` + `ucred`/`LOCAL_PEERPID`) or Win32 Named Pipes |
| `shiraz-os-bridge` | Shared handle table (`SlotMap`), bounded UTF-8↔Modified-UTF-8 JNI error formatter | `epoll`/`kqueue`/`WaitForMultipleObjects`, `memfd`/`shm_open`/`CreateFileMapping`, `sqlite3`, `libdbus`, `systemd-logind`/IOKit |

### Existing Test Suites Serving as Parity Oracles
- **NDK API 35 Behavioral & Symbol Gates ([ndk.mk](../../mk/ndk.mk))**: `scripts/audit_ndk_apis.py --require-complete` plus all 9 native suites (`tests/ndk_standalone.cpp`, `tests/ndk_core_app.cpp`, `tests/ndk_graphics_system.cpp`, `tests/ndk_mediandk.cpp`, `tests/ndk_aaudio.cpp`, `tests/ndk_log_icu.cpp`, `tests/ndk_midi_camera_xa.cpp`, `tests/ndk_binder_nnapi.cpp`, `tests/ndk_vulkan.cpp`).
- **Bionic Linker & Shim Smokes**: `scripts/bionic_smoke.py`, `tests/bionic_fortify.c`, `tests/bionic_environment.c`, `tests/bionic_dirent.c`, `tests/bionic_static_sync.cpp`, `tests/bionic_sigchain.cpp`, `tests/bionic_dladdr.c`, `tests/bionic_elf_exports.c`.
- **Digitalis & Guest ABI Struct Oracles**: `tests/native/guest_thread_names.cpp`, `tests/native/guest_pthread_attributes.cpp`, `tests/native/guest_resolver.cpp`, `scripts/digitalis/thread_smoke.py`, `scripts/digitalis/platform_smoke.py`.
- **Darwin Guest & OS Primitives**: `tests/test_guest_*.py` (45+ Python verification suites covering ELF, decoder, MRS/TPIDR, `AdmissionDomain`, cached self, and bindings) and `tests/darwin/*.cpp`.
- **Win32 Loader & Shims ([windows.mk](../../mk/windows.mk))**: `tests/win32/guest_elf_test.cpp` and `tests/win32/platform_test.cpp`.
