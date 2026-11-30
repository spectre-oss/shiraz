// SPDX-License-Identifier: GPL-3.0-only
//! Async and blocking `AF_UNIX` `1ZHS` + `SCM_RIGHTS` + `SO_PEERCRED` / `SO_PASSCRED` transport.

use std::fs::File;
use std::io::{IoSlice, IoSliceMut, Read as _};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream as StdUnixStream;
use std::time::Duration;

use rustix::io::{FdFlags, fcntl_dupfd_cloexec, fcntl_setfd};
use rustix::net::{
    RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, ReturnFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags, Shutdown, recvmsg, sendmsg, shutdown,
};
use serde_json::Value;
use shiraz_types::limits::{
    BROKER_DEADLINE_SECS, MAX_BROKER_DESCRIPTORS, MAX_FRAME, MAX_ZHS_BYTES,
};
use shiraz_wire::broker_1zhs::{self, HEADER_SIZE};
use shiraz_wire::json_strict;
use tokio::io::Interest;
use tokio::net::UnixStream as TokioUnixStream;
use tokio::time::Instant;

use crate::error::{BrokerError, Result, errno_to_io};

pub const DEFAULT_MAX_FRAME: usize = MAX_FRAME;
pub const MAX_PAYLOAD_BYTES: usize = MAX_ZHS_BYTES;
pub const FRAME_DEADLINE: Duration = Duration::from_secs(BROKER_DEADLINE_SECS);
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(BROKER_DEADLINE_SECS);

/// Authenticated session identity pinned by the trusted launcher (`service_broker.py:41`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub package: String,
    pub uid: u32,
    pub sha256: String,
    pub worker_id: Option<u64>,
    pub process_name: Option<String>,
}

/// Kernel peer credentials read via `SO_PEERCRED`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerCred {
    pub pid: Option<u32>,
    pub uid: u32,
    pub gid: u32,
}

/// Generates `byte_len * 2` lowercase hex characters from `/dev/urandom`.
pub fn random_hex(byte_len: usize) -> Result<String> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut file = File::open("/dev/urandom")?;
    let mut buf = vec![0u8; byte_len];
    file.read_exact(&mut buf)?;
    let mut out = String::with_capacity(byte_len * 2);
    for b in buf {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    Ok(out)
}

/// Generates a 32-character lowercase hex token (matching `uuid.uuid4().hex`).
pub fn random_hex_16() -> Result<String> {
    random_hex(16)
}

/// Generates a 64-character lowercase hex token (matching `secrets.token_hex(32)`).
pub fn random_hex_32() -> Result<String> {
    random_hex(32)
}

/// Validates a lowercase hex string of exact length `expected_len`.
pub fn is_lower_hex(s: &str, expected_len: usize) -> bool {
    s.len() == expected_len && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Enables `SO_PASSCRED` on Linux (`broker_wire` / `service_broker.py`).
pub fn setup_passcred<Fd: AsFd>(fd: Fd) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        rustix::net::sockopt::set_socket_passcred(fd, true).map_err(errno_to_io)?;
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = fd;
    }
    Ok(())
}

