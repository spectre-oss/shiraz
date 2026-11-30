// SPDX-License-Identifier: GPL-3.0-only
//! Windows Win32 Job Object + `CreateRestrictedToken(DISABLE_MAX_PRIVILEGE)` adapter.

use shiraz_types::SandboxPolicy;

use crate::error::{Result, SandboxError};
use crate::policy::{
    WindowsJobObjectConfig, WindowsRestrictedTokenConfig, WindowsSandboxPlan, dedup_preserve_order,
};

/// Builds Win32 Job Object + Restricted Token isolation parameters matching `sandbox.py:214-238`.
pub fn build_windows_sandbox_config(policy: &SandboxPolicy) -> WindowsSandboxPlan {
    let mut rw_raw = Vec::with_capacity(2 + policy.extra_read_write_paths.len());
    rw_raw.push(policy.data_dir.clone());
    rw_raw.push(policy.cache_dir.clone());
    rw_raw.extend(policy.extra_read_write_paths.iter().cloned());

    WindowsSandboxPlan {
        allow_network: policy.allow_network,
        backend: "job-object-restricted-token".to_owned(),
        job_object: WindowsJobObjectConfig {
            active_process_limit: policy.max_processes,
            kill_on_job_close: true,
            process_memory_limit_bytes: policy.memory_limit_mb.saturating_mul(1024 * 1024),
            ui_restrictions: vec![
                "JOB_OBJECT_UILIMIT_DESKTOP".to_owned(),
                "JOB_OBJECT_UILIMIT_DISPLAYSETTINGS".to_owned(),
                "JOB_OBJECT_UILIMIT_EXITWINDOWS".to_owned(),
                "JOB_OBJECT_UILIMIT_GLOBALATOMS".to_owned(),
                "JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS".to_owned(),
            ],
        },
        restricted_token: WindowsRestrictedTokenConfig {
            disable_max_privilege: true,
        },
        writable_directories: dedup_preserve_order(rw_raw),
    }
}

#[cfg(not(windows))]
pub fn create_job_and_assign(
    _process_handle: usize,
    _config: &WindowsJobObjectConfig,
) -> Result<usize> {
    Err(SandboxError::UnsupportedPlatform(
        "Win32 Job Objects are only supported on Windows".to_owned(),
    ))
}

#[cfg(not(windows))]
pub fn is_process_in_windows_job(_process_handle: usize, _job_handle: usize) -> bool {
    false
}

#[cfg(not(windows))]
pub fn create_restricted_token_disable_max_privilege() -> Result<usize> {
    Err(SandboxError::UnsupportedPlatform(
        "Win32 CreateRestrictedToken is only supported on Windows".to_owned(),
    ))
}

#[cfg(windows)]
pub use win32_impl::{
    create_job_and_assign, create_restricted_token_disable_max_privilege, is_process_in_windows_job,
};

#[cfg(windows)]
mod win32_impl {
    use std::ffi::c_void;

    use crate::error::{Result, SandboxError};
    use crate::policy::WindowsJobObjectConfig;

    type Handle = *mut c_void;
    type Bool = i32;

    const JOB_OBJECT_LIMIT_ACTIVE_PROCESS: u32 = 0x0000_0008;
    const JOB_OBJECT_LIMIT_PROCESS_MEMORY: u32 = 0x0000_0100;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
    const JOB_OBJECT_INFO_BASIC_UI_RESTRICTIONS: i32 = 4;
    const JOB_OBJECT_INFO_EXTENDED_LIMIT: i32 = 9;

    const TOKEN_DUPLICATE: u32 = 0x0002;
    const TOKEN_QUERY: u32 = 0x0008;
    const TOKEN_ASSIGN_PRIMARY: u32 = 0x0001;
    const DISABLE_MAX_PRIVILEGE: u32 = 0x1;

    #[repr(C)]
    #[derive(Default)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct JobObjectBasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct JobObjectExtendedLimitInformation {
        basic_limit_information: JobObjectBasicLimitInformation,
        io_info: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    #[repr(C)]
    struct JobObjectBasicUiRestrictions {
        ui_restrictions_class: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(lp_job_attributes: *const c_void, lp_name: *const u16) -> Handle;
        fn SetInformationJobObject(
            h_job: Handle,
            job_object_info_class: i32,
            lp_job_object_info: *const c_void,
            cb_job_object_info_length: u32,
        ) -> Bool;
        fn AssignProcessToJobObject(h_job: Handle, h_process: Handle) -> Bool;
        fn IsProcessInJob(process_handle: Handle, job_handle: Handle, result: *mut Bool) -> Bool;
        fn CloseHandle(h_object: Handle) -> Bool;
        fn GetCurrentProcess() -> Handle;
        fn GetLastError() -> u32;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(
            process_handle: Handle,
            desired_access: u32,
            token_handle: *mut Handle,
        ) -> Bool;
        fn CreateRestrictedToken(
            existing_token_handle: Handle,
            flags: u32,
            disable_sid_count: u32,
            sids_to_disable: *const c_void,
            delete_privilege_count: u32,
            privileges_to_delete: *const c_void,
            restricted_sid_count: u32,
            sids_to_restrict: *const c_void,
            new_token_handle: *mut Handle,
        ) -> Bool;
    }

    struct OwnedWinHandle(Handle);

