// SPDX-License-Identifier: GPL-3.0-only
//! Locale-aware Gregorian date and time formatting with strict parsing.
//! Uses ICU patterns for civil date and time fields. The caller supplies the
//! named time zone separately. Ambiguous local times are rejected.
use crate::{
    Error, Result,
    calendar::{Calendar, Tz},
    locale::Locale,
};
use chrono::{Datelike, NaiveDate, TimeZone, Timelike};
use icu::{
    calendar::Gregorian,
    datetime::{
        FixedCalendarDateTimeFormatter,
        fieldsets::YMD,
        input::{Date, DateTime, Time},
        pattern::{DateTimePattern, FixedCalendarDateTimeNames},
    },
    decimal::{DecimalFormatter, input::Decimal},
};
use writeable::TryWriteable;

type Names = FixedCalendarDateTimeNames<Gregorian>;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Short,
    Medium,
    Long,
}
enum Token {
    Literal(String),
    Numeric(char, usize),
    Names(char, Vec<(String, u32)>),
}
pub struct DateFormat {
    tokens: Vec<Token>,
    digits: [char; 10],
    zone: Tz,
}

fn sample(month: u8, day: u8, hour: u8) -> Result<DateTime<Gregorian>> {
    Ok(DateTime {
        date: Date::try_new_gregorian(2024, month, day).map_err(|_| Error::InvalidArgument)?,
        time: Time::try_new(hour, 0, 0, 0).map_err(|_| Error::InvalidArgument)?,
    })
}
fn spell(names: &Names, pattern: &DateTimePattern, value: &DateTime<Gregorian>) -> Result<String> {
    names
        .with_pattern_unchecked(pattern)
        .format(value)
        .try_write_to_string()
        .map(|s| s.into_owned())
        .map_err(|_| Error::Unsupported)
}

impl DateFormat {
    pub fn new(locale: &Locale, zone: Tz, style: Style) -> Result<Self> {
        let fields = match style {
            Style::Short => YMD::short(),
            Style::Medium => YMD::medium(),
            Style::Long => YMD::long(),
        };
        let formatter = FixedCalendarDateTimeFormatter::<Gregorian, _>::try_new(
            locale.0.clone().into(),
            fields.with_time_hms(),
        )
        .map_err(|_| Error::MissingData)?;
        let pattern = formatter.format(&sample(1, 1, 1)?).pattern().to_string();
        Self::with_pattern(locale, zone, &pattern)
    }
    pub fn with_pattern(locale: &Locale, zone: Tz, pattern: &str) -> Result<Self> {
        if pattern.is_empty() || pattern.len() > 1024 {
            return Err(Error::InvalidArgument);
        }
        let mut names = Names::try_new(locale.0.clone().into()).map_err(|_| Error::MissingData)?;
        let parsed: DateTimePattern = pattern.parse().map_err(|_| Error::InvalidArgument)?;
        names
            .include_for_pattern(&parsed)
            .map_err(|_| Error::Unsupported)?;
        let tokens = tokenize(pattern, &names)?;
        let formatter = DecimalFormatter::try_new(locale.0.clone().into(), Default::default())
            .map_err(|_| Error::MissingData)?;
        let mut digits = [' '; 10];
        for (i, digit) in digits.iter_mut().enumerate() {
            *digit = formatter
                .format_to_string(&Decimal::from(i as u8))
                .chars()
                .next()
                .ok_or(Error::MissingData)?;
        }
        Ok(Self {
            tokens,
            digits,
            zone,
        })
    }
    pub fn format(&self, time_ms: i64) -> Result<String> {
        let d = Calendar::at(self.zone, time_ms)?.0;
        // Use the parser's tokens for both directions. In particular,
        // ICU4X treats some ICU4C symbols (e.g. k) as literal text.
        let mut out = String::new();
        for token in &self.tokens {
            match token {
                Token::Literal(text) => out.push_str(text),
                Token::Names(key, values) => {
                    let value = match key {
                        'a' => d.hour() / 12,
                        'E' => d.weekday().number_from_monday(),
                        'M' | 'L' => d.month(),
                        _ => return Err(Error::Unsupported),
                    };
                    let (name, _) = values
                        .iter()
                        .find(|(_, v)| *v == value)
                        .ok_or(Error::MissingData)?;
                    out.push_str(name);
                }
                Token::Numeric(key, width) => {
                    let value = match key {
                        'y' if *width == 2 => d.year() as u32 % 100,
                        'y' => d.year() as u32,
                        'M' | 'L' => d.month(),
                        'd' => d.day(),
                        'H' => d.hour(),
                        'k' => (d.hour() + 23) % 24 + 1,
                        'h' => (d.hour() + 11) % 12 + 1,
                        'K' => d.hour() % 12,
                        'm' => d.minute(),
                        's' => d.second(),
                        'S' => d.timestamp_subsec_millis() / 10u32.pow(3 - *width as u32),
                        _ => return Err(Error::Unsupported),
                    };
                    out.extend(
                        format!("{value:0width$}")
                            .bytes()
                            .map(|b| self.digits[(b - b'0') as usize]),
                    );
                }
            }
        }
        Ok(out)
    }
    pub fn parse(&self, mut text: &str) -> Result<i64> {
        let (mut year, mut month, mut day) = (1970, 1, 1);
        let (mut hour, mut minute, mut second, mut millis) = (0, 0, 0, 0);
        let mut period = None;
        let mut weekday = None;
        for token in &self.tokens {
            let (field, val) = match token {
                Token::Literal(s) => {
                    text = text.strip_prefix(s).ok_or(Error::Parse)?;
                    continue;
                }
                Token::Names(key, values) => {
                    let (name, value) = values
                        .iter()
                        .find(|(s, _)| text.starts_with(s))
                        .ok_or(Error::Parse)?;
                    text = &text[name.len()..];
                    (*key, *value)
                }
                Token::Numeric(key, width) => {
                    let max = match key {
                        'y' if *width != 2 => 4,
                        'S' => *width,
                        _ => 2,
                    };
                    let mut n = 0;
                    let mut len = 0;
                    while let Some(c) = text.chars().next()
                        && len < max
                    {
                        let Some(i) = self
                            .digits
                            .iter()
                            .position(|&d| d == c)
                            .or_else(|| c.to_digit(10).map(|d| d as usize))
                        else {
                            break;
                        };
                        n = n * 10 + i as u32;
                        len += 1;
                        text = &text[c.len_utf8()..];
                    }
                    if len < *width {
                        return Err(Error::Parse);
                    }
                    if *key == 'y' && *width == 2 {
                        n += if n >= 70 { 1900 } else { 2000 };
                    }
                    if *key == 'S' {
                        n *= 10u32.pow(3 - len as u32);
                    }
                    (*key, n)
                }
            };
            match field {
                'y' if val != 0 => year = val as i32,
                'M' | 'L' => month = val,
                'd' => day = val,
                'H' if val < 24 => hour = val,
                'k' if (1..=24).contains(&val) => hour = val % 24,
                'h' if (1..=12).contains(&val) => hour = val % 12,
                'K' if val < 12 => hour = val,
                'm' => minute = val,
                's' => second = val,
                'S' => millis = val,
                'a' => period = Some(val),
                'E' => weekday = Some(val),
                _ => return Err(Error::Parse),
            }
        }
        if !text.is_empty() {
            return Err(Error::Parse);
        }
        if let Some(am_pm) = period {
            hour = hour % 12 + 12 * am_pm;
        }
        let date = NaiveDate::from_ymd_opt(year, month, day).ok_or(Error::Parse)?;
        if weekday.is_some_and(|n| n != date.weekday().number_from_monday()) {
            return Err(Error::Parse);
        }
        let local = date
            .and_hms_milli_opt(hour, minute, second, millis)
            .ok_or(Error::Parse)?;
        let time_ms = self
            .zone
            .from_local_datetime(&local)
            .single()
            .ok_or(Error::Parse)?
            .timestamp_millis();
        Calendar::at(self.zone, time_ms)?;
        Ok(time_ms)
    }
}

