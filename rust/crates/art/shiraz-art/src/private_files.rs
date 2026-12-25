// SPDX-License-Identifier: GPL-3.0-only
//! Linux APK filesystem inputs and host-side diagnostic outputs.
#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use tempfile::{NamedTempFile, TempDir};

use crate::{ArtError, Result};

type Env = BTreeMap<String, String>;

/// Android and the native presenter both publish snapshots by replacing a
/// temporary file. Give them a private directory. Only the host opens the
/// destination, so requesting a capture cannot expose any sibling files.
struct Snapshot {
    source: PathBuf,
    target: PathBuf,
    previous: Option<(u64, i64, i64)>,
}

impl Snapshot {
    fn publish(&mut self) -> io::Result<()> {
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&self.source)
        {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            other => other?,
        };
        self.publish_open(file)
    }

    fn publish_open(&mut self, file: File) -> io::Result<()> {
        let meta = file.metadata()?;
        // A live producer may atomically replace this frame between open
        // and fstat. Only publish an inode still linked exactly once.
        if meta.nlink() == 0 {
            return Ok(());
        }
        let stamp = (meta.ino(), meta.ctime(), meta.ctime_nsec());
        if self.previous == Some(stamp) {
            return Ok(());
        }
        const LIMIT: u64 = 3 * 16 * 1024 * 1024 + 64;
        if !meta.is_file() || meta.nlink() != 1 || meta.len() > LIMIT {
            return Err(io::Error::other("Invalid sandbox snapshot file"));
        }
        let mut output = NamedTempFile::new_in(self.target.parent().unwrap_or(Path::new(".")))?;
        let bytes = io::copy(&mut file.take(LIMIT + 1), &mut output)?;
        if bytes != meta.len() {
            return Err(io::Error::other("Snapshot changed during copy"));
        }
        output.persist(&self.target).map_err(|e| e.error)?;
        self.previous = Some(stamp);
        Ok(())
    }
}

pub(crate) struct PrivateFiles {
    directory: TempDir,
    outputs: Vec<Snapshot>,
    isolated: bool,
    window: Option<UnixStream>,
}

impl PrivateFiles {
    pub fn new(isolated: bool) -> Result<Self> {
        let directory = tempfile::Builder::new()
            .prefix("shiraz-guest-")
            .tempdir_in("/tmp")?;
        fs::create_dir(directory.path().join("root"))?;
        fs::create_dir(directory.path().join("captures"))?;
        Ok(Self {
            directory,
            outputs: Vec::new(),
            isolated,
            window: None,
        })
    }

    /// Stage only inspected bytes. A file in Downloads may be replaced
    /// between inspection and launch. The child sees only this read-only
    /// copy and no longer learns the source folder from its class path.
    pub fn apk(&self, source: &Path, index: usize) -> Result<(PathBuf, String)> {
        use sha2::{Digest, Sha256};
        let target = self.directory.path().join(if index == 0 {
            "base.apk".to_owned()
        } else {
            format!("staged-{index}.apk")
        });
        let mut input = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(source)?;
        let metadata = input.metadata()?;
        if !metadata.is_file() || metadata.len() > shiraz_verify::MAX_APK_BYTES {
            return Err(ArtError::Format(
                "Expected a bounded regular APK file".into(),
            ));
        }
        let mut output = File::create_new(&target)?;
        let mut buffer = vec![0; 256 * 1024];
        let mut digest = Sha256::new();
        let mut size = 0;
        loop {
            let count = input.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            size += count as u64;
            if size > metadata.len() {
                return Err(ArtError::Format("APK grew during staging".into()));
            }
            digest.update(&buffer[..count]);
            io::Write::write_all(&mut output, &buffer[..count])?;
        }
        if size != metadata.len() {
            return Err(ArtError::Format("Short APK read".into()));
        }
        // Keep APK mtime stable across equivalent launches. Android libraries
        // use it to decide whether to unpack secondary native code again.
        output.set_modified(metadata.modified()?)?;
        Ok((target, format!("{:x}", digest.finalize())))
    }