/// Queries `SO_PEERCRED` on Linux for a connected Unix stream socket.
pub fn peer_cred<Fd: AsFd>(fd: Fd) -> Result<PeerCred> {
    #[cfg(target_os = "linux")]
    {
        let cred = rustix::net::sockopt::socket_peercred(fd).map_err(errno_to_io)?;
        Ok(PeerCred {
            pid: u32::try_from(cred.pid.as_raw_nonzero().get()).ok(),
            uid: cred.uid.as_raw(),
            gid: cred.gid.as_raw(),
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = fd;
        Err(BrokerError::Runtime(
            "SO_PEERCRED is unavailable on this platform".to_owned(),
        ))
    }
}

/// Creates a connected `AF_UNIX` `SOCK_STREAM` pair with `FD_CLOEXEC` and `SO_PASSCRED` (Linux).
pub fn socketpair_cloexec() -> Result<(StdUnixStream, StdUnixStream)> {
    let (a, b) = StdUnixStream::pair()?;
    fcntl_setfd(&a, FdFlags::CLOEXEC).map_err(errno_to_io)?;
    fcntl_setfd(&b, FdFlags::CLOEXEC).map_err(errno_to_io)?;
    setup_passcred(&a)?;
    setup_passcred(&b)?;
    Ok((a, b))
}

/// Duplicates a Unix socket with `FD_CLOEXEC` atomically (`fcntl_dupfd_cloexec`).
pub fn dup_cloexec<Fd: AsFd>(fd: Fd) -> Result<OwnedFd> {
    fcntl_dupfd_cloexec(fd, 0).map_err(|e| BrokerError::Io(errno_to_io(e)))
}

/// Duplicates a `StdUnixStream` with `FD_CLOEXEC`.
pub fn dup_std_stream(stream: &StdUnixStream) -> Result<StdUnixStream> {
    let owned = dup_cloexec(stream)?;
    Ok(StdUnixStream::from(owned))
}

/// Converts a blocking `StdUnixStream` into a non-blocking `tokio::net::UnixStream`.
pub fn into_tokio_stream(stream: StdUnixStream) -> Result<TokioUnixStream> {
    stream.set_nonblocking(true)?;
    Ok(TokioUnixStream::from_std(stream)?)
}

/// Best-effort `shutdown(SHUT_RDWR)` on any socket FD.
pub fn shutdown_fd<Fd: AsFd>(fd: Fd) {
    let _ = shutdown(fd, Shutdown::Both);
}

fn validate_limits(max_bytes: usize, max_descriptors: usize) -> Result<()> {
    if !(1..=MAX_PAYLOAD_BYTES).contains(&max_bytes) {
        return Err(BrokerError::InvalidArgument(format!(
            "Payload limit out of bounds: {max_bytes}"
        )));
    }
    if max_descriptors > MAX_BROKER_DESCRIPTORS {
        return Err(BrokerError::InvalidArgument(format!(
            "Broker descriptor limit out of bounds: {max_descriptors}"
        )));
    }
    Ok(())
}

fn retry_eintr<T, F>(mut op: F) -> std::io::Result<T>
where
    F: FnMut() -> std::result::Result<T, rustix::io::Errno>,
{
    loop {
        match op() {
            Ok(v) => return Ok(v),
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => return Err(errno_to_io(e)),
        }
    }
}

fn retry_eintr_with_deadline<T, F>(deadline: Instant, mut op: F) -> std::io::Result<T>
where
    F: FnMut() -> std::result::Result<T, rustix::io::Errno>,
{
    loop {
        if Instant::now() >= deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "Broker write timeout",
            ));
        }
        match op() {
            Ok(v) => return Ok(v),
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => return Err(errno_to_io(e)),
        }
    }
}

fn recvmsg_chunk(
    fd: BorrowedFd<'_>,
    buf: &mut [u8],
    owned: &mut Vec<OwnedFd>,
    max_descriptors: usize,
) -> std::io::Result<usize> {
    // Size ancillary buffer generously for up to 128 FDs + credentials.
    let mut cmsg_space = [MaybeUninit::<u8>::uninit(); 1024];
    #[cfg(target_os = "linux")]
    let flags = RecvFlags::CMSG_CLOEXEC;
    #[cfg(not(target_os = "linux"))]
    let flags = RecvFlags::empty();

    loop {
        let mut ancillary = RecvAncillaryBuffer::new(&mut cmsg_space);
        let mut iov = [IoSliceMut::new(buf)];
        match recvmsg(fd, &mut iov, &mut ancillary, flags) {
            Ok(res) => {
                let mut bad = res
                    .flags
                    .intersects(ReturnFlags::CTRUNC | ReturnFlags::TRUNC);

                for msg in ancillary.drain() {
                    match msg {
                        RecvAncillaryMessage::ScmRights(fds) => {
                            for recv_fd in fds {
                                if let Err(err) = fcntl_setfd(&recv_fd, FdFlags::CLOEXEC) {
                                    drop(recv_fd);
                                    owned.clear();
                                    return Err(errno_to_io(err));
                                }
                                owned.push(recv_fd);
                            }
                        }
                        #[cfg(target_os = "linux")]
                        RecvAncillaryMessage::ScmCredentials(_) => {}
                        _ => {
                            bad = true;
                        }
                    }
                }

                if bad || owned.len() > max_descriptors {
                    owned.clear();
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "Invalid broker ancillary data",
                    ));
                }

                return Ok(res.bytes);
            }
            Err(rustix::io::Errno::INTR) => continue,
            Err(err) => return Err(errno_to_io(err)),
        }
    }
}

