// SPDX-License-Identifier: GPL-3.0-only
//! Private host-to-worker process control wire codec (`process_control.py`).

use crate::error::{Result, WireError};

pub const KILL_COMMAND: u8 = b'K';

pub fn encode_pid_report(pid: u32) -> Result<[u8; 4]> {
    if pid == 0 || pid > i32::MAX as u32 {
        return Err(WireError::ProcessControl(format!(
            "Invalid trusted process PID: {pid}"
        )));
    }
    Ok(pid.to_be_bytes())
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PidReportBuffer {
    buf: [u8; 4],
    len: usize,
    pid: Option<u32>,
    ended: bool,
}

impl PidReportBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn mark_ended(&mut self) {
        self.ended = true;
    }

    pub fn is_ended(&self) -> bool {
        self.ended
    }

    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    pub fn push(&mut self, chunk: &[u8]) -> Result<Option<u32>> {
        if self.ended {
            return Ok(None);
        }
        if self.pid.is_some() {
            if !chunk.is_empty() {
                return Err(WireError::ProcessControl(
                    "Trailing bytes after PID report".to_owned(),
                ));
            }
            return Ok(self.pid);
        }
        if chunk.is_empty() {
            self.ended = true;
            return Ok(None);
        }
        if self.len + chunk.len() > 4 {
            return Err(WireError::ProcessControl(
                "PID report exceeds 4 bytes".to_owned(),
            ));
        }
        self.buf[self.len..self.len + chunk.len()].copy_from_slice(chunk);
        self.len += chunk.len();
        if self.len < 4 {
            return Ok(None);
        }
        let raw = u32::from_be_bytes(self.buf);
        if raw == 0 || raw > i32::MAX as u32 {
            return Err(WireError::ProcessControl(format!(
                "Invalid trusted process report: {raw}"
            )));
        }
        self.pid = Some(raw);
        Ok(self.pid)
    }
}
