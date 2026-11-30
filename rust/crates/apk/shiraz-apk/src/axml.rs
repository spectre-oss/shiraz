// SPDX-License-Identifier: GPL-3.0-only
//! Binary XML (AXML) and bounded plain XML parser (`src/shiraz/manifest.py`).

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};

use crate::attributes::android_attribute_name;
use crate::error::{ApkError, Result};

pub const ANDROID_NS: &str = "http://schemas.android.com/apk/res/android";
pub const NO_INDEX: u32 = 0xFFFF_FFFF;
pub const MAX_STRING_POOL_COUNT: usize = 1_000_000;
pub const MAX_XML_DEPTH: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypedValue {
    pub data_type: u8,
    pub data: u32,
    pub string_value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlAttr {
    pub namespace: Option<String>,
    pub name: String,
    pub key: String,
    pub value: String,
    pub typed: Option<TypedValue>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlNode {
    pub tag: String,
    pub namespace: Option<String>,
    pub local_name: String,
    pub attrs: Vec<XmlAttr>,
    pub children: Vec<XmlNode>,
}

impl XmlNode {
    pub fn attr(&self, ns: Option<&str>, name: &str) -> Option<&XmlAttr> {
        self.attrs
            .iter()
            .find(|a| a.namespace.as_deref() == ns && a.name == name)
    }

    pub fn android_attr(&self, name: &str) -> Option<&XmlAttr> {
        self.attr(Some(ANDROID_NS), name)
    }

    pub fn android_attr_str(&self, name: &str) -> Option<&str> {
        self.android_attr(name).map(|a| a.value.as_str())
    }

    pub fn android_ref(&self, name: &str) -> Option<u32> {
        self.android_attr(name)
            .and_then(|a| a.typed.as_ref())
            .filter(|t| t.data_type == 1 || t.data_type == 7)
            .map(|t| t.data)
    }

    pub fn children_named<'a>(&'a self, tag: &'a str) -> impl Iterator<Item = &'a XmlNode> {
        self.children
            .iter()
            .filter(move |c| c.namespace.is_none() && c.local_name == tag)
    }

    pub fn first_child_named(&self, tag: &str) -> Option<&XmlNode> {
        self.children
            .iter()
            .find(|c| c.namespace.is_none() && c.local_name == tag)
    }
}

#[inline]
fn need(data: &[u8], start: usize, len: usize, end: usize) -> Result<()> {
    let stop = start
        .checked_add(len)
        .ok_or_else(|| ApkError::Manifest("binary XML offset outside chunk".to_owned()))?;
    if stop > end || stop > data.len() {
        return Err(ApkError::Manifest(
            "binary XML offset outside chunk".to_owned(),
        ));
    }
    Ok(())
}

#[inline]
fn read_u16(data: &[u8], pos: usize, end: usize) -> Result<u16> {
    need(data, pos, 2, end)?;
    Ok(u16::from_le_bytes([data[pos], data[pos + 1]]))
}

#[inline]
fn read_u32(data: &[u8], pos: usize, end: usize) -> Result<u32> {
    need(data, pos, 4, end)?;
    Ok(u32::from_le_bytes([
        data[pos],
        data[pos + 1],
        data[pos + 2],
        data[pos + 3],
    ]))
}

#[inline]
pub(crate) fn read_length8(
    data: &[u8],
    mut pos: usize,
    string_end: usize,
) -> Result<(usize, usize)> {
    need(data, pos, 1, string_end)?;
    let first = usize::from(data[pos]);
    pos += 1;
    if first & 0x80 != 0 {
        need(data, pos, 1, string_end)?;
        let second = usize::from(data[pos]);
        pos += 1;
        Ok((((first & 0x7F) << 8) | second, pos))
    } else {
        Ok((first, pos))
    }
}

pub(crate) fn decode_utf16_le_strict(bytes: &[u8]) -> Result<String> {
    if !bytes.len().is_multiple_of(2) {
        return Err(ApkError::Manifest("invalid UTF-16 string".to_owned()));
    }
    let (chunks, _) = bytes.as_chunks::<2>();
    let units = chunks.iter().map(|c| u16::from_le_bytes([c[0], c[1]]));
    char::decode_utf16(units)
        .collect::<std::result::Result<String, _>>()
        .map_err(|_| ApkError::Manifest("invalid manifest text".to_owned()))
}

/// Validated zero-allocation index over a ResStringPool chunk inside an existing `&[u8]`.
#[derive(Debug, Clone)]
pub struct StringPoolIndex {
    pub count: usize,
    pub is_utf8: bool,
    pub utf8_replace: bool,
    pub string_start: usize,
    pub string_end: usize,
    pub offsets: Vec<u32>,
}

impl StringPoolIndex {
    pub fn parse(
        data: &[u8],
        start: usize,
        header: usize,
        end: usize,
        utf8_replace: bool,
    ) -> Result<Self> {
        if header < 28 {
            return Err(ApkError::Manifest("short string-pool header".to_owned()));
        }
        let count = read_u32(data, start + 8, end)? as usize;
        let styles = read_u32(data, start + 12, end)? as usize;
        let flags = read_u32(data, start + 16, end)?;
        let string_start_rel = read_u32(data, start + 20, end)? as usize;
        let style_start_rel = read_u32(data, start + 24, end)? as usize;

        let index_entries = count
            .checked_add(styles)
            .and_then(|v| v.checked_mul(4))
            .ok_or_else(|| ApkError::Manifest("invalid string-pool offsets".to_owned()))?;
        let index_base = start
            .checked_add(header)
            .ok_or_else(|| ApkError::Manifest("invalid string-pool offsets".to_owned()))?;
        need(data, index_base, index_entries, end)?;

        if count > MAX_STRING_POOL_COUNT || string_start_rel < header + index_entries {
            return Err(ApkError::Manifest("invalid string-pool offsets".to_owned()));
        }
        let string_start = start
            .checked_add(string_start_rel)
            .ok_or_else(|| ApkError::Manifest("invalid string-pool data range".to_owned()))?;
        let string_end = if style_start_rel != 0 {
            start
                .checked_add(style_start_rel)
                .ok_or_else(|| ApkError::Manifest("invalid string-pool data range".to_owned()))?
        } else {
            end
        };
        if string_end > end || string_end < string_start {
            return Err(ApkError::Manifest(
                "invalid string-pool data range".to_owned(),
            ));
        }

        let is_utf8 = (flags & 0x100) != 0;
        let mut offsets = Vec::with_capacity(count);
        for i in 0..count {
            let offset = read_u32(data, index_base + i * 4, end)?;
            let mut p = string_start
                .checked_add(offset as usize)
                .ok_or_else(|| ApkError::Manifest("binary XML offset outside chunk".to_owned()))?;
            if is_utf8 {
                (_, p) = read_length8(data, p, string_end)?;
                let (byte_len, str_pos) = read_length8(data, p, string_end)?;
                let term_len = byte_len
                    .checked_add(1)
                    .ok_or_else(|| ApkError::Manifest("unterminated UTF-8 string".to_owned()))?;
                need(data, str_pos, term_len, string_end)?;
                if data[str_pos + byte_len] != 0 {
                    return Err(ApkError::Manifest("unterminated UTF-8 string".to_owned()));
                }
                if !utf8_replace && std::str::from_utf8(&data[str_pos..str_pos + byte_len]).is_err()
                {
                    return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                }
            } else {
                let mut char_len = usize::from(read_u16(data, p, string_end)?);
                p += 2;
                if char_len & 0x8000 != 0 {
                    let low = usize::from(read_u16(data, p, string_end)?);
                    p += 2;
                    char_len = ((char_len & 0x7FFF) << 16) | low;
                }
                let byte_len = char_len
                    .checked_mul(2)
                    .ok_or_else(|| ApkError::Manifest("unterminated UTF-16 string".to_owned()))?;
                let total_need = byte_len
                    .checked_add(2)
                    .ok_or_else(|| ApkError::Manifest("unterminated UTF-16 string".to_owned()))?;
                need(data, p, total_need, string_end)?;
                if data[p + byte_len] != 0 || data[p + byte_len + 1] != 0 {
                    return Err(ApkError::Manifest("unterminated UTF-16 string".to_owned()));
                }
                // Validate UTF-16LE encoding upfront.
                let _ = decode_utf16_le_strict(&data[p..p + byte_len])?;
            }
            offsets.push(offset);
        }

        Ok(Self {
            count,
            is_utf8,
            utf8_replace,
            string_start,
            string_end,
            offsets,
        })
    }

    pub fn decode_at<'a>(&self, data: &'a [u8], index: u32) -> Result<Cow<'a, str>> {
        let idx = usize::try_from(index)
            .map_err(|_| ApkError::Manifest("binary XML string index outside pool".to_owned()))?;
        let offset = *self
            .offsets
            .get(idx)
            .ok_or_else(|| ApkError::Manifest("binary XML string index outside pool".to_owned()))?;
        let mut p = self.string_start + offset as usize;
        if self.is_utf8 {
            (_, p) = read_length8(data, p, self.string_end)?;
            let (byte_len, str_pos) = read_length8(data, p, self.string_end)?;
            let slice = &data[str_pos..str_pos + byte_len];
            if self.utf8_replace {
                Ok(String::from_utf8_lossy(slice))
            } else {
                let s = std::str::from_utf8(slice)
                    .map_err(|_| ApkError::Manifest("invalid manifest text".to_owned()))?;
                Ok(Cow::Borrowed(s))
            }
        } else {
            let mut char_len = usize::from(read_u16(data, p, self.string_end)?);
            p += 2;
            if char_len & 0x8000 != 0 {
                let low = usize::from(read_u16(data, p, self.string_end)?);
                p += 2;
                char_len = ((char_len & 0x7FFF) << 16) | low;
            }
            let byte_len = char_len * 2;
            Ok(Cow::Owned(decode_utf16_le_strict(&data[p..p + byte_len])?))
        }
    }
}

