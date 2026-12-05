# Native Graphics, Presentation, Text & Media Specification

Reference specification for Shiraz C/C++/Objective-C++ presentation, 2D/3D rendering, surface queues, text shaping, imaging, audio, video, speech, and camera subsystems in Shiraz `0.363.2` ([`VERSION`](../../VERSION)). Scope covers [`native/`](../../native), platform adapters under [`native/darwin/`](../../native/darwin), [`native/linux/`](../../native/linux), and [`native/win32/`](../../native/win32), headers in [`include/shiraz/`](../../include/shiraz), and build rules in [`Makefile`](../../Makefile), [`mk/ndk.mk`](../../mk/ndk.mk), [`mk/darwin.mk`](../../mk/darwin.mk), and [`mk/windows.mk`](../../mk/windows.mk).

---

## 1. Scope & Architecture

Shiraz bridges Android Java UI/media classes (`Canvas`, `Surface`, `GLSurfaceView`, `AudioTrack`, `SoundPool`, `MediaCodec`, `TextToSpeech`) and native NDK ABIs (`libandroid.so`, `libEGL.so.1`, `libGLESv2.so`, `libvulkan.so`, `libaaudio.so`, `libOpenSLES.so.1`, `libmediandk.so`, `libjnigraphics.so`) to host windowing, GPU, font, and multimedia APIs on Linux, macOS, and Windows.

- **Two presentation pipelines**: Skia Ganesh (`libshiraz-gpu.so`) renders vector/Canvas primitives directly into an FBO or zero-copy DMA-BUF/IOSurface backing on the UI thread, whereas the CPU path composes `ARGB8888` buffers (`Bitmap`, `Path`, `Image`) uploaded to SDL2 streaming textures or wrapped in `ANativeWindow`.
- **Two surface modes**: Zero-copy swapchains pass GPU handles (`GBM`/`DMA-BUF` on Linux, `IOSurface`/`MTLTexture` via `ANGLE` Metal on macOS) across a 4-slot queue (`include/shiraz/window_queue_common.hpp`); fallback mode reads back FBOs (`glReadPixels`) or CPU-locks `ANativeWindow` staging buffers.
- **Standalone media vs NDK C API stubs**: Java media uses dedicated JNI libraries (`libshiraz-audio.so`, `libshiraz-playback.so`, `libshiraz-capture.so`, optional `libshiraz-video.so`), while NDK `libmediandk.so` implements `AMediaFormat`/`AMediaExtractor`/`AMediaMuxer` in full but intentionally stubs `AMediaCodec` and `AMediaDrm`/`AMediaCrypto`; `libcamera2ndk.so` enumerates zero host cameras on NDK C calls even when `libshiraz-capture.so` accesses V4L2/AVFoundation cameras for Java callers.

```mermaid
flowchart LR
    JavaUI["Java UI / GLSurfaceView / Media"] --> JNILayer["libshiraz-jni / libandroid / gles*_jni"]
    GuestNDK["Android ELF NDK Callers"] --> NDKShims["libEGL_shim / libvulkan / libaaudio / libOpenSLES / libmediandk"]

    JNILayer --> CanvasSwitch{"Canvas & Renderer"}
    CanvasSwitch -->|"SHIRAZ_CANVAS=gpu (Skia Ganesh)"| GPU["libshiraz-gpu (Skia GL)"]
    CanvasSwitch -->|"SHIRAZ_CANVAS=software (CPU)"| SW["libshiraz-bitmap + libshiraz-path (Cairo) + libshiraz-text (FT/HB/ICU)"]

    NDKShims -->|"EGL/GLES"| EGLShim["libEGL_shim (Mesa Surfaceless / ANGLE Metal)"]
    NDKShims -->|"Vulkan ICD"| VkBridge["libvulkan (VkSwapchain -> CPU AHB -> ANativeWindow)"]

    GPU --> WinQ["ANativeWindow 4-Slot Queue + SharedFrame"]
    SW --> WinQ
    EGLShim -->|"Zero-copy DMA-BUF / IOSurface or glReadPixels"| WinQ
    VkBridge --> WinQ

    WinQ --> Pres["presentation.cpp (SDL2 Window / GL / Metal / D3D11 / FrameExport)"]

    JNILayer --> AudioOut["libshiraz-audio / playback / capture / speech"]
    NDKShims --> NativeAudio["AAudio / OpenSLES -> ALSA | AudioQueue | WASAPI"]
```

---

## 2. File & Module Inventory

### 2.1 Shared Libraries Built per Platform

