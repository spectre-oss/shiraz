# ServiceBroker, Background IPC, JobScheduler, SyncAdapter, AccountManager & PendingIntent Specification

**Repository version:** `0.363.2`  
**Status:** Production host-control subsystem for Linux and macOS (experimental/incomplete on Windows); non-isolated host process boundary (`uid` `10000–19999` is logical, not OS UID separation).

This document specifies the multi-process `ServiceBroker` control plane, its `SCM_RIGHTS`-capable Unix-domain socket wire protocol (`1ZHS`), dedicated worker process lifecycles (`ServiceProcess`, `ReceiverProcess`, `LiveReceiverDelivery`, `JobProcess`), `JobScheduler` / `JobWorkItem` persistence and recovery, `SyncAdapter` orchestration, `AccountManager` / `AccountWatch` transactions, `PendingIntent` capability storage/dispatch, and foreground admission serialization.

---

## 1. Scope & Architecture

`ServiceBroker` ([service_broker.py](../../src/shiraz/service_broker.py)) is the single in-process Python coordinator for cross-package resolution, background worker spawning, capability tokens, and scheduler loops. Rather than listening on a public filesystem socket, trusted host code (`HostSession`, `ServiceProcess`, `JobScheduler`, `SyncScheduler`) allocates private `AF_UNIX` `socketpair()` descriptors via `open_session(...)`, passing only the client descriptor into a child process via `SHIRAZ_BROKER_FD` (app/activity sessions) or explicit `argv` descriptor numbers (dedicated service/receiver/job workers). Every request on a session socket inherits the broker-pinned `Identity(package, uid, sha256, worker, process_name)`; no wire message can supply or spoof a caller UID.

```mermaid
flowchart LR
    subgraph Host["Trusted Host Process (Python)"]
        PR["PackageRegistry (SQLite schema v20)"]
        SB["ServiceBroker (sessions, targets, leases, quiesce)"]
        JS["JobScheduler (1s tick, recovery, LockCollector)"]
        SS["SyncScheduler (1s tick, single-turn dispatch)"]
        FA["foreground_admission.reserve"]
        PID["PendingIntentDispatch"]
        AW["AccountWatch threads"]
        SB --- PR
        JS --> SB
        SS --> SB
        FA --> SB
        SB --- PID
        SB --- AW
    end

    subgraph App["App / Activity Process (ART + JNI)"]
        RB["RuntimeBroker / ServiceBrokerClient (SHIRAZ_BROKER_FD)"]
        RH["ReceiverHost (inbound channel)"]
        HPI["HostPendingIntents (callback channel)"]
        HAL["HostAccountListeners (watch channel)"]
        HAS["HostAccountSessions"]
    end

    subgraph Workers["Dedicated Worker Subprocesses"]
        SW["service_worker -> ServiceRunner (shared) + SharedServiceHost"]
        RW["receiver_worker -> ReceiverRunner (one-shot, 30s)"]
        JW["job_worker -> JobRunner + JobControl + AdmittedJob"]
    end

    RB <-->|"1ZHS JSON + SCM_RIGHTS"| SB
    SW <-->|"endpoint socketpair + session fd"| SB
    RW <-->|"endpoint socketpair + session fd"| SB
    JW <-->|"endpoint socketpair + session fd + lifetime_fd"| SB
    PID <-->|"callback socketpair"| HPI
    SB <-->|"receiver_host socketpair"| RH
    AW -->|"revision socketpair"| HAL
```

### Trust & Boundary Model
- **Authenticated Channel Identity:** `open_session(package, apk_sha256, ...)` checks `registry.identity(package)['sha256'] == apk_sha256`, rejects quiesced packages and packages with `pending_retirements`, enforces uniqueness per `(package, apk_sha256, process_name)` in `live_processes`, and binds `Identity` to the server thread (`_serve`).
- **Logical UIDs:** Enrolled packages receive sequential UIDs in `10000..19999` (`retired_uids` prevents reuse). `ServiceBroker` explicitly states that logical UIDs do **not** provide host OS isolation; OS sandboxing is handled separately by the launcher/sandbox layer.
- **No Public Socket Listener:** All control, callback, and result channels are `socketpair()` pairs created by the host (or `NativeIpc.pair()` within ART) and transferred via `pass_fds` or `SCM_RIGHTS`.

---

## 2. File & Module Inventory

### Python Host Modules (`src/shiraz/`)

