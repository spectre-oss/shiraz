# Abra-Ca Bubble — Godot

## Artifact and environment

- Upstream: [Global Game Jam project](https://globalgamejam.org/games/2025/abra-ca-bubble-0)
  and [published release](https://github.com/SlugFiller/ggj2025/releases/tag/2025-01-31).
- Unchanged artifact: `GGJ2025.apk`, version 1.0.0, version code 1,
  min SDK 21, target SDK 34.
- SHA-256: `1af0c0e8b15fb9ec608119aff9c4612899410532b3b12382eb0458e07ed6e5ee`.
- Manifest identifies Godot 4.3.0.stable. Native libraries are
  `libgodot_android.so` and `libc++_shared.so`, ARM64 only.
- Tested on 2026-10-28 in the separate x86-64 Linux VM, using the optional
   Digitalis/Berberis native bridge in interpreter mode. Initial source baseline
   `4ac6452`; storage milestone `4ad4f13`, followed by the changes below.

## Reproduce, fix, retest

1. The launcher activity enters AndroidX splash-screen setup, then fails because
   `Resources.Theme.getDrawable(int)` is missing. This happens before native
   Godot engine startup, so it does not yet test ARM64 execution or rendering.
2. Added themed drawable lookup through the existing resource loader, preserving
   the selected theme and existing missing-resource errors. Retesting passes
   that call and reaches post-splash theme application.
3. The app's main theme inherits Android's `Theme.Black.NoTitleBar`, which was
   absent from the selected framework resource set. Added that real AOSP style
   and its dependency closure while preserving public resource IDs. The VM
   resource build passes. Retesting passes splash setup and theme application.
4. Godot's filesystem directory access requires the storage-manager service.
   Returning null caused a Kotlin null-cast failure. Added enumeration of Shiraz's
   existing app-scoped primary volume, backed by actual filesystem state. The
   unchanged APK passes this step. Storage regression tests pass on both the
   host JVM and ART, including unavailable storage and symlink escape cases.
5. Native engine loading initially could not locate the APK's bundled
   `libc++_shared.so`. Digitalis deliberately filters host loader variables and
   expects `BERBERIS_GUEST_LD_LIBRARY_PATH`. Shiraz now supplies that variable
   from the extracted app-library directory. The unchanged APK passes dependency
   lookup with the original global linker configuration and original translator.
6. Further loading requires host ABI proxies for OpenSL ES, Android runtime,
   Android NDK, and GLES3 functions. Built the pinned upstream interface/callback
   wrappers on the VM, with Shiraz adapters for resource-library symbol lookup,
   graphics dispatch, and ART file descriptors. The unchanged APK passes those
   library-initialization failures. A subsequent unresolved JNI-to-Android call
   is resolved by explicitly routing asset functions to Shiraz's resource library.
   This does not verify audio playback or game rendering.
7. A separate translator rebuild exposed a C++ standard-library compatibility
   issue and an executable-stack link flag. Both have build fixes; application
   acceptance of that rebuilt translator remains separate from the launcher fix.
8. The rebuilt translator then aborted on unsupported `pthread_create`. Added
   Bionic-to-glibc attribute conversion and Digitalis guest-thread creation,
   join, and detach. An ARM64 fixture passes four concurrent callbacks, distinct
   thread identities, isolated TLS, return values, key destructors, and detached
   completion. The unchanged game gets past this failure.
9. Godot now rejects the device's missing Vulkan capability before creating its
   render view. Its error-reporting path then fails because
   `android.app.AlertDialog.Builder` is missing. Vulkan support is not advertised
   falsely.
10. Added the platform dialog builder and themed title/message colors. The
   unchanged APK now displays a readable Vulkan requirements warning. Tapping
   its visible OK button through normal touch input dismisses the dialog to a
   blank surface; it does not start gameplay. The missing dialog API is fixed,
   while the requested Vulkan rendering path remains unsupported.

`make alert-dialog-builder-smoke` covers independent builder-created dialogs,
button callback ordering, cancellation, dismissal, and dark-theme readability.
The real APK retest verifies the visible warning and touch dismissal separately.

## Thread regression coverage

`make guest-pthread-attributes-smoke` checks host attribute conversion, invalid
flags and stacks, scheduling selection, and preservation of guest input.
`make digitalis-thread-smoke` builds and runs the ARM64 lifecycle fixture with
standalone ART and Digitalis. Use `DIGITALIS_THREAD_OPTIONS` to supply the prepared
ART home, bridge, loader, compiler, and host library directories; see the script's
`--help`. These fixtures supplement the real APK retest above.

**Startup blocked; no game scene or gameplay verified.** Further acceptance
requires engine loading, rendering, and an actual puzzle interaction. No APK
modification or synthetic replacement scene is used.

## Apple Silicon MoltenVK retest (2026-12-05)

Tested unchanged `GGJ2025.apk` (`SHA-256 1af0c0e8b15fb9ec608119aff9c4612899410532b3b12382eb0458e07ed6e5ee`) on Apple Silicon macOS (`0.369.0`, `SHIRAZ_GUEST_LOADER=1`, pinned MoltenVK v1.4.2 `libMoltenVK.dylib`, default `seatbelt-app-sandbox`):

1. `shiraz inspect` initially rejected `<uses-feature android:version="...">` because the APK stores `'1'` and `'4194307'` as binary AXML `TYPE_STRING` (`3`). Fixed `enum_value()` in `src/shiraz/manifest.py` to route `TYPE_STRING` values through its existing strict integer/enum parser (covered by `tests/test_manifest.py`).
2. `shiraz run` passed ART setup, `ContentProvider`, and `GodotApp` startup until `ActivityTasks.launch` rejected `launchMode="singleInstancePerTask"` (`4`). Added `mode == 4` isolated-task support in `java/shiraz/runtime/ActivityTasks.java` (covered by `ActivityLifecycleSmoke` on OpenJDK and ART).
3. On re-run, `GodotApp.onCreate` → `GodotFragment.performEngineInitialization` → `GodotLib.<clinit>` → `System.loadLibrary("godot_android")` executed and resolved **all Vulkan imports** (0 unresolved `vk*` symbols against Shiraz's 370-entry dynamic / 39 static guest Vulkan thunk table), then stopped cleanly at `SHIRAZ_GUEST_LOAD_FAILED reason=unresolved guest symbols: 71` across `libgodot_android.so` and `libc++_shared.so`:
   - 50 OpenGL ES 3.0 functions (`glDrawArraysInstanced`, `glUniform1uiv`, `glTexImage3D`, `glGetUniformBlockIndex`, etc.) linked eagerly in `DT_NEEDED` even when running on Vulkan;
   - 2 NDK asset functions (`AAsset_getLength`, `AAsset_seek`);
   - 19 Bionic `libc`/`libm`/`pthread`/wide-char/POSIX locale `_l` functions (`nextafter`, `setbuf`, `ilogb`, `pthread_gettid_np`, `if_nametoindex`, `mkstemp`, `pclose`, `popen`, `mkfifo`, `ldexpf`, `wcscpy`, `asinf`, `wmemcpy`, `wmemset`, `isdigit_l`, `islower_l`, `isupper_l`, `isxdigit_l`, `tolower_l`, `toupper_l`).

**Startup still blocked at native library symbol resolution; no game scene or gameplay verified yet.** Supporting these 71 non-Vulkan guest symbols is tracked for the next compatibility wave.

## Apple Silicon MoltenVK playable gameplay walkthrough (`0.370.0`, 2026-12-05)

Follow-up guest ELF loader & clock fixes (`fc6dbe90` / `384c93e2` -> `0.370.0`) closed all remaining startup and rendering blockers on Apple Silicon macOS (`SHIRAZ_GUEST_LOADER=1`, pinned MoltenVK v1.4.2, default `seatbelt-app-sandbox`):

1. **All 71 remaining non-Vulkan guest symbols implemented:**
   - Added 49 verified ANGLE `<GLES3/gl3.h>` thunks (`include/shiraz/darwin/guest/guestegl_symbols.inc`, `macos-guest-egl-check`: `typed_gles=154`).
   - Added `AAsset_getLength`, `AAsset_getRemainingLength{,64}`, `AAsset_isAllocated`, and `AAsset_seek{,64}` (`native/darwin/guest/bitmap.cpp`, `macos-guest-asset-check`).
   - Added Bionic `libm` (`asinf`, `nextafter`, `ilogb`, `ldexpf`, `ldexp`), wide-char (`wcscpy`, `wmemcpy`, `wmemset`), validated ASCII `*_l` POSIX locale helpers (`isalpha_l`..`toupper_l`), `if_nametoindex`, `pthread_gettid_np`, `mkfifo`, `mkstemp`, `popen`, `pclose`, and `setbuf`, with regression probes across normal, hardened (`allow-jit`), and sanitized builds.
2. **Bionic 16 KiB RELRO boundary compatibility (`native/darwin/guest/image.cpp`):** Allowed non-executable 4 KiB-aligned `PT_GNU_RELRO` boundary pages shared with mutable `.data`/`.bss` to remain writable while keeping full RELRO-only 16 KiB host pages `PROT_READ` and rejecting executable pages sharing mutable data (`tests/darwin/guest/relro_boundary_fixture.c`, `make macos-guest-shared-page-check`: `relro_boundary_16k=1`).
3. **Readable Linux/POSIX guest clock IDs (`scripts/generate_guest_io.py`, `native/darwin/guest/sync.cpp`):** Added `CLOCK_MONOTONIC_RAW`, `CLOCK_REALTIME_COARSE`, `CLOCK_MONOTONIC_COARSE`, `CLOCK_PROCESS_CPUTIME_ID`, and `CLOCK_THREAD_CPUTIME_ID` for readable `clock_gettime`/`clock_getres` queries (fixing Godot's `USER ERROR: OS CLOCK IS NOT WORKING!` at `drivers/unix/os_unix.cpp:129`), while keeping `pthread_condattr_setclock` and `clock_nanosleep` strict (`make macos-guest-sync-check`: `monotonic_raw=1 boottime=1 boottime_cond_rejected=1`).
4. **Live interactive walkthrough of unchanged `GGJ2025.apk` on `Apple M2 Pro`:**
   - Loaded `libgodot_android.so` (95 constructors, `43,924` `tpidr_el0` sites rewritten) and `libc++_shared.so` (1 constructor) with `0` unresolved symbols; initialized `Vulkan 1.2.357 - Forward Mobile - Using Device #0: Apple - Apple M2 Pro` and `SHIRAZ_OPENSL_OUTPUT rate=44100 channels=2 bits=16` (`SHIRAZ_EGL_SURFACE match=1`, `0` clock errors).
   - Driven live via `SHIRAZ_LIVE_INPUT` + `SHIRAZ_PRESENT_SNAPSHOT` with converted PNG visual verification: Godot splash (`1280×720`) -> tap to Main Menu (*New Game*, *Credits*, *Quit*) -> tap *New Game* to Story Cutscene -> tap into Level 1 puzzle gameplay -> pointer drag/place gesture (`595,78 -> 445,230`, moving glove cursor and bubble) -> tap Pause -> Pause overlay (*Back to Game*, *Try Again*, *Main Menu*) -> live portrait resize `420×720` (`840×1440` pixels, `elapsed_ms=12`) -> restore landscape `640×360` (`1280×720` pixels, `elapsed_ms=3`) -> tap *Back to Game* to resume Level 1 -> clean `close` (`SHIRAZ_ACTIVITY_EXITED com.example.ggj2025 com.godot.game.GodotApp`, `System.exit called, status: 0`).

**Current limits:** Audible speaker timing, multi-level puzzle completion, restart save persistence, and Linux Digitalis Vulkan rendering remain open; Godot logs a benign non-fatal `AndroidCAStore not found` Java warning on startup.
