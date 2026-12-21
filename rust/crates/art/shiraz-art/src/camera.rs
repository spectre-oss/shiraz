// SPDX-License-Identifier: GPL-3.0-only
//! A private Linux camera channel. The APK never supplies a device path, sees
//! the host /dev tree, or receives a session-bus address. Discovery is metadata
//! only. Opening a device also requires consent outside the guest.
#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, IoSlice, Read};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, AsRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use ashpd::desktop::camera::Camera;
use rustix::fs::{Mode, OFlags};
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};

use crate::file_picker::portal_runtime;

const PRESENT: u8 = 255;
const APPROVE: u8 = 254;
const NEEDS_HOST: u8 = 2;
const PORTAL: u8 = 2;
const VIDEO: u8 = 128;
const MAX_INDEX: u8 = 63;
const VIDEO_MAJOR: u32 = 81;

// The host's explicit choice overrides auto-selection. It is never taken
// from Android metadata, a device property, an Intent or a broker packet.
fn selected_node(s: &str) -> io::Result<u8> {
    s.strip_prefix("/dev/video")
        .and_then(|n| n.parse::<u8>().ok())
        .filter(|&n| n <= MAX_INDEX && s == format!("/dev/video{n}"))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "SHIRAZ_V4L2_CAMERA must be a device from /dev/video0 to /dev/video63",
            )
        })
}

fn video_device(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_char_device() && rustix::fs::major(metadata.rdev()) == VIDEO_MAJOR
}

fn node_available(index: u8) -> bool {
    let path = format!("/dev/video{index}");
    fs::symlink_metadata(&path).is_ok_and(|m| video_device(&m))
        && rustix::fs::access(path, rustix::fs::Access::READ_OK).is_ok()
}

fn open_node(index: u8) -> Option<OwnedFd> {
    let path = format!("/dev/video{index}");
    let flags = OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY;
    let fd = rustix::fs::open(&path, OFlags::RDWR | flags, Mode::empty())
        .or_else(|_| rustix::fs::open(&path, OFlags::RDONLY | flags, Mode::empty()))
        .ok()?;
    let file = File::from(fd);
    if !video_device(&file.metadata().ok()?) {
        return None;
    }
    Some(file.into())
}

