// SPDX-License-Identifier: GPL-3.0-only
//! Sans-IO WebRTC peer session via `str0m` over Tokio UDP sockets, with `"control"`
//! data channel forwarding and an `ffmpeg` VP8 IVF video streaming pipeline.

use std::io::Read;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use str0m::change::SdpOffer;
use str0m::channel::ChannelId;
use str0m::format::Codec;
use str0m::media::{MediaKind, MediaTime, Mid, Pt};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UdpSocket;
use tokio::process::Command;
use tokio::sync::{broadcast, mpsc};

use crate::control::ControlCommand;
use crate::session::{AppState, ServerEvent};

/// Encoded stream dimensions and frame rate (matching `go-server/webrtc.go`).
pub const VIDEO_WIDTH: usize = 360;
pub const VIDEO_HEIGHT: usize = 640;
pub const VIDEO_RATE: u64 = 10;
const VIDEO_FRAME_BYTES: usize = VIDEO_WIDTH * VIDEO_HEIGHT * 3;
const MAX_CONTROL_MESSAGE_BYTES: usize = 1024;
const UNCONNECTED_PEER_TIMEOUT: Duration = Duration::from_secs(45);
const RTP_CLOCK_90KHZ: u32 = 90_000;

/// Errors returned while negotiating a WebRTC offer.
#[derive(Debug, Error)]
pub enum WebRtcError {
    #[error("invalid WebRTC offer: {0}")]
    InvalidOffer(String),
    #[error("WebRTC setup failed: {0}")]
    Internal(String),
}

/// Accept a JSON-encoded WebRTC SDP offer, spawn the peer session loop, and return the JSON answer.
pub async fn handle_offer(state: Arc<AppState>, offer_json: &[u8]) -> Result<Vec<u8>, WebRtcError> {
    let offer: SdpOffer =
        serde_json::from_slice(offer_json).map_err(|e| WebRtcError::InvalidOffer(e.to_string()))?;

    let bind_addr = SocketAddr::new(state.ice_ip, 0);
    let socket = UdpSocket::bind(bind_addr)
        .await
        .map_err(|e| WebRtcError::Internal(e.to_string()))?;
    let local_addr = socket
        .local_addr()
        .map_err(|e| WebRtcError::Internal(e.to_string()))?;

    let mut rtc = Rtc::builder()
        .clear_codecs()
        .enable_vp8(true)
        .build(Instant::now());

    let candidate =
        Candidate::host(local_addr, "udp").map_err(|e| WebRtcError::Internal(e.to_string()))?;
    rtc.add_local_candidate(candidate);

    let answer = rtc
        .sdp_api()
        .accept_offer(offer)
        .map_err(|e| WebRtcError::InvalidOffer(e.to_string()))?;

    let answer_json =
        serde_json::to_vec(&answer).map_err(|e| WebRtcError::Internal(e.to_string()))?;

    tokio::spawn(async move {
        run_peer(state, rtc, socket, local_addr).await;
    });

    Ok(answer_json)
}