| Module | Role | Key Entrypoints / Symbols |
|---|---|---|
| [broker_wire.py](../../src/shiraz/broker_wire.py) | `1ZHS` packet framing over `recvmsg`/`sendmsg` with `SCM_RIGHTS` | `MAGIC`, `HEADER`, `MAX_FRAME`, `read_packet`, `read_payload`, `write_packet`, `write_payload` |
| [service_broker.py](../../src/shiraz/service_broker.py) | Core multi-session broker, admission, restart, quiesce/retire | `ServiceBroker`, `Identity`, `open_session`, `start_job_scheduler`, `start_sync_scheduler`, `quiesce_package`, `retire_package`, `resume_package` |
| [service_process.py](../../src/shiraz/service_process.py) | Host-spawned worker process group & control channel | `ServiceProcess`, `open_endpoint`, `open_start_endpoint`, `open_authenticator_endpoint`, `open_add_account_endpoint`, `restart_sticky`, `restart_redelivery`, `dispatch_sync`, `close` |
| [service_worker.py](../../src/shiraz/service_worker.py) | Dedicated shared-service worker entry | `main()` -> `runtime.run_service(..., shared=True)` |
| [service_descriptors.py](../../src/shiraz/service_descriptors.py) | Bounded APK XML metadata/resource resolver for service descriptors | `inspect_service_descriptors` |
| [service_filter.py](../../src/shiraz/service_filter.py) | `IntentFilter` data/category/MIME/scheme matching subset | `validate_query`, `matches` |
| [service_start_state.py](../../src/shiraz/service_start_state.py) | Process-local `START_REDELIVER_INTENT` snapshot retention | `ServiceStartState`, `retain`, `finish`, `clear`, `restart_frame` |
| [live_receiver.py](../../src/shiraz/live_receiver.py) | Broadcast relay into an existing `ReceiverHost` session | `LiveReceiverDelivery`, `open_endpoint`, `finish`, `close` |
| [dynamic_receivers.py](../../src/shiraz/dynamic_receivers.py) | Validation/accounting for session-owned dynamic receivers | `validate_registration` |
| [receiver_process.py](../../src/shiraz/receiver_process.py) | One-shot 30s manifest receiver worker (`ServiceProcess` subclass) | `ReceiverProcess`, `authorize`, `open_endpoint` |
| [receiver_worker.py](../../src/shiraz/receiver_worker.py) | Dedicated manifest receiver worker entry | `main()` -> `runtime.run_receiver(...)` |
| [account_store.py](../../src/shiraz/account_store.py) | Transactional account, password, userdata, and token operations | `validate`, `token_revision`, `invalidate_revision`, `operate`, `custom_token_operation` |
| [account_watch.py](../../src/shiraz/account_watch.py) | Per-session background account revision push thread | `AccountWatch` (`LIMIT = 32`) |
| [authenticators.py](../../src/shiraz/authenticators.py) | `android.accounts.AccountAuthenticator` XML descriptor decoder | `inspect_authenticators` |
| [pending_intent_store.py](../../src/shiraz/pending_intent_store.py) | SQLite-backed `PendingIntent` token & snapshot store | `PendingIntentStore`, `CanceledTokenError`, `obtain`, `inspect`, `cancel`, `claim_send` |
| [pending_intent_dispatch.py](../../src/shiraz/pending_intent_dispatch.py) | Creator callback host registry, live refs, and serialized delivery | `PendingIntentDispatch`, `LIVE_PREFIX`, `register`, `obtain_live`, `references`, `send` |
| [pending_intent_wire.py](../../src/shiraz/pending_intent_wire.py) | Base64 blob validation and `obtain`/`inspect`/`cancel` dispatch | `blob`, `handle` |
| [job_definition.py](../../src/shiraz/job_definition.py) | Strict versioned `JobInfo` / `PersistableBundle` JSON validator | `validate`, `MAX_BYTES`, `LONG_MAX`, `FIELDS` |
| [job_store.py](../../src/shiraz/job_store.py) | SQLite job persistence, boot reconciliation, atomic claims, backoff | `migrate`, `reconcile_boot`, `put`, `due`, `claim`, `complete_claim`, `reconcile` |
| [job_work.py](../../src/shiraz/job_work.py) | `JobWorkItem` queue, draining seal, and SQLite cleanup triggers | `migrate`, `append`, `enqueue`, `seal_drained`, `dequeue`, `complete` |
| [job_work_wire.py](../../src/shiraz/job_work_wire.py) | Host-side handler for `work_dequeue` / `work_complete` | `handle`, `OPERATIONS` |
| [job_requests.py](../../src/shiraz/job_requests.py) | Broker handler for guest job mutations and obsolete-worker teardown | `handle`, `OPERATIONS` |
| [job_clock.py](../../src/shiraz/job_clock.py) | Kernel elapsed clock (`CLOCK_BOOTTIME` / `CLOCK_MONOTONIC`) & boot pairing | `elapsed_ms`, `Sample`, `sample` |
| [job_constraints.py](../../src/shiraz/job_constraints.py) | `requires_storage_not_low` (`statvfs`) & first-attempt override deadline | `observe_storage`, `deadline_expired`, `satisfied` |
| [job_lifetime.py](../../src/shiraz/job_lifetime.py) | Inherited `flock()` lock files in `<registry>/job-lifetimes/` | `JobLifetime`, `create`, `probe`, `unlink_owned` |
| [job_recovery.py](../../src/shiraz/job_recovery.py) | Abandoned claim recovery and incremental `LockCollector` | `register`, `candidates`, `recover`, `retire`, `LockCollector` |
| [job_process.py](../../src/shiraz/job_process.py) | One-job worker process with stop/work loop and session drain | `JobProcess`, `stop_for_constraints`, `stop_for_foreground`, `wait` |
| [job_worker.py](../../src/shiraz/job_worker.py) | Dedicated job worker entry with `watch_parent` | `main()` -> `watch_parent(...)` -> `runtime.run_job(...)` |
| [job_dispatch.py](../../src/shiraz/job_dispatch.py) | Atomic due-job claim, lifetime lock registration, and `JobDispatch` | `JobDispatch`, `JobLaunchError`, `start` |
| [job_scheduler.py](../../src/shiraz/job_scheduler.py) | 1s polling loop: reconcile running, recover abandoned, dispatch due | `JobScheduler`, `reconcile_running`, `recover_abandoned`, `tick` |
| [job_host.py](../../src/shiraz/job_host.py) | Standalone foreground job host (`serve-jobs`) with lockfile | `ownership`, `serve` |
| [job_supervisor.py](../../src/shiraz/job_supervisor.py) | Restart supervisor (`supervise-jobs`) with exponential backoff | `restart_delay`, `supervise` |
| [job_service_unit.py](../../src/shiraz/job_service_unit.py) | Linux `systemd --user` unit generator (`job-service-unit`) | `render` |
| [job_network.py](../../src/shiraz/job_network.py) | Passive route/link observer (unused by admission; `/proc/net` + `/sys`) | `NetworkObservation`, `read_linux`, `observe_network` |
| [job_network_darwin.py](../../src/shiraz/job_network_darwin.py) | macOS `NWPathMonitor` ctypes bridge to `libshiraz-job-network.dylib` | `library`, `observe` |
| [sync_adapters.py](../../src/shiraz/sync_adapters.py) | `android.content.SyncAdapter` XML descriptor decoder | `inspect_sync_adapters` |
| [sync_owners.py](../../src/shiraz/sync_owners.py) | Deterministic single-owner selection per `(authority, account_type)` | `candidates`, `reconcile`, `selected` |
| [sync_requests.py](../../src/shiraz/sync_requests.py) | Typed sync request validation, queueing, claims, and backoff schedule | `validate`, `enqueue`, `pending`, `claim`, `finish` |
| [sync_dispatch_wire.py](../../src/shiraz/sync_dispatch_wire.py) | Binary wire encoder (`op=3`) for host-to-worker sync dispatch | `encode` |
| [sync_dispatch.py](../../src/shiraz/sync_dispatch.py) | Claim-pinned sync worker execution and outcome classification | `SyncDispatchError`, `outcome`, `run` |
| [sync_scheduler.py](../../src/shiraz/sync_scheduler.py) | 1s polling consumer dispatching one pending sync per tick | `SyncScheduler`, `tick` |
| [foreground_admission.py](../../src/shiraz/foreground_admission.py) | Cooperatively stops conflicting jobs before foreground launch | `reserve` |
| [boot_identity.py](../../src/shiraz/boot_identity.py) | Kernel boot UUID (`boot_id` / `kern.bootsessionuuid`) | `current` |
| [worker_lifetime.py](../../src/shiraz/worker_lifetime.py) | Job worker parent-PID watchdog (`SIGKILL`s process group on reparent) | `watch_parent` |

