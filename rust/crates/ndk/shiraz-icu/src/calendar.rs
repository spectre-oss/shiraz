// SPDX-License-Identifier: GPL-3.0-only
//! Gregorian calendar fields and named time zones using compiled Rust data.
//! All instants are Unix milliseconds. Month numbers follow ICU (January = 0).
use crate::{Error, Result};
use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Timelike, Utc, Weekday};
use chrono_tz::OffsetComponents;
pub use chrono_tz::Tz;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Year,
    Month,
    DayOfMonth,
    DayOfYear,
    DayOfWeek,
    HourOfDay,
    Hour,
    AmPm,
    Minute,
    Second,
    Millisecond,
    /// ISO week number. DayOfWeek follows ICU numbering (Sunday = 1).
    WeekOfYear,
    /// Raw time zone offset in milliseconds, excluding daylight saving time.
    ZoneOffset,
    DstOffset,
}
#[derive(Clone, Debug)]
pub struct Calendar(pub(crate) DateTime<Tz>);

pub fn now_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_millis().min(i64::MAX as u128) as i64,
        Err(e) => -(e.duration().as_millis().min(i64::MAX as u128) as i64),
    }
}
impl Calendar {
    pub fn new(zone: Tz) -> Result<Self> {
        Self::at(zone, now_ms())
    }
    pub fn at(zone: Tz, time_ms: i64) -> Result<Self> {
        let utc = DateTime::<Utc>::from_timestamp_millis(time_ms).ok_or(Error::OutOfRange)?;
        // Keep timezone arithmetic away from chrono's representable endpoints.
        if !(1..=9999).contains(&utc.year()) {
            return Err(Error::OutOfRange);
        }
        let local = utc.with_timezone(&zone);
        if !(1..=9999).contains(&local.year()) {
            return Err(Error::OutOfRange);
        }
        Ok(Self(local))
    }
    pub fn time_ms(&self) -> i64 {
        self.0.timestamp_millis()
    }
    pub fn zone(&self) -> Tz {
        self.0.timezone()
    }
    pub fn get(&self, field: Field) -> i32 {
        let d = &self.0;
        match field {
            Field::Year => d.year(),
            Field::Month => d.month0() as i32,
            Field::DayOfMonth => d.day() as i32,
            Field::DayOfYear => d.ordinal() as i32,
            Field::DayOfWeek => d.weekday().number_from_sunday() as i32,
            Field::HourOfDay => d.hour() as i32,
            Field::Hour => (d.hour() % 12) as i32,
            Field::AmPm => (d.hour() / 12) as i32,
            Field::Minute => d.minute() as i32,
            Field::Second => d.second() as i32,
            Field::Millisecond => d.timestamp_subsec_millis() as i32,
            Field::WeekOfYear => d.iso_week().week() as i32,
            Field::ZoneOffset => d.offset().base_utc_offset().num_milliseconds() as i32,
            Field::DstOffset => d.offset().dst_offset().num_milliseconds() as i32,
        }
    }
    /// Rejects invalid dates, DST gaps and ambiguous wall times atomically.
    pub fn set(&mut self, field: Field, value: i32) -> Result<()> {
        if matches!(field, Field::ZoneOffset | Field::DstOffset) {
            return Err(Error::Unsupported);
        }
        let n = u32::try_from(value).map_err(|_| Error::OutOfRange)?;
        let local = self.0.naive_local();
        let iso = local.iso_week();
        let next = match field {
            Field::Year if (1..=9999).contains(&n) => local.with_year(value),
            Field::Month if n < 12 => local.with_month0(n),
            Field::DayOfMonth => local.with_day(n),
            Field::DayOfYear => local.with_ordinal(n),
            Field::HourOfDay => local.with_hour(n),
            Field::Hour if n < 12 => local.with_hour(local.hour() / 12 * 12 + n),
            Field::AmPm if n < 2 => local.with_hour(local.hour() % 12 + 12 * n),
            Field::Minute => local.with_minute(n),
            Field::Second => local.with_second(n),
            Field::Millisecond if n < 1000 => local.with_nanosecond(n * 1_000_000),
            Field::WeekOfYear => NaiveDate::from_isoywd_opt(iso.year(), n, local.weekday())
                .map(|date| date.and_time(local.time())),
            Field::DayOfWeek if (1..=7).contains(&n) => {
                let day = [
                    Weekday::Sun,
                    Weekday::Mon,
                    Weekday::Tue,
                    Weekday::Wed,
                    Weekday::Thu,
                    Weekday::Fri,
                    Weekday::Sat,
                ][n as usize - 1];
                NaiveDate::from_isoywd_opt(iso.year(), iso.week(), day)
                    .map(|date| date.and_time(local.time()))
            }
            _ => None,
        }
        .ok_or(Error::OutOfRange)?;
        let next = self
            .zone()
            .from_local_datetime(&next)
            .single()
            .ok_or(Error::InvalidArgument)?;
        *self = Self::at(self.zone(), next.timestamp_millis())?;
        Ok(())
    }
}