/// Drive a single `str0m::Rtc` peer session while upholding the mutate -> drain-to-Timeout invariant.
async fn run_peer(state: Arc<AppState>, mut rtc: Rtc, socket: UdpSocket, local_addr: SocketAddr) {
    let mut events_rx = state.subscribe_events();
    let mut shutdown_rx = state.shutdown_receiver();
    let (frame_tx, mut frame_rx) = mpsc::channel::<Vec<u8>>(4);

    let mut control_cid: Option<ChannelId> = None;
    let mut video_mid: Option<Mid> = None;
    let mut video_pt: Option<Pt> = None;
    let mut video_started = false;
    let mut connected = false;
    let mut frame_index: u64 = 0;
    let created_at = Instant::now();
    let mut video_task: Option<tokio::task::JoinHandle<()>> = None;

    let mut recv_buf = vec![0u8; 2048];
    let mut pending_control_messages: std::collections::VecDeque<String> =
        std::collections::VecDeque::new();

    while rtc.is_alive() {
        // 1. Drain all pending outputs until Output::Timeout (str0m single-mutation invariant).
        let mut next_timeout = None;
        loop {
            match rtc.poll_output() {
                Ok(Output::Timeout(t)) => {
                    next_timeout = Some(t);
                    break;
                }
                Ok(Output::Transmit(transmit)) => {
                    let _ = socket
                        .send_to(&transmit.contents, transmit.destination)
                        .await;
                }
                Ok(Output::Event(event)) => match event {
                    Event::Connected => {
                        connected = true;
                        if !video_started && video_mid.is_some() && video_pt.is_some() {
                            video_started = true;
                            let st = Arc::clone(&state);
                            let tx = frame_tx.clone();
                            video_task = Some(tokio::spawn(async move {
                                stream_video_ivf(st, tx).await;
                            }));
                        }
                    }
                    Event::IceConnectionStateChange(IceConnectionState::Disconnected) => {
                        rtc.disconnect();
                    }
                    Event::MediaAdded(added) => {
                        if added.kind == MediaKind::Video
                            && video_mid.is_none()
                            && let Some(writer) = rtc.writer(added.mid)
                            && let Some(pt) = writer
                                .payload_params()
                                .find(|p| p.spec().codec == Codec::Vp8)
                                .map(|p| p.pt())
                        {
                            video_mid = Some(added.mid);
                            video_pt = Some(pt);
                            if connected && !video_started {
                                video_started = true;
                                let st = Arc::clone(&state);
                                let tx = frame_tx.clone();
                                video_task = Some(tokio::spawn(async move {
                                    stream_video_ivf(st, tx).await;
                                }));
                            }
                        }
                    }
                    Event::ChannelOpen(cid, label) => {
                        if label != "control" {
                            rtc.direct_api().close_data_channel(cid);
                            continue;
                        }
                        control_cid = Some(cid);
                        let init = state.initial_channel_state();
                        if init.attached {
                            pending_control_messages
                                .push_back(ServerEvent::new("mode", "attached").to_json());
                        }
                        let status_msg = if init.running {
                            if !init.app_name.is_empty() {
                                pending_control_messages
                                    .push_back(ServerEvent::new("app", init.app_name).to_json());
                            }
                            "Running"
                        } else {
                            "Ready"
                        };
                        pending_control_messages
                            .push_back(ServerEvent::new("status", status_msg).to_json());
                    }
                    Event::ChannelData(data) => {
                        if Some(data.id) != control_cid
                            || data.data.len() > MAX_CONTROL_MESSAGE_BYTES
                        {
                            continue;
                        }
                        if let Ok(cmd) = serde_json::from_slice::<ControlCommand>(&data.data)
                            && let Err(err) = state.send_input(&cmd)
                            && !err.contains("no running app")
                        {
                            let _ = err;
                        }
                    }
                    Event::ChannelClose(cid) if Some(cid) == control_cid => {
                        control_cid = None;
                    }
                    _ => {}
                },
                Err(_) => {
                    rtc.disconnect();
                    break;
                }
            }
        }

        if !rtc.is_alive() {
            break;
        }

        // Flush any queued initial control channel events one mutation at a time in FIFO order.
        if let Some(msg) = pending_control_messages.pop_front() {
            if let Some(cid) = control_cid
                && let Some(mut ch) = rtc.channel(cid)
            {
                let _ = ch.write(false, msg.as_bytes());
            }
            continue;
        }

        if !connected && created_at.elapsed() >= UNCONNECTED_PEER_TIMEOUT {
            rtc.disconnect();
            continue;
        }

        let now = Instant::now();
        let timeout_at = next_timeout
            .unwrap_or_else(|| now + Duration::from_secs(1))
            .max(now + Duration::from_millis(1));
        let sleep = tokio::time::sleep_until(tokio::time::Instant::from_std(timeout_at));

        // 2. Wait for one event and apply ONE mutation to `rtc`.
        tokio::select! {
            _ = sleep => {
                let _ = rtc.handle_input(Input::Timeout(Instant::now()));
            }
            recv = socket.recv_from(&mut recv_buf) => {
                match recv {
                    Ok((n, source)) => {
                        if let Ok(contents) = recv_buf[..n].try_into() {
                            let _ = rtc.handle_input(Input::Receive(
                                Instant::now(),
                                Receive {
                                    proto: Protocol::Udp,
                                    source,
                                    destination: local_addr,
                                    contents,
                                },
                            ));
                        }
                    }
                    Err(_) => {
                        rtc.disconnect();
                    }
                }
            }
            evt = events_rx.recv(), if control_cid.is_some() => {
                match evt {
                    Ok(json) => {
                        if let Some(cid) = control_cid
                            && let Some(mut ch) = rtc.channel(cid)
                        {
                            let _ = ch.write(false, json.as_bytes());
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => rtc.disconnect(),
                    Err(broadcast::error::RecvError::Lagged(_)) => {}
                }
            }
            frame = frame_rx.recv(), if video_mid.is_some() && video_pt.is_some() => {
                if let (Some(data), Some(mid), Some(pt)) = (frame, video_mid, video_pt)
                    && let Some(writer) = rtc.writer(mid)
                {
                    let ticks_per_frame = u64::from(RTP_CLOCK_90KHZ) / VIDEO_RATE;
                    let rtp_time = MediaTime::new(
                        frame_index.saturating_mul(ticks_per_frame),
                        str0m::media::Frequency::NINETY_KHZ,
                    );
                    frame_index = frame_index.saturating_add(1);
                    let _ = writer.write(pt, Instant::now(), rtp_time, data);
                }
            }
            _ = shutdown_rx.changed() => {
                rtc.disconnect();
            }
        }
    }

    if let Some(task) = video_task {
        task.abort();
    }
}

/// Read raw P6 360x640 RGB24 pixels from a PPM frame snapshot.
pub fn read_ppm_pixels(path: &Path) -> Option<Vec<u8>> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::with_capacity(VIDEO_FRAME_BYTES + 64);
    file.read_to_end(&mut buf).ok()?;
    parse_ppm_pixels(&buf)
}

/// Parse a P6 PPM buffer matching `360x640` RGB24 (`maxval = 255`).
pub fn parse_ppm_pixels(data: &[u8]) -> Option<Vec<u8>> {
    let mut pos = 0usize;
    let mut tokens = [""; 4];
    for slot in &mut tokens {
        while pos < data.len() && data[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let start = pos;
        while pos < data.len() && !data[pos].is_ascii_whitespace() {
            pos += 1;
        }
        if start == pos {
            return None;
        }
        *slot = std::str::from_utf8(&data[start..pos]).ok()?;
    }
    if tokens[0] != "P6" {
        return None;
    }
    let width: usize = tokens[1].parse().ok()?;
    let height: usize = tokens[2].parse().ok()?;
    let maxval: usize = tokens[3].parse().ok()?;
    if width != VIDEO_WIDTH || height != VIDEO_HEIGHT || maxval != 255 {
        return None;
    }
    if pos >= data.len() || data[pos] != b'\n' {
        return None;
    }
    pos += 1;
    let end = pos.checked_add(VIDEO_FRAME_BYTES)?;
    let pixels = data.get(pos..end)?;
    Some(pixels.to_vec())
}

/// Parse and validate a 32-byte IVF header, confirming FourCC is `VP80`.
pub fn parse_ivf_header(header: &[u8; 32]) -> Result<(), String> {
    if &header[0..4] != b"DKIF" {
        return Err("invalid IVF signature".to_string());
    }
    if &header[8..12] != b"VP80" {
        return Err("FFmpeg did not produce VP8".to_string());
    }
    Ok(())
}

fn find_ffmpeg(root: &Path) -> Option<(PathBuf, Option<PathBuf>)> {
    if let Ok(env_path) = std::env::var("SHIRAZ_FFMPEG")
        && !env_path.is_empty()
    {
        let p = PathBuf::from(env_path);
        if p.is_file() || which_on_path(&p).is_some() {
            return Some((p, None));
        }
        return None;
    }
    let bundled = root.join(".local/system-codecs/usr/bin/ffmpeg");
    if bundled.is_file() {
        let lib = root.join(".local/system-codecs/usr/lib");
        return Some((bundled, Some(lib)));
    }
    which_on_path(Path::new("ffmpeg")).map(|p| (p, None))
}

fn which_on_path(name: &Path) -> Option<PathBuf> {
    if name.components().count() > 1 {
        return name.is_file().then(|| name.to_path_buf());
    }
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Spawn `ffmpeg` to encode live RGB24 PPM snapshots into VP8 IVF frames.
async fn stream_video_ivf(state: Arc<AppState>, frame_tx: mpsc::Sender<Vec<u8>>) {
    let Some((ffmpeg_path, lib_dir)) = find_ffmpeg(&state.root) else {
        state.broadcast(ServerEvent::new(
            "error",
            "FFmpeg is required for WebRTC video: ffmpeg not found",
        ));
        return;
    };

    let mut cmd = Command::new(&ffmpeg_path);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "rawvideo",
        "-pixel_format",
        "rgb24",
        "-video_size",
        "360x640",
        "-framerate",
        "10",
        "-i",
        "pipe:0",
        "-an",
        "-c:v",
        "libvpx",
        "-deadline",
        "realtime",
        "-cpu-used",
        "8",
        "-b:v",
        "900k",
        "-g",
        "30",
        "-f",
        "ivf",
        "pipe:1",
    ])
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());

    if let Some(lib) = lib_dir {
        let current = std::env::var("LD_LIBRARY_PATH").unwrap_or_default();
        cmd.env("LD_LIBRARY_PATH", format!("{}:{current}", lib.display()));
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            state.broadcast(ServerEvent::new(
                "error",
                format!("FFmpeg is required for WebRTC video: {e}"),
            ));
            return;
        }
    };

    let Some(mut stdin) = child.stdin.take() else {
        let _ = child.kill().await;
        return;
    };
    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill().await;
        return;
    };

    let mut shutdown_rx = state.shutdown_receiver();
    let feed_state = Arc::clone(&state);
    let feed_task = tokio::spawn(async move {
        let black = vec![0u8; VIDEO_FRAME_BYTES];
        let mut ticker = tokio::time::interval(Duration::from_millis(1000 / VIDEO_RATE));
        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => break,
                _ = ticker.tick() => {
                    let frame_path = feed_state.current_frame_path();
                    let pixels = frame_path
                        .as_deref()
                        .and_then(read_ppm_pixels)
                        .unwrap_or_else(|| black.clone());
                    if stdin.write_all(&pixels).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    let mut ivf_header = [0u8; 32];
    if stdout.read_exact(&mut ivf_header).await.is_ok() && parse_ivf_header(&ivf_header).is_ok() {
        let mut frame_header = [0u8; 12];
        while stdout.read_exact(&mut frame_header).await.is_ok() {
            let size = u32::from_le_bytes([
                frame_header[0],
                frame_header[1],
                frame_header[2],
                frame_header[3],
            ]) as usize;
            if size == 0 || size > 4 * 1024 * 1024 {
                break;
            }
            let mut frame = vec![0u8; size];
            if stdout.read_exact(&mut frame).await.is_err() {
                break;
            }
            if frame_tx.send(frame).await.is_err() {
                break;
            }
        }
    }

    feed_task.abort();
    let _ = child.kill().await;
    let _ = child.wait().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr};

    #[test]
    fn parse_ivf_header_accepts_vp8_and_rejects_others() {
        let mut header = [0u8; 32];
        header[0..4].copy_from_slice(b"DKIF");
        header[8..12].copy_from_slice(b"VP80");
        assert!(parse_ivf_header(&header).is_ok());

        header[8..12].copy_from_slice(b"VP90");
        assert!(parse_ivf_header(&header).is_err());

        header[0..4].copy_from_slice(b"NOPE");
        header[8..12].copy_from_slice(b"VP80");
        assert!(parse_ivf_header(&header).is_err());
    }

    #[test]
    fn parse_ppm_pixels_validates_dimensions_and_header() {
        let mut valid = b"P6 360 640 255\n".to_vec();
        valid.resize(valid.len() + VIDEO_FRAME_BYTES, 0x42);
        let pixels = parse_ppm_pixels(&valid).unwrap();
        assert_eq!(pixels.len(), VIDEO_FRAME_BYTES);
        assert_eq!(pixels[0], 0x42);

        assert!(parse_ppm_pixels(b"P5 360 640 255\n").is_none());
        assert!(parse_ppm_pixels(b"P6 100 100 255\n").is_none());
        assert!(parse_ppm_pixels(b"P6 360 640 255\nshort").is_none());
    }

    #[tokio::test]
    async fn handle_offer_rejects_invalid_json_and_sdp() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(
            dir.path().to_path_buf(),
            None,
            None,
            IpAddr::V4(Ipv4Addr::LOCALHOST),
        );
        assert!(matches!(
            handle_offer(Arc::clone(&state), b"{not json").await,
            Err(WebRtcError::InvalidOffer(_))
        ));
        assert!(matches!(
            handle_offer(Arc::clone(&state), br#"{"type":"answer","sdp":"v=0\r\n"}"#).await,
            Err(WebRtcError::InvalidOffer(_))
        ));
        assert!(matches!(
            handle_offer(
                Arc::clone(&state),
                br#"{"type":"offer","sdp":"not valid sdp"}"#
            )
            .await,
            Err(WebRtcError::InvalidOffer(_))
        ));
    }
}