| Output Binary / Soname | Build Rule Source | Core Sources | Host Dependencies & Scope |
| :--- | :--- | :--- | :--- |
| `libshiraz-host.so` | [`Makefile`](../../Makefile) | `gles_version.cpp` + IPC/host runtime | EGL/GLES version probe + process host |
| `libshiraz-jni.so` | [`Makefile`](../../Makefile), [`mk/darwin.mk`](../../mk/darwin.mk) | `jni_surface.cpp`, `presentation.cpp`, `linux/osk_dbus.inc` | SDL2 + `libandroid` + `libshiraz-gpu` + GL/Metal |
| `shiraz-preview` | [`Makefile`](../../Makefile) | `main.cpp`, `presentation.cpp` | Standalone SDL2 test viewer (`SHIRAZ_TEST_LIVE_INPUT`) |
| `libshiraz-gpu.so` | [`Makefile`](../../Makefile), [`mk/darwin.mk`](../../mk/darwin.mk) | `gpu.cpp`, `ripple_gpu.inc`, `{linux/gpu_dmabuf,darwin/gpu_iosurface}.inc` | `.deps/skia` (`libskia.a`, `libpathkit.a`), `-DSK_GANESH` |
| `libshiraz-text.so` | [`Makefile`](../../Makefile), [`mk/darwin.mk`](../../mk/darwin.mk) | `text.cpp` | FreeType, HarfBuzz, Fontconfig, ICU (`uc`, `i18n`) |
| `libshiraz-path.so` | [`Makefile`](../../Makefile), [`mk/darwin.mk`](../../mk/darwin.mk) | `path.cpp`, `ripple.cpp` | Cairo + `color_filter.hpp` |
| `libshiraz-bitmap.so` | [`Makefile`](../../Makefile), [`mk/darwin.mk`](../../mk/darwin.mk) | `bitmap.cpp` | Software `Bitmap`, box blur, bilinear effects |
| `libshiraz-image.so` | [`Makefile`](../../Makefile), [`mk/darwin.mk`](../../mk/darwin.mk) | `image.cpp` | `libpng`, `zlib`, `libwebp`, `libjpeg` |
| `libjnigraphics.so` | [`Makefile`](../../Makefile), [`mk/darwin.mk`](../../mk/darwin.mk) | `android_bitmap.cpp` | NDK `AndroidBitmap_*` C ABI + `libpng`/`libwebp`/`libjpeg` |
| `libandroid.so` (`.so.0`, `libnativewindow.so`) | [`Makefile`](../../Makefile), [`mk/darwin.mk`](../../mk/darwin.mk) | `native_window.cpp`, `shared_frame.cpp`, `from_surface.cpp`, `surface_texture.cpp`, `hardware_buffer.cpp`, `sync_fence.cpp`, `image_reader.cpp`, `media_crypto.cpp`, `media_ndk.cpp`, `system_fonts.cpp`, `choreographer.cpp`, `ndk_surface_control.cpp`, `ndk_imagedecoder.cpp`, `darwin/{display_pacing.mm,shared_event.mm}` | Core NDK runtime; GBM/drm on Linux, IOSurface/Metal/CoreText on macOS |
| `libEGL_shim.so` (`libEGL.so.1`, `libEGL_shiraz.so.1`) | [`Makefile`](../../Makefile), [`mk/darwin.mk`](../../mk/darwin.mk) | `egl_shim.cpp`, `{linux/egl_shim_dmabuf,darwin/egl_shim_iosurface}.inc`, `darwin/{egl_shim_contexts,egl_shim_gles1}.inc` | Offscreen Mesa GLES or ANGLE Metal (`libEGL.dylib`) |
| `libshiraz-gles1.so`, `libshiraz-gles2.so` | [`Makefile`](../../Makefile), [`mk/darwin.mk`](../../mk/darwin.mk) | `gles1_jni.cpp`, `gles2_jni.cpp`, macOS `darwin/gles_readback.cpp` | JNI GLES 1.1/2.0/3.x bindings |
| `libvulkan.so` / `libvulkan.dll` | [`mk/ndk.mk`](../../mk/ndk.mk), [`mk/windows.mk`](../../mk/windows.mk) | `ndk_vulkan.cpp` | `dlopen`/`LoadLibrary` host Vulkan + CPU `ANativeWindow` swapchain |
| `libsync.so`, `libmediandk.so`, `libamidi.so`, `libOpenMAXAL.so`, `libcamera2ndk.so` | [`mk/ndk.mk`](../../mk/ndk.mk) | `sync_fence.cpp`, `ndk_media_container.cpp`, `media_ndk.cpp`, `media_crypto.cpp`, `ndk_amidi.cpp`, `ndk_openmaxal.cpp`, `ndk_camera2.cpp` | Pinned NDK shared libraries for ELF compatibility |
| `libaaudio.so` / `.dll`, `libOpenSLES.so.1` / `.dll` | [`Makefile`](../../Makefile), [`mk/ndk.mk`](../../mk/ndk.mk), [`mk/windows.mk`](../../mk/windows.mk) | `ndk_aaudio.cpp`, `opensles.cpp`, `win32/audio_output.cpp` | ALSA (`dlopen` `libasound.so.2`) / `AudioQueue` / Win32 WASAPI |
| `libshiraz-audio.so` | [`Makefile`](../../Makefile), [`mk/darwin.mk`](../../mk/darwin.mk) | `audio.cpp`, `audio_jni.cpp`, (`audio_output.cpp` Linux / `darwin/{audio_decode,audio_output}.cpp` + `stb_vorbis` macOS) | `SoundPool` 64-stream float mixer (`libsndfile`+ALSA vs CoreAudio) |
| `libshiraz-playback.so` | [`Makefile`](../../Makefile), [`mk/darwin.mk`](../../mk/darwin.mk) | `playback.cpp` (Linux) / `darwin/playback.cpp` (macOS) | `AudioTrack` & AAC/file decoding (`libfaad`+ALSA vs AudioToolbox) |
| `libshiraz-capture.so` | [`Makefile`](../../Makefile), [`mk/darwin.mk`](../../mk/darwin.mk) | `capture.cpp` (Linux) / `darwin/capture.mm` (macOS) | Mic/camera/AAC encode (`vo-aacenc`, ALSA+V4L2+JPEG vs AVFoundation) |
| `libshiraz-video.so` (`system-video`) | [`Makefile`](../../Makefile), [`mk/darwin.mk`](../../mk/darwin.mk) | `video_codec.cpp` + `opus_codec.cpp` / `darwin/{video_codec,opus_codec}.cpp` | GStreamer 1.0 + `libopus.so.0` (Linux optional) / VideoToolbox + AudioToolbox Opus |
| `libshiraz-speech.so` | [`Makefile`](../../Makefile) | `speech.cpp`, `speech_output.cpp` | `espeak-ng` + ALSA (Linux) or AudioQueue (macOS; speech output unit) |
| `libshiraz-android-fonts.so` | [`Makefile`](../../Makefile) | `android_font_files.c` | `LD_PRELOAD` `fopen`/`fopen64` redirect for `/system/fonts/*` |
| `shiraz-win32-host.dll` | [`mk/windows.mk`](../../mk/windows.mk) | `win32/{d3d11_probe,native_window,hardware_buffer,sync_fence,choreographer,audio_output,system_fonts,video_codec}.cpp` + host | Aggregated Win32 platform DLL (`d3d11`, `dxgi`, `dwrite`, `mfplat`) |

> [!NOTE]
> `vulkan_bridge.cpp` is not present in the repository; the Vulkan loader and WSI bridge live solely in [`native/ndk_vulkan.cpp`](../../native/ndk_vulkan.cpp). On macOS, Mach-O dynamic libraries intentionally keep `.so` filenames alongside symlinks in `build/macos/jvm-native/*.dylib` so both JVM `System.loadLibrary` and Linux-aligned loaders find them.

### 2.2 Complete Source & Header Inventory

