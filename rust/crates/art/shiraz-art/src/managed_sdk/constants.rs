// SPDX-License-Identifier: GPL-3.0-only
//! Fill gaps in public SDK constants. Use the actual framework class as
//! the base, preserving its methods, existing fields and initialization.
mod catalog;

use super::dex;
use shiraz_types::android::SdkLevel;
use smali::types::SmaliClass;
use std::ops::RangeInclusive;

use catalog::CLASSES;
struct Owner(&'static str, &'static [Group]);
struct Group(RangeInclusive<u16>, &'static [(&'static str, Value)]);
enum Value {
    Int(i32),
    Long(i64),
    Text(&'static str),
}

pub(super) fn include(names: &mut Vec<&'static str>, sdk: SdkLevel) {
    for Owner(name, groups) in CLASSES {
        if groups.iter().any(|g| g.0.contains(&sdk.level())) && !names.contains(name) {
            names.push(name);
        }
    }
}

pub(super) fn extend(classes: &mut [SmaliClass], sdk: SdkLevel) {
    for class in classes {
        let name = class.name.as_jni_type();
        let Ok(index) = CLASSES.binary_search_by_key(&name.as_str(), |c| c.0) else {
            continue;
        };
        for Group(levels, fields) in CLASSES[index].1 {
            if !levels.contains(&sdk.level()) {
                continue;
            }
            for (key, value) in *fields {
                match value {
                    Value::Int(n) => dex::int_constants(class, &[(key, *n)]),
                    Value::Long(n) => dex::long_constant(class, key, *n),
                    Value::Text(s) => dex::string_constant(class, key, s),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn catalog_has_unique_versioned_names() {
        assert!(CLASSES.windows(2).all(|pair| pair[0].0 < pair[1].0));
        for (api, expected) in (27..=33).zip([953, 1014, 1136, 1188, 1294, 1294, 1357]) {
            let mut keys = BTreeSet::new();
            for Owner(owner, groups) in CLASSES {
                for Group(range, fields) in *groups {
                    if range.contains(&api) {
                        for (name, _) in *fields {
                            assert!(
                                keys.insert((owner, name)),
                                "duplicate {owner} {name} on API {api}"
                            );
                        }
                    }
                }
            }
            assert_eq!(keys.len(), expected, "API {api}");
        }
    }
}
