// SPDX-License-Identifier: GPL-3.0-only
//! Komi Store's Android catalog and GitHub's public release API.
//! See LICENSES/KOMI-STORE-NOTICE.txt for upstream sources and attribution.

#![forbid(unsafe_code)]

mod catalog;
mod database;
mod download;
mod http;
mod library;
mod local;
mod releases;

use std::fmt;
use std::str::FromStr;
use thiserror::Error;

pub use catalog::{App, Catalog, Category};
pub use database::{Database, SOURCE, Snapshot, Source};
pub use download::Download;
pub use http::Client;
pub use library::{Admission, InstallMode, Installation, Library, Receipt};
pub use releases::{Asset, Release, Selection};

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("{0}")]
    Invalid(String),
    #[error("{0} is unavailable. Check your connection and try again.")]
    Network(&'static str),
    #[error("{service} returned HTTP {code}{detail}")]
    Http {
        service: &'static str,
        code: u16,
        detail: String,
    },
    #[error("Invalid store response: {0}")]
    Json(#[from] serde_json::Error),
    #[error("Store I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("APK signature verification failed: {0}")]
    Verification(#[from] shiraz_verify::VerifyError),
    #[error("Store APK inspection failed: {0}")]
    Inspection(#[from] shiraz_apk::ApkError),
}

type Result<T> = std::result::Result<T, StoreError>;
use StoreError::Invalid;

/// A public GitHub owner/repository identifier. Never an arbitrary network target.
#[derive(Clone, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(transparent)]
pub struct Repository(String);

impl FromStr for Repository {
    type Err = StoreError;

    fn from_str(input: &str) -> Result<Self> {
        let short = input.strip_prefix("https://github.com/").unwrap_or(input);
        let name = short.strip_suffix('/').unwrap_or(short);
        if let Some((owner, repo)) = name.split_once('/')
            && (1..=39).contains(&owner.len())
            && (1..=100).contains(&repo.len())
            && !owner.starts_with('-')
            && !owner.ends_with('-')
            && owner
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            && !matches!(repo, "." | "..")
            && repo
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
        {
            return Ok(Self(name.to_owned()));
        }
        Err(Invalid(
            "Expected OWNER/REPO or https://github.com/OWNER/REPO".into(),
        ))
    }
}

impl fmt::Display for Repository {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<'de> serde::Deserialize<'de> for Repository {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> std::result::Result<Self, D::Error> {
        String::deserialize(de)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

// GitHub metadata is user-generated. Never emit control characters or bidi overrides
// as part of displayed filenames, tags or descriptions.
fn control(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

fn clean(s: &str, max_chars: usize) -> String {
    s.chars()
        .take(max_chars)
        .map(|c| if control(c) { ' ' } else { c })
        .collect()
}
