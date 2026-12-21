// SPDX-License-Identifier: GPL-3.0-only
//! Unicode counterparts of the tests in tests/ndk_log_icu.cpp.
use shiraz_icu::{
    boundary::*,
    characters::{props::*, *},
    collation::*,
    locale::Locale,
    text::{self, Converter, Normalization, Text},
    transliteration::Transliterator,
    *,
};
use std::cmp::Ordering;

#[test]
fn scalar_properties_and_simple_casing() {
    assert_eq!(error_name(None), "U_ZERO_ERROR");
    assert_eq!(lower('A'), 'a');
    assert_eq!(upper('z'), 'Z');
    assert_eq!(title('a'), 'A');
    assert_eq!(fold('ß', false), 'ß');
    assert!(is_alpha('A') && is_digit('9') && is_alphanumeric('5'));
    assert!(is_digit('۷') && !is_digit('³'));
    assert!(is_space(' ') && is_whitespace(' ') && is_unicode_whitespace(' '));
    assert!(is_space('\u{a0}') && !is_whitespace('\u{a0}'));
    assert!(is_space('\u{1d}') && !is_unicode_whitespace('\u{1d}'));
    assert!(is_defined('A'));
    assert_eq!(category('A'), GeneralCategory::UppercaseLetter);
    assert_eq!(integer_property::<GeneralCategory>('A'), 1);
    assert_eq!(direction('A'), BidiClass::LeftToRight);
    assert!(has_property::<Alphabetic>('A'));
    assert_eq!(script_name(script('ا')), Some("Arab"));
}

#[test]
fn locale_sensitive_casefold_and_normalization() {
    let en: Locale = "en_US".parse().unwrap();
    assert_eq!(
        (en.language(), en.region(), en.script()),
        ("en", Some("US"), None)
    );
    assert_eq!(en.language_tag(), "en-US");
    let script: Locale = "zh-hant-tw".parse().unwrap();
    assert_eq!(script.script(), Some("Hant"));
    assert_eq!(script.canonical_name(), "zh_Hant_TW");
    assert_eq!(
        Locale::default().language_tag().parse::<Locale>().unwrap(),
        Locale::default()
    );
    let tr: Locale = "tr".parse().unwrap();
    assert_eq!(tr.lower("Iİ"), "ıi");
    let f: Locale = "fr".parse().unwrap();
    let upper = f.upper("café");
    assert_eq!(upper, "CAFÉ");
    assert_eq!(
        text::compare_ignore_case("café", &upper, false),
        Ordering::Equal
    );
    assert_eq!(text::fold("Straße", false), "strasse");
    let decomposed = Normalization::Nfd.normalize("café");
    assert_eq!(decomposed.encode_utf16().count(), 5);
    assert!(Normalization::Nfd.is_normalized(&decomposed));
    assert!(!Normalization::Nfc.is_normalized(&decomposed));
    assert_eq!(Normalization::Nfc.normalize(&decomposed), "café");
    assert_eq!(Normalization::Nfkc.normalize("ﬁ"), "fi");
    assert_eq!(Normalization::Nfkd.normalize("ﬁ"), "fi");
}

#[test]
fn strict_utf_and_converters() {
    let units = text::from_utf8("café".as_bytes()).unwrap();
    assert_eq!(text::terminated_length(&units), 4);
    assert_eq!(text::to_utf8(&units).unwrap(), "café");
    assert_eq!(text::compare(&[1, 2, 0, 3], &[1, 2]), Ordering::Equal);
    assert_eq!(Text::from_utf16(&units).unwrap().as_str(), "café");
    assert_eq!(Text::from_utf8(b"Shiraz").unwrap().utf16().len(), 6);
    assert_eq!(text::to_utf8(&[0xdc00]), Err(Error::InvalidCharacter));
    assert_eq!(text::from_utf8(&[0xf5]), Err(Error::InvalidCharacter));
    for name in [
        "UTF-8",
        "UTF-16",
        "UTF-16BE",
        "UTF-16LE",
        "ISO-8859-1",
        "windows-1252",
    ] {
        let c = Converter::new(name).unwrap();
        assert_eq!(c.decode(&c.encode(&units).unwrap()).unwrap(), units);
    }
    assert_eq!(
        Converter::new("ascii").unwrap().encode(&units),
        Err(Error::InvalidCharacter)
    );
    assert_eq!(Converter::new("utf8").unwrap().name(), "UTF-8");
    assert!(Converter::new("unknown").is_err());
}