### Related Java & Native Counterparts (`java/shiraz/runtime/`, `native/`)

- **Broker & Transport:** [ServiceBrokerClient.java](../../java/shiraz/runtime/ServiceBrokerClient.java), [RuntimeBroker.java](../../java/shiraz/runtime/RuntimeBroker.java), [DedicatedProcess.java](../../java/shiraz/runtime/DedicatedProcess.java), [ipc_channel.cpp](../../native/ipc_channel.cpp), [ipc_jni.cpp](../../native/ipc_jni.cpp), [ipc_spawn.cpp](../../native/ipc_spawn.cpp), [win32/ipc_channel.cpp](../../native/win32/ipc_channel.cpp).
- **Services & Receivers:** [ServiceRunner.java](../../java/shiraz/runtime/ServiceRunner.java), [ServiceProcess.java](../../java/shiraz/runtime/ServiceProcess.java), [SharedServiceHost.java](../../java/shiraz/runtime/SharedServiceHost.java), [ServiceRedelivery.java](../../java/shiraz/runtime/ServiceRedelivery.java), [HostServices.java](../../java/shiraz/runtime/HostServices.java), [ForegroundServicePermissions.java](../../java/shiraz/runtime/ForegroundServicePermissions.java), [ReceiverRunner.java](../../java/shiraz/runtime/ReceiverRunner.java), [ReceiverHost.java](../../java/shiraz/runtime/ReceiverHost.java), [HostBroadcasts.java](../../java/shiraz/runtime/HostBroadcasts.java).
- **Jobs:** [JobRunner.java](../../java/shiraz/runtime/JobRunner.java), [JobControl.java](../../java/shiraz/runtime/JobControl.java), [JobDefinition.java](../../java/shiraz/runtime/JobDefinition.java), [JobWorkReply.java](../../java/shiraz/runtime/JobWorkReply.java), [AdmittedJob.java](../../java/shiraz/runtime/AdmittedJob.java), [job_network.cpp](../../native/darwin/job_network.cpp).
- **Accounts, Sync & PendingIntents:** [HostAccounts.java](../../java/shiraz/runtime/HostAccounts.java), [HostAccountSessions.java](../../java/shiraz/runtime/HostAccountSessions.java), [HostAccountListeners.java](../../java/shiraz/runtime/HostAccountListeners.java), [HostAccountFuture.java](../../java/shiraz/runtime/HostAccountFuture.java), [AddAccountAdmission.java](../../java/shiraz/runtime/AddAccountAdmission.java), [AddAccountEndpoint.java](../../java/shiraz/runtime/AddAccountEndpoint.java), [AuthenticatorEndpoint.java](../../java/shiraz/runtime/AuthenticatorEndpoint.java), [HostPendingIntents.java](../../java/shiraz/runtime/HostPendingIntents.java), [PendingIntentWire.java](../../java/shiraz/runtime/PendingIntentWire.java), [PendingIntentCapability.java](../../java/shiraz/runtime/PendingIntentCapability.java), [PendingIntentSnapshot.java](../../java/shiraz/runtime/PendingIntentSnapshot.java), [HostSyncAdapters.java](../../java/shiraz/runtime/HostSyncAdapters.java), [SyncAdapterDiscovery.java](../../java/shiraz/runtime/SyncAdapterDiscovery.java), [SyncDispatchRequest.java](../../java/shiraz/runtime/SyncDispatchRequest.java), [SyncDispatchSession.java](../../java/shiraz/runtime/SyncDispatchSession.java), [LocalSyncExecution.java](../../java/shiraz/runtime/LocalSyncExecution.java), [SyncRequests.java](../../java/shiraz/runtime/SyncRequests.java).

---

## 3. Detailed Specifications

### 3.1 `1ZHS` Wire Framing & Descriptor Transport
Defined identically in [broker_wire.py](../../src/shiraz/broker_wire.py) and [ipc_channel.cpp](../../native/ipc_channel.cpp):

- **Header (`12` bytes, little-endian `<III`):**
  1. `magic` (`uint32`): `0x315A4853` (`"SHZ1"` in LE).
  2. `size` (`uint32`): Payload length in bytes. `broker_wire` bounds: `1 <= size <= max_bytes` (`MAX_FRAME = 65536` default, up to `4 * 1024 * 1024` for live receiver/payload channels). `NativeIpc` bounds: `0 <= size <= 16 MiB`.
  3. `count` (`uint32`): Number of `SCM_RIGHTS` file descriptors attached to the header's `sendmsg()`. `broker_wire` enforces `0 <= count <= MAX_DESCRIPTORS` (`1`); `NativeIpc` allows up to `128`.
