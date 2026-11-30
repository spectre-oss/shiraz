// SPDX-License-Identifier: GPL-3.0-only
//! Device profile parsing and consistency validation (`runtime.py:validate_device_profile`).

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::abi::Abi;
use crate::error::{Error, Result};

pub const PROFILE_KEYS: [&str; 34] = [
    "build.abi",
    "build.board",
    "build.bootloader",
    "build.brand",
    "build.device",
    "build.display",
    "build.hardware",
    "build.host",
    "build.id",
    "build.incremental",
    "build.manufacturer",
    "build.model",
    "build.product",
    "build.release",
    "build.securityPatch",
    "build.serial",
    "build.tags",
    "build.time",
    "build.type",
    "build.user",
    "input.touchscreen",
    "network.connected",
    "network.transport",
    "sensors.available",
    "settings.androidId",
    "settings.screenBrightness",
    "telephony.networkCountryIso",
    "telephony.networkOperatorName",
    "telephony.networkType",
    "telephony.phoneType",
    "telephony.simCountryIso",
    "telephony.simOperator",
    "telephony.simState",
    "wifi.enabled",
];

const OPTIONAL_TELEPHONY_IDENTITY_KEYS: [&str; 4] = [
    "telephony.simCountryIso",
    "telephony.simOperator",
    "telephony.networkCountryIso",
    "telephony.networkOperatorName",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceProfile {
    values: BTreeMap<String, String>,
}

impl DeviceProfile {
    pub fn parse_and_validate(text: &str, expected_abi: Option<Abi>) -> Result<Self> {
        let mut values = BTreeMap::new();
        for raw_line in text.split(['\r', '\n']) {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with('!') {
                continue;
            }
            let Some((raw_key, raw_val)) = line.split_once('=') else {
                return Err(Error::InvalidDeviceProfile(
                    "Device profile requires key=value lines".to_owned(),
                ));
            };
            let key = raw_key.trim();
            let value = raw_val.trim();
            if !PROFILE_KEYS.contains(&key) || values.contains_key(key) {
                return Err(Error::InvalidDeviceProfile(format!(
                    "Unknown or duplicate device profile key: {key}"
                )));
            }
            values.insert(key.to_owned(), value.to_owned());
        }
        Self::from_map_with_abi(values, expected_abi)
    }

    pub fn from_map_with_abi(
        values: BTreeMap<String, String>,
        expected_abi: Option<Abi>,
    ) -> Result<Self> {
        validate_map(&values, expected_abi)?;
        Ok(Self { values })
    }

    pub fn validate(&self, expected_abi: Option<Abi>) -> Result<()> {
        validate_map(&self.values, expected_abi)
    }

    pub fn values(&self) -> &BTreeMap<String, String> {
        &self.values
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.values.get(key).map(String::as_str)
    }

    pub fn to_properties_text(&self) -> String {
        let mut out = String::new();
        for (k, v) in &self.values {
            out.push_str(k);
            out.push('=');
            out.push_str(v);
            out.push('\n');
        }
        out
    }
}

impl Serialize for DeviceProfile {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        self.values.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for DeviceProfile {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let map = BTreeMap::<String, String>::deserialize(deserializer)?;
        let abi = map.get("build.abi").and_then(|v| Abi::parse(v).ok());
        Self::from_map_with_abi(map, abi).map_err(de::Error::custom)
    }
}

fn get_req<'a>(values: &'a BTreeMap<String, String>, key: &str) -> Result<&'a str> {
    values
        .get(key)
        .map(String::as_str)
        .ok_or_else(|| Error::InvalidDeviceProfile(format!("Device profile keys missing: {key}")))
}