#[test]
fn break_iteration_and_bidi_use_utf16_indices() {
    let words: Vec<_> = "hello world".encode_utf16().collect();
    let mut breaks = Breaks::new(Kind::Word, &words);
    assert_eq!(breaks.first(), 0);
    assert_eq!(breaks.advance(), Some(5));
    assert_eq!(breaks.current(), 5);
    assert_eq!(breaks.last(), 11);
    assert_eq!(breaks.previous(), Some(6));
    assert_eq!(breaks.following(5), Some(6));
    assert_eq!(breaks.preceding(6), Some(5));
    breaks.set_text(&[]);
    assert_eq!(breaks.advance(), None);
    assert_eq!(breaks.previous(), None);
    let joined: Vec<_> = "a🦊e\u{301}".encode_utf16().collect();
    assert_eq!(
        Breaks::new(Kind::Character, &joined).offsets(),
        [0, 1, 3, 5]
    );
    for kind in [Kind::Line, Kind::Sentence] {
        assert_eq!(Breaks::new(kind, &words).last(), 11);
    }
    let bidi = Bidi::paragraph(&words, None);
    assert_eq!(bidi.direction, Direction::Ltr);
    assert_eq!(bidi.visual_runs.len(), 1);
    let mixed = Bidi::paragraph(&"abc שלום".encode_utf16().collect::<Vec<_>>(), None);
    assert_eq!(mixed.direction, Direction::Mixed);
    assert!(mixed.visual_runs[1].level.is_rtl());
    assert_eq!(mixed.visual_runs[1].range, 4..8);
    assert!(Bidi::paragraph(&[], None).visual_runs.is_empty());
}

#[test]
fn collator_settings_and_transliteration() {
    let mut c = Collator::new(&"en_US".parse().unwrap()).unwrap();
    c.set(Attribute::Strength(Strength::Primary)).unwrap();
    assert_eq!(c.attributes().strength, Strength::Primary);
    assert_eq!(c.compare("apple", "banana"), Ordering::Less);
    assert_eq!(c.compare("ä", "a"), Ordering::Equal);
    assert_eq!(c.compare_utf16(&[65], &[97]), Ordering::Equal);
    c.set(Attribute::Numeric(CollationNumericOrdering::True))
        .unwrap();
    assert_eq!(c.compare("2", "10"), Ordering::Less);
    let transform = Transliterator::new("Latin-ASCII").unwrap();
    assert_eq!(transform.convert("café").unwrap(), "cafe");
    let mut word = "a café 🦊".encode_utf16().collect::<Vec<_>>();
    assert_eq!(transform.replace(&mut word, 2..6), Ok(6));
    assert_eq!(text::to_utf8(&word).unwrap(), "a cafe 🦊");
    assert!(Transliterator::new("not-a-transform").is_err());
}

#[test]
fn pinned_properties_and_compatibility_casing() {
    // The host reference uses Unicode 17.0. These assignments distinguish
    // Unicode 16, 17 and 18, including a change to an existing character.
    assert_eq!(UNICODE_VERSION, [17, 0, 0, 0]);
    assert!(is_alpha('\u{323b0}')); // CJK extension J
    assert!(!is_defined('\u{558}'));
    assert_eq!(direction('\u{1b3a}'), BidiClass::NonspacingMark);
    assert_eq!(text::fold("Iİ", true), "ıi");
    assert_eq!(text::compare_ignore_case("I", "ı", true), Ordering::Equal);
    for form in [Normalization::Nfkc, Normalization::Nfkd] {
        assert!(!form.is_normalized("㍍"));
        assert!(form.is_normalized(&form.normalize("㍍")));
    }
}

