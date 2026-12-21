// SPDX-License-Identifier: GPL-3.0-only
use std::io::Read;
use std::time::Duration;

use serde::de::DeserializeOwned;
use url::Url;

use crate::{Invalid, Repository, Result, StoreError};

pub(crate) const KOMI: &str = "https://api.github-store.org/v1";
pub(crate) const MIRROR: &str =
    "https://raw.githubusercontent.com/komi-store/komi-store-backend-data/main/cached-data";
pub(crate) const GITHUB: &str = "https://api.github.com";
const MAX_JSON: u64 = 12 * 1024 * 1024;

pub struct Client {
    agent: ureq::Agent,
}

impl Default for Client {
    fn default() -> Self {
        Self {
            agent: ureq::AgentBuilder::new()
                .https_only(true)
                .redirects(0)
                .timeout_connect(Duration::from_secs(10))
                .timeout_read(Duration::from_secs(30))
                .user_agent("Shiraz-Store/1.0")
                .build(),
        }
    }
}

fn approved_url(url: &Url, binary: bool) -> Result<&'static str> {
    if url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.fragment().is_none()
    {
        match url.host_str() {
            Some("api.github.com") => return Ok("GitHub"),
            Some("api.github-store.org") if !binary => return Ok("Komi Store"),
            Some("raw.githubusercontent.com") if !binary => return Ok("Komi Store mirror"),
            Some(
                "release-assets.githubusercontent.com"
                | "objects.githubusercontent.com"
                | "github-releases.githubusercontent.com",
            ) if binary => return Ok("GitHub release assets"),
            _ => {}
        }
    }
    Err(Invalid(
        "Refused a download outside the store's HTTPS origins".into(),
    ))
}

fn response_error(service: &'static str, code: u16, response: &ureq::Response) -> StoreError {
    let detail = match code {
        429 | 403 if code == 429 || response.header("X-RateLimit-Remaining") == Some("0") => {
            if let Some(seconds) = response
                .header("Retry-After")
                .and_then(|s| s.parse::<u32>().ok())
            {
                format!(" (rate limit reached, retry in {seconds} seconds)")
            } else {
                " (rate limit reached, try again later)".to_owned()
            }
        }
        404 => " (no public repository, release or asset at this address)".to_owned(),
        _ => String::new(),
    };
    StoreError::Http {
        service,
        code,
        detail,
    }
}

impl Client {
    fn request(&self, mut url: Url, binary: bool) -> Result<ureq::Response> {
        // Use anonymous requests. Redirects to GitHub's short-lived signed URLs
        // must never inherit credentials, or appear in logs and error messages.
        let origin = approved_url(&url, binary)?;
        for _ in 0..=3 {
            let service = approved_url(&url, binary)?;
            if service != origin && !(binary && service == "GitHub release assets") {
                return Err(Invalid("Unexpected store redirect".into()));
            }
            let mut request = self
                .agent
                .get(url.as_str())
                .timeout(Duration::from_secs(if binary { 600 } else { 25 }));
            if service == "GitHub" {
                request = request.set("X-GitHub-Api-Version", "2026-03-10").set(
                    "Accept",
                    if binary {
                        "application/octet-stream"
                    } else {
                        "application/vnd.github+json"
                    },
                );
            }
            if binary {
                request = request.set("Accept-Encoding", "identity");
            }
            let response = match request.call() {
                Ok(r) => r,
                Err(ureq::Error::Status(code, r)) => return Err(response_error(service, code, &r)),
                Err(ureq::Error::Transport(_)) => return Err(StoreError::Network(service)),
            };
            match response.status() {
                200 => return Ok(response),
                301 | 302 | 303 | 307 | 308 => {
                    let location = response
                        .header("Location")
                        .ok_or_else(|| Invalid("Missing redirect location".into()))?;
                    url = url
                        .join(location)
                        .map_err(|_| Invalid("Malformed store redirect".into()))?;
                }
                status => return Err(response_error(service, status, &response)),
            }
        }
        Err(Invalid("Too many store redirects".into()))
    }

    pub(crate) fn json<T: DeserializeOwned>(&self, url: Url) -> Result<T> {
        let bytes = self.json_bytes(url, MAX_JSON)?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub(crate) fn json_bytes(&self, url: Url, limit: u64) -> Result<Vec<u8>> {
        let limit = limit.min(MAX_JSON);
        let response = self.request(url, false)?;
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(limit + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(Invalid("Store response exceeded its size limit.".into()));
        }
        Ok(bytes)
    }

    pub(crate) fn asset_reader(&self, repo: &Repository, id: u64) -> Result<impl Read> {
        let url = Url::parse(&format!("{GITHUB}/repos/{repo}/releases/assets/{id}"))
            .expect("validated repository");
        Ok(self.request(url, true)?.into_reader())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_expected_public_services() {
        for url in [
            "http://api.github.com/repos/a/b",
            "https://api.github.com.example.org",
            "https://api.github.com@localhost",
            "https://localhost:9000",
            "https://api.github.com:9443",
            "https://user@api.github.com",
        ] {
            assert!(approved_url(&Url::parse(url).unwrap(), true).is_err());
        }
        let signed =
            Url::parse("https://release-assets.githubusercontent.com/a?token=test").unwrap();
        assert!(approved_url(&signed, true).is_ok());
        assert!(approved_url(&signed, false).is_err());
        assert!(approved_url(&Url::parse(KOMI).unwrap(), true).is_err());
    }
}
