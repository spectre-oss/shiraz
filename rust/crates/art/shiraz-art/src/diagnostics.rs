// SPDX-License-Identifier: GPL-3.0-only
//! ART failure log tail extraction, missing framework symbol parsing, and `result.json` schema.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::Result;

const TAIL_WINDOW_BYTES: u64 = 65536;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxEvidence {
    pub backend: String,
    pub allow_network: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LaunchEvidence {
    pub package: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub receiver: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub job: Option<String>,
    pub exit_status: i32,
    pub apk_sha256: String,
    pub apk_unchanged: bool,
    pub runtime: String,
    pub execution_mode: String,
    pub scope: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<SandboxEvidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_framework_class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub missing_framework_method: Option<String>,
}

fn is_java_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

fn is_java_ident_or_dot(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b == b'.'
}

fn is_root_exception_line(line: &str) -> bool {
    let rest = if let Some(after_prefix) = line.strip_prefix("Exception in thread \"") {
        let Some(end_quote) = after_prefix.find('"') else {
            return false;
        };
        if after_prefix[..end_quote].contains('\n') {
            return false;
        }
        let after_quote = &after_prefix[end_quote + 1..];
        let Some(after_space) = after_quote.strip_prefix(' ') else {
            return false;
        };
        after_space
    } else {
        line
    };

    let class_end = rest.find(':').unwrap_or(rest.len());
    let class_name = &rest[..class_end];
    if class_name.is_empty() {
        return false;
    }
    let bytes = class_name.as_bytes();
    if !is_java_ident_start(bytes[0]) || !bytes.iter().all(|&b| is_java_ident_or_dot(b)) {
        return false;
    }
    class_name.ends_with("Exception") || class_name.ends_with("Error")
}

fn strip_suppressed_blocks(text: &str) -> String {
    // Matches Python `re.sub(r'(?m)^\t+Suppressed:.*(?:\n\t.*)*', '', text)` byte-for-byte.
    let mut out = String::with_capacity(text.len());
    let mut pos = 0usize;
    let bytes = text.as_bytes();
    while pos < bytes.len() {
        let line_start = pos;
        let line_end = text[pos..].find('\n').map_or(bytes.len(), |rel| pos + rel);
        let line = &text[line_start..line_end];
        if line.starts_with('\t') && line.trim_start_matches('\t').starts_with("Suppressed:") {
            let mut end = line_end;
            while end < bytes.len() && bytes[end] == b'\n' {
                let next_start = end + 1;
                if next_start < bytes.len() && bytes[next_start] == b'\t' {
                    end = text[next_start..]
                        .find('\n')
                        .map_or(bytes.len(), |rel| next_start + rel);
                } else {
                    break;
                }
            }
            pos = end;
        } else {
            let step = if line_end < bytes.len() {
                line_end + 1
            } else {
                line_end
            };
            out.push_str(&text[line_start..step]);
            pos = step;
        }
    }
    out
}

/// Bounds diagnostics to the terminal exception stack (`runtime.py:875-892`).
pub fn failure_log_tail(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let len = file.seek(SeekFrom::End(0))?;
    let start = len.saturating_sub(TAIL_WINDOW_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    let mut text = String::from_utf8_lossy(&buf).replace('\0', "");

    let mut last_fatal_end: Option<usize> = None;
    let mut offset = 0usize;
    for chunk in text.split_inclusive('\n') {
        let end = offset + chunk.len();
        let line = chunk
            .strip_suffix('\n')
            .unwrap_or(chunk)
            .strip_suffix('\r')
            .unwrap_or_else(|| chunk.strip_suffix('\n').unwrap_or(chunk));
        if line == "SHIRAZ_RUNTIME_FATAL" {
            last_fatal_end = Some(end);
        }
        offset = end;
    }
    if let Some(pos) = last_fatal_end {
        text = text[pos..].to_owned();
    }

    let mut last_root_start: Option<usize> = None;
    let mut root_off = 0usize;
    for chunk in text.split_inclusive('\n') {
        let line = chunk
            .strip_suffix('\n')
            .unwrap_or(chunk)
            .strip_suffix('\r')
            .unwrap_or_else(|| chunk.strip_suffix('\n').unwrap_or(chunk));
        if is_root_exception_line(line) {
            last_root_start = Some(root_off);
        }
        root_off += chunk.len();
    }
    if let Some(pos) = last_root_start {
        text = text[pos..].to_owned();
    }

    Ok(strip_suppressed_blocks(&text))
}

fn is_framework_slash_prefix(s: &str) -> bool {
    ["android/", "dalvik/", "libcore/", "com/android/"]
        .iter()
        .any(|prefix| s.strip_prefix(prefix).is_some_and(|rest| !rest.is_empty()))
}

fn is_framework_dot_prefix(s: &str) -> bool {
    ["android.", "dalvik.", "libcore.", "com.android."]
        .iter()
        .any(|prefix| s.strip_prefix(prefix).is_some_and(|rest| !rest.is_empty()))
}

fn is_slash_class_chars(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'/'))
}

