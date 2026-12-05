# APK Inspection, Binary Resources, Signatures, ELF, PackageRegistry & F-Droid Specification

**Repository**: `shiraz-core` (`VERSION` `0.363.2`)  
**Scope**: Static APK/DEX/ELF/AXML/ARSC inspection, APK signing & verification, host-owned SQLite package enrollment (`registry.sqlite`), `application.properties` metadata emission, temporary AppImage installation, and the F-Droid `index-v1.jar` client.

---

## 1. Scope & Architecture

Shiraz treats every APK as untrusted input. Static inspection (`inspect_apk`), binary XML/resource parsing, ELF section inspection, and signature verification operate on bounded byte buffers or frozen regular-file snapshots without executing guest DEX/native code or mutating the source APK. Trusted package identities, logical UIDs (`10000`–`19999`), component policies, accounts, jobs, pending intents, and sync queues are persisted host-side in `registry.sqlite` and enforced across process boundaries via generation-pinned SHA-256 digests and `fcntl.flock` leases.

```mermaid
flowchart TD
    CLI["shiraz CLI / Daemon / Installer"] --> Inspect["apk.py: inspect_apk()"]
    CLI --> Verify["apk_verifier.py + VerifyApk.java (apksig)"]
    CLI --> Signer["apk_signer.py: certificate_digests()"]
    CLI --> Icon["app_icon.py: extract_icon() / resolve_label()"]
    CLI --> FDroid["fdroid.py: sync() / fetch()"]

    Inspect --> Manifest["manifest.py: BinaryXml + inspect_manifest()"]
    Manifest --> Attrs["android_attributes.py: ANDROID_ATTRIBUTE_NAMES"]
    Inspect --> Elf["elf.py: inspect_elf()"]
    Inspect --> Arch["architecture.py: supports_native_abis()"]

    Verify --> Enroll["package_registry.py: PackageRegistry.enroll()"]
    Inspect --> Enroll
    Enroll --> Flags["manifest_flags.py: normalize()"]
    Flags --> ARSC["app_icon.py: ResourceTable"]
    Enroll --> Descr["authenticators.py + sync_adapters.py"]
    Enroll --> DB[("registry.sqlite (v20) + apks/<sha256>.apk + leases/")]

    DB --> Broker["service_broker.py + host_session.py (quiesce / resume / retire)"]
    Manifest --> Props["runtime.py: application_metadata() -> application.properties"]
    Native["native_payload.py: extract_native()"] --> Installed["installed.py: AppImage + package.properties"]
    FDroid -->|"Verified HTTPS + PKCS#7 RSA + SHA-256"| APK["Local APK"]
    APK --> Enroll
```

---

## 2. File & Module Inventory

| Relative Path | Role | Key Entrypoints |
| :--- | :--- | :--- |
| [apk.py](../../src/shiraz/apk.py) | Bounded APK/ZIP/DEX inventory & caching | `Dex`, `inspect_apk()`, `framework()`, `FormatError` |
| [manifest.py](../../src/shiraz/manifest.py) | AXML binary/plain XML parser & manifest extraction | `BinaryXml`, `inspect_manifest()`, `ManifestError` |
| [android_attributes.py](../../src/shiraz/android_attributes.py) | Pinned AOSP `android:attr` ID-to-name table | `ANDROID_ATTRIBUTE_NAMES` |
| [manifest_flags.py](../../src/shiraz/manifest_flags.py) | API-27 normal-UI resolution of `@` flags/process | `select()`, `resolve_boolean()`, `resolve_value()`, `normalize()` |
| [app_icon.py](../../src/shiraz/app_icon.py) | Bounded `resources.arsc` lookup, icon & label extraction | `ResourceTable`, `IconResolver`, `extract_icon()`, `resolve_label()` |
| [framework_resources.py](../../src/shiraz/framework_resources.py) | Conservative AOSP XML resource closure | `ResourceIndex`, `parse()` |
| [apk_signer.py](../../src/shiraz/apk_signer.py) | Unverified v3/v2/v1 certificate SHA-256 reader | `signing_block()`, `scheme_certificates()`, `v1_certificates()`, `certificate_digests()` |
| [apk_verifier.py](../../src/shiraz/apk_verifier.py) | Snapshot-frozen APK verification via pinned `apksig` | `verify_signatures()`, `JAR`, `JAR_SHA256` |
| [VerifyApk.java](../../scripts/java/VerifyApk.java) | Java wrapper around `com.android.apksig.ApkVerifier` | `VerifyApk.main()` |
| [elf.py](../../src/shiraz/elf.py) | Section-based 32/64-bit LE ELF `DT_NEEDED`/import scan | `inspect_elf()`, `ElfError` |
| [native_payload.py](../../src/shiraz/native_payload.py) | Bounded `ET_DYN` native `.so` extractor | `extract_native()`, `RESERVED` |
| [architecture.py](../../src/shiraz/architecture.py) | Host ABI mapping & 4 KiB/16 KiB copy-load policy | `native_abi()`, `supports_native_abis()`, `host_page_size()`, `elf_needs_copy_load()` |
| [package_registry.py](../../src/shiraz/package_registry.py) | SQLite enrollment, UID allocation, leases, IPC policy | `PackageRegistry` (`enroll`, `retire`, `lease`, `launch_apk`, `authorize_*`, `resolve_*`) |
| [authenticators.py](../../src/shiraz/authenticators.py) | `android.accounts.AccountAuthenticator` XML decoder | `inspect_authenticators()` |
| [sync_adapters.py](../../src/shiraz/sync_adapters.py) | `android.content.SyncAdapter` XML decoder | `inspect_sync_adapters()` |
| [service_descriptors.py](../../src/shiraz/service_descriptors.py) | Shared bounded service-metadata XML loader | `inspect_service_descriptors()` |
| [service_filter.py](../../src/shiraz/service_filter.py) | Bounded `IntentFilter` MIME/scheme/category matching | `validate_query()`, `matches()` |
| [sync_owners.py](../../src/shiraz/sync_owners.py) | Persistent sync-adapter owner reconciliation | `candidates()`, `reconcile()`, `selected()` |
| [sync_requests.py](../../src/shiraz/sync_requests.py) | Durable sync request queue, claim & backoff store | `validate()`, `enqueue()`, `pending()`, `claim()`, `finish()` |
| [account_store.py](../../src/shiraz/account_store.py) | Transactional account, password & token storage | `validate()`, `token_revision()`, `operate()`, `custom_token_operation()` |
| [pending_intent_store.py](../../src/shiraz/pending_intent_store.py) | Host-only capability tokens for `PendingIntent` | `PendingIntentStore` (`obtain`, `inspect`, `cancel`, `claim_send`) |
| [job_store.py](../../src/shiraz/job_store.py) | Persisted/shared job scheduling, boot & due claims | `migrate()`, `reconcile_boot()`, `put()`, `claim()`, `complete_claim()` |
| [job_work.py](../../src/shiraz/job_work.py) | Bounded per-job Intent work-item queue & triggers | `migrate()`, `append()`, `enqueue()` |
| [installed.py](../../src/shiraz/installed.py) | Temporary AppImage installer/uninstaller & audit log | `install()`, `uninstall()`, `roots()`, `audit()` |
| [fdroid.py](../../src/shiraz/fdroid.py) | F-Droid `index-v1.jar` verifier, catalog & APK fetcher | `verify_index_jar()`, `verify_pkcs7()`, `build_catalog()`, `sync()`, `fetch()` |
| [runtime.py](../../src/shiraz/runtime.py) | `application.properties` & `package.properties` encoder | `properties_text()`, `registry_metadata()`, `application_metadata()` |
| [service_broker.py](../../src/shiraz/service_broker.py) | Host-session coordinator (`quiesce`/`resume`/`retire`) | `ServiceBroker.quiesce_package()`, `resume_package()`, `retire_package()` |
| [host_control.py](../../src/shiraz/host_control.py) | Stdio JSON-line control server for shared sessions | `serve()` (`start`/`stop`/`retire`/`quiesce`/`resume`/`identity`/`status`/`shutdown`) |
| [cli.py](../../src/shiraz/cli.py) | CLI dispatch (`inspect`, `signer`, `verify-signature`, `register-package`, `fdroid`, `icon`, `label`, `metadata`) | `main()` |