    // Android PackageInstaller places each validated split next to base.apk.
    // Avoid collisions with our temporary staging names (including split_1.apk).
    pub fn name_split(
        &self,
        mut split: crate::split_apks::Split,
    ) -> Result<crate::split_apks::Split> {
        let target = self
            .directory
            .path()
            .join(format!("split_{}.apk", split.name));
        if target != split.path {
            if target.try_exists()? {
                return Err(ArtError::Format("Duplicate split file".into()));
            }
            fs::rename(&split.path, &target)?;
            split.path = target;
        }
        Ok(split)
    }

    pub fn capture(&mut self, target: &Path) -> PathBuf {
        let source = self
            .directory
            .path()
            .join(format!("captures/{}.ppm", self.outputs.len()));
        self.outputs.push(Snapshot {
            source: source.clone(),
            target: target.to_owned(),
            previous: None,
        });
        source
    }

    pub fn wrap(
        &self,
        command: &mut Vec<String>,
        pass: &[std::os::fd::RawFd],
        network: bool,
        digitalis_system: Option<&Path>,
    ) {
        // Old helpers reject the extra argument instead of silently falling
        // back to a broad filesystem policy.
        let root = self.directory.path().join("root").display().to_string();
        let args = ["--private-root".into(), root]
            .into_iter()
            .chain(self.isolated.then(|| {
                if network {
                    "--isolated-network"
                } else {
                    "--socket-pairs-only"
                }
                .to_owned()
            }))
            .chain(
                digitalis_system
                    .into_iter()
                    .flat_map(|system| ["--digitalis-system".into(), system.display().to_string()]),
            )
            .chain(pass.iter().map(|fd| format!("--pass-fd={fd}")));
        command.splice(2..2, args);
    }

    pub fn run<T>(&mut self, launch: impl FnOnce() -> Result<T>) -> Result<T> {
        if self.outputs.is_empty() {
            return launch();
        }
        std::thread::scope(|scope| {
            let (stop, done) = mpsc::channel::<()>();
            let relay = scope.spawn(|| -> io::Result<()> {
                let done = done;
                loop {
                    let finished = !matches!(
                        done.recv_timeout(Duration::from_millis(32)),
                        Err(mpsc::RecvTimeoutError::Timeout)
                    );
                    for output in &mut self.outputs {
                        output.publish()?;
                    }
                    if finished {
                        return Ok(());
                    }
                }
            });
            let result = launch();
            drop(stop);
            relay
                .join()
                .map_err(|_| io::Error::other("Snapshot relay failed"))??;
            result
        })
    }

