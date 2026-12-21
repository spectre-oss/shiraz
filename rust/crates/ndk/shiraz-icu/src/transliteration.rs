// SPDX-License-Identifier: GPL-3.0-only
//! CLDR transforms by BCP-47 transform ID or source-target script pair.
//! Filtering is explicit. Unknown transforms fail at construction.
use crate::{
    Error, Result,
    characters::script_name,
    text::{Normalization, to_utf8},
};
use icu::casemap::CaseMapper;
use icu::properties::{PropertyParser, props::Script};
use icu_experimental::transliterate::Transliterator as Rules;
use std::ops::Range;

enum Transform {
    Rules(Box<Rules>),
    Normalize(Normalization),
    Upper,
    Lower,
}
pub struct Transliterator(Vec<Transform>);
impl Transliterator {
    /// Accepts semicolon-separated transforms, e.g. Latin-ASCII or Greek-Latin.
    pub fn new(id: &str) -> Result<Self> {
        if id.len() > 1024 {
            return Err(Error::OutOfRange);
        }
        let mut transforms = Vec::new();
        for part in id.split(';') {
            let name = part.trim().to_ascii_lowercase();
            let transform = match name.as_str() {
                "any-nfc" | "nfc" => Transform::Normalize(Normalization::Nfc),
                "any-nfd" | "nfd" => Transform::Normalize(Normalization::Nfd),
                "any-nfkc" | "nfkc" => Transform::Normalize(Normalization::Nfkc),
                "any-nfkd" | "nfkd" => Transform::Normalize(Normalization::Nfkd),
                "any-upper" | "upper" => Transform::Upper,
                "any-lower" | "lower" => Transform::Lower,
                _ => {
                    let tag = match name.as_str() {
                        "latin-ascii" | "any-ascii" => "und-t-und-latn-d0-ascii".to_owned(),
                        tag if tag.contains("-t-") => tag.to_owned(),
                        pair => {
                            let (source, target) =
                                pair.split_once('-').ok_or(Error::Unsupported)?;
                            let convert = |s| {
                                PropertyParser::<Script>::new()
                                    .get_loose(s)
                                    .and_then(script_name)
                                    .ok_or(Error::Unsupported)
                            };
                            format!("und-{}-t-und-{}", convert(target)?, convert(source)?)
                        }
                    };
                    let locale = tag.parse().map_err(|_| Error::InvalidLocale)?;
                    Transform::Rules(Box::new(
                        Rules::try_new(&locale).map_err(|_| Error::Unsupported)?,
                    ))
                }
            };
            transforms.push(transform);
            if transforms.len() > 32 {
                return Err(Error::OutOfRange);
            }
        }
        Ok(Self(transforms))
    }
    pub fn convert(&self, input: &str) -> Result<String> {
        const LIMIT: usize = 4 * 1024 * 1024;
        if input.len() > LIMIT {
            return Err(Error::OutOfRange);
        }
        let mut text = input.to_owned();
        for transform in &self.0 {
            text = match transform {
                Transform::Normalize(form) => form.normalize(&text).into_owned(),
                Transform::Rules(rules) => rules.transliterate(text),
                Transform::Upper => CaseMapper::new()
                    .uppercase_to_string(&text, &icu::locale::langid!("und"))
                    .into_owned(),
                Transform::Lower => CaseMapper::new()
                    .lowercase_to_string(&text, &icu::locale::langid!("und"))
                    .into_owned(),
            };
            if text.len() > LIMIT {
                return Err(Error::OutOfRange);
            }
        }
        Ok(text)
    }
    /// Replaces exactly the selected UTF-16 range and returns its new end.
    pub fn replace(&self, text: &mut Vec<u16>, range: Range<usize>) -> Result<usize> {
        let src = to_utf8(text.get(range.clone()).ok_or(Error::OutOfRange)?)?;
        let out: Vec<u16> = self.convert(&src)?.encode_utf16().collect();
        let end = range.start + out.len();
        text.splice(range, out);
        Ok(end)
    }
}
