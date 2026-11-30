// SPDX-License-Identifier: GPL-3.0-only
//! Minimal Apple XML Plist 1.0 serializer and reader (`plistlib.FMT_XML` compatible).

use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlistValue {
    String(String),
    Bool(bool),
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
    out
}

fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// Serializes a flat sorted dictionary to Apple XML Plist 1.0 format (`plistlib.FMT_XML`).
pub fn serialize_xml_plist(dict: &BTreeMap<String, PlistValue>) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n\
         <dict>\n",
    );
    for (key, val) in dict {
        out.push_str("\t<key>");
        out.push_str(&xml_escape(key));
        out.push_str("</key>\n\t");
        match val {
            PlistValue::Bool(true) => out.push_str("<true/>\n"),
            PlistValue::Bool(false) => out.push_str("<false/>\n"),
            PlistValue::String(s) => {
                out.push_str("<string>");
                out.push_str(&xml_escape(s));
                out.push_str("</string>\n");
            }
        }
    }
    out.push_str("</dict>\n</plist>\n");
    out
}

/// Parses flat `<key>`/`<string|true|false>` entries from an Apple XML Plist 1.0 document.
pub fn parse_xml_plist(xml: &str) -> BTreeMap<String, PlistValue> {
    let mut map = BTreeMap::new();
    let mut rest = xml;
    while let Some(k_start) = rest.find("<key>") {
        let after_k = &rest[k_start + 5..];
        let Some(k_end) = after_k.find("</key>") else {
            break;
        };
        let key = xml_unescape(&after_k[..k_end]);
        rest = &after_k[k_end + 6..];
        let trimmed = rest.trim_start();
        if let Some(after) = trimmed.strip_prefix("<true/>") {
            map.insert(key, PlistValue::Bool(true));
            rest = after;
        } else if let Some(after) = trimmed.strip_prefix("<false/>") {
            map.insert(key, PlistValue::Bool(false));
            rest = after;
        } else if let Some(after_open) = trimmed.strip_prefix("<string>")
            && let Some(s_end) = after_open.find("</string>")
        {
            let val = xml_unescape(&after_open[..s_end]);
            map.insert(key, PlistValue::String(val));
            rest = &after_open[s_end + 9..];
        } else if let Some(after) = trimmed.strip_prefix("<string/>") {
            map.insert(key, PlistValue::String(String::new()));
            rest = after;
        }
    }
    map
}

pub(crate) fn insert_privacy_descriptions(dict: &mut BTreeMap<String, PlistValue>) {
    for (key, desc) in [
        (
            "NSCameraUsageDescription",
            "Shiraz provides camera access to this Android app after you grant it camera permission.",
        ),
        (
            "NSMicrophoneUsageDescription",
            "Shiraz provides microphone access to this Android app after you grant it microphone permission.",
        ),
        (
            "NSLocationUsageDescription",
            "Shiraz provides location access to this Android app after you grant it location permission.",
        ),
        (
            "NSLocationWhenInUseUsageDescription",
            "Shiraz provides location access to this Android app while in use after you grant it location permission.",
        ),
    ] {
        dict.insert(key.to_owned(), PlistValue::String(desc.to_owned()));
    }
}
