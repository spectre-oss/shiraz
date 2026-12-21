// SPDX-License-Identifier: GPL-3.0-only
//! Browse public Android releases and pass only verified downloads to the normal launcher.

use clap::{Args, Subcommand, ValueEnum};
use serde_json::json;
use shiraz_platform::abi::{Abi, current_machine};
use shiraz_store::{Catalog, Category, Client, Repository};
use shiraz_types::Sha256;
use std::path::PathBuf;

use super::{CliError, CliResult, print_pretty_sorted_json, run};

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
    /// Browse Android apps in a Komi Store category
    List {
        #[arg(long, value_enum, default_value = "trending")]
        category: Feed,
        #[command(flatten)]
        page: Page,
    },
    /// Search Komi Store for public Android apps hosted on GitHub
    Search {
        #[arg(required=true,num_args=1..)]
        query: Vec<String>,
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
    /// Download, verify and run an APK in the normal Shiraz sandbox
    Run {
        #[command(flatten)]
        target: Target,
        #[command(flatten)]
        options: run::RunOptions,
    },
    /// Show Komi Store credits and the upstream Apache 2.0 license
    License,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum Feed {
    Trending,
    #[value(alias = "new")]
    NewReleases,
    #[value(alias = "popular")]
    MostPopular,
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
    /// Exact tag, including any leading v. Defaults to the latest stable APK among 30 releases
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

fn cache_dir() -> CliResult<PathBuf> {
    let path = |key| {
        std::env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    path("XDG_CACHE_HOME")
        .or_else(|| path("HOME").map(|p| p.join(".cache")))
        .map(|p| p.join("shiraz/store/apks"))
        .ok_or_else(|| {
            CliError::Message("Set HOME or XDG_CACHE_HOME to an absolute directory".into())
        })
}

fn print_catalog(catalog: Catalog, page: &Page) -> CliResult<()> {
    if page.json {
        return print_pretty_sorted_json(
            json!({"source":catalog.source,"page":page.page,"limit":page.limit,"total":catalog.total,"apps":catalog.apps}),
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
        StoreCommand::List { category, page } => {
            let category = match category {
                Feed::Trending => Category::Trending,
                Feed::NewReleases => Category::NewReleases,
                Feed::MostPopular => Category::MostPopular,
            };
            print_catalog(client.list(category, page.page, page.limit)?, &page)?;
        }
        StoreCommand::Search { query, page } => {
            print_catalog(
                client.search(&query.join(" "), page.page, page.limit)?,
                &page,
            )?;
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
            return acquire(&client, target, Some(output), None);
        }
        StoreCommand::Run { target, options } => {
            return acquire(&client, target, None, Some(options));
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

fn acquire(
    client: &Client,
    target: Target,
    output: Option<PathBuf>,
    options: Option<run::RunOptions>,
) -> CliResult<i32> {
    let repo = &target.repo;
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
    let cache = if output.is_some() {
        PathBuf::new()
    } else {
        cache_dir()?
    };
    let apk = client.download(&selected, &cache, output.as_deref(), target.sha256.as_ref())?;
    let status = if apk.cached {
        "Verified cached APK"
    } else {
        "Verified APK"
    };
    eprintln!("{status} · SHA-256 {}", apk.verified.apk_sha256);
    for issuer in &apk.verified.verified_signers_sha256 {
        eprintln!("Signer SHA-256 {issuer}");
    }
    if let Some(options) = options {
        run::run_store(options, repo, &apk)
    } else {
        println!("{}", apk.path.display());
        Ok(0)
    }
}
