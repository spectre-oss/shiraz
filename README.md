<div align="center">

<a href="https://shiraz.foo/">
  <img src=".github/readme-banner.svg" alt="Shiraz — Your Android™ apps. A little more at home." width="100%" />
</a>

<br /><br />

<a href="https://github.com/spectre-oss/shiraz/releases"><img src="https://img.shields.io/github/v/tag/spectre-oss/shiraz?sort=semver&filter=v*&style=flat-square&label=version&labelColor=2b0f1c&color=f4b63f" alt="Version" /></a>
<a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--only-25c4b4?style=flat-square&labelColor=2b0f1c" alt="License: GPL-3.0-only" /></a>
<a href="#status"><img src="https://img.shields.io/badge/platforms-Linux%20%7C%20macOS%20%7C%20Windows%20(exp.)-ff5d8f?style=flat-square&labelColor=2b0f1c" alt="Platforms: Linux, macOS, and Windows" /></a>
<a href="docs/framework_final_goal.md"><img src="https://img.shields.io/badge/API%2035-4%2C445%20classes-f9b233?style=flat-square&labelColor=2b0f1c" alt="API 35: 4,445 classes" /></a>
<a href="docs/ndk_final_goal.md"><img src="https://img.shields.io/badge/NDK-15%2F15%20libs%20(887%20syms)-3fbf78?style=flat-square&labelColor=2b0f1c" alt="NDK: 15 of 15 libraries, 887 symbols" /></a>
<a href="#how-it-works"><img src="https://img.shields.io/badge/UI-GTK--free-4f6df0?style=flat-square&labelColor=2b0f1c" alt="GTK-free" /></a>
<a href="https://github.com/spectre-oss/shiraz/actions/workflows/quality.yml"><img src="https://img.shields.io/github/actions/workflow/status/spectre-oss/shiraz/quality.yml?branch=main&style=flat-square&label=checks&labelColor=2b0f1c&color=3fbf78" alt="Code quality checks" /></a>

<br /><br />

