# Shiraz Companion Surfaces, Build System, Packaging, CI & Verification

Technical specification for Shiraz `0.363.2` ([VERSION](../../VERSION)) covering the browser Go/WASM APK-to-Linux packager, the Go/WebRTC streaming server, the macOS SwiftUI launcher, the SvelteKit landing site, the GNU Make / Nix build graph, desktop packaging formats, GitHub Actions CI gates, lint tooling, and the automated verification stack. User-facing operation is documented in [BUILDER.md](../BUILDER.md) and [WEB.md](../WEB.md).

---

## 1. Scope & Architecture

Shiraz's companion and delivery layer wraps the core Python CLI (`python3 -m shiraz`), standalone ART (`dalvikvm`/`dex2oat`), and host native bridges (`libandroid.so`, `libshiraz-jni.so`, `libshiraz-gpu.so`, etc.) into distributable desktop packages, browser-hosted experiences, and automated CI quality/release pipelines.

```mermaid
flowchart TD
    subgraph Build["Build & Bootstrap (Makefile + mk/ + flake.nix)"]
        MK["Makefile & mk/*.mk"] -->|"bootstraps"| DEPS["scripts/bootstrap_*.py -> .local/, .deps/, context/"]
        MK -->|"compiles"| NAT["Host libs: build/*.so, build/macos/*.so, build/windows/*.dll"]
        MK -->|"javac + dx"| FW["build/shiraz-framework.jar & framework-res.apk"]
    end

    subgraph LinuxPkg["Linux Packaging & Browser Builder"]
        NAT & FW --> APPI["scripts/build_appimage.py -> dist/*.AppImage"]
        NAT & FW --> FLAT["scripts/build_flatpak.py -> dist/*.flatpak"]
        APPI -->|"AOT=0 strip"| TMPL["make_runtime_template.py + go-wasm/launcher"]
        TMPL -->|"make_browser_base.py"| ABASE["Shiraz-Browser-Base-*.AppImage"]
        FLAT -->|"AOT=0 + make_flatpak_base.py"| FBASE["Shiraz-Flatpak-Base-*.flatpak-base (SHIRAZFP)"]
        WASM["go-wasm/*.go -> shiraz-assemble.wasm"] --> SITE["landing/ SvelteKit + Builder.svelte"]
        ABASE & FBASE --> SITE
        DEB["packaging/prepare_deb_python.py + build_deb.py"] --> DEBOUT["shiraz-web_*_amd64.deb"]
    end

    subgraph Companions["Interactive Companion Surfaces"]
        WEB["go-server/ (shiraz-web + cmd/observe)"] -->|"WebRTC VP8 + 'control' DC"| SHIRAZ["shiraz run (SHIRAZ_LIVE_INPUT / SNAPSHOT)"]
        MACL["macos/Launcher (SwiftUI + LauncherCore)"] -->|"posix_spawn / SharedHostClient / SHZF mmap"| SHIRAZ
    end

    subgraph Verify["CI & Verification"]
        LINT["scripts/lint.py + commit_guard.py + version.py"]
        TESTS["1,287 unittest cases + 204 *_smoke.py + 239 API Probe + C/C++/Go/Swift"]
    end
```

---

## 2. File & Module Inventory

