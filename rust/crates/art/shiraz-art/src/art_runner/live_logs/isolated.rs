// SPDX-License-Identifier: GPL-3.0-only
//! Standalone isolated apps own a session. Terminate any native children
//! before reaping the leader, while its PID still pins the group identity.

use super::exit_code_from_status;
use crate::{ArtError, Result};
use rustix::io::{Errno, retry_on_intr};
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

pub(super) fn configure(cmd: &mut Command, command: &[String]) -> bool {
    if command.get(2).map(String::as_str) != Some("--private-root")
        || !matches!(
            command.get(4).map(String::as_str),
            Some("--socket-pairs-only" | "--isolated-network")
        )
    {
        return false;
    }
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: Runs between fork and exec. Only async-signal-safe functions
    // and a raw Linux prctl syscall with integer arguments are used. Check
    // for parent death during the fork-to-prctl window as well.
    unsafe {
        cmd.pre_exec(move || {
            if libc::setsid() == -1
                || libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) == -1
            {
                return Err(std::io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
    true
}

pub(super) fn wait(child: &mut Child, timeout: Option<Duration>) -> Result<i32> {
    let pid = Pid::from_child(child);
    let mut options = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
    if timeout.is_some() {
        options |= WaitIdOptions::NOHANG;
    }
    let start = Instant::now();
    let result = loop {
        match retry_on_intr(|| waitid(WaitId::Pid(pid), options)) {
            Ok(Some(_)) => break Ok(()),
            Ok(None) => {
                if let Some(limit) = timeout {
                    let left = limit.saturating_sub(start.elapsed());
                    if left.is_zero() {
                        break Err(ArtError::Timeout("Activity timed out".to_owned()));
                    }
                    std::thread::sleep(left.min(Duration::from_millis(10)));
                }
            }
            // Never send a group signal if the leader was already reaped.
            Err(Errno::CHILD) => return Err(std::io::Error::from(Errno::CHILD).into()),
            Err(err) => break Err(std::io::Error::from(err).into()),
        }
    };

    let cleanup = kill_process_group(pid, Signal::KILL);
    if cleanup.is_err() && result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    result?;
    if let Err(err) = cleanup
        && err != Errno::SRCH
    {
        return Err(std::io::Error::from(err).into());
    }
    Ok(exit_code_from_status(status))
}
