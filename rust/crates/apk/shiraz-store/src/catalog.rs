// SPDX-License-Identifier: GPL-3.0-only
//! Komi's category, search, and GitHub-hosted category mirror formats.
use serde::{Deserialize, Serialize};
use url::Url;

use crate::http::{KOMI, MIRROR};
use crate::{Client, Invalid, Repository, Result, StoreError, clean};

#[derive(Clone, Copy, Debug)]
pub enum Category {
    Trending,
    NewReleases,
    MostPopular,
}

impl Category {
    pub fn slug(self) -> &'static str {
        match self {
            Self::Trending => "trending",
            Self::NewReleases => "new-releases",
            Self::MostPopular => "most-popular",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Catalog {
    pub source: &'static str,
    pub total: u64,
    pub apps: Vec<App>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct App {
    pub repo: Repository,
    pub version: Option<String>,
    pub license: Option<String>,
    pub description: String,
    pub stars: u64,
}

#[derive(Deserialize)]
struct Search {
    items: Vec<Entry>,
    #[serde(rename = "totalHits")]
    total: u64,
}

#[derive(Deserialize)]
struct Mirror {
    repositories: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Entry {
    full_name: String,
    html_url: String,
    has_installers_android: bool,
    platform_releases: Option<Platforms>,
    latest_release_tag: Option<String>,
    license: Option<License>,
    license_spdx_id: Option<String>,
    description: Option<String>,
    #[serde(default)]
    stargazers_count: u64,
    #[serde(default)]
    pub(super) topics: Option<Vec<String>>,
    pub(super) language: Option<String>,
}
#[derive(Deserialize)]
struct Platforms {
    android: Option<Android>,
}
#[derive(Deserialize)]
struct Android {
    tag: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct License {
    spdx_id: Option<String>,
    name: Option<String>,
}

impl Entry {
    pub(super) fn app(self) -> Option<App> {
        let repo = self.full_name.parse::<Repository>().ok()?;
        if !self.has_installers_android
            || !self
                .html_url
                .eq_ignore_ascii_case(&format!("https://github.com/{repo}"))
        {
            return None;
        }
        let version = self
            .platform_releases
            .and_then(|p| p.android)
            .and_then(|a| a.tag)
            .or(self.latest_release_tag)
            .map(|s| clean(&s, 256));
        let license = self
            .license
            .and_then(|l| l.spdx_id.filter(|s| s != "NOASSERTION").or(l.name))
            .or(self.license_spdx_id)
            .filter(|s| !s.is_empty() && s != "NOASSERTION")
            .map(|s| clean(&s, 96));
        Some(App {
            repo,
            version,
            license,
            description: clean(self.description.as_deref().unwrap_or_default(), 512),
            stars: self.stargazers_count,
        })
    }
}

pub(crate) fn offset(page: u32, limit: u32) -> Result<u64> {
    if page == 0 || !(1..=100).contains(&limit) {
        return Err(Invalid(
            "Use a positive --page and a --limit from 1 to 100".into(),
        ));
    }
    Ok(u64::from(page - 1) * u64::from(limit))
}

pub(crate) fn checked_query(query: &str) -> Result<&str> {
    let query = query.trim();
    if query.is_empty() || query.len() > 512 || query.chars().any(crate::control) {
        return Err(Invalid("Use a nonempty search of at most 512 bytes".into()));
    }
    Ok(query)
}

fn search_url(query: &str, page: u32, limit: u32) -> Result<Url> {
    let query = checked_query(query)?;
    let mut url = Url::parse(&format!("{KOMI}/search")).unwrap();
    url.query_pairs_mut()
        .append_pair("q", query)
        .append_pair("platform", "android")
        .append_pair("sort", "relevance")
        .append_pair("limit", &limit.to_string())
        .append_pair("offset", &offset(page, limit)?.to_string());
    Ok(url)
}

impl Client {
    /// Komi publishes a second copy of each category on GitHub. Do not retry
    /// rejected requests or replace valid empty results with a different feed.
    pub fn list(&self, category: Category, page: u32, limit: u32) -> Result<Catalog> {
        let start = offset(page, limit)?;
        let slug = category.slug();
        let url = Url::parse(&format!("{KOMI}/categories/{slug}/android")).unwrap();
        let (source, entries) = match self.json::<Vec<Entry>>(url) {
            Ok(items) => ("Komi Store", items),
            Err(
                StoreError::Network(_)
                | StoreError::Http {
                    code: 500..=599, ..
                },
            ) => {
                let url = Url::parse(&format!("{MIRROR}/{slug}/android.json")).unwrap();
                (
                    "Komi Store (GitHub mirror)",
                    self.json::<Mirror>(url)?.repositories,
                )
            }
            Err(other) => return Err(other),
        };
        let apps: Vec<_> = entries.into_iter().filter_map(Entry::app).collect();
        let total = apps.len() as u64;
        Ok(Catalog {
            source,
            total,
            apps: apps
                .into_iter()
                .skip(start.min(total) as usize)
                .take(limit as usize)
                .collect(),
        })
    }

    pub fn search(&self, query: &str, page: u32, limit: u32) -> Result<Catalog> {
        let result: Search = self.json(search_url(query, page, limit)?)?;
        Ok(Catalog {
            source: "Komi Store",
            total: result.total,
            apps: result
                .items
                .into_iter()
                .filter_map(Entry::app)
                .take(limit as usize)
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_encodes_filters_and_unicode_separately() {
        let url = search_url("دفتر & ?# +/=", 3, 12).unwrap();
        let pairs: std::collections::BTreeMap<_, _> = url.query_pairs().collect();
        assert_eq!(pairs["q"], "دفتر & ?# +/=");
        assert_eq!(pairs["offset"], "24");
        assert_eq!(pairs["platform"], "android");
        assert!(search_url("  ", 1, 10).is_err());
        assert!(search_url("app", 0, 10).is_err());
        assert!(search_url("app", 1, 101).is_err());
    }
    #[test]
    fn catalog_requires_android_and_matching_github_repo() {
        let raw = r#"{"totalHits":4,"items":[
           {"fullName":"a/b","htmlUrl":"https://github.com/a/b","hasInstallersAndroid":true,
             "latestReleaseTag":"desktop","platformReleases":{"android":{"tag":"v2"}},
             "license":{"spdxId":"MIT"},"description":"hi\u001b[0m\n\u202e"},
           {"fullName":"a/b","htmlUrl":"https://codeberg.org/a/b","hasInstallersAndroid":true},
           {"fullName":"a/w","htmlUrl":"https://github.com/a/w","hasInstallersAndroid":false},
           {"fullName":"a/b","htmlUrl":"https://github.com/a/c","hasInstallersAndroid":true}]}"#;
        let result: Search = serde_json::from_str(raw).unwrap();
        let rows: Vec<_> = result.items.into_iter().filter_map(Entry::app).collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].version.as_deref(), Some("v2"));
        assert_eq!(rows[0].license.as_deref(), Some("MIT"));
        assert!(!rows[0].description.chars().any(crate::control));
    }
}