| Path | Role | Key Entrypoints / Symbols |
|---|---|---|
| [go-wasm/main.go](../../go-wasm/main.go) | Go/WASM JS bridge & AppImage overlay assembler | `jsAssemble`, `jsBuildStandalone`, `jsBuildFromApk`, `jsBuildFlatpakFromApk`, `jsInspectApk`, `baseArchitecture` |
| [go-wasm/manifest.go](../../go-wasm/manifest.go) | In-browser binary `AndroidManifest.xml` & metadata compiler | `parseBinaryXML`, `inspectAPK`, `foregroundServiceType`, `emitFilters`, `emitMeta` |
| [go-wasm/resources.go](../../go-wasm/resources.go) | In-browser `resources.arsc` parser, flag & icon resolver | `readResourceTableFromZip`, `selectManifestFlag`, `normalizeManifestFlags`, `resolveResourceIconPNG` |
| [go-wasm/flatpak.go](../../go-wasm/flatpak.go) | In-browser `.flatpak-base` parser & `.flatpak` emitter | `parseFlatpakBase`, `buildFlatpakFromApk`, `flatpakAppID`, `flatpakMetadataINI` |
| [go-wasm/ostree.go](../../go-wasm/ostree.go) | Pure-Go OSTree static-delta & commit serializer | `deltaPartBuilder`, `buildSuperblock`, `ostreeFileChecksum`, `ostreeDirtreeBytes` |
| [go-wasm/gvariant.go](../../go-wasm/gvariant.go) | Canonical GLib GVariant binary encoder | `gvTuple`, `gvArray`, `gvDictEntry`, `gvVariant` |
| [go-wasm/android_attributes.go](../../go-wasm/android_attributes.go) | Generated/mirrored Android `0x0101xxxx` attribute ID map | `androidAttributeNames` |
| [go-wasm/launcher/main.go](../../go-wasm/launcher/main.go) | Self-extracting AppImage overlay launcher (`SHIRAZ01`) | `payload`, `mirror`, `overlay`, `run` |
| [go-wasm/verify_kit.cjs](../../go-wasm/verify_kit.cjs) | Node CI verification harness for WASM AppImage & Flatpak | `shirazBuildFromApk`, `shirazBuildFlatpakFromApk` |
| [go-server/main.go](../../go-server/main.go) | HTTP portal, APK upload, process runner, live-input sink | `main`, `upload`, `acceptRun`, `savedLogs`, `sendInput`, `sdlKey` |
| [go-server/webrtc.go](../../go-server/webrtc.go) | Pion WebRTC VP8 streamer & `control` data channel | `webrtcAnswer`, `streamVideo`, `ffmpegCommand`, `readPPMPixels` |
| [go-server/attach.go](../../go-server/attach.go) | External supervisor session attachment & heartbeat watcher | `attachSession`, `refreshAttached`, `attachedAlive` |
| [go-server/library.go](../../go-server/library.go) | Local API Probe & compatibility corpus launcher | `apps`, `library`, `launchLibrary` |
| [go-server/page.go](../../go-server/page.go) | Embedded single-page dark UI (phone stage + logs tab) | `page` |
| [go-server/cmd/observe/main.go](../../go-server/cmd/observe/main.go) | CLI WebRTC observer (writes IVF video, pipes JSON stdin) | `run` |
| [macos/Launcher/Package.swift](../../macos/Launcher/Package.swift) | SwiftPM manifest (`swift-tools-version:6.4`, macOS 27+) | `LauncherCore`, `ShirazLauncher`, `LauncherCoreTests` |
| [macos/Launcher/bundle.sh](../../macos/Launcher/bundle.sh) | Builds release `Shiraz Launcher.app` with icons & ad-hoc sign | `ShirazLauncher`, `Info.plist` (`org.shiraz.launcher`) |
| [macos/Launcher/Sources/LauncherCore/](../../macos/Launcher/Sources/LauncherCore/) | Pure-Foundation models, F-Droid, process & IPC clients | `ProcessRunner`, `SharedHostClient`, `EmbedPaths`, `FrameReader`, `LiveInputWriter`, `RuntimeCommand` |
| [macos/Launcher/Sources/ShirazLauncher/](../../macos/Launcher/Sources/ShirazLauncher/) | SwiftUI views (Home, Library, Catalog, Embedded Stage) | `LauncherApp`, `LauncherModel`, `HomeView`, `EmbeddedApps` |
| [landing/](../../landing/package.json) | Svelte 5 / SvelteKit 3 static site & integrated Builder | `Builder.svelte`, `prepare-assets.mjs`, `check-compatibility.mjs`, `tests/site.spec.js` |
| [Makefile](../../Makefile) & [mk/](../../mk/) | Top-level build graph & OS/subsystem includes | `build`, `test`, `check`, `appimage`, `flatpak`, `api-probe-*`, `mk/{darwin,darwin-zero-copy,windows,ndk,network,pending-intent,launcher,api-probe,lint}.mk` |
| [flake.nix](../../flake.nix) | Pinned `nixpkgs` devShell (`x86_64-linux`, `aarch64-linux`) | `devShells.*.default` |
| [packaging/](../../packaging/) | Native Linux AppRun, seccomp, desktop installer, `.deb` builder | `app_run.cpp`, `desktop_install.h`, `offline.h`, `AppRun`, `shiraz-flatpak-run`, `build_deb.py`, `prepare_deb_python.py` |
| [scripts/](../../scripts/) | 336 tooling scripts (25 `bootstrap_*`, 14 `build_*`, 4 `audit_*`, 204 `*_smoke.py`) | `build_appimage.py`, `build_flatpak.py`, `ostree_bundle.py`, `build_macos_app.py`, `build_windows_app.py`, `lint.py`, `ci_version.py`, `commit_guard.py` |
| [.github/workflows/](../../.github/workflows/) | 5 CI/CD workflows (lint, native, cross-platform, release, Pages) | `quality.yml`, `browser-appimage.yml`, `cross-platform.yml`, `macos.yml`, `pages.yml` |
| [tests/](../../tests/) | Unit, native, Java, and Android API Probe verification suites | `162` `test_*.py` (`1,287` cases), `44` root C/C++, `34` `native/`, `214` `darwin/`, `2` `win32/`, `416` `java/`, `tests/api-probe/catalog.json` (`239` checks) |

---

## 3. Detailed Specifications

### 3.1 Build System (`Makefile`, `mk/*.mk`, `flake.nix`)

- **Core Linux targets (`Makefile`)**:
  - `make deps` → `scripts/bootstrap_sdl.py` (local SDL2 into `.local/`).
  - `make runtime-sources` / `runtime-bridges` / `runtime-art` / `runtime-resources` / `runtime-xml` / `runtime-network` / `runtime-speech` / `runtime-memory` → `scripts/bootstrap_runtime.py` (clones pinned AOSP/ART/Bionic sources into `context/`, applies `patches/art-*.patch`, builds `context/art_standalone/out/host/linux-x86`).
  - `make framework` → `scripts/build_framework.py`: compiles `java/**/*.java` + generated `RuntimeVersion.java` & `FrameworkAttributeNames.java` (`javac --release 8`, plus `-source 8 -target 8` for 4 Java-9 shim files and `optional-java/icu-inner-overlay`), runs `dx --dex --core-library --multi-dex --min-sdk-version=27`, and writes 4-byte-aligned `ZIP_STORED` shards into `build/shiraz-framework.jar`.
  - `make build` produces: `build/libshiraz-host.so`, `build/libshiraz-warm-pool.so`, `build/shiraz-preview`, `build/libandroid.so` (+ symlinks `libandroid.so.0`, `libnativewindow.so`), `build/libEGL_shim.so` (+ `libEGL.so.1`), `build/libshiraz-jni.so`, `build/shiraz-framework.jar`, `build/libshiraz-resources.so`, `build/libshiraz-text.so`, `build/framework-res/framework-res.apk`, `build/libshiraz-audio.so`, `build/libshiraz-sqlite.so`, `build/libshiraz-notifications.so`, `build/libshiraz-bitmap.so`, `build/libshiraz-image.so`, `build/libshiraz-path.so`, `build/libshiraz-speech.so`, `build/libshiraz-capture.so`, `build/libshiraz-playback.so`, `build/libshiraz-gpu.so` (Skia Ganesh GL), `build/libjnigraphics.so`, `build/libshiraz-android-fonts.so`, `build/libshiraz-android-process.so`, `build/libshiraz-gles1.so`, `build/libshiraz-gles2.so`, `build/libvulkan.so`, `build/libshiraz-power.so`, `build/libshiraz-location.so`, `build/libshiraz-trust.so`.
  - `make ndk-build` builds the 15-library API 35 NDK set (`NDK_LINUX_LIBS` in [mk/ndk.mk](../../mk/ndk.mk), including `libmediandk.so`, `libsync.so`, `libOpenSLES.so`, `libaaudio.so`, `liblog.so`, `libicu.so`, `libamidi.so`, `libcamera2ndk.so`, `libOpenMAXAL.so`, `libbinder_ndk.so`, `libneuralnetworks.so`, `libvulkan.so`).
  - `make runtime-digitalis` + `make digitalis-platform-proxies` builds optional experimental ARM64-on-x86_64 Berberis translation (`build/digitalis-host/libberberis_arm64.so` + 8 proxy kinds: `nativewindow`, `egl`, `gles2`, `gles3`, `android_runtime`, `android`, `opensles`, `mediandk`).
