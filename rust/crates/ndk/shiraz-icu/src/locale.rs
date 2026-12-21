// SPDX-License-Identifier: GPL-3.0-only
//! Locale identifiers, canonicalization and locale-dependent casing.
use crate::{Error, Result};
use icu::{casemap::CaseMapper, locale::LocaleCanonicalizer};
use std::str::FromStr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Locale(pub(crate) icu::locale::Locale);
impl FromStr for Locale {
    type Err = Error;
    fn from_str(name: &str) -> Result<Self> {
        let tag = match name {
            "" | "root" | "und" => "und".to_string(),
            "C" | "POSIX" => "en-US-posix".to_string(),
            _ => name.replace('_', "-"),
        };
        let mut locale = tag.parse().map_err(|_| Error::InvalidLocale)?;
        LocaleCanonicalizer::new_extended().canonicalize(&mut locale);
        Ok(Self(locale))
    }
}
impl Default for Locale {
    fn default() -> Self {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .into_iter()
            .filter_map(|k| std::env::var(k).ok())
            .filter(|s| !s.is_empty())
            .find_map(|s| s.split('.').next()?.parse().ok())
            .unwrap_or(Self(icu::locale::locale!("en-US")))
    }
}
impl Locale {
    pub fn language(&self) -> &str {
        self.0.id.language.as_str()
    }
    pub fn region(&self) -> Option<&str> {
        self.0.id.region.as_ref().map(|r| r.as_str())
    }
    pub fn script(&self) -> Option<&str> {
        self.0.id.script.as_ref().map(|r| r.as_str())
    }
    pub fn language_tag(&self) -> String {
        self.0.to_string()
    }
    pub fn canonical_name(&self) -> String {
        self.language_tag().replace('-', "_")
    }
    pub fn upper(&self, s: &str) -> String {
        CaseMapper::new()
            .uppercase_to_string(s, &self.0.id)
            .into_owned()
    }
    pub fn lower(&self, s: &str) -> String {
        CaseMapper::new()
            .lowercase_to_string(s, &self.0.id)
            .into_owned()
    }
}