    pub fn configure(
        &mut self,
        env: &mut Env,
        work: &Path,
        rw: &mut Vec<String>,
        ro: &mut Vec<String>,
        inherited: &mut Vec<i32>,
    ) -> Result<()> {
        if let Some(target) = env.get("SHIRAZ_PRESENT_SNAPSHOT").filter(|p| !p.is_empty()) {
            let source = self.capture(Path::new(target));
            env.insert(
                "SHIRAZ_PRESENT_SNAPSHOT".into(),
                source.display().to_string(),
            );
        }
        if !self.outputs.is_empty() {
            rw.push(self.directory.path().join("captures").display().to_string());
        }
        for sub in ["home", "tmp", "android-data"] {
            rw.push(work.join(sub).display().to_string());
        }
        for sub in ["application.properties", "app_lib"] {
            ro.push(work.join(sub).display().to_string());
        }
        // The Wayland presentation path never needs X11 authentication.
        if (env.contains_key("WAYLAND_DISPLAY")
            || env.get("XDG_SESSION_TYPE").is_some_and(|s| s == "wayland"))
            && !env.get("SDL_VIDEODRIVER").is_some_and(|s| s == "x11")
        {
            env.remove("DISPLAY");
            env.remove("XAUTHORITY");
        }
        if self.isolated {
            self.window = isolated_display(env, work)?;
        } else {
            desktop_sockets(env, ro)?;
        }
        for name in ["SHIRAZ_FRAME_STATS", "SHIRAZ_EMBED_FRAME"] {
            let Some(path) = env.get(name).filter(|s| !s.is_empty()).map(Path::new) else {
                continue;
            };
            if !path.is_absolute() {
                return Err(ArtError::Format(format!("{name} needs an absolute path")));
            }
            if name == "SHIRAZ_FRAME_STATS" && !path.try_exists()? {
                OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o600)
                    .open(path)?;
            }
            let meta = path.symlink_metadata()?;
            if !meta.is_file() || meta.nlink() != 1 {
                return Err(ArtError::Format(format!(
                    "{name} requires a regular output file"
                )));
            }
            rw.push(path.display().to_string());
        }
        // Render nodes provide unprivileged 3D without access to display
        // control, input devices, other users' terminals or raw video files.
        for path in ["/dev/null", "/dev/zero"] {
            rw.push(path.to_owned());
        }
        if let Ok(devices) = fs::read_dir("/dev/dri") {
            for device in devices.flatten() {
                if device.file_name().to_string_lossy().starts_with("renderD")
                    && device.file_type()?.is_char_device()
                {
                    rw.push(device.path().display().to_string());
                    if let Some(controller) =
                        platform_drm_controller(Path::new("/sys"), Path::new(&device.file_name()))
                    {
                        ro.push(controller.display().to_string());
                    }
                }
            }
        }
        if let Ok(devices) = fs::read_dir("/sys/devices") {
            for device in devices.flatten() {
                if device.file_name().to_string_lossy().starts_with("pci")
                    && device.file_type()?.is_dir()
                {
                    ro.push(device.path().display().to_string());
                }
            }
        }
        retain_runtime_env(env);
        if self.isolated {
            if !inherited.is_empty() {
                return Err(ArtError::Permission(
                    "Isolated apps cannot inherit service descriptors".into(),
                ));
            }
            if let Some(window) = &self.window {
                let fd = window.as_raw_fd();
                inherited.push(fd);
                env.insert("WAYLAND_SOCKET".into(), fd.to_string());
            }
        }
        env.insert("HOME".into(), work.join("home").display().to_string());
        env.insert("TMPDIR".into(), work.join("tmp").display().to_string());
        Ok(())
    }
}

// On platform GPUs the links in /sys/dev/char and /sys/class/drm point
// outside the PCI trees. Mesa needs the render node's parent uevent and
// subsystem to select its driver. Keep unrelated platform devices private.
fn platform_drm_controller(sys: &Path, name: &Path) -> Option<PathBuf> {
    let node = sys.join("class/drm").join(name).canonicalize().ok()?;
    let drm = node.parent()?;
    let controller = drm.parent()?;
    let platform = sys.join("devices/platform");
    if node.file_name()? != name
        || drm.file_name()? != "drm"
        || !controller.starts_with(&platform)
        || controller == platform
        || node.join("device").canonicalize().ok()? != controller
        || controller.join("subsystem").canonicalize().ok()? != sys.join("bus/platform")
    {
        return None;
    }
    Some(controller.to_owned())
}

