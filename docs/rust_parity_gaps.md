# Shiraz Rust Implementation vs. Original Codebase: Definitive Parity & Gap Report

| Field | Value |
| --- | --- |
| **Status** | Read-only parity audit complete — **Not ready for production cutover** |
| **Shiraz `HEAD`** | `v0.372.1` (`eabab5cfbf4a023dfeeb92e4e3c8f91826574740`, 2026-12-06) |
| **Rust Fork Merge-Base** | `94621e6c9d651769ceedc777350844e6e90e6b42` (`VERSION` = `0.363.2`, `origin/codex/shiraz-rust-runtime`, 2026-11-30; sole commit touching `rust/`) |
| **Report Date** | `2026-12-19` |
| **Rust Toolchain** | `rustc 1.99.1 (58cf8f9c3 2026-10-13)`, `cargo 1.99.1 (5f94df478 2026-08-27)`; installed targets: `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`, `x86_64-unknown-linux-musl`, `wasm32-unknown-unknown` |
| **Baseline `cargo check`** | **PASS** (`EXIT=0`, `dev` profile in `16.46s`, **0 errors**, **6 warnings** — 4 in `shiraz-gpu`, 2 in excluded `skia-rs-gpu`) |
| **Workspace Scale** | **30** workspace members (`195` `src/` files / `68,284` LOC, `17` `tests/` files / `18,556` LOC, `10` `examples/` files / `4,320` LOC; **`222` `.rs` files / `91,160` LOC**) + excluded `third_party/skia-rs` (`131` `.rs` files / `122,302` LOC) |
| **Reference Blueprint** | [rust-refactor-blueprint.md](file:///home/spectre/shiraz/codes/shiraz/docs/spec/rust-refactor-blueprint.md) (baseline `0.363.2`, Parts 1–9) |
| **Scope Note** | Compares `rust/` (all 30 members + excluded `third_party/skia-rs`) against original Shiraz (`src/shiraz/`, `native/`, `go-server/`, `go-wasm/`, `packaging/`, `scripts/`, `bin/`, `Makefile`, `mk/`, `.github/workflows/`, `flake.nix`, `tests/`). All findings are synthesized from 10 Phase-1 read-only audits with discrepancies resolved directly against disk. Test suites (`cargo test`, `rust/tests/parity/`, `rust/tests/e2e/`) were **not executed** during this read-only audit; execution status is noted explicitly as unverified where applicable. |

---

## 1. Executive Summary & Parity Scorecard

Shiraz's Rust workspace (`rust/`) already delivers a substantial, compiling (`cargo check` exit `0`) **Linux-first host control plane**: core domain types, canonical wire codecs, APK/ZIP/DEX/AXML/ARSC/manifest-flags/icon/ELF parsing, in-process v1/v2/v3/v3.1 cryptographic APK verification (inside `shiraz-registry`, not `shiraz-verify`), SQLite `PackageRegistry` with exact `user_version = 20` schema parity, Landlock/seccomp/rlimit sandboxing, `WarmArtPool` (`SOCK_SEQPACKET` + `SCM_RIGHTS`), `shiraz-aot`, `shiraz-desktop`, a 60/60-op Tokio `ServiceBroker`, and native `shiraz-cli`/`shiraz-daemon` binaries.

However, **production cutover is blocked** by five structural gaps:

1. **11 of 30 workspace members are empty dummy scaffolds** (4–20 LOC each): `shiraz-verify`, `shiraz-fdroid`, `shiraz-warm-pool-jni`, `shiraz-ostree`, `shiraz-pkg`, `shiraz-binder`, `shiraz-window`, `shiraz-media`, `shiraz-elf-loader`, `shiraz-appimage-run`, and `shiraz-web`. Meanwhile `rust/apps/shiraz-builder-wasm/` does not exist at all.
2. **Zero build, CI, Nix, or packaging integration**: `Makefile`, `mk/*`, `flake.nix`, and all 5 `.github/workflows/*.yml` files contain zero Rust/Cargo rules; `browser-appimage.yml` builds `shiraz-web` from `go-server/`.
3. **92 commits of post-baseline drift** (`94621e6c` / `0.363.2` → `eabab5cf` / `v0.372.1`, **0 commits touching `rust/`**, 482 files changed outside `rust/`): macOS Seatbelt `(allow device-camera)` and `file-issue-extension` rules, `SHIRAZ_PRESENT_SAMPLES`, `SHIRAZ_LOCAL_SOCKET_DIR` / Metal shader cache sandbox RW paths, MoltenVK `SHIRAZ_VULKAN_ICD`, Darwin `__DATA,__interpose` shims, Darwin `bionic_getprogname`, and `WarmArtPool` macOS gating (`host_session.rs:1105`) have not been ported.
4. **Non-Linux portability and cross-platform gaps**: `shiraz-broker` and `shiraz-daemon` rely on unconditional Unix/Linux APIs (`UnixStream`, `SCM_RIGHTS`, `SO_PEERCRED`, `/proc/{pid}`); `shiraz-platform` silently stubs `flock_file()` to `Ok(())` on Windows; `win32_job.rs` FFI has zero callers.
5. **Security & correctness gaps in implemented crates**: `shiraz-registry/src/apk_signer.rs` uses hand-rolled crypto and does not verify v3/v3.1 proof-of-rotation lineage (`0x3BA0_6F8C`), duplicate signing block IDs, or `0xBEEF_F00D` stripping protection; `shiraz-android-fonts` dropped the 18-font allowlist and `O_NOFOLLOW`/`S_ISREG`/64 MiB checks and uses non-variadic `open`/`open64`; `shiraz-registry`'s `authorize_service_tx` drops `isolated=true` checking; `shiraz-gpu` silently drops `Paint.setShadowLayer`, omits `runtimeShader`, and degrades `ripple` sparkle.

### Parity Scorecard by Blueprint Part / Subsystem

> **Rating definitions:** `Complete` (full functional & wire parity on target platforms), `Mostly Complete` (core logic ported with minor or non-blocking deltas), `Partial` (real implementation exists but missing major OS branches, features, or security checks), `Stub/Skeleton` (workspace member exists as an empty placeholder or fail-closed stub), `Missing` (not created in `rust/`), `Out-of-Scope by Blueprint` (intentionally retained in C++17/ObjC++/Java/Swift per `rust-refactor-blueprint.md` §3).

| Blueprint Part / Subsystem | Rust Crate(s) / App(s) | Original Counterpart(s) | Status | Key Gaps | Readiness for Cutover |
| --- | --- | --- | --- | --- | --- |
| **Part 1: Core & Wire** | `shiraz-types`, `shiraz-wire` | `architecture.py`, `host_layout.py`, `platform_paths.py`, `launch_settings.py`, `broker_wire.py`, `pending_intent_wire.py`, `sync_dispatch_wire.py`, `job_work_wire.py`, `job_definition.py`, `host_control.py`, `process_control.py`, `darwin_maps.py`, `frame_export.hpp`, `HostPreferences.java`, `warm_pool.py` (codec) | **Mostly Complete** | `#![forbid(unsafe_code)]`, `wasm32`-clean. Exact wire parity for `1ZHS`, `SHZMAP2\0`, `SHZF`, `.spr`, `properties_text`, `WarmPool`, etc. Minor deltas: `ProcessName::normalize` stricter, `DeviceProfile::Deserialize` skips host ABI check, `DeviceProfile::to_properties_text` unescaped, `spr.rs` rejects lone surrogates, `shzf.rs` checks zero padding `36..4096`. | **Ready (library layer)** |
| **Part 1+: Platform & Resources** | `shiraz-platform`, `shiraz-resources`, `shiraz-android-fonts`, `shiraz-android-process` | `nix_env.py`, `platform_paths.py`, `darwin_maps.py`, `framework_resources.py`, `native/android_font_files.c`, `native/android_process_compat.c` | **Partial** | `framework_resources.py` **missing** everywhere in `rust/`. `darwin_maps.py:cache_catalog_fd()` **missing**. Windows `flock_file()` is a silent no-op; `atomic_symlink` returns `Unsupported`; `current_uid()` returns `0`. `shiraz-resources` is new (not `framework_resources.py`); Darwin/Win32/Web backends return hardcoded static strings. `shiraz-android-fonts` drops 18-font allowlist/`O_NOFOLLOW`/`S_ISREG`/64 MiB checks + non-variadic `open`/`open64` + no macOS `__DATA,__interpose`. `shiraz-android-process` lacks macOS `__DATA,__interpose` and `getprogname()` fallback. `shiraz-platform` blocks `wasm32` (`errno`/`rustix`). | **No** (Linux host path usable; security/Darwin/Windows gaps) |
| **Part 2: APK / Verify / F-Droid** | `shiraz-apk`, `shiraz-verify` *(stub)*, `shiraz-fdroid` *(stub)* (+ verifier in `shiraz-registry/src/apk_signer.rs`) | `apk.py`, `manifest.py`, `android_attributes.py`, `manifest_flags.py`, `app_icon.py`, `elf.py`, `native_payload.py`, `apk_signer.py`, `apk_verifier.py`, `fdroid.py` | **Partial** | `shiraz-apk` (9,035 `src/` LOC, `wasm32`-safe) is **Mostly Complete** (vector icons unimplemented matching Python; `DT_SONAME` absent in both). `shiraz-verify` is an **empty 14-LOC stub**; real verifier lives in `shiraz-registry/src/apk_signer.rs` (4,892 LOC, hand-rolled crypto, not `wasm32`-safe, misses v3/v3.1 proof-of-rotation verification, duplicate block ID rejection, `0xBEEF_F00D` check). `shiraz-fdroid` is **0% implemented** (no TLS/HTTPS crate in workspace). | **No** (APK inspect ready; verifier hardening & F-Droid missing) |
| **Part 3: Sandbox** | `shiraz-sandbox`, `shiraz-sandbox-exec` | `sandbox.py`, `sandbox_exec.py`, `native/sandbox_linux.cpp`, `native/win32/sandbox.cpp`, `packaging/offline.h` | **Mostly Complete (Linux) / Partial (macOS, Win32)** | Linux Landlock v1–v3, seccomp-BPF, `PR_SET_NO_NEW_PRIVS`, and `setrlimit` (ahead of Python) match/exceed `sandbox_exec.py`. **Missing on macOS**: `(allow device-camera)` (`7565cacc`), both `(allow file-issue-extension ...)` blocks (`b6056e79`), and `art_runner.rs` Darwin RW paths (`SHIRAZ_LOCAL_SOCKET_DIR`, `SHIRAZ_PRESENT_SAMPLES`, fontconfig, Metal shader caches). **Unwired on Windows**: `win32_job.rs` has 0 callers; `prepare_sandbox_launch` returns unwrapped command. Inherited-socket close (`offline.h`) and `--diagnose` missing. | **Linux: Yes / macOS & Win32: No** |
| **Part 4: Registry** | `shiraz-registry` | `package_registry.py`, `installed.py`, `job_store.py`, `job_work.py`, `boot_identity.py` | **Mostly Complete** | Exact SQLite parity: `PRAGMA user_version = 20`, **19/19 tables**, **1/1 index**, **5/5 triggers**, `0` FKs, UIDs `10000–19999`, leases, retire, component/permission resolution. **Gaps**: `authorize_service_tx` ignores `isolated=true`; `reconcile_jobs_on_enroll_tx` swallows `RegistryError::Format`; `installed.py` (`install-history.jsonl`, local AppImage install/uninstall) not ported; non-Unix `flock_file` is a no-op; `/dev/urandom` & Linux/macOS-only boot identity. `sharedUserId` & split APKs absent (matching Python). | **Linux/macOS: Near-ready** (fix 2 policy bugs + Windows locking) |
| **Part 5: ART / AOT / WarmPool / Session / Desktop** | `shiraz-art`, `shiraz-aot`, `shiraz-warm-pool-jni` *(stub)*, `shiraz-session`, `shiraz-desktop` | `runtime.py`, `warm_pool.py`, `aot_cache.py`, `host_session.py`, `host_control.py`, `process_control.py`, `foreground_admission.py`, `app_worker.py`, `desktop_install.py`, `darwin_app.py`, `native/warm_pool.cpp` | **Partial (Linux strong, Darwin blocked)** | `shiraz-art` + `shiraz-aot` + `shiraz-session` + `shiraz-desktop` work on Linux (`SOCK_SEQPACKET` + `SCM_RIGHTS` wired). **Critical Darwin gaps**: `host_session.rs:1105` restricts `direct_launch` to `cfg!(target_os = "linux")`; `shiraz-art` omits `SHIRAZ_VULKAN_ICD` / MoltenVK, Darwin sandbox RW caches, `SHIRAZ_DARWIN_JIT` guard in `prepare_direct_activity_ref`, and `native_split`; `warm_files.rs` lacks Darwin `.dylib`/`build/macos`/`DARWIN_JARS`; `host_session.rs` omits `FONTCONFIG_`/`MTL_`/`VK_`/`MVK_` warm-pool env forwarding. `shiraz-warm-pool-jni` is a **4-LOC stub**. `model` default string drifted (`"Shiraz Linux Runtime"` vs `"Shiraz Linux"`). | **Linux: Near-ready / macOS: No** |
| **Part 7: ServiceBroker & Schedulers** | `shiraz-broker` | `service_broker.py` + 38 broker/job/sync/account/PI/receiver/service modules | **Mostly Complete (Unix) / Missing (Win32)** | **60/60 broker ops** implemented, real `SCM_RIGHTS`, full `JobScheduler`, `SyncScheduler`, `AccountStore`/`AccountWatch` (15 ops), `PendingIntent`, receivers, `ServiceStartState`, `flock` crash recovery. **Gaps**: `CommandWorkerSpawner` still execs **Python** workers (`-m shiraz.{service,receiver,job}_worker`); no `job_network.py` / `job_network_darwin.py` (`NWPathMonitor`); `MAX_LEASES_PER_SESSION = 32` vs Python `4`; isolated process naming mismatch; **does not compile on Windows** (unconditional `std::os::unix`, `flock`, `setsid`). | **No** (still depends on Python workers; Unix-only) |
| **Part 6: CLI & Daemon** | `shiraz-cli`, `shiraz-daemon` | `cli.py`, `__main__.py`, `spectre_daemon.py`, `job_service_unit.py`, `bin/shiraz-*` | **Mostly Complete (Linux) / Partial (macOS)** | 21/21 Python top-level subcommands + 2 Rust-only (`resources`, `stop-resource`) + 4 hidden worker commands; all 4 `bin/*` multicall names; 15/15 `status.json` keys. **Gaps**: `fdroid` fails closed; `run --native-split` rejected in all modes (regression vs Python unregistered mode); `launch-app` missing `--no-sandbox` & `--native-code`; daemon `LaunchArgs` omits `native_code` and stops+relaunches already-running apps instead of returning `LaunchAlreadyRunning`; daemon lacks macOS guards (`optimizer.rs`, `server.rs`, unguarded `socket_peercred`, `/proc/{pid}`); `job-service-unit` still emits `-m shiraz serve-jobs`; fast-path JSON keys unsorted; `--version` rejected when paired with subcommands. | **Linux: Near-ready / macOS: No** |
| **Part 8: Packaging / AppImage / OSTree / WASM** | `shiraz-ostree` *(stub)*, `shiraz-pkg` *(stub)*, `shiraz-appimage-run` *(stub)*; `shiraz-builder-wasm` *(absent)* | `scripts/ostree_bundle.py`, `scripts/build_{appimage,flatpak,macos_app,windows_app}.py`, `scripts/make_{flatpak_base,macos_browser_base}.py`, `packaging/{app_run.cpp,offline.h,build_deb.py,prepare_deb_python.py}`, `go-wasm/` | **Stub/Skeleton** (AppImage/OSTree/pkg) & **Missing** (`shiraz-builder-wasm`) | **0% implemented**: all 3 workspace members are empty dummy scaffolds (**49 LOC total** across 13 `.rs` files). `rust/apps/shiraz-builder-wasm/` does **not exist**. Missing GVariant, OSTree static delta, `SHIRAZFP`, `SHIRAZ01`, AppImage `liblog` fix (`1f4f4fc3`), `--help`-before-`launch.properties` (`4eb99d9c`), `--diagnose`, inherited-socket close, `.flatpak`, macOS `.app`/notarization/sidecar ZIP, Windows MSIX, `.deb`. `shiraz-pkg` fails `wasm32` check (`errno`/`rustix`). No `lzma`/`xz2` crate in workspace. | **No (0%)** |
| **Part 8 (Optional): WebRTC Server** | `shiraz-web` *(stub)* | `go-server/` (1,128 Go LOC + `cmd/observe/main.go` 148 LOC) | **Stub/Skeleton** | **0% implemented**: 3 `.rs` files, **15 LOC** empty scaffold (`Cargo.toml` lacks HTTP/WebRTC/`tokio`). All 6 HTTP routes, VP8 `ffmpeg` pipeline, `"control"` data channel, `-attach-session`, CSRF/Origin checks, and `observe` CLI absent. CI (`browser-appimage.yml`) still compiles Go `go-server/`. | **No (0%)** |
| **Part 9 / Extra: Native / NDK / GPU** | `shiraz-binder`, `shiraz-window`, `shiraz-media`, `shiraz-elf-loader` *(all stubs)*; `shiraz-gpu`, `shiraz-gpu-bench`; excluded `third_party/skia-rs` | `native/` (249 files, 3.41 MB / 3.9 MiB on disk: 15 NDK libs / 887 symbols, SDL2, EGL/GLES/Vulkan/Metal/D3D11, audio/video/camera, Digitalis, Darwin guest loader, Win32 NativeBridge v3) | **Out-of-Scope by Blueprint** *(core `native/`)* / **Stub/Skeleton** *(4 `crates/ndk/*`)* / **Partial** *(`shiraz-gpu`)* | Blueprint keeps `native/` in C++17/ObjC++; 4 `crates/ndk/*` scaffolds total **43 LOC** (0 symbols). `shiraz-gpu` (Linux GLES + DMA-BUF only, 26/27 JNI + 6/6 C++ hooks) was added beyond the blueprint: **missing `runtimeShader`**, silently drops `setShadowLayer`, ignores `ripple` sparkle, lacks `RGB_565`/Metal/Vulkan/D3D11/IOSurface. `shiraz-gpu-bench` works on Linux. `skia-rs` (14 crates, 122,302 LOC) is vendored and excluded. | **N/A for `native/`** (keep C++17/ObjC++) / **No for `shiraz-gpu` cutover** |
| **Tests, Build & CI Cutover** | `rust/tests/{parity,e2e,integration,fixtures}`, `rust/.cargo/config.toml` | `tests/` (1,401 files), `Makefile`, `mk/` (9 files), `flake.nix`, `.github/workflows/` (5 files) | **Missing** *(CI/build/integration)* / **Partial** *(parity & E2E scripts)* | **0 Rust wiring** in `Makefile`, `mk/`, `flake.nix`, `.github/workflows/`. `rust/tests/integration/` and `rust/tests/fixtures/` are README-only (**0 files**). 9 `parity/` Python scripts (7,178 LOC) and 10 `e2e/` Python files (11,280 LOC) + 17 in-crate Rust test files (18,556 LOC) exist, but execution is unverified. Missing parity for guest ELF/ARM64 (~60+ files), APK verify, F-Droid, packaging, Darwin/Win32, browser, 55 native C/C++ tests, 647 Java tests. | **No** |

---

## 2. Complete Rust Workspace Inventory (30 Members + Excluded `skia-rs`)

Source: [Cargo.toml](file:///home/spectre/shiraz/codes/shiraz/rust/Cargo.toml) (`version = "0.1.0"`, `edition = "2024"`, `license = "GPL-3.0-only"`, `publish = false`, `resolver = "2"`). All 30 members inherit `edition = "2024"`. Note that `rust/apps/shiraz-builder-wasm/` (planned in [rust-refactor-blueprint.md](file:///home/spectre/shiraz/codes/shiraz/docs/spec/rust-refactor-blueprint.md#L144)) **does not exist on disk** and is not a workspace member.

> **Blueprint layout note:** Compared to [rust-refactor-blueprint.md](file:///home/spectre/shiraz/codes/shiraz/docs/spec/rust-refactor-blueprint.md#L62-L85), `crates/runtime/` was split into `crates/art/` (`shiraz-art`, `shiraz-aot`, `shiraz-warm-pool-jni`) and `crates/services/` (`shiraz-registry`, `shiraz-broker`, `shiraz-session`), `crates/ffi/` was renamed to `crates/ndk/`, and 5 un-blueprinted crates were added under `crates/host/` (`shiraz-android-fonts`, `shiraz-android-process`, `shiraz-gpu`, `shiraz-gpu-bench`, `shiraz-resources`) plus vendored `third_party/skia-rs`.

| # | Workspace Member | Original Shiraz File(s) Mapped | `src` (Files / LOC) | `tests` (Files / LOC) | `examples` (Files / LOC) | Total `.rs` / LOC | Status |
| ---: | --- | --- | ---: | ---: | ---: | ---: | --- |
| 1 | `crates/core/shiraz-types` | `architecture.py`, `host_layout.py`, `platform_paths.py`, `launch_settings.py`, `sandbox.py` (policy), `runtime.py` (`PROFILE_KEYS`, `ProcessName`) | 8 / 1,471 | 1 / 317 | 0 / 0 | 9 / 1,788 | Mostly Complete (`wasm32`-clean) |
| 2 | `crates/core/shiraz-wire` | `broker_wire.py`, `pending_intent_wire.py`, `sync_dispatch_wire.py`, `job_work_wire.py`, `job_definition.py`, `host_control.py`, `process_control.py`, `darwin_maps.py`, `spectre_daemon.py` (IPC), `frame_export.hpp`, `HostPreferences.java`, `warm_pool.py` (codec), `runtime.py` (`properties_text`) | 17 / 4,543 | 1 / 604 | 1 / 732 | 19 / 5,879 | Mostly Complete (`wasm32`-clean) |
| 3 | `crates/apk/shiraz-apk` | `apk.py`, `manifest.py`, `android_attributes.py`, `manifest_flags.py`, `app_icon.py`, `elf.py`, `runtime.py:451-772` (`metadata`) | 12 / 9,035 | 1 / 2,136 | 1 / 208 | 14 / 11,379 | Mostly Complete (`wasm32`-safe) |
| 4 | `crates/apk/shiraz-verify` | `apk_verifier.py` / `apk_signer.py` / `VerifyApk.java` *(actual impl is in `shiraz-registry/src/apk_signer.rs`)* | 4 / 14 | 0 / 0 | 0 / 0 | 4 / 14 | **Stub/Skeleton** |
| 5 | `crates/apk/shiraz-fdroid` | `fdroid.py` (545 LOC) | 4 / 14 | 0 / 0 | 0 / 0 | 4 / 14 | **Stub/Skeleton** |
| 6 | `crates/host/shiraz-android-fonts` | `native/android_font_files.c` *(not in blueprint)* | 1 / 319 | 0 / 0 | 0 / 0 | 1 / 319 | Partial / Diverged |
| 7 | `crates/host/shiraz-android-process` | `native/android_process_compat.c` *(not in blueprint)* | 1 / 257 | 0 / 0 | 0 / 0 | 1 / 257 | Partial / Diverged |
| 8 | `crates/host/shiraz-gpu` | `native/gpu.cpp`, `native/linux/gpu_dmabuf.inc`, `native/linux/gpu_boost.inc` *(beyond blueprint)* | 4 / 3,676 | 1 / 597 | 0 / 0 | 5 / 4,273 | Partial (Linux GLES only) |
| 9 | `crates/host/shiraz-gpu-bench` | *(New benchmark tool; not in blueprint)* | 1 / 687 | 0 / 0 | 0 / 0 | 1 / 687 | Working (Linux EGL/GLES) |
| 10 | `crates/host/shiraz-platform` | `architecture.py`, `host_layout.py`, `platform_paths.py`, `nix_env.py`, `launch_settings.py` (host checks), `warm_pool.py` (affinity), `spectre_daemon.py` (GPU devfreq boost) | 8 / 1,920 | 1 / 510 | 1 / 361 | 10 / 2,791 | Mostly Complete (Linux/macOS); Partial (Win32) |
| 11 | `crates/host/shiraz-sandbox` | `sandbox.py`, `sandbox_exec.py`, `native/sandbox_linux.cpp`, `native/win32/sandbox.cpp` | 8 / 1,503 | 1 / 228 | 1 / 168 | 10 / 1,899 | Mostly Complete (Linux); Partial (macOS/Win32) |
| 12 | `crates/host/shiraz-desktop` | `desktop_install.py`, `darwin_app.py`, `spectre_daemon.py:110-398` (XDG/MIME/autostart/fallback PNG) | 9 / 1,835 | 1 / 426 | 1 / 213 | 11 / 2,474 | Mostly Complete |
| 13 | `crates/host/shiraz-resources` | *(New resource-lease crate; **not** `framework_resources.py`)* | 11 / 1,082 | 1 / 224 | 0 / 0 | 12 / 1,306 | Partial (Darwin/Win32/Web stubbed) |
| 14 | `crates/art/shiraz-art` | `runtime.py` (2,522 LOC), `warm_pool.py` (599 LOC), `native_payload.py` (84 LOC) | 10 / 5,657 | 1 / 1,358 | 1 / 453 | 12 / 7,468 | Partial / Diverged (Darwin gaps) |
| 15 | `crates/art/shiraz-aot` | `aot_cache.py` (824 LOC), `spectre_daemon.py:682-755` (`MemoryWarmer`) | 8 / 2,231 | 1 / 796 | 1 / 327 | 10 / 3,354 | Mostly Complete (Darwin gap) |
| 16 | `crates/art/shiraz-warm-pool-jni` | `native/warm_pool.cpp` (326 LOC) | 1 / 4 | 0 / 0 | 0 / 0 | 1 / 4 | **Stub/Skeleton** |
| 17 | `crates/services/shiraz-registry` | `package_registry.py` (1,522 LOC), `boot_identity.py`, `job_store.py`/`job_work.py` (DDL/migrations), `authenticators.py`, `sync_adapters.py`/`sync_owners.py`, `apk_signer.py`/`apk_verifier.py` *(partial `installed.py` absent)* | 12 / 9,810 | 1 / 2,306 | 1 / 532 | 14 / 12,648 | Mostly Complete |
| 18 | `crates/services/shiraz-broker` | `service_broker.py` + 38 broker/service/receiver/job/sync/account/PI modules | 18 / 13,669 | 2 / 3,574 | 1 / 619 | 21 / 17,862 | Mostly Complete (Unix-only; spawns Python workers) |
| 19 | `crates/services/shiraz-session` | `host_session.py` (781), `host_control.py` (157), `process_control.py` (90), `foreground_admission.py` (38), `app_worker.py` (58), `service_worker.py`, `receiver_worker.py`, `job_worker.py` | 9 / 4,000 | 1 / 1,395 | 1 / 707 | 11 / 6,102 | Partial (Darwin `direct_launch` gated off) |
| 20 | `crates/packaging/shiraz-ostree` | `scripts/ostree_bundle.py` (754), `go-wasm/{gvariant,ostree,flatpak}.go` (1,147) | 4 / 14 | 0 / 0 | 0 / 0 | 4 / 14 | **Stub/Skeleton** |
| 21 | `crates/packaging/shiraz-pkg` | `scripts/build_{appimage,flatpak,macos_app,windows_app}.py`, `scripts/make_{flatpak_base,macos_browser_base}.py`, `go-wasm/macos_app.go`, `packaging/{build_deb,prepare_deb_python}.py` | 6 / 20 | 0 / 0 | 0 / 0 | 6 / 20 | **Stub/Skeleton** (`wasm32` blocked) |
| 22 | `crates/ndk/shiraz-binder` | `native/ndk_binder.cpp` (919 LOC) | 3 / 11 | 0 / 0 | 0 / 0 | 3 / 11 | **Stub/Skeleton** |
| 23 | `crates/ndk/shiraz-window` | `native/native_window.cpp`, `native/{linux,darwin}/window_queue.inc`, `native/win32/native_window.cpp` | 1 / 4 | 0 / 0 | 0 / 0 | 1 / 4 | **Stub/Skeleton** |
| 24 | `crates/ndk/shiraz-media` | `native/ndk_media_container.cpp` (1,641), `native/media_ndk.cpp` (313), `native/video_codec.cpp`, `native/playback.cpp`, `native/opus_codec.cpp`, `native/backends/common/*` | 3 / 11 | 0 / 0 | 0 / 0 | 3 / 11 | **Stub/Skeleton** |
| 25 | `crates/ndk/shiraz-elf-loader` | `native/darwin/guest/` (76 files, 1,172.9 KiB), `native/digitalis_*.cpp` (10 files), `native/win32/guest/` (2 files, 26.5 KiB) | 5 / 17 | 0 / 0 | 0 / 0 | 5 / 17 | **Stub/Skeleton** |
| 26 | `apps/shiraz-cli` | `src/shiraz/cli.py` (527), `src/shiraz/__main__.py` (92), `src/shiraz/job_service_unit.py` (61), `bin/shiraz-{ctl,daemon,install-apk,launch}` (7 each) | 13 / 2,991 | 1 / 1,295 | 0 / 0 | 14 / 4,286 | Mostly Complete |
| 27 | `apps/shiraz-daemon` | `src/shiraz/spectre_daemon.py` (1,431 LOC) | 7 / 3,358 | 1 / 2,648 | 0 / 0 | 8 / 6,006 | Mostly Complete (Linux); Partial (macOS) |
| 28 | `apps/shiraz-sandbox-exec` | `src/shiraz/sandbox_exec.py` (359 LOC) | 1 / 101 | 1 / 142 | 0 / 0 | 2 / 243 | Complete (Linux) |
| 29 | `apps/shiraz-appimage-run` | `packaging/app_run.cpp` (734), `packaging/offline.h` (57), `packaging/desktop_install.h` (96), `go-wasm/launcher/main.go` (232) | 3 / 15 | 0 / 0 | 0 / 0 | 3 / 15 | **Stub/Skeleton** |
| 30 | `apps/shiraz-web` | `go-server/` (1,128 Go LOC + `cmd/observe/main.go` 148) | 3 / 15 | 0 / 0 | 0 / 0 | 3 / 15 | **Stub/Skeleton** |
| — | **Total (30 workspace members)** | — | **195 / 68,284** | **17 / 18,556** | **10 / 4,320** | **222 / 91,160** | 11 stubs (139 LOC combined) |
| *Excl.* | `third_party/skia-rs` (`exclude` in `Cargo.toml:36`) | Vendored fork of `quinnjr/skia-rs` v0.5.1 (`fa3073d657ab5d481d2ccad2ca2b3e092e185e5f`, 14 crates, `resolver = "3"`, `rust-version = "1.94"`; 190 total files / 4.46 MiB) | — | — | — | 131 / 122,302 | Only `skia-rs-gpu::opengl_2d` (3,533 LOC) used |

---

## 3. Detailed Subsystem-by-Subsystem Gap Analysis

### 3.1 Core Types, Wire Codecs, Host Platform & Resources (`shiraz-types`, `shiraz-wire`, `shiraz-platform`, `shiraz-resources`, `shiraz-android-fonts`, `shiraz-android-process`)

#### Wire & Domain Parity
- **`shiraz-types`** (`#![forbid(unsafe_code)]`, `wasm32`-clean): Exact `34/34` `PROFILE_KEYS` match (`runtime.py:250-287`), `Abi::{X86_64, Arm64V8a}`, `HostOs`, `LaunchSettings` bounds (`width/height` `1..=8192`, `<= 16M` px, `timeout 1..=i32::MAX`, `frames 1..=600`, `allow_network=false` requires `sandbox=true`), `EmbedPaths::validate()` (syntax-only).
- **`shiraz-wire`** (`#![forbid(unsafe_code)]`, `wasm32`-clean): Pure codecs with exact magic bytes, limits, and opcodes:
  - `broker_1zhs.rs`: `0x315A_4853` (`1ZHS` LE), `HEADER_SIZE=12`, `DEFAULT_MAX_FRAME=65536`, `MAX_PAYLOAD_LIMIT=4 MiB`, `MAX_DESCRIPTORS=1`, strict duplicate-key JSON.
  - `shzmap.rs`: `b"SHZMAP2\0"`, `HEADER_SIZE=28`, `ENTRY_FIXED_SIZE=44`, `MAX_MAPPINGS=4096`, `MAX_CATALOG_BYTES=8 MiB`, `MAX_PATH_BYTES=4096`.
  - `shzf.rs`: `0x465A_4853` (`SHZF` LE), `VERSION=1`, `HEADER_SIZE=4096`, `USED_HEADER_BYTES=36`, `MAX_SIDE=8192`, `MAX_PIXELS=16M`, `FLAG_DETACHED=1`.
  - `spr.rs`: `0x5350_5231` (BE), `MAX_BYTES=4 MiB`, `MAX_ITEMS=65536`, `MAX_NAME_UTF16_UNITS=512`, `spr_filename` UTF-16 chunking.
  - `pending_intent.rs`: `pending_intent_{obtain,inspect,cancel}`, `LIVE_PREFIX = b"SHIRAZ-LIVE-PI\0"`, flags `ONE_SHOT`/`NO_CREATE`/`CANCEL_CURRENT`/`UPDATE_CURRENT`/`IMMUTABLE`/`MUTABLE`, `PendingIntentStatus` (`0..=3`).
  - `sync_dispatch.rs`: `OP_SYNC_DISPATCH = 3` (BE u32), tags `0..=7`, `MAX_FRAME_BYTES=65536`, `MAX_REQUEST_JSON_BYTES=32768`.
  - `job_work.rs` (`work_dequeue`, `work_complete`), `job_definition.rs` (v1/v2 `requires_storage_not_low`, `MAX_BYTES=32768`, `MAX_DEPTH=8`, `MIN_PERIODIC_INTERVAL_MS=900_000`, `MIN_PERIODIC_FLEX_MS=300_000`, `MIN_INITIAL_BACKOFF_MS=10_000`, `format_python_f64`), `host_control.rs` (`PROTOCOL=1`, 8 ops, UID `10000..=19999`), `process_ctl.rs` (`KILL_COMMAND = b'K'`), `warm_pool.rs` (`b"READY\n"`, `EXPECTED_FDS=3`, `MAX_PAYLOAD_BYTES=256 KiB`), `properties.rs` (full Java escaping), `daemon_ipc.rs` (9 Python commands + extra `list_resources`/`stop_resource`).

#### Missing Reference Modules
- **`src/shiraz/framework_resources.py`** (`ResourceIndex`, `ANDROID`, `REFERENCE`, `parse`, `add`, `dependencies`, `closure`, `stable_ids`, `validate_ids`, `emit`): **not found anywhere in `rust/crates/`**.
- **`src/shiraz/darwin_maps.py:cache_catalog_fd()`** (`CATALOG_ENV = "SHIRAZ_GUEST_CACHE_CATALOG_FD"` subprocess/unlinked-fd handoff helper): **missing** (only the env var name string appears in `shiraz-art/src/art_command.rs:60` and `shiraz-art/src/warm_pool.rs:274`).
- Note: `src/shiraz/boot_identity.py` is **not** in `shiraz-platform`; it is ported in `crates/services/shiraz-registry/src/migrations.rs:348` (`current_boot_identity()`).

#### Behavioral Divergences & Non-Unix Stubs
| Crate / File | Finding |
| --- | --- |
| `shiraz-platform/src/lock.rs:102-105` | `#[cfg(not(unix))] fn flock_file(...) -> Result<()> { Ok(()) }` — **silent no-op on Windows** (disables `PackageRegistry` generation leases & concurrent enrollment mutual exclusion). |
| `shiraz-platform/src/lock.rs:240-250` | `#[cfg(not(unix))] fn atomic_symlink(...)` unconditionally returns `io::ErrorKind::Unsupported`. |
| `shiraz-platform/src/paths_host.rs:118-121, 290-341, 16-27` | On non-Unix: `current_uid()` returns hardcoded `0`; `validate_embed_paths_host` is a no-op returning `Ok(())`; `daemon_home_dir` reads only `HOME`. |
| `shiraz-platform/src/nix_env.rs:342, 406-415` | Defaults `root: None` to `std::env::current_dir()` (Python `nix_env.py:186` uses `parents[2]`). Adds extra env var `SHIRAZ_EGL_LIBRARY`. |
| `shiraz-platform/src/perf_boost.rs:93-167` | Pins all `/proc/{pid}/task/*` tids and re-sweeps at `100ms`/`250ms` when `duration >= 600ms` (Python calls `os.sched_setaffinity(pid, target)` once). |
| `shiraz-types/src/ids.rs:197-217` | `ProcessName::normalize` validates `is_valid_java_name(package)` and `<= 1024`; `runtime.py:1522-1530` only checks `len(process) > 1024`. |
| `shiraz-types/src/profile.rs:105-114, 123-129` | `DeviceProfile::to_properties_text()` writes raw `k=v\n` without Java escaping. `Deserialize` passes the profile's own `build.abi` as `expected_abi` instead of host `native_abi()`. |
| `shiraz-wire/src/shzf.rs:84` | Rejects non-zero padding in bytes `36..4096` (`frame_export.hpp:91` only zeroes `0..64`). |
| `shiraz-wire/src/spr.rs:210` | `String::from_utf16` rejects unpaired UTF-16 surrogates (Java allows them). |
| `shiraz-wire/src/sync_dispatch.rs:156` | Uses `(*v as f32).is_finite()` instead of `abs(value) <= 3.4028234663852886e38`. |
| `shiraz-wire/src/daemon_ipc.rs:212-229, 415-421` | `ConfigureArgs` requires `scale.is_finite() && scale > 0.0` and ignores `"scale": null`. |
| `shiraz-resources/src/backends/{darwin,win32,web}.rs` | **100% hardcoded static device strings** (`darwin.rs:75-93`, `win32.rs:75-93`, `web.rs:80-98`); `linux_common.rs:214,217` always appends `"gstreamer:software"` and `"espeak-ng"`. `registry.rs:23-26` returns `0` for `current_epoch_ms()` on `wasm32`. All backends' `stop_connection()` only delegate to `StopDispatcher`. |
| `shiraz-android-fonts/src/lib.rs:44-55, 168, 194` | **Security/ABI delta**: drops the 18-font allowlist from `native/android_font_files.c:23-35`, drops `O_NOFOLLOW`/`O_NONBLOCK`/`O_CLOEXEC`/`S_ISREG`/64 MiB checks, calls `dlsym(RTLD_NEXT, ...)` on every call (no `pthread_once` cache), uses non-variadic 3-arg `open`/`open64`, **no macOS `__DATA,__interpose`** (`805cdeb6`), no unit tests, `set_errno()` no-op outside Linux/macOS. |
| `shiraz-android-process/src/lib.rs:8-12, 103-110, 154-160, 240` | Intentionally drops `bionic_{malloc,calloc,realloc,free}` (Gecko jemalloc fix); matches all 17/17 `PROFILE_PROPERTIES`. **Gaps**: no macOS `__DATA,__interpose` (`805cdeb6`), missing macOS `getprogname()` fallback (`81928f70`), non-variadic `open64`, minor `virtual_file_time` parsing delta, no unit tests. |

---

### 3.2 APK Parsing, Signature Verification & F-Droid (`shiraz-apk`, `shiraz-verify`, `shiraz-fdroid`, `apk_signer.rs`)

- **`shiraz-apk`** (`9,035` `src/` LOC, `#![forbid(unsafe_code)]`, `wasm32`-safe):
  - **ZIP (`zip_bounds.rs`, 1,044 LOC)**: Exact limits (`MAX_ENTRIES=100_000`, `MAX_TOTAL=768 MiB`, `MAX_ENTRY=128 MiB`, `MAX_NATIVE_ENTRY=256 MiB`, `MAX_ASSET_ENTRY=384 MiB`). Stronger than Python via `.take(limit + 1)` zip-bomb cap, central-directory preflight, Zip64 fallback, and `0x7075` Unicode extra field with CRC32. Symlink rejection intentionally lives in `shiraz-art/src/native_payload.rs:139-142` (matching Python `native_payload.py:57`).
  - **DEX (`dex.rs`, 696 LOC)**: Supports `035`, `037`–`041` (Python supports `035`, `037`–`040`), strict ULEB128/bounds/NUL checks, JSON-based `SHIRAZ_FAST_INSPECT=1` cache (replaces unsafe Python `marshal`).
  - **AXML / Attributes / ARSC / Flags / Icons / ELF / Metadata**: Exact `ANDROID_ATTRIBUTE_COUNT = 1361`; `parse_binary_xml` + `parse_plain_xml`; `ResourceTable` (dense, `FLAG_SPARSE`, `FLAG_OFFSET16`, `FLAG_COMPACT`, streaming `<5 ms` `fast_resolve_label_from_reader`); API-27 / UI-type-1 `manifest_flags`; PNG/WebP/JPEG + `<adaptive-icon>` (vector `<vector>` drawables explicitly unsupported, matching `app_icon.py:245-247`); `elf.rs` parses `DT_NEEDED` and undefined `DYNSYM` (**`DT_SONAME` tag `14` missing in both Python and Rust**); `metadata.rs` ports `runtime.py:451-772`.
- **`shiraz-verify`** (`4` files, `14` LOC): **Empty dummy scaffold** (`lib.rs`, `cert.rs`, `v1_jar.rs`, `v2_v3_block.rs`).
- **`shiraz-registry/src/apk_signer.rs`** (`4,892` LOC — **actual production verifier** wired into `shiraz-cli` and `shiraz-daemon`; `PackageRegistry::enroll()` defaults to fail-closed `UnconfiguredSignerVerifier` in `enroll.rs:60-70`):
  - **Real cryptographic verification** (no external crypto crates; uses `sha2` + hand-rolled `sha1_digest`, `BigUint`, RSA PKCS#1 v1.5, RSA-PSS/MGF1, ECDSA P-256/P-384, Ed25519). Scheme order: `v3.1 (0x1B93_AD61)` → `v3 (0xF053_68C0)` → `v2 (0x7109_871A)` → v1 JAR (with `X-Android-APK-Signed` rollback protection and BER indefinite-length PKCS#7 up to `MAX_BER_DEPTH=16`).
  - **Verified gaps in `apk_signer.rs`**:
    1. **v3/v3.1 proof-of-rotation lineage (`0x3BA0_6F8C`) is NOT verified**: only checks `attr.len() == 4` (`2046-2051`); test at `4589-4596` passes with dummy `version=1, levels_length=0`.
    2. **Trailing bytes in `additional_attrs` ignored** (`_after_attrs`, line `2039`) and **no stripping-protection attribute (`0xBEEF_F00D`) check**.
    3. **Duplicate APK Signing Block IDs** silently keep the first occurrence (`pairs.entry(ident).or_insert_with(...)`, `1833-1835`).
    4. **No DSA signature verifier** (`0x0301` maps to SHA-256 digest only at line `74`).
    5. **No multi-signer SDK-range continuity check** across v3/v3.1 signers.
    6. **Intermediate certs (`chain[1..]`)** structurally validated only (`Der::full`).
    7. **v1 `SIG-*` files** skipped without verification (`2241, 2351`).
    8. **No 1 GiB APK size cap inside `apk_signer.rs`** (enforced in `enroll.rs:34`, bypassed by direct callers like `package.rs:501`).
    9. **Hand-rolled crypto risk** (non-constant-time `BigUint::modpow`) and **not `wasm32`-safe** (`std::fs::File`, `std::path::Path`).
  - **APK signing (creation)**: Neither original Python (`apk_signer.py` is read-only cert-digest extraction) nor Rust signs APKs.
- **`shiraz-fdroid`** (`4` files, `14` LOC): **0% implemented**. No index-v1 JAR parser (`MAX_INDEX_JAR=64 MiB`), no index-v2 (also unimplemented in Python), no PKCS#7 RSA verifier, no pinned `REPO_FINGERPRINT` (`43238d512c1e5eb2d6569f4a3afbf5523418b82e0a3ed1552770abb9a9c9ccab`), no catalog builder, and **zero TLS/HTTPS crates** in `rust/Cargo.toml`. `shiraz fdroid sync|fetch` fails closed (`commands/fdroid.rs:39-43`).
- **`--native-split`**: `native_payload.rs` (203 LOC, in `shiraz-art`) has full parity, but `shiraz-cli/src/commands/run.rs:33, 118-122, 187-191` rejects `--native-split` in **both** registered and unregistered modes (Python supports unregistered `--native-split` at `runtime.py:2018-2041`).

---

### 3.3 Sandbox (`shiraz-sandbox` & `shiraz-sandbox-exec`)

#### Sandbox Rules Comparison Table
| Layer / Rule | Original Shiraz | Rust (`shiraz-sandbox` + `shiraz-sandbox-exec` + `art_runner.rs`) | Parity / Gap |
| --- | --- | --- | --- |
| Linux Landlock syscalls & ABI v1–v3 | `444`/`445`/`446`, 8-byte `handled_access_fs`, packed `path_beneath`, masks 11 `DIR_ONLY_ACCESS` bits, skips missing paths | `linux_landlock.rs:57-291` — identical | Exact (ABI v4 `handled_access_net` absent in both) |
| Linux RO / NixOS / RW paths | 10 base RO (`/usr`, `/lib`, `/lib64`, `/bin`, `/etc`, `/etc/ssl`, `/etc/fonts`, `/proc`, `/sys`, `/dev`), NixOS (`/nix/store`, `/run/opengl-driver`, `/run/current-system`), RW (`data`, `cache`, `extra_rw`, `/tmp`, `/dev/shm`) | `policy.rs:14-27, 196-215` — identical; `art_runner.rs:85-91, 1152` additionally appends existing `/dev/null`, `/dev/zero`, `/dev/dri` | Exact + Linux GPU device RW |
| Linux seccomp-BPF (`--no-network`) | `x86_64` (18 insns, `0xC000003E`), `aarch64` (16 insns, `0xC00000B7`), blocks x32 ABI, `io_uring` (`425`/`426`/`427` → `EPERM`), non-`AF_UNIX` `socket`/`socketpair` → `ENETUNREACH` | `linux_seccomp.rs:62-180` — identical (`EPERM_VAL=1`, `ENETUNREACH_VAL=101` hardcoded) | Exact vs `sandbox_exec.py` |
| Inherited `S_ISSOCK` FD closing | `packaging/offline.h:14-24` closes inherited sockets before seccomp | Preserved intentionally in `shiraz-sandbox` (matches `sandbox_exec.py`); **missing** in `shiraz-appimage-run/src/offline.rs` (2-LOC stub) | **Missing for AppImage `--no-internet`** |
| `PR_SET_NO_NEW_PRIVS` | Set on Landlock/seccomp; skipped on `SHIRAZ_SANDBOX_ALLOW_FALLBACK=1` when `seccomp=false` | Also applied on fallback if `plan.no_new_privs` (`main.rs:56-61`) | Exact + stricter on fallback |
| `setrlimit` (`RLIMIT_AS`, `RLIMIT_NPROC`) | Emitted in JSON only; **not enforced** in `sandbox_exec.py` | **Enforced** in `rlimits.rs:11-87` (live ART defaults: `32768` MiB, `(uid_threads + 256).max(512)`); no-op on non-Linux; lowers `rlim_max` permanently | Ahead of Python |
| macOS Seatbelt base rules & entitlements | `(deny default)`, `(import "bsd.sb")`, 12 fixed RO subpaths, RW paths, `allow_jit`, `allow_network`, 5 entitlement keys | `darwin_seatbelt.rs:11-154` — exact | Exact |
| **macOS `(allow device-camera)`** | `src/shiraz/sandbox.py:140` (`7565cacc`) | **ABSENT** in `darwin_seatbelt.rs` | **MISSING (High)** |
| **macOS `(allow file-issue-extension ...)`** (RW & RO `com.apple.app-sandbox.read`) | `src/shiraz/sandbox.py:179-190` (`b6056e79`) | **ABSENT** in `darwin_seatbelt.rs` | **MISSING (High)** |
| **macOS caller `extra_rw` paths** (`SHIRAZ_PRESENT_SAMPLES`, `SHIRAZ_LOCAL_SOCKET_DIR`, `.local/var/cache/fontconfig`, `_CS_DARWIN_USER_CACHE_DIR` Metal shader dirs) | `src/shiraz/runtime.py:1833-1853` (`b6056e79`, `3c8e1b77`) | **ABSENT** in `art_runner.rs:1125-1153` | **MISSING (High)** |
| Win32 Job Objects & `CreateRestrictedToken` | `sandbox.py:237-250, 333-394`, `native/win32/sandbox.cpp` | `win32_job.rs` implements FFI (`PROCESS_MEMORY_LIMIT`, 5 UI restrictions, `CreateRestrictedToken`), **0 callers**; `prepare_sandbox_launch` (`policy.rs:321-327`) returns unwrapped command; leaks raw handle (`mem::forget`); write/network isolation metadata-only in both | **Unwired (High)** |
| `--diagnose` | `packaging/app_run.cpp:508-530`, `packaging/macos_app_run.cpp:375` | **0 hits** anywhere in `rust/` | **Missing (Medium)** |
| `--no-sandbox` | `cli.py`, `desktop_install.py`, `app_run.cpp`, `macos_app_run.cpp` | CLI/daemon/desktop present; **missing** in `shiraz-appimage-run` | **Partial (Medium)** |

`shiraz-sandbox-exec` (`main.rs`, 101 LOC, `#![forbid(unsafe_code)]`) matches `sandbox_exec.py`'s argv (`<plan.json> -- <command...>`), exit codes (`2`/`126`/`127`), `SHIRAZ_SANDBOX_ALLOW_FALLBACK=1` + `SHIRAZ_SANDBOX_WARN linux-landlock-unavailable`, `SHIRAZ_SANDBOX_BACKEND`/`SHIRAZ_SANDBOX_NETWORK`, and byte-for-byte `json_ensure_ascii` plan formatting.

---

### 3.4 SQLite `PackageRegistry` (`shiraz-registry` vs `package_registry.py` / `installed.py`)

**Schema version:** `PRAGMA user_version = 20` (accepted range `0..=20`, exact match). **PRAGMAs:** `journal_mode = DELETE` (not WAL in either), `synchronous = 2` (`FULL`), `foreign_keys = 0`, `busy_timeout = 10000 ms`. Single-slot `(dev, ino)`-keyed connection pool behind `Mutex` (`schema.rs:33, 173-192`). **Rust-only fast open:** `try_fast_read_only_verify` (`migrations.rs:124-222`).

#### SQLite Tables (19 / 19 Exact Match)
| # | Table | Key Columns & Constraints (Rust == Python) | Rust / Python |
| ---: | --- | --- | --- |
| 1 | `packages` | `package TEXT PRIMARY KEY, uid INTEGER UNIQUE NOT NULL, version INTEGER NOT NULL, sha256 TEXT NOT NULL, signers TEXT NOT NULL, manifest TEXT NOT NULL` | `migrations.rs:51` / `package_registry.py:97` |
| 2 | `permissions` | `name TEXT PRIMARY KEY, owner TEXT NOT NULL, protection INTEGER NOT NULL` | `migrations.rs:55` / `:101` |
| 3 | `retired_uids` | `uid INTEGER PRIMARY KEY` | `migrations.rs:57` / `:103` |
| 4 | `authenticator_owners` | `type TEXT PRIMARY KEY, package TEXT NOT NULL, uid INTEGER NOT NULL, signers TEXT NOT NULL` | `migrations.rs:58` / `:104` |
| 5 | `sync_adapter_owners` | `authority TEXT NOT NULL, account_type TEXT NOT NULL, package TEXT NOT NULL, uid INTEGER NOT NULL, signers TEXT NOT NULL, PRIMARY KEY(authority,account_type)` | `migrations.rs:60` / `:106` |
| 6 | `accounts` | `owner_uid INTEGER NOT NULL, type TEXT NOT NULL, name TEXT NOT NULL, password TEXT, userdata TEXT NOT NULL, tokens TEXT NOT NULL, PRIMARY KEY(owner_uid,type,name)` | `migrations.rs:64` / `:110` |
| 7 | `account_token_revisions` | `owner_uid INTEGER NOT NULL, type TEXT NOT NULL, apk_sha256 TEXT NOT NULL, revision TEXT NOT NULL, PRIMARY KEY(owner_uid,type)` | `migrations.rs:68` / `:114` |
| 8 | `custom_account_tokens` | `owner_uid, type, name, caller_uid, caller_sha256, key, owner_sha256, token, expires_ms, PRIMARY KEY(owner_uid,type,name,caller_uid,caller_sha256,key)` | `migrations.rs:71` / `:117` |
| 9 | `account_change_revisions` | `signers TEXT PRIMARY KEY, revision TEXT NOT NULL` | `migrations.rs:76` / `:122` |
| 10 | `persisted_jobs` | Base (`owner_uid, job_id, apk_sha256, revision, scheduled_at_ms, definition, PK(owner_uid,job_id)`) + migrated (`next_run_at_ms, attempts DEFAULT 0, next_run_elapsed_ms, deadline_elapsed_ms`) | `migrations.rs:78,276-293` / `:124`, `job_store.py:39-45` |
| 11 | `persisted_job_claims` | `owner_uid, job_id, apk_sha256, revision, token, PK(owner_uid,job_id)` | `migrations.rs:83` / `:129` |
| 12 | `job_recovery` | `token TEXT PRIMARY KEY, device INTEGER NOT NULL, inode INTEGER NOT NULL` | `migrations.rs:263` / `job_store.py:36` |
| 13 | `job_boot_state` | `singleton INTEGER PRIMARY KEY CHECK(singleton=1), identity TEXT NOT NULL` | `migrations.rs:517` / `job_store.py:63` |
| 14 | `job_work_drains` | `token TEXT PRIMARY KEY` | `migrations.rs:104` / `job_work.py:18` |
| 15 | `job_work_items` | `work_id INTEGER PRIMARY KEY AUTOINCREMENT, owner_uid, job_id, payload BLOB, deliveries DEFAULT 0, delivery_token` | `migrations.rs:105` / `job_work.py:19` |
| 16 | `pending_intent_tokens` | `token PK, owner_uid, owner_sha256, package, kind, request_code, flags, filter_hash, payload BLOB, UNIQUE(owner_uid,kind,request_code,flags,filter_hash)` | `migrations.rs:87` / `:133` |
| 17 | `pending_sync_requests` | `request_id TEXT PRIMARY KEY, caller_uid INTEGER NOT NULL, payload TEXT NOT NULL` | `migrations.rs:93` / `:139` |
| 18 | `sync_request_claims` | `request_id PK, token, service, account, parallel, rerun` | `migrations.rs:95` / `:141` |
| 19 | `sync_request_schedule` | `request_id PK, attempts, not_before_ms, suspended` | `migrations.rs:98` / `:144` |

#### Indexes (1 / 1) & Triggers (5 / 5 Exact Match)
- **Index:** `job_work_owner ON job_work_items(owner_uid,job_id,work_id)` (`migrations.rs:109` / `job_work.py:24`).
- **Triggers:**
  1. `job_work_replace` (`BEFORE INSERT ON persisted_jobs`) — deletes `job_work_items` for `(NEW.owner_uid, NEW.job_id)`.
  2. `job_work_delete` (`AFTER DELETE ON persisted_jobs`) — deletes `job_work_items` for `(OLD.owner_uid, OLD.job_id)`.
  3. `job_work_generation` (`AFTER UPDATE OF apk_sha256 ON persisted_jobs WHEN NEW.apk_sha256 != OLD.apk_sha256`) — deletes stale `job_work_items`.
  4. `job_work_release` (`AFTER DELETE ON persisted_job_claims`) — resets `delivery_token = NULL` on matching `job_work_items`.
  5. `job_work_drain_release` (`AFTER DELETE ON persisted_job_claims`) — deletes matching `job_work_drains` row.

#### Policy, Migration & Cross-Platform Gaps in `shiraz-registry`
1. **`authorize_service_tx` (`components.rs:387-392`)**: Discards `parse_manifest_bool(service.get("isolated"), false)?` (`let _ = ...`), rejecting only `externalService=true`. Python (`package_registry.py:1505-1508`) rejects **both** `isolated=true` and `externalService=true`.
2. **`reconcile_jobs_on_enroll_tx` (`enroll.rs:228-235`)**: `authorize_job_tx(...).is_ok()` swallows `RegistryError::Format` and silently deletes the job (Python aborts enrollment on `FormatError`, `job_store.py:451-455`).
3. **`installed.py` not ported**: No `install-history.jsonl`, no local AppImage builder, no `uninstall` atomic `.removed-<uuid>` removal (only `retire`).
4. **Verifier default & ABI strictness**: `enroll()` defaults to fail-closed `UnconfiguredSignerVerifier` (`enroll.rs:62-70`); `enroll_with_strict_abi()` adds `min_sdk <= 27` & `native_abis` checks (stricter than `package_registry.py`). Rename order is safer (SQLite write before `fs::rename`).
5. **Unused dep**: `shiraz-registry/Cargo.toml:19` declares `shiraz-verify`, which is never imported (stale comment at `enroll.rs:46`).
6. **Non-Unix gaps**: `flock_file` is a silent no-op on Windows (`lock.rs:102-105`); `random_hex_token_32()` reads `/dev/urandom` directly (`enroll.rs:200-205`); `current_boot_identity()`/`elapsed_clock_ms()` fail outside Linux/macOS (`migrations.rs:348-406`); `file_dev_ino()` falls back to `(0, meta.len())` (`schema.rs:47-59`).
7. **Parity non-gaps**: `sharedUserId` (metadata only), split APKs, and runtime permission grant/revoke APIs are absent in **both** Python and Rust. Account/job/sync methods were cleanly moved to `shiraz-broker`. `quiesce`/`resume` live in `shiraz-broker/src/server.rs:437-485`.

---

### 3.5 ART, AOT, WarmPool JNI, Session & Desktop (`shiraz-art`, `shiraz-aot`, `shiraz-warm-pool-jni`, `shiraz-session`, `shiraz-desktop`)

- **`shiraz-art`** (`5,657` `src/` LOC): Solid Linux ART runner & `SOCK_SEQPACKET` + `SCM_RIGHTS` `WarmArtPool` (with stronger TOCTOU drain cleanup than Python). **Gaps vs. `runtime.py` / `warm_pool.py`**:
  - Missing `darwin_vulkan_environment` / `SHIRAZ_VULKAN_ICD` / `libMoltenVK.dylib` in both `darwin.rs:103-148` and `warm_pool.rs:228-255` (`6e1814ac`).
  - Missing Darwin sandbox `extra_rw` paths in `art_runner.rs:1125-1153`: `SHIRAZ_LOCAL_SOCKET_DIR` (`3c8e1b77`), `SHIRAZ_PRESENT_SAMPLES` (`b6056e79`), `.local/var/cache/fontconfig`, and `_CS_DARWIN_USER_CACHE_DIR/{com.apple.metal,com.apple.metalfe,com.apple.gpuarchiver,org.shiraz.apk.<sha256[:24]>}` (`b6056e79`).
  - `prepare_direct_activity_ref` (`art_command.rs:1138, 1148-1152`) omits the `SHIRAZ_DARWIN_JIT` guard and calls `ensure_nix_runtime_env` unconditionally on Darwin.
  - `warm_pool.rs:828, 889` hardcodes `build/warm-pool/standby.log` (Python Darwin: `build/macos/warm-pool/standby.log`) and `8s` handshake timeout (Python Darwin: `12s`); `boost_process_big_cores` uses `3s` (vs `2s`), daemon replenish uses `1900ms` (vs `1200ms`).
  - Missing `native_split` (`runtime.py:2018-2041`) and `SHIRAZ_GUEST_LOADER`/`SHIRAZ_UNSUPPORTED` stdout notices.
  - `SHIRAZ_ANDROID_MODEL` default drifted: `"Shiraz Linux Runtime"` (`shiraz-art/src/profile.rs:205`) vs `'Shiraz Linux'` (`runtime.py:72`).
  - Rust-only enhancements: `SHIRAZ_ART_USE_JIT=0`, `SHIRAZ_ART_HEAP_{MIN,MAX}_FREE_MB`, `:isolated.<name>` service support, `skip_cold_command` optimization.
- **`shiraz-aot`** (`2,231` `src/` LOC): Near-complete port of `aot_cache.py` (boot image, framework/warm-pool/app `.odex`/`.vdex`, `dex2oat` portable ARM64 flags, stronger `ino`/`len`/`mtime_ns` stat cache, `Dex2OatTimedOut` → `quicken` fallback, `MemoryWarmer` `mmap` + `MADV_WILLNEED`/`MADV_DONTNEED`). **Gap:** `warm_files.rs:21-187` is Linux-only — misses Darwin `build/macos`, `*.dylib`, and `DARWIN_JARS`.
- **`shiraz-warm-pool-jni`** (`1` file, `4` LOC): **Empty dummy scaffold**. Missing all 3 JNI symbols from `native/warm_pool.cpp` (326 LOC): `prewarmGraphicsNative`, `signalReadyNative`, and `receiveAndPrepareNative`.
- **`shiraz-session`** (`4,000` `src/` LOC): Implements `HostSession`, `host_control`, `process_control`, `admission`, `app_worker`, and `service_worker`. **3 Darwin/warm-pool gaps in `host_session.rs`**:
  1. `host_session.rs:1105` gates `direct_launch` to `cfg!(target_os = "linux")` (Python `host_session.py:355` allows `darwin` too), blocking macOS `WarmArtPool` (`24174f9f`).
  2. `host_session.rs:1188-1195` omits `FONTCONFIG_`, `MTL_`, `VK_`, `MVK_` prefixes from `env_pairs` forwarded to `WarmArtPool`.
  3. `host_session.rs:1126-1129` overwrites `SHIRAZ_GUEST_LOADER` solely from `settings.native_code`, ignoring inherited `SHIRAZ_GUEST_LOADER=1`. Default `host_dir` fallback (`:1125`) also hardcodes `linux-x86`.
- **`shiraz-desktop`** (`1,835` `src/` LOC, `#![forbid(unsafe_code)]`): Near-complete port of `desktop_install.py`, `darwin_app.py`, and XDG/MIME/autostart/fallback PNG helpers. Minor deltas: `.desktop` `Exec=` defaults to `shiraz-cli run` (vs `python -m shiraz.cli run`); `badged_icon` (`darwin_bundle.rs:22-57`) omits the 30s timeout and fallback stderr log; `parse_xml_plist` handles flat `<string>`/`<true/>`/`<false/>` only.

---

### 3.6 ServiceBroker & Background Schedulers (`shiraz-broker`, 13,669 `src/` LOC)

**60 / 60 Broker Ops Verified** (`src/dispatch.rs` vs `src/shiraz/service_broker.py`), with identical `BrokerError::to_reply_json` mapping (`src/error.rs:140-164`) and real Unix `SCM_RIGHTS` FD passing (`src/ipc.rs:191-277`, `CMSG_CLOEXEC` on Linux + `fcntl_setfd(CLOEXEC)` fallback, `CTRUNC`/`TRUNC` checks, `OwnedFd` drop-on-error, `SO_PASSCRED`/`SO_PEERCRED` on Linux).

| Group | Ops Implemented in `shiraz-broker/src/dispatch.rs` |
| --- | --- |
| Process / Receivers (12) | `terminate_process` (L354), `open_dynamic_receiver` (L452), `resolve_dynamic_receiver` (L447), `query_dynamic_receivers` (L442), `register_dynamic_receiver` (L395), `unregister_dynamic_receiver` (L424), `register_receiver_host` (L557), `finish_receiver` (L876), `query_receivers` (L1876), `resolve_receiver` (L1937), `open_receiver` (L1942), `release_receiver` (L900) |
| Service Lifecycle & Binding (14) | `service_restart_allowed` (L612), `service_start_accepted` (L650), `service_start_finished` (L709), `service_start_completed` (L752), `service_started` (L820), `release_service` (L900), `resolve_service` (L2087), `resolve_service_action` (L2087), `open_service` (L2092), `open_existing_service` (L2093), `open_authenticator` (L2094), `open_add_account` (L2095), `open_service_for_start` (L2096), `open_service_for_stop` (L2097) |
| Permissions / Packages / Activity / Metadata (9) | `check_permission` (L922), `compare_signatures` (L964), `release_activity` (L1150), `open_activity` (L1168), `resolve_activity` (L1280), `list_packages` (L1559), `lookup_package` (L1573), `package_metadata_stream` (L1798), `package_metadata` (L1857) |
| Accounts & Authenticators (6) | `watch_accounts` (L1007), `unwatch_accounts` (L1099), `account_operation` (L1120 — all 15 actions), `resolve_authenticator` (L1375), `resolve_add_account` (L1375), `list_authenticators` (L1415) |
| Jobs (8) | `enqueue_job`, `schedule_job`, `cancel_job`, `get_job`, `list_job_ids`, `cancel_all_jobs` (L1315 → `handle_job_op` L3081–L3145), `resolve_job` (L1321), `validate_job` (L1322) |
| Sync & Provider (4) | `request_sync` (L1436), `list_sync_adapters` (L1459), `list_selected_sync_adapters` (L1459), `resolve_provider` (L1490) |
| PendingIntent (7) | `pending_intent_host` (L1598), `pending_intent_live_obtain` (L1644), `pending_intent_references` (L1621), `pending_intent_send` (L1683), `pending_intent_obtain` (L1725), `pending_intent_inspect` (L1725), `pending_intent_cancel` (L1725) |

*(Total across rows: `12 + 14 + 9 + 6 + 8 + 4 + 7 = 60` ops, exact 1:1 with `service_broker.py`.)*

**Schedulers & Stores:**
- **`JobScheduler`**: Exact parity with `job_scheduler.py` — **1s polling loop** (note: blueprint Part 7 envisioned a Tokio timer heap, which was not implemented), 64 rows/tick, `MAX_ACTIVE_DISPATCHES = 4`, `PER_PACKAGE_LIMIT=100`, `GLOBAL_LIMIT=4096`, `CLOCK_BOOTTIME`/`CLOCK_MONOTONIC`, storage constraint (`5%` capped at `500 MiB`), backoff (`MAX_BACKOFF_MS=18_000_000`), `flock` crash recovery (`LockCollector` 64/tick, never `LOCK_UN`), `job_work` queue.
- **`SyncScheduler`**: Exact parity (1s poll, 64/turn, 1 dispatch/turn, `MAX_PENDING_SYNC_GLOBAL=1024`, `MAX_PENDING_SYNC_PER_UID=128`, `MAX_SYNC_CLAIMS=32`, `BASE_SYNC_BACKOFF_MS=30_000`, `MAX_SYNC_BACKOFF_MS=86_400_000`, 64-entry failure ring). Periodic syncs absent in both stacks.
- **`AccountStore` / `AccountWatch` / `PendingIntent`**: Full parity (including the shared Python quirk where `drain_package` calls `pending_intent_dispatch.close()`, globally closing `PendingIntentDispatch` for all packages on any single package quiesce/retire — `server.rs:823` vs `service_broker.py:304`). Neither stack implements `startForeground`, charging/idle/battery job constraints, or periodic syncs.

**Key Gaps in `shiraz-broker`:**
1. **Still spawns Python workers**: `CommandWorkerSpawner` (`src/services.rs:189-357`) execs `SHIRAZ_PYTHON` (default `/usr/bin/python3`) `-m shiraz.{service_worker,receiver_worker,job_worker}` instead of native Rust worker subcommands (`shiraz-cli` already has hidden worker entrypoints backed by `shiraz-session/src/service_worker.rs`).
2. **Missing `job_network.py` / `job_network_darwin.py`**: Zero hits for `job_network`, `NWPathMonitor`, or `libshiraz-job-network` in `rust/` (passive route observers only; neither Python nor Rust enforces network constraint admission yet).
3. **Lease limit divergence**: `MAX_LEASES_PER_SESSION = 32` (`src/server.rs:44`) vs Python `4` (`service_broker.py:810, 1607, 1680`).
4. **Isolated process naming divergence**: `resolve_service_process_name` (`src/services.rs:68-83`) derives `:isolated.<name>` / `:isolated.s<hash>`; Python uses `service.get('process') or result['package']`.
5. **Windows/macOS portability**: Unconditional `std::os::unix::net::UnixStream`, `tokio::net::UnixStream`, `rustix::fs::flock`, `MetadataExt`, `CommandExt`, `ExitStatusExt`, and `libc::setsid` — **does not compile on Windows** (zero Named Pipe code). `peer_cred()` returns `Err` on non-Linux; `elapsed_clock_ms` errors outside Linux/macOS.
6. Minor dead helper: `_touch_open_options()` (`src/services.rs:361-364`).

---

### 3.7 CLI & Daemon (`shiraz-cli` & `shiraz-daemon`)

#### CLI Subcommand & Flag Matrix (`cli.py` vs `apps/shiraz-cli/`)
| Subcommand | Original (`cli.py`) | Rust (`shiraz-cli`) | Status / Flag Gaps |
| --- | --- | --- | --- |
| `--version` (top-level) | Before or standalone | `lib.rs:34-38` (`disable_version_flag = true`) | **Partial** — works only when standalone (`shiraz --version`) |
| `inspect`, `plan --output`, `icon --output-dir`, `label`, `metadata --installer` | Present | Present (+ pre-`clap` fast `label`) | Exact parity |
| `run <apk>` | 11 flags | 11 flags | **Partial** — `--native-split` rejected in **both** registered & unregistered modes (`run.rs:118-122, 187-191`); `timeout <= 0` stricter |
| `signer`, `verify-signature`, `register-package` | Present | Present (via `ApkSignerVerifier`) | Exact parity (`sign` absent in both) |
| `run-session`, `serve-jobs`, `supervise-jobs`, `serve-session` | Present | Present | Exact parity (same lock names, backoff, JSON events) |
| `job-service-unit` | Present | Present | Byte-for-byte parity — **still emits `ExecStart=:"<python>" -m shiraz serve-jobs`** (`jobs.rs:183`) |
| `fdroid sync\|fetch` | Implemented | Parsed (`fdroid.rs:10-43`) | **Missing (fails closed)** (`"F-Droid client is not implemented in this build"`) |
| `install-desktop`, `uninstall-desktop` | Present | Present | Exact parity |
| `daemon` (8 flags), `ctl` (7 actions) | Present | Present (execs `shiraz-daemon`; fast IPC path) | Exact parity |
| `install-app`, `uninstall-app`, `list-apps` | Present | Present (+ Rust-only `--strict-abi`, extra JSON fields `native_abis`, `host_native_candidate`) | Exact parity + enhancement |
| `launch-app <package>` | 7 flags | 5 flags | **Partial — missing `--no-sandbox` (`cli.py:250`) and `--native-code` (`cli.py:251-253`)** |
| `resources`, `stop-resource` | Not in Python | `commands/resources.rs` | Rust-only addition |
| `app-worker`, `service-worker`, `receiver-worker`, `job-worker` | Not in Python | Hidden (`commands/mod.rs:188-195`) | Rust-only internal entrypoints |

- **Multicall `argv[0]` parity**: Matches all 4 `bin/*` scripts (`shiraz-ctl`, `shiraz-daemon`, `shiraz-install-apk`, `shiraz-launch`), plus `shiraz-ctl resources|stop-resource`.
- **Fallback socket dir mismatch**: `spectre_daemon.py:82-84` uses `shiraz-rt-<uid>` when `XDG_RUNTIME_DIR` is unset, whereas `__main__.py:56`, `multicall.rs:116`, and `paths_host.rs:86` use `shiraz-runtime-<uid>` (Rust CLI and Rust daemon match each other, not Python daemon).
- **JSON key sorting**: `multicall::try_fast_ipc` (`multicall.rs:263`) and `fast_status_reply_bytes` (`server.rs:661`) emit unsorted JSON keys (unlike `__main__.py:80`).

#### Daemon `control.sock` & `status.json` Parity (`spectre_daemon.py` vs `apps/shiraz-daemon/`)
- All 9 Python commands (`status`, `configure`, `launch`, `stop`, `stop_all`/`stop-all`, `install`, `uninstall`, `refresh`, `shutdown`) + 3 Rust-only (`list_resources`, `stop_resource`, bidirectional `resource_attach` with `socket_peercred`).
- All 15/15 `status.json` keys match (+ optional `active_resources` omitted when empty). Cleaner startup/takeover lock (`control.sock.startup.lock`) and graceful shutdown than Python.
- **Daemon gaps**:
  1. `launch` **stops and relaunches** an already-running package (`server.rs:822-830`) instead of returning `already_running: true` (`DaemonReply::LaunchAlreadyRunning` at `daemon_ipc.rs:522` is unused).
  2. `LaunchArgs` (`daemon_ipc.rs:232-248`) **omits `native_code`**.
  3. **Missing macOS guards across `apps/shiraz-daemon/`**: `optimizer.rs:133` runs AOT without Linux guard; `server.rs:945-953` forces `SHIRAZ_ART_MODE=jit` & `SHIRAZ_AOT_DIR`; `server.rs:848-849, 994-1004` force `WAYLAND_DISPLAY`/`SDL_VIDEODRIVER=wayland`; `server.rs:330` runs `ensure_mime_apk_handler` unconditionally; `server.rs:1682` & `resources.rs:44,218,244` read `/proc/{pid}` and call unguarded Linux-only `socket_peercred`.

---

### 3.8 Packaging, OSTree, AppImage Launcher, Browser Builder WASM & WebRTC Server

**All four workspace members are 0%-implemented dummy scaffolds** (`16` `.rs` files, `64` lines total on disk: `shiraz-ostree` 14, `shiraz-pkg` 20, `shiraz-appimage-run` 15, `shiraz-web` 15), and `rust/apps/shiraz-builder-wasm/` **does not exist**. No XZ/LZMA (`xz2`/`lzma`), HTTP (`axum`/`hyper`), WebRTC (`webrtc`/`str0m`), or binary parser (`goblin`/`object`) crates are declared in `rust/Cargo.toml`.

| Format / App | Original Implementation (LOC) | Key Missing Features in `rust/` |
| --- | --- | --- |
| **OSTree / GVariant / `SHIRAZFP`** (`shiraz-ostree`) | `scripts/ostree_bundle.py` (754), `go-wasm/{gvariant,ostree,flatpak}.go` (1,147) | Canonical GVariant encoder, `varuint64`/modified-b64 checksums, `dirmeta`/`dirtree`/`commit`, `DeltaPartBuilder` (opcode `'S'`, uncompressed & XZ CRC64), `.flatpak` superblock (`0xE5890001`), `SHIRAZFP` writer/reader, Flatpak metadata/metainfo XML. |
| **AppImage (`SHIRAZ01`)** (`shiraz-pkg::appimage`) | `scripts/build_appimage.py` (950), `scripts/make_browser_base.py` (82), `packaging/AppRun` (9) | Pinned `appimagetool` 1.9.1 / `type2-runtime` 20251108 / `mozilla-ca.pem`, 48-byte `SHIRAZ01` footer, `--digitalis`, **`liblog.so` collision fix (`1f4f4fc3`)**, `libvulkan.so`/`libOpenSLES`/`libEGL_mesa`/`swrast_dri`/`50_mesa.json`, `validate_unwind_abi`, `package_bionic_libc`, ALSA/PipeWire/XKB, `BuildTrustStore.java`, `patchelf`/`strip`, `bundle.json`/`files.sha256.json`, release pruning. |
| **Flatpak (`SHIRAZFP`)** (`shiraz-pkg::flatpak`) | `scripts/build_flatpak.py` (517), `scripts/make_flatpak_base.py` (93), `packaging/shiraz-flatpak-run` (14) | `org.freedesktop.Platform/24.08` INI permissions (`--no-internet`), 43-SONAME `PLATFORM_PROVIDED_LIBS` stripping, `flatpak build-export`/`build-bundle` & `--pure-python` static delta, `export/share/`, `.flatpak-base` generator. |
| **macOS `.app` & Browser Base/Sidecar ZIP** (`shiraz-pkg::macos_bundle`) | `scripts/build_macos_app.py` (675), `scripts/make_macos_browser_base.py` (220), `go-wasm/macos_app.go` (267), `packaging/macos_app_run.cpp` (686) | `otool`/`install_name_tool` `@rpath` closure, `Info.plist`/`.icns`/entitlements, `codesign --options runtime --timestamp`, `TeamIdentifier` verification, `notarytool` + `stapler` (`ccdfdb01`), deterministic ARM64 base ZIP (`57c743e8`), `shiraz-macos-sidecar-v1` ZIP (`376d2497`). |
| **Windows Portable / MSIX** (`shiraz-pkg::windows_msix`) | `scripts/build_windows_app.py` (436) | PE32/PE32+ import parser, 45-DLL `_SYSTEM_DLLS` allowlist, PNG→`.ico`, 4-part version normalizer, `AppxManifest.xml`, `shiraz-manifest.json`. |
| **Debian `.deb`** (`shiraz-pkg::deb`) | `packaging/build_deb.py` (163), `packaging/prepare_deb_python.py` (34) | Private Python extraction, `/opt/shiraz` staging, `shiraz-web.service`, `DEBIAN/{control,postinst,prerm,postrm}`, `dpkg-deb -Zzstd -z8`. |
| **Browser Builder WASM** (`shiraz-builder-wasm` — *absent*) | `go-wasm/` (7,034 non-launcher Go LOC + `shiraz-assemble.wasm` 6.6 MiB) | All 7 JS exports missing: `shirazAssemble`, `shirazBuildStandalone`, `shirazBuildFromApk`, `shirazBuildFlatpakFromApk`, `shirazBuildMacAppFromApk`, `shirazInspectApk`, `shirazPrepareBrowserApk` (`shiraz-apk` provides core parsing but has no JS/WASM wrapper). |
| **AppImage Launcher** (`shiraz-appimage-run`) | `packaging/app_run.cpp` (734), `packaging/offline.h` (57), `packaging/desktop_install.h` (96), `go-wasm/launcher/main.go` (232) | **`--help`/`-h` before `launch.properties` (`4eb99d9c`)**, `--no-internet` inherited-socket closer + seccomp, `--no-sandbox`/`--sandbox`, `--diagnose`, `install` subcommand, Landlock setup, audio/EGL/Mesa/font/XKB env setup, ART invocation, `SHIRAZ01` footer verification & overlay extraction. |
| **WebRTC Server** (`shiraz-web`) | `go-server/` (`pion/webrtc/v4`, 1,128 Go LOC + `cmd/observe/main.go` 148) | All 6 HTTP routes (`GET /`, `POST /webrtc`, `POST /upload`, `GET /logs`, `GET /apps`, `POST /apps/{id}/run`), SDP/ICE signaling (15s gather, 45s connect), VP8 `ffmpeg` pipeline (`360x640@10fps`, 900k, `-an`), `"control"` data channel (13 command types), `-attach-session` mode, `Origin` & `X-Shiraz-Launch: 1` checks, 256 MiB APK cap, `cmd/observe` CLI. |

---

### 3.9 Native, NDK, GPU & Vendored `skia-rs`

#### NDK Stub Crates (`rust/crates/ndk/*` — 43 LOC Total, 0 Symbols)
Per [rust-refactor-blueprint.md](file:///home/spectre/shiraz/codes/shiraz/docs/spec/rust-refactor-blueprint.md#L146), graphics/media SDK adapters (`native/`, **249 files, 3,411,838 bytes / 3.25 MiB apparent, 3.9 MiB on disk**) remain intentionally in C++17/ObjC++ (15/15 API 35 NDK libraries, 887/887 symbols). The four `crates/ndk/*` workspace members are empty scaffolds with zero `cdylib`/`staticlib` targets, zero `extern "C"` exports, and zero callers:

| Stub Crate | Files / LOC | Original `native/` Equivalent |
| --- | --- | --- |
| `shiraz-binder` | 3 / 11 | `native/ndk_binder.cpp` (919 LOC): in-process `AIBinder_*`, `AParcel_*`, `AStatus_*`, `ABinderProcess_*` |
| `shiraz-window` | 1 / 4 | `native/native_window.cpp`, `native/linux/window_queue.inc` (619 LOC), `native/darwin/window_queue.inc` (390 LOC), `native/win32/native_window.cpp` |
| `shiraz-media` | 3 / 11 | `native/ndk_media_container.cpp` (1,641 LOC), `native/media_ndk.cpp` (313), `native/video_codec.cpp`, `native/playback.cpp`, `native/opus_codec.cpp`, `native/backends/common/*` |
| `shiraz-elf-loader` | 5 / 17 | `native/darwin/guest/` (76 files, 1,172.9 KiB: Bionic/TLS/`tpidr_el0`, `FUTEX_WAKE_OP`, `memfd_create`, synthetic `/proc/*`, GDB JIT, 16 KiB RELRO, 15 guest NDK thunks, 370-entry MoltenVK `vulkan_procs.inc`), `native/digitalis_*.cpp` (10 files), `native/win32/guest/` (`NativeBridge` v3 + `SysV<->Win64` thunks) |

#### `shiraz-gpu` (4,273 LOC), `shiraz-gpu-bench` (687 LOC) & `third_party/skia-rs` (122,302 LOC)
Added beyond the blueprint in `94621e6c`:
- **`shiraz-gpu`** (`cdylib`+`rlib`): Linux GLES/GL 2D renderer over `skia-rs-gpu::OpenGL2DRenderer` + `dmabuf.rs` (892 LOC, pure-Rust port of `native/linux/gpu_dmabuf.inc`) + `gpu_clock.rs` (144 LOC).
  - **ABI parity**: `6/6` C++ `_ZN6shiraz*` hooks; **`26/27`** `Java_shiraz_runtime_NativeGpu_*` JNI exports (**missing `Java_shiraz_runtime_NativeGpu_runtimeShader`**, present in `native/gpu.cpp:855`).
  - **Defects & gaps vs. `native/gpu.cpp`**:
    - **Silent drop bug**: `Paint.setShadowLayer` assigns `state.gpu_shadow` (`src/lib.rs:2055-2066`), which is **never read** anywhere in `shiraz-gpu` (only lines 83, 131, 1923, 2057, 2066).
    - **Degraded `ripple`**: `_sparkle: jint` ignored (`src/lib.rs:2147`); draws plain solid circle instead of SkSL sparkle shader.
    - **Simplified `NativeGpu.shadow`**: 2-pass flat stencil-cover offset (`src/lib.rs:2112-2127`) vs `SkShadowUtils::DrawShadow`.
    - **CPU fallbacks**: `ColorMatrixFilter`, `dash`, `ImageShader`, other blends, and `>16` gradient stops fall back to CPU raster overlay.
    - **No `RGB_565`** in `shiraz-gpu` or `skia-rs-gpu` (hardcoded 4 B/px RGBA/ARGB8888).
    - **Linux-only**: `windowSupported`/`window` return `JNI_FALSE` on non-Linux (`src/lib.rs:2230-2233, 2311-2315`). No Metal, Vulkan, D3D11/DXGI, IOSurface, `libsync` producer, or EGL/GLES shim equivalents.
    - Note: `DisplayListCanvas`/`RenderNode` are not in `shiraz-gpu` or `native/` (Java/graphics layer).
- **`shiraz-gpu-bench`**: Working headless Linux EGL/GLES 2D benchmark (19 scenes, `compare.py`, recorded Intel `TGL GT1` + Pixel 4a `FD618` results).
- **`third_party/skia-rs`**: Excluded vendored fork (`v0.5.1`, 14 crates, 190 files, 4.46 MiB). `shiraz-gpu` enables only `skia-rs-gpu` feature `["opengl"]` (`opengl_2d.rs`, 3,533 LOC). `metal`, `vulkan`, and `wgpu-backend` features are unused. `skia-rs-gpu/src/debug.rs:402` skips SPIR-V binary validation; `crates/skia-rs-gpu/GAPS.md` lists `C-4` (WGSL resolved via `naga`; GLSL/MSL/HLSL substring checks deferred), `T-1`, and `T-2` as deferred.

#### Major `native/` Subsystems Intentionally Outside Rust
No Rust equivalent exists (nor is required by the blueprint) for: 15 API 35 NDK libraries (887 symbols), SDL2 presentation/gamepads/rumble/48-axis `MotionEvent`, EGL14/GLES 1.1–3.0 shims, AAudio/OpenSL ES (`SLRecordItf` + effects), MediaCodec/MediaPlayer A/V sync, `libvpx` VP8, VideoToolbox, AudioToolbox, WASAPI, Media Foundation / `IMFSourceReader`, CameraManager/camera2, CoreLocation/Location, AVSpeechSynthesizer/TTS, MoltenVK, ANGLE (Metal/D3D11), Digitalis bridge (10 files), Win32 NativeBridge v3, `text.cpp`, `system_fonts.cpp`, `resources.cpp`, `sqlite.cpp`, `notifications.*`, `choreographer.cpp`, `looper.cpp`, `ndk_nnapi.cpp`, `ndk_icu.cpp`, `ndk_imagedecoder.cpp`, `ndk_surface_control.cpp`, `ndk_openmaxal.cpp`, `ndk_amidi.cpp`, `ndk_assets.cpp`, `ndk_configuration.cpp`, `ndk_log.cpp`, `ndk_native_activity.cpp`, `ndk_system_services.cpp`, and `ipc_{channel,jni,spawn}.cpp`.

---

## 4. Post-Baseline Drift (`94621e6c` / `0.363.2` → `eabab5cf` / `v0.372.1`)

- **Total commits in `94621e6c..HEAD`**: **92**
  - **44** core-path feature/fix/merge commits (enumerated below from `drift_commits_since_base.txt`)
  - **5** additional feature/fix commits outside that list: `714c30c3` (*fix(windows): define SDL_MAIN_HANDLED in tests/gamepad.cpp*), `25c8004f` (*feat(keystore): add EC and HMAC AndroidKeyStore support with ART verification*), `f147b4b2` (*fix(darwin): use T3f frame-id gate on arm=0 readback control for 2x Retina*), `340de65b` (*feat(web): add macOS sidecar builder and update compatibility catalog and docs*), `312be699` (*feat(framework): deliver RTC_WAKEUP and ELAPSED_REALTIME_WAKEUP alarms on active session clock*)
  - **43** release/documentation commits: **28** `chore(release)` + **15** `docs`/`docs(...)`
- **Commits touching `rust/` after `94621e6c`**: **0**
- **Files changed outside `rust/`**: **482** (`+65,802 / -3,431` lines) — `java` 137, `tests` 119, `native` 88, `landing` 34, `scripts` 21, `include` 19, `docs` 17, `src` 10, `(root)` 7, `LICENSES` 7, `go-wasm` 7, `patches` 5, `macos` 4, `mk` 4, `packaging` 2, `.github` 1.

### 4.1 Commits Touching `src/shiraz/` (10 Direct Rust-Parity Commits)

| SHA | Date | Summary | `src/shiraz/` Delta | Rust Parity Status |
| --- | --- | --- | --- | --- |
| `7565cacc` | 2026-12-05 | Enable `mterp`, `FUTEX_WAKE_OP`, `CameraManager` | `sandbox.py` (+3) | **Missing** — `(allow device-camera)` absent from `darwin_seatbelt.rs` |
| `3c8e1b77` | 2026-12-05 | Host EGL14, macOS TLS/mDNS, RSA keygen, GLES20, ASharedMemory/AHB, LocalSocket/CameraManager | `runtime.py` (+5/−1) | **Missing** — `SHIRAZ_LOCAL_SOCKET_DIR` absent from `art_runner.rs` `extra_rw` |
| `67edfe3c` | 2026-12-05 | Vulkan GPU swapchain present, guest thunks, picker CI | `manifest.py` (+1/−1) | **Needs sync** — 1-line manifest fix unverified in `shiraz-apk` |
| `ad9c1d38` | 2026-12-05 | Make `host_session` and `spectre_daemon` Linux unit tests macOS-safe | `host_session.py` (+1/−1) | Low / test portability |
| `3f97ee8f` | 2026-12-05 | Merge `origin/main` into `6852602f` | `aot_cache.py`, `runtime.py`, `spectre_daemon.py`, `AlarmManager.java` | Verify merged hunks |
| `6852602f` | 2026-12-05 | RenderNode/DisplayListCanvas, native backends, `nix_env`, specs, M2a/b/c tests | `__main__.py` (+88), `aot_cache.py` (+288), `cli.py` (+4), `host_session.py` (+18), `nix_env.py` (+287), `runtime.py` (+119), `sandbox.py` (+4), `spectre_daemon.py` (+129), `warm_pool.py` (+118) (`+983/−72`) | **Partially synced** — `nix_env` (23 hits, `_shiraz-env.sh` 4 hits) is in `rust/`; verify `aot_cache.py`, `warm_pool.py`, `spectre_daemon.py`, `__main__.py` diffs |
| `b6056e79` | 2026-12-01 | Allow `SHIRAZ_PRESENT_SAMPLES` & scoped Metal shader cache extensions | `runtime.py` (+52/−18), `sandbox.py` (+12) | **Missing** — `0` hits for `SHIRAZ_PRESENT_SAMPLES`; missing `file-issue-extension` blocks & Metal cache RW dirs |
| `293fc9fc` | 2026-11-25 | Empty `<trust-anchors/>` & portable ARM64 `dex2oat` features | `aot_cache.py` (+4/−1) | **Ported** — `shiraz-aot/src/dex2oat.rs:180` (`--instruction-set-features=-a53,-crc,-lse,-fp16,-dotprod`) |
| `6e1814ac` | 2026-11-24 | Bootstrap pinned MoltenVK v1.4.2 & Metal Vulkan | `runtime.py` (+11/−1), `warm_pool.py` (+7) | **Missing** — `0` hits for `MoltenVK` / `SHIRAZ_VULKAN_ICD` in `rust/` |
| `24174f9f` | 2026-11-24 | Wire `WarmArtPool` & direct launch on macOS | `aot_cache.py`, `cli.py`, `host_session.py`, `runtime.py`, `spectre_daemon.py`, `warm_pool.py` (+75/−25) | **Missing** — `host_session.rs:1105` gates `direct_launch` to `linux` |

### 4.2 Full Enumeration of Remaining 34 Core-Path Drift Commits

- **Graphics / Media / Input / Runtime (`native/` & `java/`, 6 commits):**
  - `98200d29` — `feat(gpu,graphics,media): add Skia RuntimeShader, fix RGB_565 opacity scan, and support AudioTrack MODE_STATIC` *(absent in `shiraz-gpu`: `0` hits for `RuntimeShader`/`MODE_STATIC`)*
  - `9464ca92` — `feat(input): add full SDL2 gamepad, pointer capture, rumble, and extended MotionEvent axes` *(`0` hits for `SDL_INIT_GAMECONTROLLER`)*
  - `3b9db1da` — `feat(media): add synchronized MediaPlayer A/V playback and MP4 codec-config extraction`
  - `7daaa113` — `feat(runtime): fix SQLite Room deadlock and add startup benchmark harness`
  - `e69e95ac` — `fix(bionic): implement full __system_property_* API in libc_bio`
  - `e6ef6d05` — `style(native): apply clang-format to native/image_reader.cpp`
- **Darwin / macOS Guest & Launcher (17 commits):**
  - `384c93e2` — `feat(guest): add Darwin GLES3/AAsset/Bionic thunks, clock IDs, and 16 KiB RELRO compat`
  - `9ebbfc46` — `fix(macos): restore libshiraz-audio and libshiraz-capture builds on Darwin`
  - `81928f70` — `fix(macos,windows): fix Darwin bionic_getprogname, Windows gamepad CI, and ICC guard pins` *(missing `getprogname()` fallback in `shiraz-android-process/src/lib.rs:103-110`)*
  - `77d52eda` — `feat(darwin-guest): add guest NDK providers for libaaudio, libmediandk, and libGLESv1_CM`
  - `24b2cad3` — `feat(darwin-guest): add GDB/LLDB JIT debug interface for loaded guest ELFs`
  - `d8496d0f` — `feat(darwin-guest): add memfd_create and synthetic /proc views`
  - `57c743e8` — `feat(darwin): add macOS browser base builder and WASM sidecar verification`
  - `ccdfdb01` — `feat(darwin): add Developer ID timestamp, Team ID check, and notarytool flow`
  - `557464b4` — `feat(darwin): add runtime dependency audit and headless verification gate`
  - `0b6d55b6` — `feat(darwin): implement OpenSL ES recorder and effect interfaces`
  - `805cdeb6` — `feat(darwin): add __DATA,__interpose Mach-O font and process compat shims` *(absent in `shiraz-android-fonts` & `shiraz-android-process`)*
  - `af53ac95` — `feat(darwin): add pinned libvpx VP8 video decoder with IOSurface output`
  - `1c0179a8` — `fix(darwin): pump CFRunLoop in AVSpeechSynthesizer buffer probe`
  - `60461459` — `feat(darwin): complete guest properties parity, MoltenVK guard, and verify media/keystore`
  - `a28916cb` — `feat(darwin): close Metal layer, GLES1 gaps, AHB Mach IPC, and ImageReader GPU producer`
  - `62e4fa9b` — `feat(darwin): add native .app embedding launcher and Cocoa main-thread integration`
  - `f606eca4` — `feat(darwin): port ART mach_vm_remap, MAP_JIT code cache, and ARM64 fault handler`
- **Windows (3 commits):**
  - `1f4f4fc3` — `feat(win32,packaging): add live D3D11 HWND swapchain smoke and fix AppImage liblog collision` *(missing in `shiraz-pkg` stub)*
  - `d1fa0fe1` — `fix(ci): normalize Windows patch line endings and extend cold macOS TTS wait`
  - `632a2752` — `feat(win32): add NativeBridge v3 C ABI adapter, pinned ART build patch, and MF camera capture`
- **Packaging / Browser / Go-WASM (8 commits):**
  - `4eb99d9c` — `fix(packaging): handle --help before reading launch.properties in Linux launcher` *(missing in `shiraz-appimage-run` stub)*
  - `c49b2f16` — `feat(web,go-wasm): minimal black pop-out/PWA UI with per-app icon and auto-run`
  - `82ef8706` — `fix(bionic,packaging,web): handle 4-byte-aligned ARM64 sync objects, preserve AOT LD_LIBRARY_PATH, and flush crash logs`
  - `ad16e6e7` — `fix(web,packaging): build zstd EROFS for unkernel and guard against LZ4 -ENOMEM segfault`
  - `c79a0a1d` — `feat(web,runtime,launcher): accelerate in-browser APK runner with boot.art AOT, /dev/fb0, SMP, warm VM reuse, SW block cache, OPFS snapshots, and virgl GPU`
  - `91e81ab3` — `fix(runtime,preference,web): drain gesture callbacks, add PreferenceManager.setDefaultValues, and publish Pages EROFS runtime`
  - `376d2497` — `feat(builder,launcher): add Digitalis ARM64 bundling, macOS .app sidecar builder, and Launcher Seatbelt/Vulkan support`
  - `de099a47` — `feat(web): add client-side browser APK runner powered by unkernel`

---

## 5. Build, `wasm32`, Code Quality, Testing & Cutover Gaps

### 5.1 `cargo check` Findings
- **Exit code:** `0` (`dev` profile completed in `16.46s`, **0 errors**).
- **Warnings (6 total across 2 crates):**
  1. `third_party/skia-rs/crates/skia-rs-gpu/src/opengl_2d.rs:2157` — `unused_mut` (`push_edge`)
  2. `third_party/skia-rs/crates/skia-rs-gpu/src/opengl_2d.rs:738` — `dead_code` (`btex_u_tex`)
  3. `crates/host/shiraz-gpu/src/lib.rs:20` — `unused_imports` (`tessellate_rounded_rect`)
  4. `crates/host/shiraz-gpu/src/lib.rs:23` — `unused_imports` (`DropShadowImageFilter`)
  5. `crates/host/shiraz-gpu/src/dmabuf.rs:130–131` — `dead_code` (`ImportedWindow::{width, height}`)
  6. `crates/host/shiraz-gpu/src/dmabuf.rs:398` — `dead_code` (`DmaBufConsumer::reason`)
- **Workspace config:** `rust/.cargo/config.toml` configures only `aarch64-unknown-linux-gnu` (`gcc`/`ar`); no `wasm32` config, no vendored crate `[source]` overrides. `rust/rustfmt.toml` sets `edition = "2024"`, `max_width = 100`.

### 5.2 `wasm32-unknown-unknown` Blockers
| Crate | `cargo check --target wasm32-unknown-unknown` | Notes / Blocker |
| --- | --- | --- |
| `shiraz-types` | **PASS** (`2.82s`) | Pure `serde`/`serde_json`/`thiserror` |
| `shiraz-wire` | **PASS** (`1.07s`) | Pure `serde`/`serde_json` (`float_roundtrip`)/`thiserror` |
| `shiraz-apk` | **PASS** (`2.11s`) | Host fs APIs gated behind `#[cfg(not(target_arch = "wasm32"))]` |
| `shiraz-verify` | **PASS** (`0.04s`) | Passes **only** as 14-LOC stub (`apk_signer.rs` in `shiraz-registry` uses `std::fs`) |
| `shiraz-fdroid` | **PASS** (`0.04s`) | Passes **only** as 14-LOC stub |
| `shiraz-ostree` | **PASS** (`0.04s`) | Passes **only** as 14-LOC stub |
| **`shiraz-pkg`** | **FAIL** (`EXIT=101`) | **Blocked on `errno v0.3.15` (`compile_error!`: target OS `"unknown"`/`"none"` unsupported)** |

Exact `shiraz-pkg` failure chain:
```text
errno v0.3.15 (compile_error!: target OS "unknown"/"none" unsupported)
└── rustix v1.1.6
    └── shiraz-platform v0.1.0 (unconditional rustix + non-dev tempfile)
        ├── shiraz-desktop v0.1.0
        │   └── shiraz-pkg v0.1.0
        └── shiraz-pkg v0.1.0
```
To unblock `wasm32` for `shiraz-pkg` (and future `shiraz-builder-wasm`), `shiraz-pkg` must depend only on pure-data crates or gate `shiraz-platform`/`shiraz-desktop` behind a non-default `native` feature / `#[cfg(not(target_arch = "wasm32"))]`.

### 5.3 Test Coverage Gap: `rust/tests/` vs Original `tests/`
- **Original `tests/`:** **1,401 files** (`171` top-level `test_*.py`, `55` top-level C/C++/probe files, `1,175` files across `29` subdirs — `.java` `647`, `.cpp` `209`, `.xml` `202`, `.py` `190`, `.c` `102`, `.S` `32`, `.map` `6`, `.mm` `3`, others `10`).
- **Rust test assets:**
  - `rust/tests/integration/`: **0 test files** (README-only placeholder).
  - `rust/tests/fixtures/`: **0 fixture files** (README-only placeholder).
  - `rust/tests/parity/`: **9 Python scripts** (`7,178` LOC, `72` test/check functions across Parts 1–7; `README.md` is stale).
  - `rust/tests/e2e/`: **10 Python files** (`11,280` LOC, `331` `test_*` defs across Tiers 1–4 + `adapters.py`/`fixtures.py`/`runner.py`).
  - In-crate Rust tests: **17 files**, `18,556` LOC (`0` `.rs` files in `rust/tests/`).
- **Major categories with NO Rust parity/E2E equivalent:** ~60+ `test_guest_*.py` ELF/ARM64 translation tests, `test_apk_verifier.py`, `test_fdroid.py`, all 11 packaging/release tests (`test_appimage*.py`, `test_flatpak_packaging.py`, `test_build_{macos,windows}_app.py`, etc.), bootstrap/toolchain tests (`test_bootstrap*.py`, `test_aapt2_host.py`, `test_lint.py`, `test_workflow.py`), Darwin/Win32 suites (`tests/darwin/` 283 files, `tests/win32/` 2 files), browser/WASM tests (`test_browser_site.py`, `test_wasm_*.py`), all 55 native C/C++ tests, all 647 Java tests (incl. M2a/b/c), and live ART+Daemon+Broker probes (`broker_bind_probe.py`, `job_crash_host.py`, `sync_dispatch_apk_probe.py`, etc.).
- **Live execution status:** `cargo test`, `rust/tests/parity/`, and `rust/tests/e2e/` were **not executed** during this audit and remain unverified here.

### 5.4 Build, CI, Nix & Release Pipeline Cutover Status
`rust/` is **not wired into any repository build, test, CI, Nix, or release pipeline**:
- **`Makefile` (97 KB):** `0` Rust/Cargo matches.
- **`mk/` (9 files):** `0` Rust/Cargo matches.
- **`flake.nix`:** `0` Rust/Cargo matches (no `rustc`, `cargo`, or `rustfmt` in devShell).
- **`.github/workflows/` (5 files):** `0` Rust matches (`browser-appimage.yml:181,199,201,208,212` builds `shiraz-web` from `go-server/`, **not** `rust/apps/shiraz-web`).
- **`scripts/`:** Only 2 incidental references — `bootstrap_guest_toolchain.py:36,53-54` (reads `rustc` sysroot for license files) and `commit_guard.py:101-109` (SHA-256 pins for 3 vendored ICC files in `rust/third_party/skia-rs/`).

### 5.5 Monolithic Files (Exceeding 600 LOC Guideline)
Per [rust-refactor-blueprint.md](file:///home/spectre/shiraz/codes/shiraz/docs/spec/rust-refactor-blueprint.md#L128), modules should target 150–450 LOC with a review flag above 600 LOC. Across the 30 workspace members, **46 `.rs` files are ≥ 600 LOC** (`36` in `src/`/`examples/`, `10` in `tests/`).

| # | LOC | Path (relative to `rust/`) | Kind | # | LOC | Path (relative to `rust/`) | Kind |
| ---: | ---: | --- | --- | ---: | ---: | --- | --- |
| 1 | 4,892 | `crates/services/shiraz-registry/src/apk_signer.rs` | `src` | 11 | 1,561 | `crates/art/shiraz-art/src/art_command.rs` | `src` |
| 2 | 3,395 | `crates/services/shiraz-broker/src/dispatch.rs` | `src` | 12 | 1,515 | `crates/art/shiraz-art/src/art_runner.rs` | `src` |
| 3 | 2,648 | `apps/shiraz-daemon/tests/daemon_tests.rs` | `tests` | 13 | 1,462 | `crates/apk/shiraz-apk/src/manifest.rs` | `src` |
| 4 | 2,408 | `crates/services/shiraz-broker/tests/broker_tests.rs` | `tests` | 14 | 1,421 | `crates/apk/shiraz-apk/src/attributes.rs` | `src` |
| 5 | 2,316 | `crates/host/shiraz-gpu/src/lib.rs` | `src` | 15 | 1,395 | `crates/services/shiraz-session/tests/session_tests.rs` | `tests` |
| 6 | 2,306 | `crates/services/shiraz-registry/tests/registry_tests.rs` | `tests` | 16 | 1,358 | `crates/art/shiraz-art/tests/art_tests.rs` | `tests` |
| 7 | 2,136 | `crates/apk/shiraz-apk/tests/apk_unit_tests.rs` | `tests` | 17 | 1,295 | `apps/shiraz-cli/tests/cli_tests.rs` | `tests` |
| 8 | 1,997 | `crates/services/shiraz-session/src/host_session.rs` | `src` | 18 | 1,166 | `crates/services/shiraz-broker/tests/stores_and_schedulers_tests.rs` | `tests` |
| 9 | 1,692 | `crates/services/shiraz-broker/src/server.rs` | `src` | 19 | 1,084 | `crates/services/shiraz-registry/src/descriptors.rs` | `src` |
| 10 | 1,689 | `apps/shiraz-daemon/src/server.rs` | `src` | 20 | 1,065 | `crates/services/shiraz-registry/src/components.rs` | `src` |

Other notable `src/` files > 900 LOC: `warm_pool.rs` (1,056), `accounts.rs` (1,048), `zip_bounds.rs` (1,044), `axml.rs` (1,013), `metadata.rs` (988), `jobs/store.rs` (960), `services.rs` (956), `arsc.rs` (916), `ipc.rs` (905). In excluded `third_party/skia-rs`: `skia-rs-canvas/src/canvas.rs` (5,882), `skia-rs-ffi/src/lib.rs` (5,363), `skia-rs-paint/src/filter.rs` (4,610).

### 5.6 `unsafe`, `unwrap()`, `expect()`, `todo!`, `unimplemented!`, `panic!` Hotspots
Counts exclude `//` line comments. `uw_src` = `.unwrap()` in `src/` before `#[cfg(test)]`; `uw_cfg_test` = after `#[cfg(test)]` in `src/`; `uw_tests` = under `tests/`.

| Member | `unsafe` kw | `unsafe {}` | `unsafe fn` | `unsafe impl` | `unwrap()` total | `uw_src` | `uw_cfg_test` | `uw_tests` | `expect()` | `todo!` | `unimpl!` | `panic!` |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `shiraz-types` | 0 | 0 | 0 | 0 | 28 | 0 | 0 | 28 | 0 | 0 | 0 | 0 |
| `shiraz-wire` | 0 | 0 | 0 | 0 | 66 | 0 | 0 | 66 | 0 | 0 | 0 | 1 |
| `shiraz-apk` | 5\* | 0 | 0 | 0 | 21 | 0 | 0 | 21 | 91 | 0 | 0 | 1 |
| `shiraz-android-fonts` | 115 | 82 | 23 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| `shiraz-android-process` | 75 | 53 | 15 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| `shiraz-gpu` | 427 | 273 | 122 | 0 | 52 | **49** | 0 | 3 | 17 | 0 | 0 | 5 |
| `shiraz-gpu-bench` | 47 | 36 | 11 | 0 | 6 | **6** | 0 | 0 | 5 | 0 | 0 | 0 |
| `shiraz-platform` | 0 | 0 | 0 | 0 | 110 | 0 | 0 | 110 | 0 | 0 | 0 | 0 |
| `shiraz-sandbox` | 26 | 24 | 0 | 0 | 20 | 0 | 0 | 20 | 0 | 0 | 0 | 0 |
| `shiraz-desktop` | 0 | 0 | 0 | 0 | 58 | 0 | 0 | 58 | 0 | 0 | 0 | 0 |
| `shiraz-resources` | 0 | 0 | 0 | 0 | 14 | 0 | 0 | 14 | 0 | 0 | 0 | 0 |
| `shiraz-art` | 2 | 2 | 0 | 0 | 0 | 0 | 0 | 0 | 171 | 0 | 0 | 0 |
| `shiraz-aot` | 2 | 2 | 0 | 0 | 127 | 0 | 0 | 127 | 0 | 0 | 0 | 0 |
| `shiraz-registry` | 0 | 0 | 0 | 0 | 95 | 0 | 92 | 3 | 240 | 0 | 0 | 3\*\* |
| `shiraz-broker` | 1 | 1 | 0 | 0 | 313 | 0 | 2 | 311 | 4 | 0 | 0 | 2 |
| `shiraz-session` | 3 | 3 | 0 | 0 | 10 | 0 | 0 | 10 | 196 | 0 | 0 | 0 |
| `shiraz-cli` | 5 | 5 | 0 | 0 | 129 | 0 | 0 | 129 | 6 | 0 | 0 | 0 |
| `shiraz-daemon` | 2 | 2 | 0 | 0 | 378 | 0 | 0 | 378 | 1 | 0 | 0 | 0 |
| `shiraz-sandbox-exec` | 0 | 0 | 0 | 0 | 25 | 0 | 0 | 25 | 0 | 0 | 0 | 0 |
| *All 11 stub members* | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| **Total (30 members)** | **710** | **483** | **171** | **0** | **1,452** | **55** | **94** | **1,303** | **731** | **0** | **0** | **12** |
| *Excl.* `skia-rs` | 665 | 229 | 241 | 1 | 1,048 | 177 | 871 | 0 | 252 | 0 | 0 | 37 |

- \*All 5 `unsafe` hits in `shiraz-apk` are string literals (`"duplicate or unsafe archive entry"` / `"unsafe resource path"`); **0 actual `unsafe` code**.
- **94.2% of real `unsafe` keywords** (`664 / 705`) sit in the 4 FFI/GPU crates (`shiraz-gpu` 427, `shiraz-android-fonts` 115, `shiraz-android-process` 75, `shiraz-gpu-bench` 47).
- **Zero `todo!()` or `unimplemented!()`** across all 30 members and `third_party/skia-rs`.
- **Production `.unwrap()` is confined to GPU crates** (`49` in `shiraz-gpu`, `6` in `shiraz-gpu-bench`); note `.expect()` counts (`731` total) are not split between `src/` and `tests/`.
- \*\*In `shiraz-registry/src/apk_signer.rs`, both `panic!` sites inspected (`lines 4186, 4713`) are inside `#[cfg(test)]` (which begins at line `2680`).

---

## 6. Prioritized Roadmap to Parity & Safe Cutover

### P0 — Security, Correctness & CI Gate Blockers (Before Any Linux Cutover)
1. **Verify & gate existing Rust test suites in CI**: Add `rustc`/`cargo`/`rustfmt`/`clippy` to `flake.nix` and create a dedicated `.github/workflows/rust.yml` (or job in `quality.yml`) running `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `rust/tests/parity/` + `rust/tests/e2e/`. *Exit criterion:* green CI on `x86_64-unknown-linux-gnu` and cross-check on `aarch64-unknown-linux-gnu`.
2. **Harden `shiraz-registry` & `apk_signer.rs` (and resolve `shiraz-verify` split)**: Move the verifier core into `shiraz-verify` (making it `&[u8]`/`Read+Seek` `wasm32`-ready) or remove the empty scaffold/unused dependency; add full v3/v3.1 proof-of-rotation lineage (`0x3BA0_6F8C`) verification, duplicate Signing Block ID rejection, `additional_attrs` trailing-byte assertion, `0xBEEF_F00D` stripping check, multi-signer SDK range continuity, and a 1 GiB cap inside the verifier; evaluate replacing hand-rolled RSA/ECDSA/Ed25519 with audited crates (`ring`/`rsa`/`p256`/`ed25519-dalek`). *Exit criterion:* passes all `test_apk_verifier.py` vectors plus rotation/duplicate-ID/stripping negative tests.
3. **Fix `shiraz-registry` policy bugs**: Reject `isolated=true` in `authorize_service_tx` (`components.rs:387-392`); propagate `RegistryError::Format` instead of swallowing it in `reconcile_jobs_on_enroll_tx` (`enroll.rs:228-235`). *Exit criterion:* matching negative tests in `registry_tests.rs` and `part4_registry_parity.py`.
4. **Restore security hardening in `shiraz-android-fonts` & fix variadic `open`/`open64`**: Restore the 18-font allowlist, `O_NOFOLLOW`/`O_NONBLOCK`/`O_CLOEXEC`/`S_ISREG`/64 MiB checks, `pthread_once` `dlsym` cache, and proper variadic C ABI signatures (via C shim or `c_variadic`) in both `shiraz-android-fonts` and `shiraz-android-process`; add unit tests. *Exit criterion:* passes font/process interposition tests with zero UB under ASan/UBSan or C ABI harness.
5. **Close Linux `shiraz-cli` / `shiraz-daemon` / `shiraz-broker` parity gaps**:
   - Wire `shiraz-broker`'s `CommandWorkerSpawner` to native Rust `shiraz-cli` hidden workers (with Python fallback behind flag if desired) and update `job-service-unit`.
   - Fix `shiraz-daemon` `launch` already-running behavior (`LaunchAlreadyRunning`), add `native_code` to `LaunchArgs` and `launch-app`, add `--no-sandbox` to `launch-app`, fix `--version` with subcommands, sort fast-path IPC JSON keys, and align fallback socket naming (`shiraz-runtime-<uid>` vs `shiraz-rt-<uid>`).
   - Implement unregistered `--native-split` in `shiraz-cli/src/commands/run.rs` and `shiraz-art/src/art_runner.rs`.
   - Reconcile `MAX_LEASES_PER_SESSION` (`32` vs `4`), `resolve_service_process_name` isolated naming, and `SHIRAZ_ANDROID_MODEL` default (`"Shiraz Linux"`).
   - *Exit criterion:* `rust/tests/integration/` populated with real ART + Daemon + Broker probes (replacing Python probes) passing on `x86_64` and `aarch64`.

### P1 — Post-Baseline Drift Sync (`94621e6c` → `v0.372.1`) & macOS Parity
1. **Sync macOS Seatbelt & `art_runner.rs` drift (`7565cacc`, `b6056e79`, `3c8e1b77`)**: Add `(allow device-camera)` and both `(allow file-issue-extension ...)` blocks to `darwin_seatbelt.rs`; add `SHIRAZ_PRESENT_SAMPLES`, `SHIRAZ_LOCAL_SOCKET_DIR`, `.local/var/cache/fontconfig`, and `_CS_DARWIN_USER_CACHE_DIR` Metal cache dirs to `art_runner.rs:1125-1153`.
2. **Unblock macOS `WarmArtPool`, AOT & Daemon (`24174f9f`, `6e1814ac`)**: Change `host_session.rs:1105` from `cfg!(target_os = "linux")` to Linux+Darwin; forward `FONTCONFIG_`/`MTL_`/`VK_`/`MVK_` prefixes and preserve inherited `SHIRAZ_GUEST_LOADER=1`; add `SHIRAZ_VULKAN_ICD` / MoltenVK setup in `shiraz-art/src/{darwin,warm_pool}.rs`; fix Darwin standby log path & 12s timeout; add `SHIRAZ_DARWIN_JIT` guard in `prepare_direct_activity_ref`; add Darwin branch to `shiraz-aot/src/warm_files.rs`; gate `optimizer.rs`, `server.rs` (`WAYLAND_DISPLAY`, `jit`, MIME handler, `/proc/{pid}`), and `resources.rs` (`socket_peercred`) behind `#[cfg(target_os = "linux")]`.
3. **Sync Darwin interpose & cache catalog (`805cdeb6`, `81928f70`)**: Add Mach-O `__DATA,__interpose` + `getprogname()` fallback to `shiraz-android-fonts`/`shiraz-android-process`; port `darwin_maps.py:cache_catalog_fd()` into `shiraz-platform`.
4. **Verify remaining `src/shiraz/` drift**: Diff-audit `67edfe3c` (`manifest.py`) and `6852602f` (`aot_cache.py`, `warm_pool.py`, `spectre_daemon.py`, `__main__.py`) against `rust/`; clear the 6 `cargo check` warnings.
   - *Exit criterion:* macOS CI builds & passes `shiraz-cli`, `shiraz-daemon`, `shiraz-sandbox`, `shiraz-art`, and `shiraz-session` tests with live `WarmArtPool`.

### P2 — F-Droid, Packaging, `wasm32`, Browser Builder & Windows Portability
1. **Implement `shiraz-fdroid`**: Add workspace HTTPS/TLS crate (e.g., `rustls` + `ureq`/`reqwest`), port `fdroid.py` index-v1 JAR/PKCS#7/pinned fingerprint/catalog/bounded fetcher, and wire `commands/fdroid.rs`. *Exit criterion:* passes `test_fdroid.py` differential parity.
2. **Unblock `wasm32` & implement `shiraz-ostree` + `shiraz-pkg` + `shiraz-builder-wasm`**: Decouple `shiraz-pkg` from `shiraz-platform`/`shiraz-desktop` (fix `errno v0.3.15` failure); add optional `xz2`/`lzma` feature; port GVariant, OSTree static delta, `SHIRAZFP`, AppImage `SHIRAZ01` (with `1f4f4fc3` `liblog.so` scan order), Flatpak, macOS `.app`/notarization/sidecar ZIP (`ccdfdb01`, `57c743e8`, `376d2497`), Windows MSIX, and `.deb`; create `rust/apps/shiraz-builder-wasm/` exporting all 7 `go-wasm` JS entrypoints. *Exit criterion:* byte-verified `SHIRAZ01` and `SHIRAZFP` outputs on both native and `wasm32`.
3. **Implement `shiraz-appimage-run`**: Port `packaging/app_run.cpp` + `offline.h` (inherited `S_ISSOCK` closer before seccomp) + `go-wasm/launcher/main.go` (`SHIRAZ01` overlay) + `--help`-before-`launch.properties` (`4eb99d9c`) + `--diagnose` + `--no-sandbox`. *Exit criterion:* passes `test_appimage_launcher.py` parity.
4. **Windows portability**: Replace silent `flock_file` no-op with `LockFileEx`, implement `atomic_symlink`/CSPRNG/boot-identity/elapsed-clock/Named-Pipe IPC abstraction in `shiraz-platform`/`shiraz-registry`/`shiraz-broker`, and wire `win32_job.rs` (`JobObject` + `CreateRestrictedToken` + RAII handle close) into `prepare_sandbox_launch`. *Exit criterion:* `cargo check --workspace` passes on `x86_64-pc-windows-msvc` and `win32_job.rs` is enforced on launch.
5. **Implement `framework_resources.py` & `shiraz-resources` OS backends**: Confirm whether `framework_resources.py` is still needed at runtime/build; replace hardcoded Darwin/Win32/Web device strings in `shiraz-resources` with real OS probes.

### P3 — Optional Parity, GPU Fixes, Modularization & Legacy Cutover
1. **Fix `shiraz-gpu` defects (or keep Skia C++ default)**: Wire or remove `state.gpu_shadow` (`lib.rs:2055-2066`), export `Java_shiraz_runtime_NativeGpu_runtimeShader` (or explicitly fall back to C++ `native/gpu.cpp`), implement `ripple` sparkle shader, replace the 49 production `.unwrap()` calls in `shiraz-gpu/src/` (35 in `dmabuf.rs`, 11 in `lib.rs`, 2 in `jni_helpers.rs`, 1 in `gpu_clock.rs`), and decide whether to enable `skia-rs-gpu`'s `metal`/`vulkan` backends or stay on `native/gpu.cpp`.
2. **Optional replacements (`shiraz-web`, `shiraz-warm-pool-jni`, `crates/ndk/*`)**: Decide explicitly whether to keep `go-server/` and C++17/ObjC++ `native/` (per blueprint §3) and remove dead scaffolds, or fund full rewrites (HTTP/WebRTC/`ffmpeg` server for `shiraz-web`, 3 JNI symbols for `shiraz-warm-pool-jni`).
3. **Decompose > 600 LOC monoliths**: Split `apk_signer.rs` (4,892), `dispatch.rs` (3,395), `shiraz-gpu/src/lib.rs` (2,316), `host_session.rs` (1,997), `broker/src/server.rs` (1,692), `daemon/src/server.rs` (1,689), `art_command.rs` (1,561), and `art_runner.rs` (1,515) into 150–450 LOC modules per blueprint §2.
4. **Blueprint Part 9 cutover**: Update `Makefile`, `mk/`, `.github/workflows/`, and release packaging to ship Rust binaries by default, soak-test on Linux `x86_64`/`aarch64` (including Poco F1), macOS, and Windows, then retire superseded `src/shiraz/`, `packaging/app_run.cpp`, and `go-wasm/` modules.
