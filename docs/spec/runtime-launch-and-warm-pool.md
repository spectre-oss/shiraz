# Shiraz Runtime Launch Pipeline, Warm Pool, AOT Cache & Cross-Platform Launchers

**Repository:** `shiraz-core` (`VERSION` `0.363.2`)  
**Scope:** Standalone ART activity/service/receiver/job launch pipeline, `HostSession` supervision, `WarmArtPool` (Zygote-style standby), persistent AOT cache, `MemoryWarmer`, SpectreOS warm daemon (`ShirazDaemon`), NixOS self-healing loader, CLI/fast IPC, and cross-platform path/desktop launchers.

---

## 1. Scope & Architecture

Shiraz (`0.363.2`) executes Android APKs directly on a host OS using standalone AOSP ART (`dalvikvm`/`dalvikvm64` and `dex2oat`) without a container, VM, or kernel Binder driver. The runtime launch subsystem spans four layers:

1. **CLI & Fast IPC Entry ([`__main__.py`](../../src/shiraz/__main__.py), [`cli.py`](../../src/shiraz/cli.py)):** Routes `ctl` and `launch-app` directly to `control.sock` when active (avoiding heavy module imports) or dispatches full CLI commands (`run`, `run-session`, `serve-session`, `daemon`, `install-app`, `install-desktop`, etc.).
2. **Daemon, Warming & AOT Cache ([`spectre_daemon.py`](../../src/shiraz/spectre_daemon.py), [`aot_cache.py`](../../src/shiraz/aot_cache.py), [`warm_pool.py`](../../src/shiraz/warm_pool.py)):** `ShirazDaemon` coordinates background AOT compilation (`boot.art`, `shiraz-framework.odex`, `shiraz-warm-pool.odex`, `<sha256>.odex`), `MemoryWarmer` (`mmap` + `MADV_WILLNEED`), Freedesktop XDG integration, GPU `devfreq` boosts, and a 1-slot `WarmArtPool` standby `dalvikvm` process.
3. **Host Supervision & Admission ([`host_session.py`](../../src/shiraz/host_session.py), [`host_control.py`](../../src/shiraz/host_control.py), [`foreground_admission.py`](../../src/shiraz/foreground_admission.py), [`app_worker.py`](../../src/shiraz/app_worker.py), [`process_control.py`](../../src/shiraz/process_control.py)):** `HostSession` enforces package registry leases, coordinates `ServiceBroker` channels, preempts conflicting background jobs via `foreground_admission.reserve`, and spawns either a supervised `shiraz.app_worker` process or (under strict non-sandboxed Linux conditions) a direct/`WarmArtPool` ART launch.
4. **ART Command Assembly & Host Adapters ([`runtime.py`](../../src/shiraz/runtime.py), [`nix_env.py`](../../src/shiraz/nix_env.py), [`platform_paths.py`](../../src/shiraz/platform_paths.py), [`desktop_install.py`](../../src/shiraz/desktop_install.py), [`darwin_app.py`](../../src/shiraz/darwin_app.py), [`darwin_maps.py`](../../src/shiraz/darwin_maps.py)):** Builds platform-specific ART argv/env, resolves NixOS `stub-ld` dynamic linkers from `/proc/self/maps`, constructs macOS `.app` wrappers and `SHZMAP2` cache catalogs, and installs Linux/macOS/Windows desktop launchers.

```mermaid
flowchart TD
    CLI["CLI / Desktop Launcher (__main__.py / cli.py)"] -->|fast Unix IPC| Sock["control.sock (ShirazDaemon)"]
    CLI -->|direct or supervised| HS["HostSession (host_session.py)"]
    Sock -->|launch| HS
    Sock -->|startup / refresh| Opt["Optimizer Thread"]
    Opt --> MW["MemoryWarmer (mmap + MADV_WILLNEED)"]
    Opt --> AOT["AOT Cache (dex2oat -> boot.art + .odex)"]
    Opt --> WP["WarmArtPool (1 idle dalvikvm standby)"]
    HS -->|reserve job slot| FA["foreground_admission.reserve"]
    HS -->|sandbox=True or non-Linux| Worker["shiraz.app_worker + ProcessControl"]
    HS -->|Linux + SHIRAZ_DIRECT_LAUNCH=1 + !sandbox| Direct{"WarmArtPool ready?"}
    Direct -->|yes| Handoff["SEQPACKET + SCM_RIGHTS -> WarmPoolRunner"]
    Direct -->|no| Cold["Direct dalvikvm Popen + BIG-core boost"]
    Worker --> RunAct["runtime.run_activity() -> Sandbox -> ART"]
    Handoff --> AR["ActivityRunner.main()"]
    Cold --> AR
    Nix["nix_env.ensure_nix_runtime_env()"] -.->|wraps dalvikvm & dex2oat| RunAct
    Nix -.-> AOT
    Nix -.-> WP
```

---

## 2. File & Module Inventory