fn sendmsg_header(
    fd: BorrowedFd<'_>,
    header: &[u8; HEADER_SIZE],
    descriptors: &[BorrowedFd<'_>],
    deadline: Option<Instant>,
) -> std::io::Result<usize> {
    let attempt = || {
        let iov = [IoSlice::new(header)];
        if descriptors.is_empty() {
            sendmsg(
                fd,
                &iov,
                &mut SendAncillaryBuffer::default(),
                SendFlags::empty(),
            )
        } else {
            let mut cmsg_space = [MaybeUninit::<u8>::uninit(); 64];
            let mut ancillary = SendAncillaryBuffer::new(&mut cmsg_space);
            if !ancillary.push(SendAncillaryMessage::ScmRights(descriptors)) {
                return Err(rustix::io::Errno::INVAL);
            }
            sendmsg(fd, &iov, &mut ancillary, SendFlags::empty())
        }
    };
    match deadline {
        Some(dl) => retry_eintr_with_deadline(dl, attempt),
        None => retry_eintr(attempt),
    }
}

/// Reads an exact `size` bytes asynchronously while collecting `SCM_RIGHTS` FDs.
/// Closes all collected FDs on any error (via `OwnedFd` drop).
async fn read_exact_with_fds_async(
    stream: &TokioUnixStream,
    size: usize,
    idle_timeout: Option<Duration>,
    deadline: &mut Option<Instant>,
    owned: &mut Vec<OwnedFd>,
    max_descriptors: usize,
) -> Result<Vec<u8>> {
    let mut data = vec![0u8; size];
    let mut filled = 0usize;

    while filled < size {
        let wait_fut = stream.readable();
        if let Some(dl) = *deadline {
            let now = Instant::now();
            if now >= dl {
                owned.clear();
                return Err(BrokerError::Deadline("Broker frame deadline".to_owned()));
            }
            tokio::time::timeout_at(dl, wait_fut).await.map_err(|_| {
                owned.clear();
                BrokerError::Deadline("Broker frame deadline".to_owned())
            })??;
        } else if let Some(idle) = idle_timeout {
            tokio::time::timeout(idle, wait_fut).await.map_err(|_| {
                owned.clear();
                BrokerError::Deadline("Broker idle timeout".to_owned())
            })??;
        } else {
            wait_fut.await?;
        }

        let try_res = stream.try_io(Interest::READABLE, || {
            recvmsg_chunk(stream.as_fd(), &mut data[filled..], owned, max_descriptors)
        });

        match try_res {
            Ok(0) => {
                owned.clear();
                return Err(BrokerError::Eof("Broker channel closed".to_owned()));
            }
            Ok(n) => {
                if deadline.is_none() {
                    *deadline = Some(Instant::now() + FRAME_DEADLINE);
                }
                filled += n;
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => continue,
            Err(err) if err.kind() == std::io::ErrorKind::InvalidData => {
                owned.clear();
                return Err(BrokerError::InvalidArgument(err.to_string()));
            }
            Err(err) => {
                owned.clear();
                return Err(BrokerError::Io(err));
            }
        }
    }

    Ok(data)
}

/// Reads a bounded `1ZHS` raw payload and up to `max_descriptors` FDs asynchronously.
pub async fn read_payload_async(
    stream: &TokioUnixStream,
    idle_timeout: Option<Duration>,
    max_descriptors: usize,
    max_bytes: usize,
) -> Result<(Vec<u8>, Vec<OwnedFd>)> {
    validate_limits(max_bytes, max_descriptors)?;
    let mut owned = Vec::new();
    let mut deadline = None;

    let hdr_bytes = read_exact_with_fds_async(
        stream,
        HEADER_SIZE,
        idle_timeout,
        &mut deadline,
        &mut owned,
        max_descriptors,
    )
    .await?;

    let header =
        broker_1zhs::decode_header(&hdr_bytes, max_bytes, max_descriptors).map_err(|e| {
            owned.clear();
            BrokerError::InvalidArgument(e.to_string())
        })?;

    let payload = read_exact_with_fds_async(
        stream,
        header.size as usize,
        idle_timeout,
        &mut deadline,
        &mut owned,
        max_descriptors,
    )
    .await?;

    if header.fd_count as usize != owned.len() {
        owned.clear();
        return Err(BrokerError::InvalidArgument(
            "Broker descriptor count mismatch".to_owned(),
        ));
    }
    Ok((payload, owned))
}

/// Reads a strict UTF-8 JSON `1ZHS` packet and its attached FDs asynchronously.
pub async fn read_packet_async(
    stream: &TokioUnixStream,
    idle_timeout: Option<Duration>,
    max_descriptors: usize,
) -> Result<(Value, Vec<OwnedFd>)> {
    let (payload, mut owned) =
        read_payload_async(stream, idle_timeout, max_descriptors, DEFAULT_MAX_FRAME).await?;
    match json_strict::parse_strict_value(&payload) {
        Ok(value) => Ok((value, owned)),
        Err(err) => {
            owned.clear();
            Err(BrokerError::InvalidArgument(err.to_string()))
        }
    }
}

/// Reads a strict JSON `1ZHS` control frame with `max_descriptors = 0`.
pub async fn read_frame_async(
    stream: &TokioUnixStream,
    idle_timeout: Option<Duration>,
) -> Result<Value> {
    let (value, _) = read_packet_async(stream, idle_timeout, 0).await?;
    Ok(value)
}

async fn write_all_with_deadline(
    stream: &TokioUnixStream,
    data: &[u8],
    deadline: Instant,
) -> Result<()> {
    let mut written = 0usize;
    while written < data.len() {
        let now = Instant::now();
        if now >= deadline {
            return Err(BrokerError::Deadline("Broker write timeout".to_owned()));
        }
        tokio::time::timeout_at(deadline, stream.writable())
            .await
            .map_err(|_| BrokerError::Deadline("Broker write timeout".to_owned()))??;
        match stream.try_io(Interest::WRITABLE, || {
            retry_eintr_with_deadline(deadline, || {
                rustix::io::write(stream.as_fd(), &data[written..])
            })
        }) {
            Ok(0) => return Err(BrokerError::Eof("Broker channel closed".to_owned())),
            Ok(n) => written += n,
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => continue,
            Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {
                return Err(BrokerError::Deadline("Broker write timeout".to_owned()));
            }
            Err(err) => return Err(BrokerError::Io(err)),
        }
    }
    Ok(())
}

/// Writes a bounded `1ZHS` raw payload + up to 1 borrowed FD asynchronously (10s timeout).
pub async fn write_payload_async(
    stream: &TokioUnixStream,
    data: &[u8],
    descriptors: &[BorrowedFd<'_>],
    max_bytes: usize,
) -> Result<()> {
    if !(1..=MAX_PAYLOAD_BYTES).contains(&max_bytes)
        || data.is_empty()
        || data.len() > max_bytes
        || descriptors.len() > MAX_BROKER_DESCRIPTORS
    {
        return Err(BrokerError::InvalidArgument(
            "Broker reply size or descriptor count".to_owned(),
        ));
    }
    let size = u32::try_from(data.len())
        .map_err(|_| BrokerError::InvalidArgument("Broker payload too large".to_owned()))?;
    let header = broker_1zhs::encode_header(
        size,
        descriptors.len() as u32,
        max_bytes,
        MAX_BROKER_DESCRIPTORS,
    )
    .map_err(|e| BrokerError::InvalidArgument(e.to_string()))?;

    let deadline = Instant::now() + WRITE_TIMEOUT;
    let sent = loop {
        let now = Instant::now();
        if now >= deadline {
            return Err(BrokerError::Deadline("Broker write timeout".to_owned()));
        }
        tokio::time::timeout_at(deadline, stream.writable())
            .await
            .map_err(|_| BrokerError::Deadline("Broker write timeout".to_owned()))??;
        match stream.try_io(Interest::WRITABLE, || {
            sendmsg_header(stream.as_fd(), &header, descriptors, Some(deadline))
        }) {
            Ok(0) => return Err(BrokerError::Eof("Broker channel closed".to_owned())),
            Ok(n) => break n,
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => continue,
            Err(err) if err.kind() == std::io::ErrorKind::TimedOut => {
                return Err(BrokerError::Deadline("Broker write timeout".to_owned()));
            }
            Err(err) => return Err(BrokerError::Io(err)),
        }
    };

    if sent < header.len() {
        write_all_with_deadline(stream, &header[sent..], deadline).await?;
    }
    write_all_with_deadline(stream, data, deadline).await?;
    Ok(())
}

/// Writes a compact JSON `1ZHS` packet + optional FD asynchronously.
pub async fn write_packet_async(
    stream: &TokioUnixStream,
    value: &Value,
    descriptors: &[BorrowedFd<'_>],
) -> Result<()> {
    let data = json_strict::to_compact_json_bytes(value)
        .map_err(|e| BrokerError::InvalidArgument(e.to_string()))?;
    write_payload_async(stream, &data, descriptors, DEFAULT_MAX_FRAME).await
}

/// Writes a compact JSON `1ZHS` control frame with 0 FDs asynchronously.
pub async fn write_frame_async(stream: &TokioUnixStream, value: &Value) -> Result<()> {
    write_packet_async(stream, value, &[]).await
}

// ---------------------------------------------------------------------------
// Blocking / synchronous helpers (for worker control channels & parity tests)
// ---------------------------------------------------------------------------

fn set_socket_timeout(stream: &StdUnixStream, timeout: Option<Duration>) -> Result<()> {
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;
    Ok(())
}

/// Blocking `read_payload` matching `broker_wire.py:40-99`.
pub fn read_payload_sync(
    stream: &StdUnixStream,
    idle_timeout: Option<Duration>,
    max_descriptors: usize,
    max_bytes: usize,
) -> Result<(Vec<u8>, Vec<OwnedFd>)> {
    validate_limits(max_bytes, max_descriptors)?;
    let mut owned = Vec::new();
    let mut deadline: Option<std::time::Instant> = None;
    stream.set_read_timeout(idle_timeout)?;

    let receive = |size: usize,
                   deadline: &mut Option<std::time::Instant>,
                   owned: &mut Vec<OwnedFd>|
     -> Result<Vec<u8>> {
        let mut data = vec![0u8; size];
        let mut filled = 0usize;
        while filled < size {
            if let Some(dl) = *deadline {
                let now = std::time::Instant::now();
                if now >= dl {
                    owned.clear();
                    return Err(BrokerError::Deadline("Broker frame deadline".to_owned()));
                }
                stream.set_read_timeout(Some(dl.duration_since(now)))?;
            }
            match recvmsg_chunk(stream.as_fd(), &mut data[filled..], owned, max_descriptors) {
                Ok(0) => {
                    owned.clear();
                    return Err(BrokerError::Eof("Broker channel closed".to_owned()));
                }
                Ok(n) => {
                    if deadline.is_none() {
                        *deadline = Some(std::time::Instant::now() + FRAME_DEADLINE);
                    }
                    filled += n;
                }
                Err(err) if err.kind() == std::io::ErrorKind::InvalidData => {
                    owned.clear();
                    return Err(BrokerError::InvalidArgument(err.to_string()));
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) =>
                {
                    owned.clear();
                    let msg = if deadline.is_some() {
                        "Broker frame deadline"
                    } else {
                        "Broker idle timeout"
                    };
                    return Err(BrokerError::Deadline(msg.to_owned()));
                }
                Err(err) => {
                    owned.clear();
                    return Err(BrokerError::Io(err));
                }
            }
        }
        Ok(data)
    };

    let hdr_bytes = receive(HEADER_SIZE, &mut deadline, &mut owned)?;
    let header =
        broker_1zhs::decode_header(&hdr_bytes, max_bytes, max_descriptors).map_err(|e| {
            owned.clear();
            BrokerError::InvalidArgument(e.to_string())
        })?;
    let payload = receive(header.size as usize, &mut deadline, &mut owned)?;
    if header.fd_count as usize != owned.len() {
        owned.clear();
        return Err(BrokerError::InvalidArgument(
            "Broker descriptor count mismatch".to_owned(),
        ));
    }
    Ok((payload, owned))
}

/// Blocking `read_packet` matching `broker_wire.py:30-37`.
pub fn read_packet_sync(
    stream: &StdUnixStream,
    idle_timeout: Option<Duration>,
    max_descriptors: usize,
) -> Result<(Value, Vec<OwnedFd>)> {
    let (payload, mut owned) =
        read_payload_sync(stream, idle_timeout, max_descriptors, DEFAULT_MAX_FRAME)?;
    match json_strict::parse_strict_value(&payload) {
        Ok(value) => Ok((value, owned)),
        Err(err) => {
            owned.clear();
            Err(BrokerError::InvalidArgument(err.to_string()))
        }
    }
}

/// Blocking `write_payload` matching `broker_wire.py:107-124`.
pub fn write_payload_sync(
    stream: &StdUnixStream,
    data: &[u8],
    descriptors: &[BorrowedFd<'_>],
    max_bytes: usize,
) -> Result<()> {
    if !(1..=MAX_PAYLOAD_BYTES).contains(&max_bytes)
        || data.is_empty()
        || data.len() > max_bytes
        || descriptors.len() > MAX_BROKER_DESCRIPTORS
    {
        return Err(BrokerError::InvalidArgument(
            "Broker reply size or descriptor count".to_owned(),
        ));
    }
    let size = u32::try_from(data.len())
        .map_err(|_| BrokerError::InvalidArgument("Broker payload too large".to_owned()))?;
    let header = broker_1zhs::encode_header(
        size,
        descriptors.len() as u32,
        max_bytes,
        MAX_BROKER_DESCRIPTORS,
    )
    .map_err(|e| BrokerError::InvalidArgument(e.to_string()))?;

    set_socket_timeout(stream, Some(WRITE_TIMEOUT))?;
    let sent = sendmsg_header(stream.as_fd(), &header, descriptors, None).map_err(|err| {
        if matches!(
            err.kind(),
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
        ) {
            BrokerError::Deadline("Broker write timeout".to_owned())
        } else {
            BrokerError::Io(err)
        }
    })?;
    if sent == 0 {
        return Err(BrokerError::Eof("Broker channel closed".to_owned()));
    }
    let write_slice = |mut slice: &[u8]| -> Result<()> {
        while !slice.is_empty() {
            match retry_eintr(|| rustix::io::write(stream.as_fd(), slice)) {
                Ok(0) => return Err(BrokerError::Eof("Broker channel closed".to_owned())),
                Ok(n) => slice = &slice[n..],
                Err(io_err) => {
                    if matches!(
                        io_err.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) {
                        return Err(BrokerError::Deadline("Broker write timeout".to_owned()));
                    }
                    return Err(BrokerError::Io(io_err));
                }
            }
        }
        Ok(())
    };
    if sent < header.len() {
        write_slice(&header[sent..])?;
    }
    write_slice(data)?;
    Ok(())
}

/// Blocking `write_packet` matching `broker_wire.py:102-104`.
pub fn write_packet_sync(
    stream: &StdUnixStream,
    value: &Value,
    descriptors: &[BorrowedFd<'_>],
) -> Result<()> {
    let data = json_strict::to_compact_json_bytes(value)
        .map_err(|e| BrokerError::InvalidArgument(e.to_string()))?;
    write_payload_sync(stream, &data, descriptors, DEFAULT_MAX_FRAME)
}

/// Helper to get raw fd safely when passing to child processes.
pub fn raw_fd<Fd: AsRawFd>(fd: &Fd) -> i32 {
    fd.as_raw_fd()
}

fn write_py_escaped_str(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        let cp = ch as u32;
        match cp {
            0x08 => out.push_str("\\b"),
            0x09 => out.push_str("\\t"),
            0x0A => out.push_str("\\n"),
            0x0C => out.push_str("\\f"),
            0x0D => out.push_str("\\r"),
            0x22 => out.push_str("\\\""),
            0x5C => out.push_str("\\\\"),
            0x00..=0x1F => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{cp:04x}");
            }
            0x20..=0x7E => out.push(ch),
            0x7F..=0xFFFF => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{cp:04x}");
            }
            _ => {
                use std::fmt::Write as _;
                let u = cp - 0x10000;
                let hi = 0xD800 + (u >> 10);
                let lo = 0xDC00 + (u & 0x3FF);
                let _ = write!(out, "\\u{hi:04x}\\u{lo:04x}");
            }
        }
    }
    out.push('"');
}

fn write_py_json_value(out: &mut String, val: &Value) -> Result<()> {
    match val {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                use std::fmt::Write as _;
                let _ = write!(out, "{i}");
            } else if let Some(u) = n.as_u64() {
                use std::fmt::Write as _;
                let _ = write!(out, "{u}");
            } else if let Some(f) = n.as_f64() {
                if !f.is_finite() {
                    return Err(BrokerError::InvalidArgument(
                        "Non-finite JSON number".to_owned(),
                    ));
                }
                out.push_str(&format_py_f64(f)?);
            }
        }
        Value::String(s) => write_py_escaped_str(out, s),
        Value::Array(arr) => {
            out.push('[');
            for (idx, item) in arr.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_py_json_value(out, item)?;
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (idx, (k, v)) in map.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_py_escaped_str(out, k);
                out.push(':');
                write_py_json_value(out, v)?;
            }
            out.push('}');
        }
    }
    Ok(())
}

