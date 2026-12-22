// SPDX-License-Identifier: GPL-3.0-only
//! Local desktop microphone input for the standalone Linux runtime.
//! Request: sample rate (little-endian u32) and channel count (u8). The client
//! receives either 0 or 1 plus a fresh socket carrying interleaved S16LE only.
//! Closing that socket ends the recording, including when a lease is revoked.
#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use pulseaudio::protocol::{self as pa, Command};
use rustix::event::{PollFd, PollFlags, Timespec, poll};

use crate::media_channel::Response;

type Env = BTreeMap<String, String>;
const FD: &str = "SHIRAZ_MICROPHONE_FD";
const OPEN_TIMEOUT: Duration = Duration::from_millis(1400);
const MAX_PACKET: usize = 256 * 1024;

fn desktop_endpoint(env: &Env) -> Option<PathBuf> {
    let get = |key| env.get(key).map(String::as_str).unwrap_or_default();
    let explicit = get("SHIRAZ_CAPTURE_AUDIO_DEVICE");
    if !matches!(explicit, "" | "default" | "pulse")
        || !get("SHIRAZ_PIPEWIRE_MIC_TARGET").is_empty()
        || get("SHIRAZ_FORCE_ALSA_CAPTURE") == "1"
    {
        return None;
    }
    let dir = Path::new(env.get("XDG_RUNTIME_DIR")?);
    if !dir.is_absolute() || dir.canonicalize().ok()? != dir {
        return None;
    }
    // A selected private PipeWire server must not fall through to a real mic.
    if explicit != "pulse"
        && (!matches!(get("PIPEWIRE_REMOTE"), "" | "pipewire-0")
            || (!get("PIPEWIRE_RUNTIME_DIR").is_empty()
                && Path::new(get("PIPEWIRE_RUNTIME_DIR")) != dir))
    {
        return None;
    }
    let socket = dir.join("pulse/native");
    let server = get("PULSE_SERVER");
    if !server.is_empty() && Path::new(server.strip_prefix("unix:").unwrap_or(server)) != socket {
        return None;
    }
    if !socket.symlink_metadata().ok()?.file_type().is_socket()
        || socket.canonicalize().ok()? != socket
    {
        return None;
    }
    Some(socket)
}

/// Only attach to a foreground activity declaring RECORD_AUDIO. No server
/// connection is made here. NativeCapture checks the grant before opening.
pub fn attach_microphone(
    env: &mut Env,
    inherited: &mut Vec<RawFd>,
    permissions: &[String],
) -> io::Result<Option<UnixStream>> {
    env.remove(FD);
    if !permissions
        .iter()
        .any(|p| p == "android.permission.RECORD_AUDIO")
    {
        return Ok(None);
    }
    let Some(endpoint) = desktop_endpoint(env) else {
        return Ok(None);
    };
    let (host, child) = UnixStream::pair()?;
    std::thread::Builder::new()
        .name("shiraz-microphone".into())
        .spawn(move || {
            let _ = serve(host, &endpoint);
        })?;
    env.insert(FD.to_owned(), child.as_raw_fd().to_string());
    inherited.push(child.as_raw_fd());
    Ok(Some(child))
}

fn serve(mut control: UnixStream, path: &Path) -> io::Result<()> {
    control.set_write_timeout(Some(Duration::from_millis(300)))?;
    let mut request = [0; 5];
    while control.read_exact(&mut request).is_ok() {
        let rate = u32::from_le_bytes([request[0], request[1], request[2], request[3]]);
        let channels = request[4];
        if !(8000..=96000).contains(&rate) || !matches!(channels, 1 | 2) {
            Response::default().send(&control)?;
            continue;
        }
        let Ok(mut input) = Input::open(path, rate, channels) else {
            Response::default().send(&control)?;
            continue;
        };
        let (mut output, child) = UnixStream::pair()?;
        output.set_write_timeout(Some(Duration::from_millis(400)))?;
        Response {
            status: 1,
            fd: Some(child.into()),
        }
        .send(&control)?;
        // Each stream has its own queue. Never replay leftover audio on reopen.
        if output.write_all(input.samples()).is_ok() {
            let _ = input.forward(&mut output);
        }
    }
    Ok(())
}

