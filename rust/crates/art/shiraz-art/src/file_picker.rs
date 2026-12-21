// SPDX-License-Identifier: GPL-3.0-only
//! A private, single-document channel between ART and the desktop. The guest
//! supplies only a MIME filter. The desktop supplies the path and the launcher
//! opens it, sending the basename and contents without exposing the directory.
#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::Duration;

use ashpd::desktop::file_chooser::{FileFilter, SelectedFiles};
use rustix::fs::{Mode, OFlags};
use tokio::runtime::Runtime;

const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_FIELD_BYTES: usize = 255;
const TITLE: &str = "Choose a file to share with the Android app";

// ashpd caches a session-bus connection. Keep its I/O driver alive across
// repeated selections and across activities hosted by a single daemon.
static RUNTIME: OnceLock<io::Result<Runtime>> = OnceLock::new();

pub fn attach_file_picker(
    env: &mut BTreeMap<String, String>,
    inherited: &mut Vec<RawFd>,
) -> io::Result<UnixStream> {
    let (host, child) = UnixStream::pair()?;
    std::thread::Builder::new()
        .name("shiraz-file-picker".into())
        .spawn(move || {
            let _ = serve(host, choose);
        })?;
    env.remove("SHIRAZ_PICK_FILE");
    env.insert("SHIRAZ_PICKER_FD".into(), child.as_raw_fd().to_string());
    inherited.push(child.as_raw_fd());
    Ok(child)
}

fn valid_mime(mime: &str) -> bool {
    let token = |text: &str| {
        text.starts_with(|c: char| c.is_ascii_alphanumeric())
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
    };
    mime == "*/*"
        || mime
            .split_once('/')
            .is_some_and(|(kind, subtype)| token(kind) && (subtype == "*" || token(subtype)))
}

async fn portal(mime: &str) -> Result<Option<PathBuf>, ashpd::Error> {
    let mut request = SelectedFiles::open_file()
        .title(TITLE)
        .modal(true)
        .multiple(false)
        .directory(false);
    if mime != "*/*" {
        request = request.filter(FileFilter::new(mime).mimetype(mime));
    }
    let response = request.send().await?.response()?;
    Ok(match response.uris() {
        [uri] if uri.scheme() == "file" && uri.host_str().is_none() => uri.to_file_path().ok(),
        _ => None,
    })
}

pub(crate) fn portal_runtime() -> Option<&'static Runtime> {
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
        })
        .as_ref()
        .ok()
}

fn choose(mime: &str) -> Option<PathBuf> {
    let runtime = portal_runtime()?;
    match runtime
        .block_on(async { tokio::time::timeout(Duration::from_secs(600), portal(mime)).await })
    {
        Ok(Ok(path)) => path,
        // A dismissed dialog must never cause a second prompt.
        Ok(Err(ashpd::Error::PortalNotFound(_) | ashpd::Error::Zbus(_))) => desktop_helper(mime),
        _ => None,
    }
}

// For minimal compositors without a FileChooser portal. Launch desktop tools
// only in the host process. The guest cannot supply a path or a command.
fn desktop_helper(mime: &str) -> Option<PathBuf> {
    for name in ["kdialog", "zenity"] {
        let mut cmd = Command::new(name);
        if name == "kdialog" {
            cmd.args(["--title", TITLE, "--getopenfilename", "", mime]);
        } else {
            cmd.args(["--file-selection", "--title", TITLE]);
            if mime != "*/*" {
                cmd.arg(format!("--file-filter={mime}"));
            }
        }
        let output = cmd
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .env_remove("LD_LIBRARY_PATH")
            .env_remove("LD_PRELOAD")
            .output();
        let Ok(output) = output else { continue };
        if !output.status.success() {
            return None;
        }
        let line = std::str::from_utf8(&output.stdout).ok()?;
        let path = PathBuf::from(line.strip_suffix('\n').unwrap_or(line));
        return path.is_absolute().then_some(path);
    }
    eprintln!(
        "shiraz: no desktop file chooser available. Install an XDG FileChooser portal, kdialog or zenity."
    );
    None
}

fn selected(path: &Path) -> Option<(File, String, u64)> {
    let name = path.file_name()?.to_str()?;
    if !path.is_absolute()
        || name.len() > MAX_FIELD_BYTES
        || name.chars().any(char::is_control)
        || !path.symlink_metadata().ok()?.is_file()
    {
        return None;
    }
    let flags =
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY;
    let file = File::from(rustix::fs::open(path, flags, Mode::empty()).ok()?);
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    Some((file, name.to_owned(), meta.len()))
}

