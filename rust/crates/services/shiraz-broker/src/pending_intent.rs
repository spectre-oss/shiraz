// SPDX-License-Identifier: GPL-3.0-only
//! Host-only `PendingIntentStore` and `PendingIntentDispatch` (`pending_intent_store.py`,
//! `pending_intent_dispatch.py`, `pending_intent_wire.py`).

use std::collections::{BTreeSet, HashMap};
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream as StdUnixStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension};
use serde_json::{Value, json};
use sha2::{Digest, Sha256 as Sha256Hasher};
use shiraz_registry::{PackageRegistry, parse_manifest_bool};
use shiraz_types::{Sha256, Uid};
use shiraz_wire::base64;
use shiraz_wire::pending_intent::{
    FILL_LIMIT, FLAG_CANCEL_CURRENT, FLAG_IMMUTABLE, FLAG_MUTABLE, FLAG_NO_CREATE, FLAG_ONE_SHOT,
    FLAG_UPDATE_CURRENT, IDENTITY_FLAGS, IDENTITY_LIMIT, LIVE_PREFIX, PAYLOAD_LIMIT,
    PendingIntentFacts, parse_live_reference, validate_flags, validate_kind, validate_request_code,
};
use tokio::net::UnixStream as TokioUnixStream;
use tokio::sync::{Mutex, Notify};
use tokio::task::JoinHandle;

use crate::error::{BrokerError, Result};
use crate::ipc::{
    Identity, into_tokio_stream, is_lower_hex, random_hex_32, read_packet_async, shutdown_fd,
    socketpair_cloexec, write_packet_async,
};

pub const MAX_TOKENS_GLOBAL: i64 = 2048;
pub const MAX_TOKENS_PER_UID: i64 = 256;
pub const MAX_HOSTS: usize = 128;
pub const MAX_REFERENCES: usize = 288;
pub const MAX_CONCURRENT_SENDS: usize = 32;

fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let digest = Sha256Hasher::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

#[derive(Debug, Clone)]
pub struct PendingIntentRecord {
    pub facts: PendingIntentFacts,
    pub payload: Vec<u8>,
}

fn check_caller_tx(conn: &Connection, uid: i64, sha256: &str) -> Result<String> {
    caller_for_request(conn, uid, sha256, None)
}