- **Ancillary & Security Checks:**
  - `broker_wire.read_payload` allocates `CMSG_SPACE(128 * sizeof(int)) + CMSG_SPACE(12)` bytes, sets `MSG_CMSG_CLOEXEC` when available and also `os.set_inheritable(fd, False)` on every received descriptor, rejects `MSG_CTRUNC | MSG_TRUNC`, rejects any cmsg other than `SOL_SOCKET`/`SCM_RIGHTS` or `SCM_CREDENTIALS`, verifies `count == len(owned)`, and closes all received descriptors on any error.
  - Once the first header byte arrives, `broker_wire` enforces a `10`s frame completion deadline; `write_payload` sets a `10`s socket timeout.
  - `broker_wire.read_packet` parses UTF-8 JSON with an `object_pairs_hook` that rejects duplicate JSON keys.
  - `write_packet` serializes compact JSON (`separators=(',', ':')`, `allow_nan=False`).
  - `NativeIpc` enables `SO_PASSCRED` on Linux (`SO_NOSIGPIPE` + `FD_CLOEXEC` on macOS) and validates `packet.pid >= 1 && packet.uid >= 0` on receive.

### 3.2 Broker Control Session Commands (`ServiceBroker._serve`)
Sessions are capped at `128` concurrent broker sessions, `16` active background processes (`64` when `start_job` is invoked directly), and `4` owned leases per session (`64` references per shared `ServiceProcess`).

| Command Family | `op` Values | Key Request Fields | Reply / Attached FD |
|---|---|---|---|
| **Service Resolution & Binding** | `resolve_service`, `open_service`, `open_existing_service`, `open_service_for_start`, `open_service_for_stop`, `resolve_service_action` | `package`, `component` (or `action`, `mime`, `scheme`, `has_data`, `categories`) | `service` object (`package`, `uid`, `apk_sha256`, `component`, `process`), `lease` (32-hex), `absent`, `restart_cancelled`, `unavailable`, + `1` Binder endpoint FD on `open_*` |
| **Service Worker State** | `service_restart_allowed`, `service_start_accepted`, `service_start_completed`, `service_start_finished`, `service_started` | `ticket`, `start_id`, `restart_mode` (`0..3`), `intent` (base64 `<= 32 KiB`), `started` (bool) | `{"ok": true}` (only valid when `identity.worker` is the active `ServiceProcess` in `self.targets`) |
| **Broadcast Receivers** | `query_receivers`, `resolve_receiver`, `open_receiver`, `finish_receiver`, `release_receiver`, `register_receiver_host`, `register_dynamic_receiver`, `unregister_dynamic_receiver`, `query_dynamic_receivers`, `resolve_dynamic_receiver`, `open_dynamic_receiver` | `package`, `component`/`receiver`/`registration`, `action`, `mime`, `scheme`, `has_data`, `categories`, `recipient_permission`, `expected_sha256`, `filter`, `permission`, `flags`, `lease` | `receivers` / `receiver` / `registration`, `lease`, `filtered`; `open_*` attaches endpoint FD; `register_receiver_host` attaches `receiver_hosts[server]` FD |
| **Leases & Process Control** | `release_service`, `terminate_process` | `lease` (32-hex) or `pid` (`1..0x7FFFFFFF`) | `{"ok": true}` (`terminate_process` delegates to host `process_terminator`) |
| **Package & Policy Queries** | `list_packages`, `lookup_package`, `package_metadata`, `package_metadata_stream`, `check_permission`, `compare_signatures`, `resolve_provider`, `resolve_activity`, `open_activity`, `release_activity` | `uid`/`package`, `permission`, `kind`, `subject`, `first`/`second`, `authority`, `access`, `component`, `expected_uid`, `expected_sha256`, `lease` | `package_metadata_stream` emits `<= 512` frames (`<= 48000` B/chunk, `<= 8 MiB` aggregate); `open_activity` attaches channel FD |
| **Accounts & Authenticators** | `resolve_authenticator`, `resolve_add_account`, `open_authenticator`, `open_add_account`, `list_authenticators`, `account_operation`, `watch_accounts`, `unwatch_accounts` | `type`, `expected_uid`, `expected_sha256`, `request` (validated by `account_store`), `lease` | `open_*` attaches endpoint FD (revalidated against generation); `watch_accounts` attaches receive-only notice FD |
| **PendingIntents** | `pending_intent_obtain`, `pending_intent_live_obtain`, `pending_intent_references`, `pending_intent_inspect`, `pending_intent_cancel`, `pending_intent_host`, `pending_intent_send` | `kind` (`0..3`), `request_code` (`int32`), `flags`, `identity` (b64 `<= 8 KiB`), `payload`/`snapshot`, `token` (64-hex), `fill` (b64 `<= 32 KiB` or `null`) | `pending_intent` facts, `canceled` flag; `pending_intent_host` attaches callback FD; `pending_intent_send` attaches result FD |
| **Jobs & Syncs** | `enqueue_job`, `schedule_job`, `cancel_job`, `get_job`, `list_job_ids`, `cancel_all_jobs`, `resolve_job`, `validate_job`, `request_sync`, `list_sync_adapters`, `list_selected_sync_adapters` | `definition`, `payload` (b64 `<= 32 KiB`), `id`, `component`, `request` (`account`, `authority`, `extras`) | `revision`, `cleanup_pending`, `ids`, `definition`, `job`, `queued`, `sync_adapters` |

### 3.3 Private Host-to-Worker Binary & JSON Protocols (`ServiceProcess.endpoint`)
`ServiceProcess` spawns `python -m <worker_module> <registry_root> <package> <apk_sha256> <component> <control_fd> <session_fd> [<parent_pid> <lifetime_fd>]` with `start_new_session=True`, stripping `SHIRAZ_BROKER_FD`, `SHIRAZ_LAUNCHER_APPS`, and `SHIRAZ_LAUNCHER_INBOX`.