// Give SDL one connected compositor client. The guest has neither a
// display socket path nor permission to create a new connection. Rendering
// and input use the ordinary Wayland path without forwarding frame buffers.
fn isolated_display(env: &mut Env, work: &Path) -> Result<Option<UnixStream>> {
    let driver = env
        .get("SHIRAZ_HOST_SDL_VIDEODRIVER")
        .map_or("", String::as_str);
    let stream = match driver {
        "dummy" | "offscreen" => None,
        "wayland" | "" => {
            let display = env
                .get("WAYLAND_DISPLAY")
                .map_or("wayland-0", String::as_str);
            let name = Path::new(display);
            let path = if name.is_absolute() {
                name.to_owned()
            } else {
                let base = env
                    .get("XDG_RUNTIME_DIR")
                    .map(Path::new)
                    .filter(|dir| dir.is_absolute() && name.file_name() == Some(name.as_os_str()))
                    .ok_or_else(|| {
                        ArtError::Format("Isolated windows require a Wayland display".into())
                    })?;
                base.join(name)
            };
            if !path
                .symlink_metadata()
                .is_ok_and(|m| m.file_type().is_socket())
            {
                return Err(ArtError::Format(
                    "No Wayland socket for the isolated window".into(),
                ));
            }
            let window = UnixStream::connect(&path)?;
            env.insert("SHIRAZ_HOST_SDL_VIDEODRIVER".into(), "wayland".into());
            Some(window)
        }
        _ => {
            return Err(ArtError::Format(
                "Isolated windows require Wayland. For headless tests use SDL_VIDEODRIVER=dummy."
                    .into(),
            ));
        }
    };
    env.retain(|name, _| {
        !matches!(
            name.as_str(),
            "DISPLAY"
                | "WAYLAND_DISPLAY"
                | "WAYLAND_SOCKET"
                | "XAUTHORITY"
                | "SHIRAZ_PICKER_FD"
                | "SHIRAZ_CAMERA_FD"
                | "SHIRAZ_MICROPHONE_FD"
                | "SHIRAZ_EMBED_FRAME"
                | "SHIRAZ_TEST_LOCATION"
                | "SHIRAZ_V4L2_CAMERA"
        ) && !name.starts_with("PIPEWIRE_")
            && !name.starts_with("PULSE_")
    });
    env.insert(
        "XDG_RUNTIME_DIR".into(),
        work.join("tmp").display().to_string(),
    );
    env.insert("SHIRAZ_DISABLE_HOST_LOCATION".into(), "1".into());
    env.insert("SHIRAZ_AUDIO_DEVICE".into(), "null".into());
    env.insert("SDL_AUDIODRIVER".into(), "dummy".into());
    Ok(stream)
}

fn desktop_sockets(env: &Env, paths: &mut Vec<String>) -> Result<()> {
    let mut socket = |path: PathBuf| -> io::Result<()> {
        if path.is_absolute()
            && path.try_exists()?
            && path.symlink_metadata()?.file_type().is_socket()
        {
            paths.push(path.display().to_string());
        }
        Ok(())
    };
    if let Some(path) = shiraz_platform::paths::pipewire_socket(env) {
        socket(path)?;
    }
    if let Some(dir) = env
        .get("XDG_RUNTIME_DIR")
        .map(Path::new)
        .filter(|d| d.is_absolute())
    {
        let display = env
            .get("WAYLAND_DISPLAY")
            .map(String::as_str)
            .unwrap_or("wayland-0");
        socket(dir.join(display))?;
        socket(dir.join("pulse/native"))?;
    }
    if let Some(display) = env.get("DISPLAY").and_then(|s| s.strip_prefix(':'))
        && let Some(number) = display
            .split('.')
            .next()
            .and_then(|v| v.parse::<u16>().ok())
    {
        socket(PathBuf::from(format!("/tmp/.X11-unix/X{number}")))?;
        if let Some(auth) = env
            .get("XAUTHORITY")
            .map(Path::new)
            .filter(|p| p.is_absolute() && p.is_file())
        {
            paths.push(auth.display().to_string());
        }
    }
    Ok(())
}