fn caller_for_request(
    conn: &Connection,
    uid: i64,
    sha256: &str,
    request_flags: Option<u32>,
) -> Result<String> {
    let row: Option<(String, String, String)> = conn
        .query_row(
            "SELECT package, sha256, manifest FROM packages WHERE uid=?",
            [uid],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((package, row_sha, manifest_raw)) = row else {
        return Err(BrokerError::Permission(
            "PendingIntent caller generation changed".to_owned(),
        ));
    };
    if row_sha != sha256 {
        return Err(BrokerError::Permission(
            "PendingIntent caller generation changed".to_owned(),
        ));
    }
    let manifest: Value = serde_json::from_str(&manifest_raw)?;
    if !parse_manifest_bool(manifest.get("application_enabled"), true)? {
        return Err(BrokerError::Permission(
            "PendingIntent caller disabled".to_owned(),
        ));
    }
    // Use the verified creator's target in this transaction. Sending an
    // existing token must not reapply the creator's compatibility checks.
    if request_flags.is_some_and(|flags| flags & (FLAG_IMMUTABLE | FLAG_MUTABLE) == 0)
        && shiraz_types::android::requires_explicit_flags(
            manifest["target_sdk"].as_str(),
            manifest["min_sdk"].as_str(),
        )
    {
        return Err(BrokerError::InvalidArgument(
            "PendingIntent requires FLAG_IMMUTABLE or FLAG_MUTABLE for target SDK 31 or newer"
                .to_owned(),
        ));
    }
    Ok(package)
}

fn row_to_facts(
    token: &str,
    package: &str,
    uid: i64,
    sha256: &str,
    kind: i64,
    flags: i64,
) -> Result<PendingIntentFacts> {
    let uid_u32 = u32::try_from(uid)
        .map_err(|_| BrokerError::Format("Invalid PendingIntent uid".to_owned()))?;
    Ok(PendingIntentFacts {
        token: Sha256::parse(token)?,
        package: package.to_owned(),
        uid: Uid::new(uid_u32)?,
        sha256: Sha256::parse(sha256)?,
        kind: u8::try_from(kind)
            .map_err(|_| BrokerError::Format("Invalid PendingIntent kind".to_owned()))?,
        flags: u32::try_from(flags)
            .map_err(|_| BrokerError::Format("Invalid PendingIntent flags".to_owned()))?,
    })
}

type RawPendingIntentRow = (String, i64, String, String, i64, i64, Vec<u8>);

fn resolve_tx(
    conn: &Connection,
    uid: i64,
    sha256: &str,
    token: &str,
) -> Result<PendingIntentRecord> {
    if !is_lower_hex(token, 64) {
        return Err(BrokerError::InvalidArgument(
            "Invalid PendingIntent capability".to_owned(),
        ));
    }
    check_caller_tx(conn, uid, sha256)?;
    let row: Option<RawPendingIntentRow> = conn
        .query_row(
            "SELECT token, owner_uid, owner_sha256, package, kind, flags, payload FROM pending_intent_tokens WHERE token=?",
            [token],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                ))
            },
        )
        .optional()?;
    let Some((tok, owner_uid, owner_sha, pkg, kind, flags, payload)) = row else {
        return Err(BrokerError::CanceledToken(
            "PendingIntent is canceled or unknown".to_owned(),
        ));
    };
    let owner: Option<(String, String)> = conn
        .query_row(
            "SELECT sha256, manifest FROM packages WHERE uid=?",
            [owner_uid],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((cur_sha, manifest_raw)) = owner else {
        return Err(BrokerError::CanceledToken(
            "PendingIntent creator unavailable".to_owned(),
        ));
    };
    if cur_sha != owner_sha {
        return Err(BrokerError::CanceledToken(
            "PendingIntent creator unavailable".to_owned(),
        ));
    }
    let manifest: Value = serde_json::from_str(&manifest_raw)?;
    if !parse_manifest_bool(manifest.get("application_enabled"), true)? {
        return Err(BrokerError::CanceledToken(
            "PendingIntent creator unavailable".to_owned(),
        ));
    }
    let facts = row_to_facts(&tok, &pkg, owner_uid, &owner_sha, kind, flags)?;
    Ok(PendingIntentRecord { facts, payload })
}

fn to_reg_err(err: BrokerError) -> shiraz_registry::RegistryError {
    match err {
        BrokerError::Permission(m) => shiraz_registry::RegistryError::Permission(m),
        BrokerError::Format(m) => shiraz_registry::RegistryError::Format(m),
        BrokerError::InvalidArgument(m) | BrokerError::Capacity(m) => {
            shiraz_registry::RegistryError::InvalidArgument(m)
        }
        BrokerError::CanceledToken(m) => {
            shiraz_registry::RegistryError::Format(format!("__CANCELED__:{m}"))
        }
        BrokerError::Registry(r) => r,
        BrokerError::Sqlite(s) => shiraz_registry::RegistryError::Sqlite(s),
        BrokerError::Json(j) => shiraz_registry::RegistryError::Json(j),
        BrokerError::Io(i) => shiraz_registry::RegistryError::Io(i),
        other => shiraz_registry::RegistryError::Format(other.to_string()),
    }
}

fn from_reg_err(err: shiraz_registry::RegistryError) -> BrokerError {
    if let shiraz_registry::RegistryError::Format(ref msg) = err
        && let Some(rest) = msg.strip_prefix("__CANCELED__:")
    {
        return BrokerError::CanceledToken(rest.to_owned());
    }
    BrokerError::Registry(err)
}

/// Persistent SQLite-backed capability token store (`pending_intent_store.py`).
pub struct PendingIntentStore<'a> {
    registry: &'a PackageRegistry,
}

impl<'a> PendingIntentStore<'a> {
    pub fn new(registry: &'a PackageRegistry) -> Self {
        Self { registry }
    }