#### A. Shared Service Worker Control Channel (`shiraz.service_worker` / `SharedServiceHost`)
Frames sent from `ServiceProcess` over `endpoint -> control` (`1ZHS` envelope, big-endian `!` payload headers):
1. **Standard Service / Binder Endpoint (`!I`, 4 bytes, 1 FD):** `caller_uid` (`10000..19999`). Ack: `{"uid": caller_uid}`.
2. **Authenticator Endpoint (`!II`, 8 bytes, 1 FD):** `caller_uid`, kind=`1`. Ack: `{"uid": caller_uid, "authenticator": true}`.
3. **Service Start Endpoint (`!IIQ`, 16 bytes, 1 FD):** `caller_uid`, kind=`2`, `start_ticket` (`1..LONG_MAX`). Ack: `{"uid": caller_uid, "start_ticket": ticket}`.
   - Over the delivered `BinderTransport` (`interface="shiraz.service.control"`), `SharedServiceHost` dispatches: `code=1` (`onBind`), `code=2` (`startService`), `code=3` (`startForegroundService`), `code=4` (`stopService`). `code=2/3` require `start_ticket != 0` (single-use) and call `serviceStartAccepted(ticket, startId)`.
4. **Sticky Restart (`!I`, 4 bytes, 0 FDs):** `kind=1`. `SharedServiceHost` verifies `serviceRestartAllowed()` and delivers a null-intent start. Ack: `{"restart_queued": true}`.
5. **Redelivery Restart (`!II` + entries, 0 FDs):** `kind=2`, `entry_count` (`1..64`), followed by `entry_count` tuples of `(!II start_id, len) + parcel_bytes` (`<= 32768` B total across `<= 64` intents, strictly increasing `start_id`). Ack: `{"restart_queued": true}`.
6. **Sync Dispatch (`!I` + binary body, 1 FD, `<= 65536` B):** `kind=3`, then length-prefixed UTF-8 strings (`request_id`, `package`, `component`, `authority`, `account.name`, `account.type`), `uint32` `extras_count` (`<= 128`), and sorted extras `(key, uint8 tag, value)` with tags `0=null`, `1=boolean(!B)`, `2=int(!i)`, `3=long(!q)`, `4=float(!f)`, `5=double(!d)`, `6=string`, `7=account`. Ack on control: `{"sync_admitted": true}`. Result arrives on attached FD as JSON `{ok, canceled, hard_error, soft_error, full_sync_requested, more_records, partial_sync_unavailable, delay_until, already_in_progress}` (or host sends `[0x01]` to cancel).
7. **Account-Add Endpoint (`!III` + strings, 1 FD, `<= 8220` B):** `kind=4`, `version=1`, `caller_uid`, `!I`-length-prefixed `caller_package` and `account_type`. Ack: `{"uid": caller_uid, "account_add": true}`.

#### B. Receiver Worker Channel (`shiraz.receiver_worker` / `ReceiverRunner` & `LiveReceiverDelivery` / `ReceiverHost`)
- `ReceiverProcess` spawns `receiver_worker` with `lifetime = 30`s, `service_session = False`, re-validating `_resolve_receiver` under `registry.lease(...)` before spawn.
- `LiveReceiverDelivery` sends UTF-8 `component` (`<class>` or `dynamic:<32-hex>`) + `1` socket FD over `broker.receiver_hosts[owner]`.
- Caller writes marshalled `Intent` `Parcel` (`<= 4 MiB`, `0` FDs) and receives `{"ok": true}` upon completion (`15`s relay timeout; `ReceiverHost` enforces `12`s main-queue wait and `16` concurrent inbound receivers).

#### C. Job Worker Channel (`shiraz.job_worker` / `JobRunner` & `JobControl`)
- `JobProcess` (`watch_parent=True`, `timeout=1..600`s) writes JSON launch frame `{"version": 1, "definition": <validated>, "deadline_expired": <bool>}` (`0` FDs) over `endpoint`.
- During execution, `JobControl` sends `{"op": "work_dequeue"}` or `{"op": "work_complete", "id": <int>}` and receives `job_work_wire` replies (`{ok, item, drained}` or `{ok, completed, drained}`).
- Host may write `{"stop_reason": 9}` (`STOP_REASON_CONSTRAINT_STORAGE_NOT_LOW`) or `{"stop_reason": 14}` (`STOP_REASON_SYSTEM_PROCESSING`, foreground preemption), waiting `5`s for cooperative exit before `SIGKILL`ing the process group.
- Worker completes by writing `{"ok": true, "retry": <bool>, "stop_reason": <0|9|14>}` and exiting `0`. Host awaits `_drain_session()` (`12`s) so `terminal_cleanup_complete` is proven before finalizing the claim.

### 3.4 Authorization, Generation Pinning & Quiescence Invariants
- **UID + SHA-256 Pinning:** Every `PackageRegistry` authorization call (`authorize_service`, `resolve_service_action`, `authorize_receiver`, `query_receivers`, `filter_dynamic_receivers`, `authorize_job`, `resolve_authenticator`, `resolve_add_account`, `account_operation`, `PendingIntentStore._caller`) checks both `caller_uid` and `caller_sha256` against `packages` and verifies `application_enabled` is true.
- **No Isolated/External Services:** `_authorize_service` and `_resolve_authenticator` explicitly reject `isolated` or `externalService` components (`FormatError`).
- **Receiver Policy:** Cross-UID broadcasts require `exported=true` and target's `permission` granted to caller; dynamic receivers with `flags & 4` (`RECEIVER_NOT_EXPORTED`) reject cross-UID callers (`flags & ~7`, `flags & 6 == 6`, and `flags & 5 == 5` are rejected). `recipient_permission` is checked against the recipient package.
- **Quiesce / Retire / Resume:** `quiesce_package(pkg, expected_sha256, expected_uid)` blocks new broker admissions, deletes pending service restarts, closes all matching sessions/processes, and holds `pending_retirements` until all teardowns succeed (`QuiescenceCleanupError` / `RetirementCleanupError` on failure). `retire_package` additionally deletes the package from `PackageRegistry` and adds its UID to `retired_uids`.

### 3.5 SQLite Persistence Schemas (`registry.sqlite`, `PRAGMA user_version = 20`)
Configured in [package_registry.py](../../src/shiraz/package_registry.py), [job_store.py](../../src/shiraz/job_store.py), and [job_work.py](../../src/shiraz/job_work.py):