[Try Builder](https://shiraz.foo/#builder) · [Compatibility](https://shiraz.foo/compatibility/) · [Compare Peers](https://shiraz.foo/compare/) · [Shiraz Web](docs/WEB.md) · [macOS Launcher](macos/Launcher/README.md) · [Documentation](docs/README.md)

</div>

---

[Shiraz](https://www.openstreetmap.org/node/26082452) is an experimental, open-source (**GPL-3.0-only**) Android™ compatibility layer that runs supported Android APKs directly on **Linux** (`x86_64` and `ARM64`), with an active native port for **Apple Silicon macOS**, a CI-verified native **Windows** (`x64` and `ARM64`) foundation, and a long-term goal of supporting **Linux phones**. It executes app bytecode on standalone **ART** and translates Android framework and NDK calls directly to host OS libraries — without booting an Android system image, running a virtual machine, requiring kernel binder or root, or depending on GTK.

> [!WARNING]
> **Run trusted APKs.** The Linux CLI uses a private filesystem for each app, with Landlock and seccomp enabled by default. It requires unprivileged user and mount namespaces. A host picker passes only the selected document to the app. Use `--no-network` to block direct network access. Display and media services remain available. Shiraz has different security boundaries from Android and from the packaged AppImage, macOS and Windows backends. See [SECURITY.md](SECURITY.md).

## One runtime, four ways to use it

| Interface | What it does | Best for |
| --- | --- | --- |
| **Shiraz Runtime** | The core CLI, standalone ART host (with warm standby daemon on Linux), framework layer, 15 NDK libraries, and native OS adapters ([development guide](docs/DEVELOPMENT.md)). | Running APKs directly on Linux/macOS desktops, installing desktop entries (`shiraz install-desktop`), and developing Android compatibility. |
| **[Shiraz Builder](https://shiraz.foo/#builder)** | Packages an APK and the runtime into a standalone Linux **AppImage** or sandboxed **Flatpak** (`.flatpak`) directly in your browser using Go WebAssembly — your APK stays local ([guide](docs/BUILDER.md)). | Turning a supported APK into a single-file or sandboxed Linux desktop application with no upload. |
| **[Shiraz Browser Runner](https://shiraz.foo/run/)** *(exp.)* | Runs supported pure-DEX and `arm64-v8a` APKs 100% client-side in your browser tab by executing Shiraz’s `aarch64` Linux runtime inside [pithings/unkernel](https://github.com/pithings/unkernel) (Linux 7.3 + `kwemu` on WebAssembly) with zero backend compute. | Dropping an APK into a modern browser (Chrome/Edge 137+, Firefox 153+, Safari 27+) with no server or install. |
| **[Shiraz Web](docs/WEB.md)** | Runs an APK on a Linux host and streams its screen, touch, and keyboard to any browser over WebRTC. | Trying apps through a browser locally or on Linux phones from a host. |
| **[Shiraz Launcher](macos/Launcher/README.md)** *(macOS, exp.)* | Native SwiftUI shelf for Apple Silicon Macs with per-app screen presets, F-Droid catalog browsing, Dock icons, and live console ([watch demo](https://shiraz.foo/#mac)). | Managing, configuring, and launching local APKs on Apple Silicon. |

Builder creates standalone Linux applications, Web streams from a Linux host, and Launcher drives local runs on Apple Silicon. All of them share the Shiraz runtime and its recorded compatibility limits.

## How it works

Shiraz executes Android DEX bytecode with a standalone host build of **ART** (Android's runtime) and translates Android framework, resource, and JNI/NDK calls into native host functionality using **SDL2**, **EGL/GLES**, **Skia Ganesh**, and OS-specific bridges:

- **Linux (`x86_64`, `aarch64`):** Warm ART standby daemon & AOT/page-cache pre-warming, zero-copy GBM/DMA-BUF swapchain, `SurfaceTexture`, `EGL_ANDROID_native_fence_sync`, live vsync `AChoreographer`, ALSA/PipeWire AAudio & OpenSL ES, `libvulkan.so` (`VK_KHR_android_surface`, `AHardwareBuffer`, real-ICD `PackageManager` probe, bundled in AppImages/Flatpaks), SDL2 gamepads, `View.requestPointerCapture()`, rumble, & 48-axis `MotionEvent`, default-on Landlock + `PR_SET_NO_NEW_PRIVS` sandboxing (`--no-sandbox` opt-out, `--no-network`/`--no-internet` seccomp), [Digitalis](https://digitalisx64.github.io/) ARM64-on-`x86_64` bundling (`--digitalis`), plus AppImage and sandboxed Flatpak packaging.
- **macOS (Apple Silicon `arm64`):** Native Mach-O `.app` embedding launcher (`shiraz-app`) enforcing primordial main-thread Cocoa execution, Mach-O ART with ARM64 assembly `mterp` (`-Xint`, `patches/art-darwin-mterp.patch` `0x10000000000` heap-ref decompression, `mach_vm_remap`, `MAP_JIT` + `pthread_jit_write_protect_np`, and ARM64 fault-handler primitives) and `WarmArtPool` standby wired into `HostSession` and `ShirazDaemon` (`406.46 ms` `2048` first-frame median), opt-in guest ARM64 ELF/Bionic loader (`FUTEX_WAKE_OP`, 10-function `__system_property_*`, guest `ASharedMemory_*`/`AHardwareBuffer_*` exports) + pinned **MoltenVK v1.4.2** (unknown-layer guard, GPU-backed `ANativeWindow` swapchain present/resize, Vulkan 1.1/Surface2, 370-entry guest ELF64 Vulkan table, and live Metal Vulkan 1.1/1.4.357 `Apple M2 Pro` host + guest ELF GPU triangle rendering in `macos-live-vulkan-check`, plus Java `PackageManager` `level=1`), **ANGLE (Metal)** (`CAMetalLayer` reporting, GLES1 gap diagnostics, host-backed `EGL14`, `GLES20.glIsEnabled`/`glGetBufferParameteriv`, zero-copy `IOSurface` swapchain, GPU-producer `ImageReader`, `SurfaceTexture`, `AHardwareBuffer` `EGLImage` + same-process Mach-port IPC, `MTLSharedEvent` native fences), 120 Hz `CVDisplayLink` vsync, SDL2 `GameController`/`CoreHaptics`/`ForceFeedback` gamepads, `View.requestPointerCapture()`, rumble, & 48-axis `MotionEvent`, VideoToolbox H.264/HEVC/VP9/AV1, AudioToolbox AAudio/Opus, `Security.framework` TLS trust + `SecKeyCreateRandomKey` RSA keygen + `HostServerSocket`/`ApplicationTrustManager` fixes (`wolfJSSE` + OkHttp), `CameraManager` host camera enumeration (`NativeCapture.cameraCount()`), CoreLocation, `UNUserNotificationCenter`, default-on Seatbelt sandboxing (with `device-camera` and `SHIRAZ_LOCAL_SOCKET_DIR` allowances), signed `.app` bundling, browser `.app` sidecar zip packaging, and **220 PASS / 19 SKIPPED / 0 FAIL** live in the 239-case `api-probe` walkthrough (`7565cacc`).
- **Windows (`x64`, `arm64`):** CI-verified native Win32 primitives (`CreateFileMappingW`, `WaitForMultipleObjects`, Named Pipe IPC, Job Object + Restricted Token sandbox), SDL2 Win32 presentation/IME/clipboard/keyboard/gamepads (`test-gamepad.exe`) + Per-Monitor V2 DPI & ANGLE-D3D11 wiring, DXGI shared `AHardwareBuffer` pool, `DwmFlush` choreographer, `libvulkan.dll` (GPU swapchain & Vulkan 1.1/Surface2), WASAPI `libaaudio.dll` & `libOpenSLES.dll`, Media Foundation decode + `IMFSourceReader` camera capture bridge, DirectWrite, `HostContentPicker` WinForms `OpenFileDialog`, Win32 ART `NativeBridge` v3 (`libshiraz-win32-guest.dll`) + Guest ELF (`SysV ↔ Win64` thunks), pinned `patches/art-win32-build.patch` + `bootstrap_windows.py` orchestrator, and portable/MSIX bundler (live Win32 `libart.dll` execution in progress).

| Layer | Role | Source |
| --- | --- | --- |
| `01` **Your APK** | Inspects the unmodified package, manifest, resources, and native ABIs. | [`src/shiraz/`](src/shiraz) |
| `02` **ART** | Standalone host build executes DEX bytecode (interpreter, AOT, and warm standby pool on Linux). | [`scripts/bootstrap_runtime.py`](scripts/bootstrap_runtime.py) |
| `03` **Android™ API layer** | All **4,445 / 4,445** Android 15 / API 35 `android.*` class surfaces across 49 packages in Java + ART boot jars (bounded per-subsystem behavior). | [`java/android/`](java/android) |
| `04` **Native bridges** | All **15 / 15** tracked API 35 NDK C/C++ libraries (**887 / 887** audited symbols), JNI, Bionic compatibility, Skia, fonts, audio, SQLite, zero-copy EGL/GLES, Vulkan loader hooks, and guest ELF loading. | [`native/`](native) |
| `05` **Desktop host** | Presents windows, input, services, and isolation directly on Linux, macOS, or Windows without GTK. | [`native/presentation.cpp`](native/presentation.cpp) |

## Status

| Platform | State | Current scope & limits |
| --- | --- | --- |
| **Linux** (`x86_64`, `aarch64`) | Experimental · Primary | Prebuilt `x86_64` and `aarch64` browser base AppImages and Flatpak bases, the browser builder, and an `amd64` `shiraz-web` Debian package are published on [GitHub Releases](https://github.com/spectre-oss/shiraz/releases). 22 recorded apps across 8 engines ([tested applications](docs/tested.md), [compatibility tracker](https://shiraz.foo/compatibility/)) with behavioral limits documented. |
| **macOS** (Apple Silicon) | Experimental · Active port | **67 verified / 7 partial / 18 open** items in [docs/macos_final_goal.md](docs/macos_final_goal.md) (closing Graphics & Metal/ANGLE 17/17; **220 PASS / 19 SKIPPED / 0 FAIL** across all 239 `api-probe` cases live under Seatbelt + `SHIRAZ_GUEST_LOADER=1` on `7565cacc`, with `hardware.camera_inventory` passing). Native `.app` embedding launcher & Cocoa main-thread rule, Darwin ARM64 `mterp` interpreter (`patches/art-darwin-mterp.patch`, `make macos-mterp-smoke`), Developer ID `--timestamp`/`TeamIdentifier`/`notarytool` code signing, `make macos-browser-base-check` (signed `Shiraz.app` -> Go/WASM sidecar ZIP round-trip), full SDL2 `GameController`/`CoreHaptics`/`ForceFeedback` gamepads + `View.requestPointerCapture()` (`SOURCE_MOUSE_RELATIVE`) + dual-motor rumble + 48-axis `MotionEvent` (completing Input & windowing 9/9), `AndroidKeyStore` AES/RSA/EC/HMAC persistence across OpenJDK & ART + Darwin `SecKeyCreateRandomKey` RSA keygen + `HostServerSocket`/`ApplicationTrustManager` fixes (completing Platform services 10/10), host-backed `EGL14` & `GLES20` (`glIsEnabled`/`glGetBufferParameteriv`), `CameraManager` host enumeration (`make macos-capture-api-smoke`) + Seatbelt `device-camera` allowance, synchronized `MediaPlayer` H.264/AAC A/V `Surface` playback + `AudioTrack.MODE_STATIC` & legacy channel masks (`make macos-playback-api-smoke`), zero-copy `IOSurface` swapchain & Seatbelt shader-cache/`LocalSocket` closures, Skia Ganesh GPU `RuntimeShader` (`SkRuntimeEffect`) & `RGB_565` `Bitmap.opacityDirty` optimization (`GpuCanvasSmoke`), Mach-O `__DATA,__interpose` host shims (completing OS Primitives 9/9), OpenSL ES `SLRecordItf` capture & effects (`BassBoost`, `EnvironmentalReverb`, `EffectSend`), `memfd_create`, Linux `FUTEX_WAKE_OP`, synthetic `/proc/{self/maps,self/exe,cpuinfo,meminfo}`, GDB/LLDB `__jit_debug_register_code`, 16 KiB Bionic RELRO boundary compat (`relro_boundary_16k=1`), readable `CLOCK_MONOTONIC_RAW`/CPU clocks, complete 15-library guest NDK map (`libaaudio.so`, `libmediandk.so`, `libGLESv1_CM.so`, 154 typed GLES2/3 exports in `libGLESv2.so`/`libGLESv3.so`, `AAsset_*` length/seek, `ASharedMemory_*`/`AHardwareBuffer_*` exports, `libvulkan.so`), `make macos-headless-check` & `make macos-runtime-deps-audit` (zero Homebrew runtime deps), live `CFRunLoop`-pumped `AVSpeechSynthesizer` PCM synthesis, pinned `libvpx v1.15.0` VP8 decode, `CAMetalLayer`/GLES1-gap/AHB-Mach-port/`ImageReader`-GPU closures, Room/`SQLiteDatabase` deadlock fix, Metal/`skia-ganesh` `mterp` runs verified across OsmAnd+ (`4.58 s` `WarmArtPool` / `9.83 s` warm / `10.98 s` cold first-frame medians; vector maps, RTL, search, routing/navigation, 468 MB HTTPS downloads, resize, persistence), F-Droid v2.0.2 (`rc=0` sandboxed launch; `1.71 s` `WarmArtPool` / `2.90 s` cold), Math, Editor, Crossword, SolitaireCG, 2048 (`406.46 ms` `WarmArtPool`), Dodge, Patolli, BobBall, Bouncy, and Telegram 13.2.1 auth, plus live MoltenVK v1.4.2 Metal Vulkan 1.1/1.2/1.4.357 (`Apple M2 Pro`, GPU-backed swapchain present/resize, 370-entry guest ELF64 Vulkan table, host + guest ELF GPU triangles in `macos-live-vulkan-check`, Java `PackageManager` `level=1`, and live interactive Godot 4.3 `Abra-Ca Bubble` splash/menu/cutscene/Level 1/pause/resize walkthrough). Building `libart-compiler.so` JIT, M5 hardened signing gate, and Linux/Waydroid parity remain open. |
| **Windows** (`x64`, `arm64`) | Experimental · Foundation | **34 verified / 3 partial / 0 open** items in [docs/windows_final_goal.md](docs/windows_final_goal.md) (CI-verified SDL2 Win32 presentation, live `HWND` D3D11 swapchain & Per-Monitor V2 DPI smoke `WIN32_D3D11_WINDOW_RENDER_OK` closing Graphics & DXGI/Vulkan 7/7, DXGI, `libvulkan.dll` GPU swapchain & Vulkan 1.1/Surface2, WASAPI, Media Foundation decode + `IMFSourceReader` camera capture, DirectWrite, `HostContentPicker` WinForms `OpenFileDialog` CI closing Platform services 8/8, portable/MSIX bundler, plus cross-platform tested Win32 ART `NativeBridge` v3 + guest ELF `SysV ↔ Win64` thunks, and pinned `patches/art-win32-build.patch` + `bootstrap_windows.py` orchestrator). Live Win32 `libart.dll` execution remains open. |
| **Linux phones** | Future goal | Long-term target. `aarch64` base AppImages/Flatpaks build in CI and Shiraz Web targets mobile touch and keyboard controls, but phone-level compatibility is not yet established. |

- **Framework & NDK coverage:** All **4,445 / 4,445** Android API 35 `android.*` framework class surfaces (`49 / 49` areas) and all **15 / 15** tracked API 35 NDK C/C++ libraries (`887 / 887` symbols) are built and audited — see [Framework APIs goal](docs/framework_final_goal.md), [NDK libraries goal](docs/ndk_final_goal.md), and [missing Android libraries](docs/MISSING_ANDROID_LIBRARIES.md). Class/symbol presence is not CTS certification or a whole-Android compatibility percentage.
- **How Shiraz compares:** See [Shiraz and its peers](https://shiraz.foo/compare/) for a side-by-side comparison with ATL, ACL, a4l, Mac.apk, apklayer, Innkeeper, Waydroid, and Android Emulator.
- **Local verification:** With pinned development dependencies prepared, run `make check` on Linux or `make macos-guest-check` on Apple Silicon macOS.

## Get started

### Download the standalone CLI on Linux

[Shiraz releases](https://shiraz.foo/releases/) lists the downloads, checksums,
changes and build log for each published version. Download the executable and
its matching SHA-256 file from the same release. The files are hosted on
[GitHub](https://github.com/spectre-oss/shiraz/releases).

| Linux CPU (`uname -m`) | Executable | Checksum |
| --- | --- | --- |
| x86_64 | `shiraz` | `shiraz.sha256` |
| aarch64 | `shiraz-aarch64` | `shiraz-aarch64.sha256` |

In the download directory, set `bin=shiraz-aarch64` on ARM64 or use the
following commands on x86-64.

```sh
bin=shiraz
sha256sum --check "$bin.sha256" &&
  chmod +x "$bin" &&
  ./"$bin" --version &&
  ./"$bin" run /absolute/path/application.apk
```

Only the executable is needed after verification. Run it as your normal user. The
[sandbox](SECURITY.md) requires Linux user and mount namespaces, Landlock
and seccomp. Use `--no-network` for offline apps. Shiraz's local Play services
are off by default. See [webcam setup](#use-a-webcam-or-scan-an-image) for
desktop permission prompts and QR scanning without a webcam.

### Select an Android SDK and check connectivity

The Rust CLI defaults to Android 12L (API 32). Use `--use-sdk` to choose
an API from 27 through 33. Inspect the base APK first. The report shows its
minimum SDK and the selected level. Changing levels preserves the APK's
declared target, signing identity and minimum SDK requirement.

```sh
shiraz inspect application.apk --use-sdk 32
shiraz run application.apk --use-sdk 32 --isolate
shiraz run application.apk --use-sdk 32 --allow-network
```

On Linux, `--isolate` starts offline. X and Instagram automatically use this
mode. `--allow-network` keeps the private app profile and enables IP sockets
for that run. Add `--network-check https://www.instagram.com` to test a
chosen HTTPS origin before startup. A successful response establishes
reachability to that site. Other services and account flows can still fail.
Read the [network boundaries](SECURITY.md#linux-apk-isolation) before use.

Each profile provides its own public `android.R` constants. To use the full
platform resource table from an installed Android SDK, run
`shiraz sdk-resources "$ANDROID_HOME/platforms/android-32/android.jar" --use-sdk 32`.
See [SDK setup](docs/DEVELOPMENT.md#platform-resources) for other levels
and the bundled fallback.

For ARM64-only apps on x86-64 Linux, follow the
[Rust and Digitalis setup](docs/DEVELOPMENT.md#rust-cli-with-digitalis)
and pass `--digitalis-system` on a direct launch. See
[the app and SDK results](docs/tested.md#rust-cli-on-linux-x86-64) for
tested builds, required splits and remaining issues.

### Build from source or use the browser

- **Package an AppImage or Flatpak in your browser:** Open [Shiraz Builder](https://shiraz.foo/#builder) — no upload, everything runs locally in WebAssembly ([Builder guide](docs/BUILDER.md)).
- **Run apps through a browser:** Install the `shiraz-web` `.deb` package from [Releases](https://github.com/spectre-oss/shiraz/releases) or run `go-server` from source ([Web setup guide](docs/WEB.md)).
- **Build and run from source:** With runtime dependencies prepared (see [development guide](docs/DEVELOPMENT.md) and [Makefile](Makefile)):

```sh
# Build runtime and run an APK directly on Linux
make build
make run APK=/absolute/path/application.apk

# Build a single-file Rust CLI for the native Linux CPU
make rust-standalone
make rust-standalone-smoke
dist/rust-cli/bin/shiraz run /absolute/path/application.apk

# Package a standalone Linux AppImage or sandboxed Flatpak (.flatpak)
make appimage APK=/absolute/path/application.apk
make flatpak APK=/absolute/path/application.apk

# Or install a per-APK desktop entry (Linux .desktop, macOS ~/Applications, Windows Start Menu)
python3 -m shiraz install-desktop /absolute/path/application.apk
```

The standalone build needs the Linux runtime and packaging prerequisites,
Rust's `x86_64-unknown-linux-musl` or `aarch64-unknown-linux-musl` target,
and either musl GCC or Zig. Install the PipeWire development headers before
building the native capture library. Copy just
`dist/rust-cli/bin/shiraz` to the destination machine. It includes the CLI, daemon,
sandbox helper, ART, Android framework, fonts and native bridges. The first launch
unpacks a private runtime under `$XDG_CACHE_HOME/shiraz/standalone` (default
`~/.cache/shiraz/standalone`). Apps keep their data under `$XDG_DATA_HOME/shiraz/data/apps`
(default `~/.local/share/shiraz/data/apps`). The cache can be removed while Shiraz
is stopped. A regular Cargo build still uses the source tree's runtime.
Graphical apps need a Linux desktop, and APKs with native libraries need compatible
code for the host CPU. Android API coverage remains experimental.

If startup reports `private filesystem unavailable` and a denial on
`/proc/self/setgroups`, check whether your host allows the sandbox helper to
create a user namespace. [Ubuntu's AppArmor policy](https://documentation.ubuntu.com/release-notes/24.04/)
can restrict this. See [Linux APK isolation](SECURITY.md#linux-apk-isolation)
before running on a managed machine.

For distribution, `make rust-standalone-release` includes license texts from
the locked Rust dependencies, runs the standalone smoke test and verifies
`shiraz.sha256`. Keep Cargo's cached crates available for this offline step.
The unpacked runtime carries notices under `.local/share/shiraz/licenses`.
With PipeWire, its CLI tools, test-source plugins and WirePlumber installed,
`make rust-standalone-smoke TEST_PIPEWIRE=yes` checks the bundled camera
and audio libraries against isolated, generated inputs.

The Linux standalone uses ART's JIT by default. Set `SHIRAZ_ART_MODE=interpreter`
to diagnose compiler issues. On Wayland, the app follows the compositor's window
size. Set `SHIRAZ_WINDOW_ASPECT=9:16` to request a fixed ratio.

For Android file requests, the Linux launcher uses the desktop's XDG FileChooser
portal, with `kdialog` or `zenity` as fallbacks. Minimal Wayland sessions need a
FileChooser portal backend or one of these tools. With the default sandbox,
selecting a local regular file gives the app a read-only Android URI for a copy
of that file (up to 512 MiB). Browsing and canceling do not grant directory access.
Shiraz removes its temporary copy on normal shutdown. The app can keep its own copy.

### Find app data and logs

The [storage guide](https://shiraz.foo/storage/) covers these locations,
overrides and backups. On Linux, an unset, empty or relative XDG value uses
the [freedesktop default](https://specifications.freedesktop.org/basedir/latest/).

| Contents | Directory relative to its XDG base | Default base |
| --- | --- | --- |
| Standalone APK profile | `$XDG_DATA_HOME/shiraz/data/apps/<package>/` | `~/.local/share` |
| AppImage profile | `$XDG_DATA_HOME/shiraz-apps/<package>/` | `~/.local/share` |
| Store library and profiles | `$XDG_DATA_HOME/shiraz/store/` | `~/.local/share` |
| CLI settings | `$XDG_CONFIG_HOME/shiraz/config.json` | `~/.config` |
| Standalone logs | `$XDG_STATE_HOME/shiraz/<package>/runs/` | `~/.local/state` |
| AppImage logs | `$XDG_STATE_HOME/shiraz-apps/<package>/runs/` | `~/.local/state` |
| Runtime and store cache | `$XDG_CACHE_HOME/shiraz/` | `~/.cache` |
| AppImage cache | `$XDG_CACHE_HOME/shiraz-apps/<package>/` | `~/.cache` |

Every AppImage launch prints the actual data, cache and log paths. A desktop
launch shows the profile directory in the window. Press **Ctrl+Shift+P** to see
it again, or run `./MyApp.AppImage --diagnose` to check paths without opening
the app. The standalone CLI prints the profile and run log location. Logs
can contain app content. Check them before sharing. Previous releases may
have left older logs in the cache.

### Use a webcam or scan an image

Open the scanner in the app and answer the Shiraz permission prompt. The Linux
standalone checks for a PipeWire camera, the desktop Camera portal, then a
local V4L2 webcam. Approve a separate desktop prompt if one appears. When
using V4L2 without a portal, install `kdialog` or `zenity` for the prompt, or
approve a specific video device for one launch. For example, if the webcam
is `/dev/video0`, run

```sh
SHIRAZ_V4L2_CAMERA=/dev/video0 ./shiraz run /path/to/app.apk
```

Use the capture node, as some webcams also expose a metadata node. Alternatively,
select a camera in your desktop settings. When multiple cameras are visible,
Shiraz prefers PipeWire's default video source over the session priority.
To choose one for this launch, set `SHIRAZ_PIPEWIRE_CAMERA_TARGET` to a
PipeWire node name or object serial.
An explicit choice disables automatic fallback to a different source.

If no camera is available, connect one and press **Check again** or use
**Choose an image**. The desktop chooser shares just the selected image
as a still preview with the app. It accepts PNG, JPEG or WebP up to 16 MiB
and 16 megapixels. The preview expires when the last camera user releases it
or the app leaves the foreground. An app can keep a copy of the pixels.
This works offline, including with `--no-network`.

### Record voice on Linux

Grant microphone access in Shiraz and check the recording input and mute
switch in the desktop sound settings. The standalone Linux CLI can record
from the default source on the local PulseAudio socket, including PipeWire
desktops with a PulseAudio-compatible server. Use `pactl get-default-source`
to check that the source is a microphone. The CLI asks the server for the
app's sample rate and channels. It also supports direct PipeWire and ALSA.

If several sources are available, use `wpctl status -n`
to find a microphone node name. Set `SHIRAZ_PIPEWIRE_MIC_TARGET` to that
name for one launch. Shiraz reports an unavailable device if it cannot use
the selected source. For a non-default PipeWire session, the CLI honors
`PIPEWIRE_REMOTE` for names such as `pipewire-1` under the runtime directory.
See [Camera and voice](https://shiraz.foo/storage/#camera-and-voice) for device
selection and log locations.

### Browse Komi Store and run a GitHub release

The [store guide](https://shiraz.foo/store/) builds commands for search,
version selection, installs, launches and updates.

The Rust CLI uses [Komi Store](https://github.com/komi-store/komi-store) for
Android discovery and [GitHub Releases](https://docs.github.com/en/rest/releases/releases)
for the APKs. Use `store` or its alias `komi`. No GitHub account is required.

```sh
shiraz store source
shiraz store sync
shiraz store list --offline --category privacy
shiraz store search music --offline
shiraz store list
shiraz store list --category new-releases --limit 10
shiraz store search calculator
shiraz store versions FossifyOrg/Calculator
shiraz store install FossifyOrg/Calculator --version 1.3.0
shiraz store installed
shiraz store updates
shiraz store update FossifyOrg/Calculator
shiraz store run FossifyOrg/Calculator --offline --no-network
shiraz store fetch FossifyOrg/Calculator --version 1.4.0 --output calculator.apk
shiraz store license
```

Komi Store was previously called GitHub Store. Live lists and search use
[its discovery service](https://api.github-store.org/v1). `store sync`
downloads the published Android lists and topics from the
[Komi Store database](https://github.com/komi-store/komi-store-backend-data).
It fetches a single Git tree revision and replaces the previous snapshot only
after every file passes validation. The local index is stored at
`$XDG_CACHE_HOME/shiraz/store/android-v1.json` (default under `~/.cache`).
`store source` shows provenance, local revision and category counts offline.
These lists cover a subset of the live search index.

Live categories include `trending`, `new-releases` and `most-popular`.
`list --offline` browses all downloaded entries or a specified category,
including topics such as `privacy`. `search --offline` searches names, topics,
languages, descriptions and licenses without sending the query to a server.
List, search and versions accept `--page`, `--limit` and `--json`. A full
GitHub repository URL also works. Versions shows APKs on the requested
page of releases and marks the preferred build for your CPU with `*`.
For new installations Shiraz chooses the newest stable release with an APK among
the first 30 releases. Use `--version` with an exact tag for an older
release or a prerelease. Use `--asset` with the exact filename to choose
between editions. Split packages and app bundles are unsupported.

Live search terms go to Komi Store. Category lists can use its GitHub mirror
when the service is unavailable. GitHub serves the releases and downloads.
`store run` installs on first use and then reopens the verified local version.
`--offline` prevents store requests. `--no-network` restricts the running APK.
Use both for a fully local launch. `store fetch` saves a separate file without
installing it or tracking updates.
GitHub's [public API rate limits](https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api)
apply. Only run releases from publishers you trust. Shiraz checks the APK
signature and any GitHub SHA-256 digest before launch. Use `--sha256` to
pin an independently obtained digest. A valid signature alone does not
establish that a publisher is trustworthy or an app is compatible.

`store updates [OWNER/REPO]` checks release metadata only. A candidate may
turn out to be an older build or an incompatible variant. Apply an update
with `store update OWNER/REPO` or `store update --all`. These commands never
launch the APK. Each update requires the same package and signing certificates
and a higher Android version code for different bytes. Per-app replacements
are atomic. A failed upgrade leaves the installed version selected. Use
`--version` and `--asset` on a single update to choose a specific build.

Downloads are limited to 512 MiB. The standalone CLI stores the verified APKs,
installation records and private app profiles under `$XDG_DATA_HOME/shiraz/store`
(default `~/.local/share/shiraz/store`). Setting `SHIRAZ_DATA_ROOT` overrides
the parent of `store`. The app sees its own APK and profile. Shiraz rechecks
the digest and signature on local runs. Verified updates preserve app data.
Explicitly running an older build with `store run --version` uses separate
storage and leaves the installed version selected. One app can be tracked
per repository. Apps launched with older Shiraz versions need one new
`store install` or `store run` to create their installation record.

### Optional local Play services

Shiraz starts with its Play services compatibility layer **off**. A launch
keeps normal APK internet access unless you specify `--no-network`. Shiraz
doesn't automatically contact Google in either mode. Apps can still contact
servers directly, including Google's, when you allow them internet access.

```sh
shiraz play-services status
shiraz play-services status --json
shiraz run app.apk --enable-google-services
shiraz store run OWNER/REPO --enable-google-services
shiraz run app.apk --disable-google-services
shiraz play-services license
```

For a persistent opt-in, set `"enable_google_services": true` in the JSON
object in `$XDG_CONFIG_HOME/shiraz/config.json` (normally
`~/.config/shiraz/config.json`). Use `false` or remove the key to turn it
off. A launch flag takes precedence over the file. The same flags work
with `launch-app`, `run-session` and `serve-session`. Restart an already
running app to change its mode. The configuration is host-only. A single-app
launch applies the setting to new processes for that exact APK until its last
activity process exits. An unrelated APK in the same daemon gets its own
choice. A session-wide flag applies to that session.

The [implementation](rust/crates/services/shiraz-play-services/services.json)
uses [microG GmsCore](https://github.com/microg/GmsCore) as a protocol
reference. An enabled app can discover local Android services and bind
using its own SDK libraries. The advertising ID is all zeros. Local IDs
and Block Store data stay in that app's private profile. Foreground location
requests use Android permissions and available providers. The bundled fonts
are available by name from `com.google.android.gms.fonts`. Requests with
unsatisfied certificate pins fail. Telemetry events are discarded, reporting
stays off and module availability reflects the embedded feature list.
Apps can read their packaged open source notices and decode long HTTPS
Dynamic Links addressed to their package. Short links require a server.
The Wearable data layer stores up to 128 items per app (100 KiB per item,
512 KiB in total), supports local capability registration and sends filtered
data-change events. It reports no connected peers. Pairing, remote messages,
asset transfer and cloud sync are unavailable.
Account clients see a signed-out profile. Silent sign-in and token requests
fail explicitly. Cloud messaging registration returns `SERVICE_NOT_AVAILABLE`.
There's no Google account enrollment, cloud backup, remote push delivery, device attestation
or Google signing certificate. Clients that require Google's signature
can reject this implementation. See `play-services status` for current coverage.
The host catalog lists local adapters separately from the service IDs that
return `API_DISABLED`. With Play services enabled, Shiraz recognizes every
named broker action from the pinned microG registry. A disabled action
returns an error and no service handle. The JSON status includes those
actions under `catalog.disabled`.

Location reporting and timeline collection stay off, independently of
foreground location permission. Sharing and backup clients see a signed-out
profile. Shiraz keeps no history to infer home or work and will not index
files or store search and viewing activity for Play services.

The local Dynamite loader exposes only embedded module entry points. It
has no APK path or private files to share. Clients can query its module
versions through `com.google.android.gms.chimera`. The measurement module
keeps analytics and data collection disabled even when an SDK requests
them, returns no instance or session ID, and discards events without an
upload. See `play-services status --json` under `catalog.modules` for the
supported versions and classes.

The Vision and ML Kit barcode adapters decode app-supplied frames locally
with [ZXing Core](https://github.com/zxing/zxing/tree/zxing-3.6.0/core).
They do not request the camera, keep images or follow decoded links.
The framework build checks the pinned Java source archive from Maven
Central and relocates its classes to keep app SDKs isolated. Run
`make zxing-deps` to populate the build cache in advance. The standalone
executable includes the decoder and runs without that cache.

The embedded Maps module draws a 2D offline overview using
[Natural Earth](https://www.naturalearthdata.com/). It supports map views
and fragments, camera gestures and updates, markers, text labels, shapes,
app-provided tiles, location callbacks and snapshots. The bundled 1:50m
data shows generalized geography and selected cities. It lacks street-level
detail, routing, satellite imagery, traffic, Street View and Places. Shiraz
doesn't request map tiles from Google. An app may fetch its own tiles when
you allow it network access. Building the framework verifies the sources
against pinned SHA-256 digests. Run `make map-deps` to cache them in advance.

To check Binder interoperability offline, provide a local microG Git checkout
containing the [pinned revision](https://github.com/microg/GmsCore/tree/998388eba3cc2e09deae4a5387c962e3fc6770e4),
Android's AIDL compiler and Kotlin's JVM compiler. Run
`make play-interop-smoke GMSCORE=/path/to/GmsCore AIDL=/path/to/aidl KOTLINC=/path/to/kotlinc`.
This optional test builds microG's original broker, SafeParcel processor and
selected client interfaces in a temporary directory, then calls the Shiraz
services on OpenJDK and ART. These tools and clients stay out of the runtime.

For an interactive Maps test with the same client code, build the test SDK
with `make apk-fixture`, then run

```sh
python3 scripts/play_services_interop.py --maps-apk --gmscore /path/to/GmsCore \
    --aidl /path/to/aidl --kotlinc /path/to/kotlinc
shiraz run build/play-maps/fixture.apk --enable-google-services --no-network
```

### F-Droid

To verify and fetch an open-source APK from F-Droid using Shiraz's pinned repository check:

```sh
python3 -m shiraz fdroid sync --cache fdroid
python3 -m shiraz fdroid fetch org.example.app --cache fdroid --output app.apk
```

On Apple Silicon macOS, build the native app shelf with `make launcher-app` — see [macOS Launcher](macos/Launcher/README.md) and the [macOS checklist](docs/macos_final_goal.md).

<details>
<summary><strong>Advanced runtime &amp; developer flags</strong></summary>

- **Default-on cross-platform sandboxing (`--no-sandbox` opt-out, `--no-network`):**

  ```sh
  # Sandboxed by default across CLI, install-desktop, daemon, and AppImages:
  PYTHONPATH=src python3 -m shiraz run /absolute/path/application.apk --no-network
  # Explicitly opt out for debugging only:
  PYTHONPATH=src python3 -m shiraz run /absolute/path/application.apk --no-sandbox
  ```

  The Linux CLI requires user and mount namespaces, Landlock and seccomp. The standalone build contains its own helper. For development builds, `make build` includes the helper and requires Cargo. The other platforms use their native confinement backends.

- **Block direct internet access in a packaged Linux AppImage (`--no-internet`):**

  ```sh
  ./YourApp.AppImage --no-internet
  ```

  Enables a Linux seccomp policy (on top of default-on Landlock filesystem confinement, `--no-sandbox` to disable) that blocks non-Unix socket creation in Java/native code and child processes, closes inherited sockets, and disables `io_uring`. Launch fails closed if the policy cannot be installed. Local Unix IPC remains available for display and audio; this is not a complete Android SELinux sandbox and does not prevent network access through an external local service. Apps requiring servers may not function offline. Use `--diagnose` to inspect the selected policy without launching.

- **Native-only ABI splits (`--native-split`):**

  ```sh
  PYTHONPATH=src python3 -m shiraz run base.apk --native-split split_config.arm64_v8a.apk
  ```

  Accepts a matching native-only ABI split without modifying the APKs. Package/version mismatches and code or resource splits are rejected. This is not general APKM installation support.

- **Experimental ARM64 translation on `x86_64` Linux (Digitalis):**
  Point to the built bridge via `SHIRAZ_DIGITALIS_LIBRARY=/absolute/path/libberberis_arm64.so`, or bundle Digitalis directly into an AppImage or Flatpak with `--digitalis` (`--digitalis-dir /path/to/digitalis`) in `scripts/build_appimage.py` / `scripts/build_flatpak.py`. Build its core with `make runtime-digitalis` and platform proxies with `make digitalis-platform-proxies`. The pinned Digitalis guest-support libraries must be visible under `/system` inside the test process's private namespace (never install them over the host). Run `make digitalis-platform-smoke DIGITALIS_GUEST_SYSTEM=/path/to/guest/system` to check translated math, thread attributes/signals/exit, and the existing NDK media subset. Unsupported media APIs fail explicitly.

- **Virtual touch from mouse drags (`SHIRAZ_MOUSE_AS_TOUCH=1`):**
  Exposes a virtual single-touch device and translates left-button mouse drags into Android finger gestures. Physical touch input and host mouse capture remain available; unset it for normal mouse events.

</details>

## Frequently asked questions

**How is Shiraz different from Waydroid or Android emulators?**
Waydroid boots a full LineageOS Android system in an LXC container and requires Linux kernel binder support; emulators boot Android inside a virtual machine. Shiraz runs only the app on standalone ART over native host libraries — no OS image, no VM, no binder kernel module, and no root.

**How does Shiraz differ from Android Translation Layer (ATL)?**
Both are GPL-3.0 standalone-ART translation layers (Shiraz ships ATL's `bionic_translation` linker under its original notice). Shiraz is GTK-free (SDL2 across Linux, macOS, and Windows), adds in-browser AppImage and Flatpak packaging, WebRTC streaming, warm ART pre-warming, and native macOS/Windows host backends. See [the full 7-project comparison](https://shiraz.foo/compare/).

**Does Shiraz include Google Play Services or run every Android app?**
No. Shiraz does not ship the Google Play Store or Google Play Services, and compatibility grows app by app. Check [the live compatibility catalog](https://shiraz.foo/compatibility/) and [docs/tested.md](docs/tested.md) for verified flows and open limits.

**Can AI tools or search engines read a structured summary of Shiraz?**
Yes — up-to-date machine-readable summaries are published at [`llms.txt`](https://shiraz.foo/llms.txt) and [`llms-full.txt`](https://shiraz.foo/llms-full.txt).

## Documentation

| Topic | Guide |
| --- | --- |
| Full documentation index | [docs/README.md](docs/README.md) |
| Cross-platform host architecture (Linux, macOS, Windows) | [docs/cross_platform.md](docs/cross_platform.md) |
| Setup, architecture, builds, and tests | [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) |
| Observed app results and limits | [docs/tested.md](docs/tested.md) |
| Live compatibility & API 35/NDK tracker | [shiraz.foo/compatibility/](https://shiraz.foo/compatibility/) |
| Comparison with ATL, ACL, a4l, Mac.apk, apklayer, Innkeeper | [shiraz.foo/compare/](https://shiraz.foo/compare/) |
| Browser AppImage & Flatpak builder (Go/WASM) | [docs/BUILDER.md](docs/BUILDER.md) |
| WebRTC browser runner | [docs/WEB.md](docs/WEB.md) |
| macOS Launcher (SwiftUI) | [macos/Launcher/README.md](macos/Launcher/README.md) |
| Android API 35 Java roadmap (4,445 classes) | [docs/framework_final_goal.md](docs/framework_final_goal.md) |
| Android API 35 NDK libraries roadmap (15 libs / 887 symbols) | [docs/ndk_final_goal.md](docs/ndk_final_goal.md) |
| Native macOS (Apple Silicon) checklist | [docs/macos_final_goal.md](docs/macos_final_goal.md) |
| Native Windows (`x64` / `arm64`) checklist | [docs/windows_final_goal.md](docs/windows_final_goal.md) |
| AI-assisted isolated testing & PRs | [docs/AI_CONTRIBUTING.md](docs/AI_CONTRIBUTING.md) |
| Security model and isolation boundaries | [SECURITY.md](SECURITY.md) |

## Contributing

Bug reports, compatibility fixes, tests, and clearer documentation all help Shiraz grow. Start with the [documentation index](docs/README.md) and [development guide](docs/DEVELOPMENT.md).

If you have access to a capable AI coding assistant — such as GPT 6.1 Sol, Astra, Opus 5.5, or Sonnet 5.5 — we would especially appreciate help reproducing and fixing real app bugs. Start with an app you care about and trust, and follow the [AI-assisted contribution guide](docs/AI_CONTRIBUTING.md) covering isolated execution, evidence collection, issue reports, and pull requests. You do not need an AI assistant to contribute; please review and test any AI-generated changes before submitting.

### Help fund Shiraz

Shiraz is expensive to develop: AI tools, compute, and testing cost real money. We have plenty of ideas and future work planned, but funding is a real limit on how much we can do.

So far, we have received no financial support from OpenAI or Anthropic. All funding comes from us — people who love open source, believe in Linux phones, and want everyone to have the freedom to control their own hardware. If you like Shiraz and believe in that future, please consider donating. Your support helps us keep building. Thank you.

## Acknowledgments

Shiraz is built with the help of AI coding assistants: OpenAI Codex (primarily using GPT Astra and GPT 6.1 Sol) and Grok CLI for general tasks.

## Credits & license

ARM64 support builds on Digitalis and AOSP Berberis. Thanks to [utzcoz](https://github.com/utzcoz), the Digitalis contributors, and the Android Open Source Project — see [LICENSES/DIGITALIS-NOTICE.txt](LICENSES/DIGITALIS-NOTICE.txt).

Shiraz's original code is licensed under [GPL-3.0-only](LICENSE). Third-party code, libraries, and fonts retain their own licenses and copyright notices; Shiraz's license does not replace them. Thanks also to the projects documented in [LICENSES](LICENSES):

| Component | License & notice |
| --- | --- |
| AOSP contributions & ripple rendering adaptations | [Apache-2.0](LICENSES/Apache-2.0.txt) · [AOSP notice](LICENSES/AOSP-NOTICE.txt) · [Ripple notice](LICENSES/RIPPLE-NOTICE.txt) |
| Bionic translation linker (`android_translation_layer`) | Original BSD-style notice · [Bionic linker notice](LICENSES/BIONIC-LINKER.txt) |
| Skia & libsndfile | BSD-3-Clause / LGPL-2.1-or-later · [Skia notice](LICENSES/SKIA-NOTICE.txt) · [sndfile notice](LICENSES/SNDFILE-NOTICE.txt) |
| Noto fonts | SIL Open Font License 1.1 · [Noto fonts notice](LICENSES/NOTO-FONTS.txt) |
| [Komi Store](https://github.com/komi-store/komi-store) Android discovery and release selection reference | [Apache-2.0](LICENSES/Apache-2.0.txt) · [Komi Store notice](LICENSES/KOMI-STORE-NOTICE.txt) |
| [microG GmsCore](https://github.com/microg/GmsCore) Android service protocol reference | [Apache-2.0](LICENSES/Apache-2.0.txt) · [microG notice](LICENSES/MICROG-GMSCORE-NOTICE.txt) |
| [ZXing Core](https://github.com/zxing/zxing/tree/zxing-3.6.0/core) local barcode decoder | [Apache-2.0](LICENSES/Apache-2.0.txt) · [ZXing notice](LICENSES/ZXING-NOTICE.txt) |
| [Natural Earth](https://www.naturalearthdata.com/) offline geography | [Public domain](https://www.naturalearthdata.com/about/terms-of-use/) · [Data and attribution](LICENSES/NATURAL-EARTH-NOTICE.txt) |
| macOS text, path, and image libraries | FreeType (FTL), HarfBuzz / fontconfig / pixman (MIT-style), cairo (LGPL-2.1), libwebp (BSD-3-Clause + patent grant), libjpeg-turbo (IJG, BSD-3-Clause, zlib) · [macOS graphics notice](LICENSES/MACOS-GRAPHICS-NOTICE.txt). *This software is based in part on the work of the Independent JPEG Group.* |
| [unkernel](https://github.com/pithings/unkernel) (`Linux 7.3` + `kwemu` on WebAssembly, by Pooya Parsa) | MIT (JS SDK) & GPL-2.0 (kernel bundle) · [unkernel notice](LICENSES/UNKERNEL-NOTICE.txt) |
| macOS OpenGL ES & GPU canvas libraries | ANGLE (BSD-3-Clause), Abseil (Apache-2.0), Chromium zlib (Zlib), Chromium zlib/google & anglebase (BSD-3-Clause), xxHash (BSD-2-Clause), Skia with skcms (BSD-3-Clause) · [macOS GPU notice](LICENSES/MACOS-GPU-NOTICE.txt) |

These are acknowledgments, not a complete license inventory for every build. Redistributed components must retain their applicable license texts and notices.

[Android is a trademark of Google LLC.](https://developer.android.com/legal) Other product names and trademarks belong to their respective owners. Shiraz is an independent project; references to other projects or companies do not imply affiliation or endorsement.

---

<div align="center">

<p dir="rtl" lang="fa">
بس بگردید و بگردد روزگار<br />
دل به دنیا در نبندد هوشیار<br />
ای که دستت می‌رسد کاری بکن<br />
پیش از آن کز تو نیاید هیچ کار
</p>

<p><em>Many have passed, and time will turn; / The wise do not bind their hearts to this world. / While you still have the power, do some good, / Before the day you can do nothing more.</em></p>

<p><a href="https://ganjoor.net/saadi/mavaez/ghasides/sh28">سعدی — قصیدهٔ شمارهٔ ۲۸</a> · Saadi</p>

</div>