    pub fn verify_caller(&self, uid: i64, sha256: &str) -> Result<String> {
        self.registry
            .with_tx(|tx| check_caller_tx(tx, uid, sha256).map_err(to_reg_err))
            .map_err(from_reg_err)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn obtain(
        &self,
        uid: i64,
        sha256: &str,
        kind: i64,
        request_code: i64,
        identity: &[u8],
        payload: &[u8],
        flags: i64,
    ) -> Result<Option<PendingIntentFacts>> {
        let kind_u8 = validate_kind(kind)
            .map_err(|_| BrokerError::InvalidArgument("Invalid PendingIntent kind".to_owned()))?;
        let req_code_i32 = validate_request_code(request_code).map_err(|_| {
            BrokerError::InvalidArgument("Invalid PendingIntent request code".to_owned())
        })?;
        let flags_u32 = validate_flags(flags)
            .map_err(|_| BrokerError::InvalidArgument("Invalid PendingIntent flags".to_owned()))?;
        if identity.is_empty() || identity.len() > IDENTITY_LIMIT {
            return Err(BrokerError::InvalidArgument(
                "Invalid PendingIntent filter identity".to_owned(),
            ));
        }
        if payload.is_empty() || payload.len() > PAYLOAD_LIMIT {
            return Err(BrokerError::InvalidArgument(
                "Invalid PendingIntent snapshot".to_owned(),
            ));
        }
        let filter_hash = sha256_hex(identity);
        let id_flags = i64::from(flags_u32 & IDENTITY_FLAGS);

        self.registry
            .with_immediate_tx(|tx| {
                let owner_pkg = caller_for_request(tx, uid, sha256, Some(flags_u32)).map_err(to_reg_err)?;
                tx.execute(
                    "DELETE FROM pending_intent_tokens WHERE NOT EXISTS
                     (SELECT 1 FROM packages p WHERE p.uid=owner_uid AND p.sha256=owner_sha256)",
                    [],
                )?;
                let mut old: Option<(String, i64, String, String, i64, i64)> = tx
                    .query_row(
                        "SELECT token, owner_uid, owner_sha256, package, kind, flags
                         FROM pending_intent_tokens
                         WHERE owner_uid=? AND kind=? AND request_code=? AND flags=? AND filter_hash=?",
                        rusqlite::params![
                            uid,
                            i64::from(kind_u8),
                            i64::from(req_code_i32),
                            id_flags,
                            &filter_hash
                        ],
                        |r| {
                            Ok((
                                r.get(0)?,
                                r.get(1)?,
                                r.get(2)?,
                                r.get(3)?,
                                r.get(4)?,
                                r.get(5)?,
                            ))
                        },
                    )
                    .optional()?;

                if let Some((ref old_tok, ..)) = old
                    && (flags_u32 & FLAG_CANCEL_CURRENT) != 0
                {
                    tx.execute(
                        "DELETE FROM pending_intent_tokens WHERE token=?",
                        [old_tok],
                    )?;
                    old = None;
                }
                if let Some((old_tok, o_uid, o_sha, o_pkg, o_kind, o_flags)) = old {
                    if (flags_u32 & FLAG_UPDATE_CURRENT) != 0 {
                        tx.execute(
                            "UPDATE pending_intent_tokens SET payload=? WHERE token=?",
                            rusqlite::params![payload, &old_tok],
                        )?;
                    }
                    let facts = row_to_facts(&old_tok, &o_pkg, o_uid, &o_sha, o_kind, o_flags)
                        .map_err(to_reg_err)?;
                    return Ok(Some(facts));
                }
                if (flags_u32 & FLAG_NO_CREATE) != 0 {
                    return Ok(None);
                }

                let (count, owned): (i64, i64) = tx.query_row(
                    "SELECT count(*), coalesce(sum(owner_uid=?), 0) FROM pending_intent_tokens",
                    [uid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                if count >= MAX_TOKENS_GLOBAL || owned >= MAX_TOKENS_PER_UID {
                    return Err(shiraz_registry::RegistryError::InvalidArgument(
                        "PendingIntent capability limit".to_owned(),
                    ));
                }
                let token = random_hex_32().map_err(to_reg_err)?;
                tx.execute(
                    "INSERT INTO pending_intent_tokens
                     (token, owner_uid, owner_sha256, package, kind, request_code, flags, filter_hash, payload)
                     VALUES(?,?,?,?,?,?,?,?,?)",
                    rusqlite::params![
                        &token,
                        uid,
                        sha256,
                        &owner_pkg,
                        i64::from(kind_u8),
                        i64::from(req_code_i32),
                        id_flags,
                        &filter_hash,
                        payload
                    ],
                )?;
                let facts = row_to_facts(
                    &token,
                    &owner_pkg,
                    uid,
                    sha256,
                    i64::from(kind_u8),
                    id_flags,
                )
                .map_err(to_reg_err)?;
                Ok(Some(facts))
            })
            .map_err(from_reg_err)
    }

    pub fn inspect(&self, uid: i64, sha256: &str, token: &str) -> Result<PendingIntentFacts> {
        self.registry
            .with_tx(|tx| {
                Ok(resolve_tx(tx, uid, sha256, token)
                    .map_err(to_reg_err)?
                    .facts)
            })
            .map_err(from_reg_err)
    }

    pub fn resolve_with_payload(
        &self,
        uid: i64,
        sha256: &str,
        token: &str,
    ) -> Result<PendingIntentRecord> {
        self.registry
            .with_tx(|tx| resolve_tx(tx, uid, sha256, token).map_err(to_reg_err))
            .map_err(from_reg_err)
    }

    pub fn cancel(&self, uid: i64, sha256: &str, token: &str) -> Result<()> {
        self.registry
            .with_immediate_tx(|tx| {
                let rec = resolve_tx(tx, uid, sha256, token).map_err(to_reg_err)?;
                if i64::from(rec.facts.uid.get()) != uid {
                    return Err(shiraz_registry::RegistryError::Permission(
                        "Only the PendingIntent creator may cancel it".to_owned(),
                    ));
                }
                tx.execute("DELETE FROM pending_intent_tokens WHERE token=?", [token])?;
                Ok(())
            })
            .map_err(from_reg_err)
    }

    pub fn claim_send(&self, uid: i64, sha256: &str, token: &str) -> Result<PendingIntentRecord> {
        self.registry
            .with_immediate_tx(|tx| {
                let rec = resolve_tx(tx, uid, sha256, token).map_err(to_reg_err)?;
                if (rec.facts.flags & FLAG_ONE_SHOT) != 0 {
                    tx.execute("DELETE FROM pending_intent_tokens WHERE token=?", [token])?;
                }
                Ok(rec)
            })
            .map_err(from_reg_err)
    }
}

/// Validates and decodes canonical base64 PendingIntent blob (`pending_intent_wire.py:10-19`).
pub fn decode_pending_intent_blob(val: &Value, limit: usize) -> Result<Vec<u8>> {
    let s = val.as_str().ok_or_else(|| {
        BrokerError::InvalidArgument("PendingIntent snapshot encoding limit".to_owned())
    })?;
    let max_enc = 4 * limit.div_ceil(3);
    if s.is_empty() || s.len() > max_enc {
        return Err(BrokerError::InvalidArgument(
            "PendingIntent snapshot encoding limit".to_owned(),
        ));
    }
    base64::decode_bounded(s, limit).map_err(|_| {
        BrokerError::InvalidArgument("Invalid PendingIntent snapshot encoding".to_owned())
    })
}

struct LiveHost {
    identity: Identity,
    channel: TokioUnixStream,
    shutdown_dup: StdUnixStream,
    admission_lock: Mutex<()>,
    closed: AtomicBool,
    nonce: String,
}

impl LiveHost {
    fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Release);
        shutdown_fd(self.shutdown_dup.as_fd());
    }
}

struct DispatchState {
    hosts: HashMap<u64, Arc<LiveHost>>,
    active_payloads: HashMap<u64, Vec<u8>>,
    active_tasks: HashMap<u64, JoinHandle<()>>,
    active_results: HashMap<u64, StdUnixStream>,
    closed: bool,
}

/// Bounded creator-process PendingIntent dispatcher (`pending_intent_dispatch.py`).
pub struct PendingIntentDispatch {
    registry: PackageRegistry,
    state: Arc<std::sync::Mutex<DispatchState>>,
    next_delivery_id: AtomicU64,
    delivery_done: Arc<Notify>,
}

impl PendingIntentDispatch {
    pub fn new(registry: PackageRegistry) -> Self {
        Self {
            registry,
            state: Arc::new(std::sync::Mutex::new(DispatchState {
                hosts: HashMap::new(),
                active_payloads: HashMap::new(),
                active_tasks: HashMap::new(),
                active_results: HashMap::new(),
                closed: false,
            })),
            next_delivery_id: AtomicU64::new(1),
            delivery_done: Arc::new(Notify::new()),
        }
    }

