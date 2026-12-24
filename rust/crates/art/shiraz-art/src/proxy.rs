// SPDX-License-Identifier: GPL-3.0-only
//! Explicitly network-enabled Linux runs can use the configured HTTP proxy.
//! ART and android.net.Proxy consult JVM properties. Native HTTP clients
//! usually consult the process environment instead.
//! Do not expose credentials, arbitrary URI suffixes, or NO_PROXY host lists.

use crate::{ArtError, Result};
use std::collections::BTreeMap;
use url::Url;

#[derive(Debug, Default)]
pub(crate) struct Options {
    pub java: Vec<String>,
    pub native: BTreeMap<String, String>,
}

pub(crate) fn options(env: &BTreeMap<String, String>) -> Result<Options> {
    let mut args = Options::default();
    for protocol in ["http", "https"] {
        let key = format!("{protocol}_proxy");
        let Some(value) = env
            .get(&key)
            .or_else(|| env.get(&key.to_ascii_uppercase()))
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let invalid = || {
            ArtError::Format(format!(
                "{key} must contain only an HTTP proxy host and port for an isolated app"
            ))
        };
        if value.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(invalid());
        }
        let url = Url::parse(value).map_err(|_| invalid())?;
        if url.scheme() != "http"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.path() != "/"
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(invalid());
        }
        let host = url.host_str().ok_or_else(invalid)?;
        let port = url
            .port_or_known_default()
            .filter(|n| *n != 0)
            .ok_or_else(invalid)?;
        args.java.extend([
            format!("-D{protocol}.proxyHost={host}"),
            format!("-D{protocol}.proxyPort={port}"),
        ]);
        // Recreate both spellings from the same parsed components. Never
        // pass the original proxy strings, credentials or exclusion lists.
        let endpoint = format!("http://{host}:{port}");
        args.native
            .insert(key.to_ascii_uppercase(), endpoint.clone());
        args.native.insert(key, endpoint);
    }
    Ok(args)
}

/// Only an HTTPS origin is needed. Never embed credentials or an arbitrary
/// path/query in the generated DEX, diagnostic output or process arguments.
pub(crate) fn check_origin(raw: &str) -> Result<String> {
    let invalid = || {
        ArtError::Format(
            "--network-check expects an HTTPS origin with no credentials, path, query or fragment"
                .into(),
        )
    };
    if raw.len() > 512 || raw.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(invalid());
    }
    let url = Url::parse(raw).map_err(|_| invalid())?;
    if url.scheme() != "https"
        || url.host().is_none()
        || url.port() == Some(0)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    Ok(url.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checks_require_an_explicit_tls_origin() {
        assert_eq!(
            check_origin("https://example.com:8443").unwrap(),
            "https://example.com:8443/"
        );
        for raw in [
            "http://example.com",
            "https://user@example.com",
            "https://example.com:0",
            "https://example.com/private",
            "https://example.com?q",
            "https://example.com/#fragment",
            "https://example.com/\n",
        ] {
            assert!(
                !check_origin(raw)
                    .unwrap_err()
                    .to_string()
                    .contains("example.com")
            );
        }
    }

    #[test]
    fn only_a_host_and_port_cross_the_process_boundary() {
        let mut env = BTreeMap::from([
            ("HTTP_PROXY".into(), "http://first.example".into()),
            ("http_proxy".into(), "http://second.example:3128".into()),
            ("HTTPS_PROXY".into(), "http://proxy.example".into()),
            ("NO_PROXY".into(), "private.example".into()),
        ]);
        let settings = options(&env).unwrap();
        assert_eq!(
            settings.java,
            [
                "-Dhttp.proxyHost=second.example",
                "-Dhttp.proxyPort=3128",
                "-Dhttps.proxyHost=proxy.example",
                "-Dhttps.proxyPort=80"
            ]
        );
        assert_eq!(
            settings.native,
            BTreeMap::from([
                ("http_proxy".into(), "http://second.example:3128".into()),
                ("HTTP_PROXY".into(), "http://second.example:3128".into()),
                ("https_proxy".into(), "http://proxy.example:80".into()),
                ("HTTPS_PROXY".into(), "http://proxy.example:80".into()),
            ])
        );
        assert!(options(&BTreeMap::new()).unwrap().native.is_empty());
        for value in [
            "http://user@example.com",
            "http://example.com/hidden",
            "http://example.com/?hidden",
            "http://example.com#fragment",
            "ftp://example.com",
            "http://example.com:0",
            "http://example.com\n",
        ] {
            env.insert("http_proxy".into(), value.into());
            let message = options(&env).unwrap_err().to_string();
            assert!(!message.contains("example.com"));
        }
    }
}
