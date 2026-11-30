// SPDX-License-Identifier: GPL-3.0-only
//! Shared resource DTOs, filter/lease requests, and capability descriptors.

use serde::{Deserialize, Serialize};
pub use shiraz_wire::daemon_ipc::{
    ResourceConnection, ResourceKind, ResourceKindSummary, ResourceState,
};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResourceFilter {
    pub connection_id: Option<String>,
    pub package: Option<String>,
    pub kind: Option<ResourceKind>,
    pub pid: Option<u32>,
    pub state: Option<ResourceState>,
}

impl ResourceFilter {
    pub fn matches(&self, conn: &ResourceConnection) -> bool {
        if let Some(ref cid) = self.connection_id
            && &conn.id != cid
        {
            return false;
        }
        if let Some(ref pkg) = self.package
            && &conn.package != pkg
        {
            return false;
        }
        if let Some(kind) = self.kind
            && conn.kind != kind
        {
            return false;
        }
        if let Some(pid) = self.pid
            && conn.pid != pid
        {
            return false;
        }
        if let Some(state) = self.state
            && conn.state != state
        {
            return false;
        }
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewResourceLease {
    pub kind: ResourceKind,
    pub package: String,
    pub pid: u32,
    pub backend: String,
    pub device: String,
    pub state: ResourceState,
    pub owner_tag: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendCapability {
    pub kind: ResourceKind,
    pub driver: String,
    pub supports_stop: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendCapabilities {
    pub backend: String,
    pub capabilities: Vec<BackendCapability>,
}

impl BackendCapabilities {
    pub fn supports(&self, kind: ResourceKind) -> bool {
        self.capabilities.iter().any(|cap| cap.kind == kind)
    }
}
