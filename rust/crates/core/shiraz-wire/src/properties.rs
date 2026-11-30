// SPDX-License-Identifier: GPL-3.0-only
//! Java `Properties.load(Reader)` compatible encoder (`runtime.py:properties_text`).

use std::collections::BTreeMap;

fn escape_component(input: &str, out: &mut String) {
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x0c' => out.push_str("\\f"),
            ' ' => out.push_str("\\ "),
            '=' => out.push_str("\\="),
            ':' => out.push_str("\\:"),
            '#' => out.push_str("\\#"),
            '!' => out.push_str("\\!"),
            c if (c as u32) < 32 => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
}

pub fn encode_properties_text<'a, I, K, V>(entries: I) -> String
where
    I: IntoIterator<Item = (K, Option<V>)>,
    K: AsRef<str> + 'a,
    V: AsRef<str> + 'a,
{
    let mut sorted: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in entries {
        if let Some(val) = v {
            sorted.insert(k.as_ref().to_owned(), val.as_ref().to_owned());
        }
    }
    let mut out = String::new();
    for (k, v) in sorted {
        escape_component(&k, &mut out);
        out.push('=');
        escape_component(&v, &mut out);
        out.push('\n');
    }
    out
}

pub fn properties_text(values: &BTreeMap<String, Option<String>>) -> String {
    encode_properties_text(values.iter().map(|(k, v)| (k.as_str(), v.as_deref())))
}
