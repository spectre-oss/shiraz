// SPDX-License-Identifier: GPL-3.0-only
//! Thread-safe active native resource connection registry.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use crate::error::{ResourceError, Result};
use crate::types::{
    NewResourceLease, ResourceConnection, ResourceFilter, ResourceKind, ResourceKindSummary,
    ResourceState,
};

fn current_epoch_ms() -> u64 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or(0)
    }
    #[cfg(target_arch = "wasm32")]
    {
        0
    }
}

#[derive(Debug, Default)]
pub struct ResourceRegistry {
    connections: RwLock<BTreeMap<String, ResourceConnection>>,
    next_seq: AtomicU64,
}

impl ResourceRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn shared() -> Arc<Self> {
        Arc::new(Self::new())
    }

    pub fn register(&self, lease: NewResourceLease) -> Result<ResourceConnection> {
        let package = lease.package.trim();
        if package.is_empty() {
            return Err(ResourceError::InvalidArgument(
                "resource lease requires a non-empty package".to_owned(),
            ));
        }
        if lease.pid == 0 {
            return Err(ResourceError::InvalidArgument(
                "resource lease requires a non-zero pid".to_owned(),
            ));
        }
        let backend = lease.backend.trim();
        let backend = if backend.is_empty() {
            "unknown"
        } else {
            backend
        };
        let device = lease.device.trim();
        let device = if device.is_empty() { "default" } else { device };

        let seq = self.next_seq.fetch_add(1, Ordering::Relaxed) + 1;
        let id = format!("res-{}-{seq}", lease.kind.as_str());
        let now = current_epoch_ms();
        let conn = ResourceConnection {
            id: id.clone(),
            kind: lease.kind,
            package: package.to_owned(),
            pid: lease.pid,
            backend: backend.to_owned(),
            device: device.to_owned(),
            state: lease.state,
            opened_at_ms: now,
            last_active_ms: now,
            owner_tag: lease
                .owner_tag
                .map(|t| t.trim().to_owned())
                .filter(|t| !t.is_empty()),
        };

        let mut guard = self.connections.write().unwrap_or_else(|e| e.into_inner());
        guard.insert(id, conn.clone());
        Ok(conn)
    }

    pub fn update_state(&self, id: &str, state: ResourceState) -> Result<ResourceConnection> {
        let now = current_epoch_ms();
        let mut guard = self.connections.write().unwrap_or_else(|e| e.into_inner());
        let conn = guard
            .get_mut(id)
            .ok_or_else(|| ResourceError::NotFound(id.to_owned()))?;
        conn.state = state;
        conn.last_active_ms = now;
        Ok(conn.clone())
    }

    pub fn heartbeat(&self, id: &str) -> Result<ResourceConnection> {
        let now = current_epoch_ms();
        let mut guard = self.connections.write().unwrap_or_else(|e| e.into_inner());
        let conn = guard
            .get_mut(id)
            .ok_or_else(|| ResourceError::NotFound(id.to_owned()))?;
        conn.last_active_ms = now;
        Ok(conn.clone())
    }

    pub fn unregister(&self, id: &str) -> Option<ResourceConnection> {
        let mut guard = self.connections.write().unwrap_or_else(|e| e.into_inner());
        guard.remove(id)
    }

    pub fn unregister_by_pid(&self, pid: u32) -> Vec<ResourceConnection> {
        let mut guard = self.connections.write().unwrap_or_else(|e| e.into_inner());
        let ids: Vec<String> = guard
            .values()
            .filter(|c| c.pid == pid)
            .map(|c| c.id.clone())
            .collect();
        let mut removed = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(conn) = guard.remove(&id) {
                removed.push(conn);
            }
        }
        removed
    }

    pub fn unregister_by_package(&self, package: &str) -> Vec<ResourceConnection> {
        let mut guard = self.connections.write().unwrap_or_else(|e| e.into_inner());
        let ids: Vec<String> = guard
            .values()
            .filter(|c| c.package == package)
            .map(|c| c.id.clone())
            .collect();
        let mut removed = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(conn) = guard.remove(&id) {
                removed.push(conn);
            }
        }
        removed
    }

    pub fn get(&self, id: &str) -> Option<ResourceConnection> {
        let guard = self.connections.read().unwrap_or_else(|e| e.into_inner());
        guard.get(id).cloned()
    }

    pub fn list(&self, filter: &ResourceFilter) -> Vec<ResourceConnection> {
        let guard = self.connections.read().unwrap_or_else(|e| e.into_inner());
        let mut out: Vec<ResourceConnection> = guard
            .values()
            .filter(|c| filter.matches(c))
            .cloned()
            .collect();
        out.sort_by(|a, b| (a.opened_at_ms, &a.id).cmp(&(b.opened_at_ms, &b.id)));
        out
    }

    pub fn active_connections(&self) -> Vec<ResourceConnection> {
        let guard = self.connections.read().unwrap_or_else(|e| e.into_inner());
        let mut out: Vec<ResourceConnection> = guard
            .values()
            .filter(|c| c.state != ResourceState::Idle)
            .cloned()
            .collect();
        out.sort_by(|a, b| (a.opened_at_ms, &a.id).cmp(&(b.opened_at_ms, &b.id)));
        out
    }

    pub fn summary(&self, filter: &ResourceFilter) -> Vec<ResourceKindSummary> {
        let items = self.list(filter);
        let mut counts: BTreeMap<ResourceKind, (usize, usize, usize)> = BTreeMap::new();
        for item in items {
            let entry = counts.entry(item.kind).or_insert((0, 0, 0));
            match item.state {
                ResourceState::InUse => entry.0 += 1,
                ResourceState::Idle => entry.1 += 1,
                ResourceState::Stopping => entry.2 += 1,
            }
        }
        counts
            .into_iter()
            .map(|(kind, (in_use, idle, stopping))| ResourceKindSummary {
                kind,
                in_use,
                idle,
                stopping,
                total: in_use + idle + stopping,
            })
            .collect()
    }

    pub fn mark_stopping(&self, filter: &ResourceFilter) -> Vec<ResourceConnection> {
        let now = current_epoch_ms();
        let mut guard = self.connections.write().unwrap_or_else(|e| e.into_inner());
        let mut marked = Vec::new();
        for conn in guard.values_mut() {
            if filter.matches(conn) && conn.state != ResourceState::Idle {
                conn.state = ResourceState::Stopping;
                conn.last_active_ms = now;
                marked.push(conn.clone());
            }
        }
        marked.sort_by(|a, b| (a.opened_at_ms, &a.id).cmp(&(b.opened_at_ms, &b.id)));
        marked
    }

    pub fn finish_stop(&self, id: &str, remove: bool) -> Option<ResourceConnection> {
        let now = current_epoch_ms();
        let mut guard = self.connections.write().unwrap_or_else(|e| e.into_inner());
        if remove {
            return guard.remove(id);
        }
        let conn = guard.get_mut(id)?;
        conn.state = ResourceState::Idle;
        conn.last_active_ms = now;
        Some(conn.clone())
    }
}
