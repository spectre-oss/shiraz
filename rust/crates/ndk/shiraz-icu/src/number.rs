// SPDX-License-Identifier: GPL-3.0-only
//! Locale-specific grouping, signs, separators and numbering systems.
//! The default decimal style displays at most three fractional digits.
use crate::{Error, Result, locale::Locale};
use icu::decimal::{DecimalFormatter, input::Decimal};

pub struct NumberFormat {
    inner: DecimalFormatter,
    digits: [char; 10],
    group: Option<char>,
    decimal: char,
    minus: String,
    pub max_fraction_digits: u8,
}
impl NumberFormat {
    pub fn new(locale: &Locale) -> Result<Self> {
        let inner = DecimalFormatter::try_new(locale.0.clone().into(), Default::default())
            .map_err(|_| Error::MissingData)?;
        // Probe the same formatter used for output, including any numbering
        // system requested by a Unicode locale extension such as u-nu-arab.
        let mut digits = [' '; 10];
        for (i, d) in digits.iter_mut().enumerate() {
            let str = inner.format_to_string(&Decimal::from(i as u8));
            let mut chars = str.chars();
            *d = chars.next().ok_or(Error::MissingData)?;
            if chars.next().is_some() {
                return Err(Error::Unsupported);
            }
        }
        let separator = |s: &str| s.chars().find(|c| !digits.contains(c));
        let group = separator(&inner.format_to_string(&Decimal::from(10000)));
        let decimal = separator(&inner.format_to_string(&"1.2".parse().map_err(|_| Error::Parse)?))
            .ok_or(Error::MissingData)?;
        let minus = inner
            .format_to_string(&Decimal::from(-1))
            .replace(digits[1], "");
        Ok(Self {
            inner,
            digits,
            group,
            decimal,
            minus,
            max_fraction_digits: 3,
        })
    }
    pub fn format_integer(&self, value: i64) -> String {
        self.inner.format_to_string(&Decimal::from(value))
    }
    pub fn format_double(&self, value: f64) -> Result<String> {
        if !value.is_finite() {
            return Err(Error::InvalidArgument);
        }
        let mut number: Decimal = value.to_string().parse().map_err(|_| Error::OutOfRange)?;
        number.round(-i16::from(self.max_fraction_digits));
        number.trim_end();
        Ok(self.inner.format_to_string(&number))
    }
    /// Accept localized or ASCII digits. If grouping is present, require the
    /// locale's exact placement of separators to avoid silently changing value.
    pub fn parse(&self, input: &str) -> Result<f64> {
        if input.len() > 4096 {
            return Err(Error::OutOfRange);
        }
        let text = input.trim();
        let negative = text
            .strip_prefix(&self.minus)
            .or_else(|| text.strip_prefix(['-', '−']));
        let body = negative.or_else(|| text.strip_prefix('+')).unwrap_or(text);
        let mut ascii = String::new();
        let mut integer = String::new();
        let mut decimal = false;
        let mut grouped = false;
        for c in body.chars() {
            if let Some(i) = self
                .digits
                .iter()
                .position(|&d| d == c)
                .or_else(|| c.to_digit(10).map(|d| d as usize))
            {
                ascii.push((b'0' + i as u8) as char);
                if !decimal {
                    integer.push(self.digits[i]);
                }
            } else if c == self.decimal && !decimal {
                decimal = true;
                ascii.push('.');
            } else if Some(c) == self.group && !decimal {
                grouped = true;
                integer.push(c);
            } else {
                return Err(Error::Parse);
            }
        }
        if grouped {
            let part = ascii.split('.').next().ok_or(Error::Parse)?;
            let n: Decimal = part.parse().map_err(|_| Error::Parse)?;
            if self.inner.format_to_string(&n) != integer {
                return Err(Error::Parse);
            }
        }
        let value = ascii.parse::<f64>().map_err(|_| Error::Parse)?;
        if !value.is_finite() {
            return Err(Error::OutOfRange);
        }
        Ok(if negative.is_some() { -value } else { value })
    }
}
