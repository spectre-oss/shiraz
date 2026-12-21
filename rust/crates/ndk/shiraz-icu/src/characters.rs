// SPDX-License-Identifier: GPL-3.0-only
//! Character properties and simple (single scalar) case mappings.
pub use icu::properties::props;
use icu::{
    casemap::CaseMapper,
    properties::{CodePointSetData, PropertyNamesShort},
};
use props::{BidiClass, GeneralCategory as Category, GeneralCategoryGroup as Group, Script};

pub fn property<P: props::EnumeratedProperty>(c: char) -> P {
    P::for_char(c)
}
pub fn integer_property<P: props::EnumeratedProperty>(c: char) -> u32 {
    property::<P>(c).to_u32()
}
pub fn has_property<P: props::BinaryProperty>(c: char) -> bool {
    CodePointSetData::new::<P>().contains(c)
}
pub fn category(c: char) -> Category {
    property(c)
}
pub fn direction(c: char) -> BidiClass {
    property(c)
}
pub fn script(c: char) -> Script {
    property(c)
}
pub fn script_name(s: Script) -> Option<&'static str> {
    PropertyNamesShort::<Script>::new().get(s)
}
pub fn is_alpha(c: char) -> bool {
    Group::Letter.contains(category(c))
}
pub fn is_digit(c: char) -> bool {
    category(c) == Category::DecimalNumber
}
pub fn is_alphanumeric(c: char) -> bool {
    is_alpha(c) || is_digit(c)
}
pub fn is_defined(c: char) -> bool {
    category(c) != Category::Unassigned
}
pub fn is_unicode_whitespace(c: char) -> bool {
    has_property::<props::WhiteSpace>(c)
}
/// ICU's POSIX whitespace includes the four information separators.
pub fn is_space(c: char) -> bool {
    is_unicode_whitespace(c) || matches!(c, '\u{1c}'..='\u{1f}')
}
/// Java whitespace excludes non-breaking spaces and NEXT LINE.
pub fn is_whitespace(c: char) -> bool {
    is_space(c) && !matches!(c, '\u{85}' | '\u{a0}' | '\u{2007}' | '\u{202f}')
}
pub fn lower(c: char) -> char {
    CaseMapper::new().simple_lowercase(c)
}
pub fn upper(c: char) -> char {
    CaseMapper::new().simple_uppercase(c)
}
pub fn title(c: char) -> char {
    CaseMapper::new().simple_titlecase(c)
}
pub fn fold(c: char, turkic: bool) -> char {
    if turkic {
        CaseMapper::new().simple_fold_turkic(c)
    } else {
        CaseMapper::new().simple_fold(c)
    }
}