/// Eagerly decoded AXML string pool.
#[derive(Debug, Clone, Default)]
pub struct StringPool {
    strings: Vec<String>,
}

impl StringPool {
    pub fn parse(
        data: &[u8],
        start: usize,
        header: usize,
        end: usize,
        utf8_replace: bool,
    ) -> Result<Self> {
        let index = StringPoolIndex::parse(data, start, header, end, utf8_replace)?;
        let mut strings = Vec::with_capacity(index.count);
        for i in 0..index.count {
            strings.push(index.decode_at(data, i as u32)?.into_owned());
        }
        Ok(Self { strings })
    }

    pub fn len(&self) -> usize {
        self.strings.len()
    }

    pub fn is_empty(&self) -> bool {
        self.strings.is_empty()
    }

    pub fn get(&self, index: u32) -> Result<Option<&str>> {
        if index == NO_INDEX {
            return Ok(None);
        }
        let idx = usize::try_from(index)
            .map_err(|_| ApkError::Manifest("binary XML string index outside pool".to_owned()))?;
        self.strings
            .get(idx)
            .map(|s| Some(s.as_str()))
            .ok_or_else(|| ApkError::Manifest("binary XML string index outside pool".to_owned()))
    }
}

fn make_tag(namespace: Option<&str>, local: &str) -> String {
    match namespace {
        Some(ns) if !ns.is_empty() => format!("{{{ns}}}{local}"),
        _ => local.to_owned(),
    }
}