- **Included Makefiles (`mk/`)**:
  - `mk/darwin.mk` (included when `uname -s == Darwin`; GNU Make 3.81 compatible): builds `build/macos/*.so` Mach-O dylibs keeping `.so` filenames, links against static graphics archives (`.local/lib/pkgconfig` via `PKG_CONFIG_LIBDIR`) and ANGLE Metal (`libEGL.dylib`, `libGLESv2.dylib`, `libGLESv1_CM.dylib`), and verifies exact JNI symbol exports pre/post-link via `scripts/darwin_jni_exports.py` + `nm -gU` + `-Wl,-exported_symbols_list`.
  - `mk/darwin-zero-copy.mk`: adds IOSurface/MTLSharedEvent zero-copy presentation (`SHIRAZ_EGL_ZERO_COPY=unset|1|0|require`) and `macos-zero-copy-check` gates (`T1`–`T4`, `T9`, `T10`, `H8`).
  - `mk/windows.mk`: MinGW-w64 UCRT64 targets (`build/windows/shiraz-win32-host.dll`, `libaaudio.dll`, `libOpenSLES.dll`, `libvulkan.dll`, `test-*.exe`) plus host-agnostic `cross-platform-native-check` and `sandbox-linux-check`.
  - `mk/launcher.mk`, `mk/api-probe.mk`, `mk/network.mk`, `mk/pending-intent.mk`, `mk/lint.mk` (`lint-dup` report-only PMD CPD with `CPD_MIN_TOKENS=100`).
- **Nix Flake ([flake.nix](../../flake.nix))**: pins `nixpkgs` commit `b6018f87da...` for `x86_64-linux` and `aarch64-linux`, supplying `go`, `jdk17_headless`, `nodejs_22`, `meson`, `ninja`, `patchelf`, `python3`, `uv`, `libunwind`, and exports `SHIRAZ_LIBUNWIND_SO8`.

### 3.2 Native Launcher & Packaging Pipelines

#### Linux AppImage (`scripts/build_appimage.py` + `packaging/app_run.cpp`)
- **Inputs**: `--apk`, optional `--name`, `--no-aot`, `--digitalis`, `--digitalis-dir`.
- **Closure & Bundling**:
  - Stages `build/appimage/<package>.AppDir`. `Libraries.scan()` runs `ldd` on `shiraz-app`, all `RUNTIME_LIBS`, `libOpenSLES.so.1` (aliased to `libOpenSLES.so`), `HOST/lib64/*.so*`, `.local/lib/*.so*`, `dalvikvm`/`dex2oat`, and `python` stdlib `.so` extensions.
  - Copies `DISPLAY_LIBS` plus `dlopen`'d graphics/audio drivers (`libEGL_mesa.so.0`, `swrast_dri.so`, `50_mesa.json`, `alsa-lib`, `pipewire-0.3`, `spa-0.2`, `alsa`, `pipewire`, `X11/xkb`).
  - Renames host `libEGL.so.1` → `libEGL_mesa_host.so.1` and places `libEGL_shim.so` at `libEGL_shiraz.so.1`; rewrites `bionic_translation.cfg` to route `libEGL.so`/`libGLESv2.so`/`libGLESv3.so` to `libEGL_shiraz.so.1` (`package_bionic_libc()` moves `libc_bio.so.0` to `usr/lib/bionic/libc.so` with a relative symlink).
  - If Digitalis is enabled (`x86_64` host + `arm64-v8a`-only APK), extracts `arm64-v8a` libs to `usr/android-lib/` and copies `libberberis_arm64.so` + `libberberis_proxy_*.so` into `usr/lib/digitalis/`.
  - Unless `--no-aot`, `scripts/package_aot.py` runs host `dex2oat` (`--compiler-filter=speed --base=0x70000000 --generate-mini-debug-info`) to emit `usr/art/framework/<isa>/boot*.{art,oat,vdex}` and `usr/share/shiraz/oat/<isa>/{shiraz-framework,original}.{odex,vdex}`.
  - Strips `RPATH` (`patchelf --remove-rpath`) and debug symbols (`strip --strip-unneeded`) on trusted ELFs (preserving `.oat`/`.odex`, `usr/android-lib/`, and `appimagetool`/`runtime`), records `bundle.json` + `files.sha256.json`, packs with pinned `appimagetool 1.9.1` + `type2-runtime 20251108`, and prunes `dist/` to the latest 3 versions per app via `scripts/retain_appimages.py`.