| Relative Path | Role | Key Entrypoints / Symbols |
| :--- | :--- | :--- |
| [`native/presentation.cpp`](../../native/presentation.cpp) | SDL2 host window, HiDPI, live resize, renderer selection, frame loop | `shiraz_present`, `Presentation` |
| [`native/main.cpp`](../../native/main.cpp) | Headless/interactive `shiraz-preview` demo runner | `main` |
| [`native/jni_surface.cpp`](../../native/jni_surface.cpp) | JNI `NativeSurface` lifecycle, input dispatch, GL/Canvas hooks | `Java_shiraz_runtime_NativeSurface_*` |
| [`native/gpu.cpp`](../../native/gpu.cpp) | Skia Ganesh `GrDirectContext` engine & Canvas JNI implementation | `gpu_initialize`, `gpu_present`, `NativeGpu_*` |
| [`native/ripple_gpu.inc`](../../native/ripple_gpu.inc) | SkSL shader for Material radial ripple (`Canvas` GPU mode) | `rippleShaderEffect` |
| [`native/ripple.cpp`](../../native/ripple.cpp) | CPU radial ripple fallback matching SkSL shader | `Java_shiraz_runtime_NativeRipple_*` |
| [`native/bitmap.cpp`](../../native/bitmap.cpp) | Software pixel buffer ops, blur, 4x4 coverage rect, bilinear FX | `drawEffects`, `shadow`, `fillRect`, `applyClip`, `outlineShadow` |
| [`native/path.cpp`](../../native/path.cpp) | Cairo 2D path builder, dash, measure, matrix/color shaders | `NativePath_*`, `color_filter.hpp` integration |
| [`native/image.cpp`](../../native/image.cpp) | Bounded PNG/JPEG/WebP encode & decode with chunk validation | `NativeImage_*` |
| [`native/android_bitmap.cpp`](../../native/android_bitmap.cpp) | NDK `libjnigraphics.so` pixel locking & compression | `AndroidBitmap_getInfo`, `AndroidBitmap_lockPixels`, `AndroidBitmap_compress` |
| [`native/text.cpp`](../../native/text.cpp) | ICU BiDi, HarfBuzz shaping, FreeType rasterization, Fontconfig | `NativeText_*`, `Font`, LRU (16 faces) |
| [`native/system_fonts.cpp`](../../native/system_fonts.cpp) | NDK `ASystemFontIterator` / `AFont` over Fontconfig or CoreText/sfnt | `ASystemFontIterator_open`, `AFont_getFontFilePath` |
| [`native/android_font_files.c`](../../native/android_font_files.c) | ART host `fopen`/`fopen64` hook serving bundled Android fonts | `fopen`, `fopen64` (`SHIRAZ_ANDROID_FONT_DIR`) |
| [`native/shared_frame.cpp`](../../native/shared_frame.cpp) | Cross-process sealed `memfd` / POSIX `shm_open` pixel buffer | `shiraz_shared_frame_create`, `shiraz_shared_frame_open` |
| [`native/native_window.cpp`](../../native/native_window.cpp) | `ANativeWindow` C API, 4-slot queue, ARGB staging & hooks | `ANativeWindow_*`, `shiraz_window_*`, `shiraz_from_surface` |
| [`native/linux/window_queue.inc`](../../native/linux/window_queue.inc) | Linux zero-copy window slots (`AHardwareBuffer` + `sync_file` fences) | `shiraz_window_queue_*` |
| [`native/darwin/window_queue.inc`](../../native/darwin/window_queue.inc) | macOS zero-copy window slots (`IOSurfaceRef` + `MTLSharedEvent`) | `shiraz_window_queue_*` |
| [`native/egl_shim.cpp`](../../native/egl_shim.cpp) | `libEGL` interception: Pbuffers, `ANativeWindow`, FBOs, swap/readback | `eglGetProcAddress`, `eglSwapBuffers`, `glBindFramebuffer` |
| [`native/linux/egl_shim_dmabuf.inc`](../../native/linux/egl_shim_dmabuf.inc) | Linux DMA-BUF `EGLImageKHR` & `EGL_ANDROID_native_fence_sync` swap | `linuxZeroCopySwap`, `shiraz_zero_copy_mode` |
| [`native/linux/gpu_dmabuf.inc`](../../native/linux/gpu_dmabuf.inc) | Skia GL import/export of Linux DMA-BUF `EGLImage` window slots | `gpuWindowQueueSwap` |
| [`native/darwin/egl_shim_iosurface.inc`](../../native/darwin/egl_shim_iosurface.inc) | ANGLE Metal `EGL_ANGLE_metal_texture_client_buffer` zero-copy swap | `darwinZeroCopySwap`, `darwinZeroCopyForgetContext` |
| [`native/darwin/gpu_iosurface.inc`](../../native/darwin/gpu_iosurface.inc) | Skia GL `MTLTexture` + `MTLSharedEvent` window slot integration | `gpuWindowQueueSwap` |
| [`native/darwin/egl_shim_contexts.inc`](../../native/darwin/egl_shim_contexts.inc) | Evicts destroyed `EGLContext` entries from per-window FBO map | `darwinForgetContext` |
| [`native/darwin/egl_shim_gles1.inc`](../../native/darwin/egl_shim_gles1.inc) | Rewrites GLES2 framebuffer calls to `*_OES` when GLES 1 is current | `darwinGenRenderbuffers`, `darwinOesBindFramebuffer` |
| [`native/darwin/gles_readback.cpp`](../../native/darwin/gles_readback.cpp) | Forces `glFinish()` + optional `EGL_SYNC_FENCE` before `glReadPixels` | `glReadPixels` |
| [`native/hardware_buffer.cpp`](../../native/hardware_buffer.cpp) | `AHardwareBuffer` over GBM `/dev/dri/renderD*` or `IOSurfaceRef` | `AHardwareBuffer_allocate`, `_sendHandleToUnixSocket`, `_export` |
| [`native/ndk_vulkan.cpp`](../../native/ndk_vulkan.cpp) | Vulkan host loader wrapper + `VK_KHR_android_surface` swapchain | `vkGetInstanceProcAddr`, `vkCreateAndroidSurfaceKHR` |
| [`native/surface_texture.cpp`](../../native/surface_texture.cpp) | `ASurfaceTexture` bridge updating OES external/2D GL textures | `ASurfaceTexture_updateTexImage`, `shiraz_surface_texture_*` |
| [`native/image_reader.cpp`](../../native/image_reader.cpp) | `AImageReader` / `AImage` NDK image queue backed by `AHardwareBuffer` | `AImageReader_new`, `AImageReader_acquireNextImage` |
| [`native/from_surface.cpp`](../../native/from_surface.cpp) | JNI `Surface` ↔ `ANativeWindow*` pointer resolution | `ANativeWindow_fromSurface`, `ANativeWindow_toSurface` |
| [`native/ndk_surface_control.cpp`](../../native/ndk_surface_control.cpp) | `ASurfaceControl` & `ASurfaceTransaction` deferred crop/alpha commits | `ASurfaceControl_createFromWindow`, `ASurfaceTransaction_apply` |
| [`native/gles1_jni.cpp`](../../native/gles1_jni.cpp), [`native/gles2_jni.cpp`](../../native/gles2_jni.cpp), [`native/gles_version.cpp`](../../native/gles_version.cpp) | JNI OpenGL ES 1.1 / 2.0 / 3.x wrappers & runtime ES capability query | `Java_android_opengl_GLES*`, `shiraz_gles_version` |
| [`native/choreographer.cpp`](../../native/choreographer.cpp) | `AChoreographer` ALooper timerfd/poll frame callbacks + host VSync hook | `AChoreographer_postFrameCallback64`, `shiraz_choreographer_note_vsync` |
| [`native/sync_fence.cpp`](../../native/sync_fence.cpp) | NDK `libsync.so` + `shiraz_sync_*` (`SYNC_IOC_MERGE`, macOS/Win32 bridges) | `sync_wait`, `sync_merge`, `shiraz_sync_create` |
| [`native/ndk_aaudio.cpp`](../../native/ndk_aaudio.cpp) | NDK `AAudioStreamBuilder` & ring-buffered audio I/O | `AAudioStreamBuilder_openStream`, `AAudioStream_write`/`read` |
| [`native/opensles.cpp`](../../native/opensles.cpp) | OpenSL ES 1.0.1 COM engine, OutputMix, AndroidSimpleBufferQueue | `slCreateEngine`, `shiraz_opensl_*` |
| [`native/audio.cpp`](../../native/audio.cpp), [`native/audio_output.cpp`](../../native/audio_output.cpp), [`native/audio_jni.cpp`](../../native/audio_jni.cpp) | `SoundPool` `Mixer` (linear resampler, stereo pan, priority steal) + ALSA | `Mixer::render`, `Pool::play`, `Java_shiraz_runtime_NativeAudio_*` |
| [`native/darwin/audio_decode.cpp`](../../native/darwin/audio_decode.cpp), [`native/darwin/audio_output.cpp`](../../native/darwin/audio_output.cpp) | macOS `SoundPool` Ogg (`stb_vorbis` 16 MiB arena) & `AudioQueue` | `shiraz::audio::darwinDecode`, `Pool::openDevice` |
| [`native/playback.cpp`](../../native/playback.cpp), [`native/darwin/playback.cpp`](../../native/darwin/playback.cpp) | Streaming PCM playback + FAAD2/libsndfile vs `AudioToolbox` AAC decode | `Java_shiraz_runtime_NativePlayback_*` |
| [`native/capture.cpp`](../../native/capture.cpp), [`native/darwin/capture.mm`](../../native/darwin/capture.mm) | ALSA+V4L2+libjpeg vs `AVFoundation` capture + `vo-aacenc` AAC encode | `Java_shiraz_runtime_NativeCapture_*` |
| [`native/video_codec.cpp`](../../native/video_codec.cpp), [`native/opus_codec.cpp`](../../native/opus_codec.cpp) | Linux GStreamer (`appsrc ! decodebin ! videoconvert ! appsink`) + `libopus.so.0` | `Java_shiraz_runtime_NativeVideo_*` |
| [`native/darwin/video_codec.cpp`](../../native/darwin/video_codec.cpp), [`native/darwin/opus_codec.cpp`](../../native/darwin/opus_codec.cpp) | macOS VideoToolbox (`H.264/HEVC/VP9/AV1`) + AudioToolbox Opus | `Java_shiraz_runtime_NativeVideo_*`, `shiraz_opus_available` |
| [`native/ndk_media_container.cpp`](../../native/ndk_media_container.cpp) | Pure C++ WAV + ISO BMFF MP4 `AMediaExtractor` / `AMediaMuxer` (`'shrz'`) | `AMediaExtractor_*`, `AMediaMuxer_*`, `AMediaDataSource_*` |
| [`native/media_ndk.cpp`](../../native/media_ndk.cpp), [`native/media_crypto.cpp`](../../native/media_crypto.cpp) | Real `AMediaFormat` + `AMediaCodecCryptoInfo`; `AMediaCodec`/`AMediaDrm` stubs | `AMediaFormat_*`, `AMediaCodec_*` (`-10004`), `AMediaDrm_*` (`-10003`) |
| [`native/ndk_amidi.cpp`](../../native/ndk_amidi.cpp), [`native/ndk_openmaxal.cpp`](../../native/ndk_openmaxal.cpp), [`native/ndk_camera2.cpp`](../../native/ndk_camera2.cpp) | Virtual loopback MIDI queues; Engine-only OpenMAX AL; Camera2 metadata store | `AMidiDevice_*`, `xaCreateEngine`, `ACameraManager_*` |
| [`native/ndk_imagedecoder.cpp`](../../native/ndk_imagedecoder.cpp) | NDK `AImageDecoder` over `libpng`/`libjpeg`/`libwebp` | `AImageDecoder_createFromBuffer`, `AImageDecoder_decodeImage` |
| [`native/speech.cpp`](../../native/speech.cpp), [`native/speech_output.cpp`](../../native/speech_output.cpp) | `espeak-ng` synchronous TTS synthesis + ALSA/`AudioQueue` playback | `Java_shiraz_runtime_NativeSpeech_*` |
| [`native/linux/osk_dbus.inc`](../../native/linux/osk_dbus.inc) | `dlopen("libdbus-1.so.3")` OSK visibility D-Bus client | `org.spectreos.OSK0` / `sm.puri.OSK0` (`SetVisible`) |
| [`native/darwin/display_pacing.mm`](../../native/darwin/display_pacing.mm), [`native/darwin/metal_probe.mm`](../../native/darwin/metal_probe.mm), [`native/darwin/shared_event.mm`](../../native/darwin/shared_event.mm) | CoreGraphics/CVDisplayLink pacing, App Nap guard, IOSurface/Metal helpers | `darwin_display_refresh_hz`, `shiraz_mtl_slot_create`, `shiraz_event_*` |
| [`native/win32/`](../../native/win32) (`audio_output.cpp`, `choreographer.cpp`, `d3d11_probe.cpp`, `gpu_stub.cpp`, `hardware_buffer.cpp`, `native_window.cpp`, `sync_fence.cpp`, `system_fonts.cpp`, `video_codec.cpp`) | Windows OS adapters (WASAPI, `DwmFlush`/waitable timers, DXGI/Per-Monitor V2 DPI, Software GPU stub, `ID3D11Texture2D` `AHB`, CPU `ANativeWindow`, `CreateEventW` fences, DirectWrite font enumeration, `MFTEnumEx` decoder probe) | `shiraz_win32_*`, `win32_*`, `AHardwareBuffer_*`, `ANativeWindow_*` |
| [`include/shiraz/`](../../include/shiraz) | Public internal headers (`presentation.hpp`, `gpu.hpp`, `compositor.hpp`, `window_queue_common.hpp`, `native_window.h`, `hardware_buffer.h`, `shared_frame.hpp`, `frame_export.hpp`, `display_geometry.hpp`, `vsync_phase.hpp`, `audio*.hpp`, `color_filter.hpp`, `pointer.hpp`, `sdl_keyboard.hpp`, `live_input.hpp`, `presentation_input.hpp`, `window_aspect.hpp`, `window_frames.hpp`, `window_snapshot.hpp`, `{linux,darwin}/window_queue.h`, `darwin/*.hpp`, `win32/d3d11_probe.hpp`, `ndk/*.h`) | Shared wire constants, slot state machine, coordinate math, NDK decls |