pub(crate) fn runtime_files(
    root: &Path,
    host: &Path,
    apk: &Path,
    resources: &Path,
) -> Result<Vec<String>> {
    let mut paths = vec![apk.display().to_string(), resources.display().to_string()];
    for dir in ["bin", "framework", "lib64"] {
        paths.push(host.join(dir).display().to_string());
    }
    for dir in [
        ".local/lib",
        ".local/share/alsa",
        ".local/share/bionic_translation",
        ".local/share/espeak-ng-data",
        ".local/share/glvnd",
        ".local/share/pipewire",
        ".local/share/shiraz",
        ".local/share/X11/xkb",
    ] {
        paths.push(root.join(dir).display().to_string());
    }
    for entry in fs::read_dir(root.join("build"))? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if ((name.starts_with("lib") && (name.ends_with(".so") || name.contains(".so.")))
            || name.ends_with(".jar"))
            && entry.path().is_file()
        {
            paths.push(entry.path().display().to_string());
        }
    }
    Ok(paths)
}

fn retain_runtime_env(env: &mut Env) {
    env.retain(|key, _| {
        let name = key.as_str();
        if matches!(
            name,
            "SHIRAZ_SANDBOX_ALLOW_FALLBACK"
                | "SHIRAZ_DATA_ROOT"
                | "SHIRAZ_PICK_FILE"
                | "SHIRAZ_HOME"
                | "SHIRAZ_DIGITALIS_LIBRARY"
                | "SHIRAZ_DIGITALIS_GUEST_SYSTEM"
                | "SHIRAZ_STANDALONE_EXE"
                | "SHIRAZ_PRESENT_SAMPLES"
        ) || name.ends_with("_KEY")
            || name.contains("TOKEN")
            || name.contains("PASSWORD")
            || name.contains("SECRET")
        {
            return false;
        }
        name.starts_with("SHIRAZ_")
            || matches!(
                name,
                "ANDROID_ROOT"
                    | "ANDROID_DATA"
                    | "BOOTCLASSPATH"
                    | "BIONIC_LD_LIBRARY_PATH"
                    | "BERBERIS_GUEST_LD_LIBRARY_PATH"
                    | "LD_LIBRARY_PATH"
                    | "LD_PRELOAD"
                    | "LANG"
                    | "LANGUAGE"
                    | "LC_ALL"
                    | "LC_CTYPE"
                    | "LC_MESSAGES"
                    | "LC_TIME"
                    | "TZ"
                    | "XDG_CACHE_HOME"
                    | "XDG_RUNTIME_DIR"
                    | "XDG_DATA_DIRS"
                    | "XDG_SESSION_TYPE"
                    | "WAYLAND_DISPLAY"
                    | "DISPLAY"
                    | "XAUTHORITY"
                    | "XKB_CONFIG_ROOT"
                    | "ALSA_CONFIG_DIR"
                    | "ALSA_CONFIG_PATH"
                    | "ALSA_PLUGIN_DIR"
                    | "PIPEWIRE_CONFIG_DIR"
                    | "PIPEWIRE_MODULE_DIR"
                    | "SPA_PLUGIN_DIR"
                    | "PIPEWIRE_REMOTE"
                    | "PIPEWIRE_RUNTIME_DIR"
                    | "FONTCONFIG_FILE"
                    | "FONTCONFIG_PATH"
                    | "SDL_AUDIODRIVER"
                    | "SDL_VIDEODRIVER"
                    | "SDL_RENDER_DRIVER"
                    | "SDL_VIDEO_X11_NET_WM_BYPASS_COMPOSITOR"
                    | "SDL_VIDEO_WAYLAND_PREFER_LIBDECOR"
                    | "EGL_PLATFORM"
                    | "EGL_LOG_LEVEL"
                    | "LIBGL_DEBUG"
                    | "__EGL_VENDOR_LIBRARY_DIRS"
                    | "__EGL_VENDOR_LIBRARY_FILENAMES"
                    | "LIBGL_ALWAYS_SOFTWARE"
                    | "MESA_LOADER_DRIVER_OVERRIDE"
                    | "MESA_SHADER_CACHE_DIR"
                    | "LIBGL_DRIVERS_PATH"
                    | "DRI_PRIME"
                    | "VK_ICD_FILENAMES"
                    | "VK_DRIVER_FILES"
                    | "GBM_BACKENDS_PATH"
                    | "bo_reuse"
            )
    });
}

