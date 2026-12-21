// SPDX-License-Identifier: GPL-3.0-only
//! Safe Unicode and locale services backed by ICU4X data.
//! The Rust backend version is independent of the host ICU4C version.
#![forbid(unsafe_code)]
pub mod characters;
pub mod locale;
pub mod text;

/// Version of the pinned ICU4X crate, rather than a synthetic ICU4C version.
pub const VERSION: [u8; 4] = [2, 3, 1, 0];
/// Unicode release in icu_properties_data 2.3.0.
pub const UNICODE_VERSION: [u8; 4] = [17, 0, 0, 0];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidCharacter,
    InvalidArgument,
    InvalidLocale,
    Unsupported,
    Parse,
    OutOfRange,
    MissingData,
}
pub type Result<T> = std::result::Result<T, Error>;
pub fn error_name(error: Option<Error>) -> &'static str {
    match error {
        None => "U_ZERO_ERROR",
        Some(Error::InvalidCharacter) => "U_INVALID_CHAR_FOUND",
        Some(Error::InvalidArgument | Error::InvalidLocale) => "U_ILLEGAL_ARGUMENT_ERROR",
        Some(Error::Unsupported) => "U_UNSUPPORTED_ERROR",
        Some(Error::Parse) => "U_PARSE_ERROR",
        Some(Error::OutOfRange) => "U_INDEX_OUTOFBOUNDS_ERROR",
        Some(Error::MissingData) => "U_MISSING_RESOURCE_ERROR",
    }
}
pub mod boundary;
pub mod calendar;
pub mod collation;
pub mod date;
pub mod number;
pub mod transliteration;