- **Runtime Launcher (`packaging/app_run.cpp` -> `usr/bin/shiraz-app`)**:
  - CLI flags: `--width N` (1–8192, default 720), `--height N` (1–8192, default 1280; max 16M px), `--frames N` (1–1,000,000), `--snapshot /abs/new.ppm`, `--data-dir /abs/dir`, `--sandbox` | `--no-sandbox`, `--no-internet`, `--version`, `--diagnose`, `--help`, or `install` (`packaging/desktop_install.h`: atomically copies AppDir to `XDG_DATA_HOME/shiraz/desktop/<pkg>/<isa>/<ver>-<sha16>` and installs `.desktop` with `X-Purism-FormFactor=Workstation;Mobile;`).
  - Env vars: `SHIRAZ_ART_MODE` (`jit` default | `interpreter`), `SHIRAZ_ART_HEAP_MB` (`128..512`, default `512`), `SHIRAZ_FORCE_SOFTWARE_GL=1`, `SHIRAZ_EGL_LIBRARY`, `SHIRAZ_AUDIO_DEVICE` (auto-defaults to `pipewire` if `$XDG_RUNTIME_DIR/pipewire-0` exists), `SHIRAZ_TRACE_AOT=1`, `SHIRAZ_CHECK_JNI=1`.
  - Isolation: acquires `flock(LOCK_EX|LOCK_NB)` on `<data>/.session.lock`. Outside Flatpak, enables Landlock (`shiraz_sandbox_apply_landlock` in `native/sandbox_linux.cpp`, RO on AppDir + system dirs, RW on `data`, `cache`, `/tmp`, `/dev/shm`, `XDG_RUNTIME_DIR`, snapshot parent; tolerates `-ENOSYS`). `--no-internet` (`packaging/offline.h`) closes inherited sockets and installs a `seccomp-bpf` filter blocking `io_uring_*`, x32 syscalls (`>= 0x40000000`), and `socket`/`socketpair` for domains != `AF_UNIX` (`ENETUNREACH`).
  - Executes `<loader> --library-path <effectiveLibraryPath> dalvikvm ... shiraz.runtime.ActivityRunner`.

#### Linux Flatpak (`scripts/build_flatpak.py` + `scripts/ostree_bundle.py`)
- Derives App ID `io.github.spectre_oss.shiraz.<sanitized_pkg>` (<= 255 chars; truncated with 12-hex SHA-256 suffix if longer).
- Targets `org.freedesktop.Platform/<arch>/24.08` (`DEFAULT_RUNTIME_REPO=https://flathub.org/repo/flathub.flatpakrepo`), stripping 44 `PLATFORM_PROVIDED_LIBS` (`libc.so.6`, `libEGL.so.1`, `libGLESv2.so.2`, `libGL.so.1`, `libwayland-*`, `libX11*`, `libasound.so.2`, `libpulse*`, `libpipewire-0.3.so.0`, `libdbus-1.so.3`, etc.) unless `--bundle-system-libs` is passed.
- Sandbox permissions in `metadata`: `shared=ipc;network;` (or `ipc;` with `--no-internet`), `sockets=wayland;fallback-x11;pulseaudio;`, `devices=dri;`, `filesystems=xdg-run/pipewire-0:ro;`, D-Bus `org.freedesktop.Notifications=talk` and `org.freedesktop.portal.Desktop=talk`.
- Entrypoint [packaging/shiraz-flatpak-run](../../packaging/shiraz-flatpak-run) falls back to system `/lib64/ld-linux-x86-64.so.2` or `/lib/ld-linux-aarch64.so.1` with `/usr/lib/<multiarch>/GL/default/lib` when bundled libc/loader are absent.
- Supports `--pure-python` (`ostree_bundle.py`) emitting a canonical GLib GVariant OSTree static-delta superblock `(a{sv}tayay(a{sv}aya(say)sstayay)aya(uayttay)a(yaytt))` with `flatpak` magic `0xE5890001` and XZ-compressed Part 0 (`comp_byte='x'`).

#### macOS `.app` (`scripts/build_macos_app.py`) & Windows (`scripts/build_windows_app.py`)
- **macOS (`build_macos_app.py`)**: Inspects Mach-O binaries via `otool -L`/`otool -l`, copies non-system dylibs into `Contents/Frameworks/`, rewrites install IDs/deps to `@rpath/<name>`, adds `@executable_path/../Frameworks` (and `@loader_path` on dylibs), converts PNG icons via `sips` + `iconutil`, writes `Info.plist` (`LSMinimumSystemVersion` `15.0`, camera/mic/location usage descriptions), and signs with `codesign --options runtime` + `com.apple.security.cs.allow-jit` (and `com.apple.security.cs.disable-library-validation` automatically when ad-hoc `-` signing with bundled Frameworks).
- **Windows (`build_windows_app.py`)**: Pure-Python PE32/PE32+ import-table parser (`parse_pe_imports`, works cross-OS on Linux/macOS/Windows) resolves non-system DLLs into output dir, wraps a PNG into a 32-bpp `.ico` (`Assets/Shiraz.ico`), writes `shiraz-manifest.json` (SHA-256 inventory + unresolved DLL list), and emits `AppxManifest.xml` (`Windows.Desktop` `10.0.19041.0`–`10.0.26100.0`, `Windows.FullTrustApplication`, `internetClient`, `rescap:runFullTrust`, `location`, `microphone`, `webcam`).