---

## 3. Detailed Specifications

### 3.1 Zero-Copy Swapchain Queue & Buffer Transports

Window dimensions are bounded across `native_window.cpp`, `shared_frame.cpp`, and `frame_export.hpp` to `1 <= width, height <= 8192` and `width * height <= 16,777,216` pixels (`64 MiB` at 4 Bpp).

1. **4-Slot Queue State Machine** ([`include/shiraz/window_queue_common.hpp`](../../include/shiraz/window_queue_common.hpp)):
   - `SHIRAZ_WINDOW_MAX_SLOTS = 4`; states: `SLOT_FREE (0) -> SLOT_DEQUEUED (1) -> SLOT_QUEUED (2) -> SLOT_ACQUIRED (3) -> SLOT_FREE`.
   - **Mailbox drop policy**: queuing a completed slot transitions any older `SLOT_QUEUED` slot back to `SLOT_FREE` (or releases its generation) so presenters always consume the latest frame without unbounded latency.
   - **Invariant C1 (release on supersede / teardown / resize)**: generation counters increment on `shiraz_window_queue_reset`; producers/consumers holding stale generation tokens cannot commit into resized slots.

2. **Linux Zero-Copy Path** (`native/linux/window_queue.inc`, `egl_shim_dmabuf.inc`, `gpu_dmabuf.inc`, `hardware_buffer.cpp`):
   - `AHardwareBuffer` probes `/dev/dri/renderD128` through `renderD191` (`libdrm`/`libgbm`) and allocates linear scanout-compatible BOs (`GBM_BO_USE_RENDERING | GBM_BO_USE_LINEAR`, modifier `0`) in `GBM_FORMAT_ABGR8888`, `GBM_FORMAT_XBGR8888`, or `GBM_FORMAT_RGB565`.
   - BOs export prime fds via `gbm_bo_get_fd()` and import into Mesa surfaceless EGL (`EGL_PLATFORM_SURFACELESS_MESA`) using `EGL_LINUX_DMA_BUF_EXT` (`EGL_EXT_image_dma_buf_import`).
   - GPU↔host synchronization uses Linux `sync_file` fds (`EGL_ANDROID_native_fence_sync` / `EGL_KHR_wait_sync`), skipping dup of already-signaled fences via `poll(..., 0)` and falling back to CPU `poll(..., 1000)` when fence extensions are absent.
   - Cross-process `AHardwareBuffer` IPC (`AHardwareBuffer_sendHandleToUnixSocket` / `_recvHandleFromUnixSocket`) sends a `Wire` struct (`magic = 0x53484231`, `pitch`, `AHardwareBuffer_Desc`) plus the prime fd via `SCM_RIGHTS`.

3. **macOS Zero-Copy Path** (`native/darwin/window_queue.inc`, `egl_shim_iosurface.inc`, `gpu_iosurface.inc`, `shared_event.mm`):
   - Each slot pairs an `IOSurfaceRef` (`kIOSurfacePixelFormat = 'RGBA'` for RGBA/X888 or `'L565'`, row-aligned via `IOSurfaceAlignProperty`) with a shared-storage `MTLTexture` (`MTLPixelFormatRGBA8Unorm` / `B5G6R5Unorm`).
   - Imported into ANGLE Metal (`SHIRAZ_EGL_LIBRARY`) as `EGL_METAL_TEXTURE_ANGLE` (`EGL_ANGLE_metal_texture_client_buffer`). Single-ANGLE-instance identity is enforced via `shiraz_egl_library_path()` (only an exact absolute `SHIRAZ_EGL_LIBRARY` path or preloaded matching handle is permitted).
   - Synchronized using two `MTLSharedEvent` objects per window (`SHIRAZ_EVENT_FRAME = 0`, `SHIRAZ_EVENT_RELEASE = 1`) through `EGL_ANGLE_metal_shared_event_sync`, bridged to pipe-backed fds (`shiraz_mtl_event_to_fence_fd`) for NDK fence callers.
   - `egl_shim_contexts.inc` deletes per-window FBO table entries on `eglDestroyContext` to prevent context ID reuse collisions in ANGLE `chromium/8127`. `egl_shim_gles1.inc` rewrites framebuffer/renderbuffer calls to `GL_OES_framebuffer_object` (`glBindFramebufferOES`, etc.) whenever `GL_VERSION` starts with `OpenGL ES 1.` or `OpenGL ES-CM 1.`. `gles_readback.cpp` inserts `glFinish()` and (when `shiraz_zero_copy_mode() != 0`) an `EGL_SYNC_FENCE` client wait before `glReadPixels()` in `libshiraz-gles{1,2}.so`.

