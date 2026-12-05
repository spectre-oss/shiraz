# Shiraz Security Model & Sandboxing Specification

**Version:** `0.363.2` · **Repository:** `shiraz-core` · **Scope:** Process confinement, AppImage/Flatpak isolation, TLS/trust & cleartext network policy, software keystore, capture consent, and repository commit guards.

Shiraz applies default-on OS-level process confinement across `shiraz run`, `shiraz install-desktop`, `shiraz daemon`, and standalone Linux AppImages, paired with an in-JVM Android security surface (`HostTlsProvider`, `HostTrustProvider`, `ApplicationTrustManager`, `HostNetworkPolicy`, `HostKeyStoreProvider`, `CapturePermissions`). **This architecture is not equivalent to Android's per-UID/SELinux sandbox:** host shared-library, font, and graphics-driver read paths remain accessible, network access is permitted unless explicitly denied (`--no-network` / `--no-internet`), and framework permission/storage checks inside ART do not prevent arbitrary native or Java code from bypassing framework APIs except where the host OS sandbox restricts syscalls or paths.

---

## 1. Scope & Architecture

Shiraz separates enforcement into **host-enforced OS boundaries** (applied before or around ART execution) and **in-process ART runtime policies** (enforced at Java/JNI boundaries).

```mermaid
flowchart TD
    CLI["CLI / Daemon / AppImage Launcher"] -->|"Default sandbox=True (CLI/AppImage)"| Builder["SandboxPolicy & Plan Builder (sandbox.py / app_run.cpp)"]
    Builder -->|"Linux"| LinuxExec["sandbox_exec.py or app_run.cpp"]
    Builder -->|"macOS"| DarwinExec["/usr/bin/sandbox-exec -f sandbox.sb (+ .app entitlements)"]
    Builder -->|"Windows"| WinExec["Win32 Job Object observer (ctypes) + native Win32 C API"]

    LinuxExec -->|"PR_SET_NO_NEW_PRIVS + Landlock ABI v1-v3"| Child["Standalone ART / dalvikvm Process"]
    LinuxExec -->|"If --no-network / --no-internet: seccomp-BPF"| Child
    DarwinExec --> Child
    WinExec --> Child

    Child -->|"Boot init"| Net["HostNetworkPolicy + NetworkSecurityConfig"]
    Child -->|"Boot init"| TLS["HostTlsProvider (ShirazTLS -> wolfJSSE) + HostTrustProvider (ShirazTrust)"]
    Child -->|"App storage init"| KS["HostKeyStoreProvider (AndroidKeyStore) + HostStorage"]
    Child -->|"Activity / JNI capture"| Cap["CapturePermissions + PermissionRequests"]
```

### Trust & Boundary Layers

1. **Pre-execution OS confinement:** Confines filesystem writes, optional socket creation, process counts, and UI/memory limits around the ART process (`dalvikvm`) and any descendants.
2. **Packaged bundle confinement:** Linux AppImages apply Landlock + optional seccomp-BPF directly in C++ (`packaging/app_run.cpp`); Flatpak bundles delegate confinement to Bubblewrap via `/metadata` (`scripts/ostree_bundle.py`); macOS `.app` bundles support Hardened Runtime + App Sandbox entitlements (`scripts/build_macos_app.py`).
3. **In-JVM network & TLS policy:** Installs `HostTlsProvider` (`ShirazTLS` over `wolfJSSE`), `HostTrustProvider` (`ShirazTrust` over host CA anchors), `ApplicationTrustManager` (BC PKIX + `NetworkSecurityConfig` pins), and `HostNetworkPolicy` (`libcore.net.NetworkSecurityPolicy`) before loading app classes.
4. **In-JVM privacy & storage mediation:** `CapturePermissions` and `PermissionRequests` gate camera/microphone hardware access and audit Wi-Fi queries; `HostStorage` and `HostKeyStoreProvider` canonicalize app-private paths with `0700`/`0600` POSIX modes.
5. **Repository supply-chain & commit guards:** `scripts/commit_guard.py` and `scripts/darwin_linux_guard.py` prevent secret/binary commits and unintended Linux build-path drift; packaging scripts verify SHA-256 digests of pinned downloads and unchanged APKs.

---

## 2. File & Module Inventory