/// Parse compiled Android binary XML (AXML).
pub fn parse_binary_xml(data: &[u8]) -> Result<XmlNode> {
    let total = data.len();
    let kind = read_u16(data, 0, total)?;
    let header = usize::from(read_u16(data, 2, total)?);
    let chunk_total = read_u32(data, 4, total)? as usize;
    if kind != 3 || header != 8 || chunk_total != total {
        return Err(ApkError::Manifest("invalid binary XML header".to_owned()));
    }

    let mut pool = StringPool::default();
    let mut resource_ids: Vec<u32> = Vec::new();
    let mut stack: Vec<XmlNode> = Vec::new();
    let mut root: Option<XmlNode> = None;

    let mut pos = header;
    while pos < total {
        let ckind = read_u16(data, pos, total)?;
        let csize = usize::from(read_u16(data, pos + 2, total)?);
        let clen = read_u32(data, pos + 4, total)? as usize;
        if csize < 8 || clen < csize {
            return Err(ApkError::Manifest(
                "invalid binary XML chunk size".to_owned(),
            ));
        }
        need(data, pos, clen, total)?;
        let end = pos + clen;

        match ckind {
            0x0001 => {
                pool = StringPool::parse(data, pos, csize, end, false)?;
            }
            0x0180 => {
                if csize != 8 || !(clen - csize).is_multiple_of(4) {
                    return Err(ApkError::Manifest("invalid XML resource map".to_owned()));
                }
                let count = (clen - csize) / 4;
                if count > pool.len() {
                    return Err(ApkError::Manifest("invalid XML resource map".to_owned()));
                }
                resource_ids.clear();
                resource_ids.reserve(count);
                for i in 0..count {
                    resource_ids.push(read_u32(data, pos + csize + i * 4, end)?);
                }
            }
            0x0102 => {
                if csize != 16 {
                    return Err(ApkError::Manifest("unsupported XML node header".to_owned()));
                }
                let ns_idx = read_u32(data, pos + 16, end)?;
                let name_idx = read_u32(data, pos + 20, end)?;
                let attr_start = usize::from(read_u16(data, pos + 24, end)?);
                let attr_size = usize::from(read_u16(data, pos + 26, end)?);
                let count = usize::from(read_u16(data, pos + 28, end)?);
                if attr_size < 20 || attr_start < 20 {
                    return Err(ApkError::Manifest("invalid attribute layout".to_owned()));
                }
                let namespace = pool
                    .get(ns_idx)?
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                let local_name = pool
                    .get(name_idx)?
                    .ok_or_else(|| ApkError::Manifest("element without name".to_owned()))?
                    .to_owned();
                let tag = make_tag(namespace.as_deref(), &local_name);

                let first = pos
                    .checked_add(16)
                    .and_then(|v| v.checked_add(attr_start))
                    .ok_or_else(|| ApkError::Manifest("invalid attribute layout".to_owned()))?;
                let attr_bytes = attr_size
                    .checked_mul(count)
                    .ok_or_else(|| ApkError::Manifest("invalid attribute layout".to_owned()))?;
                need(data, first, attr_bytes, end)?;

                let mut attrs = Vec::with_capacity(count);
                let mut seen_keys = HashSet::with_capacity(count);

                for i in 0..count {
                    let a = first + i * attr_size;
                    let ans = read_u32(data, a, end)?;
                    let aname = read_u32(data, a + 4, end)?;
                    let raw = read_u32(data, a + 8, end)?;
                    let value_size = read_u16(data, a + 12, end)?;
                    let reserved = *data.get(a + 14).ok_or_else(|| {
                        ApkError::Manifest("binary XML offset outside chunk".to_owned())
                    })?;
                    let dtype = *data.get(a + 15).ok_or_else(|| {
                        ApkError::Manifest("binary XML offset outside chunk".to_owned())
                    })?;
                    let value = read_u32(data, a + 16, end)?;

                    if value_size != 8 || reserved != 0 {
                        return Err(ApkError::Manifest(
                            "invalid typed attribute value".to_owned(),
                        ));
                    }

                    let mut attr_ns = pool.get(ans)?.filter(|s| !s.is_empty()).map(str::to_owned);
                    let raw_name = pool
                        .get(aname)?
                        .ok_or_else(|| ApkError::Manifest("attribute without name".to_owned()))?;
                    let mut attr_name = raw_name.to_owned();

                    let ident = usize::try_from(aname)
                        .ok()
                        .and_then(|idx| resource_ids.get(idx).copied())
                        .unwrap_or(0);
                    if (ident >> 24) == 1 {
                        attr_ns = Some(ANDROID_NS.to_owned());
                        attr_name = android_attribute_name(ident)
                            .map(str::to_owned)
                            .filter(|s| !s.is_empty())
                            .or_else(|| (!attr_name.is_empty()).then_some(attr_name))
                            .unwrap_or_else(|| format!("@0x{ident:08x}"));
                    } else if ident != 0 && attr_name.is_empty() {
                        attr_name = format!("@0x{ident:08x}");
                    }

                    let key = make_tag(attr_ns.as_deref(), &attr_name);
                    if seen_keys.contains(&key) {
                        if ident != 0 {
                            continue;
                        }
                        return Err(ApkError::Manifest("duplicate XML attribute".to_owned()));
                    }
                    seen_keys.insert(key.clone());

                    let typed_string = if dtype == 3 {
                        pool.get(value)?.map(str::to_owned)
                    } else {
                        None
                    };
                    let text = if raw != NO_INDEX {
                        pool.get(raw)?.unwrap_or("").to_owned()
                    } else if dtype == 3 {
                        typed_string.clone().unwrap_or_default()
                    } else if dtype == 0x12 {
                        if value != 0 { "true" } else { "false" }.to_owned()
                    } else if dtype == 0x10 || dtype == 0x11 {
                        value.to_string()
                    } else {
                        format!("@0x{value:08x}")
                    };

                    attrs.push(XmlAttr {
                        namespace: attr_ns,
                        name: attr_name,
                        key,
                        value: text,
                        typed: Some(TypedValue {
                            data_type: dtype,
                            data: value,
                            string_value: typed_string,
                        }),
                    });
                }

                if stack.is_empty() && root.is_some() {
                    return Err(ApkError::Manifest("multiple XML roots".to_owned()));
                }
                stack.push(XmlNode {
                    tag,
                    namespace,
                    local_name,
                    attrs,
                    children: Vec::new(),
                });
                if stack.len() > MAX_XML_DEPTH {
                    return Err(ApkError::Manifest(
                        "manifest nesting exceeds limit".to_owned(),
                    ));
                }
            }
            0x0103 => {
                let ns_idx = read_u32(data, pos + 16, end)?;
                let name_idx = read_u32(data, pos + 20, end)?;
                let namespace = pool.get(ns_idx)?.filter(|s| !s.is_empty());
                let local = pool
                    .get(name_idx)?
                    .ok_or_else(|| ApkError::Manifest("unbalanced XML elements".to_owned()))?;
                let tag = make_tag(namespace, local);
                let Some(completed) = stack.pop() else {
                    return Err(ApkError::Manifest("unbalanced XML elements".to_owned()));
                };
                if completed.tag != tag {
                    return Err(ApkError::Manifest("unbalanced XML elements".to_owned()));
                }
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(completed);
                } else {
                    root = Some(completed);
                }
            }
            _ => {}
        }

        pos = end;
    }

    if !stack.is_empty() {
        return Err(ApkError::Manifest("incomplete XML document".to_owned()));
    }
    root.ok_or_else(|| ApkError::Manifest("incomplete XML document".to_owned()))
}