- **Core Identity & Owners:**
  - `packages(package TEXT PK, uid INTEGER UNIQUE NOT NULL, version INTEGER NOT NULL, sha256 TEXT NOT NULL, signers TEXT NOT NULL, manifest TEXT NOT NULL)`
  - `permissions(name TEXT PK, owner TEXT NOT NULL, protection INTEGER NOT NULL)`
  - `retired_uids(uid INTEGER PK)`
  - `authenticator_owners(type TEXT PK, package TEXT NOT NULL, uid INTEGER NOT NULL, signers TEXT NOT NULL)`
  - `sync_adapter_owners(authority TEXT NOT NULL, account_type TEXT NOT NULL, package TEXT NOT NULL, uid INTEGER NOT NULL, signers TEXT NOT NULL, PK(authority, account_type))`
- **Accounts & Tokens:**
  - `accounts(owner_uid INTEGER NOT NULL, type TEXT NOT NULL, name TEXT NOT NULL, password TEXT, userdata TEXT NOT NULL, tokens TEXT NOT NULL, PK(owner_uid, type, name))` (limit `1024` per `owner_uid`)
  - `account_token_revisions(owner_uid INTEGER NOT NULL, type TEXT NOT NULL, apk_sha256 TEXT NOT NULL, revision TEXT NOT NULL, PK(owner_uid, type))`
  - `custom_account_tokens(owner_uid, type, name, caller_uid, caller_sha256, key, owner_sha256, token, expires_ms, PK(owner_uid, type, name, caller_uid, caller_sha256, key))` (global limit `256`, pruned on expiry/package change)
  - `account_change_revisions(signers TEXT PK, revision TEXT NOT NULL)`
- **PendingIntents:**
  - `pending_intent_tokens(token TEXT PK, owner_uid INTEGER NOT NULL, owner_sha256 TEXT NOT NULL, package TEXT NOT NULL, kind INTEGER NOT NULL, request_code INTEGER NOT NULL, flags INTEGER NOT NULL, filter_hash TEXT NOT NULL, payload BLOB NOT NULL, UNIQUE(owner_uid, kind, request_code, flags, filter_hash))` (global limit `2048`, per-UID `256`; `payload <= 32768` B; live snapshots use `SHIRAZ-LIVE-PI\0<64-hex-nonce>:<64-hex-snapshot-id>`)
- **Jobs, Claims, Work Items & Boot Recovery:**
  - `persisted_jobs(owner_uid, job_id, apk_sha256, revision, scheduled_at_ms, definition, next_run_at_ms, attempts, next_run_elapsed_ms, deadline_elapsed_ms, PK(owner_uid, job_id))` (per-package `100`, global `4096`; persisted jobs require `android.permission.RECEIVE_BOOT_COMPLETED`)
  - `persisted_job_claims(owner_uid, job_id, apk_sha256, revision, token, PK(owner_uid, job_id))` (global `4096`)
  - `job_recovery(token TEXT PK, device INTEGER NOT NULL, inode INTEGER NOT NULL)`
  - `job_boot_state(singleton INTEGER PK CHECK(singleton=1), identity TEXT NOT NULL)`
  - `job_work_drains(token TEXT PK)`
  - `job_work_items(work_id INTEGER PK AUTOINCREMENT, owner_uid INTEGER NOT NULL, job_id INTEGER NOT NULL, payload BLOB NOT NULL, deliveries INTEGER NOT NULL DEFAULT 0, delivery_token TEXT)` (limits: `128`/job, `1024`/package, `4096` global; SQLite triggers clear items on job replace/delete/APK update and clear `delivery_token` + `job_work_drains` when a claim is deleted)
- **Sync Queue:**
  - `pending_sync_requests(request_id TEXT PK, caller_uid INTEGER NOT NULL, payload TEXT NOT NULL)` (`request_id` = SHA-256 of canonical JSON payload; limits `1024` global, `128` per UID)
  - `sync_request_claims(request_id TEXT PK, token TEXT NOT NULL, service TEXT NOT NULL, account TEXT NOT NULL, parallel INTEGER NOT NULL, rerun INTEGER NOT NULL)` (global active limit `32`)
  - `sync_request_schedule(request_id TEXT PK, attempts INTEGER NOT NULL, not_before_ms INTEGER NOT NULL, suspended INTEGER NOT NULL)`

### 3.6 Job Timing, Constraints, Backoff & Recovery State Machine

```mermaid
stateDiagram-v2
    [*] --> Queued : "put / enqueue (new revision, attempts=0)"
    Queued --> Claimed : "due_persisted_jobs + claim_due + flock(job-lifetimes/<token>.lock)"
    Claimed --> Queued : "retry=true OR delivered>0 OR periodic OR remaining_work>0"
    Claimed --> Deleted : "retry=false AND delivered==0 AND !periodic AND remaining_work==0"
    Claimed --> RecoveredRetry : "host crash -> JobScheduler.recover_abandoned (flock free)"
    RecoveredRetry --> Queued : "complete_claim(retry=true)"
    Claimed --> PurgedOnReboot : "reconcile_boot (boot_id changed -> drop claims & !persisted jobs)"
```

- **Timing & Clocks:** `job_clock.elapsed_ms()` reads `CLOCK_BOOTTIME` on Linux and `CLOCK_MONOTONIC` on macOS (explicitly avoiding `time.monotonic_ns()` on Darwin). `initial_delay` is `interval_ms - flex_ms` for periodic jobs (`interval_ms >= 900000`, `max(300000, interval_ms // 20) <= flex_ms <= interval_ms`), or `min(minimum_latency_ms, deadline_ms)` for one-off jobs. At boot change (`boot_identity.current()`), `reconcile_boot` drops all `persisted_job_claims`, `job_recovery`, and non-persisted `persisted_jobs`, and translates `next_run_at_ms` / `deadline_elapsed_ms` once via `Sample.restore_target`.
- **Constraints & Override Deadline:** `job_constraints.satisfied` checks `requires_storage_not_low` via `os.statvfs` on `<root>/data/apps/<package>` (or nearest existing ancestor): `available_bytes > min(total_bytes * 5 // 100, 500 * 1024 * 1024)`. Unknown/unmeasurable storage returns `False`. First-attempt override (`attempts == 0 and now_ms >= deadline_elapsed_ms`) overrides constraints; retries never inherit the deadline override (`deadline_elapsed_ms` is set to `NULL` on completion/retry).
- **Backoff Policy:** `retry_delay(definition, attempts)`:
  - `backoff_policy == 0` (linear): `min(18000000, initial_backoff_ms * (attempts + 1))`
  - `backoff_policy == 1` (exponential): `min(18000000, initial_backoff_ms * (1 << min(attempts, 31)))`
  - `initial_backoff_ms >= 10000`; cap `MAX_BACKOFF_MS = 18000000` (5 hours).