struct Input {
    socket: UnixStream,
    version: u16,
    channel: u32,
    frame_size: usize,
    buffer: Vec<u8>,
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

impl Input {
    // Limit both packet sizes and the whole negotiation. Use peer credentials
    // on the local server. Never read a host cookie, autospawn a daemon or
    // negotiate a shared-memory transport.
    fn open(path: &Path, rate: u32, channels: u8) -> Result<Self> {
        let until = Instant::now() + OPEN_TIMEOUT;
        let socket = UnixStream::connect(path)?;
        socket.set_write_timeout(Some(Duration::from_millis(300)))?;
        let mut input = Self {
            socket,
            version: pa::MAX_VERSION,
            channel: u32::MAX,
            frame_size: usize::from(channels) * 2,
            buffer: Vec::new(),
        };
        let auth: pa::AuthReply = input.request(
            1,
            Command::Auth(pa::AuthParams {
                version: pa::MAX_VERSION,
                cookie: vec![0; 256],
                ..Default::default()
            }),
            until,
        )?;
        if auth.version < pa::MIN_VERSION {
            return Err("unsupported desktop audio server".into());
        }
        input.version = auth.version.min(pa::MAX_VERSION);
        let mut props = pa::Props::new();
        props.set(pa::Prop::ApplicationName, c"Shiraz");
        let _: pa::SetClientNameReply = input.request(2, Command::SetClientName(props), until)?;
        let info: pa::ServerInfo = input.request(3, Command::GetServerInfo, until)?;
        let name = info.default_source_name.ok_or("no default microphone")?;
        if name.as_bytes().is_empty() || name.as_bytes().ends_with(b".monitor") {
            return Err("default source is not a microphone".into());
        }
        let source: pa::SourceInfo = input.request(
            4,
            Command::GetSourceInfo(pa::GetSourceInfo {
                name: Some(name.clone()),
                ..Default::default()
            }),
            until,
        )?;
        if source.name != name
            || source.monitor_of_sink_index.is_some()
            || source.monitor_of_sink_name.is_some()
        {
            return Err("desktop source is a playback monitor".into());
        }
        let spec = pa::SampleSpec {
            format: pa::SampleFormat::S16Le,
            channels,
            sample_rate: rate,
        };
        let mut params = pa::RecordStreamParams {
            source_index: Some(source.index),
            sample_spec: spec,
            channel_map: if channels == 1 {
                pa::ChannelMap::mono()
            } else {
                pa::ChannelMap::stereo()
            },
            ..Default::default()
        };
        params.flags.no_move = true;
        params.flags.adjust_latency = true;
        params.buffer_attr.fragment_size = (rate / 50) * u32::from(channels) * 2;
        params.props.set(pa::Prop::MediaName, c"Shiraz microphone");
        params.props.set(pa::Prop::MediaRole, c"phone");
        let record: pa::CreateRecordStreamReply =
            input.request(5, Command::CreateRecordStream(params), until)?;
        // The protocol crate uses "sink" for these reply fields on record streams too.
        if record.sink_index != source.index
            || record.sample_spec != spec
            || record.channel == u32::MAX
        {
            return Err("microphone changed during negotiation".into());
        }
        input.channel = record.channel;
        input.next_audio(until)?;
        Ok(input)
    }

    fn samples(&self) -> &[u8] {
        &self.buffer[pa::DESCRIPTOR_SIZE..]
    }

    fn request<T: pa::CommandReply>(
        &mut self,
        seq: u32,
        command: Command,
        until: Instant,
    ) -> Result<T> {
        pa::write_command_message(&mut self.socket, seq, &command, self.version)?;
        if self.packet(until)? != u32::MAX {
            return Err("unexpected audio before server reply".into());
        }
        let (tag, reply) = pa::read_reply_message(&mut self.buffer.as_slice(), self.version)?;
        if tag != seq {
            return Err("unexpected desktop audio reply".into());
        }
        Ok(reply)
    }

    fn packet(&mut self, until: Instant) -> Result<u32> {
        self.socket
            .set_read_timeout(Some(until.saturating_duration_since(Instant::now())))?;
        if self.buffer.len() < pa::DESCRIPTOR_SIZE {
            self.buffer.resize(pa::DESCRIPTOR_SIZE, 0);
        }
        self.socket
            .read_exact(&mut self.buffer[..pa::DESCRIPTOR_SIZE])?;
        let desc = pa::read_descriptor(&mut self.buffer.as_slice())?;
        let len = desc.length as usize;
        if !(1..=MAX_PACKET).contains(&len) || !desc.flags.is_empty() {
            return Err("invalid desktop audio packet".into());
        }
        self.buffer.resize(pa::DESCRIPTOR_SIZE + len, 0);
        self.socket
            .read_exact(&mut self.buffer[pa::DESCRIPTOR_SIZE..])?;
        Ok(desc.channel)
    }