    /// Registers a creator callback host for `session_id` (`pending_intent_host`).
    pub fn register(&self, session_id: u64, identity: &Identity) -> Result<StdUnixStream> {
        let store = PendingIntentStore::new(&self.registry);
        store.verify_caller(i64::from(identity.uid), &identity.sha256)?;

        let (owner, client) = socketpair_cloexec()?;
        let shutdown_dup = crate::ipc::dup_std_stream(&owner)?;
        let tokio_owner = into_tokio_stream(owner)?;
        let nonce = random_hex_32()?;

        let mut guard = self
            .state
            .lock()
            .map_err(|_| BrokerError::Runtime("PendingIntent lock poisoned".to_owned()))?;
        let old_active = guard.hosts.get(&session_id).is_some_and(|h| !h.is_closed());
        let at_cap = !guard.hosts.contains_key(&session_id) && guard.hosts.len() >= MAX_HOSTS;
        if guard.closed || old_active || at_cap {
            return Err(BrokerError::Runtime(
                "PendingIntent host unavailable or already registered".to_owned(),
            ));
        }

        guard.hosts.insert(
            session_id,
            Arc::new(LiveHost {
                identity: identity.clone(),
                channel: tokio_owner,
                shutdown_dup,
                admission_lock: Mutex::new(()),
                closed: AtomicBool::new(false),
                nonce,
            }),
        );
        Ok(client)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn obtain_live(
        &self,
        session_id: u64,
        caller: &Identity,
        snapshot: &str,
        kind: i64,
        request_code: i64,
        identity_bytes: &[u8],
        flags: i64,
    ) -> Result<Option<PendingIntentFacts>> {
        if !is_lower_hex(snapshot, 64) {
            return Err(BrokerError::InvalidArgument(
                "Invalid creator snapshot reference".to_owned(),
            ));
        }
        let host = {
            let guard = self
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("PendingIntent lock poisoned".to_owned()))?;
            let Some(host) = guard.hosts.get(&session_id) else {
                return Err(BrokerError::Runtime(
                    "PendingIntent creator host unavailable".to_owned(),
                ));
            };
            if host.is_closed() || &host.identity != caller {
                return Err(BrokerError::Runtime(
                    "PendingIntent creator host unavailable".to_owned(),
                ));
            }
            Arc::clone(host)
        };
        let mut payload = Vec::with_capacity(LIVE_PREFIX.len() + 64 + 1 + 64);
        payload.extend_from_slice(LIVE_PREFIX);
        payload.extend_from_slice(host.nonce.as_bytes());
        payload.push(b':');
        payload.extend_from_slice(snapshot.as_bytes());
        PendingIntentStore::new(&self.registry).obtain(
            i64::from(caller.uid),
            &caller.sha256,
            kind,
            request_code,
            identity_bytes,
            &payload,
            flags,
        )
    }