- **Crash Recovery (`job_lifetime` + `job_recovery`):** Before spawning `JobProcess`, `job_dispatch.start` creates `<registry>/job-lifetimes/<token>.lock` (`O_CREAT|O_EXCL|O_NOFOLLOW`, `0o600`), acquires `LOCK_EX|LOCK_NB`, records `(token, st_dev, st_ino)` in `job_recovery`, and passes `lifetime_fd` across `Popen(pass_fds=...)`. `JobLifetime.close()` calls `os.close` without `LOCK_UN`, so descendants keep the lock held until every process in the worker tree exits. `JobScheduler.recover_abandoned()` probes `flock` and only calls `complete_claim(..., retry=True)` once the lock is free and `(st_dev, st_ino)` match.
- **Service Restart Backoff:** Non-job sticky (`restart_mode == 1`) and redelivery (`restart_mode == 3`) services retry on unexpected worker exit up to 3 times with delays `(0.25, 1.0, 4.0)` seconds unless `restart_suppressed` (`open_service_for_stop`) or `serviceStarted(false)` cleared state.
- **Sync Backoff:** Failed/retry syncs record `attempts = min(32, prev + 1)`, `backoff = min(86400000, 30000 * 2**min(attempts - 1, 12))` ms, and `not_before_ms = max(now_ms + backoff, delay_until * 1000)`. `failed` (`hard_error`) or `canceled` sets `suspended = 1` until a new matching `request_sync` clears it (`suspended = 0` or `rerun = 1`).

### 3.7 Foreground Admission & CLI Flags
- **Foreground Preemption ([foreground_admission.py](../../src/shiraz/foreground_admission.py)):** Before launching an app process, `reserve(broker, package, sha256, process, timeout=60)` inserts `(package, sha256, process)` into `broker.foreground_admissions`, sends `stop_for_foreground()` (`stop_reason = 14`) to any matching running `JobDispatch`, and waits for `dispatch.drain(...)` so the job's claim is durably finalized before the app process opens its `ServiceBroker` session. Conversely, `job_dispatch.start` refuses to launch a job if its `(package, sha256, process)` is in `broker.live_processes` or `broker.foreground_admissions`, and `sync_dispatch.run` skips if the target process is in `broker.live_processes`.
- **CLI & Environment Variables:**
  - `shiraz run-session --registry <dir> [--timeout <sec>] <pkg>...` (`1..16` distinct packages)
  - `shiraz serve-jobs --registry <dir>` (foreground job host guarded by `<registry>/job-host.lock` `flock`)
  - `shiraz supervise-jobs --registry <dir>` (restarts `serve-jobs` with `min(30, 1 << min(failures - 1, 5))`s backoff; guarded by `job-supervisor.lock`)
  - `shiraz job-service-unit --registry <dir> --python <abs_py> [--checkout <abs_dir>]` (renders Linux systemd user unit)
  - `SHIRAZ_BROKER_FD` (inherited broker `socketpair` fd for app processes; stripped from `service_process.py` workers), `SHIRAZ_SERVICE_CALLER_UID` / `SHIRAZ_PACKAGE_UID` (for standalone `ServiceRunner` peer UID), `SHIRAZ_ART_MODE`.

---

## 4. Platform Behavior & Known Limits

| Capability | Linux | macOS (Darwin) | Windows |
|---|---|---|---|
| **Wire IPC & `SCM_RIGHTS`** | Full (`AF_UNIX`, `SO_PASSCRED` + `SCM_CREDENTIALS` + `MSG_CMSG_CLOEXEC`) | Full (`AF_UNIX`, `LOCAL_PEERPID` / `LOCAL_PEERCRED`, `SO_NOSIGPIPE`, `FD_CLOEXEC`; race warning `SHIRAZ_UNSUPPORTED ipc-peer-pid` if sender exits before `LOCAL_PEERPID`) | **Not implemented for broker/workers:** `native/win32/ipc_channel.cpp` uses Named Pipes (`\\.\pipe\shiraz-*`) with 4-byte length framing and `GetNamedPipeClientProcessId`, **without** `SCM_RIGHTS` descriptor passing; Python `ServiceBroker` uses `socket.socketpair()` + `recvmsg`/`sendmsg` (`SCM_RIGHTS`) and `fcntl.flock` which are POSIX-only. |
| **Job Elapsed Clock & Boot ID** | `CLOCK_BOOTTIME` + `/proc/sys/kernel/random/boot_id` | `CLOCK_MONOTONIC` (excludes sleep) + `sysctl -n kern.bootsessionuuid` | **Unsupported:** `job_clock.py` and `boot_identity.py` raise `RuntimeError` on non-Linux/non-Darwin. |
| **Job Locks & Parent Watch** | `fcntl.flock` + `O_NOFOLLOW`/`O_DIRECTORY` + `os.killpg` | `fcntl.flock` + `O_NOFOLLOW`/`O_DIRECTORY` + `os.killpg` | **Unsupported:** `fcntl` and `os.killpg` are unavailable on Win32. |
| **Job Network Observer** | Passive `/proc/net/{route,ipv6_route}` + `/sys/class/net` (rejects `tun_flags`) | `libshiraz-job-network.dylib` via `nw_path_monitor_create` (`1`s wait) | Returns `None` (`job_network.observe_network()`). |
| **Service Unit Generator** | `job_service_unit.render` targets `systemd --user` | No `launchd` plist generator | No Windows Service wrapper. |

