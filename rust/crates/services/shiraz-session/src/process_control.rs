// SPDX-License-Identifier: GPL-3.0-only
//! Private host-to-worker process control, never inherited by APK/ART processes
//! (`src/shiraz/process_control.py`).

use std::io::{Read, Write};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rustix::net::{Shutdown, shutdown};
use shiraz_art::DirectProcessControl;
use shiraz_wire::process_ctl::{KILL_COMMAND, PidReportBuffer, encode_pid_report};

use crate::error::{Result, SessionError};

/// Host-side non-blocking `ProcessControl` client reading 4-byte BE PID and sending `b'K'`.
#[derive(Debug)]
pub struct ProcessControl {
    channel: Option<StdUnixStream>,
    buffer: PidReportBuffer,
    group_termination_requested: Arc<AtomicBool>,
}

impl ProcessControl {
    pub fn new(channel: StdUnixStream) -> Result<Self> {
        channel.set_nonblocking(true)?;
        Ok(Self {
            channel: Some(channel),
            buffer: PidReportBuffer::new(),
            group_termination_requested: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn reported_pid(&mut self) -> Result<Option<u32>> {
        if self.buffer.is_ended() {
            return Ok(None);
        }
        if let Some(pid) = self.buffer.pid() {
            return Ok(Some(pid));
        }
        while self.buffer.pid().is_none() && !self.buffer.is_ended() {
            let Some(ref mut ch) = self.channel else {
                self.buffer.mark_ended();
                return Ok(None);
            };
            let mut chunk = [0u8; 4];
            match ch.read(&mut chunk) {
                Ok(0) => {
                    self.buffer.mark_ended();
                    return Ok(None);
                }
                Ok(n) => {
                    if let Some(pid) = self.buffer.push(&chunk[..n])? {
                        return Ok(Some(pid));
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => return Ok(None),
                Err(_) => {
                    self.buffer.mark_ended();
                    return Ok(None);
                }
            }
        }
        Ok(self.buffer.pid())
    }

    pub fn group_termination_requested(&self) -> bool {
        self.group_termination_requested.load(Ordering::Acquire)
    }

    pub fn terminate(&mut self, expected_pid: u32) -> Result<()> {
        if self.reported_pid()? != Some(expected_pid) {
            return Err(SessionError::Permission(
                "Process identity unavailable or changed".to_owned(),
            ));
        }
        self.group_termination_requested
            .store(true, Ordering::Release);
        let write_res = match self.channel.as_mut() {
            Some(ch) => {
                // Temporarily ensure write completes or fails cleanly even on non-blocking stream.
                let _ = ch.set_nonblocking(false);
                let res = ch.write_all(&[KILL_COMMAND]).and_then(|()| ch.flush());
                let _ = ch.set_nonblocking(true);
                res
            }
            None => Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "Process control channel closed",
            )),
        };
        if let Err(err) = write_res {
            self.group_termination_requested
                .store(false, Ordering::Release);
            return Err(SessionError::Io(err));
        }
        Ok(())
    }

    pub fn close(&mut self) {
        self.buffer.mark_ended();
        self.channel = None;
    }
}

/// Unified process controller supporting both worker `ProcessControl` and direct ART
/// `DirectProcessControl`.
#[derive(Debug)]
pub enum ProcessController {
    Worker {
        ctrl: Mutex<ProcessControl>,
        termination_flag: Arc<AtomicBool>,
    },
    Direct(Arc<DirectProcessControl>),
}

impl ProcessController {
    pub fn from_worker(ctrl: ProcessControl) -> Self {
        let termination_flag = Arc::clone(&ctrl.group_termination_requested);
        Self::Worker {
            ctrl: Mutex::new(ctrl),
            termination_flag,
        }
    }

    pub fn from_direct(ctrl: DirectProcessControl) -> Self {
        Self::Direct(Arc::new(ctrl))
    }

    pub fn reported_pid(&self) -> Result<Option<u32>> {
        match self {
            Self::Worker { ctrl, .. } => {
                let mut guard = ctrl
                    .lock()
                    .map_err(|_| SessionError::Runtime("ProcessControl lock poisoned".into()))?;
                guard.reported_pid()
            }
            Self::Direct(d) => Ok(d.reported_pid()),
        }
    }

    pub fn terminate(&self, expected_pid: u32) -> Result<()> {
        match self {
            Self::Worker { ctrl, .. } => {
                let mut guard = ctrl
                    .lock()
                    .map_err(|_| SessionError::Runtime("ProcessControl lock poisoned".into()))?;
                guard.terminate(expected_pid)
            }
            Self::Direct(d) => d.terminate(expected_pid).map_err(Into::into),
        }
    }

    pub fn group_termination_requested(&self) -> bool {
        match self {
            Self::Worker {
                termination_flag, ..
            } => termination_flag.load(Ordering::Acquire),
            Self::Direct(d) => d.group_termination_requested(),
        }
    }

    pub fn close(&self) {
        match self {
            Self::Worker { ctrl, .. } => {
                if let Ok(mut guard) = ctrl.lock() {
                    guard.close();
                }
            }
            Self::Direct(d) => d.close(),
        }
    }
}

/// Worker-side supervisor (`process_control.py:58-90`).
pub fn supervise_process<F, T>(channel: StdUnixStream, child_pid: u32, action: F) -> Result<T>
where
    F: FnOnce() -> Result<T>,
{
    supervise_process_with(channel, child_pid, true, action)
}

/// Worker-side supervisor with configurable dedicated-session check (for unit testing).
pub fn supervise_process_with<F, T>(
    mut channel: StdUnixStream,
    child_pid: u32,
    check_session: bool,
    action: F,
) -> Result<T>
where
    F: FnOnce() -> Result<T>,
{
    #[cfg(unix)]
    if check_session {
        use rustix::process::{getpgid, getpid, getsid};
        let pid = getpid();
        let sid_ok = getsid(None).is_ok_and(|sid| sid == pid);
        let pgrp_ok = getpgid(None).is_ok_and(|pgrp| pgrp == pid);
        if !sid_ok || !pgrp_ok {
            return Err(SessionError::Runtime(
                "Process control requires a dedicated worker session".to_owned(),
            ));
        }
    }

    let pid_bytes = encode_pid_report(child_pid)?;
    channel.set_nonblocking(false)?;
    channel.write_all(&pid_bytes)?;
    channel.flush()?;

    let mut listener_stream = channel.try_clone()?;
    let listener_done = Arc::new(AtomicBool::new(false));
    let done_clone = Arc::clone(&listener_done);

    let listener = std::thread::Builder::new()
        .name("shiraz-proc-ctl-listen".to_owned())
        .spawn(move || {
            let mut cmd = [0u8; 1];
            if let Ok(1) = listener_stream.read(&mut cmd)
                && cmd[0] == KILL_COMMAND
            {
                #[cfg(unix)]
                {
                    use rustix::process::{Signal, getpgid, kill_process_group};
                    if let Ok(pgid) = getpgid(None) {
                        let _ = kill_process_group(pgid, Signal::KILL);
                    }
                }
            }
            done_clone.store(true, Ordering::Release);
        })?;

    let action_res = action();

    let _ = shutdown(&channel, Shutdown::Both);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !listener_done.load(Ordering::Acquire) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    if !listener_done.load(Ordering::Acquire) {
        return Err(SessionError::Runtime(
            "Process control listener did not stop".to_owned(),
        ));
    }
    let _ = listener.join();
    action_res
}
