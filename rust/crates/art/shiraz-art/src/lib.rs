// SPDX-License-Identifier: GPL-3.0-only
//! ART launch command builder, runtime inputs, device profile, package session locks,
//! native payload extraction, failure diagnostics, and `WarmArtPool` (`SOCK_SEQPACKET` + `SCM_RIGHTS`).

#[cfg(target_os = "linux")]
mod app_identity;
pub mod art_command;
pub mod art_runner;
#[cfg(target_os = "linux")]
mod camera;
pub mod darwin;
pub mod diagnostics;
mod digitalis;
pub mod error;
#[cfg(target_os = "linux")]
mod file_picker;
mod managed_sdk;
pub use managed_sdk::{bundle_framework, prepare_aot_sdk};
#[cfg(target_os = "linux")]
mod media_channel;
#[cfg(target_os = "linux")]
mod microphone;
pub mod native_payload;
#[cfg(target_os = "linux")]
mod private_files;
pub mod profile;
mod proxy;
pub mod sdk_resources;
pub mod session_locks;
mod split_apks;
pub mod warm_pool;

pub use art_command::{
    BUNDLED_FONTS, DirectActivityOptions, DirectActivityRefOptions, JARS, LaunchCommandSpec,
    PreparedDirectActivity, RuntimeInputs, SENSITIVE_HOST_ENV, activity_process_name,
    art_execution_options, explicit_activity, launch_command, local_path, normalize_process_name,
    prepare_direct_activity, prepare_direct_activity_ref, runtime_inputs,
};
pub use art_runner::{
    JobRunOptions, LaunchTargetKind, ProcessObserver, ReceiverRunOptions, RunActivityOptions,
    ServiceRunOptions, art_sandbox_max_processes, run_activity, run_job, run_receiver, run_service,
    run_with_live_logs,
};
#[cfg(target_os = "linux")]
pub use camera::attach_camera;
pub use diagnostics::{
    LaunchEvidence, SandboxEvidence, failure_log_tail, missing_framework_class,
    missing_framework_method,
};
pub use error::{ArtError, Result};
#[cfg(target_os = "linux")]
pub use file_picker::attach_file_picker;
#[cfg(target_os = "linux")]
pub use microphone::attach_microphone;
pub use native_payload::{ExtractedNativeLib, RESERVED, extract_native};
pub use profile::{
    native_build_environment, profile_environment, read_version, selected_device_profile,
    selected_device_profile_for_abi, validate_device_profile, validate_device_profile_for_abi,
};
pub use session_locks::{
    PackageSessionGuard, PackageTimestamps, package_session, package_timestamps,
};
pub use warm_pool::{
    DirectProcessControl, StandbyCommandBuilder, StandbyCommandFn, WarmArtPool, WarmPoolHandoff,
    boost_process_big_cores, build_standby_command, build_standby_command_with_machine,
    detect_big_cpus, encode_handoff_payload, warm_pool_available,
};
