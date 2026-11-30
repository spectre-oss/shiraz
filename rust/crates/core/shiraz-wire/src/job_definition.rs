// SPDX-License-Identifier: GPL-3.0-only
//! Versioned job definition and `PersistableBundle` validator (`job_definition.py`, `JobDefinition.java`).

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;

use serde_json::Value;
use shiraz_types::ComponentName;
use shiraz_types::limits::{MAX_JOB_DEFINITION_BYTES, MAX_JOB_LAUNCH_BYTES};

use crate::error::{Result, WireError};
use crate::json_strict;

pub const MAX_BYTES: usize = MAX_JOB_DEFINITION_BYTES;
pub const MAX_LAUNCH_BYTES: usize = MAX_JOB_LAUNCH_BYTES;
pub const MAX_DEPTH: usize = 8;
pub const MAX_MAP_ENTRIES: usize = 1024;
pub const MAX_ARRAY_ENTRIES: usize = 1024;
pub const MAX_ELEMENT_BUDGET: i64 = 4096;
pub const MIN_PERIODIC_INTERVAL_MS: i64 = 900_000;
pub const MIN_PERIODIC_FLEX_MS: i64 = 300_000;
pub const MIN_INITIAL_BACKOFF_MS: i64 = 10_000;

/// Preserves integer vs floating-point JSON representation for `double` / `double[]` extras
/// so canonical JSON output matches Python `job_definition.py` (`json.dumps`) byte-for-byte.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PersistableDouble {
    Int(i64),
    UInt(u64),
    Float(f64),
}

impl PersistableDouble {
    pub fn as_f64(self) -> f64 {
        match self {
            Self::Int(n) => n as f64,
            Self::UInt(n) => n as f64,
            Self::Float(f) => f,
        }
    }

    pub fn is_finite(self) -> bool {
        match self {
            Self::Int(_) | Self::UInt(_) => true,
            Self::Float(f) => f.is_finite(),
        }
    }
}

