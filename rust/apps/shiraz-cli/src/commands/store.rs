// SPDX-License-Identifier: GPL-3.0-only
//! Browse public Android releases and pass only verified downloads to the normal launcher.

use clap::{Args, Subcommand};
use serde_json::json;
use shiraz_platform::abi::{Abi, current_machine};
use shiraz_store::{Catalog, Category, Client, Database, Repository, SOURCE, Selection};
use shiraz_types::Sha256;
use std::path::PathBuf;

use super::{CliError, CliResult, print_pretty_sorted_json, run};

mod installed;

#[derive(Debug, Args)]
#[command(
    after_help = "Discovery uses Komi Store. Versions and APKs come from GitHub Releases.\nUse OWNER/REPO or a public https://github.com/OWNER/REPO URL.\nExample: shiraz store versions FossifyOrg/Calculator"
)]
pub struct StoreArgs {
    #[command(subcommand)]
    command: StoreCommand,
}

#[derive(Debug, Subcommand)]
enum StoreCommand {
    /// Fetch or refresh the published Komi Store Android database from GitHub
    #[command(visible_alias = "fetch-db", aliases = ["database", "db"])]
    Sync {
        #[arg(long)]
        json: bool,
    },
    /// Show store provenance, download sources and the local snapshot, without a network request
    #[command(visible_alias = "info")]
    Source {
        #[arg(long)]
        json: bool,
    },
    /// Browse Android apps in a Komi Store category
    List {
        /// Live lists include trending, new-releases and most-popular. See store source for offline topics
        #[arg(long)]
        category: Option<String>,
        /// Read only the local database. Defaults to all repositories
        #[arg(long)]
        offline: bool,
        #[command(flatten)]
        page: Page,
    },
    /// Search Komi Store for public Android apps hosted on GitHub
    Search {
        #[arg(required=true,num_args=1..)]
        query: Vec<String>,
        /// Search the downloaded lists and topics locally. No search terms leave this device
        #[arg(long)]
        offline: bool,
        #[command(flatten)]
        page: Page,
    },
    /// List release tags and APK filenames on a page of GitHub releases
    Versions {
        repo: Repository,
        #[command(flatten)]
        page: Page,
    },
    /// Save a verified APK to a new file without launching it
    Fetch {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        output: PathBuf,
    },
    /// Install a verified app locally without launching it
    Install {
        #[command(flatten)]
        target: Target,
        #[arg(long)]
        json: bool,
    },
    /// Show locally installed store apps, tags and Android version codes
    Installed {
        #[arg(long)]
        json: bool,
    },
    /// Check GitHub for newer release candidates without downloading APKs
    Updates {
        repo: Option<Repository>,
        #[arg(long)]
        json: bool,
    },
    /// Apply verified updates without launching apps. Only upgrades with the same package and signer are accepted
    Update {
        #[arg(required_unless_present = "all")]
        repo: Option<Repository>,
        /// Apply to all installed store apps
        #[arg(long,conflicts_with_all=["repo","version","asset","sha256"])]
        all: bool,
        /// Only check GitHub release metadata
        #[arg(long, conflicts_with = "sha256")]
        check: bool,
        #[command(flatten)]
        release: ReleaseArgs,
        #[arg(long)]
        json: bool,
    },
    /// Run the installed app in the sandbox, installing it on first use
    Run {
        #[command(flatten)]
        target: Target,
        /// Only use a locally installed APK. Add --no-network to also deny app networking
        #[arg(long)]
        offline: bool,
        #[command(flatten)]
        options: run::RunOptions,
    },
    /// Show Komi Store credits and the upstream Apache 2.0 license
    License,
}

#[derive(Debug, Args)]
struct Page {
    #[arg(long,default_value_t=1,value_parser=clap::value_parser!(u32).range(1..))]
    page: u32,
    #[arg(long,default_value_t=20,value_parser=clap::value_parser!(u32).range(1..=100))]
    limit: u32,
    /// Print structured results
    #[arg(long)]
    json: bool,
}

#[derive(Debug, Args)]
struct Target {
    repo: Repository,
    #[command(flatten)]
    release: ReleaseArgs,
}

#[derive(Debug, Args, Default)]
struct ReleaseArgs {
    /// Exact tag, including any leading v. New installs default to the latest stable APK among 30 releases
    #[arg(long, visible_alias = "tag", value_name = "TAG")]
    version: Option<String>,
    /// Exact APK filename from store versions
    #[arg(long, value_name = "FILENAME")]
    asset: Option<String>,
    /// Require this SHA-256 digest in addition to signature verification
    #[arg(long, value_name = "HEX")]
    sha256: Option<Sha256>,
}