4. **SharedFrame & Embedded Frame Export SHM Wire Formats**:
   - **`SharedFrame` (`shared_frame.cpp`)**: Magic `0x53485a4652414d31` (`"SHZFRAM1"`), `version = 1`. On Linux: `memfd_create("shiraz-window", MFD_CLOEXEC | MFD_ALLOW_SEALING)` sealed with `F_SEAL_SHRINK | F_SEAL_GROW | F_SEAL_SEAL`, 4096-byte header, cross-process `pthread_mutex_t` (`PTHREAD_PROCESS_SHARED` + `PTHREAD_MUTEX_ROBUST` handling `EOWNERDEAD`). On macOS: `shm_open` followed immediately by `shm_unlink` (fd-only lifetime), 16 KiB header offset (page alignment), atomic PID lock + Darwin `os_sync_wait_on_address_with_timeout`.
   - **`FrameExport` (`include/shiraz/frame_export.hpp`, opt-in via `SHIRAZ_EMBED_FRAME`)**: Used on macOS/POSIX embedding launchers. File must be regular, owner-only (`mode & 077 == 0`, `st_uid == geteuid()`, `st_nlink == 1`), `flock(LOCK_EX | LOCK_NB)` guarded. Header (4 KiB little-endian): `[0] magic = 0x465a4853 ("SHZF")`, `[4] version = 1`, `[8] revision (u64)`, `[16] width (u32)`, `[20] height (u32)`, `[24] stride (u32)`, `[28] flags (bit 0 = detached)`, `[32] pid (u32)`; followed by `ARGB8888` rows.

5. **Swap & Zero-Copy Environment Variables**:
   - `SHIRAZ_EGL_ZERO_COPY`: `0` (force FBO `glReadPixels` CPU post via `shiraz_window_post_argb_sized`, returning `-EAGAIN` on superseded host resize), `1` (default auto), `2` or `require` (abort immediately via `shiraz_zero_copy_fatal` on fallback).
   - `SHIRAZ_TRACE_ZERO_COPY=1`: logs slot transitions, app `glReadPixels` byte counters (`SHIRAZ_ZC_APP_READ`), and zero-copy fallback reasons to `stderr`.
   - `SHIRAZ_EGL_LIBRARY`: absolute path to host ANGLE `libEGL` (macOS/Windows); macOS rejects non-absolute paths.

---

### 3.2 Skia Ganesh vs Software 2D Canvas (`gpu.cpp`, `bitmap.cpp`, `path.cpp`, `image.cpp`)

- **Pipeline selection (`SHIRAZ_CANVAS`)**: `auto` (use Skia Ganesh if `gpu_initialize` succeeds and renderer is not software), `gpu` (require Ganesh), `software` (force `Bitmap`/`Path` CPU paths).
- **Skia Ganesh budgets (`gpu.cpp`)**: One thread-local `Engine` wrapping SDL's OpenGL/ANGLE context via `GrGLMakeAssembledInterface(SDL_GL_GetProcAddress)`. Limits: `128 MiB` Skia resource cache, `256 MiB` / `4096` active offscreen surface budget (evicts only non-written, non-displayed targets), and `1024` / `8 MiB` path LRU cache. Compiles Material radial ripple `SkRuntimeEffect` SkSL (`ripple_gpu.inc`), matched in CPU by `ripple.cpp`.
- **Software rasterizers**:
  - `bitmap.cpp`: Premultiplied `ARGB8888` buffers (`drawEffects` fixed-point `Q8` bilinear sampler, 3-pass separable box-blur `shadow`, 4x4 subpixel coverage `fillRect`, clip masks `applyClip`, outline shadow).
  - `path.cpp`: Cairo `A8` mask rasterizer + linear/radial/sweep/bitmap shaders + `filter_color` / `matrix_color` (`include/shiraz/color_filter.hpp`, 17 Porter-Duff ordinals in `int64` intermediate arithmetic).
  - `image.cpp` & `ndk_imagedecoder.cpp`: `libpng` (validates chunk sizes/CRCs and text chunk byte budget), `libjpeg`, `libwebp` (`<= 16384x16384`, `128 MiB` fd cap in `AImageDecoder_createFromFd`); output `RGBA_8888`, `RGB_565` (opaque only), `ALPHA_8`, crop/scale. Note `AndroidBitmap_getHardwareBuffer` in `android_bitmap.cpp` returns `-5` (`ANDROID_BITMAP_RESULT_UNSUPPORTED`).

---

### 3.3 SDL2 Presentation Loop, Input, IME, HiDPI & Window Geometry

`presentation.cpp` enforces a single active host window (`presentation_mutex`) and coordinates resize, DPI, input, and frame pacing across `NativeSurface` (`jni_surface.cpp`):

- **Renderer Selection (`SHIRAZ_RENDERER`)**: `auto | gpu | software`. In `auto`, queries `GL_RENDERER`/`GL_VENDOR` and downgrades to software SDL2 texture upload when Mesa software drivers (`llvmpipe`, `softpipe`, `swrast`, `software rasterizer`, `swiftshader`) are detected. Optional overrides: `SHIRAZ_HOST_SDL_VIDEODRIVER`, `SHIRAZ_HOST_SDL_RENDER_DRIVER`.
- **Aspect Lock & Geometry (`window_aspect.hpp`, `display_geometry.hpp`)**: `SHIRAZ_WINDOW_ASPECT` accepts `W:H` (clamped `<= 4:1` ratio) or `free`/`0`; empty locks initial aspect if ratio `>= 1.01`. `snap_window_aspect` snaps user drags along whichever axis moved farthest and clamps to display bounds.
- **Input & IME Protocol (`sdl_keyboard.hpp`, `pointer.hpp`, `presentation_input.hpp`, `live_input.hpp`)**:
  - Touchpads (`SDL_TOUCH_DEVICE_INDIRECT_ABSOLUTE=1`, `INDIRECT_RELATIVE=2`) are filtered out by `allow_touch_device_type()` so trackpads do not inject phantom touch contacts. Two-finger `SDL_MULTIGESTURE` pinches convert to vertical scroll via `dDist * 18.0f` (`pinch_scroll_delta`). Trackpad `TouchStream` supports up to 32 simultaneous contacts with stable Android pointer IDs.
  - `SHIRAZ_MOUSE_AS_TOUCH=1` maps mouse drag/click to `touch_source (0x1002)` instead of `mouse_source (0x2002)`. On macOS, `KMOD_LGUI`/`RGUI` remap to `KMOD_LCTRL`/`RCTRL` by default (`SHIRAZ_MACOS_CMD_AS_META=1` preserves `META_META_ON`).
  - Printable keys (`editor_text_key`) defer to `SDL_TEXTINPUT` (max 31 UTF-8 bytes, validated strictly to scalar codepoints and converted to UTF-16 in `jni_surface.cpp`), plus `SDL_TEXTEDITING`/`SDL_TEXTEDITING_EXT` pre-edit spans. On Linux Wayland/Compositors, `text_input_request` toggles `SDL_StartTextInput`/`SDL_StopTextInput` on focus/editor transitions and drives optional D-Bus OSK (`SHIRAZ_OSK_DBUS`, `SHIRAZ_OSK_DBUS_SERVICE` -> `org.spectreos.OSK0` / `sm.puri.OSK0` via `dlopen("libdbus-1.so.3")`).
  - Scripted / IPC testing env vars: `SHIRAZ_INPUT_SCRIPT` (`<= 64 KiB`, `<= 256` commands), `SHIRAZ_LIVE_INPUT` (append-only command file `<= 8 MiB`, `<= 1 KiB`/line, `100000` cmd cap), `SHIRAZ_TEST_LOCATION`, `SHIRAZ_FRAME_STATS`, `SHIRAZ_PRESENT_SNAPSHOT`, `SHIRAZ_PRESENT_SAMPLES`, `SHIRAZ_TRACE_PRESENT`.