fn serve(mut stream: UnixStream, mut pick: impl FnMut(&str) -> Option<PathBuf>) -> io::Result<()> {
    // All lengths are big endian. Zero response length means cancelled.
    let mut field = [0; MAX_FIELD_BYTES];
    loop {
        let mut len = [0; 4];
        stream.read_exact(&mut len)?;
        let n = u32::from_be_bytes(len) as usize;
        let bytes = field.get_mut(..n).ok_or(io::ErrorKind::InvalidData)?;
        stream.read_exact(bytes)?;
        let mime = std::str::from_utf8(bytes)
            .ok()
            .filter(|s| valid_mime(s))
            .ok_or(io::ErrorKind::InvalidData)?;
        let Some((file, name, size)) = pick(mime).as_deref().and_then(selected) else {
            stream.write_all(&0u32.to_be_bytes())?;
            continue;
        };
        stream.write_all(&(name.len() as u32).to_be_bytes())?;
        stream.write_all(name.as_bytes())?;
        stream.write_all(&size.to_be_bytes())?;
        if io::copy(&mut file.take(size), &mut stream)? != size {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn request(peer: &mut UnixStream, mime: &str) {
        peer.write_all(&(mime.len() as u32).to_be_bytes()).unwrap();
        peer.write_all(mime.as_bytes()).unwrap();
    }

    #[test]
    fn cancelled_then_one_local_file_without_directory_or_siblings() {
        let home = tempfile::tempdir().unwrap();
        let other = home.path().join("not shared.txt");
        fs::write(other, b"private").unwrap();
        let name = "متن with spaces.txt";
        let document = home.path().join(name);
        let content = vec![0x5a; 128 * 1024 + 7];
        fs::write(&document, &content).unwrap();
        let (host, mut peer) = UnixStream::pair().unwrap();
        let worker = std::thread::spawn(move || {
            let mut replies = [None, Some(document), None].into_iter();
            serve(host, |mime| {
                assert_eq!(mime, "text/plain");
                replies.next().unwrap()
            })
        });
        let mut len = [0; 4];
        request(&mut peer, "text/plain");
        peer.read_exact(&mut len).unwrap();
        assert_eq!(len, [0; 4]);
        request(&mut peer, "text/plain");
        peer.read_exact(&mut len).unwrap();
        assert_eq!(u32::from_be_bytes(len) as usize, name.len());
        let mut bytes = vec![0; name.len()];
        peer.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes, name.as_bytes());
        let mut size = [0; 8];
        peer.read_exact(&mut size).unwrap();
        assert_eq!(u64::from_be_bytes(size), content.len() as u64);
        let mut received = vec![0; content.len()];
        peer.read_exact(&mut received).unwrap();
        assert_eq!(received, content);
        request(&mut peer, "text/plain");
        peer.read_exact(&mut len).unwrap();
        assert_eq!(len, [0; 4]);
        drop(peer);
        assert_eq!(
            worker.join().unwrap().unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn reject_paths_and_invalid_frames_before_prompting() {
        for mime in [
            "",
            "/tmp/file",
            "../filename",
            "file:///etc",
            "image/png\n",
            "a/b/c",
            &"a".repeat(256),
        ] {
            let (host, mut peer) = UnixStream::pair().unwrap();
            request(&mut peer, mime);
            assert_eq!(
                serve(host, |_| panic!("unexpected chooser"))
                    .unwrap_err()
                    .kind(),
                io::ErrorKind::InvalidData
            );
        }
        for mime in [
            "*/*",
            "image/*",
            "image/svg+xml",
            "application/octet-stream",
        ] {
            assert!(valid_mime(mime));
        }
    }

    #[test]
    fn reject_directory_symlink_devices_and_excessive_sizes() {
        let home = tempfile::tempdir().unwrap();
        let big = home.path().join("too-large");
        File::create(&big)
            .unwrap()
            .set_len(MAX_FILE_BYTES + 1)
            .unwrap();
        let link = home.path().join("alias");
        std::os::unix::fs::symlink(&big, &link).unwrap();
        for path in [
            home.path(),
            &big,
            &link,
            Path::new("/dev/zero"),
            Path::new("relative"),
        ] {
            assert!(selected(path).is_none());
        }
    }
}
