// SPDX-License-Identifier: GPL-3.0-only
//! Host-owned opt-in policy and the registry shared with the Android Binder adapters.
//! A service ID identifies a protocol. It confers no Google certificate, account,
//! permission or access to the host filesystem.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

pub const REFERENCE: &str =
    "https://github.com/microg/GmsCore/tree/998388eba3cc2e09deae4a5387c962e3fc6770e4";
pub const POLICY_VAR: &str = "SHIRAZ_INTERNAL_GOOGLE_SERVICES";
const CONFIG_LIMIT: u64 = 64 * 1024;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    pub name: String,
    /// Direct service interfaces, such as the advertising ID, have no broker ID.
    pub id: Option<u32>,
    pub actions: Vec<String>,
    pub descriptor: String,
    #[serde(default)]
    pub features: BTreeMap<String, u64>,
    pub description: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Module {
    pub version: u32,
    pub classes: BTreeMap<String, String>,
    pub description: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub package: String,
    pub protocol_version: u32,
    pub providers: BTreeMap<String, String>,
    pub modules: BTreeMap<String, Module>,
    pub services: Vec<Service>,
    /// Recognized microG broker actions with no local endpoint. The guest
    /// receives ConnectionResult.API_DISABLED and no binder for these IDs.
    pub disabled: BTreeMap<u32, Vec<String>>,
    pub unavailable: Vec<String>,
}

pub fn catalog() -> &'static Catalog {
    static REGISTRY: OnceLock<Catalog> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        serde_json::from_str(include_str!("../services.json")).expect("built-in service registry")
    })
}

#[derive(Debug, Default, Deserialize)]
struct Config {
    #[serde(default, alias = "enable-google-services")]
    enable_google_services: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Policy {
    #[default]
    Off,
    Local,
}

pub fn config_path(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    let path = |key| env.get(key).map(PathBuf::from).filter(|p| p.is_absolute());
    path("XDG_CONFIG_HOME")
        .or_else(|| path("HOME").map(|p| p.join(".config")))
        .map(|p| p.join("shiraz/config.json"))
}

fn enabled(path: &Path) -> io::Result<bool> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if !meta.is_file() || meta.len() > CONFIG_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Expected a regular Shiraz config.json of at most 64 KiB",
        ));
    }
    let file = File::open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let opened = file.metadata()?;
        if (opened.dev(), opened.ino()) != (meta.dev(), meta.ino()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Shiraz config.json changed during open",
            ));
        }
    }
    let mut bytes = Vec::new();
    file.take(CONFIG_LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > CONFIG_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Shiraz config.json is too large",
        ));
    }
    // Serde also accepts positional arrays for structs. An opt-in must name the key.
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Shiraz config.json must be an object",
        ));
    }
    let config: Config = serde_json::from_slice(&bytes).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid Shiraz config.json. Use a JSON object with a boolean enable_google_services.",
        )
    })?;
    Ok(config.enable_google_services)
}

impl Policy {
    /// An explicit per-launch choice wins. An absent configuration is off.
    /// No environment variable or guest-owned profile grants consent.
    pub fn resolve(env: &BTreeMap<String, String>, choice: Option<bool>) -> io::Result<Self> {
        let on = match choice {
            Some(on) => on,
            None => config_path(env)
                .as_deref()
                .map(enabled)
                .transpose()?
                .unwrap_or(false),
        };
        Ok(if on { Self::Local } else { Self::Off })
    }

    /// Set only the derived switch on a private launch environment. The
    /// configuration file and its parent directory stay outside the guest.
    pub fn apply(self, env: &mut BTreeMap<String, String>) {
        env.insert(
            POLICY_VAR.into(),
            if self == Self::Local { "1" } else { "0" }.into(),
        );
    }

