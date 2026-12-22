// SPDX-License-Identifier: GPL-3.0-only
//! A one-byte reply with at most one descriptor, shared by local capture channels.
#![forbid(unsafe_code)]

use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
use std::io::{self, IoSlice};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;

#[derive(Default)]
pub(crate) struct Response {
    pub status: u8,
    pub fd: Option<OwnedFd>,
}

impl Response {
    pub fn send(self, stream: &UnixStream) -> io::Result<()> {
        let mut data = [MaybeUninit::<u8>::uninit(); 64];
        let descriptors;
        let mut attachments = SendAncillaryBuffer::new(&mut data);
        if let Some(fd) = self.fd.as_ref() {
            descriptors = [fd.as_fd()];
            if !attachments.push(SendAncillaryMessage::ScmRights(&descriptors)) {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        let n = sendmsg(
            stream,
            &[IoSlice::new(&[self.status])],
            &mut attachments,
            SendFlags::NOSIGNAL,
        )?;
        if n != 1 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        Ok(())
    }
}