impl From<f64> for PersistableDouble {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

impl From<i64> for PersistableDouble {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<u64> for PersistableDouble {
    fn from(value: u64) -> Self {
        Self::UInt(value)
    }
}

impl From<i32> for PersistableDouble {
    fn from(value: i32) -> Self {
        Self::Int(i64::from(value))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum PersistableValue {
    Boolean(bool),
    Int(i32),
    Long(i64),
    Double(PersistableDouble),
    String(Option<String>),
    BooleanArray(Option<Vec<bool>>),
    IntArray(Option<Vec<i32>>),
    LongArray(Option<Vec<i64>>),
    DoubleArray(Option<Vec<PersistableDouble>>),
    StringArray(Option<Vec<Option<String>>>),
    Bundle(Option<PersistableBundle>),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PersistableBundle(pub BTreeMap<String, PersistableValue>);

#[derive(Debug, Clone, PartialEq)]
pub struct JobDefinition {
    pub version: u8,
    pub id: i32,
    pub component: ComponentName,
    pub persisted: bool,
    pub minimum_latency_ms: i64,
    pub deadline_ms: Option<i64>,
    pub interval_ms: i64,
    pub flex_ms: i64,
    pub initial_backoff_ms: i64,
    pub backoff_policy: u8,
    pub extras: PersistableBundle,
    pub requires_storage_not_low: Option<bool>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct JobLaunch {
    pub version: u8,
    pub definition: JobDefinition,
    pub deadline_expired: bool,
}

fn strict_int(val: &Value, low: i64, high: i64) -> Result<i64> {
    if val.is_boolean() || val.is_f64() {
        return Err(WireError::JobDefinition("Invalid job integer".to_owned()));
    }
    let n = val
        .as_i64()
        .ok_or_else(|| WireError::JobDefinition("Invalid job integer".to_owned()))?;
    if !(low..=high).contains(&n) {
        return Err(WireError::JobDefinition("Invalid job integer".to_owned()));
    }
    Ok(n)
}

fn strict_bool(val: &Value, msg: &str) -> Result<bool> {
    val.as_bool()
        .ok_or_else(|| WireError::JobDefinition(msg.to_owned()))
}

fn check_string_chars(val: &Value, max_chars: usize) -> Result<&str> {
    let s = val
        .as_str()
        .ok_or_else(|| WireError::JobDefinition("Invalid job string".to_owned()))?;
    if s.chars().count() > max_chars {
        return Err(WireError::JobDefinition("Invalid job string".to_owned()));
    }
    Ok(s)
}

struct BundleBudget {
    remaining: i64,
    string_bytes: usize,
}

impl BundleBudget {
    fn account_string(&mut self, s: &str, max_chars: usize) -> Result<()> {
        if s.chars().count() > max_chars {
            return Err(WireError::JobDefinition("Invalid job string".to_owned()));
        }
        self.string_bytes = self.string_bytes.saturating_add(s.len());
        if self.string_bytes > MAX_BYTES {
            return Err(WireError::JobDefinition("Job extras byte limit".to_owned()));
        }
        Ok(())
    }

    fn consume(&mut self, count: i64) -> Result<()> {
        self.remaining -= count;
        if self.remaining < 0 {
            return Err(WireError::JobDefinition(
                "Job extra element limit".to_owned(),
            ));
        }
        Ok(())
    }
}

fn parse_bundle(val: &Value, depth: usize, budget: &mut BundleBudget) -> Result<PersistableBundle> {
    if depth > MAX_DEPTH {
        return Err(WireError::JobDefinition(
            "Job extras nesting limit".to_owned(),
        ));
    }
    let obj = val
        .as_object()
        .ok_or_else(|| WireError::JobDefinition("Job extras must be object".to_owned()))?;
    if obj.len() > MAX_MAP_ENTRIES {
        return Err(WireError::JobDefinition(
            "Job extras count limit".to_owned(),
        ));
    }
    let mut map = BTreeMap::new();
    for (key, node_val) in obj {
        budget.account_string(key, 1024)?;
        budget.consume(1)?;
        let node = node_val
            .as_object()
            .ok_or_else(|| WireError::JobDefinition("Invalid job extra node".to_owned()))?;
        if node.len() != 2 || !node.contains_key("type") || !node.contains_key("value") {
            return Err(WireError::JobDefinition(
                "Invalid job extra node".to_owned(),
            ));
        }
        let kind = check_string_chars(&node["type"], 16)?;
        let item = &node["value"];
        let parsed = match kind {
            "bundle" => {
                if item.is_null() {
                    PersistableValue::Bundle(None)
                } else {
                    PersistableValue::Bundle(Some(parse_bundle(item, depth + 1, budget)?))
                }
            }
            "boolean" => PersistableValue::Boolean(strict_bool(item, "Invalid boolean extra")?),
            "int" => {
                let v = strict_int(item, i64::from(i32::MIN), i64::from(i32::MAX))? as i32;
                PersistableValue::Int(v)
            }
            "long" => PersistableValue::Long(strict_int(item, i64::MIN, i64::MAX)?),
            "double" => {
                let d = parse_finite_double(item)?;
                PersistableValue::Double(d)
            }
            "string" => {
                if item.is_null() {
                    PersistableValue::String(None)
                } else {
                    let s = item
                        .as_str()
                        .ok_or_else(|| WireError::JobDefinition("Invalid job string".to_owned()))?;
                    budget.account_string(s, MAX_BYTES)?;
                    PersistableValue::String(Some(s.to_owned()))
                }
            }
            "boolean[]" => {
                let arr = parse_opt_array(item, budget)?;
                let vals = arr
                    .map(|items| {
                        items
                            .iter()
                            .map(|e| strict_bool(e, "Invalid boolean extra"))
                            .collect::<Result<Vec<bool>>>()
                    })
                    .transpose()?;
                PersistableValue::BooleanArray(vals)
            }
            "int[]" => {
                let arr = parse_opt_array(item, budget)?;
                let vals = arr
                    .map(|items| {
                        items
                            .iter()
                            .map(|e| {
                                strict_int(e, i64::from(i32::MIN), i64::from(i32::MAX))
                                    .map(|n| n as i32)
                            })
                            .collect::<Result<Vec<i32>>>()
                    })
                    .transpose()?;
                PersistableValue::IntArray(vals)
            }
            "long[]" => {
                let arr = parse_opt_array(item, budget)?;
                let vals = arr
                    .map(|items| {
                        items
                            .iter()
                            .map(|e| strict_int(e, i64::MIN, i64::MAX))
                            .collect::<Result<Vec<i64>>>()
                    })
                    .transpose()?;
                PersistableValue::LongArray(vals)
            }
            "double[]" => {
                let arr = parse_opt_array(item, budget)?;
                let vals = arr
                    .map(|items| {
                        items
                            .iter()
                            .map(parse_finite_double)
                            .collect::<Result<Vec<PersistableDouble>>>()
                    })
                    .transpose()?;
                PersistableValue::DoubleArray(vals)
            }
            "string[]" => {
                let arr = parse_opt_array(item, budget)?;
                let vals = arr
                    .map(|items| {
                        items
                            .iter()
                            .map(|e| {
                                if e.is_null() {
                                    Ok(None)
                                } else {
                                    let s = e.as_str().ok_or_else(|| {
                                        WireError::JobDefinition("Invalid job string".to_owned())
                                    })?;
                                    budget.account_string(s, MAX_BYTES)?;
                                    Ok(Some(s.to_owned()))
                                }
                            })
                            .collect::<Result<Vec<Option<String>>>>()
                    })
                    .transpose()?;
                PersistableValue::StringArray(vals)
            }
            _ => {
                return Err(WireError::JobDefinition(
                    "Unsupported job extra type".to_owned(),
                ));
            }
        };
        map.insert(key.clone(), parsed);
    }
    Ok(PersistableBundle(map))
}

fn parse_finite_double(item: &Value) -> Result<PersistableDouble> {
    if item.is_boolean() {
        return Err(WireError::JobDefinition("Invalid double extra".to_owned()));
    }
    if let Some(n) = item.as_i64() {
        return Ok(PersistableDouble::Int(n));
    }
    if let Some(n) = item.as_u64() {
        return Ok(PersistableDouble::UInt(n));
    }
    let d = item
        .as_f64()
        .filter(|v| v.is_finite())
        .ok_or_else(|| WireError::JobDefinition("Invalid double extra".to_owned()))?;
    Ok(PersistableDouble::Float(d))
}

fn parse_opt_array<'a>(item: &'a Value, budget: &mut BundleBudget) -> Result<Option<&'a [Value]>> {
    if item.is_null() {
        return Ok(None);
    }
    let arr = item
        .as_array()
        .ok_or_else(|| WireError::JobDefinition("Job extra array expected".to_owned()))?;
    if arr.len() > MAX_ARRAY_ENTRIES {
        return Err(WireError::JobDefinition("Job extra array limit".to_owned()));
    }
    budget.consume(arr.len() as i64)?;
    Ok(Some(arr.as_slice()))
}

fn write_json_str(out: &mut Vec<u8>, s: &str) -> Result<()> {
    serde_json::to_writer(&mut *out, s).map_err(|e| WireError::InvalidJson(e.to_string()))
}

pub(crate) fn format_python_f64(f: f64) -> Result<String> {
    if !f.is_finite() {
        return Err(WireError::JobDefinition("Non-finite double".to_owned()));
    }
    if f == 0.0 {
        return Ok(if f.is_sign_negative() {
            "-0.0".to_owned()
        } else {
            "0.0".to_owned()
        });
    }
    let raw = serde_json::to_string(&f).map_err(|e| WireError::JobDefinition(e.to_string()))?;
    let (neg, unsigned) = match raw.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, raw.as_str()),
    };
    let (mantissa, exp_val) = match unsigned.split_once(['e', 'E']) {
        Some((m, e)) => (
            m,
            e.parse::<i32>()
                .map_err(|err| WireError::JobDefinition(err.to_string()))?,
        ),
        None => (unsigned, 0),
    };
    let mut digits = String::with_capacity(mantissa.len());
    let mut dot_pos: Option<usize> = None;
    for (idx, b) in mantissa.bytes().enumerate() {
        if b == b'.' {
            dot_pos = Some(idx);
        } else {
            digits.push(b as char);
        }
    }
    let int_digits = dot_pos.unwrap_or(digits.len()) as i32;
    let mut decpt = int_digits + exp_val;
    let trimmed_leading = digits.trim_start_matches('0');
    let stripped_leading = digits.len() - trimmed_leading.len();
    decpt -= stripped_leading as i32;
    let digits = trimmed_leading.trim_end_matches('0');
    let sign = if neg { "-" } else { "" };
    if digits.is_empty() {
        return Ok(format!("{sign}0.0"));
    }
    let exp = decpt - 1;
    if (-4..16).contains(&exp) {
        if decpt <= 0 {
            Ok(format!("{sign}0.{}{digits}", "0".repeat((-decpt) as usize)))
        } else if (decpt as usize) >= digits.len() {
            Ok(format!(
                "{sign}{digits}{}.0",
                "0".repeat(decpt as usize - digits.len())
            ))
        } else {
            let split = decpt as usize;
            Ok(format!("{sign}{}.{}", &digits[..split], &digits[split..]))
        }
    } else {
        let exp_sign = if exp < 0 { '-' } else { '+' };
        let exp_abs = exp.unsigned_abs();
        if digits.len() == 1 {
            Ok(format!("{sign}{digits}e{exp_sign}{exp_abs:02}"))
        } else {
            Ok(format!(
                "{sign}{}.{}e{exp_sign}{exp_abs:02}",
                &digits[..1],
                &digits[1..]
            ))
        }
    }
}

fn format_python_double(d: PersistableDouble) -> Result<String> {
    match d {
        PersistableDouble::Int(n) => Ok(n.to_string()),
        PersistableDouble::UInt(n) => Ok(n.to_string()),
        PersistableDouble::Float(f) => format_python_f64(f),
    }
}

fn write_bundle_json(out: &mut Vec<u8>, bundle: &PersistableBundle) -> Result<()> {
    out.push(b'{');
    for (idx, (k, v)) in bundle.0.iter().enumerate() {
        if idx > 0 {
            out.push(b',');
        }
        write_json_str(out, k)?;
        out.push(b':');
        let kind = match v {
            PersistableValue::Boolean(_) => "boolean",
            PersistableValue::Int(_) => "int",
            PersistableValue::Long(_) => "long",
            PersistableValue::Double(_) => "double",
            PersistableValue::String(_) => "string",
            PersistableValue::BooleanArray(_) => "boolean[]",
            PersistableValue::IntArray(_) => "int[]",
            PersistableValue::LongArray(_) => "long[]",
            PersistableValue::DoubleArray(_) => "double[]",
            PersistableValue::StringArray(_) => "string[]",
            PersistableValue::Bundle(_) => "bundle",
        };
        out.extend_from_slice(b"{\"type\":");
        write_json_str(out, kind)?;
        out.extend_from_slice(b",\"value\":");
        match v {
            PersistableValue::Boolean(b) => {
                out.extend_from_slice(if *b { b"true" } else { b"false" });
            }
            PersistableValue::Int(i) => {
                let _ = write!(out, "{i}");
            }
            PersistableValue::Long(l) => {
                let _ = write!(out, "{l}");
            }
            PersistableValue::Double(d) => {
                out.extend_from_slice(format_python_double(*d)?.as_bytes());
            }
            PersistableValue::String(Some(text)) => write_json_str(out, text)?,
            PersistableValue::String(None)
            | PersistableValue::BooleanArray(None)
            | PersistableValue::IntArray(None)
            | PersistableValue::LongArray(None)
            | PersistableValue::DoubleArray(None)
            | PersistableValue::StringArray(None)
            | PersistableValue::Bundle(None) => out.extend_from_slice(b"null"),
            PersistableValue::BooleanArray(Some(a)) => {
                out.push(b'[');
                for (i, b) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    out.extend_from_slice(if *b { b"true" } else { b"false" });
                }
                out.push(b']');
            }
            PersistableValue::IntArray(Some(a)) => {
                out.push(b'[');
                for (i, n) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    let _ = write!(out, "{n}");
                }
                out.push(b']');
            }
            PersistableValue::LongArray(Some(a)) => {
                out.push(b'[');
                for (i, n) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    let _ = write!(out, "{n}");
                }
                out.push(b']');
            }
            PersistableValue::DoubleArray(Some(a)) => {
                out.push(b'[');
                for (i, &d) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    out.extend_from_slice(format_python_double(d)?.as_bytes());
                }
                out.push(b']');
            }
            PersistableValue::StringArray(Some(a)) => {
                out.push(b'[');
                for (i, opt) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(b',');
                    }
                    match opt {
                        Some(text) => write_json_str(out, text)?,
                        None => out.extend_from_slice(b"null"),
                    }
                }
                out.push(b']');
            }
            PersistableValue::Bundle(Some(inner)) => write_bundle_json(out, inner)?,
        }
        out.push(b'}');
    }
    out.push(b'}');
    Ok(())
}

