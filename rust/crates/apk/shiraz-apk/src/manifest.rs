// SPDX-License-Identifier: GPL-3.0-only
//! Android manifest extraction from AXML or plain XML (`src/shiraz/manifest.py`).

use std::collections::{BTreeSet, HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::axml::{ANDROID_NS, XmlNode, parse_xml};
use crate::error::{ApkError, Result};

pub(crate) const MAX_ACTIVITIES: usize = 1024;
const MAX_METADATA_PER_COMPONENT: usize = 128;
const MAX_TOTAL_METADATA_ENTRIES: usize = 4096;
const MAX_TOTAL_METADATA_BYTES: usize = 4 * 1024 * 1024;
const MAX_STR_NAME_LEN: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MetaDataVal {
    Int(i64),
    Str(String),
    Null,
}

impl MetaDataVal {
    pub fn to_prop_string(&self) -> String {
        match self {
            Self::Int(n) => n.to_string(),
            Self::Str(s) => s.clone(),
            Self::Null => "None".to_owned(),
        }
    }

    pub fn to_opt_prop_string(&self) -> Option<String> {
        match self {
            Self::Int(n) => Some(n.to_string()),
            Self::Str(s) => Some(s.clone()),
            Self::Null => None,
        }
    }

    pub fn metadata_byte_len(&self) -> usize {
        match self {
            Self::Int(n) => n.to_string().len(),
            Self::Str(s) => s.len(),
            Self::Null => 4,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MetaDataEntry {
    pub name: String,
    pub name_resource: Option<u32>,
    pub kind: String,
    pub value: MetaDataVal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntentFilter {
    pub priority: String,
    pub action: Vec<String>,
    pub category: Vec<String>,
    pub scheme: Vec<String>,
    pub mime: Vec<String>,
    pub unsupported_data: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherActivity {
    pub name: Option<String>,
    pub target: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityDecl {
    pub name: String,
    pub launch_mode: i32,
    pub config_changes: i32,
    pub screen_orientation: i32,
    pub theme: u32,
    pub filters: Vec<IntentFilter>,
    pub label: Option<String>,
    #[serde(rename = "labelRes")]
    pub label_res: Option<u32>,
    pub enabled: Option<String>,
    #[serde(rename = "enabledRes")]
    pub enabled_res: Option<u32>,
    #[serde(rename = "exportedRes")]
    pub exported_res: Option<u32>,
    pub exported: String,
    #[serde(rename = "directBootAware")]
    pub direct_boot_aware: Option<String>,
    pub process: String,
    pub permission: Option<String>,
    #[serde(rename = "parentActivityName")]
    pub parent_activity_name: Option<String>,
    pub metadata: Vec<MetaDataEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActivityAlias {
    pub name: String,
    pub target: String,
    pub enabled: Option<String>,
    pub exported: String,
    pub permission: Option<String>,
    #[serde(default)]
    pub filters: Vec<IntentFilter>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceDecl {
    pub name: String,
    pub enabled: Option<String>,
    #[serde(rename = "enabledRes")]
    pub enabled_res: Option<u32>,
    #[serde(rename = "exportedRes")]
    pub exported_res: Option<u32>,
    pub process: String,
    pub isolated: Option<String>,
    pub exported: String,
    pub permission: Option<String>,
    #[serde(rename = "directBootAware")]
    pub direct_boot_aware: Option<String>,
    #[serde(rename = "foregroundServiceType")]
    pub foreground_service_type: i32,
    #[serde(rename = "stopWithTask")]
    pub stop_with_task: Option<String>,
    #[serde(rename = "externalService")]
    pub external_service: Option<String>,
    #[serde(rename = "singleUser")]
    pub single_user: Option<String>,
    #[serde(rename = "useAppZygote")]
    pub use_app_zygote: Option<String>,
    #[serde(rename = "allowSharedIsolatedProcess")]
    pub allow_shared_isolated_process: Option<String>,
    pub filters: Vec<IntentFilter>,
    pub metadata: Vec<MetaDataEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReceiverDecl {
    pub enabled: Option<String>,
    pub exported: Option<String>,
    pub permission: Option<String>,
    #[serde(rename = "directBootAware")]
    pub direct_boot_aware: Option<String>,
    pub name: String,
    pub process: String,
    #[serde(rename = "enabledRes")]
    pub enabled_res: Option<u32>,
    #[serde(rename = "exportedRes")]
    pub exported_res: Option<u32>,
    pub metadata: Vec<MetaDataEntry>,
    pub filters: Vec<IntentFilter>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderDecl {
    pub name: String,
    pub filters: Vec<IntentFilter>,
    pub authorities: Option<String>,
    pub enabled: Option<String>,
    pub access_metadata_version: u32,
    pub permission: Option<String>,
    #[serde(rename = "readPermission")]
    pub read_permission: Option<String>,
    #[serde(rename = "writePermission")]
    pub write_permission: Option<String>,
    pub has_path_permissions: bool,
    pub exported: Option<String>,
    #[serde(rename = "grantUriPermissions")]
    pub grant_uri_permissions: Option<String>,
    pub multiprocess: Option<String>,
    #[serde(rename = "initOrder")]
    pub init_order: Option<String>,
    pub metadata: Vec<MetaDataEntry>,
    pub process: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeatureDecl {
    pub name: Option<String>,
    pub version: i32,
    #[serde(rename = "reqGlEsVersion")]
    pub req_gl_es_version: i32,
    pub flags: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigurationDecl {
    #[serde(
        rename = "reqTouchScreen",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub req_touch_screen: Option<i32>,
    #[serde(
        rename = "reqKeyboardType",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub req_keyboard_type: Option<i32>,
    #[serde(
        rename = "reqNavigation",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub req_navigation: Option<i32>,
    #[serde(
        rename = "reqInputFeatures",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub req_input_features: Option<i32>,
    #[serde(rename = "reqGlEsVersion")]
    pub req_gl_es_version: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstrumentationDecl {
    #[serde(rename = "targetProcesses")]
    pub target_processes: Option<String>,
    #[serde(rename = "handleProfiling")]
    pub handle_profiling: Option<String>,
    #[serde(rename = "functionalTest")]
    pub functional_test: Option<String>,
    pub label: Option<String>,
    pub name: String,
    #[serde(rename = "targetPackage")]
    pub target_package: String,
    pub metadata: Vec<MetaDataEntry>,
    #[serde(rename = "iconRes")]
    pub icon_res: u32,
    #[serde(rename = "logoRes")]
    pub logo_res: u32,
    #[serde(rename = "bannerRes")]
    pub banner_res: u32,
    #[serde(rename = "labelRes")]
    pub label_res: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profiling {
    pub enabled: Option<String>,
    pub shell: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSpecificInfo {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub profileable: Vec<Profiling>,
    #[serde(rename = "backupAgent")]
    pub backup_agent: Option<String>,
    #[serde(rename = "manageSpaceActivity")]
    pub manage_space_activity: Option<String>,
    #[serde(rename = "appComponentFactory")]
    pub app_component_factory: Option<String>,
    pub permission: Option<String>,
    #[serde(rename = "processName")]
    pub process_name: String,
    #[serde(rename = "taskAffinity")]
    pub task_affinity: String,
    #[serde(rename = "descriptionRes")]
    pub description_res: u32,
    #[serde(rename = "uiOptions")]
    pub ui_options: i32,
    pub category: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApplicationInfo {
    #[serde(flatten, default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppSpecificInfo>,
    #[serde(rename = "requiresSmallestWidthDp")]
    pub requires_smallest_width_dp: i32,
    #[serde(rename = "compatibleWidthLimitDp")]
    pub compatible_width_limit_dp: i32,
    #[serde(rename = "largestWidthLimitDp")]
    pub largest_width_limit_dp: i32,
    #[serde(rename = "targetSandboxVersion")]
    pub target_sandbox_version: i32,
    #[serde(rename = "compileSdkVersion")]
    pub compile_sdk_version: i32,
    #[serde(rename = "compileSdkVersionCodename")]
    pub compile_sdk_version_codename: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefinedPermission {
    pub name: Option<String>,
    pub protection: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub features: Vec<FeatureDecl>,
    pub feature_groups: Vec<Vec<FeatureDecl>>,
    pub configurations: Vec<ConfigurationDecl>,
    pub instrumentation: Vec<InstrumentationDecl>,
    pub application_info: ApplicationInfo,
    pub shared_user_id: Option<String>,
    pub shared_user_label: u32,
    pub revision_code: i32,
    pub install_location: i32,
    pub package: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub split_name: Option<String>,
    pub version_code: Option<String>,
    pub version_code_major: Option<String>,
    pub version_name: Option<String>,
    pub min_sdk: Option<String>,
    pub target_sdk: Option<String>,
    pub application_class: Option<String>,
    pub application_metadata: Vec<MetaDataEntry>,
    pub application_label: Option<String>,
    pub application_icon: u32,
    pub application_logo: u32,
    pub application_banner: u32,
    pub application_theme: u32,
    pub application_label_resource: Option<u32>,
    pub version_name_resource: Option<u32>,
    pub application_enabled: Option<String>,
    pub application_debuggable: Option<String>,
    pub application_has_code: Option<String>,
    pub application_uses_cleartext_traffic: Option<String>,
    #[serde(default, skip)]
    pub application_extract_native_libs: Option<String>,
    pub application_network_security_config: Option<String>,
    pub activity_aliases: Vec<ActivityAlias>,
    pub launcher_activities: Vec<LauncherActivity>,
    pub services: Vec<ServiceDecl>,
    pub receivers: Vec<ReceiverDecl>,
    pub providers: Vec<ProviderDecl>,
    pub activities: Vec<ActivityDecl>,
    pub defined_permissions: Vec<DefinedPermission>,
    pub permissions: Vec<String>,
}

fn qualify_name(package: &str, name: Option<&str>) -> Option<String> {
    let raw = name.filter(|s| !s.is_empty())?;
    if raw.starts_with('.') {
        Some(format!("{package}{raw}"))
    } else if !raw.contains('.') {
        Some(format!("{package}.{raw}"))
    } else {
        Some(raw.to_owned())
    }
}

fn parse_signed_int_literal(raw: &str) -> Option<i64> {
    let (neg, body) = match raw.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, raw),
    };
    let mag = if let Some(hex) = body.strip_prefix("0x") {
        if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        i64::from_str_radix(hex, 16).ok()?
    } else {
        if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        body.parse::<i64>().ok()?
    };
    Some(if neg { -mag } else { mag })
}

fn is_decimal_float_literal(raw: &str) -> bool {
    let rest = raw
        .strip_prefix('+')
        .or_else(|| raw.strip_prefix('-'))
        .unwrap_or(raw);
    let Some((int_part, frac_and_exp)) = rest.split_once('.') else {
        return false;
    };
    if int_part.is_empty() || !int_part.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let (frac_part, exp_part) = match frac_and_exp.find(['e', 'E']) {
        Some(idx) => (&frac_and_exp[..idx], Some(&frac_and_exp[idx + 1..])),
        None => (frac_and_exp, None),
    };
    if frac_part.is_empty() || !frac_part.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if let Some(exp) = exp_part {
        let exp_digits = exp
            .strip_prefix('+')
            .or_else(|| exp.strip_prefix('-'))
            .unwrap_or(exp);
        if exp_digits.is_empty() || !exp_digits.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    true
}

fn enum_value(
    element: &XmlNode,
    field: &str,
    names: &[(&str, i64)],
    default: i32,
    flags: bool,
) -> Result<i32> {
    let Some(attr) = element.android_attr(field) else {
        return Ok(default);
    };
    let value: i64 = if let Some(typed) = attr.typed.as_ref().filter(|t| t.data_type != 3) {
        if typed.data_type != 0x10 && typed.data_type != 0x11 {
            return Err(ApkError::Manifest(format!(
                "unsupported activity {field} type"
            )));
        }
        i64::from(typed.data)
    } else if let Some(parsed) = parse_signed_int_literal(&attr.value) {
        parsed
    } else {
        let parts: Vec<&str> = if flags {
            attr.value.split('|').collect()
        } else {
            vec![attr.value.as_str()]
        };
        let mut acc: i64 = 0;
        for part in parts {
            let Some(&(_, v)) = names.iter().find(|&&(k, _)| k == part) else {
                return Err(ApkError::Manifest(format!("unknown activity {field}")));
            };
            acc |= v;
        }
        acc
    };

    if !(-0x8000_0000..=0xFFFF_FFFF).contains(&value) {
        return Err(ApkError::Manifest("activity enum range".to_owned()));
    }
    Ok(if value < 0x8000_0000 {
        value as i32
    } else {
        (value - 0x1_0000_0000) as i32
    })
}

fn metadata_value(element: &XmlNode) -> Result<(String, MetaDataVal)> {
    let resource_attr = element.android_attr("resource");
    let value_attr = element.android_attr("value");
    let (field, attr) = match (resource_attr, value_attr) {
        (Some(r), _) => ("resource", r),
        (None, Some(v)) => ("value", v),
        (None, None) => {
            return Err(ApkError::Manifest(
                "metadata requires resource or value".to_owned(),
            ));
        }
    };

    if let Some(typed) = &attr.typed {
        let kind = typed.data_type;
        let bits = typed.data;
        if field == "resource" {
            return Ok(if kind == 1 {
                ("resource".to_owned(), MetaDataVal::Int(i64::from(bits)))
            } else {
                ("unsupported".to_owned(), MetaDataVal::Int(i64::from(kind)))
            });
        }
        return Ok(match kind {
            1 => ("reference".to_owned(), MetaDataVal::Int(i64::from(bits))),
            3 => (
                "string".to_owned(),
                match &typed.string_value {
                    Some(s) => MetaDataVal::Str(s.clone()),
                    None => MetaDataVal::Null,
                },
            ),
            4 => ("float_bits".to_owned(), MetaDataVal::Int(i64::from(bits))),
            0x12 => (
                "boolean".to_owned(),
                MetaDataVal::Str(if bits != 0 { "true" } else { "false" }.to_owned()),
            ),
            0x10..=0x1F => (
                "integer".to_owned(),
                MetaDataVal::Int(i64::from(bits as i32)),
            ),
            _ => ("unsupported".to_owned(), MetaDataVal::Int(i64::from(kind))),
        });
    }

    let raw = attr.value.as_str();
    if let Some(target) = raw.strip_prefix('@') {
        let base_kind = if field == "resource" {
            "resource"
        } else {
            "reference"
        };
        if let Some(hex) = target.strip_prefix("0x") {
            if !hex.is_empty()
                && hex.bytes().all(|b| b.is_ascii_hexdigit())
                && let Ok(parsed) = i64::from_str_radix(hex, 16)
            {
                return Ok((base_kind.to_owned(), MetaDataVal::Int(parsed)));
            }
        } else if !target.is_empty()
            && target.bytes().all(|b| b.is_ascii_digit())
            && let Ok(parsed) = target.parse::<i64>()
        {
            return Ok((base_kind.to_owned(), MetaDataVal::Int(parsed)));
        }
        return Ok((
            format!("{base_kind}_name"),
            MetaDataVal::Str(target.to_owned()),
        ));
    }

    if field == "resource" {
        return Ok((
            "unsupported".to_owned(),
            MetaDataVal::Str("non-reference resource".to_owned()),
        ));
    }
    if raw == "true" || raw == "false" {
        return Ok(("boolean".to_owned(), MetaDataVal::Str(raw.to_owned())));
    }
    if raw.starts_with('-') || raw.bytes().next().is_some_and(|b| b.is_ascii_digit()) {
        let body = raw.strip_prefix('-').unwrap_or(raw);
        let matches_int = if let Some(hex) = body.strip_prefix("0x") {
            !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit())
        } else {
            !body.is_empty() && body.bytes().all(|b| b.is_ascii_digit())
        };
        if matches_int {
            let parsed = parse_signed_int_literal(raw)
                .filter(|v| (-0x8000_0000..=0xFFFF_FFFF).contains(v))
                .ok_or_else(|| ApkError::Manifest("metadata integer range".to_owned()))?;
            let normalized = if parsed < 0x8000_0000 {
                parsed
            } else {
                parsed - 0x1_0000_0000
            };
            return Ok(("integer".to_owned(), MetaDataVal::Int(normalized)));
        }
    }
    if is_decimal_float_literal(raw) {
        return Ok(("float".to_owned(), MetaDataVal::Str(raw.to_owned())));
    }
    Ok(("string".to_owned(), MetaDataVal::Str(raw.to_owned())))
}

fn activity_filters(element: &XmlNode) -> Result<Vec<IntentFilter>> {
    let mut result = Vec::new();
    for node in element.children_named("intent-filter") {
        if result.len() >= 128 {
            return Err(ApkError::Manifest("activity filter limit".to_owned()));
        }
        let priority_attr = node.android_attr("priority");
        let priority: i64 = match priority_attr {
            Some(attr) if attr.typed.is_some() => {
                let typed = attr.typed.as_ref().ok_or_else(|| {
                    ApkError::Manifest("invalid intent filter priority".to_owned())
                })?;
                if typed.data_type != 0x10 && typed.data_type != 0x11 {
                    return Err(ApkError::Manifest(
                        "intent filter priority must be an integer".to_owned(),
                    ));
                }
                i64::from(typed.data as i32)
            }
            None => 0,
            Some(attr) => parse_signed_int_literal(&attr.value)
                .ok_or_else(|| ApkError::Manifest("invalid intent filter priority".to_owned()))?,
        };
        if !(-0x8000_0000..=0x7FFF_FFFF).contains(&priority) {
            return Err(ApkError::Manifest(
                "intent filter priority out of range".to_owned(),
            ));
        }

        let mut action = Vec::new();
        for item in node.children_named("action") {
            let name = item
                .android_attr_str("name")
                .filter(|s| !s.is_empty() && s.chars().count() <= MAX_STR_NAME_LEN)
                .ok_or_else(|| ApkError::Manifest("activity filter names".to_owned()))?;
            action.push(name.to_owned());
            if action.len() > 128 {
                return Err(ApkError::Manifest("activity filter names".to_owned()));
            }
        }
        let mut category = Vec::new();
        for item in node.children_named("category") {
            let name = item
                .android_attr_str("name")
                .filter(|s| !s.is_empty() && s.chars().count() <= MAX_STR_NAME_LEN)
                .ok_or_else(|| ApkError::Manifest("activity filter names".to_owned()))?;
            category.push(name.to_owned());
            if category.len() > 128 {
                return Err(ApkError::Manifest("activity filter names".to_owned()));
            }
        }

        let data_nodes: Vec<&XmlNode> = node.children_named("data").collect();
        if data_nodes.len() > 4096 {
            return Err(ApkError::Manifest("activity filter data limit".to_owned()));
        }
        let scheme_key = format!("{{{ANDROID_NS}}}scheme");
        let mime_key = format!("{{{ANDROID_NS}}}mimeType");

        let mut scheme = Vec::new();
        let mut seen_scheme = HashSet::new();
        let mut mime = Vec::new();
        let mut seen_mime = HashSet::new();
        let mut unsupported_data = false;

        for item in data_nodes {
            if let Some(s) = item.android_attr_str("scheme")
                && seen_scheme.insert(s)
            {
                scheme.push(s.to_owned());
            }
            if let Some(m) = item.android_attr_str("mimeType")
                && seen_mime.insert(m)
            {
                mime.push(m.to_owned());
            }
            if item
                .attrs
                .iter()
                .any(|a| a.key != scheme_key && a.key != mime_key)
            {
                unsupported_data = true;
            }
        }

        result.push(IntentFilter {
            priority: priority.to_string(),
            action,
            category,
            scheme,
            mime,
            unsupported_data,
        });
    }
    Ok(result)
}

fn foreground_type(service: &XmlNode) -> Result<i32> {
    let Some(value) = service.android_attr_str("foregroundServiceType") else {
        return Ok(0);
    };
    if value.chars().count() > 256 {
        return Err(ApkError::Manifest(
            "foreground service type length".to_owned(),
        ));
    }
    const FLAGS: [(&str, i32); 14] = [
        ("none", 0),
        ("dataSync", 1),
        ("mediaPlayback", 2),
        ("phoneCall", 4),
        ("location", 8),
        ("connectedDevice", 16),
        ("mediaProjection", 32),
        ("camera", 64),
        ("microphone", 128),
        ("health", 256),
        ("remoteMessaging", 512),
        ("systemExempted", 1024),
        ("shortService", 2048),
        ("specialUse", 0x4000_0000),
    ];

    let is_decimal = !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit());
    let is_hex = value.starts_with("0x");
    if value.is_ascii() && (is_decimal || is_hex) {
        let parsed = if let Some(hex) = value.strip_prefix("0x") {
            if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(ApkError::Manifest(
                    "invalid foreground service type".to_owned(),
                ));
            }
            i64::from_str_radix(hex, 16)
                .map_err(|_| ApkError::Manifest("invalid foreground service type".to_owned()))?
        } else {
            value
                .parse::<i64>()
                .map_err(|_| ApkError::Manifest("invalid foreground service type".to_owned()))?
        };
        if (0..=0x7FFF_FFFF).contains(&parsed) {
            return Ok(parsed as i32);
        }
        return Err(ApkError::Manifest(
            "invalid foreground service type".to_owned(),
        ));
    }

    let mut result = 0i32;
    for part in value.split('|') {
        let Some(&(_, flag)) = FLAGS.iter().find(|&&(k, _)| k == part) else {
            return Err(ApkError::Manifest(
                "unsupported foreground service type".to_owned(),
            ));
        };
        result |= flag;
    }
    Ok(result)
}

fn feature_record(item: &XmlNode, grouped: bool) -> Result<FeatureDecl> {
    let required = item.android_attr_str("required");
    if !matches!(required, None | Some("true") | Some("false")) {
        return Err(ApkError::Manifest(
            "unsupported feature required value".to_owned(),
        ));
    }
    Ok(FeatureDecl {
        name: item.android_attr_str("name").map(str::to_owned),
        version: enum_value(item, "version", &[], 0, false)?,
        req_gl_es_version: enum_value(item, "glEsVersion", &[], 0, false)?,
        flags: if grouped || required != Some("false") {
            1
        } else {
            0
        },
    })
}

/// Inspect an Android manifest from AXML or plain XML bytes.
pub fn inspect_manifest(data: &[u8]) -> Result<Manifest> {
    let root = parse_xml(data)?;
    if root.tag != "manifest" {
        return Err(ApkError::Manifest(
            "manifest requires a package name".to_owned(),
        ));
    }
    let package = root
        .attr(None, "package")
        .map(|a| a.value.as_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ApkError::Manifest("manifest requires a package name".to_owned()))?
        .to_owned();

    let sdk = root.first_child_named("uses-sdk");
    let app = root.first_child_named("application");
    // Android 12 requires an explicit export decision for filtered components.
    // Check the XML before legacy defaults erase whether the flag was supplied.
    if let (Some(node), Some(application)) = (sdk, app)
        && shiraz_types::android::requires_explicit_flags(
            node.android_attr_str("targetSdkVersion"),
            node.android_attr_str("minSdkVersion"),
        )
    {
        for component in &application.children {
            if matches!(
                component.tag.as_str(),
                "activity" | "activity-alias" | "service" | "receiver"
            ) && component.first_child_named("intent-filter").is_some()
                && component.android_attr("exported").is_none()
            {
                return Err(ApkError::Manifest(format!(
                    "{} with intent-filter requires android:exported for target SDK 31 or newer",
                    component.tag
                )));
            }
        }
    }

    let cleartext = app
        .and_then(|a| a.android_attr_str("usesCleartextTraffic"))
        .map(str::to_owned);
    if let Some(ref c) = cleartext
        && c != "true"
        && c != "false"
        && !c.starts_with('@')
    {
        return Err(ApkError::Manifest(
            "invalid usesCleartextTraffic boolean".to_owned(),
        ));
    }

    let extract_native_libs = app
        .and_then(|a| a.android_attr_str("extractNativeLibs"))
        .map(str::to_owned);
    if let Some(ref e) = extract_native_libs
        && e != "true"
        && e != "false"
        && !e.starts_with('@')
    {
        return Err(ApkError::Manifest(
            "invalid extractNativeLibs boolean".to_owned(),
        ));
    }

    let mut launcher_activities = Vec::new();
    if let Some(app_node) = app {
        for child in &app_node.children {
            if child.tag != "activity" && child.tag != "activity-alias" {
                continue;
            }
            for intent in child.children_named("intent-filter") {
                let has_main = intent
                    .children_named("action")
                    .any(|x| x.android_attr_str("name") == Some("android.intent.action.MAIN"));
                let has_launcher = intent.children_named("category").any(|x| {
                    x.android_attr_str("name") == Some("android.intent.category.LAUNCHER")
                });
                if has_main && has_launcher {
                    let target_raw = child
                        .android_attr_str("targetActivity")
                        .filter(|s| !s.is_empty())
                        .or_else(|| child.android_attr_str("name"));
                    launcher_activities.push(LauncherActivity {
                        name: qualify_name(&package, child.android_attr_str("name")),
                        target: qualify_name(&package, target_raw),
                    });
                }
            }
        }
    }

    const CONFIG_BITS: [(&str, i64); 16] = [
        ("mcc", 1),
        ("mnc", 2),
        ("locale", 4),
        ("touchscreen", 8),
        ("keyboard", 16),
        ("keyboardHidden", 32),
        ("navigation", 64),
        ("orientation", 128),
        ("screenLayout", 256),
        ("uiMode", 512),
        ("screenSize", 1024),
        ("smallestScreenSize", 2048),
        ("density", 4096),
        ("layoutDirection", 8192),
        ("colorMode", 16384),
        ("fontScale", 0x4000_0000),
    ];
    const ORIENTATIONS: [(&str, i64); 16] = [
        ("unspecified", -1),
        ("landscape", 0),
        ("portrait", 1),
        ("user", 2),
        ("behind", 3),
        ("sensor", 4),
        ("nosensor", 5),
        ("sensorLandscape", 6),
        ("sensorPortrait", 7),
        ("reverseLandscape", 8),
        ("reversePortrait", 9),
        ("fullSensor", 10),
        ("userLandscape", 11),
        ("userPortrait", 12),
        ("fullUser", 13),
        ("locked", 14),
    ];
    const LAUNCH_MODES: [(&str, i64); 5] = [
        ("standard", 0),
        ("singleTop", 1),
        ("singleTask", 2),
        ("singleInstance", 3),
        ("singleInstancePerTask", 4),
    ];

    let mut metadata_entries = 0usize;
    let mut metadata_bytes = 0usize;
    let mut collect_metadata = |element: &XmlNode| -> Result<Vec<MetaDataEntry>> {
        let mut out = Vec::new();
        for item in element.children_named("meta-data") {
            let key = item
                .android_attr_str("name")
                .filter(|s| !s.is_empty() && s.chars().count() <= MAX_STR_NAME_LEN)
                .ok_or_else(|| {
                    ApkError::Manifest("invalid or excessive component metadata".to_owned())
                })?;
            if out.len() >= MAX_METADATA_PER_COMPONENT {
                return Err(ApkError::Manifest(
                    "invalid or excessive component metadata".to_owned(),
                ));
            }
            let (kind, value) = metadata_value(item)?;
            metadata_entries += 1;
            metadata_bytes += key.len() + value.metadata_byte_len();
            if metadata_entries > MAX_TOTAL_METADATA_ENTRIES
                || metadata_bytes > MAX_TOTAL_METADATA_BYTES
            {
                return Err(ApkError::Manifest(
                    "component metadata budget exceeded".to_owned(),
                ));
            }
            out.push(MetaDataEntry {
                name: key.to_owned(),
                name_resource: item.android_ref("name"),
                kind,
                value,
            });
        }
        Ok(out)
    };

    let app_process = app.and_then(|a| a.android_attr_str("process").filter(|s| !s.is_empty()));
    let permission_name = |name: &str| {
        if name.starts_with('.') {
            format!("{package}{name}")
        } else {
            name.to_owned()
        }
    };
    let app_permission = app.and_then(|a| a.android_attr_str("permission"));
    let app_direct_boot = app.and_then(|a| a.android_attr_str("directBootAware"));

    let mut activities = Vec::new();
    let mut seen_activities = HashSet::new();
    if let Some(app_node) = app {
        for activity in app_node.children_named("activity") {
            let Some(name) = qualify_name(&package, activity.android_attr_str("name")) else {
                return Err(ApkError::Manifest(
                    "invalid, duplicate or excessive activity declarations".to_owned(),
                ));
            };
            if !seen_activities.insert(name.clone()) || activities.len() >= MAX_ACTIVITIES {
                return Err(ApkError::Manifest(
                    "invalid, duplicate or excessive activity declarations".to_owned(),
                ));
            }
            let orientation = enum_value(activity, "screenOrientation", &ORIENTATIONS, -1, false)?;
            if !(-1..=14).contains(&orientation) {
                return Err(ApkError::Manifest(
                    "invalid activity orientation".to_owned(),
                ));
            }
            let launch_mode = enum_value(activity, "launchMode", &LAUNCH_MODES, 0, false)?;
            if !(0..=4).contains(&launch_mode) {
                return Err(ApkError::Manifest(
                    "invalid activity launch mode".to_owned(),
                ));
            }
            let config_changes = enum_value(activity, "configChanges", &CONFIG_BITS, 0, true)?;
            let filters = activity_filters(activity)?;
            let exported = match activity.android_attr_str("exported") {
                Some(v) => v.to_owned(),
                None => if filters.is_empty() { "false" } else { "true" }.to_owned(),
            };
            let direct_boot_aware = activity
                .android_attr_str("directBootAware")
                .filter(|s| !s.is_empty())
                .or(app_direct_boot)
                .map(str::to_owned);
            let process = activity
                .android_attr_str("process")
                .filter(|s| !s.is_empty())
                .or(app_process)
                .unwrap_or(&package)
                .to_owned();
            let permission = activity
                .android_attr_str("permission")
                .or(app_permission)
                .map(permission_name);
            activities.push(ActivityDecl {
                name,
                launch_mode,
                config_changes,
                screen_orientation: orientation,
                theme: activity.android_ref("theme").unwrap_or(0),
                filters,
                label: activity.android_attr_str("label").map(str::to_owned),
                label_res: activity.android_ref("label"),
                enabled: activity.android_attr_str("enabled").map(str::to_owned),
                enabled_res: activity.android_ref("enabled"),
                exported_res: activity.android_ref("exported"),
                exported,
                direct_boot_aware,
                process,
                permission,
                parent_activity_name: qualify_name(
                    &package,
                    activity.android_attr_str("parentActivityName"),
                ),
                metadata: collect_metadata(activity)?,
            });
        }
    }

    let mut activity_aliases = Vec::new();
    if let Some(app_node) = app {
        let mut seen_aliases = HashSet::new();
        for alias in app_node.children_named("activity-alias") {
            let Some(name) = qualify_name(&package, alias.android_attr_str("name")) else {
                return Err(ApkError::Manifest(
                    "invalid, duplicate or excessive activity aliases".to_owned(),
                ));
            };
            let Some(target) = qualify_name(&package, alias.android_attr_str("targetActivity"))
            else {
                return Err(ApkError::Manifest(
                    "invalid, duplicate or excessive activity aliases".to_owned(),
                ));
            };
            // An alias can add intent filters to the activity of the same
            // name. Never let it redirect an existing activity elsewhere.
            if seen_aliases.contains(&name)
                || (seen_activities.contains(&name) && target != name)
                || activity_aliases.len() >= 256
            {
                return Err(ApkError::Manifest(
                    "invalid, duplicate or excessive activity aliases".to_owned(),
                ));
            }
            seen_aliases.insert(name.clone());
            let filters = activity_filters(alias)?;
            let exported = match alias.android_attr_str("exported") {
                Some(v) => v.to_owned(),
                None => if filters.is_empty() { "false" } else { "true" }.to_owned(),
            };
            activity_aliases.push(ActivityAlias {
                name,
                target,
                enabled: alias.android_attr_str("enabled").map(str::to_owned),
                exported,
                permission: alias.android_attr_str("permission").map(permission_name),
                filters,
            });
        }
    }

    let mut services = Vec::new();
    let mut seen_services = HashSet::new();
    if let Some(app_node) = app {
        for service in app_node.children_named("service") {
            let Some(name) = qualify_name(&package, service.android_attr_str("name")) else {
                return Err(ApkError::Manifest(
                    "invalid, duplicate or excessive service declarations".to_owned(),
                ));
            };
            if !seen_services.insert(name.clone()) || services.len() >= 512 {
                return Err(ApkError::Manifest(
                    "invalid, duplicate or excessive service declarations".to_owned(),
                ));
            }
            let metadata = collect_metadata(service)?;
            let filters = activity_filters(service)?;
            let exported = match service.android_attr_str("exported") {
                Some(v) => v.to_owned(),
                None => if filters.is_empty() { "false" } else { "true" }.to_owned(),
            };
            services.push(ServiceDecl {
                name,
                enabled: service.android_attr_str("enabled").map(str::to_owned),
                enabled_res: service.android_ref("enabled"),
                exported_res: service.android_ref("exported"),
                process: service
                    .android_attr_str("process")
                    .filter(|s| !s.is_empty())
                    .or(app_process)
                    .unwrap_or(&package)
                    .to_owned(),
                isolated: service
                    .android_attr_str("isolatedProcess")
                    .map(str::to_owned),
                exported,
                permission: service
                    .android_attr_str("permission")
                    .or(app_permission)
                    .map(permission_name),
                direct_boot_aware: service
                    .android_attr_str("directBootAware")
                    .map(str::to_owned),
                foreground_service_type: foreground_type(service)?,
                stop_with_task: service.android_attr_str("stopWithTask").map(str::to_owned),
                external_service: service
                    .android_attr_str("externalService")
                    .map(str::to_owned),
                single_user: service.android_attr_str("singleUser").map(str::to_owned),
                use_app_zygote: service.android_attr_str("useAppZygote").map(str::to_owned),
                allow_shared_isolated_process: service
                    .android_attr_str("allowSharedIsolatedProcess")
                    .map(str::to_owned),
                filters,
                metadata,
            });
        }
    }

    let mut receivers = Vec::new();
    if let Some(app_node) = app {
        for receiver in app_node.children_named("receiver") {
            let Some(name) = qualify_name(&package, receiver.android_attr_str("name")) else {
                return Err(ApkError::Manifest(
                    "invalid or excessive receiver declarations".to_owned(),
                ));
            };
            if receivers.len() >= 256 {
                return Err(ApkError::Manifest(
                    "invalid or excessive receiver declarations".to_owned(),
                ));
            }
            receivers.push(ReceiverDecl {
                enabled: receiver.android_attr_str("enabled").map(str::to_owned),
                exported: receiver.android_attr_str("exported").map(str::to_owned),
                permission: receiver.android_attr_str("permission").map(permission_name),
                direct_boot_aware: receiver
                    .android_attr_str("directBootAware")
                    .map(str::to_owned),
                name,
                process: receiver
                    .android_attr_str("process")
                    .filter(|s| !s.is_empty())
                    .or(app_process)
                    .unwrap_or(&package)
                    .to_owned(),
                enabled_res: receiver.android_ref("enabled"),
                exported_res: receiver.android_ref("exported"),
                metadata: collect_metadata(receiver)?,
                filters: activity_filters(receiver)?,
            });
        }
    }

    let mut providers: Vec<ProviderDecl> = Vec::new();
    let mut seen_providers: HashMap<String, usize> = HashMap::new();
    if let Some(app_node) = app {
        for provider in app_node.children_named("provider") {
            let Some(name) = qualify_name(&package, provider.android_attr_str("name")) else {
                return Err(ApkError::Manifest(
                    "invalid or excessive provider declarations".to_owned(),
                ));
            };
            let permission = provider
                .android_attr_str("permission")
                .or(app_permission)
                .map(permission_name);
            let read_permission = provider
                .android_attr_str("readPermission")
                .map(permission_name)
                .or_else(|| permission.clone());
            let write_permission = provider
                .android_attr_str("writePermission")
                .map(permission_name)
                .or_else(|| permission.clone());
            let meta = collect_metadata(provider)?;
            let filters = activity_filters(provider)?;
            let authorities = provider.android_attr_str("authorities").map(str::to_owned);
            let enabled = provider.android_attr_str("enabled").map(str::to_owned);
            let exported = provider.android_attr_str("exported").map(str::to_owned);
            let has_path = provider.first_child_named("path-permission").is_some();
            if let Some(&existing_idx) = seen_providers.get(&name) {
                let existing = &mut providers[existing_idx];
                if existing.authorities.is_none() {
                    existing.authorities = authorities;
                }
                if existing.enabled.is_none() {
                    existing.enabled = enabled;
                }
                if existing.exported.is_none() {
                    existing.exported = exported;
                }
                if existing.permission.is_none() {
                    existing.permission = permission;
                }
                if existing.read_permission.is_none() {
                    existing.read_permission = read_permission;
                }
                if existing.write_permission.is_none() {
                    existing.write_permission = write_permission;
                }
                existing.has_path_permissions |= has_path;
                for item in meta {
                    if !existing.metadata.iter().any(|m| m.name == item.name)
                        && existing.metadata.len() < MAX_METADATA_PER_COMPONENT
                    {
                        existing.metadata.push(item);
                    }
                }
                continue;
            }
            if providers.len() >= 256 {
                return Err(ApkError::Manifest(
                    "invalid or excessive provider declarations".to_owned(),
                ));
            }
            seen_providers.insert(name.clone(), providers.len());
            providers.push(ProviderDecl {
                name,
                filters,
                authorities,
                enabled,
                access_metadata_version: 1,
                permission,
                read_permission,
                write_permission,
                has_path_permissions: has_path,
                exported,
                grant_uri_permissions: provider
                    .android_attr_str("grantUriPermissions")
                    .map(str::to_owned),
                multiprocess: provider.android_attr_str("multiprocess").map(str::to_owned),
                init_order: provider.android_attr_str("initOrder").map(str::to_owned),
                metadata: meta,
                process: provider
                    .android_attr_str("process")
                    .filter(|s| !s.is_empty())
                    .or(app_process)
                    .unwrap_or(&package)
                    .to_owned(),
            });
        }
    }

    let mut features = Vec::new();
    for item in root.children_named("uses-feature") {
        features.push(feature_record(item, false)?);
    }
    let mut feature_groups = Vec::new();
    let mut grouped_count = 0usize;
    for group in root.children_named("feature-group") {
        let mut items = Vec::new();
        for item in group.children_named("uses-feature") {
            items.push(feature_record(item, true)?);
        }
        grouped_count += items.len();
        feature_groups.push(items);
    }
    if features.len() > 256 || feature_groups.len() > 64 || grouped_count > 256 {
        return Err(ApkError::Manifest("feature declaration limit".to_owned()));
    }

    let mut configurations = Vec::new();
    for item in root.children_named("uses-configuration") {
        let keyboard = item.android_attr_str("reqHardKeyboard");
        let navigation = item.android_attr_str("reqFiveWayNav");
        if !matches!(keyboard, None | Some("true") | Some("false"))
            || !matches!(navigation, None | Some("true") | Some("false"))
        {
            return Err(ApkError::Manifest(
                "unsupported configuration boolean".to_owned(),
            ));
        }
        let touch = enum_value(
            item,
            "reqTouchScreen",
            &[("notouch", 1), ("stylus", 2), ("finger", 3)],
            0,
            false,
        )?;
        let kbd = enum_value(
            item,
            "reqKeyboardType",
            &[("nokeys", 1), ("qwerty", 2), ("twelvekey", 3)],
            0,
            false,
        )?;
        let nav = enum_value(
            item,
            "reqNavigation",
            &[("nonav", 1), ("dpad", 2), ("trackball", 3), ("wheel", 4)],
            0,
            false,
        )?;
        let input_features = (if keyboard == Some("true") { 1 } else { 0 })
            | (if navigation == Some("true") { 2 } else { 0 });
        configurations.push(ConfigurationDecl {
            req_touch_screen: Some(touch),
            req_keyboard_type: Some(kbd),
            req_navigation: Some(nav),
            req_input_features: Some(input_features),
            req_gl_es_version: 0,
        });
    }
    for feat in &features {
        if feat.name.is_none() && feat.req_gl_es_version != 0 {
            configurations.push(ConfigurationDecl {
                req_touch_screen: None,
                req_keyboard_type: None,
                req_navigation: None,
                req_input_features: None,
                req_gl_es_version: feat.req_gl_es_version,
            });
        }
    }
    if configurations.len() > 256 {
        return Err(ApkError::Manifest(
            "configuration declaration limit".to_owned(),
        ));
    }

    let mut instrumentation = Vec::new();
    let mut seen_inst = HashSet::new();
    for item in root.children_named("instrumentation") {
        let Some(name) = qualify_name(&package, item.android_attr_str("name")) else {
            return Err(ApkError::Manifest(
                "invalid, duplicate or excessive instrumentation declarations".to_owned(),
            ));
        };
        let Some(target) = item
            .android_attr_str("targetPackage")
            .filter(|s| !s.is_empty())
        else {
            return Err(ApkError::Manifest(
                "invalid, duplicate or excessive instrumentation declarations".to_owned(),
            ));
        };
        if !seen_inst.insert(name.clone()) || instrumentation.len() >= 256 {
            return Err(ApkError::Manifest(
                "invalid, duplicate or excessive instrumentation declarations".to_owned(),
            ));
        }
        instrumentation.push(InstrumentationDecl {
            target_processes: item.android_attr_str("targetProcesses").map(str::to_owned),
            handle_profiling: item.android_attr_str("handleProfiling").map(str::to_owned),
            functional_test: item.android_attr_str("functionalTest").map(str::to_owned),
            label: item.android_attr_str("label").map(str::to_owned),
            name,
            target_package: target.to_owned(),
            metadata: collect_metadata(item)?,
            icon_res: item.android_ref("icon").unwrap_or(0),
            logo_res: item.android_ref("logo").unwrap_or(0),
            banner_res: item.android_ref("banner").unwrap_or(0),
            label_res: item.android_ref("label").unwrap_or(0),
        });
    }

    let screens = root.first_child_named("supports-screens");
    let app_specific = if let Some(app_node) = app {
        let proc_raw = app_process.unwrap_or(&package);
        let process_name = if proc_raw.starts_with(':') {
            format!("{package}{proc_raw}")
        } else {
            proc_raw.to_owned()
        };
        let task_affinity = match app_node.android_attr_str("taskAffinity") {
            None => package.clone(),
            Some(aff) if aff.starts_with(':') => format!("{package}{aff}"),
            Some(aff) => aff.to_owned(),
        };
        let ui_options = enum_value(
            app_node,
            "uiOptions",
            &[("none", 0), ("splitActionBarWhenNarrow", 1)],
            0,
            false,
        )?;
        let category = enum_value(
            app_node,
            "appCategory",
            &[
                ("game", 0),
                ("audio", 1),
                ("video", 2),
                ("image", 3),
                ("social", 4),
                ("news", 5),
                ("maps", 6),
                ("productivity", 7),
                ("accessibility", 8),
            ],
            -1,
            false,
        )?;
        Some(AppSpecificInfo {
            profileable: app_node
                .children_named("profileable")
                .map(|node| Profiling {
                    enabled: node.android_attr_str("enabled").map(str::to_owned),
                    shell: node.android_attr_str("shell").map(str::to_owned),
                })
                .collect(),
            backup_agent: qualify_name(&package, app_node.android_attr_str("backupAgent")),
            manage_space_activity: qualify_name(
                &package,
                app_node.android_attr_str("manageSpaceActivity"),
            ),
            app_component_factory: qualify_name(
                &package,
                app_node.android_attr_str("appComponentFactory"),
            ),
            permission: app_permission.map(permission_name),
            process_name,
            task_affinity,
            description_res: app_node.android_ref("description").unwrap_or(0),
            ui_options,
            category,
        })
    } else {
        None
    };

    let requires_smallest_width_dp = match screens {
        Some(s) => enum_value(s, "requiresSmallestWidthDp", &[], 0, false)?,
        None => 0,
    };
    let compatible_width_limit_dp = match screens {
        Some(s) => enum_value(s, "compatibleWidthLimitDp", &[], 0, false)?,
        None => 0,
    };
    let largest_width_limit_dp = match screens {
        Some(s) => enum_value(s, "largestWidthLimitDp", &[], 0, false)?,
        None => 0,
    };

    let application_info = ApplicationInfo {
        app: app_specific,
        requires_smallest_width_dp,
        compatible_width_limit_dp,
        largest_width_limit_dp,
        target_sandbox_version: enum_value(root_ref(&root), "targetSandboxVersion", &[], 1, false)?,
        compile_sdk_version: enum_value(root_ref(&root), "compileSdkVersion", &[], 0, false)?,
        compile_sdk_version_codename: root
            .android_attr_str("compileSdkVersionCodename")
            .map(str::to_owned),
    };

    let application_metadata = match app {
        Some(app_node) => collect_metadata(app_node)?,
        None => Vec::new(),
    };

    let mut defined_permissions = Vec::new();
    for perm in root.children_named("permission") {
        let protection = enum_value(
            perm,
            "protectionLevel",
            &[
                ("normal", 0),
                ("dangerous", 1),
                ("signature", 2),
                ("signatureOrSystem", 3),
                ("privileged", 16),
            ],
            0,
            true,
        )?;
        defined_permissions.push(DefinedPermission {
            name: perm.android_attr_str("name").map(permission_name),
            protection,
        });
    }

    let permissions: Vec<String> = root
        .children_named("uses-permission")
        .filter_map(|x| x.android_attr_str("name"))
        .filter(|s| !s.is_empty())
        .map(permission_name)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    Ok(Manifest {
        features,
        feature_groups,
        configurations,
        instrumentation,
        application_info,
        shared_user_id: root.android_attr_str("sharedUserId").map(str::to_owned),
        shared_user_label: root.android_ref("sharedUserLabel").unwrap_or(0),
        revision_code: enum_value(&root, "revisionCode", &[], 0, false)?,
        install_location: enum_value(
            &root,
            "installLocation",
            &[("auto", 0), ("internalOnly", 1), ("preferExternal", 2)],
            -1,
            false,
        )?,
        package,
        split_name: root.attr(None, "split").map(|a| a.value.clone()),
        version_code: root.android_attr_str("versionCode").map(str::to_owned),
        version_code_major: root.android_attr_str("versionCodeMajor").map(str::to_owned),
        version_name: root.android_attr_str("versionName").map(str::to_owned),
        min_sdk: sdk.and_then(|s| s.android_attr_str("minSdkVersion").map(str::to_owned)),
        target_sdk: sdk.and_then(|s| s.android_attr_str("targetSdkVersion").map(str::to_owned)),
        application_class: app
            .and_then(|a| qualify_name(&root_pkg(&root), a.android_attr_str("name"))),
        application_metadata,
        application_label: app.and_then(|a| a.android_attr_str("label").map(str::to_owned)),
        application_icon: app.and_then(|a| a.android_ref("icon")).unwrap_or(0),
        application_logo: app.and_then(|a| a.android_ref("logo")).unwrap_or(0),
        application_banner: app.and_then(|a| a.android_ref("banner")).unwrap_or(0),
        application_theme: app.and_then(|a| a.android_ref("theme")).unwrap_or(0),
        application_label_resource: app.and_then(|a| a.android_ref("label")),
        version_name_resource: root.android_ref("versionName"),
        application_enabled: app.and_then(|a| a.android_attr_str("enabled").map(str::to_owned)),
        application_debuggable: app
            .and_then(|a| a.android_attr_str("debuggable").map(str::to_owned)),
        application_has_code: app.and_then(|a| a.android_attr_str("hasCode").map(str::to_owned)),
        application_uses_cleartext_traffic: cleartext,
        application_extract_native_libs: extract_native_libs,
        application_network_security_config: app.and_then(|a| {
            a.android_attr_str("networkSecurityConfig")
                .map(str::to_owned)
        }),
        activity_aliases,
        launcher_activities,
        services,
        receivers,
        providers,
        activities,
        defined_permissions,
        permissions,
    })
}

#[inline]
fn root_ref(root: &XmlNode) -> &XmlNode {
    root
}

#[inline]
fn root_pkg(root: &XmlNode) -> String {
    root.attr(None, "package")
        .map(|a| a.value.clone())
        .unwrap_or_default()
}
