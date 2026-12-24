// SPDX-License-Identifier: GPL-3.0-only
//! Run a guest process and drain its standard streams for the lifetime of ART.

use super::ProcessObserver;
use crate::{ArtError, Result};
use rustix::event::{PollFd, PollFlags, poll};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::{AsFd, RawFd};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
mod isolated;

/// Runs ART with live log forwarding to `work/{stdout,stderr}.log` (`runtime.py:112-172`).
#[allow(clippy::too_many_arguments)]
pub fn run_with_live_logs(
    command: &[String],
    cwd: &Path,
    env: &BTreeMap<String, String>,
    work: &Path,
    timeout: Option<Duration>,
    pass_fds: &[RawFd],
    process_observer: Option<&dyn ProcessObserver>,
    echo_logs_to_stdio: bool,
) -> Result<i32> {
    if command.is_empty() {
        return Err(ArtError::Format("Empty ART command".to_owned()));
    }
    let stdout_log_path = work.join("stdout.log");
    let stderr_log_path = work.join("stderr.log");
    use std::os::unix::fs::OpenOptionsExt;
    let mut log = File::options();
    log.write(true).truncate(true).create(true).mode(0o600);
    let stdout_log = log.open(&stdout_log_path)?;
    let stderr_log = log.open(&stderr_log_path)?;

    let mut cmd = Command::new(&command[0]);
    cmd.args(&command[1..])
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let fds: Vec<RawFd> = pass_fds.to_vec();
        // Also mark stray inheritable descriptors close-on-exec. The
        // private helper audits the result again after the exec boundary.
        #[cfg(target_os = "linux")]
        let close_on_exec: Vec<RawFd> = if command.get(2).is_some_and(|s| s == "--private-root") {
            std::fs::read_dir("/proc/self/fd")?
                .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
                .filter(|fd| *fd > 2 && !fds.contains(fd))
                .collect()
        } else {
            Vec::new()
        };
        #[cfg(not(target_os = "linux"))]
        let close_on_exec: Vec<RawFd> = Vec::new();
        let descriptors: Vec<_> = fds
            .into_iter()
            .map(|fd| (fd, true))
            .chain(close_on_exec.into_iter().map(|fd| (fd, false)))
            .collect();
        if !descriptors.is_empty() {
            // SAFETY: Runs post-fork, pre-exec. Only async-signal-safe fcntl
            // operations on an already collected list of descriptor numbers.
            unsafe {
                cmd.pre_exec(move || {
                    for &(fd, pass) in &descriptors {
                        let flags = libc::fcntl(fd, libc::F_GETFD);
                        if flags == -1 {
                            if !pass {
                                continue;
                            } // Already closed before fork.
                            return Err(std::io::Error::last_os_error());
                        }
                        let wanted = if pass {
                            flags & !libc::FD_CLOEXEC
                        } else {
                            flags | libc::FD_CLOEXEC
                        };
                        if flags != wanted && libc::fcntl(fd, libc::F_SETFD, wanted) == -1 {
                            return Err(std::io::Error::last_os_error());
                        }
                    }
                    Ok(())
                });
            }
        }
    }
    #[cfg(not(unix))]
    let _ = pass_fds;

    // A session observer already manages its own process group.
    #[cfg(target_os = "linux")]
    let own_group = process_observer.is_none() && isolated::configure(&mut cmd, command);
    let (done, finish) = std::io::pipe()?;
    let mut child = cmd.spawn()?;
    let pid = child.id();
    shiraz_platform::perf_boost::boost_process_big_cores(pid, Duration::from_secs(2));
    let _observer_guard = match process_observer {
        Some(obs) => match obs.on_spawn(pid) {
            Ok(g) => Some(g),
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(err);
            }
        },
        None => None,
    };

    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    std::thread::scope(|scope| {
        scope.spawn(|| pump_stream(stdout, stdout_log, true, echo_logs_to_stdio, &done));
        scope.spawn(|| pump_stream(stderr, stderr_log, false, echo_logs_to_stdio, &done));

        // Closing the writer wakes both readers, even if a descendant of
        // the original guest still has a copy of stdout or stderr.
        let _finish = finish;
        #[cfg(target_os = "linux")]
        if own_group {
            return isolated::wait(&mut child, timeout);
        }
        wait_child_with_timeout(&mut child, timeout)
    })
}

fn pump_stream(
    mut pipe: impl Read + AsFd,
    mut log_file: File,
    is_stdout: bool,
    echo_logs_to_stdio: bool,
    done: &std::io::PipeReader,
) {
    let mut buf = [0u8; 8192];
    let mut remaining = None;
    loop {
        if remaining.is_none() {
            let mut fds = [
                PollFd::new(&pipe, PollFlags::IN),
                PollFd::new(done, PollFlags::IN),
            ];
            if rustix::io::retry_on_intr(|| poll(&mut fds, None)).is_err() {
                break;
            }
            if !fds[1].revents().is_empty() {
                // Drain exactly the bytes already in the pipe. A surviving
                // writer cannot extend the wait by continually writing more.
                remaining = Some(rustix::io::ioctl_fionread(&pipe).unwrap_or(0));
            }
        }
        let count = remaining.unwrap_or(u64::MAX).min(buf.len() as u64) as usize;
        if count == 0 {
            break;
        }
        match pipe.read(&mut buf[..count]) {
            Ok(0) => break,
            Ok(n) => {
                if let Some(left) = &mut remaining {
                    *left -= n as u64;
                }
                let chunk = &buf[..n];
                let _ = log_file.write_all(chunk);
                let _ = log_file.flush();
                if echo_logs_to_stdio {
                    if is_stdout {
                        let mut out = std::io::stdout().lock();
                        let _ = out.write_all(chunk);
                        let _ = out.flush();
                    } else {
                        let mut err = std::io::stderr().lock();
                        let _ = err.write_all(chunk);
                        let _ = err.flush();
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

fn wait_child_with_timeout(child: &mut Child, timeout: Option<Duration>) -> Result<i32> {
    let Some(limit) = timeout else {
        let status = child.wait()?;
        return Ok(exit_code_from_status(status));
    };
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(exit_code_from_status(status));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(ArtError::Timeout("Activity timed out".to_owned()));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn exit_code_from_status(status: std::process::ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return -sig;
        }
    }
    1
}