| Relative Path | Role | Key Entrypoints / Symbols |
| :--- | :--- | :--- |
| [SECURITY.md](../../SECURITY.md) | Top-level security policy & boundary statement | Policy rules for sandboxing, permissions, TLS, licensing, logs |
| [src/shiraz/sandbox.py](../../src/shiraz/sandbox.py) | Cross-platform policy model, plan generators, Win32 Job observer | `SandboxPolicy`, `SandboxLaunch`, `resolve_sandbox_backend`, `sandbox_plan`, `prepare_sandbox_launch`, `windows_sandbox_observer`, `is_process_in_windows_job` |
| [src/shiraz/sandbox_exec.py](../../src/shiraz/sandbox_exec.py) | Linux child-side Landlock + seccomp-BPF wrapper | `apply_linux_landlock`, `apply_linux_seccomp_no_network`, `main` |
| [src/shiraz/launch_settings.py](../../src/shiraz/launch_settings.py) | Shared worker launch validation & embed path checks | `normalize_settings`, `_embed_paths` |
| [src/shiraz/runtime.py](../../src/shiraz/runtime.py) | Wires `SandboxPolicy`, `launch_command`, APK SHA-256 verification | `run_activity`, `prepare_direct_activity`, `launch_command` |
| [src/shiraz/cli.py](../../src/shiraz/cli.py) | CLI flags (`--sandbox`, `--no-sandbox`, `--no-network`) | `main` (`run`, `install-desktop`, `daemon`) |
| [src/shiraz/desktop_install.py](../../src/shiraz/desktop_install.py) | Per-OS desktop launcher generation preserving sandbox flags | `install_desktop_app`, `uninstall_desktop_app`, `_build_run_args` |
| [src/shiraz/spectre_daemon.py](../../src/shiraz/spectre_daemon.py) | Persistent warm daemon defaulting `sandbox=True` | `ShirazDaemon`, `_launch_package`, `control_socket_path` |
| [src/shiraz/darwin_app.py](../../src/shiraz/darwin_app.py) | Per-APK `.app` wrapper with macOS privacy usage plists | `prepare_app_bundle`, `badged_icon` |
| [include/shiraz/sandbox.hpp](../../include/shiraz/sandbox.hpp) | C ABI header for Linux Landlock enforcement | `shiraz_sandbox_landlock_abi_version`, `shiraz_sandbox_apply_landlock` |
| [native/sandbox_linux.cpp](../../native/sandbox_linux.cpp) | Direct-syscall Landlock implementation (`PR_SET_NO_NEW_PRIVS`) | `shiraz_sandbox_landlock_abi_version`, `shiraz_sandbox_apply_landlock` |
| [native/win32/sandbox.cpp](../../native/win32/sandbox.cpp) | Win32 Job Object + `CreateRestrictedToken` C exports | `shiraz_win32_sandbox_create_job`, `shiraz_win32_sandbox_create_restricted_token`, `shiraz_win32_sandbox_close` |
| [native/win32/process_spawn.cpp](../../native/win32/process_spawn.cpp) | Win32 child spawning with `KILL_ON_JOB_CLOSE` Job Object | `shiraz_win32_spawn_process`, `shiraz_win32_wait_process`, `shiraz_win32_close_process` |
| [packaging/app_run.cpp](../../packaging/app_run.cpp) | AppImage native C++ launcher applying Landlock & offline mode | `applyAppImageSandbox`, `main` (`--sandbox`, `--no-sandbox`, `--no-internet`) |
| [packaging/offline.h](../../packaging/offline.h) | AppImage seccomp-BPF network deny + socket fd scrubber | `restrictInternet` |
| [packaging/AppRun](../../packaging/AppRun) | AppDir POSIX entrypoint invoking bundled loader + `shiraz-app` | `exec "$appdir/usr/lib/$loader" ...` |
| [packaging/BuildTrustStore.java](../../packaging/BuildTrustStore.java) | Build-time PEM -> JKS converter for Mozilla CA bundle | `BuildTrustStore.main` |
| [scripts/build_appimage.py](../../scripts/build_appimage.py) | Pinned SHA-256 AppImage builder & provenance generator | `DOWNLOADS`, `ARM64_DOWNLOADS`, `Libraries`, `build` |
| [scripts/build_flatpak.py](../../scripts/build_flatpak.py) | Flatpak single-file bundle builder (`--no-internet`) | `build`, `PLATFORM_PROVIDED_LIBS` |
| [scripts/ostree_bundle.py](../../scripts/ostree_bundle.py) | Flatpak `/metadata` INI sandbox permissions & OSTree encoder | `flatpak_metadata_ini`, `build_flatpak_bundle_from_tree` |
| [scripts/build_macos_app.py](../../scripts/build_macos_app.py) | macOS `.app` signer, Info.plist, and entitlements builder | `build_entitlements_plist`, `sign_bundle`, `build_macos_app` |
| [scripts/build_windows_app.py](../../scripts/build_windows_app.py) | Windows MSIX `AppxManifest.xml` full-trust packager | `build_appx_manifest` |
| [java/shiraz/runtime/HostTlsProvider.java](../../java/shiraz/runtime/HostTlsProvider.java) | `ShirazTLS` JCA provider bridging Android TLS to `wolfJSSE` | `HostTlsProvider.install`, `Context`, `NoResumptionContext` |
| [java/shiraz/runtime/HostTlsEngine.java](../../java/shiraz/runtime/HostTlsEngine.java) | Nonblocking `SSLEngine` enforcing HTTPS hostname verification | `HostTlsEngine.wrap`, `unwrap`, `setSSLParameters` |
| [java/com/android/org/conscrypt/OpenSSLSocketImpl.java](../../java/com/android/org/conscrypt/OpenSSLSocketImpl.java) | Conscrypt socket API bridge over `wolfJSSE` `SSLSocket` | `OpenSSLSocketImpl.startHandshake`, `setAlpnProtocols`, `setHostname` |
| [java/com/android/org/conscrypt/OpenSSLSocketFactoryImpl.java](../../java/com/android/org/conscrypt/OpenSSLSocketFactoryImpl.java) | Conscrypt socket factory wrapper storing `SSLParametersImpl` | `OpenSSLSocketFactoryImpl.createSocket` |
| [java/com/android/org/conscrypt/SSLParametersImpl.java](../../java/com/android/org/conscrypt/SSLParametersImpl.java) | Minimal Conscrypt trust-manager holder for OkHttp reflection | `SSLParametersImpl.x509TrustManager` |
| [java/shiraz/runtime/HostTrustProvider.java](../../java/shiraz/runtime/HostTrustProvider.java) | `ShirazTrust` PKIX `TrustManagerFactory` over host CA anchors | `HostTrustProvider.install`, `installIfAvailable`, `anchors` (native) |
| [native/linux/trust.cpp](../../native/linux/trust.cpp) | `libshiraz-trust.so` PEM -> DER Linux CA bundle reader | `Java_shiraz_runtime_HostTrustProvider_anchors` |
| [native/darwin/trust.cpp](../../native/darwin/trust.cpp) | macOS `Security.framework` anchor reader | `Java_shiraz_runtime_HostTrustProvider_anchors` |
| [patches/art-host-trust-store.patch](../../patches/art-host-trust-store.patch) | `wolfssljni` patch guarding missing Android CA directory | `WolfSSLTrustManager` |
| [java/shiraz/runtime/ApplicationTrustManager.java](../../java/shiraz/runtime/ApplicationTrustManager.java) | Peer-scoped `X509TrustManager` + BC PKIX validator | `ApplicationTrustManager.peer`, `checkServerTrusted`, `validatedChain` |
| [java/android/net/http/X509TrustManagerExtensions.java](../../java/android/net/http/X509TrustManagerExtensions.java) | Android `X509TrustManagerExtensions` reflective bridge | `checkServerTrusted`, `isSameTrustConfiguration`, `isUserAddedCertificate` |
| [java/shiraz/runtime/HostNetworkPolicy.java](../../java/shiraz/runtime/HostNetworkPolicy.java) | Installs `libcore.net.NetworkSecurityPolicy` before app code | `HostNetworkPolicy.install`, `Applied` |
| [java/shiraz/runtime/NetworkSecurityConfig.java](../../java/shiraz/runtime/NetworkSecurityConfig.java) | Binary XML `<network-security-config>` parser & pin verifier | `NetworkSecurityConfig.parse`, `isCleartextTrafficPermitted`, `checkServerTrusted` |
| [java/shiraz/runtime/ManifestNetworkPolicy.java](../../java/shiraz/runtime/ManifestNetworkPolicy.java) | Target-SDK / manifest cleartext decision (zero libcore deps) | `ManifestNetworkPolicy.cleartextPermitted` |
| [java/shiraz/runtime/NetworkPolicyResources.java](../../java/shiraz/runtime/NetworkPolicyResources.java) | Resolves `@bool/...` and `@xml/...` policy resource IDs | `NetworkPolicyResources.cleartextPermitted`, `resource` |
| [java/shiraz/runtime/HostKeyStoreProvider.java](../../java/shiraz/runtime/HostKeyStoreProvider.java) | Software `AndroidKeyStore` provider (`shiraz-keystore.properties`) | `HostKeyStoreProvider.install`, `Store`, `AES` |
| [java/shiraz/runtime/HostRsaKeyPairGenerator.java](../../java/shiraz/runtime/HostRsaKeyPairGenerator.java) | Software RSA keypair + self-signed X.509 DER generator | `HostRsaKeyPairGenerator.initialize`, `generateKeyPair` |
| [java/shiraz/runtime/HostStorage.java](../../java/shiraz/runtime/HostStorage.java) | Canonicalized, `0700`-restricted app data path allocator | `HostStorage.filePath`, `databasePath`, `primaryPath` |
| [java/shiraz/runtime/CapturePermissions.java](../../java/shiraz/runtime/CapturePermissions.java) | Camera/mic consent UI, lease tracking, and Wi-Fi audit log | `CapturePermissions.authorize`, `prompt`, `revoke`, `wifiAccess` |
| [java/shiraz/runtime/PermissionRequests.java](../../java/shiraz/runtime/PermissionRequests.java) | Main-thread `requestPermissions` queue & rotation handoff | `PermissionRequests.request`, `bind`, `close` |
| [java/shiraz/runtime/TestLocationConfig.java](../../java/shiraz/runtime/TestLocationConfig.java) | Explicit `SHIRAZ_TEST_LOCATION` parser & declared-only grant | `TestLocationConfig.fromEnvironment`, `grants` |
| [native/capture.cpp](../../native/capture.cpp) | Linux V4L2/ALSA capture JNI guarded by `CapturePermissions` | `allowed()`, `Java_shiraz_runtime_NativeCapture_*` |
| [native/darwin/capture.mm](../../native/darwin/capture.mm) | macOS AVFoundation capture JNI + TCC `AVCaptureDevice` checks | `allowed()`, `hostPermission()`, `Java_shiraz_runtime_NativeCapture_*` |
| [scripts/commit_guard.py](../../scripts/commit_guard.py) | Staged Git snapshot filter for secrets, binaries, forbidden dirs | `unsafe`, `main`, `FORBIDDEN_DIRS`, `PUBLIC_DOCS`, `SECRET` |
| [scripts/darwin_linux_guard.py](../../scripts/darwin_linux_guard.py) | `unifdef -U__APPLE__ -U_WIN32` Linux build-path invariance check | `linux_view`, `main` |
| [.githooks/pre-commit](../../.githooks/pre-commit) | Runs `commit_guard.py`, `version.py --check`, `lint.py --staged` | Git hook script |
| [.githooks/commit-msg](../../.githooks/commit-msg) | Validates Conventional Commit header & runs `commit_guard.py` | Git hook script |

