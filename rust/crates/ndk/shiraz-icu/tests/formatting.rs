// SPDX-License-Identifier: GPL-3.0-only
use shiraz_icu::{
    Error,
    calendar::{Calendar, Field, Tz, now_ms},
    date::{DateFormat, Style},
    number::NumberFormat,
};

#[test]
fn decimal_round_trip_across_numbering_systems() {
    for tag in [
        "en_US",
        "de_AT",
        "fr_FR",
        "fa_IR",
        "bn",
        "hi_IN",
        "ar_EG",
        "en-u-nu-arab",
    ] {
        let f = NumberFormat::new(&tag.parse().unwrap()).unwrap();
        for n in [0, 12345, -123456789, 999_999_999_999] {
            let formatted = f.format_integer(n);
            assert_eq!(f.parse(&formatted), Ok(n as f64), "{tag} {formatted}");
        }
        for n in [-123_456.789, -0.5, 0.0, 0.125, 12345.25] {
            let formatted = f.format_double(n).unwrap();
            assert_eq!(f.parse(&formatted), Ok(n), "{tag} {formatted}");
        }
    }
    let en = NumberFormat::new(&"en".parse().unwrap()).unwrap();
    assert_eq!(en.format_double(12345.6789).unwrap(), "12,345.679");
    assert_eq!(en.format_double(f64::NAN), Err(Error::InvalidArgument));
    for malformed in ["", "12,34", "0.1.2", "1.2,3", "-", "10e9", "12,345$"] {
        assert_eq!(en.parse(malformed), Err(Error::Parse));
    }
}

#[test]
fn calendar_fields_and_wall_clock_gaps() {
    assert!(now_ms() > 0);
    let mut cal = Calendar::at(Tz::UTC, 0).unwrap();
    assert_eq!(cal.get(Field::Year), 1970);
    assert_eq!(cal.get(Field::DayOfWeek), 5);
    cal.set(Field::Year, 2026).unwrap();
    assert_eq!(cal.get(Field::Year), 2026);
    cal.set(Field::Month, 1).unwrap();
    assert_eq!(cal.set(Field::DayOfMonth, 29), Err(Error::OutOfRange));
    cal.set(Field::Year, 2024).unwrap();
    cal.set(Field::DayOfMonth, 29).unwrap();
    cal.set(Field::Hour, 3).unwrap();
    cal.set(Field::AmPm, 1).unwrap();
    assert_eq!(cal.get(Field::HourOfDay), 15);
    cal.set(Field::Millisecond, 999).unwrap();
    assert_eq!(cal.time_ms() % 1000, 999);
    let zone: Tz = "Europe/Vienna".parse().unwrap();
    let mut d = Calendar::at(zone, 0).unwrap();
    d.set(Field::Year, 2026).unwrap();
    d.set(Field::Month, 2).unwrap();
    d.set(Field::DayOfMonth, 29).unwrap();
    let before = d.time_ms();
    assert_eq!(d.set(Field::HourOfDay, 2), Err(Error::InvalidArgument));
    assert_eq!(d.time_ms(), before);
}

#[test]
fn named_timezone_and_millisecond_pattern() {
    let en = "en-US".parse().unwrap();
    let f = DateFormat::with_pattern(
        &en,
        "Europe/Vienna".parse().unwrap(),
        "yyyy-MM-dd'T'HH:mm:ss.SSS",
    )
    .unwrap();
    assert_eq!(f.format(123).unwrap(), "1970-01-01T01:00:00.123");
    assert_eq!(f.parse("1970-01-01T01:00:00.123"), Ok(123));
    for bad in [
        "2026-03-29T02:30:00.000",
        "2026-10-25T02:30:00.000",
        "2026-02-29T02:30:00.000",
        "2026-01-01T25:00:00.000",
    ] {
        assert_eq!(f.parse(bad), Err(Error::Parse), "{bad}");
    }
    let f = DateFormat::with_pattern(&en, Tz::UTC, "EEEE, MMMM d, yyyy h:mm:ss a").unwrap();
    assert_eq!(
        f.format(0).unwrap(),
        "Thursday, January 1, 1970 12:00:00 AM"
    );
    assert_eq!(f.parse(&f.format(0).unwrap()), Ok(0));
    assert!(f.parse("Friday, January 1, 1970 12:00:00 AM").is_err());
}

