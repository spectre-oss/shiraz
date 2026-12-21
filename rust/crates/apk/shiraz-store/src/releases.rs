// SPDX-License-Identifier: GPL-3.0-only
use serde::{Deserialize, Serialize};
use shiraz_types::{Abi, Sha256};
use url::Url;

use crate::catalog::offset;
use crate::http::GITHUB;
use crate::{Client, Invalid, Repository, Result, clean, control};

#[derive(Debug, Deserialize, Serialize)]
pub struct Asset {
    pub(crate) id: u64,
    pub name: String,
    pub size: u64,
    pub digest: Option<String>,
    #[serde(skip_serializing)]
    state: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Release {
    #[serde(rename(deserialize = "tag_name"))]
    pub tag: String,
    pub published_at: Option<String>,
    pub prerelease: bool,
    #[serde(skip_serializing)]
    draft: bool,
    pub assets: Vec<Asset>,
}

#[derive(Debug)]
pub struct Selection {
    pub(crate) repo: Repository,
    pub tag: String,
    pub asset: Asset,
}

pub(super) fn valid_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag.len() <= 512
        && !matches!(tag, "." | "..")
        && !tag.chars().any(|c| c.is_whitespace() || control(c))
}

fn tag_url(repo: &Repository, tag: &str) -> Result<Url> {
    if !valid_tag(tag) {
        return Err(Invalid("Invalid GitHub version tag".into()));
    }
    let mut url = Url::parse(&format!("{GITHUB}/repos/{repo}/releases/tags")).unwrap();
    url.path_segments_mut().unwrap().push(tag);
    Ok(url)
}

pub(super) fn valid_filename(name: &str) -> bool {
    name.len() <= 512
        && !name.contains(['/', '\\'])
        && !name.chars().any(control)
        && name.to_ascii_lowercase().ends_with(".apk")
}

impl Asset {
    fn is_apk(&self) -> bool {
        self.state == "uploaded" && self.id > 0 && self.size > 0 && valid_filename(&self.name)
    }

    pub(crate) fn published_digest(&self) -> Result<Option<Sha256>> {
        self.digest
            .as_ref()
            .map(|d| {
                d.strip_prefix("sha256:")
                    .and_then(|v| Sha256::parse(v).ok())
                    .ok_or_else(|| {
                        Invalid("Invalid SHA-256 digest in GitHub asset metadata".into())
                    })
            })
            .transpose()
    }

    /// Prefer a stable mobile build for this host. Filenames are only a hint.
    /// The normal Shiraz inspector checks the APK itself before launch.
    fn rank(&self, abi: Abi) -> Option<(u8, u8, u8)> {
        let name = self
            .name
            .to_ascii_lowercase()
            .replace("x86_64", "x64")
            .replace("x86-64", "x64");
        let parts: Vec<_> = name
            .split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|s| !s.is_empty())
            .collect();
        let has = |words: &[&str]| parts.iter().any(|part| words.contains(part));
        let exact = match abi {
            Abi::X86_64 => has(&["x64", "amd64"]),
            Abi::Arm64V8a => has(&["arm64", "aarch64", "v8a"]),
        };
        let arch = if exact {
            2
        } else if has(&["universal", "all", "fat"]) {
            1
        } else if has(&[
            "x86", "x64", "amd64", "i686", "armeabi", "arm", "arm32", "arm64", "armv7", "v7a",
            "v8a", "aarch64", "riscv64", "mips",
        ]) {
            return None;
        } else {
            1
        };
        let flavor = if has(&["debug", "unsigned", "unaligned", "test", "androidtest"]) {
            return None;
        } else if has(&["nightly", "snapshot", "canary"]) {
            0
        } else if has(&["beta", "alpha", "rc", "preview"]) {
            1
        } else {
            2
        };
        let mobile = if has(&["mobile", "phone"]) {
            2
        } else if has(&["leanback", "tv", "androidtv", "wear", "wearos"]) {
            0
        } else {
            1
        };
        Some((flavor, arch, mobile))
    }
}

impl Release {
    fn apk_only(mut self) -> Option<Self> {
        if self.draft || !valid_tag(&self.tag) {
            return None;
        }
        self.assets.retain(Asset::is_apk);
        self.published_at = self.published_at.map(|s| clean(&s, 40));
        (!self.assets.is_empty()).then_some(self)
    }

    /// A tie may mean different editions or even different apps in a monorepo.
    /// Require the filename in that case, never choose by file size.
    pub fn preferred(&self, abi: Abi) -> Option<&Asset> {
        let candidates = self
            .assets
            .iter()
            .filter_map(|a| a.rank(abi).map(|score| (score, a)));
        let best = candidates.clone().max_by_key(|(score, _)| *score)?;
        (candidates.filter(|(score, _)| *score == best.0).count() == 1).then_some(best.1)
    }