    pub fn references(&self, session_id: u64, identity: &Identity) -> Result<Vec<String>> {
        let (host, active_vals) = {
            let guard = self
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("PendingIntent lock poisoned".to_owned()))?;
            let Some(host) = guard.hosts.get(&session_id) else {
                return Err(BrokerError::Runtime(
                    "PendingIntent creator host unavailable".to_owned(),
                ));
            };
            if host.is_closed() || &host.identity != identity {
                return Err(BrokerError::Runtime(
                    "PendingIntent creator host unavailable".to_owned(),
                ));
            }
            (
                Arc::clone(host),
                guard.active_payloads.values().cloned().collect::<Vec<_>>(),
            )
        };

        let db_payloads: Vec<Vec<u8>> = self
            .registry
            .with_tx(|tx| {
                check_caller_tx(tx, i64::from(identity.uid), &identity.sha256)
                    .map_err(to_reg_err)?;
                let mut stmt = tx.prepare(
                    "SELECT payload FROM pending_intent_tokens WHERE owner_uid=? AND owner_sha256=?",
                )?;
                let mut rows =
                    stmt.query(rusqlite::params![i64::from(identity.uid), &identity.sha256])?;
                let mut out = Vec::new();
                while let Some(row) = rows.next()? {
                    out.push(row.get::<_, Vec<u8>>(0)?);
                }
                Ok(out)
            })
            .map_err(from_reg_err)?;

        let mut refs = BTreeSet::new();
        for payload in db_payloads.into_iter().chain(active_vals) {
            if let Ok(Some((nonce, snap))) = parse_live_reference(&payload)
                && nonce.as_str() == host.nonce
            {
                refs.insert(snap.into_inner());
            }
        }
        if refs.len() > MAX_REFERENCES {
            return Err(BrokerError::Runtime(
                "PendingIntent snapshot reference limit".to_owned(),
            ));
        }
        Ok(refs.into_iter().collect())
    }

