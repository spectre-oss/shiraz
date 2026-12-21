// SPDX-License-Identifier: GPL-3.0-only
//! Explicit installation, update and offline launch. Discovery never runs an app.
use serde::Serialize;
use serde_json::json;
use shiraz_store::{Admission, Client, InstallMode, Library, Receipt, Repository, SOURCE};

use super::{
    CliError, CliResult, ReleaseArgs, Target, data_dir, host_abi, print_pretty_sorted_json,
    report_verified, resolve, run,
};

fn selected_local(receipt: &Receipt, release: &ReleaseArgs) -> bool {
    release
        .version
        .as_ref()
        .is_none_or(|tag| *tag == receipt.tag)
        && release
            .asset
            .as_ref()
            .is_none_or(|name| *name == receipt.asset)
        && release
            .sha256
            .as_ref()
            .is_none_or(|sha| sha == &receipt.sha256)
}

pub(super) fn launch(
    client: &Client,
    target: Target,
    offline: bool,
    options: run::RunOptions,
) -> CliResult<i32> {
    let library = Library::new(data_dir()?);
    let Target { repo, release } = target;
    let current = library.find(&repo)?;
    let installation = if current
        .as_ref()
        .is_some_and(|r| selected_local(r, &release))
    {
        let local = library.open(&repo)?;
        if !selected_local(&local.receipt, &release) {
            return Err(CliError::Message(
                "The selected installation changed during launch.".into(),
            ));
        }
        local
    } else {
        if offline {
            return Err(CliError::Message(format!(
                "No installed copy of {repo} matches this request. Use store installed or store install."
            )));
        }
        if current.is_some() && release.version.is_none() && release.asset.is_none() {
            return Err(CliError::Message("Installed APK differs from the requested SHA-256. Use store update with an explicit release.".into()));
        }
        let selected = resolve(client, &repo, &release)?;
        library.install(
            client,
            &selected,
            InstallMode::RunVersion,
            release.sha256.as_ref(),
        )?
    };
    let record = &installation.receipt;
    eprintln!(
        "{} {} · {} · Android version code {}",
        record.repo, record.tag, record.package, record.version_code
    );
    if installation.status == Admission::Historical {
        eprintln!(
            "Opening a historical build in separate storage. Your installed version is unchanged."
        );
    }
    report_verified(&installation.apk);
    run::run_store(options, &installation)
}

fn print_app(app: &Receipt) {
    println!(
        "{}  {}  {}  (version code {})",
        app.repo, app.tag, app.package, app.version_code
    );
    println!("  {} · SHA-256 {}", app.asset, app.sha256);
}

pub(super) fn list(json: bool) -> CliResult<()> {
    let installed = Library::new(data_dir()?).installed()?;
    if json {
        return print_pretty_sorted_json(json!({"source": SOURCE,"apps":installed}));
    }
    println!(
        "Komi Store · GitHub Releases · {} installed",
        installed.len()
    );
    for app in &installed {
        print_app(app);
    }
    Ok(())
}

pub(super) fn install(client: &Client, target: Target, json: bool) -> CliResult<()> {
    let selected = resolve(client, &target.repo, &target.release)?;
    let installation = Library::new(data_dir()?).install(
        client,
        &selected,
        InstallMode::Install,
        target.release.sha256.as_ref(),
    )?;
    report_verified(&installation.apk);
    if json {
        return print_pretty_sorted_json(
            json!({"source":SOURCE,"status":installation.status,"app":installation.receipt}),
        );
    }
    println!("{:?} · GitHub Releases", installation.status);
    print_app(&installation.receipt);
    Ok(())
}

#[derive(Serialize)]
struct ResultRow {
    repo: Repository,
    current: String,
    current_code: u64,
    status: &'static str,
    target: Option<String>,
    asset: Option<String>,
    target_code: Option<u64>,
    sha256: Option<shiraz_types::Sha256>,
    error: Option<String>,
}

impl ResultRow {
    fn new(app: &Receipt) -> Self {
        Self {
            repo: app.repo.clone(),
            current: app.tag.clone(),
            current_code: app.version_code,
            status: "current",
            target: None,
            asset: None,
            target_code: None,
            sha256: None,
            error: None,
        }
    }

    fn perform(
        &mut self,
        client: &Client,
        library: &Library,
        app: &Receipt,
        release: &ReleaseArgs,
        check: bool,
    ) -> CliResult<()> {
        let candidate = client.resolve(
            &app.repo,
            host_abi()?,
            release.version.as_deref(),
            release.asset.as_deref(),
        )?;
        self.target = Some(candidate.tag.clone());
        self.asset = Some(candidate.asset.name.clone());
        let same = app.matches(&candidate)?;
        if check {
            if !same {
                self.status = "candidate";
            }
            return Ok(());
        }
        let pin = release
            .sha256
            .as_ref()
            .or_else(|| same.then_some(&app.sha256));
        let result = library.install(client, &candidate, InstallMode::Update, pin)?;
        self.target_code = Some(result.receipt.version_code);
        self.sha256 = Some(result.receipt.sha256.clone());
        if result.status == Admission::Updated {
            self.status = "updated";
        }
        Ok(())
    }

    fn print(&self) {
        if let Some(error) = &self.error {
            eprintln!("{} · {error}", self.repo);
            return;
        }
        println!(
            "{}  {} → {}  ({})",
            self.repo,
            self.current,
            self.target.as_deref().unwrap_or("—"),
            self.status
        );
        if let Some(sha) = &self.sha256 {
            println!("  SHA-256 {sha}");
        }
    }
}

pub(super) fn update(
    client: &Client,
    repo: Option<Repository>,
    release: ReleaseArgs,
    check: bool,
    json: bool,
) -> CliResult<i32> {
    let library = Library::new(data_dir()?);
    let apps = if let Some(repo) = repo {
        vec![library.find(&repo)?.ok_or_else(|| {
            CliError::Message(format!("{repo} is not installed. Use store install first."))
        })?]
    } else {
        library.installed()?
    };
    let mut results = Vec::new();
    let mut failed = false;
    let mut stopped = false;
    if !json {
        println!("Komi Store · GitHub Releases · {} installed", apps.len());
    }
    for app in &apps {
        let mut row = ResultRow::new(app);
        if stopped {
            row.status = "skipped";
            row.error = Some("Check stopped after a connection or rate limit error.".into());
        } else if let Err(error) = row.perform(client, &library, app, &release, check) {
            stopped = matches!(
                error,
                CliError::Store(
                    shiraz_store::StoreError::Network(_)
                        | shiraz_store::StoreError::Http {
                            code: 403 | 429,
                            ..
                        }
                )
            );
            failed = true;
            row.status = "error";
            row.error = Some(error.to_string());
        }
        if !json {
            row.print();
        }
        results.push(row);
    }
    if json {
        print_pretty_sorted_json(json!({"source": SOURCE,"check_only":check,"apps":results}))?;
    } else if check && results.iter().any(|r| r.status == "candidate") {
        println!(
            "Run shiraz store update OWNER/REPO to verify the signer, package and version code before applying a candidate."
        );
    }
    Ok(i32::from(failed))
}
