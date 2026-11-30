// SPDX-License-Identifier: GPL-3.0-only
//! Private parent-owned stdio control server (`protocol: 1`) for `HostSession`
//! (`src/shiraz/host_control.py`).

use std::io::{BufRead, Write};
use std::path::Path;

use serde_json::Value;
use shiraz_types::{LaunchId, LaunchSettings, Sha256, Uid};
use shiraz_wire::WireError;
use shiraz_wire::host_control::{
    ControlOp, ControlReply, HostIdentity, MAX_LINE_BYTES, READY_BANNER, Requester,
    decode_control_frame,
};

use crate::error::{Result, SessionError};
use crate::host_session::HostSession;
use crate::launch_handle::HostSessionOptions;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartInfo {
    pub pid: u32,
    pub launch_id: String,
    pub stdout: String,
    pub stderr: String,
    pub inbox: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdentityReplyInfo {
    pub found: bool,
    pub identity: Option<HostIdentity>,
    pub quiesced: bool,
}

/// Host control operations trait (implemented by `HostSession` and testable fake hosts).
pub trait HostControlOps {
    fn collect_events(&mut self) -> Result<Vec<Value>>;
    fn start_app(
        &mut self,
        package: &str,
        expected_sha256: &str,
        settings: &LaunchSettings,
        requester: Option<&Requester>,
    ) -> Result<StartInfo>;
    fn stop_app(&mut self, package: &str, launch_id: &str) -> Result<bool>;
    fn retire_app(
        &mut self,
        package: &str,
        expected_sha256: &str,
        expected_uid: u32,
    ) -> Result<bool>;
    fn quiesce_app(
        &mut self,
        package: &str,
        expected_sha256: &str,
        expected_uid: u32,
    ) -> Result<bool>;
    fn resume_app(
        &mut self,
        package: &str,
        expected_sha256: &str,
        expected_uid: u32,
    ) -> Result<bool>;
    fn identity_info(&mut self, package: &str) -> Result<IdentityReplyInfo>;
    fn running_packages(&mut self) -> Vec<String>;
    fn close_host(&mut self) -> Result<()>;
}

impl HostControlOps for HostSession {
    fn collect_events(&mut self) -> Result<Vec<Value>> {
        let events = self.collect()?;
        events
            .into_iter()
            .map(|ev| serde_json::to_value(ev).map_err(Into::into))
            .collect()
    }

    fn start_app(
        &mut self,
        package: &str,
        expected_sha256: &str,
        settings: &LaunchSettings,
        requester: Option<&Requester>,
    ) -> Result<StartInfo> {
        let launch_id = self.start(
            package,
            Some(expected_sha256),
            Some(settings.clone()),
            requester,
            None,
            None,
        )?;
        let (pid, work, inbox) = self
            .launch_info(&launch_id)
            .ok_or_else(|| SessionError::Runtime("Started launch disappeared".to_owned()))?;
        Ok(StartInfo {
            pid,
            launch_id,
            stdout: work.join("stdout.log").to_string_lossy().into_owned(),
            stderr: work.join("stderr.log").to_string_lossy().into_owned(),
            inbox: if self.has_library() {
                inbox.map(|p| p.to_string_lossy().into_owned())
            } else {
                None
            },
        })
    }

    fn stop_app(&mut self, package: &str, launch_id: &str) -> Result<bool> {
        self.stop(package, launch_id)
    }

    fn retire_app(
        &mut self,
        package: &str,
        expected_sha256: &str,
        expected_uid: u32,
    ) -> Result<bool> {
        self.retire(package, expected_sha256, expected_uid)
    }

    fn quiesce_app(
        &mut self,
        package: &str,
        expected_sha256: &str,
        expected_uid: u32,
    ) -> Result<bool> {
        self.quiesce(package, expected_sha256, expected_uid)
    }

    fn resume_app(
        &mut self,
        package: &str,
        expected_sha256: &str,
        expected_uid: u32,
    ) -> Result<bool> {
        self.resume(package, expected_sha256, expected_uid)
    }

    fn identity_info(&mut self, package: &str) -> Result<IdentityReplyInfo> {
        let (has_pending, is_quiesced) = {
            let guard = self
                .broker()
                .inner
                .state
                .lock()
                .map_err(|_| SessionError::Runtime("Broker lock poisoned".into()))?;
            (
                guard.has_pending_retirement_for(package),
                guard.quiesced.contains(package),
            )
        };
        if has_pending {
            return Err(SessionError::Runtime(
                "Package retirement cleanup is incomplete".to_owned(),
            ));
        }
        let identity = match self.registry().identity(package) {
            Ok(rec) => Some(HostIdentity {
                package: rec.package,
                uid: Uid::new(rec.uid)?,
                sha256: Sha256::parse(&rec.sha256)?,
            }),
            Err(shiraz_registry::RegistryError::Permission(_)) => None,
            Err(other) => return Err(other.into()),
        };
        Ok(IdentityReplyInfo {
            found: identity.is_some(),
            identity,
            quiesced: is_quiesced,
        })
    }

    fn running_packages(&mut self) -> Vec<String> {
        HostSession::running_packages(self)
    }

    fn close_host(&mut self) -> Result<()> {
        self.close()
    }
}

/// Serves `protocol: 1` control requests over `source`/`sink` for a new `HostSession`
/// (`host_control.py:22-157`).
pub fn serve<R: BufRead, W: Write>(
    registry: &Path,
    source: R,
    sink: W,
    opts: HostSessionOptions,
) -> Result<()> {
    let has_library = opts.library.is_some();
    let mut host = HostSession::new(registry, opts)?;
    host.enter()?;
    let res = serve_with(&mut host, has_library, source, sink);
    let _ = host.close();
    res
}

/// Serves `protocol: 1` control requests over `source`/`sink` against an existing `HostControlOps`.
pub fn serve_with<H: HostControlOps, R: BufRead, W: Write>(
    host: &mut H,
    has_library: bool,
    mut source: R,
    mut sink: W,
) -> Result<()> {
    sink.write_all(READY_BANNER.as_bytes())?;
    sink.flush()?;

    let mut line_buf: Vec<u8> = Vec::with_capacity(512);
    loop {
        line_buf.clear();
        let n = read_line_capped(&mut source, &mut line_buf, MAX_LINE_BYTES + 1)?;
        if n == 0 {
            return Ok(());
        }
        let op = match decode_control_frame(&line_buf) {
            Ok(op) => op,
            Err(WireError::InvalidControlFrame) => {
                let err_line = ControlReply::Error {
                    finished: None,
                    error: "Invalid control frame".to_owned(),
                }
                .encode_line()?;
                sink.write_all(&err_line)?;
                sink.flush()?;
                return Ok(());
            }
            Err(_) => {
                let err_line = ControlReply::Error {
                    finished: None,
                    error: "Invalid control request".to_owned(),
                }
                .encode_line()?;
                sink.write_all(&err_line)?;
                sink.flush()?;
                continue;
            }
        };

        let events = host.collect_events()?;
        let reply = match execute_op(host, has_library, op, events.clone()) {
            Ok((rep, should_exit)) => {
                let encoded = rep.encode_line()?;
                sink.write_all(&encoded)?;
                sink.flush()?;
                if should_exit {
                    return Ok(());
                }
                continue;
            }
            Err(err) => ControlReply::Error {
                finished: Some(events),
                error: err.to_string(),
            },
        };
        let encoded = reply.encode_line()?;
        sink.write_all(&encoded)?;
        sink.flush()?;
    }
}

fn execute_op<H: HostControlOps>(
    host: &mut H,
    has_library: bool,
    op: ControlOp,
    events: Vec<Value>,
) -> Result<(ControlReply, bool)> {
    match op {
        ControlOp::Start {
            package,
            sha256,
            requester,
            settings,
        } => {
            let info = host.start_app(&package, sha256.as_str(), &settings, requester.as_ref())?;
            let launch_id = LaunchId::parse(&info.launch_id)?;
            Ok((
                ControlReply::Start {
                    finished: events,
                    pid: info.pid,
                    launch_id,
                    stdout: info.stdout,
                    stderr: info.stderr,
                    inbox: if has_library { info.inbox } else { None },
                },
                false,
            ))
        }
        ControlOp::Stop { package, launch_id } => {
            let stopped = host.stop_app(&package, launch_id.as_str())?;
            Ok((
                ControlReply::Stop {
                    finished: events,
                    stopped,
                },
                false,
            ))
        }
        ControlOp::Retire {
            package,
            sha256,
            uid,
        } => {
            let retired = host.retire_app(&package, sha256.as_str(), uid.get())?;
            Ok((
                ControlReply::Retire {
                    finished: events,
                    retired,
                },
                false,
            ))
        }
        ControlOp::Quiesce {
            package,
            sha256,
            uid,
        } => {
            let quiesced = host.quiesce_app(&package, sha256.as_str(), uid.get())?;
            Ok((
                ControlReply::Quiesce {
                    finished: events,
                    quiesced,
                },
                false,
            ))
        }
        ControlOp::Resume {
            package,
            sha256,
            uid,
        } => {
            let resumed = host.resume_app(&package, sha256.as_str(), uid.get())?;
            Ok((
                ControlReply::Resume {
                    finished: events,
                    resumed,
                },
                false,
            ))
        }
        ControlOp::Identity { package } => {
            let info = host.identity_info(&package)?;
            Ok((
                ControlReply::Identity {
                    finished: events,
                    found: info.found,
                    identity: info.identity,
                    quiesced: info.quiesced,
                },
                false,
            ))
        }
        ControlOp::Status => Ok((
            ControlReply::Status {
                finished: events,
                running: host.running_packages(),
            },
            false,
        )),
        ControlOp::Shutdown => {
            host.close_host()?;
            Ok((ControlReply::Shutdown { finished: events }, true))
        }
    }
}

fn read_line_capped<R: BufRead>(reader: &mut R, out: &mut Vec<u8>, cap: usize) -> Result<usize> {
    let mut total = 0usize;
    while total < cap {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(total);
        }
        let max_take = cap - total;
        if let Some(nl_pos) = available.iter().take(max_take).position(|&b| b == b'\n') {
            let take = nl_pos + 1;
            out.extend_from_slice(&available[..take]);
            reader.consume(take);
            return Ok(total + take);
        }
        let take = available.len().min(max_take);
        out.extend_from_slice(&available[..take]);
        reader.consume(take);
        total += take;
        if total >= cap {
            return Ok(total);
        }
    }
    Ok(total)
}
