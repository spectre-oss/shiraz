// SPDX-License-Identifier: GPL-3.0-only
//! CLI subcommand definitions, root/version discovery, and error handling.

pub mod app;
pub mod daemon;
pub mod desktop;
pub mod fdroid;
pub mod inspect;
pub mod jobs;
pub mod package;
pub mod pkg;
pub mod play_services;
pub mod resources;
pub mod run;
pub mod sdk_resources;
pub mod store;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use serde_json::Value;
use shiraz_platform::abi::{HostOs, host_out_dir};
use thiserror::Error;

use crate::multicall::sort_json_keys;

#[derive(Debug, Error)]
pub enum CliError {
    #[error("{0}")]
    Message(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Types(#[from] shiraz_types::Error),
    #[error(transparent)]
    Wire(#[from] shiraz_wire::WireError),
    #[error(transparent)]
    Apk(#[from] shiraz_apk::ApkError),
    #[error(transparent)]
    Store(#[from] shiraz_store::StoreError),
    #[error(transparent)]
    Platform(#[from] shiraz_platform::PlatformError),
    #[error(transparent)]
    Desktop(#[from] shiraz_desktop::DesktopError),
    #[error(transparent)]
    Registry(#[from] shiraz_registry::RegistryError),
    #[error(transparent)]
    Aot(#[from] shiraz_aot::AotError),
    #[error(transparent)]
    Art(#[from] shiraz_art::ArtError),
    #[error(transparent)]
    Broker(#[from] shiraz_broker::BrokerError),
    #[error(transparent)]
    Session(#[from] shiraz_session::SessionError),
    #[error(transparent)]
    Pkg(#[from] shiraz_pkg::PkgError),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    Zip(#[from] zip::result::ZipError),
}

pub type CliResult<T> = std::result::Result<T, CliError>;

pub(crate) const BUILD_VERSION: &str = include_str!("../../../../../VERSION");

pub fn resolve_shiraz_paths() -> (PathBuf, PathBuf) {
    let cwd = std::env::current_dir().ok();
    let exe = std::env::current_exe().ok();
    let env = current_env_map();
    resolve_shiraz_paths_with(cwd.as_deref(), exe.as_deref(), &env)
}

pub fn resolve_shiraz_paths_with(
    cwd: Option<&Path>,
    exe: Option<&Path>,
    env: &BTreeMap<String, String>,
) -> (PathBuf, PathBuf) {
    let is_root_dir = |cand: &Path| {
        cand.join("VERSION").is_file()
            && (cand.join("build").is_dir() || cand.join("context/art_standalone").is_dir())
    };

    let root = env
        .get("SHIRAZ_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.join("VERSION").is_file())
        .or_else(|| {
            cwd.and_then(|dir| {
                dir.ancestors()
                    .find(|p| is_root_dir(p))
                    .map(Path::to_path_buf)
            })
        })
        .or_else(|| {
            exe.and_then(|p| {
                std::fs::canonicalize(p)
                    .ok()
                    .or_else(|| Some(p.to_path_buf()))
            })
            .and_then(|canon| {
                canon
                    .ancestors()
                    .find(|p| is_root_dir(p))
                    .map(Path::to_path_buf)
            })
        })
        .or_else(|| {
            env.get("HOME")
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
                .map(|home| home.join("shiraz"))
                .filter(|cand| is_root_dir(cand))
        })
        .unwrap_or_else(|| {
            cwd.map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."))
        });

    let os = HostOs::current().unwrap_or(HostOs::Linux);
    let host = host_out_dir(Some(&root.join("context/art_standalone")), os);
    (root, host)
}

pub fn read_shiraz_version(root: &Path) -> String {
    std::fs::read_to_string(root.join("VERSION"))
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| BUILD_VERSION.trim().to_owned())
}

pub fn current_env_map() -> BTreeMap<String, String> {
    shiraz_platform::paths::current_env()
}

pub fn print_pretty_sorted_json(val: Value) -> CliResult<()> {
    let sorted = sort_json_keys(val);
    println!("{}", serde_json::to_string_pretty(&sorted)?);
    Ok(())
}

#[derive(Debug, Parser)]
#[command(
    name = "shiraz",
    about = "Shiraz APK-to-Linux toolchain (experimental)",
    disable_version_flag = true
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    Inspect(inspect::InspectArgs),
    Plan(inspect::PlanArgs),
    Run(run::RunArgs),
    #[command(
        name = "sdk-resources",
        about = "Install local Android platform resources for an SDK profile"
    )]
    SdkResources(sdk_resources::SdkResources),
    Icon(inspect::IconArgs),
    Label(inspect::LabelArgs),
    Metadata(inspect::MetadataArgs),
    Signer(package::ApkArg),
    #[command(name = "verify-signature")]
    VerifySignature(package::ApkArg),
    #[command(name = "register-package")]
    RegisterPackage(package::RegisterPackageArgs),
    #[command(
        name = "run-session",
        about = "Launch registered app packages with one shared service broker"
    )]
    RunSession(run::RunSessionArgs),
    #[command(
        name = "serve-jobs",
        about = "Foreground background-job host for an external service supervisor"
    )]
    ServeJobs(jobs::ServeJobsArgs),
    #[command(
        name = "supervise-jobs",
        about = "Restart the foreground job host after failure"
    )]
    SuperviseJobs(jobs::SuperviseJobsArgs),
    #[command(
        name = "job-service-unit",
        about = "Print a Linux systemd user unit without installing it"
    )]
    JobServiceUnit(jobs::JobServiceUnitArgs),
    #[command(
        name = "serve-session",
        about = "Private launcher-owned shared host over stdin/stdout"
    )]
    ServeSession(run::ServeSessionArgs),
    #[command(name = "app-worker", hide = true)]
    AppWorker(run::AppWorkerArgs),
    #[command(name = "service-worker", hide = true)]
    ServiceWorker(run::AppWorkerArgs),
    #[command(name = "receiver-worker", hide = true)]
    ReceiverWorker(run::AppWorkerArgs),
    #[command(name = "job-worker", hide = true)]
    JobWorker(run::AppWorkerArgs),
    #[command(
        name = "fdroid",
        about = "F-Droid repository: signed index and verified APK downloads"
    )]
    Fdroid(fdroid::FdroidArgs),
    #[command(
        visible_alias = "komi",
        about = "Browse Komi Store and run signed Android APKs from GitHub Releases"
    )]
    Store(store::StoreArgs),
    #[command(
        visible_alias = "gms",
        about = "Inspect the opt-in Play services implementation and microG credits"
    )]
    PlayServices(play_services::PlayServicesArgs),
    #[command(
        name = "install-desktop",
        about = "Install a native OS desktop launcher for an APK"
    )]
    InstallDesktop(desktop::InstallDesktopArgs),
    #[command(
        name = "uninstall-desktop",
        about = "Remove a Shiraz-managed native desktop launcher by package name"
    )]
    UninstallDesktop(desktop::UninstallDesktopArgs),
    #[command(
        name = "daemon",
        about = "Run the persistent SpectreOS Shiraz warm runtime daemon"
    )]
    Daemon(daemon::DaemonArgs),
    #[command(name = "ctl", about = "Control a running Shiraz warm daemon")]
    Ctl(daemon::CtlArgs),
    #[command(
        name = "resources",
        about = "List active native system resource connections tracked by the daemon"
    )]
    Resources(resources::ResourcesArgs),
    #[command(
        name = "stop-resource",
        about = "Stop active native system resource connections on demand"
    )]
    StopResource(resources::StopResourceArgs),
    #[command(
        name = "install-app",
        about = "Enroll an APK, extract its Freedesktop icon, write .desktop entry, and AOT compile"
    )]
    InstallApp(app::InstallAppArgs),
    #[command(
        name = "uninstall-app",
        about = "Remove an installed Android app launcher, icon, and registry enrollment"
    )]
    UninstallApp(app::UninstallAppArgs),
    #[command(
        name = "launch-app",
        about = "Launch an installed Android app through the warm Shiraz daemon"
    )]
    LaunchApp(app::LaunchAppArgs),
    #[command(name = "list-apps", about = "List installed Shiraz Android apps")]
    ListApps(app::ListAppsArgs),
    #[command(
        name = "pkg",
        about = "Build AppImage (SHIRAZ01), Flatpak, and Debian (.deb) packages"
    )]
    Pkg(pkg::PkgArgs),
}