fn format_py_f64(f: f64) -> Result<String> {
    if f == 0.0 {
        return Ok(if f.is_sign_negative() {
            "-0.0".to_owned()
        } else {
            "0.0".to_owned()
        });
    }
    let raw = serde_json::to_string(&f)?;
    let (neg, unsigned) = match raw.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, raw.as_str()),
    };
    let (mantissa, exp_val) = match unsigned.split_once(['e', 'E']) {
        Some((m, e)) => (
            m,
            e.parse::<i32>()
                .map_err(|err| BrokerError::InvalidArgument(err.to_string()))?,
        ),
        None => (unsigned, 0),
    };
    let mut digits = String::with_capacity(mantissa.len());
    let mut dot_pos: Option<usize> = None;
    for (idx, b) in mantissa.bytes().enumerate() {
        if b == b'.' {
            dot_pos = Some(idx);
        } else {
            digits.push(b as char);
        }
    }
    let int_digits = dot_pos.unwrap_or(digits.len()) as i32;
    let mut decpt = int_digits + exp_val;
    let trimmed_leading = digits.trim_start_matches('0');
    let stripped_leading = digits.len() - trimmed_leading.len();
    decpt -= stripped_leading as i32;
    let digits = trimmed_leading.trim_end_matches('0');
    let sign = if neg { "-" } else { "" };
    if digits.is_empty() {
        return Ok(format!("{sign}0.0"));
    }
    let exp = decpt - 1;
    if (-4..16).contains(&exp) {
        if decpt <= 0 {
            Ok(format!("{sign}0.{}{digits}", "0".repeat((-decpt) as usize)))
        } else if (decpt as usize) >= digits.len() {
            Ok(format!(
                "{sign}{digits}{}.0",
                "0".repeat(decpt as usize - digits.len())
            ))
        } else {
            let split = decpt as usize;
            Ok(format!("{sign}{}.{}", &digits[..split], &digits[split..]))
        }
    } else {
        let exp_sign = if exp < 0 { '-' } else { '+' };
        let exp_abs = exp.unsigned_abs();
        if digits.len() == 1 {
            Ok(format!("{sign}{digits}e{exp_sign}{exp_abs:02}"))
        } else {
            Ok(format!(
                "{sign}{}.{}e{exp_sign}{exp_abs:02}",
                &digits[..1],
                &digits[1..]
            ))
        }
    }
}