fn validate_bundle_struct(
    bundle: &PersistableBundle,
    depth: usize,
    budget: &mut BundleBudget,
) -> Result<()> {
    if depth > MAX_DEPTH || bundle.0.len() > MAX_MAP_ENTRIES {
        return Err(WireError::JobDefinition(
            "Job extras nesting or count limit".to_owned(),
        ));
    }
    for (k, v) in &bundle.0 {
        budget.account_string(k, 1024)?;
        budget.consume(1)?;
        match v {
            PersistableValue::Boolean(_) | PersistableValue::Int(_) | PersistableValue::Long(_) => {
            }
            PersistableValue::Double(d) => {
                if !d.is_finite() {
                    return Err(WireError::JobDefinition("Invalid double extra".to_owned()));
                }
            }
            PersistableValue::String(Some(s)) => budget.account_string(s, MAX_BYTES)?,
            PersistableValue::String(None) => {}
            PersistableValue::BooleanArray(Some(a)) => {
                if a.len() > MAX_ARRAY_ENTRIES {
                    return Err(WireError::JobDefinition("Job extra array limit".to_owned()));
                }
                budget.consume(a.len() as i64)?;
            }
            PersistableValue::IntArray(Some(a)) => {
                if a.len() > MAX_ARRAY_ENTRIES {
                    return Err(WireError::JobDefinition("Job extra array limit".to_owned()));
                }
                budget.consume(a.len() as i64)?;
            }
            PersistableValue::LongArray(Some(a)) => {
                if a.len() > MAX_ARRAY_ENTRIES {
                    return Err(WireError::JobDefinition("Job extra array limit".to_owned()));
                }
                budget.consume(a.len() as i64)?;
            }
            PersistableValue::DoubleArray(Some(a)) => {
                if a.len() > MAX_ARRAY_ENTRIES {
                    return Err(WireError::JobDefinition("Job extra array limit".to_owned()));
                }
                budget.consume(a.len() as i64)?;
                if a.iter().any(|d| !d.is_finite()) {
                    return Err(WireError::JobDefinition("Invalid double extra".to_owned()));
                }
            }
            PersistableValue::StringArray(Some(a)) => {
                if a.len() > MAX_ARRAY_ENTRIES {
                    return Err(WireError::JobDefinition("Job extra array limit".to_owned()));
                }
                budget.consume(a.len() as i64)?;
                for s in a.iter().flatten() {
                    budget.account_string(s, MAX_BYTES)?;
                }
            }
            PersistableValue::BooleanArray(None)
            | PersistableValue::IntArray(None)
            | PersistableValue::LongArray(None)
            | PersistableValue::DoubleArray(None)
            | PersistableValue::StringArray(None) => {}
            PersistableValue::Bundle(Some(inner)) => {
                validate_bundle_struct(inner, depth + 1, budget)?;
            }
            PersistableValue::Bundle(None) => {}
        }
    }
    Ok(())
}