#### Debian Web Package (`packaging/prepare_deb_python.py` + `packaging/build_deb.py`)
- Assembles `shiraz-web_<ver>-1_amd64.deb` (`zstd` level 8) from a built runtime tree + AppDir-extracted private Python/glibc bundle (`/opt/shiraz/python/{bin/python3,lib,cacerts}`).
- Installs systemd unit `shiraz-web.service` running as system user `shiraz:shiraz` (`NoNewPrivileges=true`, `WorkingDirectory=/opt/shiraz`, `XDG_STATE_HOME=/opt/shiraz/data/state`, `ExecStart=/usr/bin/shiraz-web -listen 127.0.0.1:8080`). Declares `Depends: adduser, libc6, systemd, ffmpeg` when `--system-ffmpeg` is used.

### 3.3 Shiraz Builder (Go/WASM & Browser Site)

- **Browser Base Formats**:
  - **AppImage Base** (`make_runtime_template.py` + `go-wasm/launcher` + `make_browser_base.py`): Strips APK, launch props, and desktop metadata; bundles `shiraz-payload-launcher` as `AppRun` target. At runtime, `go-wasm/launcher/main.go` reads the last 48 bytes of `$APPIMAGE`: `[0..32]` SHA-256 of overlay `.tar.gz`, `[32..40]` `uint64_le` overlay size (`0 < size <= 1 GiB`), `[40..48]` magic `"SHIRAZ01"`. It mirrors the mounted AppImage into `$XDG_CACHE_HOME/shiraz-browser-run-*`, unpacks only allowlisted overlay paths (`original.apk`, `launch.properties`, `application.properties`, `shiraz.desktop`, `.DirIcon -> shiraz-icon.svg`, `usr/android-lib/*.so`), and `exec`s the bundled dynamic linker + `shiraz-app`.
  - **Flatpak Base** (`make_flatpak_base.py` -> `.flatpak-base`): Binary header `SHIRAZFP` (8B) + `uint32_le` version (`1`) + `uint32_le` JSON index length (`<= 16 MiB`) + JSON index (`dirmeta_0755_sha256`, `installed_size`, `part0.{compressed_size,uncompressed_size,sha256,objects_b64}`, `files_root`) + raw LZMA-compressed OSTree Part 0.
- **WASM API (`go-wasm/`)**:
  - Compiled with `GOOS=js GOARCH=wasm`; exposes `shirazAssemble`, `shirazBuildStandalone`, `shirazBuildFromApk(base, apk, version)`, `shirazBuildFlatpakFromApk(base, apk, version, {allowNetwork})`, `shirazInspectApk(apk, version, arch?)`.
  - `manifest.go` & `resources.go` mirror Python's `src/shiraz/apk.py`, `android_attributes.py`, `manifest_flags.py`, and `runtime.py`: enforces `<= 100,000` ZIP entries, `<= 768 MiB` uncompressed total, `minSdk <= 27`, enabled `<application>`, launcher activity present, `<= 64` native libs (`<= 256 MiB` each, `<= 512 MiB` total) matching ELF `e_machine` (`62` for `x86_64`, `183` for `aarch64`), resolves `@` boolean/process resource flags via `resources.arsc`, and extracts adaptive-icon foreground or highest-density PNG.
  - Note: WASM `part1` is emitted uncompressed (`comp_byte = 0`) to avoid browser-side LZMA encoding overhead.
- **SvelteKit Site (`landing/`)**:
  - `landing/scripts/prepare-assets.mjs` compiles `go-wasm` (unless `SHIRAZ_PREBUILT_WASM=1`), renders Open Graph/touch PNGs via `sharp`, updates `llms.txt`/`llms-full.txt` via `build-seo.mjs`, and fetches checksum-pinned `media-1` video/poster (`SHIRAZ_OFFLINE=1` skips network).
  - `landing/scripts/check-compatibility.mjs` validates `compatibility.json`, `android-inventory.json`, `android-support.json`, `ndk-inventory.json`, `host-platforms.json`, `tests/api-probe/catalog.json` parity, and SEO files.
  - `Builder.svelte` fetches `release.json`, checks exact `base_file` naming, `base_size`, and `crypto.subtle.digest('SHA-256')` before invoking WASM, or accepts a local `.AppImage`/`.flatpak-base`.
  - `scripts/package_browser_site.py` enforces `MAX_PAGES_SITE_BYTES = 850 MiB` and packages `dist/Shiraz-Browser-Builder-<ver>.zip` (standalone `demo.html` + WASM + Manrope font, no base image).

### 3.4 Shiraz Web (`go-server/`)

- **CLI Flags**: `-listen` (default `127.0.0.1:8080`), `-root` (default `..`), `-attach-session` (disables `/upload`, switches to external supervisor observation).
- **HTTP Endpoints**:
  - `GET /`: embedded HTML/CSS/JS portal (`page.go`, `Cache-Control: no-store`).
  - `POST /upload`: single-file `.apk` multipart upload (`<= 256 MiB`), validates `AndroidManifest.xml` + `classes.dex`, runs `python3 -m shiraz run <path>` in its own process group (`Setpgid: true`) with `SDL_VIDEODRIVER=dummy`, `SDL_RENDER_DRIVER=software`, `SHIRAZ_PRESENT_SNAPSHOT=<dir>/frame.ppm`, `SHIRAZ_LIVE_INPUT=<dir>/input.txt`, 30-minute timeout, single active run mutex.
  - `GET /apps` & `POST /apps/{id}/run`: lists `Android API Probe` (`id="probe"`) plus `config/compatibility-apks.json` entries (`id="corpus-N"` under `context/apks/`); `POST` requires `X-Shiraz-Launch: 1`.
  - `GET /logs`: returns `runner.log`, `stdout.log`, `stderr.log` from `build/runs/<apk_sha256>/` modified after run start.
  - `POST /webrtc`: validates `Origin == http(s)://<Host>`, negotiates SDP Offer/Answer via `pion/webrtc/v4` (`iceServers: []`, 15s ICE gathering timeout, 45s un-connected peer reap).