    impl Drop for OwnedWinHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: `self.0` is an owned Win32 HANDLE closed exactly once on drop.
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
    }

    fn ui_limit_mask(names: &[String]) -> u32 {
        let mut mask = 0u32;
        for name in names {
            mask |= match name.as_str() {
                "JOB_OBJECT_UILIMIT_HANDLES" => 0x0000_0001,
                "JOB_OBJECT_UILIMIT_READCLIPBOARD" => 0x0000_0002,
                "JOB_OBJECT_UILIMIT_WRITECLIPBOARD" => 0x0000_0004,
                "JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS" => 0x0000_0008,
                "JOB_OBJECT_UILIMIT_DISPLAYSETTINGS" => 0x0000_0010,
                "JOB_OBJECT_UILIMIT_GLOBALATOMS" => 0x0000_0020,
                "JOB_OBJECT_UILIMIT_DESKTOP" => 0x0000_0040,
                "JOB_OBJECT_UILIMIT_EXITWINDOWS" => 0x0000_0080,
                _ => 0,
            };
        }
        mask
    }

    pub fn create_job_and_assign(
        process_handle: usize,
        config: &WindowsJobObjectConfig,
    ) -> Result<usize> {
        // SAFETY: Passing NULL security attributes and NULL name creates an anonymous Job Object.
        let raw_job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw_job.is_null() {
            // SAFETY: Thread-local Win32 last-error query takes no pointers.
            let code = unsafe { GetLastError() };
            return Err(SandboxError::Win32 {
                errno: code,
                message: format!("CreateJobObjectW failed: {code}"),
            });
        }
        let job = OwnedWinHandle(raw_job);

        let mut ext = JobObjectExtendedLimitInformation::default();
        let mut flags = 0u32;
        if config.kill_on_job_close {
            flags |= JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        }
        if config.active_process_limit > 0 {
            flags |= JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
            ext.basic_limit_information.active_process_limit = config.active_process_limit;
        }
        if config.process_memory_limit_bytes > 0 {
            flags |= JOB_OBJECT_LIMIT_PROCESS_MEMORY;
            ext.process_memory_limit = config.process_memory_limit_bytes as usize;
        }
        ext.basic_limit_information.limit_flags = flags;

        // SAFETY: `job.0` is valid and `&ext` matches `size_of::<JobObjectExtendedLimitInformation>()`.
        let ok_ext = unsafe {
            SetInformationJobObject(
                job.0,
                JOB_OBJECT_INFO_EXTENDED_LIMIT,
                (&ext as *const JobObjectExtendedLimitInformation).cast(),
                std::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
            )
        };
        if ok_ext == 0 {
            // SAFETY: Thread-local Win32 last-error query.
            let code = unsafe { GetLastError() };
            return Err(SandboxError::Win32 {
                errno: code,
                message: format!("SetInformationJobObject(ExtendedLimit) failed: {code}"),
            });
        }

        let ui_mask = ui_limit_mask(&config.ui_restrictions);
        if ui_mask != 0 {
            let ui = JobObjectBasicUiRestrictions {
                ui_restrictions_class: ui_mask,
            };
            // SAFETY: `job.0` is valid and `&ui` matches `size_of::<JobObjectBasicUiRestrictions>()`.
            let ok_ui = unsafe {
                SetInformationJobObject(
                    job.0,
                    JOB_OBJECT_INFO_BASIC_UI_RESTRICTIONS,
                    (&ui as *const JobObjectBasicUiRestrictions).cast(),
                    std::mem::size_of::<JobObjectBasicUiRestrictions>() as u32,
                )
            };
            if ok_ui == 0 {
                // SAFETY: Thread-local Win32 last-error query.
                let code = unsafe { GetLastError() };
                return Err(SandboxError::Win32 {
                    errno: code,
                    message: format!("SetInformationJobObject(UIRestrictions) failed: {code}"),
                });
            }
        }

        // SAFETY: Caller provides a valid Win32 process HANDLE; `job.0` is a valid Job Object.
        let ok_assign = unsafe { AssignProcessToJobObject(job.0, process_handle as Handle) };
        if ok_assign == 0 {
            // SAFETY: Thread-local Win32 last-error query.
            let code = unsafe { GetLastError() };
            return Err(SandboxError::Win32 {
                errno: code,
                message: format!("AssignProcessToJobObject failed: {code}"),
            });
        }

        let handle_out = job.0 as usize;
        std::mem::forget(job);
        Ok(handle_out)
    }

    pub fn is_process_in_windows_job(process_handle: usize, job_handle: usize) -> bool {
        let mut inside: Bool = 0;
        // SAFETY: `inside` is an initialized stack `i32` valid for the duration of `IsProcessInJob`.
        let ok = unsafe {
            IsProcessInJob(
                process_handle as Handle,
                job_handle as Handle,
                &mut inside as *mut Bool,
            )
        };
        ok != 0 && inside != 0
    }

    pub fn create_restricted_token_disable_max_privilege() -> Result<usize> {
        let mut raw_token: Handle = std::ptr::null_mut();
        // SAFETY: `GetCurrentProcess()` returns a valid pseudo-handle and `raw_token` is valid.
        let ok_open = unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY,
                &mut raw_token as *mut Handle,
            )
        };
        if ok_open == 0 {
            // SAFETY: Thread-local Win32 last-error query.
            let code = unsafe { GetLastError() };
            return Err(SandboxError::Win32 {
                errno: code,
                message: format!("OpenProcessToken failed: {code}"),
            });
        }
        let token = OwnedWinHandle(raw_token);
        let mut restricted: Handle = std::ptr::null_mut();
        // SAFETY: `token.0` is an open process token and `restricted` is an initialized out pointer.
        let ok_restrict = unsafe {
            CreateRestrictedToken(
                token.0,
                DISABLE_MAX_PRIVILEGE,
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
                0,
                std::ptr::null(),
                &mut restricted as *mut Handle,
            )
        };
        if ok_restrict == 0 {
            // SAFETY: Thread-local Win32 last-error query.
            let code = unsafe { GetLastError() };
            return Err(SandboxError::Win32 {
                errno: code,
                message: format!("CreateRestrictedToken failed: {code}"),
            });
        }
        Ok(restricted as usize)
    }
}
