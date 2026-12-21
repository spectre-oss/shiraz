// SPDX-License-Identifier: GPL-3.0-only
//! A snapshot of Komi's published Android lists, distinct from its live search index.
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::catalog::{Entry, checked_query, offset};
use crate::http::{GITHUB, KOMI};
use crate::{App, Catalog, Client, Invalid, Result, clean, control, local};

const NAME: &str = "Komi Store (offline GitHub snapshot)";
const DB_LIMIT: u64 = 24 * 1024 * 1024;
const MAX_FILES: usize = 32;
const MAX_ENTRIES: usize = 32_768;
const MIRROR_REPO: &str = "komi-store/komi-store-backend-data";

#[derive(Debug, Serialize)]
pub struct Source {
    pub name: &'static str,
    pub project: &'static str,
    pub discovery: &'static str,
    pub database: &'static str,
    pub releases: &'static str,
    pub project_license: &'static str,
    pub coverage: &'static str,
}

pub const SOURCE: Source = Source {
    name: "Komi Store (formerly GitHub Store)",
    project: "https://github.com/komi-store/komi-store",
    discovery: KOMI,
    database: "https://github.com/komi-store/komi-store-backend-data",
    releases: "GitHub Releases, directly from each publisher",
    project_license: "Apache-2.0. Each app has its own license.",
    coverage: "Published Android lists and topics. Live search can find additional apps.",
};

#[derive(Deserialize)]
struct Tree {
    sha: String,
    truncated: bool,
    tree: Vec<Node>,
}

#[derive(Deserialize)]
struct Node {
    path: String,
    #[serde(rename = "type")]
    kind: String,
    mode: String,
    size: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct List {
    category: String,
    platform: String,
    total_count: usize,
    last_updated: String,
    repositories: Vec<Entry>,
}

#[derive(Debug, Deserialize, Serialize)]
struct Group {
    updated: String,
    keys: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize)]
struct Row {
    app: App,
    topics: BTreeSet<String>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Database {
    format: u32,
    revision: String,
    fetched_at: u64,
    groups: BTreeMap<String, Group>,
    rows: BTreeMap<String, Row>,
}

#[derive(Debug, Serialize)]
pub struct Snapshot<'a> {
    pub revision: &'a str,
    pub fetched_at: u64,
    pub repositories: usize,
    pub lists: BTreeMap<&'a str, usize>,
}