    fn next_audio(&mut self, until: Instant) -> Result<()> {
        loop {
            let channel = self.packet(until)?;
            if channel == u32::MAX {
                let (_, event) =
                    pa::read_command_message(&mut self.buffer.as_slice(), self.version)?;
                if matches!(
                    event,
                    Command::RecordStreamKilled(_) | Command::RecordStreamMoved(_)
                ) {
                    return Err("microphone disconnected".into());
                }
            } else if channel == self.channel
                && (self.buffer.len() - pa::DESCRIPTOR_SIZE).is_multiple_of(self.frame_size)
            {
                return Ok(());
            } else {
                return Err("unexpected microphone data".into());
            }
        }
    }

    fn forward(&mut self, output: &mut UnixStream) -> Result<()> {
        loop {
            let mut fds = [
                PollFd::new(&self.socket, PollFlags::IN),
                PollFd::new(output, PollFlags::IN),
            ];
            let ready = poll(
                &mut fds,
                Some(&Timespec {
                    tv_sec: 2,
                    tv_nsec: 0,
                }),
            )?;
            if ready == 0 || !fds[1].revents().is_empty() {
                break;
            }
            self.next_audio(Instant::now() + Duration::from_secs(1))?;
            output.write_all(self.samples())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn only_a_local_pulse_socket_is_eligible() {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().canonicalize().unwrap();
        let mut env = Env::from([("XDG_RUNTIME_DIR".into(), dir.display().to_string())]);
        let path = dir.join("pulse/native");
        std::fs::create_dir(dir.join("pulse")).unwrap();
        std::fs::write(&path, "not a socket").unwrap();
        assert_eq!(desktop_endpoint(&env), None);
        std::fs::remove_file(&path).unwrap();
        let _socket = UnixListener::bind(&path).unwrap();
        assert_eq!(desktop_endpoint(&env), Some(path.clone()));
        for (key, value) in [
            ("PIPEWIRE_REMOTE", "pipewire-9"),
            ("PIPEWIRE_RUNTIME_DIR", "/another/run"),
            ("PULSE_SERVER", "tcp:example.com"),
            ("SHIRAZ_FORCE_ALSA_CAPTURE", "1"),
            ("SHIRAZ_PIPEWIRE_MIC_TARGET", "specific-input"),
            ("SHIRAZ_CAPTURE_AUDIO_DEVICE", "hw:2"),
        ] {
            env.insert(key.into(), value.into());
            assert_eq!(desktop_endpoint(&env), None, "{key}");
            env.remove(key);
        }
        let mut inherited = Vec::new();
        env.insert(FD.into(), "99".into());
        assert!(
            attach_microphone(&mut env, &mut inherited, &[])
                .unwrap()
                .is_none()
        );
        assert!(!env.contains_key(FD));
        assert!(inherited.is_empty());
        std::fs::rename(&path, dir.join("other")).unwrap();
        std::os::unix::fs::symlink(dir.join("other"), path).unwrap();
        assert_eq!(desktop_endpoint(&env), None);
    }

    #[test]
    fn rejected_capture_requests_never_connect_to_the_server() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test-socket");
        let socket = UnixListener::bind(&path).unwrap();
        socket.set_nonblocking(true).unwrap();
        let (host, mut client) = UnixStream::pair().unwrap();
        let worker = std::thread::spawn(move || serve(host, &path));
        for request in [[0, 0, 0, 0, 1], [0x44, 0xac, 0, 0, 3], [255; 5]] {
            client.write_all(&request).unwrap();
            let mut answer = [255];
            client.read_exact(&mut answer).unwrap();
            assert_eq!(answer, [0]);
        }
        drop(client);
        worker.join().unwrap().unwrap();
        assert_eq!(
            socket.accept().unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
    }

    #[test]
    #[ignore = "requires a private PipeWire-Pulse server with the generated 440 Hz input"]
    fn generated_pulse_audio() {
        let path = PathBuf::from(std::env::var_os("SHIRAZ_TEST_PULSE_SOCKET").unwrap());
        for (rate, channels) in [(44100, 1), (48000, 2)] {
            let mut input = Input::open(&path, rate, channels).unwrap();
            let mut samples = input.samples().to_vec();
            while samples.len() < (rate / 3) as usize * input.frame_size {
                input.next_audio(Instant::now() + OPEN_TIMEOUT).unwrap();
                samples.extend_from_slice(input.samples());
            }
            let mono: Vec<_> = samples
                .chunks_exact(input.frame_size)
                .map(|p| i16::from_le_bytes([p[0], p[1]]))
                .collect();
            let crossings = mono
                .windows(2)
                .filter(|pair| pair[0] <= 0 && pair[1] > 0)
                .count();
            let hz = crossings * rate as usize / mono.len();
            assert!((416..=460).contains(&hz), "{hz} Hz");
            eprintln!("Verified generated input at {rate} Hz, {channels} channel(s), {hz} Hz tone");
        }
    }
}
