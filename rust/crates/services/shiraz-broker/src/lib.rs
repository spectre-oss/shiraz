// SPDX-License-Identifier: GPL-3.0-only
//! Async `ServiceBroker` (~60 ops), `JobScheduler`, `SyncScheduler`, `AccountStore`,
//! `PendingIntent`, and broadcast `Receivers`.

pub mod accounts;
pub mod dispatch;
pub mod error;
pub mod install;
pub mod ipc;
pub mod jobs;
pub mod pending_intent;
pub mod receivers;
pub mod server;
pub mod services;
pub mod sync;

pub use error::{BrokerError, Result};
pub use ipc::Identity;
pub use server::{ActivityLauncher, BrokerOptions, ProcessTerminator, ServiceBroker};
pub use services::{
    CommandWorkerSpawner, WorkerHandle, WorkerSpawnSpec, WorkerSpawner,
    isolated_service_process_name, resolve_service_process_name,
};