#[test]
fn local_date_styles() {
    for tag in [
        "en-US", "fr-FR", "de-AT", "hi-IN", "ar-EG", "ja-JP", "fa-IR",
    ] {
        for style in [Style::Short, Style::Medium, Style::Long] {
            let fmt = DateFormat::new(&tag.parse().unwrap(), Tz::UTC, style)
                .unwrap_or_else(|e| panic!("{tag} {style:?}: {e:?}"));
            for ms in [1_707_901_200_000, 1_798_392_599_000] {
                let text = fmt.format(ms).unwrap();
                assert_eq!(fmt.parse(&text), Ok(ms), "{tag} {style:?} {text}");
            }
        }
    }
}

#[test]
fn calendar_ordinals_weeks_and_raw_dst_offsets() {
    use Field::*;
    let _current = Calendar::new(Tz::UTC).unwrap();
    let mut cal = Calendar::at(Tz::UTC, 0).unwrap();
    for (field, n) in [
        (Year, 2024),
        (DayOfYear, 60),
        (Hour, 5),
        (AmPm, 1),
        (Minute, 26),
        (Second, 31),
        (Millisecond, 764),
    ] {
        cal.set(field, n).unwrap();
        assert_eq!(cal.get(field), n);
    }
    assert_eq!(cal.get(Month), 1);
    assert_eq!(cal.get(DayOfMonth), 29);
    assert_eq!(cal.get(WeekOfYear), 9);
    cal.set(DayOfWeek, 1).unwrap();
    assert_eq!(cal.get(DayOfMonth), 3);
    assert_eq!(cal.get(Month), 2);
    cal.set(WeekOfYear, 28).unwrap();
    assert_eq!(cal.get(DayOfWeek), 1);
    assert_eq!(cal.get(Month), 6);
    let at = cal.time_ms();
    for (field, n) in [
        (Year, 0),
        (Hour, 12),
        (WeekOfYear, 54),
        (Minute, 60),
        (DayOfWeek, 8),
        (AmPm, 2),
        (Millisecond, 1000),
    ] {
        assert_eq!(cal.set(field, n), Err(Error::OutOfRange));
        assert_eq!(cal.time_ms(), at);
    }
    assert_eq!(cal.set(ZoneOffset, -30000), Err(Error::Unsupported));
    let local = Calendar::at("Europe/Vienna".parse().unwrap(), at).unwrap();
    assert_eq!(local.get(ZoneOffset), 3_600_000);
    assert_eq!(local.get(DstOffset), 3_600_000);
    assert_eq!(local.get(HourOfDay), 19);
    assert_eq!(
        Calendar::at(Tz::UTC, 253402300800000).unwrap_err(),
        Error::OutOfRange
    );
    assert_eq!(
        Calendar::at("Asia/Tokyo".parse().unwrap(), 253402300799999).unwrap_err(),
        Error::OutOfRange
    );
}

#[test]
fn date_pattern_syntax_and_strict_width() {
    let en = "en-US".parse().unwrap();
    let pattern = |s| DateFormat::with_pattern(&en, Tz::UTC, s);
    for invalid in ["", "yyyy 'unfinished", "MMMMM", "yyyy-MM-dd HH:mm:ss.SSSS"] {
        assert!(pattern(invalid).is_err(), "{invalid}");
    }
    let quoted = pattern("yyyy-MM-dd 'at' HH 'o''clock'").unwrap();
    let midnight = "1970-01-01 at 00 o'clock";
    assert_eq!(quoted.format(0).unwrap(), midnight);
    assert_eq!(quoted.parse(midnight), Ok(0));
    assert_eq!(quoted.parse(&format!("{midnight}!")), Err(Error::Parse));
    assert_eq!(quoted.parse("1970-1-01 at 00 o'clock"), Err(Error::Parse));
    for (spec, time, ms) in [
        ("kk:mm", "24:00", 0),
        ("kk:mm", "03:15", 11_700_000),
        ("K:mm a", "0:00 AM", 0),
        ("K:mm a", "0:00 PM", 43_200_000),
    ] {
        let f = pattern(spec).unwrap();
        assert_eq!(f.parse(time), Ok(ms));
        assert_eq!(f.format(ms).unwrap(), time);
    }
}

#[test]
fn numbers_reject_overflow_and_excess_input() {
    let f = NumberFormat::new(&"en".parse().unwrap()).unwrap();
    for size in [320, 4097] {
        assert_eq!(f.parse(&"9".repeat(size)), Err(Error::OutOfRange));
    }
    assert_eq!(f.parse("+628"), Ok(628.0));
    assert!(f.parse("−0.000").unwrap().is_sign_negative());
}
