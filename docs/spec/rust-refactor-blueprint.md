# Shiraz Incremental Rust Refactor Blueprint & Folder Structure

> **Status:** Master Refactor Plan (Step 2) · **Baseline:** Shiraz `0.363.2` · **Strategy:** Isolated `rust/` Workspace + Part-by-Part Rewrite (Existing Files Untouched)

This document defines the folder structure and part-by-part plan for rewriting Shiraz in Rust inside a **single self-contained folder (`codes/shiraz-core/rust/`)** without modifying or moving any existing repository files (`src/`, `native/`, `java/`, `Makefile`, `go-wasm/`, `packaging/`, `scripts/`, `tests/`) until every rewritten part is built, parity-verified, and explicitly approved for cutover.

---

## 1. Core Constraint: Zero Touch on Existing Files During Rewrite

1. **All new Rust code, Cargo manifests, tests, and parity harnesses live exclusively inside `codes/shiraz-core/rust/`.**
2. **Existing files stay completely untouched** (`src/shiraz/`, `native/`, `include/`, `java/`, `optional-java/`, `go-wasm/`, `go-server/`, `macos/`, `packaging/`, `patches/`, `Makefile`, `mk/`, `scripts/`, `tests/`).
3. `rust/.gitignore` ignores `/target/` locally inside `rust/`, so even root `.gitignore` and `Makefile` need zero edits during Parts 1–8.
4. Existing Python/C++/Java code remains the live reference oracle: every Rust Part is verified directly against `../src/shiraz/` and `../tests/` via differential parity scripts inside `rust/tests/parity/`.
5. **Cutover & legacy cleanup (Part 9)** happens **only later**, after the rewritten Rust components are proven end-to-end and explicitly approved.

---

## 2. Folder Structure (`codes/shiraz-core/rust/`)

Inside `codes/shiraz-core/rust/`, libraries are organized by **domain** (`crates/<domain>/<crate>`) across strict dependency layers (`L0 → L4`), and runnable binaries live in `apps/`. This guarantees zero flat-folder sprawl and zero monoliths from day one—and can later be promoted cleanly to repo root or kept permanently under `rust/`.