fn validate_map(values: &BTreeMap<String, String>, expected_abi: Option<Abi>) -> Result<()> {
    for key in values.keys() {
        if !PROFILE_KEYS.contains(&key.as_str()) {
            return Err(Error::InvalidDeviceProfile(format!(
                "Unknown device profile key: {key}"
            )));
        }
    }
    let missing: Vec<&str> = PROFILE_KEYS
        .iter()
        .copied()
        .filter(|k| !values.contains_key(*k))
        .collect();
    if !missing.is_empty() {
        return Err(Error::InvalidDeviceProfile(format!(
            "Device profile keys missing: {}",
            missing.join(", ")
        )));
    }
    for &key in &PROFILE_KEYS {
        if OPTIONAL_TELEPHONY_IDENTITY_KEYS.contains(&key) {
            continue;
        }
        if get_req(values, key)?.is_empty() {
            return Err(Error::InvalidDeviceProfile(format!(
                "Empty device profile value: {key}"
            )));
        }
    }
    let build_abi = get_req(values, "build.abi")?;
    let build_release = get_req(values, "build.release")?;
    let abi_matches = expected_abi.is_some_and(|abi| abi.as_str() == build_abi);
    if !abi_matches || build_release != "8.1.0" {
        return Err(Error::InvalidDeviceProfile(
            "Device profile ABI and Android release must match the supported runtime".to_owned(),
        ));
    }

    let android_id = get_req(values, "settings.androidId")?;
    if android_id.len() != 16
        || !android_id
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(Error::InvalidDeviceProfile(
            "Device profile Android ID must be 16 lowercase hex digits".to_owned(),
        ));
    }

    let serial = get_req(values, "build.serial")?;
    if !(8..=20).contains(&serial.len())
        || !serial
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        return Err(Error::InvalidDeviceProfile(
            "Device profile serial must be 8–20 uppercase letters or digits".to_owned(),
        ));
    }

    let brightness = get_req(values, "settings.screenBrightness")?;
    if brightness.is_empty()
        || !brightness.bytes().all(|b| b.is_ascii_digit())
        || brightness.parse::<u8>().is_err()
    {
        return Err(Error::InvalidDeviceProfile(
            "Device profile screen brightness must be an integer from 0 to 255".to_owned(),
        ));
    }

    let patch = get_req(values, "build.securityPatch")?;
    let pb = patch.as_bytes();
    if pb.len() != 10
        || pb[4] != b'-'
        || pb[7] != b'-'
        || !pb[0..4].iter().all(u8::is_ascii_digit)
        || !pb[5..7].iter().all(u8::is_ascii_digit)
        || !pb[8..10].iter().all(u8::is_ascii_digit)
    {
        return Err(Error::InvalidDeviceProfile(
            "Device profile security patch must be YYYY-MM-DD".to_owned(),
        ));
    }

    let touchscreen = get_req(values, "input.touchscreen")?;
    if touchscreen != "true" && touchscreen != "false" {
        return Err(Error::InvalidDeviceProfile(
            "Device profile touchscreen must be true or false".to_owned(),
        ));
    }

    if get_req(values, "sensors.available")? != "false" {
        return Err(Error::InvalidDeviceProfile(
            "Device profile cannot advertise unbridged sensors".to_owned(),
        ));
    }

    if get_req(values, "network.transport")? != "wifi"
        || get_req(values, "network.connected")? != "true"
        || get_req(values, "wifi.enabled")? != "true"
    {
        return Err(Error::InvalidDeviceProfile(
            "Device profile Wi-Fi transport values must agree".to_owned(),
        ));
    }

    let phone_type = get_req(values, "telephony.phoneType")?;
    let sim_state = get_req(values, "telephony.simState")?;
    let network_type = get_req(values, "telephony.networkType")?;
    if phone_type == "0"
        && (OPTIONAL_TELEPHONY_IDENTITY_KEYS
            .iter()
            .any(|k| !values[*k].is_empty())
            || sim_state != "1"
            || network_type != "0")
    {
        return Err(Error::InvalidDeviceProfile(
            "Device profile without a modem cannot report SIM or network identity".to_owned(),
        ));
    }

    for key in [
        "build.time",
        "telephony.phoneType",
        "telephony.simState",
        "telephony.networkType",
    ] {
        let val = get_req(values, key)?;
        if val.is_empty() || !val.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::InvalidDeviceProfile(format!(
                "Invalid device profile number: {key}"
            )));
        }
    }

    let expected_display = format!(
        "{}-{} {} {} {} {}",
        get_req(values, "build.product")?,
        get_req(values, "build.type")?,
        build_release,
        get_req(values, "build.id")?,
        get_req(values, "build.incremental")?,
        get_req(values, "build.tags")?,
    );
    if get_req(values, "build.display")? != expected_display {
        return Err(Error::InvalidDeviceProfile(
            "Device profile display does not match build identity".to_owned(),
        ));
    }
    Ok(())
}