fn host_abi() -> CliResult<Abi> {
    Abi::from_host_machine(&current_machine())
        .ok_or_else(|| CliError::Message("Unsupported host architecture".into()))
}

fn path(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

pub(super) fn data_dir() -> CliResult<PathBuf> {
    path("SHIRAZ_DATA_ROOT")
        .or_else(|| {
            path("XDG_DATA_HOME")
                .or_else(|| path("HOME").map(|p| p.join(".local/share")))
                .map(|p| p.join("shiraz"))
        })
        .map(|p| p.join("store"))
        .ok_or_else(|| {
            CliError::Message(
                "Set HOME, XDG_DATA_HOME or SHIRAZ_DATA_ROOT to an absolute directory".into(),
            )
        })
}

fn cache_dir() -> CliResult<PathBuf> {
    path("XDG_CACHE_HOME")
        .or_else(|| path("HOME").map(|p| p.join(".cache")))
        .map(|p| p.join("shiraz/store"))
        .ok_or_else(|| {
            CliError::Message("Set HOME or XDG_CACHE_HOME to an absolute directory".into())
        })
}

fn database_path() -> CliResult<PathBuf> {
    Ok(cache_dir()?.join("android-v1.json"))
}

fn offline_database() -> CliResult<Database> {
    Database::load(&database_path()?)?.ok_or_else(|| {
        CliError::Message("No Komi Store snapshot. Run shiraz store sync first.".into())
    })
}

fn print_source(database: Option<&Database>, json: bool) -> CliResult<()> {
    let path = database_path().ok();
    let snapshot = database.map(Database::snapshot);
    if json {
        return print_pretty_sorted_json(json!({
            "source": SOURCE, "database_path": path, "snapshot": snapshot,
        }));
    }
    println!("{} · {}", SOURCE.name, SOURCE.project);
    println!("Discovery · {}", SOURCE.discovery);
    println!("Database · {}", SOURCE.database);
    println!("APKs · {}", SOURCE.releases);
    println!("License · {}", SOURCE.project_license);
    println!("{}", SOURCE.coverage);
    if let Some(snapshot) = snapshot {
        println!(
            "{} Android repositories · {} lists · tree {}",
            snapshot.repositories,
            snapshot.lists.len(),
            snapshot.revision
        );
        for (name, count) in snapshot.lists {
            println!("  {name}  {count}");
        }
        if let Some(path) = path {
            println!("{}", path.display());
        }
    } else {
        println!("No local snapshot. Run shiraz store sync to enable offline browsing.");
    }
    Ok(())
}

fn list(client: &Client, category: Option<&str>, offline: bool, page: &Page) -> CliResult<Catalog> {
    let slug = category.unwrap_or(if offline { "all" } else { "trending" });
    let known = match slug {
        "trending" => Some(Category::Trending),
        "new" | "new-releases" => Some(Category::NewReleases),
        "popular" | "most-popular" => Some(Category::MostPopular),
        _ => None,
    };
    if offline {
        return Ok(offline_database()?.list(
            known.map(Category::slug).unwrap_or(slug),
            page.page,
            page.limit,
        )?);
    }
    let category = known.ok_or_else(|| {
        CliError::Message(
            "Use trending, new-releases or most-popular, or add --offline for downloaded topics."
                .into(),
        )
    })?;
    Ok(client.list(category, page.page, page.limit)?)
}

fn print_catalog(catalog: Catalog, page: &Page) -> CliResult<()> {
    if page.json {
        return print_pretty_sorted_json(
            json!({"source":catalog.source,"provenance":SOURCE,"page":page.page,"limit":page.limit,"total":catalog.total,"apps":catalog.apps}),
        );
    }
    println!(
        "{} · Android · {} results · page {}",
        catalog.source, catalog.total, page.page
    );
    if catalog.apps.is_empty() {
        println!("No Android repositories on this page.");
        return Ok(());
    }
    for app in catalog.apps {
        println!(
            "{}  {}  {}  ({} stars)",
            app.repo,
            app.version.as_deref().unwrap_or("—"),
            app.license.as_deref().unwrap_or("license unknown"),
            app.stars
        );
        if !app.description.is_empty() {
            let text: String = app.description.chars().take(105).collect();
            println!(
                "  {}{}",
                text.trim(),
                if app.description.len() > text.len() {
                    "…"
                } else {
                    ""
                }
            );
        }
    }
    println!("Use shiraz store versions OWNER/REPO to choose a release.");
    Ok(())
}

pub fn cmd_store(args: StoreArgs) -> CliResult<i32> {
    let client = Client::default();
    match args.command {
        StoreCommand::Sync { json } => {
            let db = client.sync(&database_path()?)?;
            print_source(Some(&db), json)?;
        }
        StoreCommand::Source { json } => {
            let db = database_path()
                .ok()
                .map(|p| Database::load(&p))
                .transpose()?
                .flatten();
            print_source(db.as_ref(), json)?;
        }
        StoreCommand::List {
            category,
            offline,
            page,
        } => {
            print_catalog(list(&client, category.as_deref(), offline, &page)?, &page)?;
        }
        StoreCommand::Search {
            query,
            offline,
            page,
        } => {
            let query = query.join(" ");
            let catalog = if offline {
                offline_database()?.search(&query, page.page, page.limit)?
            } else {
                client.search(&query, page.page, page.limit)?
            };
            print_catalog(catalog, &page)?;
        }
        StoreCommand::Versions { repo, page } => {
            let abi = host_abi()?;
            let versions = client.versions(&repo, page.page, page.limit)?;
            if page.json {
                print_pretty_sorted_json(
                    json!({"source":"GitHub", "repo":repo, "abi":abi, "page":page.page, "limit":page.limit,"versions":versions}),
                )?;
            } else {
                println!(
                    "{repo} · GitHub releases · page {} · * preferred for {abi}",
                    page.page
                );
                if versions.is_empty() {
                    println!("No release APKs on this page. Try another --page.");
                }
                for version in versions {
                    let date = version
                        .published_at
                        .as_deref()
                        .and_then(|s| s.split_once('T'))
                        .map(|pair| pair.0)
                        .unwrap_or_default();
                    println!(
                        "{}  {}{}",
                        version.tag,
                        date,
                        if version.prerelease {
                            "  prerelease"
                        } else {
                            ""
                        }
                    );
                    let best = version.preferred(abi);
                    for asset in &version.assets {
                        let star = if best.is_some_and(|a| a.name == asset.name) {
                            "*"
                        } else {
                            " "
                        };
                        println!(
                            "  {star} {}  {:.1} MiB{}",
                            asset.name,
                            asset.size as f64 / 1048576.0,
                            if asset.digest.is_none() {
                                "  no GitHub digest"
                            } else {
                                ""
                            }
                        );
                    }
                }
                println!("Use shiraz store run {repo} --version TAG [--asset FILENAME]");
            }
        }
        StoreCommand::Fetch { target, output } => {
            let selected = resolve(&client, &target.repo, &target.release)?;
            let apk = client.download(
                &selected,
                std::path::Path::new("."),
                Some(&output),
                target.release.sha256.as_ref(),
            )?;
            report_verified(&apk);
            println!("{}", apk.path.display());
        }
        StoreCommand::Install { target, json } => installed::install(&client, target, json)?,
        StoreCommand::Installed { json } => installed::list(json)?,
        StoreCommand::Updates { repo, json } => {
            return installed::update(&client, repo, ReleaseArgs::default(), true, json);
        }
        StoreCommand::Update {
            repo,
            release,
            check,
            json,
            ..
        } => {
            return installed::update(&client, repo, release, check, json);
        }
        StoreCommand::Run {
            target,
            offline,
            options,
        } => {
            return installed::launch(&client, target, offline, options);
        }
        StoreCommand::License => {
            print!(
                "{}\n{}",
                include_str!("../../../../../LICENSES/KOMI-STORE-NOTICE.txt"),
                include_str!("../../../../../LICENSES/Apache-2.0.txt")
            );
        }
    }
    Ok(0)
}

fn resolve(client: &Client, repo: &Repository, target: &ReleaseArgs) -> CliResult<Selection> {
    let selected = client.resolve(
        repo,
        host_abi()?,
        target.version.as_deref(),
        target.asset.as_deref(),
    )?;
    eprintln!(
        "GitHub · {repo} {} · {} ({:.1} MiB)",
        selected.tag,
        selected.asset.name,
        selected.asset.size as f64 / 1048576.0
    );
    if selected.asset.digest.is_none() && target.sha256.is_none() {
        eprintln!("No published GitHub digest. Checking the APK signature only.");
    }
    Ok(selected)
}

fn report_verified(apk: &shiraz_store::Download) {
    let status = if apk.cached {
        "Verified cached APK"
    } else {
        "Verified APK"
    };
    eprintln!("{status} · SHA-256 {}", apk.verified.apk_sha256);
    for issuer in &apk.verified.verified_signers_sha256 {
        eprintln!("Signer SHA-256 {issuer}");
    }
}