impl JobDefinition {
    pub fn validate(&self) -> Result<()> {
        if self.version != 1 && self.version != 2 {
            return Err(WireError::JobDefinition("Invalid job version".to_owned()));
        }
        if self.version == 1 && self.requires_storage_not_low.is_some() {
            return Err(WireError::JobDefinition(
                "v1 job cannot have requires_storage_not_low".to_owned(),
            ));
        }
        if self.version == 2 && self.requires_storage_not_low.is_none() {
            return Err(WireError::JobDefinition(
                "v2 job requires requires_storage_not_low".to_owned(),
            ));
        }
        if self.minimum_latency_ms < 0
            || self.deadline_ms.is_some_and(|d| d < 0)
            || self.interval_ms < 0
            || self.flex_ms < 0
            || self.initial_backoff_ms < MIN_INITIAL_BACKOFF_MS
            || self.backoff_policy > 1
        {
            return Err(WireError::JobDefinition(
                "Invalid job timing or backoff".to_owned(),
            ));
        }
        if self.interval_ms != 0 {
            let min_flex = MIN_PERIODIC_FLEX_MS.max(self.interval_ms / 20);
            if self.interval_ms < MIN_PERIODIC_INTERVAL_MS
                || self.flex_ms < min_flex
                || self.flex_ms > self.interval_ms
                || self.minimum_latency_ms != 0
                || self.deadline_ms.is_some()
            {
                return Err(WireError::JobDefinition(
                    "Invalid periodic timing".to_owned(),
                ));
            }
        } else if self.flex_ms != 0 {
            return Err(WireError::JobDefinition(
                "Flex requires periodic timing".to_owned(),
            ));
        }
        let mut budget = BundleBudget {
            remaining: MAX_ELEMENT_BUDGET,
            string_bytes: 0,
        };
        validate_bundle_struct(&self.extras, 0, &mut budget)?;
        let encoded = self.encode_json_unchecked()?;
        if encoded.len() > MAX_BYTES {
            return Err(WireError::JobDefinition(
                "Job definition byte limit".to_owned(),
            ));
        }
        Ok(())
    }