fn contains_ascii_ci(haystack: &[u8], needle_upper: &[u8]) -> bool {
    if needle_upper.is_empty() || haystack.len() < needle_upper.len() {
        return false;
    }
    haystack
        .windows(needle_upper.len())
        .any(|w| w.eq_ignore_ascii_case(needle_upper))
}

fn is_xml_name_start(ch: char) -> bool {
    ch.is_ascii_alphabetic()
        || ch == '_'
        || ch == ':'
        || ('\u{00C0}'..='\u{00D6}').contains(&ch)
        || ('\u{00D8}'..='\u{00F6}').contains(&ch)
        || ('\u{00F8}'..='\u{02FF}').contains(&ch)
        || ('\u{0370}'..='\u{037D}').contains(&ch)
        || ('\u{037F}'..='\u{1FFF}').contains(&ch)
        || ('\u{200C}'..='\u{200D}').contains(&ch)
        || ('\u{2070}'..='\u{218F}').contains(&ch)
        || ('\u{2C00}'..='\u{2FEF}').contains(&ch)
        || ('\u{3001}'..='\u{D7FF}').contains(&ch)
        || ('\u{F900}'..='\u{FDCF}').contains(&ch)
        || ('\u{FDF0}'..='\u{FFFD}').contains(&ch)
        || ('\u{10000}'..='\u{EFFFF}').contains(&ch)
}