### Honest Functional Limits
- **Unimplemented Job Constraints & Features:** Only `requires_storage_not_low` is enforced by `job_constraints.py`. Network admission is **not wired** (`job_network.py` explicitly notes: *"Job network admission is not enabled here"*); charging, idle, battery-not-low, content URI triggers, job batching, and wake-from-suspend timers (`JobScheduler` polls every `1`s) are not implemented.
- **PendingIntent Cold-Start:** `PendingIntentDispatch` requires the creator process to have an active registered callback channel (`pending_intent_host`); missing creator hosts fail explicitly rather than cold-starting the creator process.
- **Isolated / External Services & Cross-Signer Consent:** `isolatedProcess` and `externalService` are explicitly rejected (`FormatError`). Cross-signer account visibility/token consent and signing-lineage updates are not implemented.
- **URI Grants & Path Permissions:** `job_work` does not grant URI permissions; `resolve_provider` rejects `has_path_permissions` and enforces whole-provider `read`/`write` permissions only.
- **Single-Host Coordinator Scope:** `quiesce_package` gates only the owning `ServiceBroker` instance; `PackageRegistry` assumes single-machine SQLite access (`timeout=10`) without distributed locking across hosts.

---

## 5. Refactoring & Rust Migration Notes

### Coupling & Pain Points
1. **`ServiceBroker._serve` Monolith (`1917` lines):** All ~40 `op` handlers, socket I/O, lock acquisition, process spawning, and restart threads live in one file, making lock ordering (`broker.lock` vs `registry.connect()` vs `activity_launcher`) fragile (e.g., comments warning never to call `activity_launcher` under `broker.lock`).
2. **Thread-Per-Session / Polling Loops:** Up to `128` daemon threads in `_serve`, plus `AccountWatch` polling every `1`s and `JobScheduler` / `SyncScheduler` waking every `1`s even when idle, instead of an event-driven `epoll`/`kqueue` reactor with `timerfd`/deadline heaps.
3. **Duplicated JSON/Binary Validation Across Python & Java:** `JobDefinition`, `ServiceRedelivery`, `SyncDispatchRequest`, `PendingIntentWire`, and `AddAccountAdmission` duplicate strict field/bounds/UTF-16-surrogate validation in both languages.
4. **POSIX-Specific Broker Primitives:** Direct `fcntl.flock`, `os.open(..., dir_fd=...)`, and `socket.recvmsg`/`SCM_RIGHTS` bind the core state machines to POSIX/Unix semantics, blocking Windows broker parity.

### Ideal Rust Crate Boundaries (Pure Logic vs. OS Adapters)
- **`shiraz-wire` (pure `no_std`-friendly / `bytes`):** `1ZHS` header codec, bounded JSON schema types, binary frames (`kind=1..4` control messages, `SyncDispatchRequest`, `ServiceRedelivery`, `AddAccountAdmission`), canonical base64/UTF-8 validators. Zero OS I/O.
- **`shiraz-policy` (pure logic + `rusqlite`):** SQLite schema migrations (`user_version=20`), `PackageRegistry` authorization (`_authorize_service`, `authorize_receiver`, `filter_dynamic_receivers`, `authorize_job`), `service_filter` matching, `job_definition` validation, `job_store` timing/backoff/claim state machine, `sync_owners` / `sync_requests`, `account_store`, `pending_intent_store`.
- **`shiraz-ipc` (OS-adapter trait `IpcChannel` + `PeerCreds`):**
  - Unix adapter (`tokio::net::UnixStream` / `nix::sys::socket`): `SCM_RIGHTS` + `SO_PASSCRED` (Linux) / `LOCAL_PEERPID` (macOS).
  - Windows adapter: Named Pipes or `AF_UNIX` + `DuplicateHandle` brokered handle passing for `IpcChannel` parity.
- **`shiraz-broker` (async reactor over `shiraz-policy` + `shiraz-ipc`):** `tokio` task-based session multiplexer replacing `_serve` threads, `JobScheduler` deadline heap (`tokio::time::sleep_until` + `CLOCK_BOOTTIME` timer), `SyncScheduler`, `PendingIntentDispatch`, `AccountWatch` watch channels, and `ProcessSpawner` trait (`setpgid` + `flock` lifetime on Unix; Job Objects on Windows).

### Existing Test Suites as Parity Oracles (`tests/`)
All behavioral invariants above are covered by unit and ART integration tests in `tests/`:
- **Wire & Framing:** `test_broker_wire.py`
- **ServiceBroker, Services & Receivers:** `test_service_broker.py`, `test_service_broker_art.py`, `test_service_launch.py`, `test_service_start_state.py`, `test_foreground_admission.py`, `broker_bind_probe.py`, `receiver_process_probe.py`, `registered_service_probe.py`, `shared_service_probe.py`
- **Jobs & Recovery:** `test_job_definition.py`, `test_job_store.py`, `test_job_clock.py`, `test_job_constraints.py`, `test_job_dispatch.py`, `test_job_process.py`, `test_job_scheduler.py`, `test_job_lifetime.py`, `test_job_recovery.py`, `test_job_work.py`, `test_job_host.py`, `test_job_supervisor.py`, `test_job_service_unit.py`, `test_job_network.py`, `test_job_network_darwin.py`, `test_worker_lifetime.py`, `test_boot_identity.py`, `job_work_apk_probe.py`, `job_crash_host.py`, `job_storage_restart_host.py`
- **Sync, Accounts & PendingIntents:** `test_sync_adapters.py`, `test_sync_requests.py`, `test_sync_dispatch.py`, `test_sync_dispatch_wire.py`, `test_sync_scheduler.py`, `sync_dispatch_apk_probe.py`, `test_account_store.py`, `test_authenticators.py`, `cross_signer_add_account_probe.py`, `test_pending_intent_store.py`, `test_pending_intent_dispatch.py`