- **Media & Control Wire Format (`webrtc.go`, `attach.go`)**:
  - **Video track**: `MimeTypeVP8` (`"phone"`/`"shiraz"`). Polls `frame.ppm` every 100 ms (`360x640` `P6` raw RGB24, falling back to black frames) and pipes to FFmpeg (`SHIRAZ_FFMPEG` → `.local/system-codecs/usr/bin/ffmpeg` → `PATH` `ffmpeg`) with `-c:v libvpx -deadline realtime -cpu-used 8 -b:v 900k -g 30 -f ivf pipe:1`.
  - **DataChannel `"control"`**: server→client JSON events `{"type":"mode|app|status|log|error","message":"..."}`; client→server JSON commands (`<= 1024 B`): `fingerdown|fingermove|fingerup` (`x,y in [0,1]` → `<action> 0 <x> <y> 1`), `tab`, `back` (`Escape`), `enter` (`Return`), `text` (`1..30` bytes, no `\n\r\x00`), `keydown|keyup` (`sdlKey` map), `portrait` (`resize 360 640`), `landscape` (`resize 640 360`), `stop` (`close`). Enforces `O_NOFOLLOW`, regular file check, `<= 90,000` commands, `<= 7 MiB` input file size.
  - **Attached mode (`attach.go`)**: polls `<dir>/active` every 1s; requires regular non-symlink file with mtime age in `[-1s, 15s)`.
  - **CLI Observer (`go-server/cmd/observe/main.go`)**: flags `-url`, `-video` (default `capture.ivf`), `-duration` (default `30s`); writes RTP VP8 packets via `ivfwriter` and forwards stdin JSON lines over `"control"`.

### 3.5 macOS SwiftUI Launcher (`macos/Launcher/`)

- **Modules**: `LauncherCore` (zero UI imports) and `ShirazLauncher` (SwiftUI + minimal `AppKit` window activation / `NSViewRepresentable`).
- **Import & Library**: stores APKs in `~/Library/Application Support/Shiraz Launcher/apps/<pkg>/app.apk` (override via `SHIRAZ_LAUNCHER_LIBRARY`), inspects via `python3 -m shiraz inspect|label|icon|metadata|signer`, generates `package.properties`, rejects non-`arm64-v8a` native-only APKs, and syncs/fetches F-Droid `index-v1.jar` (`fdroid sync|fetch`).
- **Process & Shared-Host Control**:
  - `ProcessRunner` spawns via `posix_spawn` with `POSIX_SPAWN_SETPGROUP | POSIX_SPAWN_CLOEXEC_DEFAULT`, terminating process groups via `SIGTERM` then `SIGKILL` after grace period.
  - `SharedHostClient` actor speaks newline-delimited JSON (`<= 4096 B` request, `<= 131072 B` reply, `protocol == 1`) over stdin/stdout to `python3 -m shiraz serve-session`, supporting `start`, `stop`, `identity`, `retire`, `quiesce`, `resume`, `status`, `shutdown`.
  - `EmbedChannel` (`EmbedPaths`, `FrameReader`, `LiveInputWriter`): manages `0700` dir with `0600` `input` (`8 MiB` cap, `LiveCommand` syntax matching `include/shiraz/live_input.hpp`) and `frame` (`SHZF` magic `0x465A4853`, version `1`, `4096 B` header + up to `16M * 4 B` BGRA pixels, `flock(LOCK_SH)` consumer sync).

### 3.6 CI/CD, Versioning & Lint Gates

| Workflow | Trigger | Jobs & Key Gates |
|---|---|---|
| [quality.yml](../../.github/workflows/quality.yml) | PR, push `main`, dispatch | `lint` (`make init` + `make lint-ci BASE=...` + `unittest test_*.py` + `bear` + `make lint-cpp` on `test-compositor`/`test-pointer`); `go` (`go vet` + `go test` on `go-server`, `go-wasm` via `run_wasm_test.py`, `go-wasm/launcher`); `web` (`landing run check`, report-only `format:check`). |
| [browser-appimage.yml](../../.github/workflows/browser-appimage.yml) | Push `main`, dispatch | `version` (`scripts/ci_version.py --apply` GraphQL signed commit bump); `build` matrix (`ubuntu-24.04` x86_64, `ubuntu-24.04-arm` aarch64: `nix develop`, `make deps runtime-sources bootstrap-patch-check runtime-art dx-method-handles-check build android-tls-smoke apk-fixture appimage flatpak`, Weston headless Wayland smoke, WASM + `verify_kit.cjs` + `flatpak_smoke.py`, plus `amd64` `.deb` build & Debian 12/13 Docker install/systemd/ld.so/HTTP smoke); `publish` (`package_browser_site.py` + GitHub prerelease). |
| [cross-platform.yml](../../.github/workflows/cross-platform.yml) | PR, push `main`, dispatch | `linux`, `macos` (`macos-15`), `windows` (`windows-latest` MSYS2 UCRT64): `cross-platform-native-check`, `sandbox-linux-check`, `windows-check`, `windows-presentation-check`, `build_windows_app.py`, `run_host_os_smoke.py`, cross-platform unit tests. |
| [macos.yml](../../.github/workflows/macos.yml) | PR, push `main`, dispatch | `macos-15` arm64: verifies `SC_PAGESIZE == 16384` and `MAP_JIT` `mmap`, `darwin_linux_guard.py`, `macos-{metal-probe,platform-extras,os-primitives,notifications,location,app-bundle}-check`, compiles `darwin/{video,opus}_codec.cpp`, runs Python `test_*.py`. |
| [pages.yml](../../.github/workflows/pages.yml) | Push `main`, `workflow_run` of prerelease, dispatch | Builds `landing` (`BASE_PATH=/shiraz`), runs `prepare_pages_runtime.py` (downloads latest prerelease bases, verifies SHA-256 & ELF/SHIRAZFP headers), deploys to GitHub Pages. |