fn is_xml_name_char(ch: char) -> bool {
    is_xml_name_start(ch)
        || ch.is_ascii_digit()
        || ch == '-'
        || ch == '.'
        || ch == '\u{00B7}'
        || ('\u{0300}'..='\u{036F}').contains(&ch)
        || ('\u{203F}'..='\u{2040}').contains(&ch)
}

#[inline]
fn is_xml_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x09 | 0x0A | 0x0D | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF
    )
}

fn normalize_attr_whitespace(raw: &str) -> Cow<'_, str> {
    if !raw.contains(['\r', '\n', '\t']) {
        return Cow::Borrowed(raw);
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push(' ');
            }
            '\n' | '\t' => out.push(' '),
            other => out.push(other),
        }
    }
    Cow::Owned(out)
}

fn unescape_xml_text(raw: &str) -> Result<String> {
    if !raw.contains('&') {
        return Ok(raw.to_owned());
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after_amp = &rest[amp + 1..];
        let Some(semi) = after_amp.find(';') else {
            return Err(ApkError::Manifest("invalid manifest text".to_owned()));
        };
        let entity = &after_amp[..semi];
        match entity {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ if entity.starts_with("#x") => {
                let hex = &entity[2..];
                if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                }
                let code = u32::from_str_radix(hex, 16)
                    .map_err(|_| ApkError::Manifest("invalid manifest text".to_owned()))?;
                let ch = char::from_u32(code)
                    .filter(|&c| is_xml_char(c))
                    .ok_or_else(|| ApkError::Manifest("invalid manifest text".to_owned()))?;
                out.push(ch);
            }
            _ if entity.starts_with('#') => {
                let dec = &entity[1..];
                if dec.is_empty() || !dec.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                }
                let code = dec
                    .parse::<u32>()
                    .map_err(|_| ApkError::Manifest("invalid manifest text".to_owned()))?;
                let ch = char::from_u32(code)
                    .filter(|&c| is_xml_char(c))
                    .ok_or_else(|| ApkError::Manifest("invalid manifest text".to_owned()))?;
                out.push(ch);
            }
            _ => return Err(ApkError::Manifest("invalid manifest text".to_owned())),
        }
        rest = &after_amp[semi + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

struct PlainXmlParser<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> PlainXmlParser<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    fn rem(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.src.as_bytes().get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn starts_with(&self, pat: &str) -> bool {
        self.rem().starts_with(pat)
    }

    fn consume(&mut self, pat: &str) -> Result<()> {
        if self.starts_with(pat) {
            self.pos += pat.len();
            Ok(())
        } else {
            Err(ApkError::Manifest("invalid manifest text".to_owned()))
        }
    }

    fn parse_name(&mut self) -> Result<&'a str> {
        let start = self.pos;
        let mut chars = self.rem().char_indices();
        let Some((_, first)) = chars.next() else {
            return Err(ApkError::Manifest("invalid manifest text".to_owned()));
        };
        if !is_xml_name_start(first) {
            return Err(ApkError::Manifest("invalid manifest text".to_owned()));
        }
        let mut end = first.len_utf8();
        for (idx, ch) in chars {
            if is_xml_name_char(ch) {
                end = idx + ch.len_utf8();
            } else {
                break;
            }
        }
        self.pos += end;
        Ok(&self.src[start..self.pos])
    }

    fn skip_misc(&mut self) -> Result<()> {
        loop {
            self.skip_ws();
            if self.starts_with("<!--") {
                self.pos += 4;
                let Some(end) = self.rem().find("-->") else {
                    return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                };
                if self.rem()[..end].contains("--") {
                    return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                }
                self.pos += end + 3;
            } else if self.starts_with("<?") {
                self.pos += 2;
                let Some(end) = self.rem().find("?>") else {
                    return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                };
                self.pos += end + 2;
            } else {
                break;
            }
        }
        Ok(())
    }

    fn parse_attr_value(&mut self) -> Result<String> {
        let quote = match self.rem().as_bytes().first().copied() {
            Some(b'"') => '"',
            Some(b'\'') => '\'',
            _ => return Err(ApkError::Manifest("invalid manifest text".to_owned())),
        };
        self.pos += 1;
        let Some(rel_end) = self.rem().find(quote) else {
            return Err(ApkError::Manifest("invalid manifest text".to_owned()));
        };
        let raw = &self.rem()[..rel_end];
        if raw.contains('<') {
            return Err(ApkError::Manifest("invalid manifest text".to_owned()));
        }
        self.pos += rel_end + 1;
        let normalized = normalize_attr_whitespace(raw);
        unescape_xml_text(&normalized)
    }

    fn parse_document(&mut self) -> Result<XmlNode> {
        self.skip_misc()?;
        if !self.starts_with("<") {
            return Err(ApkError::Manifest("invalid manifest text".to_owned()));
        }

        struct Frame {
            raw_tag: String,
            namespace: Option<String>,
            local_name: String,
            attrs: Vec<XmlAttr>,
            children: Vec<XmlNode>,
            ns_scope: BTreeMap<String, String>,
        }

        let mut stack: Vec<Frame> = Vec::new();
        let mut root: Option<XmlNode> = None;

        while self.pos < self.src.len() {
            if stack.is_empty() {
                self.skip_misc()?;
                if self.pos >= self.src.len() {
                    break;
                }
                if root.is_some() {
                    return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                }
            }

            if self.starts_with("<!--") {
                self.pos += 4;
                let Some(end) = self.rem().find("-->") else {
                    return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                };
                if self.rem()[..end].contains("--") {
                    return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                }
                self.pos += end + 3;
                continue;
            }
            if self.starts_with("<?") {
                self.pos += 2;
                let Some(end) = self.rem().find("?>") else {
                    return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                };
                self.pos += end + 2;
                continue;
            }
            if self.starts_with("<![CDATA[") {
                if stack.is_empty() {
                    return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                }
                self.pos += 9;
                let Some(end) = self.rem().find("]]>") else {
                    return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                };
                self.pos += end + 3;
                continue;
            }
            if self.starts_with("</") {
                self.pos += 2;
                let close_tag = self.parse_name()?;
                self.skip_ws();
                self.consume(">")?;
                let Some(frame) = stack.pop() else {
                    return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                };
                if frame.raw_tag != close_tag {
                    return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                }
                let node = XmlNode {
                    tag: make_tag(frame.namespace.as_deref(), &frame.local_name),
                    namespace: frame.namespace,
                    local_name: frame.local_name,
                    attrs: frame.attrs,
                    children: frame.children,
                };
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(node);
                } else {
                    root = Some(node);
                }
                continue;
            }
            if self.starts_with("<") {
                self.pos += 1;
                let raw_tag = self.parse_name()?.to_owned();
                let mut raw_attrs: Vec<(String, String)> = Vec::new();
                let mut seen_raw = HashSet::new();
                let mut self_closing = false;

                loop {
                    let before_ws = self.pos;
                    self.skip_ws();
                    if self.starts_with("/>") {
                        self.pos += 2;
                        self_closing = true;
                        break;
                    }
                    if self.starts_with(">") {
                        self.pos += 1;
                        break;
                    }
                    if self.pos == before_ws {
                        return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                    }
                    let attr_qname = self.parse_name()?.to_owned();
                    self.skip_ws();
                    self.consume("=")?;
                    self.skip_ws();
                    let val = self.parse_attr_value()?;
                    if !seen_raw.insert(attr_qname.clone()) {
                        return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                    }
                    raw_attrs.push((attr_qname, val));
                }

                let mut ns_scope = stack.last().map(|p| p.ns_scope.clone()).unwrap_or_default();
                let mut normal_attrs = Vec::with_capacity(raw_attrs.len());
                for (qname, val) in raw_attrs {
                    if qname == "xmlns" {
                        if val.is_empty() {
                            ns_scope.remove("");
                        } else {
                            ns_scope.insert(String::new(), val);
                        }
                    } else if let Some(prefix) = qname.strip_prefix("xmlns:") {
                        if prefix.is_empty() || val.is_empty() {
                            return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                        }
                        ns_scope.insert(prefix.to_owned(), val);
                    } else {
                        normal_attrs.push((qname, val));
                    }
                }

                let (elem_ns, elem_local) = match raw_tag.split_once(':') {
                    Some((prefix, local)) => {
                        if prefix.is_empty() || local.is_empty() || local.contains(':') {
                            return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                        }
                        let uri = ns_scope.get(prefix).ok_or_else(|| {
                            ApkError::Manifest("invalid manifest text".to_owned())
                        })?;
                        (Some(uri.clone()), local.to_owned())
                    }
                    None => (ns_scope.get("").cloned(), raw_tag.clone()),
                };

                let mut attrs = Vec::with_capacity(normal_attrs.len());
                let mut seen_resolved = HashSet::with_capacity(normal_attrs.len());
                for (qname, val) in normal_attrs {
                    let (ans, aname) = match qname.split_once(':') {
                        Some((prefix, local)) => {
                            if prefix.is_empty() || local.is_empty() || local.contains(':') {
                                return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                            }
                            let uri = ns_scope.get(prefix).ok_or_else(|| {
                                ApkError::Manifest("invalid manifest text".to_owned())
                            })?;
                            (Some(uri.clone()), local.to_owned())
                        }
                        None => (None, qname),
                    };
                    let key = make_tag(ans.as_deref(), &aname);
                    if !seen_resolved.insert(key.clone()) {
                        return Err(ApkError::Manifest("invalid manifest text".to_owned()));
                    }
                    attrs.push(XmlAttr {
                        namespace: ans,
                        name: aname,
                        key,
                        value: val,
                        typed: None,
                    });
                }

                if self_closing {
                    if stack.len() + 1 > MAX_XML_DEPTH {
                        return Err(ApkError::Manifest(
                            "manifest nesting exceeds limit".to_owned(),
                        ));
                    }
                    let node = XmlNode {
                        tag: make_tag(elem_ns.as_deref(), &elem_local),
                        namespace: elem_ns,
                        local_name: elem_local,
                        attrs,
                        children: Vec::new(),
                    };
                    if let Some(parent) = stack.last_mut() {
                        parent.children.push(node);
                    } else {
                        root = Some(node);
                    }
                } else {
                    stack.push(Frame {
                        raw_tag,
                        namespace: elem_ns,
                        local_name: elem_local,
                        attrs,
                        children: Vec::new(),
                        ns_scope,
                    });
                    if stack.len() > MAX_XML_DEPTH {
                        return Err(ApkError::Manifest(
                            "manifest nesting exceeds limit".to_owned(),
                        ));
                    }
                }
                continue;
            }

            if stack.is_empty() {
                return Err(ApkError::Manifest("invalid manifest text".to_owned()));
            }
            // Text node inside element
            let next_lt = self.rem().find('<').unwrap_or(self.rem().len());
            let text_chunk = &self.rem()[..next_lt];
            if text_chunk.contains("]]>") {
                return Err(ApkError::Manifest("invalid manifest text".to_owned()));
            }
            let _ = unescape_xml_text(text_chunk)?;
            self.pos += next_lt;
        }

        if !stack.is_empty() {
            return Err(ApkError::Manifest("invalid manifest text".to_owned()));
        }
        root.ok_or_else(|| ApkError::Manifest("invalid manifest text".to_owned()))
    }
}

/// Parse bounded plain XML (rejecting `<!DOCTYPE` and `<!ENTITY` case-insensitively).
pub fn parse_plain_xml(data: &[u8]) -> Result<XmlNode> {
    if contains_ascii_ci(data, b"<!DOCTYPE") || contains_ascii_ci(data, b"<!ENTITY") {
        return Err(ApkError::Manifest(
            "XML entities are not accepted".to_owned(),
        ));
    }
    let text = std::str::from_utf8(data)
        .map_err(|_| ApkError::Manifest("invalid manifest text".to_owned()))?;
    if !text.chars().all(is_xml_char) {
        return Err(ApkError::Manifest("invalid manifest text".to_owned()));
    }
    let mut parser = PlainXmlParser::new(text);
    parser.parse_document()
}

/// Parse either plain XML (leading whitespace + `<`) or compiled AXML.
pub fn parse_xml(data: &[u8]) -> Result<XmlNode> {
    if data.trim_ascii_start().starts_with(b"<") {
        parse_plain_xml(data)
    } else {
        parse_binary_xml(data)
    }
}