---

### 3.4 Text Shaping & Font Discovery Pipeline (`text.cpp`, `system_fonts.cpp`, `android_font_files.c`)

- **Synchronization & Caching**: Global `shapingMutex` guards FreeType `FT_Library` and a 16-entry LRU cache keyed by `(family, style, pixelSize)`. Custom app/asset fonts register up to 64 buffers (`<= 16 MiB` each) in `memoryFontMutex`, referenced via `\x01<id>` synthetic family strings.
- **Discovery & Emoji Fallback**: `text.cpp` queries Fontconfig (`SHIRAZ_FONT_DIR`) and checks bundled `NotoColorEmoji.ttf` ahead of generic fallback chains for emoji codepoints. `system_fonts.cpp` exposes `ASystemFontIterator` / `AFont` (capped at 4096 faces / 16 MiB path bytes) using Fontconfig on Linux and `CTFontManagerCopyAvailableFontURLs` + raw sfnt `OS/2`/`head` parsing on macOS (`SHIRAZ_FONT_DIR` or `SHIRAZ_ANDROID_FONT_DIR`), while `win32/system_fonts.cpp` enumerates DirectWrite `IDWriteLocalFontFileLoader`. Separately, `libshiraz-android-fonts.so` (`android_font_files.c`) interposes `fopen`/`fopen64` via `LD_PRELOAD` to redirect `/system/etc/fonts.xml` and `/system/fonts/*` (18 bundled Noto/Roboto/Droid fonts) to `$SHIRAZ_ANDROID_FONT_DIR` read-only.
- **BiDi, Shaping & Safety Bounds**: Hard caps of `32,768` UTF-16 code units and `64,000,000` rasterized pixel-work units per call. ICU `UBiDi` resolves visual runs (or consumes Java-supplied `jbyteArray` embedding levels), segments scripts (`hb_unicode_funcs`), and shapes via `hb_shape` (automatically disabling `liga`/`clig` features when `|letterSpacing| > 0.03`, and suppressing letter-spacing inside cursive/Indic scripts). FreeType applies `FT_Outline_Embolden` for synthetic bold, `FT_Stroker` for outlines, up to 64 variable font design axes, and 26.6 subpixel fractional glyph shifts.

---

### 3.5 Vulkan ICD Bridge (`ndk_vulkan.cpp`)

`libvulkan.so` / `libvulkan.dll` loads the host Vulkan loader (`libvulkan.so.1` on Linux, `vulkan-1.dll` on Windows, or `libMoltenVK.dylib` / ICD override via `SHIRAZ_VULKAN_ICD`; disabled entirely when `SHIRAZ_VULKAN_DISABLE=1`).
- Injects virtual instance/device support for `VK_KHR_android_surface` (`vkCreateAndroidSurfaceKHR`), `VK_KHR_swapchain` over `ANativeWindow*`, and `VK_ANDROID_external_memory_android_hardware_buffer`.
- **Important presentation limit**: `VkSwapchainKHR` images are backed by `AHardwareBuffer` (`AHB` R8G8B8A8) rather than host OS window handles (`VK_KHR_{wayland,xcb,metal,win32}_surface`). `vkQueuePresentKHR` copies pixels from the `AHardwareBuffer` (`AHardwareBuffer_lock`) into `ANativeWindow_lock` / `ANativeWindow_unlockAndPost` on the CPU, trading direct GPU WSI presentation for uniform `ANativeWindow` compositor integration across all 3 platforms.

---

### 3.6 Audio, Video, Container, MIDI, Camera & Speech Backends

| Subsystem | Libraries / Sources | Wire / Codec Pipeline | Controls, Limits & Stubs |
| :--- | :--- | :--- | :--- |
| **NDK AAudio** | `libaaudio.so` / `.dll` (`ndk_aaudio.cpp`) | Lock-free ring buffer (`S16_LE` / `FLOAT`) + worker thread -> `libasound.so.2` (`dlopen`), macOS `AudioQueue`, or `shiraz_win32_audio_*` | `SHIRAZ_AUDIO_BACKEND=null` (virtual silence pacing), `SHIRAZ_AUDIO_DEVICE` |
| **OpenSL ES 1.0.1** | `libOpenSLES.so.1` / `.dll` (`opensles.cpp`) | COM interfaces (`SLObjectItf`, `SLEngineItf`, `SLPlayItf`, `SLAndroidSimpleBufferQueueItf`) -> ALSA / `AudioQueue` / WASAPI | Supports 8/16-bit PCM and `SL_ANDROID_DATAFORMAT_PCM_EX` float; no hardware effect/MIDI interfaces |
| **Java SoundPool** | `libshiraz-audio.so` (`audio*.cpp`) | `Mixer` (max 64 streams, 48 kHz float stereo, pan + rate `0.5..2.0`, priority preemption, `1 MiB` total decoded PCM16 budget) -> `libsndfile`+ALSA (Linux) or `stb_vorbis` (16 MiB arena)+`ExtAudioFile`+`AudioQueue` (macOS) | Strict Ogg page/CRC-32 validator on macOS; ALSA/CoreAudio opens lazily on first `play()` |
| **Streaming Audio & Record** | `libshiraz-playback.so`, `libshiraz-capture.so` | Linux: `libfaad` AAC decode + `libsndfile` + ALSA; `vo-aacenc` + ALSA capture + V4L2 `/dev/video*` (`MJPEG`/`YUYV`) + `libjpeg`. macOS: `AudioToolbox` (`AudioConverter`, `ExtAudioFile`, `AudioQueue`) + `AVFoundation` (`AVAudioEngine`, `AVCaptureSession` 640x480 BGRA) + `vo-aacenc` | macOS capture enforces both Shiraz Java permission (`CapturePermissions.authorize`) AND TCC `NSCameraUsageDescription`/`NSMicrophoneUsageDescription`; `audio_monotonic_nanos()` converts Mach host ticks to `CLOCK_UPTIME_RAW` |
| **System Video & Opus** | `libshiraz-video.so` (`video_codec.cpp`, `opus_codec.cpp`, `darwin/*`) | Linux (optional `make system-video`): GStreamer 1.0 `appsrc ! decodebin ! videoconvert ! appsink` (`BGRA` -> `ANativeWindow`) + `dlopen("libopus.so.0")`. macOS: `VideoToolbox` (`H.264/HEVC/VP9/AV1`, Annex-B splitter -> 4-byte length-prefixed `CMSampleBuffer`, up to 16 held slots / 32 in-flight, copies `CVPixelBuffer` BGRA -> `shiraz_window_post_argb`) + `AudioToolbox` `kAudioFormatOpus` | Max `8192x8192` / 16M px, `8 MiB` packet limit. Windows (`win32/video_codec.cpp`) only probes `MFTEnumEx` decoder availability (`shiraz_win32_video_has_decoder`) |
| **NDK Container / Codec / Crypto** | `libmediandk.so` (`ndk_media_container.cpp`, `media_ndk.cpp`, `media_crypto.cpp`) | `AMediaFormat` property bag + complete WAV / ISO BMFF MP4 `AMediaExtractor` and `AMediaMuxer` (`ftyp`/`mdat`/`moov` + private `'shrz'` MIME box for lossless round-trip); HTTP/RTSP URIs return `AMEDIA_ERROR_UNSUPPORTED` | **Stubbed**: `AMediaCodec_*` returns null / `-10004` (`AMEDIA_ERROR_INVALID_OPERATION`); `AMediaDrm_*` / `AMediaCrypto_*` return `-10003` (`UNSUPPORTED`) while `AMediaCodecCryptoInfo` stores/zeroes subsample keys |
| **OpenMAX AL / MIDI / Camera2** | `libOpenMAXAL.so`, `libamidi.so`, `libcamera2ndk.so` | `xaCreateEngine` & OutputMix only; virtual in-memory `AMidiDevice` loopback packet queue (`AMIDI_OPCODE_DATA`/`FLUSH`); typed `ACameraMetadata` / `ACaptureRequest` tag store | **Stubbed**: `XAEngineItf` player/recorder/camera return `XA_RESULT_FEATURE_UNSUPPORTED`; `ACameraManager_getCameraIdList` returns `0` cameras (`ACAMERA_ERROR_CAMERA_DISCONNECTED`) |
| **Speech TTS** | `libshiraz-speech.so` (`speech.cpp`, `speech_output.cpp`) | `espeak-ng` synchronous synth (mono PCM16, max 16 KiB UTF-8 text, 80..450 WPM, 120 s audio cap, rejects `mb/` voices) + ALSA (Linux) or `AudioQueue` (macOS) playback (max 64 handles) | Requires valid `espeak-ng-data/{phondata,phonindex,phontab,intonations}` directory; synchronous `play()` polls/blocks |