- **Commit & Lint Pipeline**:
  - `.githooks/pre-commit`: `commit_guard.py` (blocks `context/`, `.deps/`, `.local/`, `build/`, `dist/`, `data/`, un-allowlisted `docs/`, binaries `>1 MiB`, ELF/ZIP headers, secret regexes, case-colliding paths) → `version.py --check` → `lint.py --staged` (runs in an isolated tempdir snapshot from git index `:path`).
  - `.githooks/commit-msg`: validates Conventional Commit (`feat|fix|perf|docs|build|refactor|chore|test|style|ci`). `make commit MSG="..."` delegates to `scripts/commit.py`; CI `ci_version.py` bumps `VERSION` (`!` or `BREAKING CHANGE` → major, `feat` → minor, else → patch).
  - `scripts/init_lint.py` installs pinned tools in `.local/lint/`: `ruff==0.17.4` (`E4`, `E9`, `F`, 100 cols), `clang-format==23.1.5` (LLVM, 4-space, 100 cols), `clang-tidy==23.1.4` (`clang-analyzer-*`, `bugprone-sizeof-expression`, `bugprone-suspicious-memset-usage`, `bugprone-use-after-move`, `WarningsAsErrors: '*'`), `PMD 7.29.0` (`BrokenNullCheck`, `EqualsNull`, `UnconditionalIfStatement`), `SwiftFormat 0.64.7` (`--lint` against `.swiftformat`), and `gofmt -l`.

### 3.7 Verification & Testing Architecture

- **Python `unittest` suite**: `162` `tests/test_*.py` files totaling `1,287` test cases (`python3 -m unittest discover -s tests -p 'test_*.py'`), covering APK/manifest parsing, WASM parity (`test_wasm_manifest_parity.py`), AppImage/Flatpak/macOS/Windows bundlers, JobScheduler/SyncAdapter/PendingIntent brokers, Digitalis decoder/TLS/relocation invariants (`capstone==5.0.3`), and launcher state machines.
- **Native C/C++ unit & protocol tests**: `44` root `tests/*.{c,cpp}`, `34` `tests/native/*.cpp`, `214` `tests/darwin/` files, `2` `tests/win32/*.cpp` (e.g., `test-compositor`, `test-pointer`, `test-egl-window`, `test-linux-zero-copy`, `test-logind-power`, `test-sandbox-linux`, `os-primitives-test`, `test-win32-guest-elf.exe`).
- **Smoke Harness (`204` `scripts/*_smoke.py` + `416` `tests/java/**/*.java`)**: Exercises framework classes and JNI bridges under both host JVM and standalone ART (`art_smoke.py`, `java_framework_smoke.py`), headless SDL2 presentation (`SDL_VIDEODRIVER=dummy`/`offscreen`), isolated `bwrap` AppImage resize/AOT verification (`appimage_smoke.py`), and `ostree static-delta apply-offline` + `flatpak install/run` (`flatpak_smoke.py`).
- **Android API Probe (`tests/api-probe/`)**: Built with stock Android SDK `aapt2` + `javac` + `d8` (`scripts/build_api_probe.py`, optional `--ndk` builds `libshiraz_api_probe.so` with `-Wl,-z,max-page-size=16384`). [catalog.json](../../tests/api-probe/catalog.json) defines `239` checks (`222` `automatic`, `17` `manual`) across 15 categories (`Network`: 55, `Runtime`: 31, `Graphics`: 31, `UI`: 25, `Storage`: 16, `Resources`: 14, `Native`: 12, `IPC`: 11, `Database`: 11, `System`: 9, `Hardware`: 7, `Crypto`: 6, `Packages`: 4, `Media`: 4, `Lifecycle`: 3). `scripts/compare_api_probe.py` enforces regression detection against `suiteFingerprint`, distinguishing `NOT_RUN` from `SKIPPED`.
- **Static API & Guest Audits (`scripts/audit_*.py`)**:
  - `audit_framework_apis.py`: compares `build/framework/classes` + ART boot JARs against pinned `platform-35_r02.zip`, verifies 4-byte aligned `ZIP_STORED` DEX shards, and regenerates `docs/MISSING_ANDROID_LIBRARIES.md`.
  - `audit_ndk_apis.py`: audits 15 API 35 NDK `.so` libraries via `nm` symbol inspection (`make ndk-audit`).
  - `audit_apk_api_surface.py`: static class-reference coverage check against APKs (explicitly disclaims behavioral proof).
  - `audit_guest_tpidr.py`: Capstone-based bounded reaching-definitions analyzer for ARM64 `TPIDR` guest ELFs.

---

## 4. Platform Behavior & Known Limits