---

## 3. Detailed Specifications

### 3.1 `SandboxPolicy` Schema, Validation & Plan Materialization

Defined as a frozen dataclass in [src/shiraz/sandbox.py](../../src/shiraz/sandbox.py):

| Field | Type | Default | Validation / Invariant |
| :--- | :--- | :--- | :--- |
| `package_name` | `str` | required | Must match `^[A-Za-z][A-Za-z0-9_]*(\.[A-Za-z][A-Za-z0-9_]*)+$` |
| `data_dir` | `str` | required | Non-empty, no ASCII control chars `[\x00-\x1f\x7f]` |
| `cache_dir` | `str` | required | Non-empty, no ASCII control chars `[\x00-\x1f\x7f]` |
| `read_only_paths` | `Tuple[str, ...]` | `()` | Each entry non-empty, no `[\x00-\x1f\x7f]` |
| `extra_read_write_paths` | `Tuple[str, ...]` | `()` | Each entry non-empty, no `[\x00-\x1f\x7f]` |
| `allow_network` | `bool` | `True` | `False` denies outbound/inbound non-Unix sockets |
| `allow_jit` | `bool` | `True` | Controls macOS JIT entitlement / Seatbelt codesignature rule |
| `memory_limit_mb` | `int` | `2048` | Strictly `> 0` |
| `max_processes` | `int` | `32` | Strictly `> 0` |

**Backend resolution (`resolve_sandbox_backend`):**
- `Linux` -> `'landlock-seccomp'`
- `Darwin` -> `'seatbelt-app-sandbox'`
- `Windows` -> `'job-object-restricted-token'`

**Plan materialization (`prepare_sandbox_launch`):**
Writes `<work_dir>/sandbox-plan.json` (sorted, indented JSON) and sets environment updates:
- `SHIRAZ_SANDBOX_BACKEND`: backend identifier string
- `SHIRAZ_SANDBOX_NETWORK`: `'1'` if `policy.allow_network` else `'0'`

**CLI / Python defaults and invariants:**
- `shiraz run`, `shiraz install-desktop`, and `shiraz daemon` default to `sandbox=True` (`--sandbox` explicit, `--no-sandbox` opt-out). Combining `--no-sandbox` with `--sandbox` or `--no-network` fails validation in [src/shiraz/cli.py](../../src/shiraz/cli.py), [src/shiraz/launch_settings.py](../../src/shiraz/launch_settings.py), [src/shiraz/desktop_install.py](../../src/shiraz/desktop_install.py), and [src/shiraz/runtime.py](../../src/shiraz/runtime.py).
- **Important nuance:** Direct Python calls to `run_activity(..., sandbox=False)` and `normalize_settings()` default `sandbox=False` unless `sandbox=True` is supplied. Additionally, `HostSession._start` disables `SHIRAZ_DIRECT_LAUNCH` / warm-pool direct dispatch whenever `settings.get('sandbox')` is `True`, routing sandboxed runs through `shiraz.app_worker` -> `run_activity`.
- In `run_activity`, `SandboxPolicy` is populated with `read_only_paths=(ROOT, apk.parent, [SHIRAZ_LIVE_INPUT parent])`, `extra_read_write_paths=(work, [snapshot parent], [SHIRAZ_PRESENT_SNAPSHOT parent], [darwin fontconfig/user cache or Linux XDG_RUNTIME_DIR])`, and `allow_jit = (execution_mode != 'interpreter') or (darwin and SHIRAZ_GUEST_LOADER == '1')`.