    pub fn resolve_service(self, package: &str, action: &str) -> Option<&'static Service> {
        if self != Self::Local || package != catalog().package {
            return None;
        }
        catalog()
            .services
            .iter()
            .find(|s| s.actions.iter().any(|a| a == action))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeSet, fs};

    #[test]
    fn disabled_by_default_even_with_an_inherited_marker() {
        let mut env = BTreeMap::from([(POLICY_VAR.to_owned(), "1".into())]);
        let policy = Policy::resolve(&env, None).unwrap();
        assert_eq!(policy, Policy::Off);
        policy.apply(&mut env);
        assert_eq!(env[POLICY_VAR], "0");
        assert!(
            policy
                .resolve_service(&catalog().package, &catalog().services[0].actions[0])
                .is_none()
        );
        assert_eq!(Policy::resolve(&env, Some(true)).unwrap(), Policy::Local);
        assert_eq!(Policy::resolve(&env, None).unwrap(), Policy::Off);
    }

    #[test]
    fn only_a_host_boolean_or_a_launch_option_activates_services() {
        let dir = tempfile::tempdir().unwrap();
        let mut env = BTreeMap::from([("HOME".into(), dir.path().display().to_string())]);
        assert_eq!(
            config_path(&env).unwrap(),
            dir.path().join(".config/shiraz/config.json")
        );
        env.insert(
            "XDG_CONFIG_HOME".into(),
            dir.path().join("cfg").display().to_string(),
        );
        let path = config_path(&env).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        assert_eq!(Policy::resolve(&env, None).unwrap(), Policy::Off);
        for value in [
            r#"{}"#,
            r#"{"enable_google_services":false}"#,
            r#"{"other":true}"#,
        ] {
            fs::write(&path, value).unwrap();
            assert_eq!(Policy::resolve(&env, None).unwrap(), Policy::Off);
        }
        for value in [
            r#"{"enable_google_services":true}"#,
            r#"{"enable-google-services":true}"#,
        ] {
            fs::write(&path, value).unwrap();
            assert_eq!(Policy::resolve(&env, None).unwrap(), Policy::Local);
            assert_eq!(Policy::resolve(&env, Some(false)).unwrap(), Policy::Off);
        }
        for value in [
            r#"{"enable_google_services":"true"}"#,
            r#"{"enable_google_services":null}"#,
            r#"{"enable_google_services":true,"enable_google_services":false}"#,
            "true",
            "[true]",
            r#"{"enable_google_services":true,"enable-google-services":true}"#,
            "{",
        ] {
            fs::write(&path, value).unwrap();
            assert!(Policy::resolve(&env, None).is_err());
        }
        fs::write(&path, vec![b' '; CONFIG_LIMIT as usize + 1]).unwrap();
        assert!(Policy::resolve(&env, None).is_err());
    }

    #[test]
    fn service_ids_and_discovery_actions_are_unique_and_package_scoped() {
        let c = catalog();
        assert!(c.providers.contains_key("com.google.android.gms.chimera"));
        assert!(c.providers.contains_key("com.google.android.gms.fonts"));
        let mut ids = BTreeSet::new();
        let mut actions = BTreeSet::new();
        let mut names = BTreeSet::new();
        for service in &c.services {
            assert!(names.insert(&service.name));
            if let Some(id) = service.id {
                assert!(id != 0 && ids.insert(id));
            }
            assert!(!service.actions.is_empty());
            for action in &service.actions {
                assert!(actions.insert(action));
                assert!(Policy::Local.resolve_service("other.pkg", action).is_none());
                assert_eq!(
                    Policy::Local
                        .resolve_service(&c.package, action)
                        .unwrap()
                        .name,
                    service.name
                );
            }
        }
        for (&id, disabled) in &c.disabled {
            assert_ne!(id, 0);
            assert!(ids.insert(id));
            assert!(!disabled.is_empty());
            for action in disabled {
                assert!(actions.insert(action));
                assert!(Policy::Local.resolve_service(&c.package, action).is_none());
            }
        }
        for (name, module) in &c.modules {
            assert!(name.starts_with("com.google."));
            assert!(!module.classes.is_empty());
            assert!((1..=i32::MAX as u32).contains(&module.version));
            for (entry, local_class) in &module.classes {
                assert!(entry.starts_with("com.google."));
                assert!(
                    !local_class.is_empty()
                        && local_class.chars().all(|c| c.is_ascii_alphanumeric())
                );
            }
        }
        // All broker IDs with at least one action in the pinned reference.
        // Advertising ID and other direct binders have no broker ID.
        assert_eq!(ids.len(), 163);
        assert_eq!(
            actions.len()
                - c.services
                    .iter()
                    .filter(|s| s.id.is_none())
                    .map(|s| s.actions.len())
                    .sum::<usize>(),
            169
        );
        assert!(
            Policy::Local
                .resolve_service(&c.package, "unknown")
                .is_none()
        );
    }
}