---

## 4. Platform Behavior & Known Limits

| Capability | Linux | macOS (Darwin) | Windows (Win32 / MinGW) |
| :--- | :--- | :--- | :--- |
| **Zero-Copy Window Queue** | Implemented via GBM `/dev/dri/renderD*` + DMA-BUF `EGLImageKHR` + `sync_file` | Implemented via `IOSurfaceRef` + `MTLTexture` + ANGLE Metal + `MTLSharedEvent` | **Not wired to EGL/SDL2**: `win32/hardware_buffer.cpp` allocates `ID3D11Texture2D` (`DXGI` shared handle), but `win32/native_window.cpp` is pure CPU `front`/`back` `std::vector<uint8_t>` (`export`/`sendHandleToUnixSocket` return `-ENOTSUP`) |
| **EGL / GLES & Skia GPU** | Mesa (`libEGL_shim` surfaceless) + `libshiraz-gpu.so` Skia Ganesh GL | In-tree ANGLE Metal (`libEGL.dylib`, `libGLESv2.dylib`) + `libshiraz-gpu.so` + GLES1 OES rewrite + `glFinish()` readback fence | `win32/gpu_stub.cpp` stubs `gpu_initialize` to `false` (software canvas only in test target); `win32_angle_d3d11_available()` probes `SHIRAZ_EGL_LIBRARY` / `libEGL.dll` for SDL2 `opengles2` |
| **HiDPI, Presentation & Sleep** | SDL2 X11/Wayland, D-Bus OSK (`libdbus-1.so.3`), host GL/VSync | Cocoa Main-Thread invariant (`pthread_main_np() == 1` in `jni_surface.cpp`), `DarwinAppNapGuard`, `SHIRAZ_EMBED_FRAME`, `darwin_display_pacing` (`CVDisplayLink`) | Per-Monitor V2 DPI (`SetProcessDpiAwarenessContext(-4)` -> 96-base to 160-base Android `densityDpi`), `DwmFlush()` + high-res waitable timers (`choreographer.cpp`), `SetThreadExecutionState` guard |
| **Video, Capture & Speech** | Optional GStreamer + `libopus.so.0`; ALSA + `vo-aacenc` + V4L2 + `espeak-ng` | Full VideoToolbox + AudioToolbox Opus; AVFoundation mic/camera + `vo-aacenc`; AudioToolbox `NativePlayback`; AudioQueue speech output | **Minimal/Probe**: WASAPI render (`win32/audio_output.cpp` used by `AAudio`/`OpenSLES`); `MFTEnumEx` codec availability probe only; no native capture/playback/speech DLLs built in `mk/windows.mk` |
| **Cross-Process Surface / Memfd IPC** | `memfd_create` + `SCM_RIGHTS` `AHardwareBuffer` IPC | `shm_open`+`shm_unlink` (`SharedFrame`); `AHardwareBuffer_sendHandleToUnixSocket` returns `-ENOTSUP` | `shiraz_window_export`/`import` and `AHardwareBuffer` socket APIs return `-ENOTSUP` |

**Honest implementation gaps verified in code:**
1. **`VkSwapchainKHR` CPU copy (`native/ndk_vulkan.cpp`)**: Vulkan apps do not present directly to host Wayland/X11/Metal/Win32 Vulkan swapchains; frames copy through `AHardwareBuffer_lock` -> `ANativeWindow_unlockAndPost`.
2. **NDK Codec & DRM Stubs (`native/media_ndk.cpp`, `native/media_crypto.cpp`)**: All `AMediaCodec_*` entrypoints fail with `AMEDIA_ERROR_INVALID_OPERATION` (`-10004`), and `AMediaDrm`/`AMediaCrypto` return `-10003`. Real media playback in Shiraz runs through Java -> `libshiraz-playback.so` / `libshiraz-video.so`.
3. **NDK Camera2 & OpenMAX AL (`native/ndk_camera2.cpp`, `native/ndk_openmaxal.cpp`)**: `ACameraManager_getCameraIdList` reports 0 cameras; OpenMAX AL rejects media players/recorders.
4. **Windows Parity (`mk/windows.mk`, `native/win32/`)**: Audio (`libaaudio.dll`, `libOpenSLES.dll`), Vulkan loader (`libvulkan.dll`), and SDL2 software presentation compile (`shiraz-win32-host.dll`), whereas Skia GPU (`gpu_stub.cpp`), zero-copy DXGI ANGLE presentation, Video/Media Foundation decoding, capture, and speech output are unimplemented or probe-only.

---

## 5. Refactoring & Rust Migration Notes

### 5.1 Current Coupling & Pain Points

- **`#include` source stitching & macro tricks**: `egl_shim.cpp`, `gpu.cpp`, and `native_window.cpp` compile platform logic via `.inc` textual includes inside anonymous namespaces (`linux/*.inc`, `darwin/*.inc`), and `darwin/egl_shim_gles1.inc` redefines `glGenRenderbuffers`..`glCheckFramebufferStatus` via `#define` macros. Replacing `.inc` inclusions with trait/interface boundaries would remove fragile declaration-order dependencies.
- **Process-global singletons**: `presentation.cpp` holds a single global `Presentation*` under `presentation_mutex`, `text.cpp` serializes all shaping globally under `shapingMutex` (single `FT_Library` + 16-slot cache), and `speech.cpp` binds a single global `espeak-ng` output pointer (`Collect` RAII).
- **Platform symbol resolution by runtime probing**: `egl_shim.cpp` vs `libshiraz-gles2.so` rely on `dlsym(RTLD_DEFAULT, ...)` and ELF interposition / two-level namespace symbol hiding (`gles_readback.cpp` overriding `glReadPixels`, `android_font_files.c` wrapping `fopen`), which complicates Windows DLL ports and static linking.
- **CPU staging copies on video & Vulkan**: Even on macOS VideoToolbox (`darwin/video_codec.cpp`) where decoded `CVPixelBufferRef`s can wrap `IOSurface`, `releaseFrame()` still locks pixels on CPU and calls `shiraz_window_post_argb` rather than pushing directly into `darwin/window_queue.inc`.

