// SPDX-License-Identifier: GPL-3.0-only
//! UTF-8/UTF-16 text, strict character conversions and normalization.
use crate::{Error, Result};
use icu::{
    casemap::CaseMapper,
    normalizer::{ComposingNormalizer, DecomposingNormalizer},
};
use std::{borrow::Cow, cmp::Ordering};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Text<'a>(Cow<'a, str>);
impl<'a> Text<'a> {
    pub fn from_utf8(data: &'a [u8]) -> Result<Self> {
        Ok(Self(Cow::Borrowed(
            std::str::from_utf8(data).map_err(|_| Error::InvalidCharacter)?,
        )))
    }
    pub fn from_utf16(data: &[u16]) -> Result<Self> {
        Ok(Self(Cow::Owned(
            String::from_utf16(data).map_err(|_| Error::InvalidCharacter)?,
        )))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn utf16(&self) -> Vec<u16> {
        self.0.encode_utf16().collect()
    }
}
pub fn from_utf8(bytes: &[u8]) -> Result<Vec<u16>> {
    Ok(Text::from_utf8(bytes)?.utf16())
}
pub fn to_utf8(units: &[u16]) -> Result<String> {
    String::from_utf16(units).map_err(|_| Error::InvalidCharacter)
}
pub fn terminated_length(units: &[u16]) -> usize {
    units.iter().position(|u| *u == 0).unwrap_or(units.len())
}
pub fn compare(a: &[u16], b: &[u16]) -> Ordering {
    a[..terminated_length(a)].cmp(&b[..terminated_length(b)])
}
pub fn fold(text: &str, turkic: bool) -> Cow<'_, str> {
    if turkic {
        CaseMapper::new().fold_turkic_string(text)
    } else {
        CaseMapper::new().fold_string(text)
    }
}
pub fn compare_ignore_case(a: &str, b: &str, turkic: bool) -> Ordering {
    fold(a, turkic)
        .encode_utf16()
        .cmp(fold(b, turkic).encode_utf16())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Normalization {
    Nfc,
    Nfd,
    Nfkc,
    Nfkd,
}
impl Normalization {
    pub fn normalize(self, text: &str) -> Cow<'_, str> {
        match self {
            Self::Nfc => ComposingNormalizer::new_nfc().normalize(text),
            Self::Nfd => DecomposingNormalizer::new_nfd().normalize(text),
            Self::Nfkc => ComposingNormalizer::new_nfkc().normalize(text),
            Self::Nfkd => DecomposingNormalizer::new_nfkd().normalize(text),
        }
    }
    pub fn is_normalized(self, text: &str) -> bool {
        match self {
            Self::Nfc => ComposingNormalizer::new_nfc().is_normalized(text),
            Self::Nfd => DecomposingNormalizer::new_nfd().is_normalized(text),
            Self::Nfkc => ComposingNormalizer::new_nfkc().is_normalized(text),
            Self::Nfkd => DecomposingNormalizer::new_nfkd().is_normalized(text),
        }
    }
}

/// Conversions are strict. Unmappable input is an error, never replacement
/// text or an HTML entity. ASCII and Latin-1 retain their non-web meanings.
#[derive(Clone, Copy, Debug)]
pub enum Converter {
    Ascii,
    Latin1,
    Utf16,
    Utf16Be,
    Utf16Le,
    Encoding(&'static encoding_rs::Encoding),
}
impl Converter {
    pub fn new(name: &str) -> Result<Self> {
        let name = name.trim().to_ascii_lowercase().replace('_', "-");
        match name.as_str() {
            "ascii" | "us-ascii" => Ok(Self::Ascii),
            "iso-8859-1" | "iso8859-1" | "latin-1" | "latin1" => Ok(Self::Latin1),
            "utf-16" | "utf16" => Ok(Self::Utf16),
            "utf-16le" | "utf16le" => Ok(Self::Utf16Le),
            "utf-16be" | "utf16be" => Ok(Self::Utf16Be),
            _ => encoding_rs::Encoding::for_label_no_replacement(name.as_bytes())
                .map(Self::Encoding)
                .ok_or(Error::Unsupported),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Ascii => "US-ASCII",
            Self::Latin1 => "ISO-8859-1",
            Self::Utf16 => "UTF-16",
            Self::Utf16Le => "UTF-16LE",
            Self::Utf16Be => "UTF-16BE",
            Self::Encoding(enc) => enc.name(),
        }
    }
    pub fn decode(self, bytes: &[u8]) -> Result<Vec<u16>> {
        match self {
            Self::Ascii if !bytes.is_ascii() => Err(Error::InvalidCharacter),
            Self::Ascii | Self::Latin1 => Ok(bytes.iter().map(|&b| u16::from(b)).collect()),
            Self::Utf16 | Self::Utf16Be | Self::Utf16Le => {
                let (le, data) = match self {
                    Self::Utf16Le => (true, bytes),
                    Self::Utf16 if bytes.starts_with(&[255, 254]) => (true, &bytes[2..]),
                    Self::Utf16 if bytes.starts_with(&[254, 255]) => (false, &bytes[2..]),
                    _ => (false, bytes),
                };
                if !data.len().is_multiple_of(2) {
                    return Err(Error::InvalidCharacter);
                }
                let units: Vec<_> = data
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|&pair| {
                        if le {
                            u16::from_le_bytes(pair)
                        } else {
                            u16::from_be_bytes(pair)
                        }
                    })
                    .collect();
                if char::decode_utf16(units.iter().copied()).any(|x| x.is_err()) {
                    return Err(Error::InvalidCharacter);
                }
                Ok(units)
            }
            Self::Encoding(enc) => {
                let text = enc
                    .decode_without_bom_handling_and_without_replacement(bytes)
                    .ok_or(Error::InvalidCharacter)?;
                Ok(text.encode_utf16().collect())
            }
        }
    }
    pub fn encode(self, units: &[u16]) -> Result<Vec<u8>> {
        let text = to_utf8(units)?;
        match self {
            Self::Ascii if !text.is_ascii() => Err(Error::InvalidCharacter),
            Self::Ascii | Self::Latin1 => units
                .iter()
                .map(|u| u8::try_from(*u).map_err(|_| Error::InvalidCharacter))
                .collect(),
            Self::Utf16 | Self::Utf16Le | Self::Utf16Be => {
                let mut out = if matches!(self, Self::Utf16) {
                    vec![254, 255]
                } else {
                    Vec::new()
                };
                out.extend(units.iter().flat_map(|u| {
                    if matches!(self, Self::Utf16Le) {
                        u.to_le_bytes()
                    } else {
                        u.to_be_bytes()
                    }
                }));
                Ok(out)
            }
            Self::Encoding(enc) => {
                let (data, _, bad) = enc.encode(&text);
                if bad {
                    return Err(Error::InvalidCharacter);
                }
                Ok(data.into_owned())
            }
        }
    }
}