### 3.2 Linux Landlock LSM + `PR_SET_NO_NEW_PRIVS` + seccomp-BPF

#### Plan Schema (`build_linux_landlock_policy`)
- `no_new_privs`: `true`
- `read_only_paths`: deduplicated `['/usr', '/lib', '/lib64', '/bin', '/etc', '/etc/ssl', '/etc/fonts', '/proc', '/sys', '/dev', *policy.read_only_paths]`, plus `'/nix/store'`, `'/run/opengl-driver'`, `'/run/current-system'` when `/nix/store` exists.
- `read_write_paths`: deduplicated `[policy.data_dir, policy.cache_dir, *policy.extra_read_write_paths, '/tmp', '/dev/shm']`.
- `seccomp_deny_network`: `not policy.allow_network`
- `rlimit_as_bytes`: `policy.memory_limit_mb * 1024 * 1024`
- `rlimit_nproc`: `policy.max_processes`

*(Note: `sandbox_exec.py` currently does **not** invoke `setrlimit` for `rlimit_as_bytes` or `rlimit_nproc`; those keys are emitted into `sandbox-plan.json` only.)*

#### Landlock Enforcement (`sandbox_exec.py` & `native/sandbox_linux.cpp`)
Both the Python `ctypes` executor ([src/shiraz/sandbox_exec.py](../../src/shiraz/sandbox_exec.py)) and the C++ library ([native/sandbox_linux.cpp](../../native/sandbox_linux.cpp)) invoke Landlock via raw syscalls (`__NR_landlock_create_ruleset=444`, `__NR_landlock_add_rule=445`, `__NR_landlock_restrict_self=446`) so builds do not depend on recent UAPI headers:

1. Query ABI version via `landlock_create_ruleset(NULL, 0, LANDLOCK_CREATE_RULESET_VERSION=1)`. Returns `-ENOSYS` if `<= 0`.
2. Compute `handled_access_fs` bitmask:
   - Read rights (ABI v1): `EXECUTE (1<<0) | READ_FILE (1<<2) | READ_DIR (1<<3)`.
   - Write rights (ABI v1): `WRITE_FILE (1<<1) | REMOVE_DIR (1<<4) | REMOVE_FILE (1<<5) | MAKE_DIR (1<<7) | MAKE_REG (1<<8) | MAKE_SYM (1<<12) | MAKE_SOCK (1<<9) | MAKE_FIFO (1<<10)`.
   - Handled mask also includes `MAKE_CHAR (1<<6) | MAKE_BLOCK (1<<11)`.
   - If `abi >= 2`: adds `LANDLOCK_ACCESS_FS_REFER (1<<13)` to both `handled` and `write_rights`.
   - If `abi >= 3`: adds `LANDLOCK_ACCESS_FS_TRUNCATE (1<<14)` to both `handled` and `write_rights`.
3. For each existing absolute path in `read_only_paths` / `read_write_paths`, open with `O_PATH | O_CLOEXEC` and attach `LANDLOCK_RULE_PATH_BENEATH (1)`. In `sandbox_exec.py`, non-directory targets mask out `_DIR_ONLY_ACCESS` bits (`READ_DIR`, `REMOVE_*`, `MAKE_*`, `REFER`).
4. Call `prctl(PR_SET_NO_NEW_PRIVS=38, 1, 0, 0, 0)` followed by `landlock_restrict_self(ruleset_fd, 0)`.
5. Error contract in `sandbox_exec.py`: fails closed with exit code `126` if Landlock returns non-zero, unless `rc == -errno.ENOSYS` **and** `SHIRAZ_SANDBOX_ALLOW_FALLBACK=1` (which logs `SHIRAZ_SANDBOX_WARN linux-landlock-unavailable` to stderr).

#### Seccomp-BPF Network Deny (`apply_linux_seccomp_no_network` & `packaging/offline.h`)
When `allow_network=False` (or `--no-internet` in AppImage `shiraz-app`), a classic BPF filter is attached after `prctl(PR_SET_NO_NEW_PRIVS, 1, ...)`:
- **Architecture guard:** Validates `seccomp_data.arch` against `AUDIT_ARCH_X86_64 (0xC000003E)` or `AUDIT_ARCH_AARCH64 (0xC00000B7)`; mismatches trigger `SECCOMP_RET_KILL_PROCESS`.
- **x32 ABI rejection (x86_64):** Syscall numbers `>= 0x40000000` return `SECCOMP_RET_ERRNO | EPERM`.
- **`io_uring` blocking:** Syscalls `io_uring_setup` (`425`), `io_uring_enter` (`426`), and `io_uring_register` (`427`) return `SECCOMP_RET_ERRNO | EPERM` to close socket-creation bypasses.
- **Socket domain filter:** `socket` (`41` on x86_64, `198` on aarch64) and `socketpair` (`53` on x86_64, `199` on aarch64) inspect `args[0]` (`domain`). `AF_UNIX (1)` is allowed (`SECCOMP_RET_ALLOW`) so Wayland/DBus/PipeWire/binder IPC continue working; all other domains fail with `SECCOMP_RET_ERRNO | ENETUNREACH`.
- **Inherited socket scrubbing (`packaging/offline.h` only):** `restrictInternet()` enumerates `/proc/self/fd` before installing seccomp and closes every open `S_ISSOCK` descriptor so inherited sockets from a parent cannot bypass the filter. (`sandbox_exec.py` does **not** perform this fd scrub because `HostSession`/`run_activity` intentionally pass `AF_UNIX` broker/activity/job socket FDs across `exec`.)

### 3.3 AppImage & Flatpak Confinement