```text
codes/shiraz-core/
├── (existing project untouched: src/, native/, include/, java/, go-wasm/, go-server/,
│    macos/, packaging/, patches/, Makefile, mk/, scripts/, tests/, docs/, ...)
│
└── rust/                                # ═══ SELF-CONTAINED RUST REWRITE FOLDER ═══
    ├── .gitignore                       # Ignores /target/ locally
    ├── Cargo.toml                       # Workspace manifest (edition = "2024", resolver = "2")
    ├── Cargo.lock                       # Locked workspace dependencies
    ├── rustfmt.toml                     # Shared formatting rules
    │
    ├── crates/                          # ═══ RUST LIBRARIES (domain-grouped, strict L0 → L4 DAG) ═══
    │   ├── core/                        # L0 — Pure no-IO foundation (wasm32-compatible)
    │   │   ├── shiraz-types/            #   Validated PackageName, ComponentName, Sha256, Uid,
    │   │   │                            #   Abi, HostOs, LaunchSettings, DeviceProfile, Error, Limits
    │   │   └── shiraz-wire/             #   All canonical binary/text codecs (zero socket IO):
    │   │                                #   1ZHS (12B), WarmPool SEQPACKET, control.sock JSON,
    │   │                                #   host_control JSON, ProcessControl, SHZMAP2, SHZF,
    │   │                                #   .spr prefs, Java properties_text
    │   │
    │   ├── apk/                         # L1 — Pure Android binary & verification engines (wasm32-compatible)
    │   │   ├── shiraz-apk/              #   Bounded ZIP, DEX scan, AXML BinaryXml, resources.arsc
    │   │   │                            #   ResourceTable, manifest_flags (API-27), icon extractor,
    │   │   │                            #   ELF DT_NEEDED/DYNSYM, application_metadata
    │   │   ├── shiraz-verify/           #   In-process APK Signature Scheme v1/v2/v3 verifier
    │   │   │                            #   (replaces external JVM apksig-8.9.3 subprocess)
    │   │   └── shiraz-fdroid/           #   F-Droid index-v1 PKCS#7 RSA verifier, catalog builder,
    │   │                                #   SHA-256 bounded HTTPS APK fetcher
    │   │
    │   ├── host/                        # L1–L2 — Cross-platform OS adapters & security
    │   │   ├── shiraz-platform/         #   OS paths (XDG / ~/Library / %LOCALAPPDATA%), advisory locks,
    │   │   │                            #   NixOS stub-ld & /proc/self/maps loader/lib recovery,
    │   │   │                            #   big.LITTLE CPU affinity & GPU devfreq launch boost
    │   │   ├── shiraz-sandbox/          #   Unified SandboxPolicy + OS backends:
    │   │   │                            #   Linux (Landlock v1-v3, PR_SET_NO_NEW_PRIVS, rlimit, seccomp-BPF),
    │   │   │                            #   macOS (Seatbelt SBPL + entitlements), Win32 (Job + RestrictedToken)
    │   │   └── shiraz-desktop/          #   Freedesktop .desktop/icons/MIME/autostart, fallback PNG,
    │   │                                #   macOS ~/Applications .app, Windows Start Menu launchers
    │   │
    │   ├── runtime/                     # L2–L3 — Registry, AOT, warm pool, launcher & async broker
    │   │   ├── shiraz-registry/         #   SQLite PackageRegistry (exact PRAGMA user_version=20,
    │   │   │                            #   19 tables, 5 triggers, UIDs 10000-19999, leases,
    │   │   │                            #   quiesce/resume/retire, component/permission resolution)
    │   │   ├── shiraz-aot/              #   Persistent AOT cache (boot.art, framework/warm-pool/app .odex),
    │   │   │                            #   dex2oat command wrapper, stat-cached readiness, MemoryWarmer (mmap)
    │   │   ├── shiraz-broker/           #   Tokio async ServiceBroker (~40 JSON+SCM_RIGHTS ops),
    │   │   │                            #   JobScheduler (timer heap + constraints + flock recovery),
    │   │   │                            #   SyncScheduler, AccountStore, PendingIntentDispatch, Receivers
    │   │   └── shiraz-runtime/          #   HostSession, WarmArtPool (SOCK_SEQPACKET + SCM_RIGHTS),
    │   │                                #   ART launch_command builder, ProcessControl, foreground admission,
    │   │                                #   direct & sandboxed activity/service/receiver/job spawn
    │   │
    │   ├── packaging/                   # L3 — Unified packaging core (native + wasm32)
    │   │   ├── shiraz-ostree/           #   Canonical GVariant + OSTree static-delta + SHIRAZFP (wasm32-safe)
    │   │   └── shiraz-pkg/              #   AppImage (SHIRAZ01), Flatpak, macOS .app, Win32 portable/MSIX, .deb
    │   │
    │   └── ffi/                         # L4 (Optional) — Audited C-ABI staticlib/cdylib bridges for C++/JNI
    │       ├── shiraz-warm-pool-jni/    #   Drop-in Rust libshiraz-warm-pool.so
    │       ├── shiraz-binder-core/      #   AParcel cursor + AIBinder state machine
    │       ├── shiraz-window-queue/     #   4-slot ANativeWindow mailbox queue (invariant C1)
    │       ├── shiraz-media-container/  #   ISO BMFF MP4 + WAV mux/demux
    │       └── shiraz-elf-loader/       #   ELF64 ET_DYN parser/relocator + OBB v1 + guest ABI scanner
    │
    ├── apps/                            # ═══ EXECUTABLE BINARIES ═══
    │   ├── shiraz-cli/                  #   Multicall `shiraz` (`src/commands/{inspect,run,app,daemon,desktop,fdroid,jobs,package}.rs`)
    │   ├── shiraz-daemon/               #   Native SpectreOS/Wisp warm daemon (`control.sock` + `status.json`)
    │   ├── shiraz-sandbox-exec/         #   Tiny pre-exec sandbox helper (replaces Python sandbox_exec.py)
    │   ├── shiraz-appimage-run/         #   SHIRAZ01 AppImage launcher (replaces packaging/app_run.cpp)
    │   └── shiraz-web/                  #   Optional Rust WebRTC streaming server (replaces go-server/)
    │
    └── tests/                           # ═══ SELF-CONTAINED PARITY & INTEGRATION SUITE ═══
        ├── parity/                      #   Differential oracle scripts comparing rust/ vs ../src/shiraz/
        ├── integration/                 #   Rust + standalone ART + Daemon end-to-end tests
        └── fixtures/                    #   Golden wire/JSON/SQLite test vectors
```

