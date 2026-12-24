// SPDX-License-Identifier: GPL-3.0-only
//! Bounded ZIP, DEX scanner, AXML BinaryXml, `resources.arsc`, manifest flags, icons, ELF,
//! and metadata (`wasm32`-safe).

#![forbid(unsafe_code)]

pub mod arsc;
pub mod attributes;
pub mod axml;
pub mod dex;
pub mod elf;
pub mod error;
pub mod icon;
pub mod manifest;
pub mod manifest_flags;
pub mod metadata;
pub mod zip_bounds;

#[cfg(not(target_arch = "wasm32"))]
pub use arsc::resolve_label;
pub use arsc::{ResourceTable, ResourceValue, fast_resolve_label_from_reader};
pub use attributes::{ANDROID_ATTRIBUTE_COUNT, android_attribute_name, android_attributes_iter};
pub use axml::{
    ANDROID_NS, NO_INDEX, StringPool, StringPoolIndex, TypedValue, XmlAttr, XmlNode,
    parse_binary_xml, parse_plain_xml, parse_xml,
};
pub use dex::{
    ApkReport, Dex, DexInfo, NativeLibraryReport, check_abi_agreement, inspect_apk_bytes,
    inspect_apk_reader, is_dex_entry_name, is_framework_descriptor,
};
#[cfg(not(target_arch = "wasm32"))]
pub use dex::{
    inspect_apk_path, inspect_apk_path_with_cache, inspect_apk_path_with_cache_arc,
    inspect_apk_path_with_env, inspect_apk_path_with_env_arc,
};
pub use elf::{ElfReport, inspect_elf};
pub use error::{ApkError, Result};
#[cfg(not(target_arch = "wasm32"))]
pub use icon::extract_icon;
pub use icon::{IconRecord, extract_icon_from_reader};
pub use manifest::{
    ActivityAlias, ActivityDecl, AppSpecificInfo, ApplicationInfo, ConfigurationDecl,
    DefinedPermission, FeatureDecl, InstrumentationDecl, IntentFilter, LauncherActivity, Manifest,
    MetaDataEntry, MetaDataVal, ProviderDecl, ReceiverDecl, ServiceDecl, inspect_manifest,
};
pub use manifest_flags::{
    FlagValueSource, normalize_manifest_flags_from_reader, normalize_manifest_flags_with_table,
    resolve_manifest_flag_boolean, resolve_manifest_flag_value, select_manifest_flag,
};
#[cfg(not(target_arch = "wasm32"))]
pub use manifest_flags::{
    normalize_manifest_flags, normalize_manifest_flags_for_sdk,
    normalize_manifest_flags_with_cache, normalize_manifest_flags_with_env,
};
pub use metadata::{
    REGISTRY_METADATA_VERSION, application_metadata, application_metadata_from_reader,
    application_metadata_properties, registry_metadata,
};
#[cfg(not(target_arch = "wasm32"))]
pub use metadata::{application_metadata_for_apk, registry_metadata_for_apk};
pub use zip_bounds::{
    BoundedZip, MAX_ASSET_ENTRY, MAX_ENTRIES, MAX_ENTRY, MAX_NATIVE_ENTRY, MAX_TOTAL, ZipEntryMeta,
    entry_limit, is_native_so_path, is_safe_entry_name,
};