    fn write_canonical_json_unchecked(&self, out: &mut Vec<u8>) -> Result<()> {
        out.extend_from_slice(b"{\"backoff_policy\":");
        let _ = write!(out, "{}", self.backoff_policy);
        out.extend_from_slice(b",\"component\":");
        write_json_str(out, self.component.as_str())?;
        out.extend_from_slice(b",\"deadline_ms\":");
        match self.deadline_ms {
            Some(d) => {
                let _ = write!(out, "{d}");
            }
            None => out.extend_from_slice(b"null"),
        }
        out.extend_from_slice(b",\"extras\":");
        write_bundle_json(out, &self.extras)?;
        out.extend_from_slice(b",\"flex_ms\":");
        let _ = write!(out, "{}", self.flex_ms);
        out.extend_from_slice(b",\"id\":");
        let _ = write!(out, "{}", self.id);
        out.extend_from_slice(b",\"initial_backoff_ms\":");
        let _ = write!(out, "{}", self.initial_backoff_ms);
        out.extend_from_slice(b",\"interval_ms\":");
        let _ = write!(out, "{}", self.interval_ms);
        out.extend_from_slice(b",\"minimum_latency_ms\":");
        let _ = write!(out, "{}", self.minimum_latency_ms);
        out.extend_from_slice(b",\"persisted\":");
        out.extend_from_slice(if self.persisted { b"true" } else { b"false" });
        if let Some(storage) = self.requires_storage_not_low {
            out.extend_from_slice(b",\"requires_storage_not_low\":");
            out.extend_from_slice(if storage { b"true" } else { b"false" });
        }
        out.extend_from_slice(b",\"version\":");
        let _ = write!(out, "{}", self.version);
        out.push(b'}');
        Ok(())
    }