    fn select(mut self, repo: &Repository, abi: Abi, filename: Option<&str>) -> Result<Selection> {
        let asset = if let Some(filename) = filename {
            self.assets.iter().find(|a| a.name == filename)
        } else {
            self.preferred(abi)
        };
        let Some(id) = asset.map(|a| a.id) else {
            let options = self
                .assets
                .iter()
                .take(12)
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            return Err(Invalid(format!(
                "No unique matching {abi} APK for {repo} {}. Use --asset with one of [{options}]",
                self.tag
            )));
        };
        let index = self.assets.iter().position(|a| a.id == id).unwrap();
        Ok(Selection {
            repo: repo.clone(),
            tag: self.tag,
            asset: self.assets.swap_remove(index),
        })
    }
}

impl Client {
    /// GitHub paginates all releases together. Keep the release page boundary
    /// so that an empty page never causes an unbounded walk through a repository.
    pub fn versions(&self, repo: &Repository, page: u32, limit: u32) -> Result<Vec<Release>> {
        offset(page, limit)?;
        let url = Url::parse(&format!(
            "{GITHUB}/repos/{repo}/releases?per_page={limit}&page={page}"
        ))
        .unwrap();
        let releases: Vec<Release> = self.json(url)?;
        Ok(releases.into_iter().filter_map(Release::apk_only).collect())
    }

    pub fn resolve(
        &self,
        repo: &Repository,
        abi: Abi,
        version: Option<&str>,
        asset: Option<&str>,
    ) -> Result<Selection> {
        let release = if let Some(tag) = version {
            let exact: Release = self.json(tag_url(repo, tag)?)?;
            exact
                .apk_only()
                .filter(|r| r.tag == tag)
                .ok_or_else(|| Invalid(format!("No public APK for {repo} at tag {tag}")))?
        } else {
            self.versions(repo,1,30)?.into_iter().filter(|r|!r.prerelease)
                .max_by(|a,b|a.published_at.cmp(&b.published_at))
                .ok_or_else(||Invalid(format!("No stable APK in the 30 newest releases of {repo}. Use store versions and specify --version.")))?
        };
        release.select(repo, abi, asset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn release(names: &[&str]) -> Release {
        Release {
            tag: "1.2".into(),
            draft: false,
            prerelease: false,
            published_at: None,
            assets: names
                .iter()
                .enumerate()
                .map(|(i, name)| Asset {
                    id: i as u64 + 1,
                    name: name.to_string(),
                    size: 49,
                    digest: None,
                    state: "uploaded".into(),
                })
                .collect(),
        }
    }
    #[test]
    fn repo_names_and_scoped_tags() {
        for s in [
            "a",
            "/r",
            "../a",
            "a/..",
            "a/a/b",
            "a/%2F",
            "https://evil.org/a/b",
            "a\\b/r",
            "a/x?y=z",
            "a/\n",
            "-a/b",
        ] {
            assert!(s.parse::<Repository>().is_err(), "{s:?}");
        }
        let repo: Repository = "https://github.com/Test-1/App_1.2/".parse().unwrap();
        assert_eq!(repo.to_string(), "Test-1/App_1.2");
        assert!(tag_url(&repo, "..").is_err());
        assert_eq!(
            tag_url(&repo, "stable/v1#2").unwrap().as_str(),
            "https://api.github.com/repos/Test-1/App_1.2/releases/tags/stable%2Fv1%232"
        );
    }
    #[test]
    fn picks_stable_and_native_apks() {
        let rel = release(&[
            "app-arm64-v8a.apk",
            "app-x86_64.apk",
            "app-universal.apk",
            "app-x86.apk",
            "app-x64-debug.apk",
            "split.apks",
            "app.apk.sha256",
        ])
        .apk_only()
        .unwrap();
        assert_eq!(rel.assets.len(), 5);
        assert_eq!(rel.preferred(Abi::X86_64).unwrap().name, "app-x86_64.apk");
        assert_eq!(
            rel.preferred(Abi::Arm64V8a).unwrap().name,
            "app-arm64-v8a.apk"
        );
        assert_eq!(
            release(&["app-tv.apk", "app.APK", "app-x64-beta.apk"])
                .preferred(Abi::X86_64)
                .unwrap()
                .name,
            "app.APK"
        );
        assert!(
            release(&["app-arm64-v8a.apk", "app-x86.apk", "app-debug.apk"])
                .preferred(Abi::X86_64)
                .is_none()
        );
    }
    #[test]
    fn only_uploaded_apks_and_exact_variants() {
        let mut empty = release(&[".abb", "notes.txt", "../a.apk", "a\u{202e}.apk", "a.apk"]);
        empty.assets.last_mut().unwrap().state = "open".into();
        assert!(empty.apk_only().is_none());
        let repo: Repository = "a/b".parse().unwrap();
        for name in [None, Some("absent.apk")] {
            assert!(
                release(&["one.apk", "two.apk"])
                    .select(&repo, Abi::X86_64, name)
                    .is_err()
            );
        }
        let sel = release(&["one.apk", "two.apk"])
            .select(&repo, Abi::X86_64, Some("two.apk"))
            .unwrap();
        assert_eq!(sel.asset.name, "two.apk");
    }
}