| Relative Path | Role | Key Entrypoints / Symbols |
| :--- | :--- | :--- |
| [`src/shiraz/__main__.py`](../../src/shiraz/__main__.py) | Fast-path IPC shim and module entry | `_fast_ipc(argv)` |
| [`src/shiraz/cli.py`](../../src/shiraz/cli.py) | CLI parser and command dispatcher | `main(argv=None)` |
| [`src/shiraz/runtime.py`](../../src/shiraz/runtime.py) | Core ART launch builder, locks, metadata, runner | `run_activity`, `prepare_direct_activity`, `launch_command`, `runtime_inputs`, `package_session`, `package_timestamps`, `selected_device_profile`, `validate_device_profile`, `application_metadata`, `registry_metadata`, `run_service`, `run_receiver`, `run_job`, `activity_process_name`, `explicit_activity`, `darwin_fontconfig_failure`, `darwin_gles_environment`, `darwin_guest_bridge` |
| [`src/shiraz/host_session.py`](../../src/shiraz/host_session.py) | Multi-app supervisor and broker host | `HostSession` (`start`, `stop`, `collect`, `retire`, `quiesce`, `resume`, `wait`, `close`), `session_exit_status` |
| [`src/shiraz/host_control.py`](../../src/shiraz/host_control.py) | Stdin/stdout newline-JSON control server | `serve(registry, source, sink, ...)`, `unique_object` |
| [`src/shiraz/app_worker.py`](../../src/shiraz/app_worker.py) | Isolated worker process for `HostSession` | `main()` |
| [`src/shiraz/process_control.py`](../../src/shiraz/process_control.py) | Private worker-to-host PID & killpg channel | `ProcessControl`, `supervise_process` |
| [`src/shiraz/launch_settings.py`](../../src/shiraz/launch_settings.py) | Launch settings & embed path validation | `normalize_settings`, `_embed_paths` |
| [`src/shiraz/foreground_admission.py`](../../src/shiraz/foreground_admission.py) | Foreground vs job process serialization | `reserve(broker, package, sha256, process, timeout=60)` |
| [`src/shiraz/warm_pool.py`](../../src/shiraz/warm_pool.py) | Standby `dalvikvm` pool & CPU core boost | `WarmArtPool`, `DirectProcessControl`, `build_standby_command`, `encode_handoff_payload`, `warm_pool_available`, `detect_big_cpus`, `boost_process_big_cores` |
| [`src/shiraz/aot_cache.py`](../../src/shiraz/aot_cache.py) | Persistent XDG AOT compiler & warm-file list | `ensure_boot_and_framework_aot`, `ensure_warm_pool_aot`, `ensure_app_aot`, `boot_image_ready`, `framework_aot_ready`, `warm_pool_aot_ready`, `app_aot_ready`, `collect_warm_files`, `aot_cache_root`, `art_isa` |
| [`src/shiraz/spectre_daemon.py`](../../src/shiraz/spectre_daemon.py) | Long-lived warm daemon, `MemoryWarmer`, XDG bridge | `ShirazDaemon`, `MemoryWarmer`, `ctl_request`, `ensure_daemon_running`, `launch_app_via_daemon`, `install_app`, `uninstall_app`, `list_installed_apps`, `write_desktop_entry`, `ensure_mime_apk_handler`, `sync_autostart_entry`, `extract_launcher_icon_png`, `_boost_gpu_freq` |
| [`src/shiraz/nix_env.py`](../../src/shiraz/nix_env.py) | Self-healing NixOS `stub-ld` & `/nix/store` resolver | `ensure_nix_runtime_env`, `compute_nix_runtime_defaults`, `_is_nixos_stub_ld`, `_live_loader_from_proc_maps`, `_discover_live_nix_lib_dirs` |
| [`src/shiraz/desktop_install.py`](../../src/shiraz/desktop_install.py) | Cross-platform standalone APK desktop launchers | `install_desktop_app`, `uninstall_desktop_app`, `DesktopInstallResult` |
| [`src/shiraz/platform_paths.py`](../../src/shiraz/platform_paths.py) | Cross-platform OS identity & data/cache/config paths | `host_os`, `shared_library_name`, `host_shared_library_name`, `executable_name`, `data_home`, `cache_home`, `config_home`, `state_home`, `app_data_dir`, `app_cache_dir`, `host_path` |
| [`src/shiraz/architecture.py`](../../src/shiraz/architecture.py) | Host ABI mapping & ELF page-alignment policy | `native_abi`, `supports_native_abis`, `host_page_size`, `elf_needs_copy_load` |
| [`src/shiraz/host_layout.py`](../../src/shiraz/host_layout.py) | AOSP `out/host/<tag>` & Darwin socket paths | `host_tag`, `host_out_dir`, `darwin_socket_directory` |
| [`src/shiraz/darwin_app.py`](../../src/shiraz/darwin_app.py) | macOS per-launch `.app` wrapper & Dock icon | `prepare_app_bundle`, `badged_icon` |
| [`src/shiraz/darwin_maps.py`](../../src/shiraz/darwin_maps.py) | Read-only Darwin guest cache catalog FD (`SHZMAP2`) | `cache_catalog_fd`, `CATALOG_ENV`, `MAX_CATALOG` |
| [`java/shiraz/runtime/WarmPoolRunner.java`](../../java/shiraz/runtime/WarmPoolRunner.java) | Zygote-style Java standby prewarmer & handoff | `WarmPoolRunner.main`, `prewarm`, `attachAppPaths` |
| [`native/warm_pool.cpp`](../../native/warm_pool.cpp) | JNI `SCM_RIGHTS` receiver, FD dup2, Bionic path hook | `Java_shiraz_runtime_WarmPoolRunner_signalReadyNative`, `..._receiveAndPrepareNative`, `..._prewarmGraphicsNative` |

---

## 3. Detailed Specifications

### 3.1 ART Launch Pipeline & Process Locks