    fn encode_json_unchecked(&self) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(256);
        self.write_canonical_json_unchecked(&mut out)?;
        Ok(out)
    }

    pub fn to_canonical_json_bytes(&self) -> Result<Vec<u8>> {
        self.validate()?;
        self.encode_json_unchecked()
    }

    pub fn from_json_value(val: &Value) -> Result<Self> {
        let obj = val
            .as_object()
            .ok_or_else(|| WireError::JobDefinition("Invalid job definition fields".to_owned()))?;
        let version_val = obj
            .get("version")
            .ok_or_else(|| WireError::JobDefinition("Invalid job definition fields".to_owned()))?;
        let version = strict_int(version_val, 1, 2)? as u8;
        let mut expected = BTreeSet::from([
            "version",
            "id",
            "component",
            "persisted",
            "minimum_latency_ms",
            "deadline_ms",
            "interval_ms",
            "flex_ms",
            "initial_backoff_ms",
            "backoff_policy",
            "extras",
        ]);
        if version == 2 {
            expected.insert("requires_storage_not_low");
        }
        let actual: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
        if actual != expected {
            return Err(WireError::JobDefinition(
                "Invalid job definition fields".to_owned(),
            ));
        }
        let requires_storage_not_low = if version == 2 {
            Some(strict_bool(
                &obj["requires_storage_not_low"],
                "Invalid storage constraint",
            )?)
        } else {
            None
        };
        let id = strict_int(&obj["id"], i64::from(i32::MIN), i64::from(i32::MAX))? as i32;
        let comp_str = check_string_chars(&obj["component"], 1024)?;
        let component = ComponentName::parse(comp_str)
            .map_err(|_| WireError::JobDefinition("Invalid job component".to_owned()))?;
        let persisted = strict_bool(&obj["persisted"], "Invalid persisted flag")?;
        let minimum_latency_ms = strict_int(&obj["minimum_latency_ms"], 0, i64::MAX)?;
        let deadline_ms = if obj["deadline_ms"].is_null() {
            None
        } else {
            Some(strict_int(&obj["deadline_ms"], 0, i64::MAX)?)
        };
        let interval_ms = strict_int(&obj["interval_ms"], 0, i64::MAX)?;
        let flex_ms = strict_int(&obj["flex_ms"], 0, i64::MAX)?;
        let initial_backoff_ms =
            strict_int(&obj["initial_backoff_ms"], MIN_INITIAL_BACKOFF_MS, i64::MAX)?;
        let backoff_policy = strict_int(&obj["backoff_policy"], 0, 1)? as u8;

        let mut budget = BundleBudget {
            remaining: MAX_ELEMENT_BUDGET,
            string_bytes: 0,
        };
        let extras = parse_bundle(&obj["extras"], 0, &mut budget)?;

        let def = Self {
            version,
            id,
            component,
            persisted,
            minimum_latency_ms,
            deadline_ms,
            interval_ms,
            flex_ms,
            initial_backoff_ms,
            backoff_policy,
            extras,
            requires_storage_not_low,
        };
        def.validate()?;
        Ok(def)
    }

    pub fn decode_json(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_BYTES {
            return Err(WireError::JobDefinition(
                "Job definition byte limit".to_owned(),
            ));
        }
        let val = json_strict::parse_strict_value(bytes)?;
        Self::from_json_value(&val)
    }
}