pub fn run_cli(effective_args: Vec<OsString>) -> ExitCode {
    let mut argv = Vec::with_capacity(1 + effective_args.len());
    argv.push(OsString::from("shiraz"));
    argv.extend(effective_args);

    let cli = match Cli::try_parse_from(argv) {
        Ok(c) => c,
        Err(err) => {
            let code = err.exit_code();
            let _ = err.print();
            return ExitCode::from(u8::try_from(code).unwrap_or(2));
        }
    };

    match dispatch_command(cli.command) {
        Ok(code) => ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(err) => {
            eprintln!("shiraz: {err}");
            ExitCode::from(1)
        }
    }
}

fn dispatch_command(cmd: Commands) -> CliResult<i32> {
    match cmd {
        Commands::Inspect(args) => inspect::cmd_inspect(args),
        Commands::Plan(args) => inspect::cmd_plan(args),
        Commands::Icon(args) => inspect::cmd_icon(args),
        Commands::Label(args) => inspect::cmd_label(args),
        Commands::Metadata(args) => inspect::cmd_metadata(args),
        Commands::Signer(args) => package::cmd_signer(args),
        Commands::VerifySignature(args) => package::cmd_verify_signature(args),
        Commands::RegisterPackage(args) => package::cmd_register_package(args),
        Commands::Run(args) => run::cmd_run(args),
        Commands::SdkResources(args) => sdk_resources::install(args),
        Commands::RunSession(args) => run::cmd_run_session(args),
        Commands::ServeSession(args) => run::cmd_serve_session(args),
        Commands::AppWorker(args) => run::cmd_app_worker(args),
        Commands::ServiceWorker(args) => run::cmd_service_worker(args),
        Commands::ReceiverWorker(args) => run::cmd_receiver_worker(args),
        Commands::JobWorker(args) => run::cmd_job_worker(args),
        Commands::ServeJobs(args) => jobs::cmd_serve_jobs(args),
        Commands::SuperviseJobs(args) => jobs::cmd_supervise_jobs(args),
        Commands::JobServiceUnit(args) => jobs::cmd_job_service_unit(args),
        Commands::Fdroid(args) => fdroid::cmd_fdroid(args),
        Commands::Store(args) => store::cmd_store(args),
        Commands::PlayServices(args) => play_services::cmd_play_services(args),
        Commands::InstallDesktop(args) => desktop::cmd_install_desktop(args),
        Commands::UninstallDesktop(args) => desktop::cmd_uninstall_desktop(args),
        Commands::Daemon(args) => daemon::cmd_daemon(args),
        Commands::Ctl(args) => daemon::cmd_ctl(args),
        Commands::Resources(args) => resources::cmd_resources(args),
        Commands::StopResource(args) => resources::cmd_stop_resource(args),
        Commands::InstallApp(args) => app::cmd_install_app(args),
        Commands::UninstallApp(args) => app::cmd_uninstall_app(args),
        Commands::LaunchApp(args) => app::cmd_launch_app(args),
        Commands::ListApps(args) => app::cmd_list_apps(args),
        Commands::Pkg(args) => pkg::cmd_pkg(args),
    }
}

/// The package profile controls SDK compatibility and versioned resources.
/// Managed execution still requires the installed ART framework to support the APK.
#[derive(Debug, clap::Args)]
pub struct SdkOptions {
    #[arg(
        long,
        value_name = "LEVEL",
        help = "Select the Android API level for package checks, resources, ART and native properties (27–33, default 32)"
    )]
    pub use_sdk: Option<shiraz_types::android::SdkLevel>,
}