#[test]
fn strict_encoding_boundaries_preserve_explicit_byte_order() {
    for name in ["US-ASCII", "ISO-8859-1", "UTF-16", "UTF-16BE", "UTF-16LE"] {
        let c = Converter::new(name).unwrap();
        assert_eq!(c.name(), name);
    }
    let input = [0xff, 0xfe, 0x3e, 0xd8, 0x8a, 0xdd];
    let fox = [0xd83e, 0xdd8a];
    assert_eq!(Converter::Utf16.decode(&input).unwrap(), fox);
    assert_eq!(
        Converter::Utf16Le.decode(&input).unwrap(),
        [0xfeff, fox[0], fox[1]]
    );
    assert_eq!(Converter::Utf16Be.decode(&[0, 65]).unwrap(), [65]);
    assert_eq!(Converter::Utf16.decode(&[0, 65]).unwrap(), [65]);
    for (codec, bytes) in [
        (Converter::Ascii, &[0x80][..]),
        (Converter::Utf16, &input[..3]),
        (Converter::Utf16, &input[..4]),
        (Converter::Utf16Le, &input[4..]),
        (Converter::new("SHIFT_JIS").unwrap(), &[0x81][..]),
        (Converter::new("UTF-8").unwrap(), &[0xc0, 0x80][..]),
    ] {
        assert_eq!(codec.decode(bytes), Err(Error::InvalidCharacter));
    }
    for codec in [Converter::Latin1, Converter::new("windows-1252").unwrap()] {
        assert_eq!(codec.encode(&fox), Err(Error::InvalidCharacter));
    }
    assert_eq!(Converter::Latin1.decode(&[0x80]).unwrap(), [0x80]);
    assert_eq!(
        Converter::new("windows-1252")
            .unwrap()
            .decode(&[0x80])
            .unwrap(),
        [0x20ac]
    );
}

#[test]
fn transliteration_limits_and_partial_utf16_edits() {
    let rules = Transliterator::new("NFKC;Any-Upper;Any-Lower;NFD").unwrap();
    assert_eq!(rules.convert("ﬁßÉ").unwrap(), "fisse\u{301}");
    let mut text = text::from_utf8("🦊É!".as_bytes()).unwrap();
    let before = text.clone();
    assert_eq!(rules.replace(&mut text, 1..3), Err(Error::InvalidCharacter));
    assert_eq!(rules.replace(&mut text, 2..5), Err(Error::OutOfRange));
    assert_eq!(text, before);
    assert_eq!(rules.replace(&mut text, 2..3), Ok(4));
    assert_eq!(text::to_utf8(&text).unwrap(), "🦊e\u{301}!");
    for invalid in ["x".repeat(1025), "NFC;".repeat(33)] {
        assert!(matches!(
            Transliterator::new(&invalid),
            Err(Error::OutOfRange)
        ));
    }
    assert_eq!(
        rules.convert(&"x".repeat(4 * 1024 * 1024 + 1)),
        Err(Error::OutOfRange)
    );
    let expand = Transliterator::new("NFD").unwrap();
    assert_eq!(expand.convert(&"é".repeat(1500000)), Err(Error::OutOfRange));
}

/// Regression values from the original Shiraz ICU shim using Unicode 17.
/// In ascending scalar order, hash little-endian 32-bit results of
/// u_tolower, u_toupper, u_totitle, u_foldCase (default and Turkic),
/// u_charType, u_charDirection, u_getIntPropertyValue(UCHAR_SCRIPT),
/// u_isalpha, u_isdigit, u_isalnum, u_isspace, u_isWhitespace,
/// u_isUWhiteSpace and u_isdefined. Restart CRC-32 at every plane.
/// Storing these checksums avoids a 64 MiB fixture and a native test dependency.
#[test]
fn every_unicode_scalar_matches_the_reference_by_plane() {
    const EXPECTED: [u32; 17] = [
        0x2f706eb3, 0xa871d6e5, 0x1be54eea, 0xf9d845d9, 0x200a7c6e, 0xcec320ae, 0x26e9c3af,
        0xc8209f6f, 0x3643fce8, 0xd88aa028, 0x30a04329, 0xde691fe9, 0x3b84836a, 0xd54ddfaa,
        0xabb8336f, 0xdb1b3334, 0x1265aebb,
    ];
    let mut planes = EXPECTED.map(|_| crc32fast::Hasher::new());
    for c in char::MIN..=char::MAX {
        let row = [
            lower(c) as u32,
            upper(c) as u32,
            title(c) as u32,
            fold(c, false) as u32,
            fold(c, true) as u32,
            integer_property::<GeneralCategory>(c),
            integer_property::<BidiClass>(c),
            integer_property::<Script>(c),
            is_alpha(c) as u32,
            is_digit(c) as u32,
            is_alphanumeric(c) as u32,
            is_space(c) as u32,
            is_whitespace(c) as u32,
            is_unicode_whitespace(c) as u32,
            is_defined(c) as u32,
        ];
        planes[(c as usize) >> 16].update(row.map(u32::to_le_bytes).as_flattened());
    }
    for (plane, hasher) in planes.into_iter().enumerate() {
        assert_eq!(hasher.finalize(), EXPECTED[plane], "Unicode plane {plane}");
    }
}