[`run_activity`](../../src/shiraz/runtime.py#L1803) and [`prepare_direct_activity`](../../src/shiraz/runtime.py#L1559) enforce strict validation and filesystem isolation prior to spawning ART:

- **Input & Dimension Limits:** `min_sdk` must be `<= 27` (experimental API-27 subset); `application_enabled != 'false'`; `width`, `height` in `[1, 8192]` with `width * height <= 16 * 1024 * 1024`; `frames` in `[1, 600]` (when set); `timeout >= 1`; `log_level` in `{'VERBOSE', 'DEBUG', 'INFO', 'WARN', 'ERROR', 'ASSERT', 'SILENT'}`; `snapshot` must resolve under `build/` with `.ppm` suffix.
- **Settings Normalization ([`launch_settings.py`](../../src/shiraz/launch_settings.py)):** `normalize_settings` enforces defaults `width=360, height=640, log_level='INFO', timeout=None, native_code=False, sandbox=False, allow_network=True, embed=None, frames=None, snapshot=None, device_profile=None`. Note `cli.py` sets `sandbox = not args.no_sandbox` (default `True`), overriding `normalize_settings`'s `False` default. `embed` requires a dict `{'input', 'frame'}` pointing to two distinct regular `0o600` files (`st_nlink == 1`, owned by `os.getuid()`) in one real `0o700` directory.
- **Process Locking (`package_session`):** Under `data/apps/<package>/`:
  - `.launch.lock` (`LOCK_EX`): short-lived admission guard.
  - `.session.lock`: `LOCK_EX | LOCK_NB` when `process is None` (exclusive run), or upgraded/downgraded to `LOCK_SH` when `process` is named, verifying `.running-generation` (64-byte ASCII SHA-256) matches the active APK digest so multi-process launches cannot mix APK generations.
  - `.process-<sha256(process_identity)>.lock` (`LOCK_EX | LOCK_NB`): prevents duplicate instances of the same Android process name (`<package>` or `<package>:<suffix>`).
- **Timestamps (`.package-install.json`):** JSON v1 (`{version: 1, sha256, firstInstallTime, lastUpdateTime}`, max 4096 bytes) atomically replaced when `sha256` changes, preserving `firstInstallTime` and monotonically advancing `lastUpdateTime` (ms).
- **Working Tree & Metadata (`build/runs/<apk_sha256>/[processes/<sha256(process)>/]`):** Creates `cache/`, `tmp/`, `home/`, `android-data/dalvik-cache/`, `app_lib/`, `application.properties` (Java `Properties` escaped via `properties_text`, `REGISTRY_METADATA_VERSION = '2'`), and `result.json`.
  - When `SHIRAZ_CACHE_NATIVE_LIBS=1`, `app_lib/` is reused if `.app_lib.stamp` matches `<apk_sha256>:<target_arch>` (`x86_64` or `aarch64`).
  - When `SHIRAZ_FAST_INSPECT=1`, `run_activity` avoids re-hashing the APK post-run if `os.lstat` `(st_dev, st_ino, st_size, st_mtime_ns, st_ctime_ns)` is unchanged.
- **Device Profiles (`selected_device_profile`, `validate_device_profile`):** Persisted once per package at `$XDG_CONFIG_HOME/shiraz/devices/<sha256(package)>.properties` (`0o600`, template must live under `config/`). Generates randomized 16-hex `settings.androidId` and `'EMULATOR' + 12-hex` `build.serial`. Enforces all 34 `PROFILE_KEYS`, `build.abi == native_abi()`, `build.release == '8.1.0'`, `sensors.available == 'false'`, `network.transport == 'wifi'`, and `build.display` format.
- **Boot & Classpath Assembly (`launch_command`):**
  - `BOOTCLASSPATH` (`JARS`): `core-oj-hostdex.jar`, `core-libart-hostdex.jar`, `okhttp-hostdex.jar`, `bouncycastle-hostdex.jar`, `wolfssljni-hostdex.jar` under `HOST/framework/`.
  - `-cp`: `<cp_framework>:<cp_apk>[:build/shiraz-legacy-http.jar]`.
  - Runner main classes: `shiraz.runtime.ActivityRunner` (default), `ServiceRunner`, `ReceiverRunner`, or `JobRunner`.
  - Linux `LD_PRELOAD`: prepends `build/libshiraz-android-process.so`, `build/libandroid.so`, `build/libshiraz-resources.so`, `build/libshiraz-android-fonts.so`.
  - Linux `SHIRAZ_FAST_GC=1` adds: `-Xms<init>m` (default `96`, clamped `[16, heap]`), `-Xmx<heap>m` (default `512`, range `[128, 1024]`), `-XX:HeapMinFree=16m`, `-XX:HeapMaxFree=64m`, `-Xgc:CMS`, `-XX:BackgroundGC=CMS`, `-XX:DisableHSpaceCompactForOOM`.

### 3.2 `HostSession` Supervision, `host_control` & `ProcessControl`

- **Session Caps & Admission:** `HostSession` ([`host_session.py`](../../src/shiraz/host_session.py)) tracks up to `16` concurrent launches (`apps` + `activity_processes`) and buffers up to `256` uncollected completion records before admission raises `FormatError`.
- **Foreground Preemption ([`foreground_admission.py`](../../src/shiraz/foreground_admission.py)):** `reserve(broker, package, sha256, process, timeout=60)` marks `(package, sha256, process)` in `broker.foreground_admissions`, calls `stop_for_foreground()` and `drain()` on any matching running `job_dispatches` without holding `broker.lock`, ensuring job claims settle before the foreground activity acquires `.process-*.lock`.
- **Worker Supervision ([`app_worker.py`](../../src/shiraz/app_worker.py), [`process_control.py`](../../src/shiraz/process_control.py)):**
  - `HostSession` spawns `python -m shiraz.app_worker` in its own session (`start_new_session=True`) with a private `socketpair` (`SHIRAZ_PROCESS_CONTROL_FD`).
  - `supervise_process` verifies `os.getsid(0) == os.getpid() == os.getpgrp()`, writes a 4-byte network-order `!I` child ART PID to the host, and blocks on `recv(1)`. Receiving `b'K'` invokes `os.killpg(os.getpgrp(), signal.SIGKILL)`.
  - `session_exit_status(result)` returns `0` iff every app exited `0` OR exited `-SIGKILL` (`-9`) with `termination_reason == 'package_request'`.
- **`host_control.serve` Stdin/Stdout Protocol ([`host_control.py`](../../src/shiraz/host_control.py)):**
  - Startup banner: `{"ready":true,"protocol":1}\n`.
  - Request framing: newline-delimited JSON, max `4096` bytes (`readline(4097)`). Rejects duplicate JSON object keys via `unique_object` hook.
  - Commands (`op`):
    - `start`: `{op, package, sha256, [requester: {package, launch_id}], [settings]}` -> returns `{ok, finished, pid, launch_id, stdout, stderr, [inbox]}`
    - `stop`: `{op, package, launch_id}` (32-hex) -> `{ok, finished, stopped}`
    - `retire` / `quiesce` / `resume`: `{op, package, sha256, uid}` (`10000 <= uid <= 19999`) -> `{ok, finished, retired|quiesced|resumed}`
    - `identity`: `{op, package}` -> `{ok, finished, found, identity, quiesced}`
    - `status`: `{op}` -> `{ok, finished, running: [...]}`
    - `shutdown`: `{op}` -> closes `HostSession`, replies `{ok: true, finished}`, exits.

### 3.3 `WarmArtPool` & Binary `SEQPACKET` + `SCM_RIGHTS` Handoff Protocol

`WarmArtPool` ([`warm_pool.py`](../../src/shiraz/warm_pool.py)) maintains **1** pre-booted `dalvikvm` standby running `shiraz.runtime.WarmPoolRunner` ([`WarmPoolRunner.java`](../../java/shiraz/runtime/WarmPoolRunner.java)) with native bridge `libshiraz-warm-pool.so` ([`warm_pool.cpp`](../../native/warm_pool.cpp)).

```mermaid
sequenceDiagram
    participant Pool as WarmArtPool (Python)
    participant Sock as AF_UNIX SOCK_SEQPACKET
    participant VM as Standby dalvikvm (WarmPoolRunner)
    Pool->>VM: Spawn with control_fd, boot.art, shiraz-framework.odex, shiraz-warm-pool.odex
    VM->>VM: prewarm(): System.loadLibrary(15 libs), dlopen GL/Wayland, Class.forName(37 classes)
    VM->>Sock: signalReadyNative() -> "READY\n" (6 bytes)
    Sock-->>Pool: recv(64) == b"READY\n" (8.0s timeout)
    Note over Pool,VM: Standby sleeps in recvmsg(control_fd)
    Pool->>Pool: claim_and_dispatch(): boost_process_big_cores(pid)
    Pool->>Sock: sendmsg([binary payload], SCM_RIGHTS [broker_fd, stdout_fd, stderr_fd])
    Pool->>Pool: Spawn replacement standby after replenish_delay (1.2s)
    VM->>VM: dup2 stdout/stderr + Java FileDescriptor.out/.err, clear FD_CLOEXEC on broker_fd
    VM->>VM: chdir(dataDir), setenv(envPairs + SHIRAZ_BROKER_FD), dl_parse_library_path(appLibDir)
    VM->>VM: attachAppPaths(): strip shiraz-warm-pool.jar, prepend appLibDir, addDexPath(cpApk)
    VM->>VM: ActivityRunner.main(activityArgs)
```

**Binary Payload Wire Format (`encode_handoff_payload` / `receiveAndPrepareNative`):**  
Single `SOCK_SEQPACKET` datagram (max `kMaxPayloadBytes = 262144` bytes = 256 KiB) with `SCM_RIGHTS` carrying **exactly 3** file descriptors `[broker_fd, stdout_fd, stderr_fd]`. Every integer is unsigned 32-bit big-endian (`>I`); every string is `u32 byte_length` + UTF-8 bytes:

| Offset / Order | Field | Constraint | Notes |
| :--- | :--- | :--- | :--- |
| 1 | `dataDir` | UTF-8 string | `chdir()` target (`data/apps/<pkg>`) |
| 2 | `appLibDir` | UTF-8 string | `BIONIC_LD_LIBRARY_PATH` + `dl_parse_library_path(..., ":")` + `nativeLibraryDirectories` |
| 3 | `cpApk` | UTF-8 string | Resolved/staged APK path passed to `BaseDexClassLoader.addDexPath` |
| 4 | `envCount` | `u32 <= 256` | Followed by `envCount` `(key, value)` string pairs; filtered to `SHIRAZ_*`, `SDL_*`, `WAYLAND_*`, `DBUS_*`, `ANDROID_*`, `XDG_*`, `BIONIC_*`, `HOME`, `TMPDIR` (excluding `SHIRAZ_BROKER_FD`) |
| 5 | `propCount` | `u32 <= 128` | Followed by `propCount` `(key, value)` string pairs (`System.setProperty`) |
| 6 | `argCount` | `u32 <= 64` | Followed by `argCount` strings passed to `ActivityRunner.main` |

**Invariants & Failure Contracts:**
- `receiveAndPrepareNative` rejects `MSG_TRUNC`, `MSG_CTRUNC`, `fdCount != 3`, count bounds, or `pos != buf.size()` by closing FDs and throwing `java.io.IOException`.
- `WarmPoolRunner.attachAppPaths` removes `shiraz-warm-pool.jar` elements from `BaseDexClassLoader.pathList.dexElements` into `RETAINED_WARM_ELEMENTS` (preventing GC finalization of its `DexFile` while `WarmPoolRunner` is on the stack) so the runtime `ClassLoaderContext` remains `PCL[shiraz-framework.jar]`, matching the AOT `.odex` compiled for each APK.
- If `args.length >= 11 && "shiraz.runtime.ServiceRunner".equals(args[1])` (secondary service spawn via `ServiceProcess.start()`), `WarmPoolRunner.main` reads `application.properties` at `args[10]` (`svcArgs[8]`), attaches `sourceDir` and `nativeLibraryDir`, and reflects into `ServiceRunner.main`.

### 3.4 Persistent AOT Compilation Cache (`aot_cache.py`)

Root directory: `$XDG_CACHE_HOME/shiraz/aot/` on Linux (via `cache_home(..., system='Linux')`), serialized by `fcntl.flock(LOCK_EX)` on `.aot.lock`. Supported ISAs (`art_isa()`): `x86_64 -> x86_64`, `aarch64`/`arm64 -> arm64`.

```text
$XDG_CACHE_HOME/shiraz/aot/
├── .aot.lock
├── boot/
│   ├── fingerprint.json
│   └── <isa>/
│       ├── boot.{art,oat,vdex}
│       └── boot-{core-libart-hostdex,okhttp-hostdex,bouncycastle-hostdex,wolfssljni-hostdex}.{art,oat,vdex}
├── stage/
│   ├── shiraz-framework.jar -> <ROOT>/build/shiraz-framework.jar
│   ├── framework.fingerprint.json
│   ├── shiraz-warm-pool.jar -> <ROOT>/build/shiraz-warm-pool.jar
│   ├── warm-pool.fingerprint.json
│   ├── <sha256>.apk -> <enrolled_apk>
│   ├── <sha256>.fingerprint.json
│   └── oat/<isa>/
│       ├── shiraz-framework.{odex,vdex}
│       ├── shiraz-warm-pool.{odex,vdex}
│       └── <sha256>.{odex,vdex}
└── work/  (android-data/dalvik-cache, cache, tmp, boot.log, framework.log, warm-pool.log, app-<sha256[:12]>.log)
```

- **Boot Image Compilation:** Uses logical boot locations `/shiraz/boot/<jar>`, `--compiler-filter=speed`, `--base=0x70000000`, `--avoid-storing-invocation`, `--no-generate-debug-info`, `--generate-mini-debug-info`. On `arm64`, passes baseline `--instruction-set-features=-a53,-crc,-lse,-fp16,-dotprod`.
- **Framework, Warm-Pool & App ODEX:** Framework uses `--class-loader-context=PCL[]`; warm-pool and APKs use `--class-loader-context=PCL[shiraz-framework.jar]` with `--classpath-dir=<stage>` and `--host`. `ensure_app_aot` maps `'speed-profile'` to `'speed'` (avoiding ART falling back to `verify` without a profile) and falls back to `'quicken'` if `speed` fails.
- **Validation & Fingerprints:** All `.oat`/`.odex` artifacts must start with `\x7fELF` (`size >= 16`) and have non-empty `.vdex`.
  - `boot/fingerprint.json`: `{version: 1, isa, compiler: {path, size, mtime_ns}, jars: {<jar>: {path, size, mtime_ns}}}`.
  - `stage/framework.fingerprint.json`: `{version: 1, boot_hash: sha256(json(boot_fp)), framework_sha256}`.
  - `stage/warm-pool.fingerprint.json`: `{version: 1, warm_pool_sha256, framework_hash: sha256(json(fw_fp))}`.
  - `stage/<sha256>.fingerprint.json`: `{version: 1, apk_sha256, framework_hash: sha256(json(fw_fp)), compiler_filter}`.

### 3.5 `MemoryWarmer`, `ShirazDaemon`, `control.sock` IPC & `status.json`

**`MemoryWarmer` ([`spectre_daemon.py`](../../src/shiraz/spectre_daemon.py#L681)):** Opens candidate files `O_RDONLY | O_CLOEXEC`, creates `mmap.mmap(fd, size, access=mmap.ACCESS_READ)`, and calls `madvise(MADV_WILLNEED)`. `release()` calls `madvise(MADV_DONTNEED)` and closes mappings/FDs.  
**`collect_warm_files` ([`aot_cache.py`](../../src/shiraz/aot_cache.py#L705), default `max_bytes = 384 MiB`):** Deduplicates by resolved path in strict priority order:
1. `HOST/bin/{dalvikvm64,dalvikvm}` and `HOST/lib64/*.so*` (non-symlinks)
2. `ROOT/build/*.so*` (including symlinks)
3. `JARS`, `build/shiraz-framework.jar`, `build/shiraz-warm-pool.jar`, `build/framework-res/framework-res.apk`
4. `aot_cache/boot/<isa>/*` and `aot_cache/stage/oat/<isa>/*` (`.art`, `.oat`, `.odex`, `.vdex`)
5. `ROOT/.local/share/shiraz/fonts/*.ttf`
6. `ROOT/build/runs/*/processes/*/app_lib/*.so*`
7. `/run/opengl-driver/lib/{libEGL_mesa.so.0,dri/libdril_dri.so,libgallium*.so*}` (skipped if `LIBGL_ALWAYS_SOFTWARE=1`)
8. `ROOT/.local/lib/*.so*` (excluding `libLLVM*`, `swrast_dri*`, `llvmpipe*`, `libz3*` unless `LIBGL_ALWAYS_SOFTWARE=1`).

**Daemon Runtime Paths:** `$XDG_RUNTIME_DIR/shiraz/` (fallback `/tmp/shiraz-runtime-<uid>/shiraz/`, mode `0o700`), containing `control.sock` (mode `0o600`) and `status.json`.

**`control.sock` Newline-JSON IPC (`AF_UNIX`, `SOCK_STREAM`, server request cap 64 KiB, client reply cap 2 MiB):**

| `cmd` | Request Fields | Response Payload (`ok: true` + ...) |
| :--- | :--- | :--- |
| `status` | `{cmd: "status"}` | `status` (full `status.json` snapshot) |
| `configure` | `{cmd: "configure", [prewarm_memory], [aot_enabled], [sandbox], [width], [height], [scale], [wayland_display], [dbus_address]}` | `status` (triggers async optimization if `prewarm_memory` or `aot_enabled` changed) |
| `launch` | `{cmd: "launch", package, [width], [height], [frames], [snapshot], [timeout], [sandbox], [wayland_display]}` | If already live: `{package, already_running: true, pid}`; else `{package, pid, launch_ms, desktop_id, aot_ready}` |
| `stop` | `{cmd: "stop", package}` | `{package, stopped: bool}` |
| `stop-all` / `stop_all` | `{cmd: "stop-all"}` | `{stopped: [pkg, ...]}` |
| `install` | `{cmd: "install", apk, [compile_aot]}` | `{installed: {package, label, version, apk_sha256, uid, desktop_id, desktop_file, icon_file, aot_compiled, aot_error}}` |
| `uninstall` | `{cmd: "uninstall", package}` | `{uninstalled: {package, retired, removed}}` |
| `refresh` | `{cmd: "refresh"}` | `status` (triggers async `_run_optimization`) |
| `shutdown` | `{cmd: "shutdown"}` | `{shutting_down: true}` |

Errors return `{"ok": false, "error": "<message>"}`.

**`status.json` Schema (`status_snapshot`):**
```json
{
  "available": true,
  "state": "starting | warming | ready | disabled",
  "pid": 12345,
  "warm_ram_mb": 142,
  "warm_files": 68,
  "warm_pool_ready": true,
  "aot_boot_ready": true,
  "aot_framework_ready": true,
  "prewarm_memory": true,
  "aot_enabled": true,
  "sandbox": true,
  "last_launch_ms": 210,
  "error": "",
  "running_packages": ["net.osmand.plus"],
  "installed_apps": [
    {
      "package": "net.osmand.plus",
      "label": "OsmAnd~",
      "desktop_id": "net.osmand.plus.Shiraz.desktop",
      "version": "5.4.1",
      "apk_sha256": "<64-hex>",
      "aot_compiled": true,
      "running": true
    }
  ]
}
```
On clean shutdown, `ShirazDaemon` writes `state: "disabled"` only if `status.json` does not already record a different live `pid`.

### 3.6 NixOS Self-Healing Loader (`nix_env.py`)

Because NixOS replaces `/lib/ld-linux-*.so.1` and `/lib64/ld-linux-x86-64.so.2` with `stub-ld`, standalone AOSP binaries (`dalvikvm`, `dex2oat`) fail to exec directly. [`nix_env.py`](../../src/shiraz/nix_env.py) heals `environ` before spawning ART or `dex2oat`:

1. **Detection (`_is_nixos_stub_ld`):** Checks architecture linker paths (`/lib/ld-linux-aarch64.so.1` for `aarch64`/`arm64`; `/lib64/ld-linux-x86-64.so.2` and `/lib/x86_64-linux-gnu/ld-linux-x86-64.so.2` for `x86_64`) via `os.path.realpath` for `'stub-ld'`, or `/etc/NIXOS` without a non-stub linker.
2. **Linker Resolution (`compute_nix_runtime_defaults`):**
   - Priority 1: `_live_loader_from_proc_maps()` scans `/proc/self/maps` for a mapped `ld-linux-*.so.*` without `'stub-ld'` (immune to Nix GC of older `bin/_shiraz-env.sh` store hashes).
   - Priority 2: `SHIRAZ_RUNTIME_LOADER` parsed from `bin/_shiraz-env.sh` (if still an existing file).
   - Priority 3: Bundled `ROOT/.local/lib/<loader_name>`.
3. **Library Discovery (`_discover_live_nix_lib_dirs`):** Orders `/run/opengl-driver/lib`, existing dirs from `bin/_shiraz-env.sh`, the active loader's directory, `/nix/store/*` directories containing `.so` already mapped in `/proc/self/maps`, `/run/current-system/sw/lib`, and finally scans `/nix/store/<glob>/lib/<soname>` (preferring host-arch-matching store names) for missing core libraries in `_NIX_CORE_LIB_GLOBS` (`libEGL.so.1`, `libdrm.so.2`, `libgbm.so.1`, `libwayland-client.so.0`, `libxkbcommon.so.0`, `libdbus-1.so.3`, `libasound.so.2`, `libpulse.so.0`, `libstdc++.so.6`, `libgcc_s.so.1`).
4. **In-Place Application (`ensure_nix_runtime_env`):** Fast-paths if `SHIRAZ_RUNTIME_LOADER` is already a valid file and `SHIRAZ_PREPEND_LIBRARY_PATH` is non-empty; otherwise populates `SHIRAZ_RUNTIME_LOADER`, `SHIRAZ_PREPEND_LIBRARY_PATH`, `SHIRAZ_LOCAL_LIB_DIR` (preferring `.local/lib-nix`), `__EGL_VENDOR_LIBRARY_FILENAMES` (`/run/opengl-driver/share/glvnd/egl_vendor.d/50_mesa.json`), `SHIRAZ_JAVA_TRUST_STORE`, `FONTCONFIG_FILE`, `ALSA_CONFIG_PATH`, `ALSA_CONFIG_DIR`, `XKB_CONFIG_ROOT`, `SHIRAZ_FAST_INSPECT='1'`, `SHIRAZ_CACHE_NATIVE_LIBS='1'`, and `SHIRAZ_HOST_SDL_RENDER_DRIVER='opengles2'` on `aarch64`/`arm64`.
5. **Invocation:** `launch_command`, `build_standby_command`, and `_wrap_dex2oat` rewrite argv to `[<SHIRAZ_RUNTIME_LOADER>, --library-path, <prepend>:<ld_lib_path>:<loader_dir>, [--preload, <ld_preload>], <vm_or_dex2oat>, ...]`, popping `LD_LIBRARY_PATH` and `LD_PRELOAD` from child `env` so host tools forked by ART use their own system linker.

### 3.7 Hardware Launch Boosts (`warm_pool.py` & `spectre_daemon.py`)

- **big.LITTLE CPU Affinity (`detect_big_cpus`, `boost_process_big_cores`):** Reads `cpufreq/cpuinfo_max_freq` (falling back to `scaling_max_freq`) under `/sys/devices/system/cpu/cpu*/`. When `>= 2` CPUs have `max_f > min_f`, selects CPUs with `freq >= int(max_f * 0.95)` if that is a strict non-empty subset. `boost_process_big_cores(pid, duration=2.0)` pins `os.sched_setaffinity(pid, orig & big_cpus)` and schedules a daemon `threading.Timer` to restore `orig` after `2.0s`.
- **GPU Devfreq Boost (`_boost_gpu_freq(duration=2.5)`):** Scans `/sys/class/devfreq/*gpu*/` for writable `min_freq` alongside `max_freq`. Saves original `min_freq` per path under `_GPU_BOOST_LOCK` with a monotonic generation counter so overlapping launches do not prematurely un-boost, writes `max_freq`, and restores `orig_freq` via a `2.5s` daemon timer.

### 3.8 Environment Variable Contract (`SHIRAZ_*` & Runtime Env)

| Variable | Producer / Consumer | Semantics & Bounds |
| :--- | :--- | :--- |
| `SHIRAZ_ART_MODE` | User/Daemon -> `runtime.py`, `warm_pool.py` | `'interpreter'` (default in `runtime.py`, forced on Darwin) or `'jit'` (default on Linux standby) |
| `SHIRAZ_AOT_DIR` | Daemon -> `runtime.py`, `warm_pool.py` | Root of AOT cache; enables `-Ximage:boot/boot.art`, `-Xbootclasspath-locations`, and staged `.odex` |
| `SHIRAZ_DIRECT_LAUNCH` | Daemon -> `HostSession` | `'1'` enables direct/warm-pool ART launch when Linux, launcher activity, `!sandbox`, no `embed`, no `timeout` |
| `SHIRAZ_WARM_POOL` | Daemon/User -> `HostSession` | `'1'` (default) enables `WarmArtPool.claim_and_dispatch` when `direct_launch` is active |
| `SHIRAZ_FAST_GC` | Daemon/User -> `runtime.py`, `warm_pool.py` | `'1'` (default `'1'` in standby, opt-in in `runtime.py`) sets CMS + bounded heap flags |
| `SHIRAZ_ART_HEAP_MB` / `SHIRAZ_ART_INIT_HEAP_MB` | User -> `runtime.py`, `warm_pool.py` | Max heap `[128, 1024]` MiB (default `512`); initial heap `[16, heap]` MiB (default `96`) |
| `SHIRAZ_CHECK_JNI` | Daemon/User -> `runtime.py`, `warm_pool.py` | `'0'` omits `-Xcheck:jni` (default on in `runtime.py`, off in standby) |
| `SHIRAZ_TRACE_AOT` | User -> `runtime.py`, `warm_pool.py` | `'1'` adds `-verbose:oat` |
| `SHIRAZ_FAST_INSPECT` | Nix/Daemon -> `runtime.py`, `spectre_daemon.py` | `'1'` uses `lstat` fast-path after run and enables normalized manifest cache |
| `SHIRAZ_CACHE_NATIVE_LIBS` | Nix/Daemon -> `runtime.py` | `'1'` reuses `app_lib/` when `.app_lib.stamp` matches `<sha256>:<arch>` |
| `SHIRAZ_RUNTIME_LOADER` | `nix_env.py` -> `runtime.py`, `warm_pool.py`, `aot_cache.py` | Absolute `ld-linux-*.so.*` path; forbidden on Darwin |
| `SHIRAZ_PREPEND_LIBRARY_PATH` | `nix_env.py` -> `runtime.py`, `warm_pool.py`, `aot_cache.py` | Colon-separated Nix library dirs prepended to loader `--library-path` |
| `SHIRAZ_LOCAL_LIB_DIR` | `nix_env.py` -> `runtime.py`, `warm_pool.py`, `aot_cache.py` | Overrides `ROOT/.local/lib` (e.g. `ROOT/.local/lib-nix`) |
| `SHIRAZ_JAVA_TRUST_STORE` | `nix_env.py` -> `runtime.py`, `warm_pool.py` | Adds `-Djavax.net.ssl.trustStore=<path>` |
| `SHIRAZ_GUEST_LOADER` | CLI/Env -> `app_worker.py`, `host_session.py`, `runtime.py` | `'0'` or `'1'`; enables `libshiraz-guest.so` (Darwin M5 bridge) or `native_code` |
| `SHIRAZ_REFUSE_NATIVE_LIBS` | User -> `runtime.py` | `'1'` fails fast on Darwin if APK contains any `lib/<abi>/` |
| `SHIRAZ_DIGITALIS_LIBRARY` | User -> `runtime.py` | Path to Linux `x86_64` Digitalis/Berberis bridge for `arm64-v8a` APKs |
| `SHIRAZ_GUEST_CACHE_CATALOG_FD` | `darwin_maps.py` -> `runtime.py` | Unlinked `O_RDONLY` FD to `SHZMAP2` binary catalog (`<= 8 MiB`) |
| `SHIRAZ_EGL_LIBRARY` | `runtime.py`, `warm_pool.py` | Absolute path to `build/macos/libEGL.dylib` on Darwin ANGLE |
| `SHIRAZ_HOST_SDL_VIDEODRIVER` / `SHIRAZ_HOST_SDL_RENDER_DRIVER` | `runtime.py`, `warm_pool.py`, `nix_env.py` | Host-side SDL driver (stripped `SDL_VIDEODRIVER` / `SDL_RENDER_DRIVER` moved here) |
| `SHIRAZ_DEVICE_PROFILE_TEMPLATE` | User -> `runtime.py` | First-run template path under `config/` |
| `SHIRAZ_ANDROID_*` | `native_build_environment` -> ART | `MODEL`, `MANUFACTURER`, `BRAND`, `DEVICE`, `PRODUCT`, `BOARD`, `HARDWARE`, `BOOTLOADER`, `SERIAL`, `HOST`, `USER`, `ID`, `TYPE`, `TAGS`, `INCREMENTAL`, `SECURITY_PATCH`, `RELEASE`, `DISPLAY_ID`, `FINGERPRINT`, `FONT_DIR` |
| `SHIRAZ_FONT_DIR` / `SHIRAZ_AUDIO_DEVICE` | `runtime.py`, `warm_pool.py` | Bundled fonts path; auto-set to `'pipewire'` if `pipewire-0` socket + ALSA plugin exist |
| `SHIRAZ_DESKTOP_ENTRY` / `SHIRAZ_FORM_FACTOR` | Daemon -> ART/Presentation | `<pkg>.Shiraz` for Desktop Notifications v1.3; `'mobile'` default in daemon |
| `SHIRAZ_BROKER_FD`, `SHIRAZ_PACKAGE_UID`, `SHIRAZ_SERVICE_CALLER_UID`, `SHIRAZ_PROCESS_CONTROL_FD`, `SHIRAZ_ACTIVITY_FD`, `SHIRAZ_ACTIVITY_CALLER_UID`, `SHIRAZ_LAUNCHER_APPS`, `SHIRAZ_LAUNCHER_INBOX`, `SHIRAZ_LIVE_INPUT`, `SHIRAZ_EMBED_FRAME` | `HostSession` / `app_worker` / `runtime.py` | Stripped from inherited env before launch; populated only by trusted host |

### 3.9 CLI Subcommands & Freedesktop / Desktop Launchers

**CLI ([`__main__.py`](../../src/shiraz/__main__.py), [`cli.py`](../../src/shiraz/cli.py)):**
- Fast-path in `__main__.py` intercepts `ctl {status,stop,stop-all,refresh,shutdown}` and `launch-app <pkg> [--width N] [--height N] [--frames N] [--snapshot P] [--timeout N]`, falling back to `cli.py` if `control.sock` is absent or fails.
- `cli.py` subcommands: `inspect`, `plan --output`, `run [--registry --native-split --width --height --frames --snapshot --timeout --device-profile --log-level --sandbox/--no-sandbox --no-network]`, `icon --output-dir`, `label`, `metadata [--installer]`, `signer`, `verify-signature`, `register-package --registry [--expected-package --expected-sha256 --expected-current]`, `run-session --registry [--timeout] <pkg...>`, `serve-jobs --registry`, `supervise-jobs --registry`, `job-service-unit --registry --python [--checkout]`, `serve-session --registry [--library]`, `fdroid {sync,fetch}`, `install-desktop`, `uninstall-desktop`, `daemon [--registry --no-prewarm --no-aot --sandbox/--no-sandbox --width --height --scale]`, `ctl <action> [pkg]`, `install-app <apk> [--registry --no-aot]`, `uninstall-app <pkg> [--registry]`, `launch-app <pkg>`, `list-apps [--registry]`.

**Freedesktop XDG Specifications (`spectre_daemon.py`):**
- **Desktop Entry v1.5:** `$XDG_DATA_HOME/applications/<package>.Shiraz.desktop` (`Exec=shiraz-launch <package>`, `Icon=<package>.Shiraz`, `StartupWMClass=<package>.Shiraz`, `X-Purism-FormFactor=Workstation;Mobile;`, `X-Shiraz-Package`, `X-Shiraz-Version`, `X-Shiraz-AOT`, `[Desktop Action force-stop]` -> `shiraz-ctl stop <pkg>`, `[Desktop Action app-info]` -> `spectre-settings --page shiraz`). Categories inferred from package/label keywords.
- **Icon Theme v0.13:** `$XDG_DATA_HOME/icons/hicolor/256x256/apps/<package>.Shiraz.png` extracted from APK bitmap/adaptive icon (`PIL`, `dwebp`, `magick`, `convert`, `ffmpeg`), or deterministic pure-Python RGBA PNG (`_write_fallback_png`).
- **MIME Apps v1.0.1:** `$XDG_DATA_HOME/applications/org.spectreos.ShirazInstaller.desktop` (`NoDisplay=true`, `Exec=shiraz-install-apk %f`) prepended to `[Default Applications]` and `[Added Associations]` for `application/vnd.android.package-archive` in `$XDG_CONFIG_HOME/mimeapps.list`.
- **Autostart v0.5:** `$XDG_CONFIG_HOME/autostart/org.spectreos.Shiraz.desktop` (`Exec=shiraz-daemon`, `OnlyShowIn=Wisp;SpectreOS;Phosh;`).

**Cross-Platform Standalone Installers ([`desktop_install.py`](../../src/shiraz/desktop_install.py)):**
- **Linux:** `$XDG_DATA_HOME/applications/<pkg>.Shiraz.desktop` (`Version=1.0`, `Exec=env PYTHONPATH=... python -m shiraz.cli run <apk> --sandbox|--no-sandbox [--no-network]`, `X-Shiraz-APK`).
- **macOS:** `~/Applications/<Label>.app/Contents/{Info.plist, MacOS/launch, Resources/AppIcon.{icns,png}}` (`ShirazManaged=True`, `ShirazPackageName`, `ShirazApkPath`, `sips`/`iconutil` PNG->ICNS conversion, camera/mic/location `NS*UsageDescription` keys).
- **Windows:** `%APPDATA%\Microsoft\Windows\Start Menu\Programs\Shiraz\<Label>.cmd` + `<pkg>.shiraz.json` sidecar (`managed: true`, `package`, `apk`, `launcher`, `icon`, `sandbox`, `allow_network`).

---

## 4. Platform Behavior & Known Limits

| Capability | Linux | macOS (Darwin) | Windows |
| :--- | :--- | :--- | :--- |
| **ART Execution Mode** | `interpreter` (default in `run_activity`), `jit` (default in daemon/standby), persistent AOT (`boot.art` + `.odex`) | `-Xint -Xusejit:false` only (`SHIRAZ_ART_MODE=jit` rejected; `-Xcompiler` omitted) | Not wired in `runtime.py` (`fcntl` required by `package_session` raises `FormatError`) |
| **Host Layout (`host_layout.py`)** | `out/host/linux-x86` (both `x86_64` and `arm64`) | `out/host/darwin-x86` (both `x86_64` and `arm64`) | `out/host/windows-x86` (helper only) |
| **Native ABI / Page Size (`architecture.py`)** | `x86_64` or `arm64-v8a`; optional Digitalis (`x86_64` -> `arm64-v8a`); `elf_needs_copy_load` checks 4 KiB vs 16 KiB pages | `arm64-v8a` on Apple Silicon (16 KiB pages); M5 guest bridge (`libshiraz-guest.so` + `SHZMAP2` FD) opt-in via `SHIRAZ_GUEST_LOADER=1` | `native_abi()` maps `AMD64 -> x86_64`, `ARM64 -> arm64-v8a`; runtime launch unimplemented |
| **Graphics / Fonts** | `LD_PRELOAD` + Mesa/Wayland/PipeWire; `WarmPoolRunner` pre-dlopens GL/Wayland libs | `build/macos/`, ANGLE `libEGL.dylib`/`libGLESv2.dylib` -> `opengles2`, strict in-tree `.local/etc/fonts/fonts.conf` validation, per-run `Shiraz.app` bundle (`darwin_app.py`) | N/A in `runtime.py` |
| **`WarmArtPool` & IPC** | `AF_UNIX` `SOCK_SEQPACKET` + `SCM_RIGHTS` + `BIONIC_LD_LIBRARY_PATH` `dl_parse_library_path` | `build_standby_command` + `SOCK_STREAM` fallback implemented, but `HostSession` gates `direct_launch` to `sys.platform == 'linux'` | Unavailable (`warm_pool_available` returns `False`) |
| **Desktop Install (`desktop_install.py`)** | `.desktop` + `256x256` PNG icon | `.app` bundle + `Info.plist` + `.icns`/`.png` | `.cmd` batch launcher + `.shiraz.json` |

**Honest Gaps & Known Implementation Limits:**
1. **`WarmArtPool` bypassed under default `sandbox=True`:** [`HostSession._start`](../../src/shiraz/host_session.py#L354) enables `direct_launch` (and therefore `WarmArtPool.claim_and_dispatch`) **only** when `not settings.get('sandbox')` (and `component is None`, `launch_channel is None`, `embed is None`, `timeout is None`, `SHIRAZ_DIRECT_LAUNCH == '1'`). Because `ShirazDaemon` and `cli.py run` default `sandbox=True`, default daemon launches fall back to spawning `shiraz.app_worker` (cold ART boot) rather than using the pre-warmed `WarmArtPool` standby unless `--no-sandbox` / `sandbox=false` is configured.
2. **Duplicate `.desktop` & XDG Path Implementations:** [`spectre_daemon.py`](../../src/shiraz/spectre_daemon.py) (`install-app`) writes `<pkg>.Shiraz.desktop` targeting `shiraz-launch <pkg>` via daemon, while [`desktop_install.py`](../../src/shiraz/desktop_install.py) (`install-desktop`) writes `<pkg>.Shiraz.desktop` targeting `python -m shiraz.cli run <apk>`. Similarly, `spectre_daemon.py` re-implements `xdg_*_home` instead of delegating to [`platform_paths.py`](../../src/shiraz/platform_paths.py), and `runtime.py` still writes `data/apps/<pkg>` and `build/runs/<sha256>` relative to `ROOT` and device profiles to `~/.config/shiraz/devices/` directly.
3. **Daemon `_stop_package` vs `HostSession.stop`:** [`ShirazDaemon._stop_package`](../../src/shiraz/spectre_daemon.py#L1114) signals `self.session.apps[package]` directly via `os.killpg` instead of calling `HostSession.stop(package, launch_id)`, and only inspects `self.session.apps` (ignoring `activity_processes` in `_running_packages()`).
4. **Native Splits & Darwin AOT/Preload:** Registered native splits (`--registry` + `--native-split`) raise `FormatError('Registered native split launch is not implemented')`. On macOS, `dex2oat`, `AOT`, `LD_PRELOAD`, and `WarmArtPool` dispatch remain unsupported.

---

## 5. Refactoring & Rust Migration Notes

### Coupling & Pain Points
- **Monolithic `runtime.py` (2,481 lines):** Mixes pure validation (`validate_device_profile`, `normalize_process_name`, `application_metadata`), manifest normalization, `fcntl` locking, Darwin fontconfig XML parsing, and `subprocess.Popen` execution.
- **Implicit `os.environ` Mutation in Daemon Launch:** [`ShirazDaemon._launch_package`](../../src/shiraz/spectre_daemon.py#L1073) temporarily mutates `os.environ` under `self._lock` before calling `HostSession.start()`, rather than passing an explicit `env` overlay through `HostSession`.
- **Inconsistent XDG/OS Path Sources:** `platform_paths.py` provides unified Linux/macOS/Windows paths, yet `runtime.py`, `spectre_daemon.py`, and `aot_cache.py` mix `ROOT`-relative paths, inline `XDG_*` checks, and `system='Linux'` overrides.
- **Stringly-Typed Activity Args & Properties:** Both `launch_command` and `WarmPoolRunner` pass positional `String[]` arrays (`[package, app, activity, width, height, frames, data, snapshot, metadata]`) and `application.properties` files instead of a versioned binary/typed struct.

### Ideal Rust Crate Boundaries & Pure-Logic vs OS-Adapter Split
1. **`shiraz-paths-abi` (pure logic):** `host_os`, `native_abi`, `supports_native_abis`, `host_page_size`, `elf_needs_copy_load`, `host_tag`, `platform_paths`, `normalize_process_name`, `activity_process_name`, `explicit_activity`, `validate_device_profile`, `normalize_settings` (path checks isolated behind a `FsCheck` trait).
2. **`shiraz-aot` (mixed pure + `dex2oat` process adapter):** Fingerprint JSON serialization/comparison, ELF `\x7fELF` header checks, `collect_warm_files` priority/budget planner, `dex2oat` CLI builder, and `flock` lock manager.
3. **`shiraz-wire` (pure codec):** `encode_handoff_payload` / `decode_handoff_payload` (shared with C++/JNI or replacing C++ parser via `#[no_mangle]` FFI), `host_control` JSON frame validator (`4096`-byte bound, duplicate-key rejection), `control.sock` JSON schema types, and `SHZMAP2` reader/writer.
4. **`shiraz-nix` (Linux OS adapter):** `/proc/self/maps` parser, `realpath` `stub-ld` detector, `/nix/store` library scanner, and `bin/_shiraz-env.sh` parser.
5. **`shiraz-supervisor` (OS adapter):** `HostSession`, `ProcessControl` (`!I` PID + `killpg`), `package_session` (`flock`), `foreground_admission`, `WarmArtPool` (`SOCK_SEQPACKET` + `SCM_RIGHTS`), `MemoryWarmer` (`mmap`/`madvise`), `sched_setaffinity` BIG-core booster, and `sysfs` GPU `devfreq` booster.
6. **`shiraz-desktop` (pure formatters + atomic file writer):** XDG `.desktop`, `mimeapps.list`, `autostart`, fallback PNG encoder, macOS `Info.plist`/`.app` builder, and Windows `.cmd`/`.shiraz.json` generator.

### Existing Test Suites Serving as Parity Oracles
- [`tests/test_runtime_launch.py`](../../tests/test_runtime_launch.py): Exact argv/env golden vectors (`LINUX_COMMAND`, `LINUX_ENV`, `DARWIN_COMMAND`), `LD_PRELOAD` / `SHIRAZ_RUNTIME_LOADER` wrapping, ANGLE/Metal fallback, `fonts.conf` rejection, `activity_process_name` validation.
- [`tests/test_spectre_daemon.py`](../../tests/test_spectre_daemon.py): XDG `.desktop`/`mimeapps.list`/`autostart` roundtrips, `MemoryWarmer` `mmap` lifecycle, fallback PNG signature, `control.sock` IPC (`status`, `configure`, `shutdown`), `collect_warm_files` prioritization/software-GL exclusion, `encode_handoff_payload` binary layout, `DirectProcessControl`, `detect_big_cpus`, `nix_env` loader recovery.
- [`tests/test_cli_run.py`](../../tests/test_cli_run.py): CLI `run` / `run-session` exit status rules (`-9` with `package_request`), `--sandbox`/`--no-sandbox`/`--no-network` flag invariants, `SHIRAZ_GUEST_LOADER` validation.
- [`tests/test_host_control.py`](../../tests/test_host_control.py), [`tests/test_process_control.py`](../../tests/test_process_control.py), [`tests/test_launch_settings.py`](../../tests/test_launch_settings.py), [`tests/test_foreground_admission.py`](../../tests/test_foreground_admission.py), [`tests/test_desktop_install.py`](../../tests/test_desktop_install.py), [`tests/test_platform_paths.py`](../../tests/test_platform_paths.py), [`tests/test_darwin_app.py`](../../tests/test_darwin_app.py), [`tests/test_darwin_maps.py`](../../tests/test_darwin_maps.py).