- **AppImage (`packaging/app_run.cpp`):**
  - Enforces `umask(0077)` and verifies `argv[0]` resolves to `.../usr/bin/shiraz-app` without `:` in `AppDir`.
  - Validates `launch.properties` keys (`package`, `application`, `activity`, `sha256` `[0-9a-f]{64}`, `version` `\d+\.\d+\.\d+`), ensures `data` and `cache` are outside `AppDir`, and takes an exclusive `flock` on `<data>/.session.lock` (`0600`).
  - Outside Flatpak (`!inFlatpak` where `inFlatpak` checks `/.flatpak-info` or `$FLATPAK_ID`), Landlock is **enabled by default** via `applyAppImageSandbox()` (RO: `AppDir`, `/usr`, `/lib`, `/lib64`, `/bin`, `/etc`, `/proc`, `/sys`, `/dev`, `/nix`; RW: `data`, `cache`, `/tmp`, `/dev/shm`, `XDG_RUNTIME_DIR`, snapshot parent). If the kernel lacks Landlock (`-ENOSYS`), `app_run.cpp` silently continues without Landlock; other negative errnos fail launch.
  - `--no-internet` calls `restrictInternet()`. `--no-sandbox` disables Landlock; `--sandbox` + `--no-sandbox` is rejected.
  - `scripts/build_appimage.py` verifies SHA-256 checksums for pinned `appimagetool` (`1.9.1`), `type2-runtime` (`20251108`), and `mozilla-ca.pem` (`cacert-2026-10-20.pem`), strips `DT_RPATH` with `patchelf --remove-rpath` on host-supplied ELF objects (preserving `.oat`/`.odex` and `usr/android-lib`), validates ELF machine types (`x86_64=62`, `aarch64=183`), and writes `files.sha256.json` + `<image>.sha256`.
- **Flatpak (`scripts/ostree_bundle.py`, `scripts/build_flatpak.py`):**
  - App ID prefix `io.github.spectre_oss.shiraz.<pkg>` on runtime `org.freedesktop.Platform/<arch>/24.08`.
  - `/metadata` INI grants `shared=ipc;network;` (or `shared=ipc;` with `--no-internet`), `sockets=wayland;fallback-x11;pulseaudio;`, `devices=dri;`, `filesystems=xdg-run/pipewire-0:ro;`, and session bus `talk` access only for `org.freedesktop.Notifications` and `org.freedesktop.portal.Desktop`.

### 3.4 macOS Seatbelt SBPL & App Sandbox Entitlements

- **Seatbelt SBPL v1 (`build_macos_seatbelt_profile`):**
  - Generated into `<work_dir>/sandbox.sb` and executed as `/usr/bin/sandbox-exec -f <profile> <cmd...>`.
  - Policy begins with `(version 1)`, `(deny default)`, `(import "bsd.sb")`.
  - Grants `process-exec`, `process-fork`, `signal (target self)`, `mach-lookup`, `iokit-open`, `ipc-posix-shm`, `sysctl-read`, and `file-read-metadata`.
  - Grants `file-read*` on `/System`, `/usr/lib`, `/usr/share`, `/Library/Fonts`, `/Library/Keychains`, `/Library/Preferences`, `/Library/Security`, `/private/var/db/{dyld,mds,crls,timezone}`, `/dev`, and `policy.read_only_paths`.
  - Grants `file-read* file-write*` on `policy.data_dir`, `policy.cache_dir`, `policy.extra_read_write_paths`, `/dev/{null,zero,dtracehelper}`, `/dev/fd`, `/private/tmp`, and `/tmp`.
  - Conditionally emits `(allow process-info-codesignature)` if `policy.allow_jit` is `True`; emits `(allow network-outbound network-inbound network-bind)` if `policy.allow_network` else `(deny network*)`.
  - `_escape_sbpl` rejects ASCII control characters and escapes `\` and `"`.
- **Entitlements (`build_macos_entitlements` & `scripts/build_macos_app.py`):**
  - `build_macos_entitlements` emits `com.apple.security.app-sandbox=True`, `com.apple.security.files.user-selected.read-write=True`, optional `com.apple.security.cs.allow-jit=True`, `com.apple.security.network.client=True`, and `com.apple.security.cs.disable-library-validation=True`.
  - `scripts/build_macos_app.py` signs `.app` bundles with `--options runtime` (Hardened Runtime) by default, enables `disable-library-validation` automatically for ad-hoc (`-`) signatures with bundled frameworks, and only enables `com.apple.security.app-sandbox` when `--sandbox` is passed (`--no-network` omits `network.client`).
  - `src/shiraz/darwin_app.py` and `src/shiraz/desktop_install.py` populate `NSCameraUsageDescription`, `NSMicrophoneUsageDescription`, `NSLocationUsageDescription`, and `NSLocationWhenInUseUsageDescription` in `Info.plist` for TCC privacy prompts, copying the unmodified ART Mach-O executable (`ShirazHost`) without patching or re-signing it in `darwin_app.py`.

### 3.5 Windows Job Objects, Restricted Tokens & MSIX

- **Runtime launch observer (`windows_sandbox_observer` in `sandbox.py`):**
  - Uses `ctypes.WinDLL('kernel32')` (`CreateJobObjectW`, `SetInformationJobObject`, `AssignProcessToJobObject`, `IsProcessInJob`).
  - Sets `JobObjectExtendedLimitInformation` (`class=9`): `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE (0x2000)`, `JOB_OBJECT_LIMIT_ACTIVE_PROCESS (0x8)` (`max_processes`), and `JOB_OBJECT_LIMIT_PROCESS_MEMORY (0x100)` (`memory_limit_mb * 1 MiB`).
  - Sets `JobObjectBasicUIRestrictions` (`class=4`): `JOB_OBJECT_UILIMIT_DESKTOP (0x40)`, `DISPLAYSETTINGS (0x10)`, `EXITWINDOWS (0x80)`, `GLOBALATOMS (0x20)`, `SYSTEMPARAMETERS (0x08)`.
- **Native Win32 C exports (`native/win32/sandbox.cpp` & `process_spawn.cpp`):**
  - `shiraz_win32_sandbox_create_job` configures `KILL_ON_JOB_CLOSE`, `JOB_OBJECT_LIMIT_JOB_MEMORY` (job-wide rather than per-process), `ACTIVE_PROCESS`, and UI restrictions (`DESKTOP | EXITWINDOWS | GLOBALATOMS | SYSTEMPARAMETERS | WRITECLIPBOARD`).
  - `shiraz_win32_sandbox_create_restricted_token` calls `CreateRestrictedToken(currentToken, DISABLE_MAX_PRIVILEGE, ...)` to strip privileges from a duplicated primary token.
  - `shiraz_win32_spawn_process` spawns children `CREATE_SUSPENDED | CREATE_NO_WINDOW`, binds them to a `KILL_ON_JOB_CLOSE` Job Object, and resumes execution.
- **MSIX packaging (`scripts/build_windows_app.py`):** Renders `AppxManifest.xml` with `EntryPoint="Windows.FullTrustApplication"` (desktop full-trust bridge rather than AppContainer).