/// The old launcher made the launch directory writable. Never follow an
/// alias left there into another app's cache or a host file on the next boot.
pub(crate) fn check_work(root: &Path, work: &Path, digest: &str) -> Result<()> {
    let expected = root.canonicalize()?.join("build/runs").join(digest);
    if !work.starts_with(&expected) {
        return Err(ArtError::Format(
            "Launch directory aliases another app".into(),
        ));
    }
    let reject = || ArtError::Format("Unsafe link or special file in launch directory".into());
    let mut check = root.canonicalize()?;
    for child in work
        .strip_prefix(&check)
        .map_err(|_| reject())?
        .components()
    {
        check.push(child);
        if check.is_symlink() {
            return Err(reject());
        }
    }
    for sub in [
        "cache",
        "tmp",
        "home",
        "android-data",
        "android-data/dalvik-cache",
        "app_lib",
        "isolated-data",
        "stdout.log",
        "stderr.log",
        ".app_lib.stamp",
    ] {
        let path = work.join(sub);
        match path.symlink_metadata() {
            Ok(m) if m.is_dir() || (m.is_file() && m.nlink() == 1) => (),
            Ok(_) => return Err(reject()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn only_the_matching_platform_drm_controller_is_exposed() {
        let sys = tempfile::tempdir().unwrap();
        let sys = sys.path().canonicalize().unwrap();
        let class = sys.join("class/drm");
        let bus = sys.join("bus/platform");
        let controller = sys.join("devices/platform/soc/display");
        let name = Path::new("renderD128");
        let node = controller.join("drm").join(name);
        for dir in [&class, &bus, &node] {
            fs::create_dir_all(dir).unwrap();
        }
        symlink(&node, class.join(name)).unwrap();
        symlink(&bus, controller.join("subsystem")).unwrap();
        // A missing or unrelated device link must not widen the mount.
        assert_eq!(platform_drm_controller(&sys, name), None);
        symlink("../..", node.join("device")).unwrap();
        assert_eq!(
            platform_drm_controller(&sys, name),
            Some(controller.clone())
        );
        symlink(&node, class.join("renderD129")).unwrap();
        assert_eq!(platform_drm_controller(&sys, Path::new("renderD129")), None);
        fs::remove_file(controller.join("subsystem")).unwrap();
        symlink(sys.join("class"), controller.join("subsystem")).unwrap();
        assert_eq!(platform_drm_controller(&sys, name), None);
    }

    #[test]
    fn a_replaced_live_frame_is_skipped_before_publication() {
        let home = tempfile::tempdir().unwrap();
        let target = home.path().join("live.ppm");
        let mut files = PrivateFiles::new(false).unwrap();
        let source = files.capture(&target);
        fs::write(&source, b"old").unwrap();
        let old = File::open(&source).unwrap();
        fs::remove_file(&source).unwrap();
        fs::write(&source, b"new").unwrap();
        files.outputs[0].publish_open(old).unwrap();
        assert!(!target.exists());
        files.outputs[0].publish().unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");
    }

    #[test]
    fn pipewire_remote_exposes_only_the_selected_media_socket() {
        let home = tempfile::tempdir().unwrap();
        let selected = home.path().join("pipewire-1");
        let _default =
            std::os::unix::net::UnixListener::bind(home.path().join("pipewire-0")).unwrap();
        let _chosen = std::os::unix::net::UnixListener::bind(&selected).unwrap();
        let _other = std::os::unix::net::UnixListener::bind(home.path().join("bus")).unwrap();
        let mut env = Env::from([("XDG_RUNTIME_DIR".into(), home.path().display().to_string())]);
        let plugin = home.path().join(".local/lib/alsa-lib");
        std::fs::create_dir_all(&plugin).unwrap();
        std::fs::write(plugin.join("libasound_module_pcm_pipewire.so"), []).unwrap();
        std::os::unix::fs::symlink(&selected, home.path().join("pipewire-link")).unwrap();
        std::fs::write(home.path().join("pipewire-file"), []).unwrap();
        for value in [
            "pipewire-1",
            selected.to_str().unwrap(),
            "bus",
            "../pipewire-1",
            "pipewire-link",
            "pipewire-file",
            "pipewire-missing",
        ] {
            env.insert("PIPEWIRE_REMOTE".into(), value.into());
            let mut paths = Vec::new();
            desktop_sockets(&env, &mut paths).unwrap();
            let audio = crate::art_command::detect_pipewire_alsa(&env, home.path());
            if value == "pipewire-1" || value == selected.to_str().unwrap() {
                assert_eq!(paths, [selected.display().to_string()]);
                assert_eq!(audio, Some("pipewire"));
            } else {
                assert!(paths.is_empty());
                assert_eq!(audio, None);
            }
        }
        env.remove("XDG_RUNTIME_DIR");
        env.insert(
            "PIPEWIRE_RUNTIME_DIR".into(),
            home.path().display().to_string(),
        );
        env.insert("PIPEWIRE_REMOTE".into(), "pipewire-1".into());
        let mut paths = Vec::new();
        desktop_sockets(&env, &mut paths).unwrap();
        assert_eq!(paths, [selected.display().to_string()]);
    }

    #[test]
    fn host_publishes_only_regular_private_outputs() {
        let home = tempfile::tempdir().unwrap();
        let other = home.path().join("unselected");
        fs::write(&other, "private").unwrap();
        let target = home.path().join("snapshot.ppm");
        let mut files = PrivateFiles::new(false).unwrap();
        let source = files.capture(&target);
        files
            .run(|| {
                fs::write(&source, "first")?;
                Ok(())
            })
            .unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"first");
        fs::remove_file(&source).unwrap();
        symlink(&other, &source).unwrap();
        assert!(files.run(|| Ok(())).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"first");
        fs::remove_file(&source).unwrap();
        fs::hard_link(&other, &source).unwrap();
        assert!(files.run(|| Ok(())).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"first");
        assert_eq!(fs::read(&other).unwrap(), b"private");
    }

    #[test]
    fn no_profile_aliases_or_linked_outputs() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let digest = "d".repeat(64);
        let work = root.join("build/runs").join(&digest);
        let other = root.join("data/apps/other.app");
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&other).unwrap();
        check_work(&root, &work, &digest).unwrap();
        symlink(&other, work.join("cache")).unwrap();
        assert!(check_work(&root, &work, &digest).is_err());
        fs::remove_file(work.join("cache")).unwrap();
        let log = root.join("host");
        fs::write(&log, "test").unwrap();
        fs::hard_link(&log, work.join("stdout.log")).unwrap();
        assert!(check_work(&root, &work, &digest).is_err());
        symlink(&other, root.join("data/apps/my.app")).unwrap();
        assert!(crate::art_command::app_data_path(&root, "my.app", &Env::new()).is_err());
    }

    #[test]
    fn private_process_env_has_no_host_credentials() {
        let mut env = Env::from([
            ("WAYLAND_DISPLAY".into(), "test".into()),
            ("SSH_AUTH_SOCK".into(), "example".into()),
            ("DBUS_SESSION_BUS_ADDRESS".into(), "example".into()),
            ("SHIRAZ_TEST_TOKEN".into(), "example".into()),
            ("SHIRAZ_PICK_FILE".into(), "example".into()),
            ("SHIRAZ_SANDBOX_ALLOW_FALLBACK".into(), "1".into()),
            ("SHIRAZ_PICKER_FD".into(), "42".into()),
        ]);
        retain_runtime_env(&mut env);
        assert_eq!(env.len(), 2);
        assert_eq!(env["SHIRAZ_PICKER_FD"], "42");
        assert_eq!(env["WAYLAND_DISPLAY"], "test");
    }
}