fn is_dot_class_chars(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'.'))
}

/// Extracts a bounded missing framework class name from `stderr.log` (`runtime.py:895-907`).
pub fn missing_framework_class(path: &Path) -> Result<Option<String>> {
    let text = failure_log_tail(path)?;
    const NOCLASS_MARKER: &str = "NoClassDefFoundError: Failed resolution of: L";
    for (pos, _) in text.match_indices(NOCLASS_MARKER) {
        let rest = &text[pos + NOCLASS_MARKER.len()..];
        if let Some(semi) = rest.find(';') {
            let candidate = &rest[..semi];
            if is_framework_slash_prefix(candidate) && is_slash_class_chars(candidate) {
                return Ok(Some(candidate.replace('/', ".")));
            }
        }
    }
    const CNF_MARKER: &str = "ClassNotFoundException: ";
    for (pos, _) in text.match_indices(CNF_MARKER) {
        let rest = &text[pos + CNF_MARKER.len()..];
        let end = rest
            .find(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '$' | '.'))
            .unwrap_or(rest.len());
        let candidate = &rest[..end];
        if is_framework_dot_prefix(candidate) && is_dot_class_chars(candidate) {
            return Ok(Some(candidate.to_owned()));
        }
    }
    Ok(None)
}

fn is_method_sig_chars(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'/' | b';' | b'['))
}

/// Extracts a bounded missing framework method signature (`Class->method(sig)ret`) (`runtime.py:910-918`).
pub fn missing_framework_method(path: &Path) -> Result<Option<String>> {
    let text = failure_log_tail(path)?;
    const NSM_PREFIX: &str = "NoSuchMethodError: No ";
    const KINDS: [&str; 4] = [
        "virtual method ",
        "static method ",
        "interface method ",
        "direct method ",
    ];
    for (pos, _) in text.match_indices(NSM_PREFIX) {
        let after_prefix = &text[pos + NSM_PREFIX.len()..];
        let Some(rest) = KINDS
            .iter()
            .find_map(|kind| after_prefix.strip_prefix(kind))
        else {
            continue;
        };
        let Some(in_class_pos) = rest.find(" in class L") else {
            continue;
        };
        let method_part = &rest[..in_class_pos];
        let Some(open_paren) = method_part.find('(') else {
            continue;
        };
        let Some(close_paren) = method_part[open_paren + 1..].find(')') else {
            continue;
        };
        let name_part = &method_part[..open_paren];
        let params_part = &method_part[open_paren + 1..open_paren + 1 + close_paren];
        let ret_part = &method_part[open_paren + 1 + close_paren + 1..];
        let name_ok = !name_part.is_empty()
            && name_part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'<' | b'>'));
        let params_ok = params_part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'/' | b';' | b'['));
        let ret_ok = is_method_sig_chars(ret_part);
        if !name_ok || !params_ok || !ret_ok {
            continue;
        }
        let class_rest = &rest[in_class_pos + " in class L".len()..];
        let Some(semi) = class_rest.find(';') else {
            continue;
        };
        let cls = &class_rest[..semi];
        if is_framework_slash_prefix(cls) && is_slash_class_chars(cls) {
            return Ok(Some(format!(
                "{cls_dot}->{method_part}",
                cls_dot = cls.replace('/', ".")
            )));
        }
    }
    Ok(None)
}