---

## 3. Detailed Specifications

### 3.1 APK & DEX Inspection (`inspect_apk`)

`inspect_apk(path, *, require_dex=True)` in [apk.py](../../src/shiraz/apk.py) hashes the APK (`sha256` in 1 MiB chunks), validates the ZIP archive, and returns a JSON-serializable report:

- **ZIP entry & archive bounds**:
  - Max entries: `100_000`; max total uncompressed `file_size`: `MAX_TOTAL` (`768 MiB`).
  - Entry path invariants: rejects duplicate names, leading `/`, `..` in `PurePosixPath(name).parts`, `\`, `\x00`, and encrypted entries (`flag_bits & 1`).
  - Per-entry uncompressed size limits: `MAX_NATIVE_ENTRY` (`256 MiB`) for `lib/[^/]+/[^/]+\.so`; `MAX_ASSET_ENTRY` (`384 MiB`) for `assets/*`; `MAX_ENTRY` (`128 MiB`) for all other entries.
  - Requires `AndroidManifest.xml`.
- **DEX parser (`Dex`)**:
  - Scans entries matching `classes(?:[2-9]|[1-9][0-9]+)?\.dex`; if `require_dex=True` and none exist, raises `FormatError`.
  - Supported magic headers: `dex\n035\0`, `037\0`, `038\0`, `039\0`, `040\0`.
  - Validates `len(data) >= 112`, `file_size == len(data)` (u32@32), `header_size == 112` (u32@36), `endian_tag == 0x12345678` (u32@40), non-overlapping table offsets (`>= 112`), ULEB128 string length (`<= 5` bytes), NUL-terminated string `<= 1 MiB`.
  - Classifies `FRAMEWORK = ('Landroid/', 'Lcom/android/', 'Ldalvik/', 'Llibcore/')` after stripping leading `[`.
- **Fast-inspect cache**: Enabled only when `SHIRAZ_FAST_INSPECT=1`. Stores `marshal` payloads at `$XDG_CACHE_HOME/shiraz/inspect/<sha256(resolved_path:int(require_dex))>.marshal` (fallback `~/.cache`) keyed on `st_size` and `st_mtime_ns`, backed by in-process `_MEM_INSPECT_CACHE`.
- **Exact `inspect_apk()` return JSON schema**:

```json
{
  "schema": 1,
  "apk_sha256": "<64-char lowercase hex>",
  "manifest": { "...": "see §3.2" },
  "dex": [
    { "name": "classes.dex", "types": 0, "methods": 0, "classes": 0 }
  ],
  "framework_types": ["Landroid/app/Activity;"],
  "framework_methods": ["Landroid/app/Activity;->onCreate(Landroid/os/Bundle;)V"],
  "framework_fields": ["Landroid/os/Build;->SDK_INT:I"],
  "native_libraries": [
    {
      "name": "lib/x86_64/libfoo.so",
      "abi": "x86_64",
      "machine": 62,
      "bytes": 12345,
      "bits": 64,
      "needed": ["libandroid.so"],
      "undefined_symbols": ["ANativeWindow_lock"],
      "has_dynamic_symbol_table": true,
      "inventory_kind": "section-based imports; symbol resolution and Bionic ABI compatibility unverified"
    }
  ],
  "native_abis": ["x86_64"],
  "host_native_candidate": true,
  "analysis_kind": "conservative DEX identifier inventory; not call-graph reachability",
  "limitations": [
    "Reflection, JNI, dynamic loading and resource XML may introduce additional API requirements.",
    "Native ELF inventory does not resolve imported symbols or Bionic ABI compatibility.",
    "Only an experimental programmatic Activity/View/Canvas startup subset is available. Resources, services, input dispatch, redraw and bundling remain incomplete."
  ],
  "runnable": null,
  "compatibility_verified": false
}
```

### 3.2 Binary XML (AXML), `resources.arsc` & Manifest Bounds

- **AXML parser (`BinaryXml` in [manifest.py](../../src/shiraz/manifest.py))**:
  - Accepts plain XML when `data.lstrip().startswith(b'<')` (rejecting `<!DOCTYPE` / `<!ENTITY`, case-insensitive) or compiled AXML (`kind == 3`, `header == 8`, `total == len(data)`).
  - String pool (`0x0001`): `header >= 28`, `count <= 1_000_000`, `string_start >= header + (count + styles) * 4`, UTF-8 (`flags & 0x100`, strict decoding in manifests, `errors='replace'` in `ResourceTable`) or UTF-16LE (`0x0000`-terminated).
  - Resource ID map (`0x0180`): `size == 8`, 32-bit aligned, `len(resource_ids) <= len(strings)`. When `(ident >> 24) == 1`, attribute namespace is forced to `http://schemas.android.com/apk/res/android` and name resolves via `ANDROID_ATTRIBUTE_NAMES` ([android_attributes.py](../../src/shiraz/android_attributes.py), covering `0x01010000`–`0x0101056D` and `0x01010599`) before falling back to pool name or `@0x<ident>`.
  - Element tree (`0x0102` / `0x0103`): `attr_size >= 20`, `attr_start >= 20`, typed value `size == 8` with `reserved == 0`, max depth `256`, single root, balanced start/end tags. Duplicate attributes fail unless mapped by non-zero resource ID (first-match wins).
- **Manifest bounds (`inspect_manifest`)**:
  - `activities <= 512` (unique qualified names), `activity_aliases <= 256` (no collision with `activities`), `services <= 512` (unique), `receivers <= 256`, `providers <= 256`, `instrumentation <= 256` (unique), `uses-feature <= 256`, `feature-group <= 64` (`<= 256` total grouped features), `configurations <= 256`.
  - Per-component `meta-data <= 128` (key `<= 4096` chars), total across manifest `<= 4096` entries and `<= 4 MiB`.
  - Per-component `intent-filter <= 128`, `action`/`category` `<= 128` entries each (`<= 4096` chars), `data` `<= 4096` elements. Only `android:scheme` and `android:mimeType` are parsed; other `<data>` attributes set `unsupported_data: true`.
  - `foregroundServiceType` length `<= 256`; supports decimal/hex `0..0x7FFFFFFF` or `|`-joined named flags (`none` through `specialUse = 0x40000000`).
- **Resource table (`ResourceTable` & `IconResolver` in [app_icon.py](../../src/shiraz/app_icon.py))**:
  - Limits: `MAX_TABLE = 64 MiB`, `MAX_MANIFEST = 4 MiB`, `MAX_XML = 1 MiB`, `MAX_IMAGE = 8 MiB`, `MAX_DEPTH = 8`, `MAX_VISITS = 4096`.
  - Header `0x0002` (`header >= 12`), package `0x0200` (`header >= 284`, `0 < pkg_id < 256`), type `0x0201` (`header >= 24`, max `4096` configs per `(pkg, type)`, max `65536` entries per chunk). Handles dense 32-bit offsets, `FLAG_OFFSET16` (`0x02`), `FLAG_SPARSE` (`0x01` binary search), and `FLAG_COMPACT` (`0x0008`); skips complex bags (`0x0001`).
  - Icon extraction supports `.png`, `.webp`, `.jpg`, `.jpeg` (magic-checked; `.9.png` excluded) and `<adaptive-icon>` (`<background>`, `<foreground>` via `<bitmap>`, `<inset>`, `<layer-list>`, `<item>`, or ARGB color `0x1C..0x1F`). Rejects `<vector>` icons explicitly. Writes `icon.json` (`schema: 1`, `kind`, `resource`, plus image filenames or `#aarrggbb` colors).
- **Manifest flag normalization ([manifest_flags.py](../../src/shiraz/manifest_flags.py))**:
  - `normalize(apk, manifest)` resolves `@` references on `enabled`, `exported`, and `process` across `activities`, `activity_aliases`, `services`, `receivers`, `providers` (max `4096` pending flags, reference depth `<= 8`, `process` regex `:?[A-Za-z_][A-Za-z0-9_.]*` of length `1..1024`).
  - `select(table, ident, sdk=27, ui_type=1)` accepts only `ResTable_config` SDK version (`config[24:26] <= 27`) and `uiMode & 15 in (0, 1)`; any other non-zero qualifier byte raises `FormatError`. Ambiguous top-ranked `(bool(mode & 15), version)` configurations fail closed. Cached under `SHIRAZ_FAST_INSPECT=1` at `$XDG_CACHE_HOME/shiraz/manifest_flags/<sha256>.marshal`.
- **Framework resource closure ([framework_resources.py](../../src/shiraz/framework_resources.py))**:
  - `ResourceIndex` builds a conservative closure (max `65536` entries) over `res/` XMLs (`<= 16 MiB`, no `<!DOCTYPE`/`<!ENTITY`), merges compatible `declare-styleable` `<attr>` definitions, reserves `public` IDs via `stable_ids()`, verifies compiled outputs via `validate_ids()`, and emits `res/<folder>/shiraz_subset.xml` + `res/values/shiraz_public.xml`.

### 3.3 APK Signing & Signature Verification

| Component | Scheme Support | Cryptographic Verification | Limits & Contract |
| :--- | :--- | :--- | :--- |
| [apk_signer.py](../../src/shiraz/apk_signer.py) (`certificate_digests`) | **v3** (`0xF05368C0`) > **v2** (`0x7109871A`) > **v1** (`META-INF/*.RSA`, `*.DSA`, `*.EC`) | **None** (reads DER cert SHA-256 only; must only be used on pre-trusted APKs) | `MAX_EOCD_SEARCH = 65557`, `MAX_SIGNING_BLOCK = 64 MiB`, `MAX_V1_BLOCK = 1 MiB`, `MAX_SIGNERS = 16`, `MAX_CERTIFICATES = 16`. |
| [apk_verifier.py](../../src/shiraz/apk_verifier.py) (`verify_signatures`) + [VerifyApk.java](../../scripts/java/VerifyApk.java) | Full upstream `apksig` **v1 / v2 / v3 / v4** via `ApkVerifier.Builder(...).build().verify()` | **Full verification** via pinned `.deps/android-sdk/apksig-8.9.3.jar` (`JAR_SHA256 = c070ed1394629d74641aa0906f60b2ffa1ee77e6366a1f93437f59717b1aeb89`, `<= 4 MiB`) | Copies regular-file APK (`<= 1 GiB`) to private temp dir; compiles `VerifyApk.java` (`javac --release 8`, `flock` on `build/apk-verifier/.lock`); runs `java -Xmx256m`; requires `1..16` lowercase 64-hex SHA-256 signer digests. |

> **Signer rotation limit**: `VerifyApk` outputs `result.getSignerCertificates()` (current signers) and `PackageRegistry.enroll()` rejects any upgrade whose sorted JSON signer list differs from the enrolled row (`Signing lineage updates are unsupported`).

### 3.4 ELF Inspection, Native Extraction & Host Architecture

- **`inspect_elf(data)` ([elf.py](../../src/shiraz/elf.py))**: Requires 32-bit or 64-bit little-endian ELF (`\x7fELF`, `EI_CLASS in (1, 2)`, `EI_DATA == 1`, `EI_VERSION == 1`). Iterates `SHT_DYNAMIC` (`6`) for `DT_NEEDED` (`tag == 1`) and `SHT_DYNSYM` (`11`) for undefined (`shndx == 0`) global/weak (`STB_GLOBAL=1`, `STB_WEAK=2`) symbols. Never loads or executes the binary.
- **`extract_native(apk, destination, architecture='x86_64')` ([native_payload.py](../../src/shiraz/native_payload.py))**:
  - Targets: `x86_64` (`lib/x86_64/`, `e_machine == 62`) and `aarch64` (`lib/arm64-v8a/`, `e_machine == 183`).
  - Requires `destination` not exist, ZIP entry count `<= 100000`, selected `.so` count `<= 64`, total extracted bytes `<= 512 MiB`, per-entry `<= MAX_NATIVE_ENTRY` (`256 MiB`), 64-bit LE `ET_DYN` (`e_type == 3`), filename matching `lib[A-Za-z0-9_+.-]+\.so`, no symlinks/encryption, and not in `RESERVED` (`libc.so`, `libdl.so`, `libm.so`, `liblog.so`, `libandroid.so`, `libjnigraphics.so`, `libEGL.so`, `libGLESv2.so`, `libGLESv3.so`, `libstdc++.so`).
- **`architecture.py`**: Maps `x86_64`/`amd64`/`x64` -> `x86_64` and `aarch64`/`arm64` -> `arm64-v8a`. `host_page_size()` queries `SC_PAGESIZE` (falling back to `16384` on `darwin` + `arm64-v8a`, else `4096`); `elf_needs_copy_load(p_align)` flags 4 KiB-aligned segments on 16 KiB hosts.

### 3.5 `PackageRegistry` (`registry.sqlite`) Schema, UIDs, Leases & Lifecycle

Directory layout under `root` (mode `0o700`, non-symlink, `st_mode & 0o077 == 0`):
- `apks/<apk_sha256>.apk` — immutable content-addressed regular APK files (`fsync`ed on publish; retained across `retire()`).
- `leases/<sha256(package)>.lock` — lockfiles (`0o600`, `O_NOFOLLOW`) locked with `fcntl.flock(..., LOCK_SH | LOCK_NB)` by `lease()` and `LOCK_EX | LOCK_NB` by `enroll()` when changing APK digest.
- `registry.sqlite` — SQLite database at `PRAGMA user_version=20` (migrates from `0..20`).

#### SQLite Tables & Triggers (`registry.sqlite`)

| Table | Columns & Keys | Purpose |
| :--- | :--- | :--- |
| `packages` | `package TEXT PRIMARY KEY, uid INTEGER UNIQUE NOT NULL, version INTEGER NOT NULL, sha256 TEXT NOT NULL, signers TEXT NOT NULL, manifest TEXT NOT NULL` | Live enrolled package generations (`version = (major << 32) \| code`). |
| `permissions` | `name TEXT PRIMARY KEY, owner TEXT NOT NULL, protection INTEGER NOT NULL` | Custom non-`android.*` permission grants (`protection`: `0` normal, `2` signature). |
| `retired_uids` | `uid INTEGER PRIMARY KEY` | Permanently reserved UIDs of retired packages (never reused). |
| `authenticator_owners` | `type TEXT PRIMARY KEY, package TEXT NOT NULL, uid INTEGER NOT NULL, signers TEXT NOT NULL` | Reconciled `AccountAuthenticator` owner per account type. |
| `sync_adapter_owners` | `authority TEXT NOT NULL, account_type TEXT NOT NULL, package TEXT NOT NULL, uid INTEGER NOT NULL, signers TEXT NOT NULL, PRIMARY KEY(authority, account_type)` | Reconciled `SyncAdapter` owner per `(authority, account_type)`. |
| `accounts` | `owner_uid INTEGER NOT NULL, type TEXT NOT NULL, name TEXT NOT NULL, password TEXT, userdata TEXT NOT NULL, tokens TEXT NOT NULL, PRIMARY KEY(owner_uid, type, name)` | Host-owned account credentials & auth tokens (max `1024`/owner). |
| `account_token_revisions` | `owner_uid INTEGER NOT NULL, type TEXT NOT NULL, apk_sha256 TEXT NOT NULL, revision TEXT NOT NULL, PRIMARY KEY(owner_uid, type)` | Invalidates cached tokens when owner APK generation rotates. |
| `custom_account_tokens` | `owner_uid INTEGER NOT NULL, type TEXT NOT NULL, name TEXT NOT NULL, caller_uid INTEGER NOT NULL, caller_sha256 TEXT NOT NULL, key TEXT NOT NULL, owner_sha256 TEXT NOT NULL, token TEXT NOT NULL, expires_ms INTEGER NOT NULL, PRIMARY KEY(owner_uid, type, name, caller_uid, caller_sha256, key)` | Caller/generation-scoped cached custom auth tokens (global max `256`). |
| `account_change_revisions` | `signers TEXT PRIMARY KEY, revision TEXT NOT NULL` | Monotonic random token bumped on account `add`/`remove`. |
| `persisted_jobs` | `owner_uid INTEGER NOT NULL, job_id INTEGER NOT NULL, apk_sha256 TEXT NOT NULL, revision TEXT NOT NULL, scheduled_at_ms INTEGER NOT NULL, definition TEXT NOT NULL, next_run_at_ms INTEGER, attempts INTEGER NOT NULL DEFAULT 0, next_run_elapsed_ms INTEGER, deadline_elapsed_ms INTEGER, PRIMARY KEY(owner_uid, job_id)` | Durable & boot-scoped job definitions (`<= 100`/pkg, `<= 4096` global). |
| `persisted_job_claims` | `owner_uid INTEGER NOT NULL, job_id INTEGER NOT NULL, apk_sha256 TEXT NOT NULL, revision TEXT NOT NULL, token TEXT NOT NULL, PRIMARY KEY(owner_uid, job_id)` | Active job-worker reservations. |
| `job_recovery` | `token TEXT PRIMARY KEY, device INTEGER NOT NULL, inode INTEGER NOT NULL` | Worker process identity for crash recovery. |
| `job_boot_state` | `singleton INTEGER PRIMARY KEY CHECK(singleton=1), identity TEXT NOT NULL` | Recorded host kernel boot UUID (`boot_identity`). |
| `job_work_drains` | `token TEXT PRIMARY KEY` | Job work dequeue drain markers. |
| `job_work_items` | `work_id INTEGER PRIMARY KEY AUTOINCREMENT, owner_uid INTEGER NOT NULL, job_id INTEGER NOT NULL, payload BLOB NOT NULL, deliveries INTEGER NOT NULL DEFAULT 0, delivery_token TEXT` | Queued Intent work (`<= 32768` B, `<= 128`/job, `<= 1024`/pkg, `<= 4096` global); indexed by `job_work_owner(owner_uid, job_id, work_id)`. |
| `pending_intent_tokens` | `token TEXT PRIMARY KEY, owner_uid INTEGER NOT NULL, owner_sha256 TEXT NOT NULL, package TEXT NOT NULL, kind INTEGER NOT NULL, request_code INTEGER NOT NULL, flags INTEGER NOT NULL, filter_hash TEXT NOT NULL, payload BLOB NOT NULL, UNIQUE(owner_uid, kind, request_code, flags, filter_hash)` | Capability tokens for `PendingIntent` (`<= 256`/pkg, `<= 2048` global, payload `<= 32768` B). |
| `pending_sync_requests` | `request_id TEXT PRIMARY KEY, caller_uid INTEGER NOT NULL, payload TEXT NOT NULL` | Content-addressed durable sync queue (`<= 128`/caller, `<= 1024` global). |
| `sync_request_claims` | `request_id TEXT PRIMARY KEY, token TEXT NOT NULL, service TEXT NOT NULL, account TEXT NOT NULL, parallel INTEGER NOT NULL, rerun INTEGER NOT NULL` | Active sync-worker reservations (global max `32`). |
| `sync_request_schedule` | `request_id TEXT PRIMARY KEY, attempts INTEGER NOT NULL, not_before_ms INTEGER NOT NULL, suspended INTEGER NOT NULL` | Exponential backoff (`30s * 2^(attempts-1)`, max `86400s`) & failure suspension. |

**Triggers in `job_work.py`** (`job_work_replace`, `job_work_delete`, `job_work_generation`, `job_work_release`, `job_work_drain_release`): automatically purge `job_work_items` on job replacement, deletion, or `apk_sha256` change, and clear `delivery_token` / `job_work_drains` when a claim row is deleted.

#### Enrollment, UID Allocation, Retire / Quiesce / Resume Invariants

1. **UID Allocation (`10000`–`19999`)**: New packages receive `COALESCE(MAX(uid), 9999) + 1` across `packages UNION ALL retired_uids`. Values `> 19999` raise `FormatError('Package UID capacity exceeded')`. Updates to an existing live package preserve its `uid`.
2. **Enrollment Preconditions**: Optional `expected_package`, `expected_sha256`, and `expected_current` (`'absent'` or 64-hex SHA-256) are checked atomically inside `BEGIN IMMEDIATE`. Upgrades require identical sorted `signers`, `code >= old['version']`, and `code > old['version']` if `digest != old['sha256']`.
3. **`launch_apk(package, expected_sha256)`**: Verifies `packages` row, `lstat` regular file under `apks/`, and SHA-256 digest (bypassing re-hash only when `SHIRAZ_FAST_INSPECT=1` matches `(resolved_path, expected_sha256, st_dev, st_ino, st_size, st_mtime_ns, st_ctime_ns)` in `$XDG_CACHE_HOME/shiraz/verified/<sha256>.json` or `_VERIFIED_APK_CACHE`).
4. **Retire / Quiesce / Resume States**:
   - **Quiesce** (`ServiceBroker.quiesce_package` / `host_control` op `quiesce`): Verifies live `(package, expected_uid, expected_sha256)` without touching `registry.sqlite`; adds `package` to `broker.quiesced`, clears pending service restarts, closes `pending_intent_dispatch`, and shuts down active broker sessions and workers (`_drain_package(..., retire=False)`). Denies new `open_session`, `start_job`, and `_resolve` calls while preserving UID and enrollment. Raises `QuiescenceCleanupError` if any worker fails to stop.
   - **Resume** (`ServiceBroker.resume_package` / `host_control` op `resume`): Verifies package `(uid, sha256)` is unchanged and `pending_retirements` has no entry for `package`, then removes `package` from `broker.quiesced`.
   - **Retire** (`PackageRegistry.retire` + `ServiceBroker.retire_package` / `host_control` op `retire`): Inside `BEGIN IMMEDIATE`, inserts `uid` into `retired_uids` and deletes rows from `permissions`, `packages`, and `persisted_jobs` (cascading `job_work_items`), then reconciles `authenticator_owners` and `sync_adapter_owners`. `ServiceBroker` drains active sessions/workers (`_drain_package(..., retire=True)`), raising `RetirementCleanupError` if worker cleanup fails. Immutable `apks/<sha256>.apk` files and app data directories are retained.

### 3.6 `application.properties` & Installer Metadata Keys

`properties_text(values)` ([runtime.py](../../src/shiraz/runtime.py)) formats sorted keys using Java `Properties.load(Reader)` escaping (`\`, `\n`, `\r`, `\t`, `\f`, ` `, `=`, `:`, `#`, `!`, and `\uXXXX` for codepoints `< 32`), omitting `None` values.

- **Core `application_metadata(manifest, apk, data)` keys** (written to `application.properties` inside launch workdirs and temporary AppImages):
  - Identity & SDK: `package`, `applicationClass`, `versionName`, `versionCode`, `versionCodeMajor`, `sharedUserId`, `sharedUserLabel`, `baseRevisionCode`, `installLocation`, `minSdk`, `targetSdk`, `theme`, `labelRes`, `versionNameRes`, `icon`, `logo`, `banner`, `sourceDir`, `dataDir`, `label`, `enabled`, `debuggable`, `hasCode`, `usesCleartextTraffic`, `networkSecurityConfig`.
  - Nested `applicationInfo.*`: `backupAgent`, `manageSpaceActivity`, `appComponentFactory`, `permission`, `processName`, `taskAffinity`, `descriptionRes`, `uiOptions`, `category`, `requiresSmallestWidthDp`, `compatibleWidthLimitDp`, `largestWidthLimitDp`, `targetSandboxVersion`, `compileSdkVersion`, `compileSdkVersionCodename`.
  - Collections & per-component arrays (each bounded by manifest limits):
    - `application.metadata.count` + `.{i}.{name,name_resource,kind,value}`
    - `permission.count` + `permission.{i}`
    - `definedPermission.count` + `definedPermission.{i}.{name,protection}`
    - `ownSignaturePermission.count` + `ownSignaturePermission.{i}`
    - `launcher.count` + `launcher.{i}.{target,name}`
    - `alias.count` + `alias.{i}.{name,target,enabled,exported,permission}` + `alias.{i}.filter.*`
    - `activity.count` + `activity.{i}.{name,theme,config_changes,screen_orientation,launch_mode,enabled,enabledRes,exported,exportedRes,directBootAware,process,permission,parentActivityName,label,labelRes}` + `activity.{i}.filter.*` + `activity.{i}.metadata.*`
    - `receiver.count` + `receiver.{i}.{name,enabled,enabledRes,exported,exportedRes,permission,directBootAware,process}` + `receiver.{i}.filter.*` + `receiver.{i}.metadata.*`
    - `feature.count` + `feature.{i}.{name,version,reqGlEsVersion,flags}`
    - `configuration.count` + `configuration.{i}.{reqTouchScreen,reqKeyboardType,reqNavigation,reqInputFeatures,reqGlEsVersion}`
    - `featureGroup.count` + `featureGroup.{g}.count` + `featureGroup.{g}.{i}.*`
    - `instrumentation.count` + `instrumentation.{i}.{name,targetPackage,targetProcesses,handleProfiling,functionalTest,label,labelRes,iconRes,logoRes,bannerRes}` + `instrumentation.{i}.metadata.*`
    - `service.count` + `service.{i}.{name,enabled,enabledRes,exportedRes,process,isolated,exported,permission,directBootAware,foregroundServiceType,stopWithTask,externalService,singleUser,useAppZygote,allowSharedIsolatedProcess}` + `service.{i}.filter.*` + `service.{i}.metadata.*`
    - `provider.count` + `provider.{i}.{name,authorities,enabled,exported,grantUriPermissions,multiprocess,initOrder,process,readPermission,writePermission}` + `provider.{i}.filter.*` + `provider.{i}.metadata.*`
  - Filter serialization (`emit_filters`): `<base>filter.count`, `<base>filter.{n}.{priority,unsupported}`, and `<base>filter.{n}.{action,category,scheme,mime}.{count,0..}`.
- **Runtime launch additions (`runtime.py`)**: `nativeLibraryDir`, `runtime.library.apacheHttpLegacy`, `firstInstallTime`, `lastUpdateTime` (persisted via `.package-install.json`).
- **`registry_metadata()` (`cli.py metadata` / `package.properties`)**: Adds `launchActivity`, `launchComponent`, `installer`, `sha256`, resolved `label` (when available), and `metadataVersion=2`. `PackageRegistry.package_metadata()` adds `uid` and `sha256` (capped at `4096` keys / `60000` JSON bytes for broker frames, or `65536` keys / `8 MiB` when `stream=True`).
- **`installed.py` AppImage backend**: Writes `usr/share/shiraz/application.properties` (without `sourceDir`/`dataDir`), `launch.properties` (`package`, `application`, `activity`, `sha256`, `version`, `aot`, `native`), `bundle.json`, and outer `package.properties` (adding `firstInstallTime`, `lastUpdateTime`, `installer`, `launchActivity`, `appImage`), auditing to `$XDG_STATE_HOME/shiraz/install-history.jsonl`.

### 3.7 F-Droid Client & Verification Rules ([fdroid.py](../../src/shiraz/fdroid.py))

- **Pinned repository & limits**: `REPO = 'https://f-droid.org/repo'`, pinned DER SHA-256 `REPO_FINGERPRINT = '43238d512c1e5eb2d6569f4a3afbf5523418b82e0a3ed1552770abb9a9c9ccab'`, `API_LEVEL = 27`, `HOST_ABI = 'arm64-v8a'`, `USER_AGENT = 'Shiraz-FDroid/1'`. Bounds: `MAX_INDEX_JAR = 64 MiB`, `MAX_INDEX_JSON = 256 MiB`, `MAX_SIGNATURE_FILE = 64 KiB`, `MAX_APK = 512 MiB`, `MAX_RELEASES = 16`. All HTTP downloads require `https://` (`<= 2048` chars for `sourceCode`).
- **Index verification chain (`verify_index_jar`)**:
  1. Opens ZIP (`<= 16` unique entries); requires `index-v1.json`, `META-INF/MANIFEST.MF`, one `META-INF/<base>.SF`, and matching `META-INF/<base>.RSA` (`<= 64 KiB` each for metadata).
  2. `verify_pkcs7()` parses DER PKCS#7 `SignedData` (`1.2.840.113549.1.7.2`), enforces exactly one certificate set & one signer, verifies `sha256(cert.raw) == REPO_FINGERPRINT`, extracts RSA public key (`1.2.840.113549.1.1.1`, `n.bit_length() >= 2048`, `e > 1`), and verifies RSA PKCS#1 v1.5 signature over `.SF` (directly or via `messageDigest` signed attribute re-encoded as `SET 0x31`) using SHA-256 (`2.16.840.1.101.3.4.2.1`) or SHA-1 (`1.3.14.3.2.26`).
  3. Checks `<Label>-Digest-Manifest` in `.SF` (preferring `SHA-256` over `SHA1`) against `META-INF/MANIFEST.MF`, and `<Label>-Digest` for `index-v1.json` in `MANIFEST.MF` against the bounded `index-v1.json` (`<= 256 MiB`).
- **Catalog selection & APK fetch**: `choose_package()` filters to `versionCode <= suggestedVersionCode` (if any exist), then picks the highest `versionCode` matching `HOST_ABI` (`arm64-v8a` when `nativecode` non-empty), `minSdkVersion <= 27`, and `hashType == 'sha256'` with 64-hex hash. `fetch()` enforces `compatible == True`, `apkName` without `/`, exact `Content-Length`/byte-count equality, and `sha256 == entry['sha256']` before `os.replace()`.

---

## 4. Platform Behavior & Known Limits

| Subsystem | Linux | macOS (Darwin) | Windows |
| :--- | :--- | :--- | :--- |
| **`PackageRegistry`, `installed.py`, `apk_verifier.py` locking** | Full support (`fcntl.flock`, `O_NOFOLLOW`, `0o700` mode check `st_mode & 0o077`). | Same POSIX `fcntl.flock` & `O_NOFOLLOW` behavior. | **Unsupported / fails at import or runtime**: `fcntl` is unavailable in Python on Windows (`package_registry.py`, `apk_verifier.py`, `installed.py`); `apk_verifier.py` also uses `:` as Java classpath separator. |
| **`architecture.py` ABI & page alignment** | `x86_64` / `aarch64`; `SC_PAGESIZE` (4 KiB or 16 KiB kernels). | `arm64` -> `arm64-v8a`, `16384` B page size (`elf_needs_copy_load` triggers copy-load for 4 KiB-aligned `.so`). | `AMD64`/`x64` -> `x86_64`, `ARM64` -> `arm64-v8a`, `4096` B page size; `native_payload.py` still extracts ELF `ET_DYN` only. |
| **`platform_paths.py` vs registry/cache paths** | `$XDG_DATA_HOME`, `$XDG_CACHE_HOME`, `$XDG_STATE_HOME` (+ `SHIRAZ_HOST_*` in `installed.py`). | `platform_paths.py` maps to `~/Library/...`; however `apk.py`, `manifest_flags.py`, `package_registry.py`, and `installed.py` read `XDG_*` directly (`~/.cache`, `~/.local/...`). | `platform_paths.py` maps to `%LOCALAPPDATA%`/`%APPDATA%`; registry/fast-inspect caches hardcode `~/.cache` unless `XDG_CACHE_HOME` is set. |
| **`installed.py` AppImage backend** | Temporary Linux-only AppImage builder (`appimagetool`, `AppRun`, `.desktop`). | Not applicable (`darwin_app.py` / `desktop_install.py` handle `.app` bundles). | Not applicable (`desktop_install.py` handles Start Menu launchers). |

**Honest implementation limits**:
- `inspect_apk()` performs conservative identifier inventory only (`runnable: null`, `compatibility_verified: false`); reflection, dynamic classloading, JNI `RegisterNatives`, and Bionic symbol compatibility are not verified.
- `apk_signer.py` does not verify cryptographic signatures; `apk_verifier.py` requires an external JDK (`javac`/`java`) and downloaded `.deps/android-sdk/apksig-8.9.3.jar`, and `PackageRegistry` does not support signing certificate rotation (`v3` lineage).
- `app_icon.py` does not render `<vector>` drawables (raises `FormatError`) and skips `.9.png` nine-patch files.
- `manifest_flags.py` rejects any `ResTable_config` qualifier other than `sdk <= 27` and `uiMode` normal (`0`/`1`).
- `fdroid.py` pins `HOST_ABI = 'arm64-v8a'` (even on `x86_64` hosts) and `index-v1.jar` only (`index-v2` is not implemented).
- `PackageRegistry` logical UIDs (`10000`–`19999`) do not provide host OS uid isolation; `installed.py` supports new installations only (no updates).

---

## 5. Refactoring & Rust Migration Notes

### Coupling & Pain Points

- **`PackageRegistry` god-object (`1522` lines)**: [package_registry.py](../../src/shiraz/package_registry.py) couples SQLite schema migration, file-system object storage, `fcntl` leases, APK verification orchestration, component policy (`Activity`/`Service`/`Receiver`/`Provider`), account/token state, sync routing, and job delegation into one class, importing `runtime.py` lazily for `application_metadata`.
- **Cross-module XML/ARSC state**: `BinaryXml` keys `typed_values` and `references` by `id(element)` (forcing `IconResolver` to pin parsed `ET.Element` roots in `self.documents` to avoid address reuse) and mixes parsing with policy bounds.
- **Duplicate `package_native.py` shim & Windows `fcntl` coupling**: [package_native.py](../../scripts/package_native.py) re-exports [native_payload.py](../../src/shiraz/native_payload.py); `installed.py` imports `package_native` from `scripts/` rather than `shiraz.native_payload`. Unconditional `import fcntl` blocks Windows unit execution of `PackageRegistry` and `apk_verifier`.
- **External JVM dependency for verification**: `apk_verifier.py` spawns `javac`/`java` against `apksig-8.9.3.jar` instead of an in-process verifier, adding process startup and JDK toolchain coupling.

### Pure Logic vs. OS-Adapter Split & Ideal Rust Crate Boundaries

| Proposed Rust Crate | Pure-Logic / Deterministic Core | OS-Adapter / Side-Effect Boundary |
| :--- | :--- | :--- |
| `shiraz-apk-inspect` | ZIP entry validation, `Dex` header/table parser, `BinaryXml` AXML + `ANDROID_ATTRIBUTE_NAMES`, `inspect_manifest()`, `ResourceTable`, `IconResolver`, `manifest_flags::normalize()`, `inspect_elf()`, `application_metadata` emitter | File streaming/hashing, `SHIRAZ_FAST_INSPECT` disk cache, `extract_native()` filesystem writes, icon PNG/WebP output |
| `shiraz-apk-verify` | ZIP EOCD/Signing Block parser, v1 PKCS#7 / v2 / v3 signature verification + RSA/ECDSA/SHA-256 verification (eliminating JVM `apksig` subprocess) | Frozen regular-file snapshot (`O_RDONLY`, `S_ISREG`), temporary verification workspace |
| `shiraz-registry` | SQLite schema (`user_version=20`) migrations, UID allocator (`10000`–`19999`), enrollment state machine, component/permission/account/sync/job authorization logic | Cross-platform advisory file locks (`flock` on Unix, `LockFileEx` on Windows), atomic `apks/<sha256>.apk` `fsync`/`rename`, OS directory mode enforcement |
| `shiraz-fdroid` | DER/OID/PKCS#7 RSA verifier, `.SF`/`MANIFEST.MF` digest checker, `index-v1.json` catalog builder & ABI/SDK selector | Bounded HTTPS client (`rustls`), atomic `catalog.json` and APK temp-file replacement |

### Existing Test Suites as Parity Oracles

| Test Suite | Coverage & Parity Contract |
| :--- | :--- |
| [test_apk.py](../../tests/test_apk.py) | `Dex` bounds/versions (`035`–`040`), ZIP traversal, `MAX_ENTRY`/`MAX_NATIVE_ENTRY`/`MAX_ASSET_ENTRY`/`MAX_TOTAL`, ABI-ELF header parity |
| [test_manifest.py](../../tests/test_manifest.py) | Plain/AXML parsing, UTF-8/UTF-16 pools, component/metadata/filter caps, `foregroundServiceType`, signed priorities |
| [test_manifest_flags.py](../../tests/test_manifest_flags.py) | `sdk=27`/`ui_type=1` selection, qualifier rejection, cycle detection, `process` regex, `SHIRAZ_FAST_INSPECT` invalidation |
| [test_app_icon.py](../../tests/test_app_icon.py) | `ResourceTable` sparse/offset16/compact lookups, adaptive-icon layers, vector rejection, locale-default label resolution, fan-out budget |
| [test_framework_resources.py](../../tests/test_framework_resources.py) | `ResourceIndex` closure, `attr` merge/conflict detection, `public` ID collision checks, tar archive traversal guards |
| [test_apk_signer.py](../../tests/test_apk_signer.py) | v3 > v2 > v1 preference, truncated signing block rejection, `fdroid.releases()` filtering |
| [test_apk_verifier.py](../../tests/test_apk_verifier.py) | End-to-end `apksig` verification, tamper rejection, `ServiceBroker` quiesce/resume/retire & persisted job/authenticator integration (requires `apksig` + fixture APKs) |
| [test_elf.py](../../tests/test_elf.py) & [test_package_native.py](../../tests/test_package_native.py) | 32/64-bit `DT_NEEDED`/`undefined_symbols`, `ET_DYN` validation, `RESERVED` rejections, symlink/size caps |
| [test_package_registry.py](../../tests/test_package_registry.py) | SQLite schema v1->v20 migrations, UID `10000..19999`, `retire()`, cross-process `flock` leases, `launch_apk` cache/tamper, permissions, authenticators, sync owners, receivers, launchers |
| [test_fdroid.py](../../tests/test_fdroid.py) | Offline RSA-2048 PKCS#7 `.SF`/`MANIFEST.MF` verification, catalog HTML stripping, compatibility reasons, SHA-256 `fetch()` |
| [test_installed.py](../../tests/test_installed.py) & [test_installed_remove.py](../../tests/test_installed_remove.py) | XDG root resolution, atomic AppImage publish/rollback, `install-history.jsonl`, uninstall data preservation |
| [test_wasm_manifest_parity.py](../../tests/test_wasm_manifest_parity.py) | Cross-language parity oracle between Python `ANDROID_ATTRIBUTE_NAMES` / `application_metadata` and Go WASM (`go-wasm/android_attributes.go`, `shirazInspectApk`) |