### Strict Dependency DAG (Zero Cycles, `wasm32`-Safe Core)

```mermaid
flowchart BT
    L0["L0 crates/core: shiraz-types, shiraz-wire (no IO, wasm32)"]
    L1P["L1 crates/apk: shiraz-apk, shiraz-verify, shiraz-fdroid (wasm32-ready)"]
    L1H["L1 crates/host: shiraz-platform, shiraz-sandbox, shiraz-desktop"]
    L2R["L2 crates/runtime: shiraz-registry, shiraz-aot"]
    L3R["L3 crates/runtime: shiraz-broker, shiraz-runtime"]
    L3P["L3 crates/packaging: shiraz-ostree, shiraz-pkg"]
    APPS["L4 apps/: shiraz-cli, shiraz-daemon, shiraz-sandbox-exec, shiraz-appimage-run, shiraz-web"]
    FFI["L4 crates/ffi/: optional C-ABI native bridges"]

    L0 --> L1P
    L0 --> L1H
    L1P --> L2R
    L1H --> L2R
    L2R --> L3R
    L1H --> L3R
    L1P --> L3P
    L1H --> L3P
    L3R --> APPS
    L3P --> APPS
    L0 --> FFI
    L1P --> FFI
```

### Internal Module Layout Standard (Preventing New Monoliths)

Every crate keeps modules small and single-purpose (target **150–450 LOC/file**, review flag above 600 LOC):

- `rust/crates/apk/shiraz-apk/src/`: `lib.rs`, `zip_bounds.rs`, `dex.rs`, `axml.rs`, `arsc.rs`, `attributes.rs`, `manifest.rs`, `manifest_flags.rs`, `icon.rs`, `elf.rs`, `metadata.rs`
- `rust/crates/host/shiraz-platform/src/`: `lib.rs`, `paths.rs`, `abi.rs`, `lock.rs`, `nix_env.rs`, `perf_boost.rs`
- `rust/crates/host/shiraz-sandbox/src/`: `lib.rs`, `policy.rs`, `linux_landlock.rs`, `linux_seccomp.rs`, `darwin_seatbelt.rs`, `win32_job.rs`
- `rust/crates/runtime/shiraz-registry/src/`: `lib.rs`, `schema.rs`, `migrations.rs`, `uid.rs`, `enroll.rs`, `lease.rs`, `permissions.rs`, `components.rs`, `lifecycle.rs`
- `rust/crates/runtime/shiraz-broker/src/`: `lib.rs`, `server.rs`, `dispatch.rs`, `services.rs`, `receivers.rs`, `jobs/{mod,store,scheduler,constraints,recovery,worker}.rs`, `sync/{mod,scheduler,dispatch}.rs`, `accounts.rs`, `pending_intent.rs`
- `rust/crates/runtime/shiraz-runtime/src/`: `lib.rs`, `art_command.rs`, `warm_pool.rs`, `host_session.rs`, `host_control.rs`, `process_control.rs`, `admission.rs`, `profile.rs`

---

## 3. Language Ownership Boundaries

| Layer | Steady-State Language | Rationale |
|---|---|---|
| Host control plane (`rust/crates/*`, `rust/apps/shiraz-*`) | **Rust** | Removes Python startup/memory overhead on phones & desktops, unlocks native Windows parity, unifies CLI + Daemon + WASM parsers, hardens binary parsing |
| Browser Builder & AppImage Launcher (`rust/apps/shiraz-builder-wasm`, `rust/apps/shiraz-appimage-run`) | **Rust (`wasm32` + native)** | Eliminates duplicated `go-wasm` AXML/ARSC/OSTree code and `packaging/app_run.cpp` |
| Android API 35 Framework & ART Runtime (`java/`) | **Java 8 bytecode** | Required by ART for Android DEX apps; stays untouched |
| Graphics/Media SDK Adapters (`native/`) | **C++17 / ObjC++** | Tightly coupled to `Skia`, `SDL2`, `libandroidfw`, standalone ART `patches/`, and Apple ObjC++ frameworks; stays untouched (optional FFI staticlibs in `rust/crates/ffi/` later) |
| macOS GUI Shelf (`macos/Launcher/`) | **SwiftUI** | Native macOS UI; talks to `shiraz` CLI/session |

