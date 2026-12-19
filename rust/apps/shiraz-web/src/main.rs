// SPDX-License-Identifier: GPL-3.0-only
//! Native Rust WebRTC browser streaming host replacing `go-server/`.

mod control;
mod server;
mod session;
mod webrtc;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

use clap::Parser;
use tokio::net::TcpListener;

use crate::session::{
    AppState, copy_bounded_apk, create_run_temp_dir, valid_apk, validate_attach_dir,
};

#[derive(Debug, Parser)]
#[command(
    name = "shiraz-web",
    about = "Native WebRTC browser streaming host for Shiraz"
)]
struct Cli {
    /// HTTP listen address (default: 127.0.0.1:8080).
    #[arg(long, default_value = "127.0.0.1:8080")]
    listen: SocketAddr,

    /// Shiraz repository root directory.
    #[arg(long, default_value = "..")]
    root: PathBuf,

    /// Optional APK to launch immediately on startup.
    #[arg(long)]
    apk: Option<PathBuf>,

    /// Observe an externally managed session directory (disables uploads).
    #[arg(long = "attach-session")]
    attach_session: Option<PathBuf>,

    /// Optional Bearer token for POST /upload and POST /apps/{id}/run (or SHIRAZ_WEB_TOKEN env).
    #[arg(long)]
    token: Option<String>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    let root = if cli.root.is_absolute() {
        cli.root
    } else {
        std::env::current_dir()?.join(cli.root)
    };
    let root = std::fs::canonicalize(&root)?;
    std::fs::create_dir_all(root.join("build"))?;

    let attach = match cli.attach_session {
        Some(dir) => Some(validate_attach_dir(&dir)?),
        None => None,
    };

    let token = cli
        .token
        .or_else(|| std::env::var("SHIRAZ_WEB_TOKEN").ok())
        .filter(|t| !t.is_empty());

    let ice_ip = match cli.listen.ip() {
        ip if ip.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        ip => ip,
    };

    let state = AppState::new(root.clone(), attach, token, ice_ip);
    state.start_attach_monitor();

    if let Some(apk_path) = cli.apk {
        if state.is_attached() {
            return Err("cannot pass --apk together with --attach-session".into());
        }
        valid_apk(&apk_path)?;
        let reservation = state.reserve_run()?;
        let dir = create_run_temp_dir(&root, "web-cli-apk-")?;
        let dest = dir.join("app.apk");
        let source = std::fs::File::open(&apk_path)?;
        let (_, digest) = copy_bounded_apk(source, &dest)?;
        let name = apk_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("app.apk")
            .to_string();
        state.accept_run(reservation, dir, dest, name, digest)?;
    }

    let listener = TcpListener::bind(cli.listen).await?;
    eprintln!(
        "Shiraz web server listening at http://{}",
        listener.local_addr()?
    );

    let shutdown_state = std::sync::Arc::clone(&state);
    tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        shutdown_state.shutdown(Duration::from_secs(5)).await;
    });

    server::serve(listener, state).await?;
    Ok(())
}
