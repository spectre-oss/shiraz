# Shiraz Cross-Platform Host Architecture

Shiraz targets **100% native host OS support** across all three major desktop
platforms without virtual machines, containers, or emulators:

| Platform | Architectures | Graphics | Audio | Video Decode | OS Primitives & Isolation | Packaging | Goal Spec |
|---|---|---|---|---|---|---|---|
| **Linux** | `x86_64`, `aarch64` | SDL2 (gamepads, rumble, `requestPointerCapture()`, 48-axis `MotionEvent`) + EGL/GLES + Skia Ganesh + zero-copy GBM/DMA-BUF swapchain, `SurfaceTexture`, `AHardwareBuffer` `EGLImage` (`EGL_LINUX_DMA_BUF_EXT`) & `EGL_ANDROID_native_fence_sync` + live refresh-rate / presenter vsync `AChoreographer` pacing + Vulkan (`libvulkan.so`, `VK_KHR_android_surface` / AHB, real-ICD `PackageManager` probe) | PulseAudio / PipeWire / ALSA (OpenSL ES & AAudio via runtime `libasound`) | FFmpeg / VA-API | `epoll`, `eventfd`, `timerfd`, `memfd_create`, Unix sockets, **default-on** Landlock LSM + `PR_SET_NO_NEW_PRIVS` across CLI/desktop/daemon/AppImage (`--no-sandbox` opt-out, `--no-network`/`--no-internet` seccomp) + Flatpak bubblewrap sandbox | AppImage & Flatpak (`.flatpak`, CLI `--digitalis` & browser WASM Digitalis-capable), `.deb`, desktop `.desktop` | [framework_final_goal.md](framework_final_goal.md) |
| **macOS** | `arm64` (Apple Silicon) | SDL2 Cocoa (`GameController`/`CoreHaptics`/`ForceFeedback` gamepads, rumble, `requestPointerCapture()`, 48-axis `MotionEvent`) + ANGLE Metal (`CAMetalLayer` reporting + GLES1 gap diagnostics + guest `libGLESv1_CM.so`, 154 typed GLES2/3 exports in `libGLESv2.so`/`libGLESv3.so`) + host-backed `EGL14` & `GLES20` (`glIsEnabled`/`glGetBufferParameteriv`) + Skia Ganesh (including `RuntimeShader` AGSL `SkRuntimeEffect` shaders & `RGB_565` `Bitmap.opacityDirty` tracking) + zero-copy `IOSurface` swapchain & `EGLImage` presenter (`make macos-zero-copy-check`), `SurfaceTexture`, GPU-producer `ImageReader`, `AHardwareBuffer` `EGLImage` (`EGL_METAL_TEXTURE_ANGLE`) + same-process Mach-port IPC & `EGL_ANDROID_native_fence_sync` (`MTLSharedEvent`) + 120 Hz `CVDisplayLink` vsync pacing + headless GLES/software/Choreographer verification (`make macos-headless-check`) + pinned MoltenVK v1.4.2 (`darwin_host_has_layer` guard; GPU-backed `ANativeWindow` swapchain present/resize, Vulkan 1.1/Surface2, 370-entry guest ELF64 Vulkan table, live `Apple M2 Pro` host + guest ELF GPU triangle rendering in `macos-live-vulkan-check`, Java `PackageManager` `level=1`, and playable Godot 4.3 `Abra-Ca Bubble` splash/menu/cutscene/Level 1/pause/resize walkthrough) | CoreAudio / AudioToolbox (`AudioQueue`, `AudioConverter`, `AAudio`, `AudioTrack.MODE_STATIC` + legacy channel masks verified in `DarwinPlaybackSmoke`, `OpenSL ES` playback + `SLRecordItf` capture + `SLBassBoostItf` / `SLEnvironmentalReverbItf` / `SLEffectSendItf`, plus guest `libaaudio.so` & `libOpenSLES.so`) + synchronized `MediaPlayer` A/V `Surface` playback (`make macos-playback-api-smoke`) + live `AVSpeechSynthesizer` PCM synthesis | VideoToolbox (`VTDecompressionSession`: H.264/HEVC/VP9/AV1, MP4 `avcC`/`hvcC`/`esds` extraction) + pinned `libvpx v1.15.0` VP8 (`IOSurface` `32BGRA`) + AudioToolbox Opus + guest `libmediandk.so` | `kqueue`, `EVFILT_USER`/`TIMER`, `memfd_create` (`shm_open` + `FD_CLOEXEC`), `FUTEX_WAKE_OP` (`native/darwin/guest/process.cpp`), synthetic `/proc/{self/maps,self/exe,cpuinfo,meminfo}`, GDB/LLDB `__jit_debug_register_code`, 16 KiB RELRO boundary compat (`relro_boundary_16k=1`), readable `CLOCK_MONOTONIC_RAW`/CPU clocks, `LOCAL_PEERPID`, `posix_spawn` (`POSIX_SPAWN_CLOEXEC_DEFAULT`), Mach-O `__DATA,__interpose` host shims (`fopen`, `stat`, `lstat`, `access`, `open`) + 15/15 guest NDK providers including guest `ASharedMemory_*`/`AHardwareBuffer_*` exports (`make macos-guest-ndk-map-check`), SDK `sqlite3` (Room deadlock-safe), ART `darwin-arm64` assembly `mterp` (`patches/art-darwin-mterp.patch`, `0x10000000000` heap-ref decompression, `make macos-mterp-smoke`) + `mach_vm_remap` + `MAP_JIT` + ARM64 fault handler, 10-function `__system_property_*`, `WarmArtPool` wired in `HostSession`/`ShirazDaemon` (`406.46 ms` `2048` standby first-frame median via `scripts/benchmark_startup.py`), **default-on** Seatbelt SBPL (`--no-sandbox` opt-out, scoped Metal shader cache, `(allow device-camera)`, & `SHIRAZ_LOCAL_SOCKET_DIR` allowances) + App Sandbox entitlements, `Security.framework` TLS trust + `SecKeyCreateRandomKey` RSA keygen + `HostServerSocket`/`ApplicationTrustManager` fixes, `AndroidKeyStore` (AES/RSA/EC/HMAC across OpenJDK & ART), `CameraManager` `NativeCapture.cameraCount()` enumeration (`make macos-capture-api-smoke`), `SeekBar` style fix, and `220 PASS / 19 SKIPPED / 0 FAIL` live 239-case API probe (`0.371.0`/`7565cacc`) | Native Mach-O `shiraz-app` embedding launcher (`packaging/macos_app_run.cpp`) enforcing primordial main-thread Cocoa loop, signed/notarizable `Shiraz.app` (`scripts/build_macos_app.py --sandbox --notarize` with Developer ID `--timestamp` & `TeamIdentifier` audit), macOS Browser Base ZIP (`scripts/make_macos_browser_base.py`, `macos-browser-base-check`) & `.app` sidecar zip (`go-wasm/macos_app.go`), SwiftUI Launcher, in-tree runtime dependency audit (`make macos-runtime-deps-audit`: zero Homebrew refs) | [macos_final_goal.md](macos_final_goal.md) |
| **Windows** | `x86_64` (`AMD64`), `arm64` (`ARM64`) | SDL2 Win32 (`test-presentation.exe` & `test-gamepad.exe` CI-verified, gamepads, pointer capture, rumble) + Per-Monitor V2 DPI, ANGLE-D3D11 probe & live `HWND` D3D11 swapchain render/readback smoke (`WIN32_D3D11_WINDOW_RENDER_OK`) + DXGI shared `AHardwareBuffer` pool + `EnumDisplaySettingsW`/`DwmFlush` pacing + `libvulkan.dll` (`VK_KHR_android_surface` GPU-backed swapchain & Vulkan 1.1/Surface2, closing Graphics 7/7) | WASAPI (`IAudioClient`, `OpenSL ES`, `AAudio`) | Media Foundation (`IMFTransform` decode + `MFEnumDeviceSources` probe & `IMFSourceReader` RGBA frame capture) | `WaitForMultipleObjects`, `CreateWaitableTimerExW`, `CreateFileMappingW`, Named Pipes, Win32 sync fences, Win32 clipboard, `HostContentPicker` WinForms `OpenFileDialog` CI-verified (34/37 total, Platform services 8/8, Graphics 7/7), Job Object + Restricted Token sandbox, Win32 ART `NativeBridge` v3 (`libshiraz-win32-guest.dll`) + Guest ELF (`SysV ↔ Win64` thunks) & pinned `patches/art-win32-build.patch` + `bootstrap_windows.py` orchestrator | Portable `Shiraz\` + MSIX (`scripts/build_windows_app.py`) | [windows_final_goal.md](windows_final_goal.md) |

## Shared Cross-Platform Layers

1. **Python host utilities (`src/shiraz/`)**
   - `platform_paths.py`: OS-standard `data_home`, `cache_home`, `config_home`,
     `state_home`, `app_data_dir`, `app_cache_dir`, `shared_library_name`, and
     `executable_name` across Linux (XDG), macOS (`~/Library`), and Windows
     (`%LOCALAPPDATA%` / `%APPDATA%`).
   - `architecture.py`: maps Linux `x86_64`/`aarch64`, macOS `arm64`, and
     Windows `AMD64`/`ARM64` to Android ABIs (`x86_64`, `arm64-v8a`), plus
     `host_page_size()` and `elf_needs_copy_load()`.
   - `host_layout.py`: maps build host tags (`linux-x86`, `darwin-x86`,
     `windows-x86`).
   - `sandbox.py` & `sandbox_exec.py`: unified cross-platform `SandboxPolicy`,
     `prepare_sandbox_launch(...)`, and **default-on** OS sandboxing across
     `shiraz run`, `shiraz install-desktop`, `shiraz daemon`, and Linux AppImages
     (`--no-sandbox` opt-out, `--no-network` / `--no-internet`) applying Linux
     Landlock LSM + `PR_SET_NO_NEW_PRIVS` + seccomp-BPF network deny, macOS
     `/usr/bin/sandbox-exec` Seatbelt profiles / App Sandbox entitlements, and
     Windows Win32 Job Object limits (`CreateJobObjectW` / `AssignProcessToJobObject`).
   - `desktop_install.py`: per-APK native launcher installation via
     `shiraz install-desktop` / `shiraz uninstall-desktop` (Linux `.desktop` +
     icon, macOS `~/Applications/<Label>.app`, Windows Start Menu launcher).
2. **Java runtime & embedded WebView (`java/shiraz/runtime/`, `java/android/webkit/`)**
   - `HostOs.java`: reliable runtime detection for `linux()`, `darwin()`, and
     `windows()` under both ART (where `os.name` reports `Linux`) and standard
     host JVMs, plus `sharedLibraryName()` and `nullDevicePath()`.
   - `ExternalLauncher.java`: delegates URLs/mailto/tel to `xdg-open` (Linux),
     `/usr/bin/open` (macOS), or `rundll32.exe url.dll,FileProtocolHandler`
     (Windows).
   - `HostContentPicker.java` & `HostConnectivity.java`: native file picker and
     connectivity hooks across Linux, macOS, and Windows.
   - `Bitmap.java`, `Canvas.java`, `GpuCanvas.java`, `RuntimeShader.java`, and
     `AudioTrack.java`: `RGB_565` `opacityDirty` tracking eliminating per-draw
     full-bitmap opacity scans, Skia Ganesh GPU `RuntimeShader`
     (`SkRuntimeEffect` float/int/color uniforms in `NativeGpu.runtimeShader`),
     and `AudioTrack.MODE_STATIC` + legacy mono/stereo channel masks.
   - `ShirazWebDom.java`, `ShirazJsEngine.java`, and `WebView.java`: pure-Java
     HTML5 DOM parser, CSS selector matcher, interactive `contentEditable` /
     `<textarea>` / `<input>` editing bridged to `EditText`, `Selection`/`Range`
     & `document.execCommand`, `MutationObserver`, `Handler`-backed timers
     (`setTimeout`/`requestAnimationFrame`/`queueMicrotask`), `localStorage` /
     `sessionStorage`, step-budgeted JavaScript evaluator, `@JavascriptInterface`
     reflection bridge (blocking unannotated methods), `postWebMessage`,
     `findAllAsync`, and multi-entry back/forward history.
3. **Native C/C++ platform split (`include/shiraz/`, `native/`, `mk/`)**
   - Linux stays the clean baseline; `scripts/darwin_linux_guard.py` guarantees
     shared C/C++ files compile identically on Linux.
   - `native/vulkan_bridge.cpp`: `VK_KHR_android_surface` ANativeWindow
     swapchain bridge, acquire/present loop, and `AHardwareBuffer` memory
     binding.
   - `native/sandbox_linux.cpp` (`include/shiraz/sandbox.hpp`): raw Linux
     Landlock LSM syscalls + `PR_SET_NO_NEW_PRIVS` with explicit `-ENOSYS`
     fallback on non-Linux hosts.
   - macOS host modules live in `native/darwin/` (`mk/darwin.mk`), including
     ProMotion/CoreGraphics display pacing (`display_pacing.mm`), zero-copy
     `IOSurface`→`MTLTexture` readback, `Security.framework` trust anchors, and
     `AVFoundation` speech voices.
   - Windows host modules live in `native/win32/` (`mk/windows.mk`), including
     DXGI shared buffers, Win32 sync fences, `DwmFlush` choreographer,
     `CreateProcessW` spawn, `IFileOpenDialog`/WinHTTP/CryptoAPI/SAPI services,
     and Job Object + Restricted Token sandboxing.
4. **Cross-Platform CI (`.github/workflows/`)**
   - `quality.yml`: Linux lint, C++ static analysis, Go/WASM, Python tests, web checks.
   - `macos.yml`: Apple Silicon (`macos-15`) native libraries, `MAP_JIT`
     verification, `macos-platform-extras-check`, `.app` bundle builder, Python tests.
   - `cross-platform.yml`: 3-OS matrix (`ubuntu-24.04`, `macos-15`,
     `windows-latest`) running cross-platform Python, Java, sandbox, packaging,
     and native host tests on every push and PR.