### 3.6 Network Security Policy, TLS Trust & KeyStore

#### TLS Provider Bridge (`HostTlsProvider`, `HostTlsEngine`, `OpenSSLSocketImpl`)
- `HostTlsProvider` registers JCA provider `"ShirazTLS"` at priority 1, wrapping `wolfJSSE` (`SSLContext.TLS`, `TLSv1.2`, `TLSv1.3` if supported, `Default`), and wraps `SSLSocketFactory` in `OpenSSLSocketFactoryImpl` / `OpenSSLSocketImpl` and `SSLEngine` in `HostTlsEngine`.
- **Session resumption disabled:** `Context.engineInit` calls `setSessionCacheSize(0)` on both client and server `SSLSessionContext`s and wraps them in `NoResumptionContext` (throwing `UnsupportedOperationException` on `setSessionCacheSize`/`getSessionCacheSize`) because pinned `wolfJSSE` `SessionStore(0)` key-caches by host+port only and produces invalid TLS 1.3 binders across changing ALPN offers.
- **Endpoint hostname verification:** Both `OpenSSLSocketImpl` and `HostTlsEngine` enforce `OkHostnameVerifier.INSTANCE.verify(peerHost, session)` when `endpointIdentificationAlgorithm` is `"HTTPS"` (non-HTTPS algorithms and custom SNI/algorithm constraints throw `UnsupportedOperationException`). Failed handshakes invalidate the session and close the socket/engine.
- **Unavailable mode:** On macOS when `-Dshiraz.tls=unavailable` is set and `wolfJSSE` is absent, `HostTlsProvider.install()` logs `SHIRAZ_UNSUPPORTED tls` without installing a trust-all manager or plaintext fallback.

#### Host CA Anchors (`HostTrustProvider` & `ApplicationTrustManager`)
- `HostTrustProvider` (`"ShirazTrust"`) installs at priority 1 on macOS (`install()`) or Linux (`installIfAvailable()`, disabled by `SHIRAZ_DISABLE_HOST_TRUST=1`).
- Native JNI symbol `Java_shiraz_runtime_HostTrustProvider_anchors`:
  - **macOS (`native/darwin/trust.cpp`):** Calls `SecTrustCopyAnchorCertificates` (public anchors only; never enumerates private keys/identities; enforces `1 <= count <= 4096`, `1 <= certBytes <= 1 MiB`).
  - **Linux (`native/linux/trust.cpp`):** Reads PEM `-----BEGIN CERTIFICATE-----` blocks (max 16 MiB bundle, 4096 anchors, 1 MiB/cert, ASN.1 `0x30` prefix, deduplicated) from `$SHIRAZ_SYSTEM_CA_BUNDLE`, else `$SSL_CERT_FILE`, else distribution paths (`/etc/ssl/certs/ca-certificates.crt`, `/etc/pki/tls/certs/ca-bundle.crt`, `/etc/ssl/ca-bundle.pem`, `/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem`, `/etc/ssl/cert.pem`).
- **Packaged CA fallback:** AppImage/Flatpak launchers pass `-Djavax.net.ssl.trustStore=<share>/cacerts.jks` (built from pinned `mozilla-ca.pem` via `BuildTrustStore.java`, password `"changeit"`) and `-Dshiraz.hostTrustStoreFallback=true`, merging Mozilla roots with live host anchors (or acting as fallback if host anchors are absent).
- **`ApplicationTrustManager`:** Wraps the default `X509TrustManager` using a `ThreadLocal<Peer>` hostname scope (`ApplicationTrustManager.peer(host)`). Re-parses peer certs via `"BC"` `CertificateFactory`, enforces `1 <= chain.length <= 64`, `<= 4 MiB` encoded chain size, `checkValidity()`, EKU (`1.3.6.1.5.5.7.3.1` or `2.5.29.37.0`), `KeyUsage`, and runs BouncyCastle `"PKIX"` `CertPathBuilder` with `setRevocationEnabled(false)`.