/// Serializes `Value` identically to Python `json.dumps(..., sort_keys=True, separators=(',', ':'), ensure_ascii=True)`.
pub fn to_python_compact_json_ascii(val: &Value) -> Result<String> {
    let mut out = String::new();
    write_py_json_value(&mut out, val)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eintr_retry_helpers_recover_and_respect_deadline() {
        let mut attempts = 0usize;
        let val = retry_eintr(|| {
            attempts += 1;
            if attempts < 4 {
                Err(rustix::io::Errno::INTR)
            } else {
                Ok(42usize)
            }
        })
        .unwrap();
        assert_eq!(val, 42);
        assert_eq!(attempts, 4);

        let err = retry_eintr(|| -> std::result::Result<usize, rustix::io::Errno> {
            Err(rustix::io::Errno::PIPE)
        })
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::BrokenPipe);

        let future_dl = Instant::now() + Duration::from_secs(2);
        let mut dl_attempts = 0usize;
        let ok_dl = retry_eintr_with_deadline(future_dl, || {
            dl_attempts += 1;
            if dl_attempts < 3 {
                Err(rustix::io::Errno::INTR)
            } else {
                Ok(99usize)
            }
        })
        .unwrap();
        assert_eq!(ok_dl, 99);

        let expired_dl = Instant::now() - Duration::from_millis(1);
        let timed_out =
            retry_eintr_with_deadline(expired_dl, || Err::<usize, _>(rustix::io::Errno::INTR))
                .unwrap_err();
        assert_eq!(timed_out.kind(), std::io::ErrorKind::TimedOut);
    }
}
