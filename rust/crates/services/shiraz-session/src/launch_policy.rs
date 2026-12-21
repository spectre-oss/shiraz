// SPDX-License-Identifier: GPL-3.0-only
//! A daemon can supervise several apps concurrently. Only the matching live APK
//! inherits a per-launch choice, and the final process reaper gives it up.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use shiraz_play_services::{POLICY_VAR, Policy};

use crate::error::{Result, SessionError};

#[derive(Debug, Clone, Default)]
pub(crate) struct SessionPolicies {
    fallback: Policy,
    live: Arc<Mutex<Vec<Grant>>>,
}

#[derive(Debug)]
struct Grant {
    launch: String,
    package: String,
    sha256: String,
    policy: Policy,
}

pub(crate) struct LaunchPolicy {
    launch: String,
    policies: SessionPolicies,
}

impl Drop for LaunchPolicy {
    fn drop(&mut self) {
        if let Ok(mut live) = self.policies.live.lock() {
            live.retain(|entry| entry.launch != self.launch);
        }
    }
}

fn approved(env: &BTreeMap<String, String>) -> Option<Policy> {
    env.get(POLICY_VAR)
        .map(|v| if v == "1" { Policy::Local } else { Policy::Off })
}

impl SessionPolicies {
    /// Only read a trusted launcher overlay. The ambient environment may contain
    /// a stale internal switch from a previous process.
    pub(crate) fn new(overlay: Option<&BTreeMap<String, String>>) -> Self {
        Self {
            fallback: overlay.and_then(approved).unwrap_or_default(),
            ..Self::default()
        }
    }

    pub(crate) fn worker(&self, package: &str, digest: &str) -> Policy {
        let Ok(live) = self.live.lock() else {
            return Policy::Off;
        };
        live.iter()
            .find(|entry| entry.package == package && entry.sha256 == digest)
            .map_or(self.fallback, |entry| entry.policy)
    }

    pub(crate) fn acquire(
        &self,
        launch: &str,
        package: &str,
        digest: &str,
        overlay: Option<&BTreeMap<String, String>>,
        env: &mut BTreeMap<String, String>,
    ) -> Result<LaunchPolicy> {
        let mut live = self
            .live
            .lock()
            .map_err(|_| SessionError::Runtime("Session policy lock poisoned".into()))?;
        let existing = live
            .iter()
            .find(|entry| entry.package == package && entry.sha256 == digest)
            .map(|entry| entry.policy);
        let policy = overlay
            .and_then(approved)
            .or(existing)
            .unwrap_or(self.fallback);
        if existing.is_some_and(|active| active != policy) {
            return Err(SessionError::Permission(
                "Close this app before changing its Play services setting".into(),
            ));
        }
        live.push(Grant {
            launch: launch.into(),
            package: package.into(),
            sha256: digest.into(),
            policy,
        });
        policy.apply(env);
        Ok(LaunchPolicy {
            launch: launch.into(),
            policies: self.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workers_inherit_only_a_live_matching_launch() {
        let policies = SessionPolicies::new(None);
        let enabled = BTreeMap::from([(POLICY_VAR.to_owned(), "1".into())]);
        let disabled = BTreeMap::from([(POLICY_VAR.to_owned(), "0".into())]);
        let mut env = enabled.clone();
        let other = policies
            .acquire("one", "other", "abc", None, &mut env)
            .unwrap();
        assert_eq!(env[POLICY_VAR], "0");
        let primary = policies
            .acquire("two", "app", "def", Some(&enabled), &mut env)
            .unwrap();
        assert_eq!(env[POLICY_VAR], "1");
        assert_eq!(policies.worker("app", "def"), Policy::Local);
        assert_eq!(policies.worker("app", "abc"), Policy::Off);
        assert_eq!(policies.worker("other", "abc"), Policy::Off);
        assert_eq!(policies.worker("other", "def"), Policy::Off);
        env.clear();
        let secondary = policies
            .acquire("three", "app", "def", None, &mut env)
            .unwrap();
        assert_eq!(env[POLICY_VAR], "1");
        assert!(
            policies
                .acquire("four", "app", "def", Some(&disabled), &mut env)
                .is_err()
        );
        drop(primary);
        assert_eq!(policies.worker("app", "def"), Policy::Local);
        drop(secondary);
        assert_eq!(policies.worker("app", "def"), Policy::Off);
        drop(other);
        assert!(policies.live.lock().unwrap().is_empty());
    }

    #[test]
    fn explicit_disable_covers_same_app_workers_even_in_an_enabled_session() {
        let enabled = BTreeMap::from([(POLICY_VAR.to_owned(), "1".into())]);
        let disabled = BTreeMap::from([(POLICY_VAR.to_owned(), "0".into())]);
        let policies = SessionPolicies::new(Some(&enabled));
        let mut env = enabled.clone();
        let _launch = policies
            .acquire("one", "app", "abc", Some(&disabled), &mut env)
            .unwrap();
        assert_eq!(env[POLICY_VAR], "0");
        assert_eq!(policies.worker("app", "abc"), Policy::Off);
        assert_eq!(policies.worker("other", "def"), Policy::Local);
    }
}