| Dimension | Linux (`x86_64`, `aarch64`) | macOS (`arm64`, Apple Silicon) | Windows (`x86_64` UCRT64) |
|---|---|---|---|
| **Build & Toolchain** | Primary target (`Makefile`, `flake.nix`); full ART, SDL2, Skia Ganesh, Mesa/DRM/Wayland, DBus, ALSA/PipeWire, GStreamer. | `mk/darwin.mk` (GNU Make 3.81); ANGLE Metal + Skia Ganesh; static graphics in `.local/`; `xcode`/Swift 6.4 for `ShirazLauncher`. | `mk/windows.mk` (MSYS2 UCRT64); builds `shiraz-win32-host.dll`, `libaaudio.dll`, `libOpenSLES.dll`, `libvulkan.dll`, and Win32 tests only; no ART build yet. |
| **Packaging** | AppImage (AOT+JIT, Landlock+seccomp), Flatpak (`24.08` runtime), Debian `shiraz-web` `.deb` (`amd64`-only, Debian 12/13). | `build_macos_app.py` (`.app` + `codesign` + JIT entitlement) and `macos/Launcher/bundle.sh`. | `build_windows_app.py` portable dir + `AppxManifest.xml` (MSIX packaging/signing not automated in CI). |
| **Companion Surfaces** | `go-server` (`shiraz-web`), `go-wasm` browser builder (client-side). | `ShirazLauncher` SwiftUI app (`macOS 27` target in `Package.swift`). | None (no native GUI launcher or `go-server` packaging). |

- **Honest Gaps & Explicit Limits**:
  - **Browser WASM memory & format**: `go-wasm` buffers base (`~100+ MiB`), APK, and output simultaneously in JS/WASM heap; `part1` in `.flatpak` is uncompressed (`comp_byte=0`); `go-wasm` targets `AOT=0` JIT-only bases.
  - **Go/WebRTC `shiraz-web`**: Single active run lock, `256 MiB` upload cap, 30-minute run timeout, `127.0.0.1:8080` unauthenticated listener, fixed `360x640` 10 fps VP8 stream (no audio streaming).
  - **macOS `ShirazLauncher`**: Launches still spawn standalone host windows rather than auto-attaching the `EmbedChannel` stage (`SHIRAZ_EMBED_ATTACH` manual testing aid exists); Continue cards lack last-frame previews; vector-drawable icons fall back to monograms; planned controls in `Feature.swift` throw `NotImplementedError`.
  - **CI coverage gaps**: `macos.yml` does not run `swift test` (`make launcher-test`, requires macOS 27 SDK) or full `make macos-runtime-smoke`; `quality.yml` runs `clang-tidy` only on 2 dependency-free targets (`test-compositor`, `test-pointer`) and sets `continue-on-error: true` on Prettier `format:check`; `android-api-probe` builds unsigned without an NDK in default CI.

---

## 5. Refactoring & Rust Migration Notes

- **Duplication & Coupling Pain Points**:
  - **Three-way manifest & resource parser**: `src/shiraz/apk.py` + `manifest_flags.py`, `go-wasm/{manifest,resources,android_attributes}.go`, and `native/resources.cpp` all parse binary XML / `resources.arsc` independently, requiring manual parity tests (`test_wasm_manifest_parity.py`).
  - **Dual OSTree / GVariant builders**: `scripts/ostree_bundle.py` and `go-wasm/{ostree,gvariant,flatpak}.go` duplicate GVariant framing, `SHIRAZFP` headers, and Flatpak INI/metainfo generation.
  - **Build script sprawl**: `Makefile` (1,970 lines) + `mk/darwin.mk` (3,410 lines) + 204 `scripts/*_smoke.py` encode dependency edges, compiler flags, and artifact rules imperatively across Make and Python.
  - **Multi-language process/IPC glue**: `packaging/app_run.cpp`, `go-server/`, `src/shiraz/`, and `macos/Launcher/Sources/LauncherCore/` each implement `application.properties` escaping, `SHIRAZ_LIVE_INPUT` serialization, and `flock`/process-group lifecycle.
- **Proposed Rust Workspace Crate Boundaries** (pure logic vs OS adapters):
  - `shiraz-apk` (`no_std`-friendly / WASM-compatible pure logic): ZIP bounds validation, binary AXML & `resources.arsc` parser, `manifest_flags` selection, `application.properties` escaping, icon resolution. Replaces Python `apk.py`/`manifest_flags.py` AND `go-wasm/{manifest,resources}.go` via `wasm32-unknown-unknown` / `wasm-bindgen`.
  - `shiraz-ostree` (pure logic + optional `lzma` feature): canonical GVariant serializer, OSTree object hashing, `SHIRAZFP` base reader/writer, `.flatpak` static-delta emitter. Unifies `ostree_bundle.py` and `go-wasm/{gvariant,ostree,flatpak}.go`.
  - `shiraz-pkg` (pure binary inspection + thin OS packaging adapters): ELF/Mach-O/PE import closure (`goblin`), AppImage `SHIRAZ01` footer/launcher (`app_run.cpp` + `go-wasm/launcher`), Landlock/seccomp (`sandbox_linux.cpp`, `offline.h`), MSIX `AppxManifest` & macOS `.app` plist/codesign orchestration.
  - `shiraz-web` (Tokio/Axum + `webrtc-rs` / `str0m` + shared-memory PPM/SHZF reader): replaces `go-server` with typed `LiveCommand` framing shared with the runtime.
- **Parity Oracles for Migration**:
  - `tests/test_wasm_manifest_parity.py`, `tests/test_manifest.py`, `tests/test_manifest_flags.py`, `tests/test_apk.py` (exact `application.properties` and `ANDROID_ATTRIBUTE_NAMES` oracle).
  - `tests/test_flatpak_packaging.py` + `scripts/flatpak_smoke.py` (`libglib-2.0` `g_variant_is_normal_form` + `ostree static-delta apply-offline`).
  - `tests/test_appimage.py`, `tests/test_appimage_launcher.py`, `tests/test_build_macos_app.py`, `tests/test_build_windows_app.py`, `tests/test_sandbox.py`.
  - `go-server/*_test.go` + `go-wasm/*_test.go` + `macos/Launcher/Tests/LauncherCoreTests/*.swift` for wire/channel invariants (`SHZF`, `SHIRAZ01`, `control` DataChannel JSON, `SharedHostClient` protocol v1).