fn valid_revision(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn valid_category(category: &str) -> bool {
    let slug = category.strip_prefix("topics/").unwrap_or(category);
    (1..=64).contains(&slug.len())
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn valid_text(value: &str, chars: usize) -> bool {
    value.chars().count() <= chars && !value.chars().any(control)
}

fn plan(tree: &Tree) -> Result<BTreeMap<&str, u64>> {
    if tree.truncated || !valid_revision(&tree.sha) {
        return Err(Invalid("Incomplete Komi Store database revision".into()));
    }
    let mut files = BTreeMap::new();
    let mut total = 0;
    for node in &tree.tree {
        let Some(category) = node
            .path
            .strip_prefix("cached-data/")
            .and_then(|path| path.strip_suffix("/android.json"))
        else {
            continue;
        };
        let size = node.size.unwrap_or_default();
        if node.kind != "blob"
            || node.mode != "100644"
            || !valid_category(category)
            || !(1..=8 * 1024 * 1024).contains(&size)
            || files.insert(category, size).is_some()
            || files.len() > MAX_FILES
        {
            return Err(Invalid(
                "Unexpected Android file in the Komi Store tree".into(),
            ));
        }
        total += size;
    }
    if total > DB_LIMIT
        || ["trending", "new-releases", "most-popular", "feed"]
            .iter()
            .any(|name| !files.contains_key(name))
    {
        return Err(Invalid(
            "Missing or oversized Komi Store Android lists".into(),
        ));
    }
    Ok(files)
}

impl Client {
    /// Resolve once and retrieve every list by immutable Git tree ID. Never
    /// replace the previous snapshot on a failed or partial transfer.
    pub fn sync(&self, path: &Path) -> Result<Database> {
        let url = Url::parse(&format!(
            "{GITHUB}/repos/{MIRROR_REPO}/git/trees/main?recursive=1"
        ))
        .unwrap();
        let tree: Tree = self.json(url)?;
        if let Ok(Some(existing)) = Database::load(path)
            && !tree.truncated
            && existing.revision == tree.sha
            && plan(&tree)?
                .keys()
                .copied()
                .eq(existing.groups.keys().map(String::as_str))
        {
            return Ok(existing);
        }
        refresh(path, &tree, |category, size| {
            let url = Url::parse(&format!(
                "https://raw.githubusercontent.com/{MIRROR_REPO}/{}/cached-data/{category}/android.json",
                tree.sha
            )).expect("validated Git tree and category");
            self.json_bytes(url, size)
        })
    }
}

fn refresh(
    path: &Path,
    tree: &Tree,
    mut fetch: impl FnMut(&str, u64) -> Result<Vec<u8>>,
) -> Result<Database> {
    let mut lists = Vec::new();
    let mut count = 0;
    for (name, size) in plan(tree)? {
        let bytes = fetch(name, size)?;
        if bytes.len() as u64 != size {
            return Err(Invalid(format!("Incomplete Komi Store list {name}")));
        }
        let list: List = serde_json::from_slice(&bytes)?;
        count += list.repositories.len();
        if list.category != name
            || list.platform != "android"
            || list.total_count != list.repositories.len()
            || count > MAX_ENTRIES
            || list.last_updated.is_empty()
            || !valid_text(&list.last_updated, 48)
        {
            return Err(Invalid(format!("Invalid Komi Store list {name}")));
        }
        lists.push(list);
    }
    let mut db = Database {
        format: 1,
        revision: tree.sha.clone(),
        fetched_at: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs(),
        groups: BTreeMap::new(),
        rows: BTreeMap::new(),
    };
    // Prefer newer release information, retaining useful fields from older
    // lists. Preserve the publisher's ordering within every category.
    lists.sort_by(|a, b| b.last_updated.cmp(&a.last_updated));
    for list in lists {
        let mut keys = Vec::new();
        let mut seen = BTreeSet::new();
        for mut entry in list.repositories {
            let topics = entry.topics.take().unwrap_or_default();
            let language = entry.language.take();
            let app = entry.app().ok_or_else(|| {
                Invalid("Invalid GitHub repository in the Android database".into())
            })?;
            let key = app.repo.to_string().to_ascii_lowercase();
            if seen.insert(key.clone()) {
                keys.push(key.clone());
            }
            let row = db.rows.entry(key).or_insert_with(|| Row {
                app: app.clone(),
                topics: BTreeSet::new(),
            });
            row.app.license = row.app.license.take().or(app.license);
            row.app.version = row.app.version.take().or(app.version);
            if row.app.description.is_empty() {
                row.app.description = app.description;
            }
            for topic in topics.into_iter().take(32).chain(language) {
                row.topics.insert(clean(&topic, 64));
            }
            if let Some(topic) = list.category.strip_prefix("topics/") {
                row.topics.insert(topic.to_owned());
            }
        }
        db.groups.insert(
            list.category,
            Group {
                updated: list.last_updated,
                keys,
            },
        );
    }
    db.validate()?;
    local::save(path, &db, DB_LIMIT)?;
    Ok(db)
}

impl Database {
    pub fn load(path: &Path) -> Result<Option<Self>> {
        let db: Option<Self> = local::read(path, DB_LIMIT)?;
        if let Some(db) = &db {
            db.validate()?;
        }
        Ok(db)
    }

    fn validate(&self) -> Result<()> {
        let invalid =
            || Invalid("Invalid local Komi Store database. Run shiraz store sync.".into());
        if self.format != 1
            || !valid_revision(&self.revision)
            || self.groups.is_empty()
            || self.groups.len() > MAX_FILES
            || self.rows.is_empty()
            || self.rows.len() > MAX_ENTRIES
        {
            return Err(invalid());
        }
        let mut count = 0;
        for (slug, group) in &self.groups {
            count += group.keys.len();
            if !valid_category(slug)
                || !valid_text(&group.updated, 48)
                || count > MAX_ENTRIES
                || group.keys.iter().any(|key| !self.rows.contains_key(key))
            {
                return Err(invalid());
            }
        }
        for (key, Row { app, topics }) in &self.rows {
            if *key != app.repo.to_string().to_ascii_lowercase()
                || !valid_text(&app.description, 512)
                || app.version.as_ref().is_some_and(|s| !valid_text(s, 256))
                || app.license.as_ref().is_some_and(|s| !valid_text(s, 96))
                || topics.iter().any(|tag| !valid_text(tag, 64))
            {
                return Err(invalid());
            }
        }
        Ok(())
    }

    pub fn snapshot(&self) -> Snapshot<'_> {
        Snapshot {
            revision: &self.revision,
            fetched_at: self.fetched_at,
            repositories: self.rows.len(),
            lists: self
                .groups
                .iter()
                .map(|(slug, group)| (slug.as_str(), group.keys.len()))
                .collect(),
        }
    }

    pub fn list(&self, category: &str, page: u32, limit: u32) -> Result<Catalog> {
        let entries = if category == "all" {
            self.rows.values().map(|row| &row.app).collect()
        } else {
            let group = self
                .groups
                .get(category)
                .or_else(|| self.groups.get(&format!("topics/{category}")))
                .ok_or_else(|| {
                    Invalid(
                        "No such offline category. Use shiraz store source for the list.".into(),
                    )
                })?;
            group.keys.iter().map(|key| &self.rows[key].app).collect()
        };
        paginate(entries, page, limit)
    }

    pub fn search(&self, query: &str, page: u32, limit: u32) -> Result<Catalog> {
        let query = checked_query(query)?.to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        let mut hits = Vec::new();
        for (key, row) in &self.rows {
            let mut searchable = format!(
                "{key} {} {}",
                row.app.description,
                row.app.license.as_deref().unwrap_or_default()
            );
            for tag in &row.topics {
                searchable.push(' ');
                searchable.push_str(tag);
            }
            let searchable = searchable.to_lowercase();
            if !terms.iter().all(|term| searchable.contains(term)) {
                continue;
            }
            let name = key.split_once('/').unwrap().1;
            let score = if key == &query || name == query {
                0
            } else if name.starts_with(&query) {
                1
            } else if key.contains(&query) {
                2
            } else {
                3
            };
            hits.push(((score, Reverse(row.app.stars), key), &row.app));
        }
        hits.sort_unstable_by_key(|item| item.0);
        paginate(hits.into_iter().map(|item| item.1).collect(), page, limit)
    }
}

fn paginate(apps: Vec<&App>, page: u32, limit: u32) -> Result<Catalog> {
    let total = apps.len() as u64;
    let skip = offset(page, limit)?.min(total) as usize;
    Ok(Catalog {
        source: NAME,
        total,
        apps: apps
            .into_iter()
            .skip(skip)
            .take(limit as usize)
            .cloned()
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    fn body(slug: &str) -> Vec<u8> {
        let old = slug == "most-popular";
        let entries = if slug == "trending" {
            vec![
                json!({"fullName":"z/b","htmlUrl":"https://github.com/z/b","hasInstallersAndroid":true,
                "description":"sound and video","stargazersCount":500}),
                json!({"fullName":"org/Sound","htmlUrl":"https://github.com/org/Sound",
                    "hasInstallersAndroid":true, "latestReleaseTag":"v2", "description":"آهنگ", "topics":["media"]}),
            ]
        } else if old {
            vec![
                json!({"fullName":"ORG/sound","htmlUrl":"https://github.com/org/sound",
                "hasInstallersAndroid":true, "latestReleaseTag":"v1","licenseSpdxId":"MIT", "language":"Kotlin"}),
            ]
        } else {
            Vec::new()
        };
        serde_json::to_vec(&json!({"category":slug,"platform":"android",
              "lastUpdated":if old {"2025-01-02"}else{"2026-03-04"},"totalCount":entries.len(),"repositories":entries})).unwrap()
    }

    fn tree() -> Tree {
        Tree {
            sha: "a".repeat(40),
            truncated: false,
            tree: [
                "trending",
                "new-releases",
                "most-popular",
                "feed",
                "topics/media",
            ]
            .into_iter()
            .map(|slug| Node {
                path: format!("cached-data/{slug}/android.json"),
                kind: "blob".into(),
                mode: "100644".into(),
                size: Some(body(slug).len() as u64),
            })
            .collect(),
        }
    }

    #[test]
    fn offline_snapshot_merges_case_variants_and_preserves_category_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.json");
        assert!(Database::load(&path).unwrap().is_none());
        let db = refresh(&path, &tree(), |name, _| Ok(body(name))).unwrap();
        assert_eq!(db.snapshot().repositories, 2);
        let db = Database::load(&path).unwrap().unwrap();
        assert_eq!(
            db.list("trending", 1, 1).unwrap().apps[0].repo.to_string(),
            "z/b"
        );
        let page = db.list("trending", 2, 1).unwrap();
        assert_eq!(page.total, 2);
        assert_eq!(page.apps[0].version.as_deref(), Some("v2"));
        assert_eq!(page.apps[0].license.as_deref(), Some("MIT"));
        assert_eq!(
            db.search("sound", 1, 2).unwrap().apps[0].repo.to_string(),
            "org/Sound"
        );
        assert_eq!(db.search("media KOTLIN آهنگ", 1, 3).unwrap().total, 1);
        assert!(db.search("sound", u32::MAX, 100).unwrap().apps.is_empty());
        assert!(db.search("  ", 1, 10).is_err());
        assert!(db.search("abc", 1, 101).is_err());
        assert!(db.list("missing", 1, 10).is_err());
        assert!(db.list("media", 1, 10).unwrap().apps.is_empty());
    }

    #[test]
    fn refuses_unsafe_trees_and_never_replaces_good_data_on_partial_transfers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.json");
        refresh(&path, &tree(), |name, _| Ok(body(name))).unwrap();
        let before = fs::read(&path).unwrap();
        let mut t = tree();
        t.sha = "b".repeat(40);
        assert!(
            refresh(&path, &t, |name, _| if name == "trending" {
                Ok(vec![0])
            } else {
                Ok(body(name))
            })
            .is_err()
        );
        assert!(
            refresh(&path, &t, |name, _| {
                let mut data = body(name);
                if name == "trending" {
                    data.fill(b' ');
                }
                Ok(data)
            })
            .is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), before);
        for attack in [
            "cached-data/../android.json",
            "cached-data/a%2Fb/android.json",
            "cached-data/topics/a/b/android.json",
            "cached-data/feed/android.json",
        ] {
            let mut bad = tree();
            bad.tree[0].path = attack.into();
            assert!(plan(&bad).is_err());
        }
        let mut bad = tree();
        bad.truncated = true;
        assert!(plan(&bad).is_err());
        bad.truncated = false;
        bad.tree[0].mode = "120000".into();
        assert!(plan(&bad).is_err());
        bad = tree();
        bad.tree[0].size = Some(u64::MAX);
        assert!(plan(&bad).is_err());
        bad = tree();
        bad.sha = "../".into();
        assert!(plan(&bad).is_err());

        let mut data: serde_json::Value = serde_json::from_slice(&before).unwrap();
        data["rows"]["z/b"]["app"]["description"] = json!("\u{1b}[3m");
        fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
        assert!(Database::load(&path).is_err());
        data["rows"]["z/b"]["app"]["description"] = json!("");
        data["rows"]["z/b"]["app"]["repo"] = json!("https://example.com/a");
        fs::write(&path, serde_json::to_vec(&data).unwrap()).unwrap();
        assert!(Database::load(&path).is_err());
    }
}