fn tokenize(pattern: &str, names: &Names) -> Result<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut chars = pattern.chars().peekable();
    let mut literal = String::new();
    let mut quoted = false;
    while let Some(key) = chars.next() {
        if key == '\'' {
            if chars.next_if_eq(&'\'').is_some() {
                literal.push('\'');
            } else {
                quoted = !quoted;
            }
            continue;
        }
        if quoted || !key.is_ascii_alphabetic() {
            literal.push(key);
            continue;
        }
        if !literal.is_empty() {
            tokens.push(Token::Literal(std::mem::take(&mut literal)));
        }
        let mut width = 1;
        while chars.next_if_eq(&key).is_some() {
            width += 1;
        }
        match (key, width) {
            ('M' | 'L', 3..=4) | ('a', 1..=5) | ('E', 1..=4) => {
                let sub = key
                    .to_string()
                    .repeat(width)
                    .parse()
                    .map_err(|_| Error::Parse)?;
                let mut values = Vec::new();
                let count = match key {
                    'a' => 2,
                    'E' => 7,
                    _ => 12,
                };
                for n in 1..=count {
                    // January 1st, 2024 was a Monday.
                    let (dt, value) = match key {
                        'a' => (sample(1, 1, (n - 1) * 12)?, n - 1),
                        'E' => (sample(1, n, 0)?, n),
                        _ => (sample(n, 1, 0)?, n),
                    };
                    let label = spell(names, &sub, &dt)?;
                    if label.is_empty() {
                        return Err(Error::Unsupported);
                    }
                    values.push((label, u32::from(value)));
                }
                values.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
                tokens.push(Token::Names(key, values));
            }
            ('y', 1..=4)
            | ('M' | 'L' | 'd' | 'H' | 'h' | 'k' | 'K' | 'm' | 's', 1..=2)
            | ('S', 1..=3) => tokens.push(Token::Numeric(key, width)),
            _ => return Err(Error::Unsupported),
        }
    }
    if quoted {
        return Err(Error::Parse);
    }
    if !literal.is_empty() {
        tokens.push(Token::Literal(literal));
    }
    Ok(tokens)
}