    pub fn revoke(&self, session_id: u64) {
        let host = self
            .state
            .lock()
            .ok()
            .and_then(|mut g| g.hosts.remove(&session_id));
        if let Some(h) = host {
            h.close();
        }
    }

    pub fn send(
        &self,
        handle: &tokio::runtime::Handle,
        identity: &Identity,
        token: &str,
        fill: Option<Vec<u8>>,
    ) -> Result<StdUnixStream> {
        if let Some(ref bytes) = fill
            && (bytes.is_empty() || bytes.len() > FILL_LIMIT)
        {
            return Err(BrokerError::InvalidArgument(
                "PendingIntent fill-in limit".to_owned(),
            ));
        }
        let store = PendingIntentStore::new(&self.registry);
        let rec = store.resolve_with_payload(i64::from(identity.uid), &identity.sha256, token)?;
        let facts = rec.facts;
        let reference = parse_live_reference(&rec.payload)
            .map_err(|e| BrokerError::InvalidArgument(e.to_string()))?;

        let (result_sock, client_sock) = socketpair_cloexec()?;
        let result_shutdown = crate::ipc::dup_std_stream(&result_sock)?;
        let _rt = handle.enter();
        let tokio_result = into_tokio_stream(result_sock)?;
        let delivery_id = self.next_delivery_id.fetch_add(1, Ordering::Relaxed);

        let host = {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("PendingIntent lock poisoned".to_owned()))?;
            if guard.closed || guard.active_tasks.len() >= MAX_CONCURRENT_SENDS {
                return Err(BrokerError::Runtime(
                    "PendingIntent dispatch capacity unavailable".to_owned(),
                ));
            }
            let found = guard
                .hosts
                .values()
                .find(|item| {
                    !item.is_closed()
                        && item.identity.uid == facts.uid.get()
                        && item.identity.sha256 == facts.sha256.as_str()
                        && reference
                            .as_ref()
                            .is_none_or(|(nonce, _)| nonce.as_str() == item.nonce)
                })
                .cloned();
            let Some(host) = found else {
                return Err(BrokerError::Runtime(
                    "PendingIntent creator process is not available".to_owned(),
                ));
            };
            guard.active_results.insert(delivery_id, result_shutdown);
            host
        };

        let registry = self.registry.clone();
        let state = Arc::clone(&self.state);
        let delivery_done = Arc::clone(&self.delivery_done);
        let caller = identity.clone();
        let tok = token.to_owned();

        let task = handle.spawn(async move {
            let outcome =
                Self::deliver_async(&registry, &state, delivery_id, &host, &caller, &tok, fill)
                    .await;

            if write_packet_async(&tokio_result, &outcome, &[])
                .await
                .is_ok()
            {
                let _ = read_packet_async(&tokio_result, Some(Duration::from_secs(10)), 0).await;
            }
            shutdown_fd(tokio_result.as_fd());
            drop(tokio_result);

            if let Ok(mut guard) = state.lock() {
                guard.active_payloads.remove(&delivery_id);
                guard.active_results.remove(&delivery_id);
                guard.active_tasks.remove(&delivery_id);
            }
            delivery_done.notify_waiters();
        });

