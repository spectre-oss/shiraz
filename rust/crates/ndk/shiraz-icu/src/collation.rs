// SPDX-License-Identifier: GPL-3.0-only
//! Locale-aware collation for Rust and UTF-16 strings.
use crate::{Error, Result, locale::Locale};
use icu::collator::{CollatorBorrowed, CollatorPreferences, options::CollatorOptions};
pub use icu::collator::{
    options::{AlternateHandling, CaseLevel, MaxVariable, ResolvedCollatorOptions, Strength},
    preferences::{CollationCaseFirst, CollationNumericOrdering},
};
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug)]
pub enum Attribute {
    Strength(Strength),
    Numeric(CollationNumericOrdering),
    CaseFirst(CollationCaseFirst),
    AlternateHandling(AlternateHandling),
    MaxVariable(MaxVariable),
    CaseLevel(CaseLevel),
}
pub struct Collator {
    prefs: CollatorPreferences,
    options: CollatorOptions,
    inner: CollatorBorrowed<'static>,
}
impl Collator {
    pub fn new(locale: &Locale) -> Result<Self> {
        Self::build(locale.0.clone().into(), CollatorOptions::default())
    }
    fn build(prefs: CollatorPreferences, options: CollatorOptions) -> Result<Self> {
        let inner =
            icu::collator::Collator::try_new(prefs, options).map_err(|_| Error::MissingData)?;
        Ok(Self {
            prefs,
            options,
            inner,
        })
    }
    pub fn attributes(&self) -> ResolvedCollatorOptions {
        self.inner.resolved_options()
    }
    pub fn set(&mut self, attribute: Attribute) -> Result<()> {
        let mut prefs = self.prefs;
        let mut options = self.options;
        match attribute {
            Attribute::Strength(v) => options.strength = Some(v),
            Attribute::Numeric(v) => prefs.numeric_ordering = Some(v),
            Attribute::CaseFirst(v) => prefs.case_first = Some(v),
            Attribute::AlternateHandling(v) => options.alternate_handling = Some(v),
            Attribute::MaxVariable(v) => options.max_variable = Some(v),
            Attribute::CaseLevel(v) => options.case_level = Some(v),
        }
        *self = Self::build(prefs, options)?;
        Ok(())
    }
    pub fn compare(&self, left: &str, right: &str) -> Ordering {
        self.inner.compare(left, right)
    }
    pub fn compare_utf16(&self, left: &[u16], right: &[u16]) -> Ordering {
        self.inner.compare_utf16(left, right)
    }
}