#### Cleartext & `<network-security-config>` (`HostNetworkPolicy`, `NetworkSecurityConfig`)
- Installed atomically by `ActivityRunner` (and service/job runners) via `libcore.net.NetworkSecurityPolicy.setInstance(...)` before loading app classes.
- **Default rule (`ManifestNetworkPolicy`):** If `networkSecurityConfig` is absent, checks `android:usesCleartextTraffic` (`"true"`, `"false"`, or `@bool/...` via `NetworkPolicyResources`); otherwise `targetSdk < 28` permits cleartext and `targetSdk >= 28` denies it. When `networkSecurityConfig` XML is present, `usesCleartextTraffic` is ignored for inherited defaults per Android behavior.
- **`NetworkSecurityConfig` Binary XML parser bounds:**
  - Supports `<base-config>`, nested `<domain-config>` (max depth `32`, max `1024` unique ASCII hostnames or `inet_pton`-validated IPv6 literals with optional `%zone`), `<debug-overrides>` (active only when `debuggable=true`), `<trust-anchors>` (`src="system"`, `src="user"` -> empty set, or `@raw/...` max `1 MiB`/resource, `4 MiB` total, `1024` certs total, `256` sources/rule), `<pin-set expiration="YYYY-MM-DD">` (`SHA-256` 32B or `SHA-512` 64B SPKI digests, max `256` pins), and `<certificateTransparency enabled="..."/>` (validated and ignored under Shiraz's API-27 profile).
  - Longest-suffix domain matching with `includeSubdomains`. Rejects duplicate `<base-config>`, `<debug-overrides>`, `<trust-anchors>`, `<pin-set>`, duplicate domains, and unknown attributes. `X509TrustManagerExtensions` delegates `checkServerTrusted(chain, authType, host)` and `isSameTrustConfiguration` (`isUserAddedCertificate` always returns `false`).

#### Software `AndroidKeyStore` (`HostKeyStoreProvider`, `HostRsaKeyPairGenerator`)
- Registers `"AndroidKeyStore"` persisted to `<data>/files/shiraz-keystore.properties` via `0600` atomic temp-file replacement (`Base64(alias)` keys, `ALGORITHM:Base64(bytes)` values).
- Supports AES (`128`/`192`/`256`) and RSA (`512..4096` bits, multiple of 8, self-signed `SHA256withRSA` X.509 certificate).
- Explicitly rejects hardware/auth policies (`isStrongBoxBacked()`, `isUserAuthenticationRequired()`, `getAttestationChallenge()`, `getKeyValidityStart()`, `getKeyValidityForOriginationEnd()`) with `InvalidAlgorithmParameterException`.

### 3.7 Capture Consent, Location & Storage Isolation

- **Capture consent (`CapturePermissions` & `PermissionRequests`):**
  - Supports `android.permission.CAMERA` and `android.permission.RECORD_AUDIO` only if declared in the APK manifest (`permission.count <= 1024`).
  - Persists decisions (`"foreground"` or `"denied"`, max `16384` bytes) in `<data>/privacy/permissions.properties` (`0600`) and appends timestamped metadata-only events (never audio/image payloads) to `<data>/privacy/access-history.log` (`0600`, rotates at 512 KiB to `access-history.previous.log`).
  - `"Only this time"` (`once`) grants expire immediately when `setForeground(false)` is called (background/focus loss) and stop active capture leases (`max 16`).
  - Native JNI (`native/capture.cpp`, `native/darwin/capture.mm`) calls `CapturePermissions.authorize(permission)` on open/read/frame/size calls; macOS also checks `AVCaptureDevice authorizationStatusForMediaType` / `requestAccessForMediaType` (60s timeout, requires `NS*UsageDescription` in `Info.plist`).
  - `WifiManager` audits service requests, `isWifiEnabled`/`getWifiState`, and redacted SSID/connection-info calls via `CapturePermissions.wifiAccess(...)`.
- **Test location (`TestLocationConfig`):** `SHIRAZ_TEST_LOCATION=lat,lon[,accuracy]` enables a synthetic fix only when the APK declares `ACCESS_FINE_LOCATION` or `ACCESS_COARSE_LOCATION`; never enables host GPS by default.
- **Storage canonicalization (`HostStorage`):** Enforces `0700` (`rwx------`) permissions on created directories, rejects NULs/path separators/`..`/symlinks on internal file access, and verifies `getCanonicalFile().toPath().startsWith(...)` containment.

### 3.8 Repository Commit & Platform Guards

- **`scripts/commit_guard.py`** (invoked by `.githooks/pre-commit`, `.githooks/commit-msg`, and `make check`):
  - Scans `git ls-files --stage -z` (staged index entries).
  - Blocks non-regular/symlink/submodule modes (anything other than `100644`/`100755`), unresolved merge stages (`!= '0'`), files `> 1 MiB`, NUL bytes, `\x7fELF` / `PK\x03\x04` headers, case-insensitive path collisions (APFS safety), `.env*` files, forbidden suffixes (`.apk`, `.apks`, `.aab`, `.dex`, `.jar`, `.class`, `.so`, `.a`, `.o`, `.elf`, `.appimage`, `.exe`, `.bin`, `.zip`, `.gz`, `.xz`, `.log`, `.sqlite`, `.pem`, `.key`, `.p12`, `.pfx`, `.jks`, `.keystore`, `.pyc`), forbidden directories (`context`, `.deps`, `.local`, `build`, `dist`, `data`, `runs`, `docs`, `doc`, `secrets`, `credentials`, `__pycache__`, exempting `java/`/`optional-java/` packages named `credentials`/`data` and `PUBLIC_DOCS` allowlisted files), and regex-matched private keys / tokens (`AKIA`/`ASIA`, `gh[pousr]_`, `github_pat_`, `sk-`, `api_key`/`access_token`/`password`/`client_secret`).
- **`scripts/darwin_linux_guard.py`:** Strips `#if defined(__APPLE__)` and `#if defined(_WIN32)` blocks via `unifdef -U__APPLE__ -U_WIN32` on modified C/C++/ObjC++/ASM files and fails if the Linux preprocessor view differs from the baseline revision.

---

## 4. Platform Behavior & Known Limits

| Capability | Linux | macOS (Darwin) | Windows |
| :--- | :--- | :--- | :--- |
| **Default CLI / AppImage sandbox** | Landlock ABI v1-v3 (`sandbox_exec.py` or `app_run.cpp`) | Seatbelt `/usr/bin/sandbox-exec -f sandbox.sb` | Win32 Job Object via `ctypes` (`windows_sandbox_observer`) |
| **Filesystem write confinement** | Enforced by Landlock; `/tmp` & `/dev/shm` & `XDG_RUNTIME_DIR` remain RW in default plan | Enforced by SBPL `(deny default)`; `/tmp`, `/private/tmp`, data/cache RW | **Not enforced** by Job Object (`writable_directories` in plan is informational only) |
| **Network isolation (`--no-network`)** | seccomp-BPF blocks `io_uring_*` and non-`AF_UNIX` `socket`/`socketpair` (`ENETUNREACH`) | SBPL `(deny network*)` / omits `com.apple.security.network.client` | **Not enforced** by Job Object (`allow_network` in plan is informational only) |
| **Process & memory limits** | Emitted in `sandbox-plan.json` (`rlimit_as_bytes`, `rlimit_nproc`), **not applied** by `sandbox_exec.py` | **Not applied** by SBPL profile | Enforced via `JOB_OBJECT_LIMIT_ACTIVE_PROCESS` & `JOB_OBJECT_LIMIT_PROCESS_MEMORY` |
| **Restricted token / privileges** | `PR_SET_NO_NEW_PRIVS` always set | App Sandbox entitlements optional (`--sandbox` in `build_macos_app.py`) | `CreateRestrictedToken(DISABLE_MAX_PRIVILEGE)` exists in `native/win32/sandbox.cpp` but **not wired** into `windows_sandbox_observer` or `shiraz_win32_spawn_process` |
| **Host CA trust store** | `libshiraz-trust.so` (`native/linux/trust.cpp`) + `cacerts.jks` fallback | `Security.framework` (`native/darwin/trust.cpp`) | **No native Windows CryptoAPI trust provider** (`HostTrustProvider` handles Darwin/Linux only) |
| **Capture hardware & TCC** | V4L2 + ALSA + `CapturePermissions` | AVFoundation + TCC `requestAccessForMediaType` + `CapturePermissions` | Probe stubs in `platform_services.cpp`; no full Android capture bridge |

### Honest Security Gaps vs. Android SELinux
1. **Shared host UID & desktop session exposure:** Processes run under the invoking desktop user's UID; Linux Landlock and macOS Seatbelt allow read access to system libraries (`/usr`, `/etc`, `/nix/store`) and RW access to `/tmp`, `/dev/shm`, and `XDG_RUNTIME_DIR` (needed for Wayland/PipeWire sockets). An app inside `XDG_RUNTIME_DIR` could potentially reach other user session sockets unless further restricted.
2. **No seccomp syscall allowlist when network is allowed:** Outside `--no-network`, Linux `sandbox_exec.py` and `app_run.cpp` do not install a general seccomp filter.
3. **AppImage vs. `sandbox_exec.py` divergence:** `app_run.cpp` silently skips Landlock on `-ENOSYS` (older kernels without Landlock), whereas `sandbox_exec.py` fails closed unless `SHIRAZ_SANDBOX_ALLOW_FALLBACK=1`; conversely, `app_run.cpp` closes inherited sockets before seccomp while `sandbox_exec.py` leaves `AF_UNIX` broker FDs open.
4. **Windows isolation is resource/UI-only today:** `windows_sandbox_observer` enforces memory, process-count, kill-on-close, and UI handle/desktop limits, but does not yet attach a Restricted Token, AppContainer SID, ACLs for `writable_directories`, or Windows Firewall / WFP rules for `allow_network=False`.
5. **In-JVM checks are cooperative:** `CapturePermissions`, `HostNetworkPolicy`, `HostKeyStoreProvider` (plaintext properties with `0600` perms), and `HostStorage` protect well-behaved Java/JNI callers; arbitrary native ELF/Mach-O guest code running in-process shares the ART address space and is only bounded by the OS sandbox.

---

## 5. Refactoring & Rust Migration Notes

### Current Coupling & Pain Points
- **Duplicated policy/BPF logic:** Linux Landlock ruleset construction and seccomp-BPF bytecode are duplicated across [src/shiraz/sandbox_exec.py](../../src/shiraz/sandbox_exec.py), [native/sandbox_linux.cpp](../../native/sandbox_linux.cpp), and [packaging/offline.h](../../packaging/offline.h); Windows Job Object constants/flags differ subtly between [src/shiraz/sandbox.py](../../src/shiraz/sandbox.py) (`PROCESS_MEMORY`, `DISPLAYSETTINGS`) and [native/win32/sandbox.cpp](../../native/win32/sandbox.cpp) (`JOB_MEMORY`, `WRITECLIPBOARD`).
- **Default drift:** `cli.py` and `desktop_install.py` default to `sandbox=True`, whereas `run_activity()` and `launch_settings.normalize_settings()` default to `sandbox=False`, requiring callers to pass `sandbox=True` explicitly.
- **Unenforced plan fields:** `rlimit_as_bytes` and `rlimit_nproc` (Linux), `restricted_token`, `writable_directories`, and `allow_network` (Windows) are serialized into `sandbox-plan.json` without runtime enforcement in the corresponding launchers.

### Recommended Rust Crate Split (Pure Logic vs. OS Adapters)
1. **`shiraz-sandbox-policy` (pure `no_std`/`std` logic, zero OS FFI):**
   - Owns `SandboxPolicy`, package/path/control-char validation, backend selection, SBPL string escaping and profile rendering, entitlements plist model, and JSON plan serialization/deserialization.
2. **`shiraz-sandbox-linux` (OS adapter):**
   - Single canonical implementation of Landlock ABI v1-v3+ (`landlock` crate or raw `libc::syscall`), `PR_SET_NO_NEW_PRIVS`, `setrlimit` (`RLIMIT_AS`, `RLIMIT_NPROC`), and seccomp-BPF network/io_uring filter + `/proc/self/fd` socket scrubbing, shared by both CLI launches and the native AppImage launcher (`shiraz-app`).
3. **`shiraz-sandbox-darwin` & `shiraz-sandbox-win32` (OS adapters):**
   - `shiraz-sandbox-darwin`: `sandbox-exec` wrapper and `codesign`/entitlements integration.
   - `shiraz-sandbox-win32`: Unified Win32 Job Object + `CreateRestrictedToken` + `CreateProcessAsUserW` / AppContainer + WFP network denial so `sandbox.py` and `native/win32/sandbox.cpp` converge on one implementation.
4. **`shiraz-trust` & `shiraz-netpolicy`:**
   - Pure-Rust binary-XML `<network-security-config>` parser/validator and X.509/SPKI pin matcher (replacing `NetworkSecurityConfig.java` parsing logic via JNI if desired) + native host CA reader (`native/linux/trust.cpp`, `native/darwin/trust.cpp`, plus Windows `CertOpenSystemStoreW` parity).

### Existing Test Suites Serving as Parity Oracles
- **Cross-platform sandbox plans & live enforcement:** [tests/test_sandbox.py](../../tests/test_sandbox.py) (policy validation, plan schemas for all 3 OSes, live macOS `sandbox-exec` write denial, live Linux Landlock + `ENETUNREACH` seccomp probe, live Windows Job Object attachment).
- **Native Landlock C++ ABI:** [tests/sandbox_linux.cpp](../../tests/sandbox_linux.cpp) (`-EINVAL`, `-ENOSYS`, forked `EACCES` enforcement).
- **AppImage seccomp & launcher safety:** [tests/test_appimage_launcher.py](../../tests/test_appimage_launcher.py) (`test_offline_blocks_native_network_and_children_but_keeps_unix_ipc`, `test_sandbox_default_and_opt_out_diagnostics`, symlink escape, session lock) and [tests/test_appimage.py](../../tests/test_appimage.py) (hash verification, arch validation).
- **Win32 sandbox & DPAPI:** [tests/win32/platform_test.cpp](../../tests/win32/platform_test.cpp) (`shiraz_win32_sandbox_*`, `shiraz_win32_spawn_process`, `shiraz_win32_dpapi_*`).
- **TLS, trust & network policy:** [tests/test_network_policy.py](../../tests/test_network_policy.py), [tests/native/linux_trust.cpp](../../tests/native/linux_trust.cpp), [tests/java/AndroidTlsSmoke.java](../../tests/java/AndroidTlsSmoke.java), [tests/java/ApplicationTrustSmoke.java](../../tests/java/ApplicationTrustSmoke.java), [tests/java/NetworkPolicySmoke.java](../../tests/java/NetworkPolicySmoke.java), and [tests/java/NetworkConfigSmoke.java](../../tests/java/NetworkConfigSmoke.java).
- **Capture consent & commit guards:** [tests/java/CaptureSmoke.java](../../tests/java/CaptureSmoke.java), [tests/test_workflow.py](../../tests/test_workflow.py), and [tests/test_darwin_linux_guard.py](../../tests/test_darwin_linux_guard.py).