---

## 4. Exact Part-by-Part Migration Plan (All Inside `rust/`)

Every Part builds strictly inside `codes/shiraz-core/rust/` and is validated with `cargo` tests plus differential parity tests against the untouched Python reference in `../src/shiraz/`.

| Part | Crates / Binaries Created in `rust/` | Mirrors / Replaces (Untouched Until Cutover) | Reference Specs | Exit Gate |
|---|---|---|---|---|
| **Part 1: Workspace & Core Primitives** | `rust/Cargo.toml`, `rust/.gitignore`, `rust/rustfmt.toml`, `crates/core/shiraz-types`, `crates/core/shiraz-wire`, `crates/host/shiraz-platform`, `tests/parity/part1_wire_platform.py` | `architecture.py`, `host_layout.py`, `platform_paths.py`, `launch_settings.py`, `nix_env.py`, `broker_wire.py`, `pending_intent_wire.py`, `sync_dispatch_wire.py`, `job_work_wire.py`, `warm_pool.py` (payload codec), `darwin_maps.py`, `properties_text()` | [Spec 02](runtime-launch-and-warm-pool.md), [Spec 03](service-broker-and-background-ipc.md) | `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo check --target wasm32-unknown-unknown -p shiraz-types -p shiraz-wire`, byte-for-byte parity vs Python golden vectors |
| **Part 2: APK Inspector, AXML/ARSC, ELF, Verifier & F-Droid** | `crates/apk/shiraz-apk`, `crates/apk/shiraz-verify`, `crates/apk/shiraz-fdroid`, `tests/parity/part2_apk_parity.py` | `apk.py`, `manifest.py`, `android_attributes.py`, `manifest_flags.py`, `app_icon.py`, `framework_resources.py`, `elf.py`, `native_payload.py`, `apk_signer.py`, `apk_verifier.py`, `fdroid.py` | [Spec 01](apk-and-package-registry.md) | Identical JSON/metadata output vs `../tests/test_apk*.py`, `test_manifest*.py`, `test_fdroid*.py`, plus live Delta Chat & OsmAnd APKs (`resolve_label` <5 ms vs 1,661 ms); in-process APK v1/v2/v3 verification (no JVM `apksig`); `wasm32` build passes |
| **Part 3: Cross-Platform Sandbox & `shiraz-sandbox-exec`** | `crates/host/shiraz-sandbox`, `apps/shiraz-sandbox-exec`, `tests/parity/part3_sandbox_parity.py` | `sandbox.py`, `sandbox_exec.py`, `native/sandbox_linux.cpp` (unified) | [Spec 04](security-and-sandboxing.md) | Matches all `../tests/test_sandbox.py` Landlock, seccomp `--no-network`, Seatbelt SBPL, and Win32 Job assertions; adds Linux `setrlimit`, NixOS read-only mounts, and Win32 `CreateRestrictedToken` |
| **Part 4: SQLite `PackageRegistry` & Policy Engine** | `crates/runtime/shiraz-registry`, `tests/parity/part4_registry_parity.py` | `package_registry.py`, `installed.py` | [Spec 01](apk-and-package-registry.md) | Opens and operates on existing `registry.sqlite` (`PRAGMA user_version = 20`, 19 tables, 5 triggers, UIDs `10000–19999`, quiesce/resume/retire) with zero schema drift and cross-platform advisory locks |
| **Part 5: AOT Cache, `MemoryWarmer`, `WarmArtPool`, Desktop & Runtime** | `crates/runtime/shiraz-aot`, `crates/host/shiraz-desktop`, `crates/runtime/shiraz-runtime`, `tests/parity/part5_runtime_parity.py` | `aot_cache.py`, `warm_pool.py`, `desktop_install.py`, `runtime.py`, `host_session.py`, `host_control.py`, `process_control.py`, `foreground_admission.py`, `app_worker.py`, `darwin_app.py` | [Spec 02](runtime-launch-and-warm-pool.md) | Exact ART command/env parity vs `../tests/test_runtime_launch.py` & `test_spectre_daemon.py`; live `SOCK_SEQPACKET`+`SCM_RIGHTS` handoff to `WarmPoolRunner.java`; supports sandboxed direct/warm launches |
| **Part 6: Native `shiraz-daemon` & Multicall `shiraz-cli`** | `apps/shiraz-daemon`, `apps/shiraz-cli` (multicall `shiraz` / `shiraz-ctl` / `shiraz-launch` / `shiraz-install-apk`) | `spectre_daemon.py`, `cli.py`, `__main__.py`, `bin/shiraz-*` | [Spec 02](runtime-launch-and-warm-pool.md) | Drop-in compatible with Wisp `control.sock` & `status.json`; CLI `shiraz ctl status` <5 ms (down from 140 ms); standalone `aarch64` binary tested live on Poco F1 with Delta Chat & OsmAnd |
| **Part 7: Tokio Async `ServiceBroker` & Background Schedulers** | `crates/runtime/shiraz-broker`, `tests/parity/part7_broker_parity.py` | `service_broker.py` + 25 `service_*`/`receiver_*`/`job_*`/`sync_*`/`account_*`/`pending_intent_*` files | [Spec 03](service-broker-and-background-ipc.md) | Full ~40-op wire parity with Java `ServiceBrokerClient`, `ServiceRunner`, `ReceiverRunner`, `JobRunner`; Tokio deadline timer heap replacing 1 s polling; cross-platform IPC trait |
| **Part 8: Unified Packaging (Native + WASM)** | `crates/packaging/shiraz-ostree`, `crates/packaging/shiraz-pkg`, `apps/shiraz-appimage-run` (+ optional `apps/shiraz-web`) | `scripts/build_{appimage,flatpak,macos_app,windows_app}.py`, `packaging/app_run.cpp`, `go-wasm/` | [Spec 08](companions-build-and-testing.md) | Byte-verified `SHIRAZ01` AppImage & `SHIRAZFP` Flatpak output from both native CLI and `wasm32` target of `shiraz-pkg`/`shiraz-ostree` |
| **Part 9 (Deferred Cutover — Only When Approved)** | Optional `crates/ffi/*` + explicit cutover wiring (`Makefile`, `shiraz.nix`, CI, retiring `src/shiraz/`, optional repo-wide folder cleanup of `native/`/`java/`/`patches/`/`scripts/`) | Legacy wiring & retirement | All specs (`01–08`) | Executed only after Parts 1–8 are verified and explicitly approved for production switchover |

---

## 5. Step-2 Execution Protocol (Planner + Sonnet 5.5 Worker)

For each Part (`Part 1` → `Part 8`), all work stays inside `codes/shiraz-core/rust/`:

1. **Plan & Contract (Planner):** Lock exact crate file layout, public Rust types/traits, error variants, and parity assertions directly from `docs/spec/*.md`.
2. **Implement (Worker — Sonnet 5.5):** Write only the crates/binaries/tests inside `codes/shiraz-core/rust/` for that Part. Keep modules <500 LOC, zero `unwrap()`/`expect()` on untrusted input, zero `unsafe` outside isolated OS/FFI modules with `// SAFETY:` comments, and include Python↔Rust parity tests in `rust/tests/parity/`.
3. **Verify & Gate (Planner):** Run `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (all using `--manifest-path codes/shiraz-core/rust/Cargo.toml`), plus differential parity checks against untouched `src/shiraz/`. For Parts 3, 5, 6, 7, cross-compile `aarch64-unknown-linux-gnu` and test live on Poco F1 before advancing.
4. **Keep Existing Repo Clean:** Verify `git -C codes/shiraz-core status` shows **zero modifications to existing code files** throughout Parts 1–8 (only additions under `rust/` and spec updates under `docs/spec/`).