### 5.2 Proposed Rust Crate Boundaries (Pure Logic vs OS Adapters)

| Candidate Crate | Responsibility | Pure-Logic Core (No OS/FFI State) | OS / Hardware Adapter Layer |
| :--- | :--- | :--- | :--- |
| `shiraz-window-queue` | 4-slot mailbox queue, geometry, aspect lock | Slot FSM (`window_queue_common.hpp`), generation/supersede rules (C1), `window_aspect` & `display_geometry` math, `color_filter` & `PointerStream`/`TouchStream` state machines | Linux `gbm`/`dma-buf` + `memfd`; macOS `IOSurface` + `MTLSharedEvent` + `shm_open`; Win32 `ID3D11Texture2D` + DXGI handle |
| `shiraz-media-container` | ISO BMFF MP4 + WAV parser & muxer, Opus TOC parser | `ndk_media_container.cpp` box parser/writer (`ftyp`/`moov`/`mdat`/`'shrz'`), Ogg page CRC-32 verifier (`darwin/audio_decode.cpp`), RFC 6716 `opusPacketSamples48k` | POSIX `fd` / `AMediaDataSource` byte reader adapters |
| `shiraz-audio-mixer` | `SoundPool` `Mixer`, lock-free AAudio ring buffer | `shiraz::audio::Mixer` float resampling/pan/priority preemption, `AAudio` SPSC ring & state machine | ALSA (`dlopen` `libasound`), CoreAudio `AudioQueue`/`AudioConverter`, Win32 `IAudioClient` WASAPI |
| `shiraz-text-layout` | BiDi segmentation, script splitting, cache & bounds | Run segmentation, `liga`/`clig` spacing policy, glyph-run layout budgets, LRU key/eviction | HarfBuzz/FreeType FFI, Fontconfig (Linux) / CoreText+sfnt (macOS) / DirectWrite (Win32) |
| `shiraz-image-io` | PNG chunk/CRC/text-budget validator & pixel packing | PNG chunk validator (`image.cpp`), `RGBA`/`RGB565`/`A8` premul conversion (`ndk_imagedecoder.cpp`) | `libpng`, `libjpeg-turbo`, `libwebp` FFI |

### 5.3 Parity Oracles & Existing Test Suites

Any rewrite or platform bring-up should validate against these existing targets across [`Makefile`](../../Makefile), [`mk/ndk.mk`](../../mk/ndk.mk), [`mk/darwin.mk`](../../mk/darwin.mk), and [`mk/windows.mk`](../../mk/windows.mk):

- **Swapchains, Surfaces & Fences**: `window-queue-common-smoke` ([`tests/native/window_queue_common.cpp`](../../tests/native/window_queue_common.cpp)), `hardware-buffer-smoke` ([`tests/hardware_buffer.cpp`](../../tests/hardware_buffer.cpp)), `image-reader-smoke` ([`tests/image_reader.cpp`](../../tests/image_reader.cpp)), `shared-frame-smoke` ([`tests/shared_frame.cpp`](../../tests/shared_frame.cpp)), `build/test-linux-zero-copy` ([`tests/native/linux_zero_copy.cpp`](../../tests/native/linux_zero_copy.cpp)), [`tests/darwin/zero_copy/`](../../tests/darwin/zero_copy) (`ahb_egl_image_test.cpp`, `surface_texture_test.cpp`, `window_queue_test.mm`), `choreographer-smoke` ([`tests/native/choreographer.cpp`](../../tests/native/choreographer.cpp)), [`tests/darwin/sync_fence.cpp`](../../tests/darwin/sync_fence.cpp), `build/test-surface-lifetime` ([`tests/native/surface_lifetime.cpp`](../../tests/native/surface_lifetime.cpp)).
- **EGL / GLES / Vulkan**: `gles20-smoke`, `gles30-smoke`, `gles-window-smoke`, `pixel-copy-smoke`, [`tests/egl_window.cpp`](../../tests/egl_window.cpp), [`tests/native/egl_surface_resize.cpp`](../../tests/native/egl_surface_resize.cpp), `build/test-gles-probe` ([`tests/native/gles_probe.cpp`](../../tests/native/gles_probe.cpp)), [`tests/darwin/gles/`](../../tests/darwin/gles) (`angle_probe.c`, `egl_shim_no_angle.cpp`, `egl_shim_window.cpp`, `gles_probe.cpp`), `ndk-test` / `macos-ndk-test` (`test-ndk-vulkan`, `test-ndk-graphics-system`).
- **Presentation, Input & 2D Canvas/Text**: `gpu-presentation-smoke` ([`tests/presentation_gpu.cpp`](../../tests/presentation_gpu.cpp)), `presentation-damage-smoke` ([`tests/presentation_damage.cpp`](../../tests/presentation_damage.cpp)), [`tests/presentation.cpp`](../../tests/presentation.cpp), [`tests/compositor.cpp`](../../tests/compositor.cpp), [`tests/native/window_aspect.cpp`](../../tests/native/window_aspect.cpp), [`tests/keyboard.cpp`](../../tests/keyboard.cpp), [`tests/pointer.cpp`](../../tests/pointer.cpp), [`tests/live_input.cpp`](../../tests/live_input.cpp), `build/test-linux-osk-dbus` ([`tests/native/linux_osk_dbus.cpp`](../../tests/native/linux_osk_dbus.cpp)), `gpu-canvas-smoke`, `android-bitmap-smoke` ([`tests/android_bitmap.cpp`](../../tests/android_bitmap.cpp)), `png-encoder-smoke`, `webp-encoder-smoke`, `system-fonts-smoke` ([`tests/system_fonts.cpp`](../../tests/system_fonts.cpp)), `android-fonts-smoke` ([`tests/android_font_files.c`](../../tests/android_font_files.c)), `font-features-smoke`, `subpixel-text-smoke`, `textview-lineheight-smoke`.
- **Audio, Video, Media NDK**: `opensles-smoke` ([`tests/opensles.cpp`](../../tests/opensles.cpp)), [`tests/ndk_aaudio.cpp`](../../tests/ndk_aaudio.cpp), [`tests/audio.cpp`](../../tests/audio.cpp), [`tests/audio_output.cpp`](../../tests/audio_output.cpp), `macos-audio-check` ([`tests/darwin/audio_decode.cpp`](../../tests/darwin/audio_decode.cpp), [`tests/darwin/audio_output.cpp`](../../tests/darwin/audio_output.cpp)), `audio-playback-smoke`, `capture-smoke`, `macos-capture-api-smoke`, `macos-playback-api-smoke`, `macos-aac-encode-api-smoke`, `system-video-smoke`, `opus-codec-smoke`, `macos-video-check` ([`tests/darwin/video_codec.cpp`](../../tests/darwin/video_codec.cpp)), `media-ndk-smoke` ([`tests/media_ndk.cpp`](../../tests/media_ndk.cpp), [`tests/ndk_mediandk.cpp`](../../tests/ndk_mediandk.cpp)), `media-crypto-smoke` ([`tests/media_crypto.cpp`](../../tests/media_crypto.cpp)), `test-ndk-midi-camera-xa` ([`tests/ndk_midi_camera_xa.cpp`](../../tests/ndk_midi_camera_xa.cpp)).
- **Windows Baseline**: `windows-check` and `windows-presentation-check` in [`mk/windows.mk`](../../mk/windows.mk) ([`tests/win32/platform_test.cpp`](../../tests/win32/platform_test.cpp)).
