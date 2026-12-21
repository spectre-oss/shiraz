// SPDX-License-Identifier: GPL-3.0-only
//! Media services for Rust callers. Android objects are owned values, borrows
//! and typed callbacks. Device-specific services require a Rust data source.
#![forbid(unsafe_code)]
pub mod camera;
pub mod crypto;
pub mod midi;
pub mod mp4;
pub mod openmax;
pub mod wav;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Unsupported,
    Closed,
    Disconnected,
    NotFound,
    Busy,
    Malformed,
    EndOfStream,
    WouldBlock,
    Timeout,
    InvalidState,
    OutOfRange,
    TooLarge,
    Io,
}
pub type Result<T> = std::result::Result<T, Error>;
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        use std::io::ErrorKind;
        match e.kind() {
            ErrorKind::UnexpectedEof => Self::Malformed,
            ErrorKind::NotFound => Self::NotFound,
            ErrorKind::OutOfMemory => Self::TooLarge,
            ErrorKind::InvalidInput => Self::Invalid,
            ErrorKind::WouldBlock => Self::WouldBlock,
            _ => Self::Io,
        }
    }
}

fn now_ns() -> u64 {
    use std::{sync::OnceLock, time::Instant};
    static START: OnceLock<Instant> = OnceLock::new();
    START
        .get_or_init(Instant::now)
        .elapsed()
        .as_nanos()
        .saturating_add(1)
        .min(u64::MAX as u128) as u64
}
pub mod audio;
pub mod codec;
pub mod extractor;
pub mod format;
pub mod opensles;
pub mod source;
