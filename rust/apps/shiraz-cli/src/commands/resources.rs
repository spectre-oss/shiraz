// SPDX-License-Identifier: GPL-3.0-only
//! Active system resource inspection (`resources`) and stop control (`stop-resource`).

use std::time::Duration;

use clap::{Args, ValueEnum};
use serde_json::{Map, Value};
use shiraz_wire::daemon_ipc::ResourceKind;

use crate::commands::daemon::ctl_request;
use crate::commands::{CliError, CliResult, print_pretty_sorted_json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ResourceKindArg {
    Microphone,
    Camera,
    #[value(name = "audio-output", alias = "audio_output")]
    AudioOutput,
    Location,
    Sensor,
    Notification,
    #[value(name = "wake-lock", alias = "wake_lock")]
    WakeLock,
    Clipboard,
    #[value(name = "video-codec", alias = "video_codec")]
    VideoCodec,
    Speech,
}

impl From<ResourceKindArg> for ResourceKind {
    fn from(value: ResourceKindArg) -> Self {
        match value {
            ResourceKindArg::Microphone => Self::Microphone,
            ResourceKindArg::Camera => Self::Camera,
            ResourceKindArg::AudioOutput => Self::AudioOutput,
            ResourceKindArg::Location => Self::Location,
            ResourceKindArg::Sensor => Self::Sensor,
            ResourceKindArg::Notification => Self::Notification,
            ResourceKindArg::WakeLock => Self::WakeLock,
            ResourceKindArg::Clipboard => Self::Clipboard,
            ResourceKindArg::VideoCodec => Self::VideoCodec,
            ResourceKindArg::Speech => Self::Speech,
        }
    }
}

#[derive(Debug, Args)]
pub struct ResourcesArgs {
    #[arg(long, help = "Filter active resource connections by Android package")]
    pub package: Option<String>,
    #[arg(long, value_enum, help = "Filter active resource connections by kind")]
    pub kind: Option<ResourceKindArg>,
}

#[derive(Debug, Args)]
pub struct StopResourceArgs {
    #[arg(long, help = "Stop a specific resource connection ID")]
    pub id: Option<String>,
    #[arg(long, help = "Stop active resource connections owned by package")]
    pub package: Option<String>,
    #[arg(
        long,
        value_enum,
        help = "Stop active resource connections of this kind"
    )]
    pub kind: Option<ResourceKindArg>,
    #[arg(long, help = "Stop all active resource connections")]
    pub all: bool,
}

pub fn cmd_resources(args: ResourcesArgs) -> CliResult<i32> {
    let mut obj = Map::new();
    obj.insert("cmd".into(), Value::String("list_resources".into()));
    if let Some(pkg) = args
        .package
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        obj.insert("package".into(), Value::String(pkg.to_owned()));
    }
    if let Some(kind) = args.kind {
        let rk: ResourceKind = kind.into();
        obj.insert("kind".into(), Value::String(rk.as_str().to_owned()));
    }

    let resp = ctl_request(&Value::Object(obj), Duration::from_secs(15))?;
    print_pretty_sorted_json(resp.clone())?;
    let ok = resp.get("ok").and_then(Value::as_bool).unwrap_or(false);
    Ok(if ok { 0 } else { 1 })
}

pub fn cmd_stop_resource(args: StopResourceArgs) -> CliResult<i32> {
    let id = args
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let package = args
        .package
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let kind = args.kind.map(ResourceKind::from);

    if !args.all && id.is_none() && package.is_none() && kind.is_none() {
        return Err(CliError::Message(
            "stop-resource requires --id, --package, --kind, or --all".to_owned(),
        ));
    }

    let mut obj = Map::new();
    obj.insert("cmd".into(), Value::String("stop_resource".into()));
    if let Some(cid) = id {
        obj.insert("connection_id".into(), Value::String(cid));
    }
    if let Some(pkg) = package {
        obj.insert("package".into(), Value::String(pkg));
    }
    if let Some(k) = kind {
        obj.insert("kind".into(), Value::String(k.as_str().to_owned()));
    }

    let resp = ctl_request(&Value::Object(obj), Duration::from_secs(15))?;
    print_pretty_sorted_json(resp.clone())?;
    let ok = resp.get("ok").and_then(Value::as_bool).unwrap_or(false);
    Ok(if ok { 0 } else { 1 })
}