        if let Ok(mut guard) = self.state.lock() {
            guard.active_tasks.insert(delivery_id, task);
        }
        Ok(client_sock)
    }

    async fn deliver_async(
        registry: &PackageRegistry,
        state: &Arc<std::sync::Mutex<DispatchState>>,
        delivery_id: u64,
        host: &Arc<LiveHost>,
        caller: &Identity,
        token: &str,
        fill: Option<Vec<u8>>,
    ) -> Value {
        let mut claimed = false;
        let res: Result<()> = async {
            let _admission =
                tokio::time::timeout(Duration::from_secs(10), host.admission_lock.lock())
                    .await
                    .map_err(|_| {
                        BrokerError::Runtime("PendingIntent creator queue deadline".to_owned())
                    })?;
            if host.is_closed() {
                return Err(BrokerError::Runtime(
                    "PendingIntent creator process disconnected".to_owned(),
                ));
            }
            let reg_lease = registry.clone();
            let h_pkg = host.identity.package.clone();
            let h_sha = host.identity.sha256.clone();
            let _lease = tokio::task::spawn_blocking(move || reg_lease.lease(&h_pkg, &h_sha))
                .await
                .map_err(|e| BrokerError::Runtime(e.to_string()))??;

            let snapshot = {
                let reg_claim = registry.clone();
                let c_uid = i64::from(caller.uid);
                let c_sha = caller.sha256.clone();
                let tok_s = token.to_owned();
                let host_nonce = host.nonce.clone();
                let state_claim = Arc::clone(state);

                tokio::task::spawn_blocking(move || -> Result<PendingIntentRecord> {
                    let mut guard = state_claim.lock().map_err(|_| {
                        BrokerError::Runtime("PendingIntent lock poisoned".to_owned())
                    })?;
                    let store = PendingIntentStore::new(&reg_claim);
                    let pre = store.resolve_with_payload(c_uid, &c_sha, &tok_s)?;
                    if let Some((nonce, _)) = parse_live_reference(&pre.payload)
                        .map_err(|e| BrokerError::InvalidArgument(e.to_string()))?
                        && nonce.as_str() != host_nonce
                    {
                        return Err(BrokerError::Runtime(
                            "PendingIntent creator session changed".to_owned(),
                        ));
                    }
                    let snap = store.claim_send(c_uid, &c_sha, &tok_s)?;
                    guard
                        .active_payloads
                        .insert(delivery_id, snap.payload.clone());
                    Ok(snap)
                })
                .await
                .map_err(|e| BrokerError::Runtime(e.to_string()))??
            };

            claimed = true;
            if let Some((nonce, _)) = parse_live_reference(&snapshot.payload)
                .map_err(|e| BrokerError::InvalidArgument(e.to_string()))?
                && nonce.as_str() != host.nonce
            {
                return Err(BrokerError::Runtime(
                    "PendingIntent creator session changed during claim".to_owned(),
                ));
            }

            let payload_b64 = base64::encode(&snapshot.payload);
            let deliver_pkt = json!({
                "op": "pending_intent_deliver",
                "token": snapshot.facts.token.as_str(),
                "package": snapshot.facts.package,
                "uid": snapshot.facts.uid.get(),
                "sha256": snapshot.facts.sha256.as_str(),
                "kind": snapshot.facts.kind,
                "flags": snapshot.facts.flags,
                "payload": payload_b64,
            });
            write_packet_async(&host.channel, &deliver_pkt, &[]).await?;

            let fill_val = match fill {
                Some(ref bytes) if (snapshot.facts.flags & FLAG_IMMUTABLE) == 0 => {
                    Value::String(base64::encode(bytes))
                }
                _ => Value::Null,
            };
            write_packet_async(&host.channel, &json!({"fill": fill_val}), &[]).await?;

            let (reply, _) =
                read_packet_async(&host.channel, Some(Duration::from_secs(10)), 0).await?;
            if reply != json!({"ok": true}) {
                return Err(BrokerError::Runtime(
                    "PendingIntent creator did not acknowledge delivery".to_owned(),
                ));
            }
            Ok(())
        }
        .await;

        match res {
            Ok(()) => json!({"ok": true}),
            Err(BrokerError::CanceledToken(_)) => {
                json!({"ok": false, "canceled": true, "uncertain": false})
            }
            Err(_) => {
                if claimed {
                    host.close();
                }
                json!({"ok": false, "canceled": false, "uncertain": claimed})
            }
        }
    }

    pub async fn close(&self) -> Result<()> {
        let (hosts, results, tasks) = {
            let mut guard = self
                .state
                .lock()
                .map_err(|_| BrokerError::Runtime("PendingIntent lock poisoned".to_owned()))?;
            guard.closed = true;
            let hosts: Vec<Arc<LiveHost>> = guard.hosts.drain().map(|(_, v)| v).collect();
            let results: Vec<StdUnixStream> =
                guard.active_results.drain().map(|(_, v)| v).collect();
            let tasks: Vec<JoinHandle<()>> = guard.active_tasks.drain().map(|(_, v)| v).collect();
            (hosts, results, tasks)
        };
        for host in hosts {
            host.close();
        }
        for res in results {
            shutdown_fd(res.as_fd());
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
        for task in tasks {
            let rem = deadline.saturating_duration_since(tokio::time::Instant::now());
            if tokio::time::timeout(rem, task).await.is_err() {
                return Err(BrokerError::Runtime(
                    "PendingIntent dispatch did not stop".to_owned(),
                ));
            }
        }
        Ok(())
    }
}