impl JobLaunch {
    pub fn validate(&self) -> Result<()> {
        if self.version != 1 {
            return Err(WireError::JobDefinition(
                "Invalid job launch version".to_owned(),
            ));
        }
        self.definition.validate()?;
        if self.deadline_expired && self.definition.deadline_ms.is_none() {
            return Err(WireError::JobDefinition(
                "deadline_expired requires deadline_ms".to_owned(),
            ));
        }
        Ok(())
    }

    pub fn encode_json(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let mut bytes = Vec::with_capacity(256);
        bytes.extend_from_slice(b"{\"deadline_expired\":");
        bytes.extend_from_slice(if self.deadline_expired {
            b"true"
        } else {
            b"false"
        });
        bytes.extend_from_slice(b",\"definition\":");
        self.definition.write_canonical_json_unchecked(&mut bytes)?;
        bytes.extend_from_slice(b",\"version\":");
        let _ = write!(bytes, "{}", self.version);
        bytes.push(b'}');
        if bytes.len() > MAX_LAUNCH_BYTES {
            return Err(WireError::JobDefinition(
                "Job launch frame byte limit".to_owned(),
            ));
        }
        Ok(bytes)
    }

    pub fn decode_json(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > MAX_LAUNCH_BYTES {
            return Err(WireError::JobDefinition(
                "Job launch frame byte limit".to_owned(),
            ));
        }
        let val = json_strict::parse_strict_value(bytes)?;
        let obj = val
            .as_object()
            .ok_or_else(|| WireError::JobDefinition("Invalid job launch frame".to_owned()))?;
        let keys: BTreeSet<&str> = obj.keys().map(String::as_str).collect();
        if keys != BTreeSet::from(["version", "definition", "deadline_expired"]) {
            return Err(WireError::JobDefinition(
                "Invalid job launch fields".to_owned(),
            ));
        }
        let version = strict_int(&obj["version"], 1, 1)? as u8;
        let deadline_expired = strict_bool(&obj["deadline_expired"], "Invalid deadline_expired")?;
        let definition = JobDefinition::from_json_value(&obj["definition"])?;
        let launch = Self {
            version,
            definition,
            deadline_expired,
        };
        launch.validate()?;
        Ok(launch)
    }
}