fn ask_host(package: &str, index: u8) -> bool {
    // When the Camera portal isn't present, keep the host decision independent
    // of Android code, even if an APK writes to the channel itself.
    if package.is_empty()
        || package.len() > 255
        || !package
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._".contains(&c))
    {
        return false;
    }
    let question =
        format!("Allow {package} to use the webcam at /dev/video{index} during this run?");
    for helper in ["kdialog", "zenity"] {
        let mut command = Command::new(helper);
        if helper == "kdialog" {
            command.args([
                "--title",
                "Shiraz camera access",
                "--warningyesno",
                &question,
            ]);
        } else {
            command.args([
                "--question",
                "--default-cancel",
                "--title=Shiraz camera access",
                "--text",
                &question,
            ]);
        }
        let status = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env_remove("LD_LIBRARY_PATH")
            .env_remove("LD_PRELOAD")
            .status();
        match status {
            Ok(code) => return code.success(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return false,
        }
    }
    eprintln!(
        "shiraz: no camera portal or desktop prompt. To approve a specific webcam, set SHIRAZ_V4L2_CAMERA=/dev/video0 for this launch."
    );
    false
}

fn portal_present() -> bool {
    let Some(runtime) = portal_runtime() else {
        return false;
    };
    runtime.block_on(async {
        let probe = async { Camera::new().await?.is_present().await };
        matches!(
            tokio::time::timeout(Duration::from_millis(450), probe).await,
            Ok(Ok(true))
        )
    })
}

fn portal_approve() -> bool {
    let Some(runtime) = portal_runtime() else {
        return false;
    };
    runtime.block_on(async {
        let request = async { Camera::new().await?.request_access().await?.response() };
        matches!(
            tokio::time::timeout(Duration::from_secs(90), request).await,
            Ok(Ok(()))
        )
    })
}

fn portal_open() -> Option<OwnedFd> {
    portal_runtime()?.block_on(async {
        let request = async {
            let camera = Camera::new().await?;
            camera.open_pipe_wire_remote().await
        };
        tokio::time::timeout(Duration::from_secs(5), request)
            .await
            .ok()?
            .ok()
    })
}

#[derive(Default)]
struct Response {
    status: u8,
    fd: Option<OwnedFd>,
}

impl Response {
    fn send(self, stream: &UnixStream) -> io::Result<()> {
        let mut data = [MaybeUninit::<u8>::uninit(); 64];
        let descriptors;
        let mut attachments = SendAncillaryBuffer::new(&mut data);
        if let Some(fd) = self.fd.as_ref() {
            descriptors = [fd.as_fd()];
            if !attachments.push(SendAncillaryMessage::ScmRights(&descriptors)) {
                return Err(io::ErrorKind::InvalidData.into());
            }
        }
        let n = sendmsg(
            stream,
            &[IoSlice::new(&[self.status])],
            &mut attachments,
            SendFlags::NOSIGNAL,
        )?;
        if n != 1 {
            return Err(io::ErrorKind::WriteZero.into());
        }
        Ok(())
    }
}

trait Sources {
    fn has_portal(&mut self) -> bool;
    fn approve_portal(&mut self) -> bool;
    fn portal(&mut self) -> Option<OwnedFd>;
    fn present(&mut self, index: u8) -> bool;
    fn approve_video(&mut self, index: u8) -> bool;
    fn video(&mut self, index: u8) -> Option<OwnedFd>;
}

struct Linux {
    package: String,
    portal: Option<(Instant, bool)>,
}

impl Sources for Linux {
    fn has_portal(&mut self) -> bool {
        if let Some((at, available)) = self.portal
            && at.elapsed() < Duration::from_secs(2)
        {
            return available;
        }
        let available = portal_present();
        self.portal = Some((Instant::now(), available));
        available
    }
    fn approve_portal(&mut self) -> bool {
        portal_approve()
    }
    fn portal(&mut self) -> Option<OwnedFd> {
        portal_open()
    }
    fn present(&mut self, index: u8) -> bool {
        node_available(index)
    }
    fn approve_video(&mut self, index: u8) -> bool {
        ask_host(&self.package, index)
    }
    fn video(&mut self, index: u8) -> Option<OwnedFd> {
        open_node(index)
    }
}

#[derive(Clone, Copy)]
enum Source {
    Portal,
    Device(u8),
}

struct Access<S> {
    sources: S,
    selected: Option<u8>,
    refused: bool,
    portal_allowed: bool,
    approved: u64,
    next: Option<u8>,
}

impl<S: Sources> Access<S> {
    fn new(sources: S, selected: Option<u8>) -> Self {
        Self {
            sources,
            selected,
            refused: false,
            portal_allowed: false,
            approved: selected.map_or(0, |index| 1u64 << index),
            next: None,
        }
    }

    fn first(&mut self, start: u8) -> Option<Source> {
        if let Some(index) = self.selected {
            return self.sources.present(index).then_some(Source::Device(index));
        }
        if start == 0 && self.sources.has_portal() {
            return Some(Source::Portal);
        }
        (start..=MAX_INDEX)
            .find(|&n| self.sources.present(n))
            .map(Source::Device)
    }

    fn allowed(&self, source: Source) -> bool {
        match source {
            Source::Portal => self.portal_allowed,
            Source::Device(index) => self.approved & (1u64 << index) != 0,
        }
    }

    fn approve(&mut self, source: Source) -> bool {
        if self.allowed(source) {
            return true;
        }
        if self.refused {
            return false;
        }
        match source {
            Source::Portal => self.portal_allowed = self.sources.approve_portal(),
            Source::Device(index) => {
                if self.sources.approve_video(index) {
                    self.approved |= 1u64 << index;
                }
            }
        }
        self.refused = !self.allowed(source);
        !self.refused
    }

    fn request(&mut self, request: u8) -> io::Result<Response> {
        // Probing and approval never start a stream or send a descriptor.
        // The guest completes its foreground permission only after any
        // desktop dialog has returned. No retries on a refused host grant.
        if request == PRESENT || request == APPROVE {
            let status = match self.first(0) {
                None => 0,
                Some(source) if self.allowed(source) => 1,
                Some(_) if self.refused => 0,
                Some(_) if request == PRESENT => NEEDS_HOST,
                Some(source) => u8::from(self.approve(source)),
            };
            return Ok(Response { status, fd: None });
        }
        // Zero opens the first source. The V4L2 driver may advertise
        // separate metadata and image endpoints. Only allow the next index.
        if request > MAX_INDEX || (request != 0 && self.next != Some(request)) {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.next = None;
        let mut start = request;
        while let Some(source) = self.first(start) {
            if !self.allowed(source) && (start == 0 || !self.approve(source)) {
                break;
            }
            match source {
                Source::Portal => {
                    if let Some(fd) = self.sources.portal() {
                        return Ok(Response {
                            status: PORTAL,
                            fd: Some(fd),
                        });
                    }
                    // Do not fall back to another source after a portal failure.
                    self.portal_allowed = false;
                    self.refused = true;
                    break;
                }
                Source::Device(index) => {
                    let next = (self.selected.is_none() && index < MAX_INDEX).then_some(index + 1);
                    if let Some(fd) = self.sources.video(index) {
                        self.next = next;
                        return Ok(Response {
                            status: VIDEO + index,
                            fd: Some(fd),
                        });
                    }
                    let Some(n) = next else {
                        break;
                    };
                    start = n;
                }
            }
        }
        Ok(Response::default())
    }

    fn serve(&mut self, mut stream: UnixStream) -> io::Result<()> {
        stream.set_write_timeout(Some(Duration::from_secs(1)))?;
        let mut request = [0];
        while stream.read(&mut request)? == 1 {
            self.request(request[0])?.send(&stream)?;
        }
        Ok(())
    }
}

pub fn attach_camera(
    env: &mut BTreeMap<String, String>,
    inherited: &mut Vec<RawFd>,
    package: &str,
    permissions: &[String],
) -> io::Result<Option<UnixStream>> {
    env.remove("SHIRAZ_CAMERA_FD");
    env.remove("SHIRAZ_CAMERA_DEVICE_ONLY");
    let explicit = env.remove("SHIRAZ_V4L2_CAMERA").filter(|s| !s.is_empty());
    if !permissions
        .iter()
        .any(|name| name == "android.permission.CAMERA")
    {
        return Ok(None);
    }
    let selected = explicit.as_deref().map(selected_node).transpose()?;
    if selected.is_some()
        && env
            .get("SHIRAZ_PIPEWIRE_CAMERA_TARGET")
            .is_some_and(|s| !s.is_empty())
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Select a V4L2 or PipeWire camera, not both",
        ));
    }
    let (host, child) = UnixStream::pair()?;
    let sources = Linux {
        package: package.to_owned(),
        portal: None,
    };
    std::thread::Builder::new()
        .name("shiraz-camera".into())
        .spawn(move || {
            let _ = Access::new(sources, selected).serve(host);
        })?;
    env.insert("SHIRAZ_CAMERA_FD".into(), child.as_raw_fd().to_string());
    if selected.is_some() {
        env.insert("SHIRAZ_CAMERA_DEVICE_ONLY".into(), "1".into());
    }
    inherited.push(child.as_raw_fd());
    Ok(Some(child))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg};
    use std::io::{IoSliceMut, Write};

    #[derive(Default)]
    struct Mock {
        has_portal: bool,
        granted: bool,
        nodes: Vec<u8>,
        prompts: Vec<u8>,
        opens: Vec<u8>,
        portal_calls: usize,
    }

    fn generated() -> OwnedFd {
        let (mut output, input) = UnixStream::pair().unwrap();
        output.write_all(b"generated test source").unwrap();
        input.into()
    }

    impl Sources for Mock {
        fn has_portal(&mut self) -> bool {
            self.has_portal
        }
        fn approve_portal(&mut self) -> bool {
            self.portal_calls += 1;
            self.granted
        }
        fn portal(&mut self) -> Option<OwnedFd> {
            self.granted.then(generated)
        }
        fn present(&mut self, index: u8) -> bool {
            self.nodes.contains(&index)
        }
        fn approve_video(&mut self, index: u8) -> bool {
            self.prompts.push(index);
            self.granted
        }
        fn video(&mut self, index: u8) -> Option<OwnedFd> {
            self.opens.push(index);
            Some(generated())
        }
    }

    #[test]
    fn only_manifest_activities_receive_a_channel_and_only_canonical_nodes_can_be_requested() {
        for s in [
            "",
            "/tmp/file",
            "/dev/video../etc",
            "/dev/video0/../null",
            "/dev/video0x",
            "/dev/video64",
            "/dev/video02",
            "/dev/video+1",
        ] {
            assert!(selected_node(s).is_err());
        }
        assert_eq!(selected_node("/dev/video63").unwrap(), 63);
        assert!(!video_device(&fs::symlink_metadata("/dev/null").unwrap()));
        assert!(!video_device(
            &tempfile::tempfile().unwrap().metadata().unwrap()
        ));
        let mut env = BTreeMap::from([
            ("SHIRAZ_CAMERA_FD".into(), "99".into()),
            ("SHIRAZ_CAMERA_DEVICE_ONLY".into(), "1".into()),
        ]);
        let mut pass = Vec::new();
        assert!(
            attach_camera(
                &mut env,
                &mut pass,
                "example",
                &["android.permission.RECORD_AUDIO".into()]
            )
            .unwrap()
            .is_none()
        );
        assert!(pass.is_empty() && env.is_empty());
        env.insert("SHIRAZ_V4L2_CAMERA".into(), "/dev/video1".into());
        let camera = attach_camera(
            &mut env,
            &mut pass,
            "example",
            &["android.permission.CAMERA".into()],
        )
        .unwrap()
        .unwrap();
        assert_eq!(pass, [camera.as_raw_fd()]);
        assert_eq!(env["SHIRAZ_CAMERA_FD"], camera.as_raw_fd().to_string());
        assert!(!env.contains_key("SHIRAZ_V4L2_CAMERA"));
        assert_eq!(env["SHIRAZ_CAMERA_DEVICE_ONLY"], "1");
    }

    #[test]
    fn discovery_never_captures_or_prompts_and_denial_never_falls_through() {
        for portal in [true, false] {
            let mut session = Access::new(
                Mock {
                    has_portal: portal,
                    nodes: vec![0, 3],
                    ..Mock::default()
                },
                None,
            );
            assert_eq!(session.request(PRESENT).unwrap().status, NEEDS_HOST);
            assert_eq!(session.sources.portal_calls, 0);
            assert!(session.sources.prompts.is_empty() && session.sources.opens.is_empty());
            assert!(session.request(2).is_err());
            assert!(session.request(64).is_err());
            assert!(session.request(0).unwrap().fd.is_none());
            assert_eq!(session.request(APPROVE).unwrap().status, 0);
            session.sources.has_portal = false;
            assert_eq!(session.request(APPROVE).unwrap().status, 0);
            assert!(session.request(0).unwrap().fd.is_none());
            assert!(session.sources.opens.is_empty());
            assert_eq!(session.sources.portal_calls, usize::from(portal));
            assert_eq!(session.sources.prompts.len(), usize::from(!portal));
        }
    }

    #[test]
    fn hotplug_and_multiple_nodes_require_separate_approval() {
        let mut session = Access::new(
            Mock {
                granted: true,
                ..Mock::default()
            },
            None,
        );
        assert_eq!(session.request(PRESENT).unwrap().status, 0);
        session.sources.nodes = vec![2, 6];
        assert_eq!(session.request(PRESENT).unwrap().status, NEEDS_HOST);
        assert!(session.request(2).is_err());
        assert_eq!(session.request(APPROVE).unwrap().status, 1);
        assert!(session.sources.opens.is_empty());
        assert_eq!(session.request(0).unwrap().status, VIDEO + 2);
        assert!(session.request(6).is_err());
        assert_eq!(session.request(3).unwrap().status, VIDEO + 6);
        assert!(session.request(7).unwrap().fd.is_none());
        assert_eq!(session.request(0).unwrap().status, VIDEO + 2);
        assert_eq!(session.sources.prompts, [2, 6]);
        assert_eq!(session.sources.opens, [2, 6, 2]);
    }

    #[test]
    fn a_named_camera_never_falls_back_to_another_source() {
        let mut session = Access::new(
            Mock {
                has_portal: true,
                nodes: vec![0],
                ..Mock::default()
            },
            Some(17),
        );
        assert_eq!(session.request(PRESENT).unwrap().status, 0);
        assert!(session.request(0).unwrap().fd.is_none());
        session.sources.nodes.push(17);
        assert_eq!(session.request(0).unwrap().status, VIDEO + 17);
        assert!(session.request(18).is_err());
        assert!(session.sources.prompts.is_empty());
        assert_eq!(session.sources.portal_calls, 0);
        assert_eq!(session.sources.opens, [17]);
    }

    #[test]
    fn camera_channel_passes_only_the_approved_open_descriptor() {
        for portal in [false, true] {
            let mut access = Access::new(
                Mock {
                    has_portal: portal,
                    granted: true,
                    nodes: vec![3],
                    ..Mock::default()
                },
                None,
            );
            let (host, mut child) = UnixStream::pair().unwrap();
            let server = std::thread::spawn(move || access.serve(host));
            child.write_all(&[PRESENT, APPROVE]).unwrap();
            let mut replies = [0; 2];
            child.read_exact(&mut replies).unwrap();
            assert_eq!(replies, [NEEDS_HOST, 1]);
            for _ in 0..3 {
                child.write_all(&[PRESENT]).unwrap();
                let mut status = [0];
                child.read_exact(&mut status).unwrap();
                assert_eq!(status, [1]);
                child.write_all(&[0]).unwrap();
                let mut data = [MaybeUninit::uninit(); 64];
                let mut ancillary = RecvAncillaryBuffer::new(&mut data);
                let mut iov = [IoSliceMut::new(&mut status)];
                let msg =
                    recvmsg(&child, &mut iov, &mut ancillary, RecvFlags::CMSG_CLOEXEC).unwrap();
                assert_eq!(msg.bytes, 1);
                assert_eq!(status[0], if portal { PORTAL } else { VIDEO + 3 });
                let mut fds = Vec::new();
                for a in ancillary.drain() {
                    if let RecvAncillaryMessage::ScmRights(files) = a {
                        fds.extend(files);
                    }
                }
                assert_eq!(fds.len(), 1);
                let mut contents = String::new();
                UnixStream::from(fds.remove(0))
                    .read_to_string(&mut contents)
                    .unwrap();
                assert_eq!(contents, "generated test source");
            }
            drop(child);
            server.join().unwrap().unwrap();
        }
    }
}
