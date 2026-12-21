// SPDX-License-Identifier: GPL-3.0-only
//! `HostSession`, `host_control`, `ProcessControl`, `foreground_admission`, and `app_worker`.

pub mod admission;
pub mod app_worker;
pub mod error;
pub mod host_control;
pub mod host_session;
pub mod launch_handle;
mod launch_policy;
pub mod process_control;
pub mod service_worker;

pub use admission::{AdmissionBroker, AdmissionJobDispatch, reserve_broker, reserve_with};
pub use app_worker::{WorkerRuntimePaths, run_app_worker};
pub use error::{Result, SessionError};
pub use host_control::{HostControlOps, IdentityReplyInfo, StartInfo, serve, serve_with};
pub use host_session::{HostSession, HostSessionInner};
pub use launch_handle::{
    ChildLaunchHandle, CompletionRecord, HostSessionOptions, LaunchHandle, MAX_COMPLETED_BACKLOG,
    MAX_HOST_APPS, SCRUBBED_SESSION_ENV, SessionResult, WorkerLaunchRequest, WorkerLauncherFn,
    session_exit_status,
};
pub use process_control::{
    ProcessControl, ProcessController, supervise_process, supervise_process_with,
};
pub use service_worker::{
    RustWorkerSpawner, run_job_worker, run_receiver_worker, run_service_worker,
};
