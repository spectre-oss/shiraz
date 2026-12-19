// SPDX-License-Identifier: GPL-3.0-only
//! Direct-network restriction (`--no-internet`), ported from `packaging/offline.h`.
//!
//! Closes all inherited `S_ISSOCK` file descriptors before installing the Linux
//! seccomp-BPF filter from `shiraz_sandbox::linux_seccomp`. Fails closed if
//! seccomp cannot be installed.

/// Parses a strictly decimal non-negative file descriptor name from `/proc/self/fd`.
#[cfg(any(target_os = "linux", test))]
fn parse_fd_name(name: &str) -> Option<i32> {
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    name.parse::<i32>().ok().filter(|&fd| fd >= 0)
}

/// Computes the fallback FD scan limit (exclusive) from `RLIMIT_NOFILE`, capped sensibly.
#[cfg(unix)]
fn fallback_fd_limit() -> i32 {
    const DEFAULT_LIMIT: i32 = 1024;
    const MAX_SCAN_LIMIT: u64 = 65_536;

    let mut rlim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `getrlimit` writes into the valid local `libc::rlimit` struct.
    let rc = unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut rlim) };
    if rc != 0 || rlim.rlim_cur == 0 {
        return DEFAULT_LIMIT;
    }
    let capped = rlim.rlim_cur.min(MAX_SCAN_LIMIT);
    i32::try_from(capped).unwrap_or(DEFAULT_LIMIT)
}

/// Returns `true` if `fd` refers to an open socket (`S_ISSOCK`).
#[cfg(unix)]
fn is_socket_fd(fd: libc::c_int) -> bool {
    let mut info: libc::stat =
        // SAFETY: `libc::stat` is plain old data; zero-initializing it is valid.
        unsafe { std::mem::zeroed() };
    // SAFETY: `fstat` writes into `info` when `fd` is valid and fails safely with EBADF otherwise.
    if unsafe { libc::fstat(fd, &mut info) } != 0 {
        return false;
    }
    (info.st_mode & libc::S_IFMT) == libc::S_IFSOCK
}

/// Closes a single socket descriptor and reports a descriptive error on failure.
#[cfg(unix)]
fn close_socket_fd(fd: libc::c_int) -> Result<(), String> {
    // SAFETY: Caller verified `fd` is an open inherited socket descriptor.
    // On Linux, `close` must not be retried on EINTR because descriptor state is indeterminate.
    if unsafe { libc::close(fd) } < 0 {
        let err = std::io::Error::last_os_error();
        return Err(format!(
            "--no-internet: close inherited socket fd {fd}: {err}"
        ));
    }
    Ok(())
}

/// Fallback scan over `3..limit`, skipping stdio (`0..=2`) and any optional `skip_fd`.
#[cfg(unix)]
fn close_inherited_sockets_fallback(skip_fd: Option<libc::c_int>) -> Result<usize, String> {
    let limit = fallback_fd_limit();
    let mut closed = 0usize;
    for fd in 3..limit {
        if skip_fd == Some(fd) {
            continue;
        }
        if is_socket_fd(fd) {
            close_socket_fd(fd)?;
            closed += 1;
        }
    }
    Ok(closed)
}

/// RAII wrapper around `*mut libc::DIR` so the descriptor is always released.
#[cfg(target_os = "linux")]
struct DirGuard(*mut libc::DIR);

#[cfg(target_os = "linux")]
impl Drop for DirGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was returned by `libc::opendir` and is closed exactly once.
            unsafe {
                libc::closedir(self.0);
            }
        }
    }
}

/// Scans `/proc/self/fd` (falling back to an `RLIMIT_NOFILE`-bounded scan skipping
/// stdio `0..=2`) and closes every inherited `S_ISSOCK` file descriptor.
///
/// Must run **before** installing seccomp-BPF so sockets passed by the parent
/// process cannot bypass socket-creation filtering.
pub fn close_inherited_sockets() -> Result<usize, String> {
    #[cfg(target_os = "linux")]
    {
        use std::ffi::CStr;

        // SAFETY: Static NUL-terminated procfs path.
        let raw_dir = unsafe { libc::opendir(c"/proc/self/fd".as_ptr()) };
        if raw_dir.is_null() {
            return close_inherited_sockets_fallback(None);
        }
        let dir = DirGuard(raw_dir);
        // SAFETY: `dir.0` is a valid non-null `DIR*` returned by `opendir`.
        let dir_fd = unsafe { libc::dirfd(dir.0) };
        let mut to_close = Vec::new();

        loop {
            // SAFETY: `dir.0` is valid and owned by `dir`; this runs before spawning threads.
            let entry = unsafe { libc::readdir(dir.0) };
            if entry.is_null() {
                break;
            }
            // SAFETY: `entry` is non-null and `d_name` is a NUL-terminated C string.
            let name_bytes = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) };
            let Ok(name) = name_bytes.to_str() else {
                continue;
            };
            let Some(fd) = parse_fd_name(name) else {
                continue;
            };
            if fd == dir_fd {
                continue;
            }
            if is_socket_fd(fd) {
                to_close.push(fd);
            }
        }

        // Release `/proc/self/fd` before closing discovered sockets.
        drop(dir);

        let mut closed = 0usize;
        for fd in to_close {
            close_socket_fd(fd)?;
            closed += 1;
        }
        Ok(closed)
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    {
        close_inherited_sockets_fallback(None)
    }

    #[cfg(not(unix))]
    {
        Ok(0)
    }
}

/// Closes all inherited sockets and installs the Linux seccomp-BPF `--no-internet` filter.
///
/// Fails closed if seccomp cannot be installed (including `ENOSYS`).
pub fn restrict_internet() -> Result<usize, String> {
    let closed = close_inherited_sockets()?;
    shiraz_sandbox::linux_seccomp::apply_linux_seccomp_no_network()
        .map_err(|err| format!("--no-internet: cannot install network restriction: {err}"))?;
    Ok(closed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_fd_name_accepts_only_non_negative_decimal() {
        assert_eq!(parse_fd_name("0"), Some(0));
        assert_eq!(parse_fd_name("3"), Some(3));
        assert_eq!(parse_fd_name("42"), Some(42));
        assert_eq!(parse_fd_name(""), None);
        assert_eq!(parse_fd_name("."), None);
        assert_eq!(parse_fd_name(".."), None);
        assert_eq!(parse_fd_name("-1"), None);
        assert_eq!(parse_fd_name("+3"), None);
        assert_eq!(parse_fd_name("12x"), None);
        assert_eq!(parse_fd_name("99999999999999"), None);
    }

    #[cfg(target_os = "linux")]
    fn clear_cloexec(fd: libc::c_int) {
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        assert!(flags >= 0, "F_GETFD failed for fd {fd}");
        let rc = unsafe { libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) };
        assert_eq!(rc, 0, "F_SETFD failed for fd {fd}");
    }

    #[cfg(target_os = "linux")]
    fn fd_is_open(fd: libc::c_int) -> bool {
        unsafe { libc::fcntl(fd, libc::F_GETFD) >= 0 }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn close_inherited_sockets_closes_unix_stream_and_preserves_regular_file() {
        use std::io::Write;
        use std::os::unix::io::AsRawFd;
        use std::os::unix::net::UnixStream;
        use std::process::Command;

        if let (Ok(sock_str), Ok(file_str)) = (
            std::env::var("SHIRAZ_TEST_SOCK_FD"),
            std::env::var("SHIRAZ_TEST_FILE_FD"),
        ) {
            let sock_fd: libc::c_int = sock_str.parse().expect("valid sock fd");
            let file_fd: libc::c_int = file_str.parse().expect("valid file fd");
            assert!(
                is_socket_fd(sock_fd),
                "inherited sock fd should be a socket"
            );
            assert!(
                !is_socket_fd(file_fd),
                "inherited file fd should not be a socket"
            );

            let closed = close_inherited_sockets().expect("close_inherited_sockets succeeds");
            assert!(
                closed >= 1,
                "expected at least 1 closed socket, got {closed}"
            );
            assert!(!fd_is_open(sock_fd), "inherited socket fd must be closed");
            assert!(fd_is_open(file_fd), "regular file fd must remain open");
            return;
        }

        let (sock_a, _sock_b) = UnixStream::pair().expect("create unix socket pair");
        let mut tmp = tempfile::NamedTempFile::new().expect("create temp file");
        tmp.write_all(b"keep-open").expect("write temp file");
        tmp.flush().expect("flush temp file");

        let sock_fd = sock_a.as_raw_fd();
        let file_fd = tmp.as_file().as_raw_fd();
        clear_cloexec(sock_fd);
        clear_cloexec(file_fd);

        let status = Command::new(std::env::current_exe().expect("current_exe"))
            .args([
                "--exact",
                "offline::tests::close_inherited_sockets_closes_unix_stream_and_preserves_regular_file",
                "--nocapture",
            ])
            .env("SHIRAZ_TEST_SOCK_FD", sock_fd.to_string())
            .env("SHIRAZ_TEST_FILE_FD", file_fd.to_string())
            .status()
            .expect("spawn child test");
        assert!(status.success(), "child test failed with status {status}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn restrict_internet_closes_socket_and_blocks_inet_while_allowing_unix() {
        use std::os::unix::io::AsRawFd;
        use std::os::unix::net::UnixStream;
        use std::process::Command;

        if let Ok(sock_str) = std::env::var("SHIRAZ_TEST_OFFLINE_SOCK_FD") {
            let sock_fd: libc::c_int = sock_str.parse().expect("valid sock fd");
            assert!(is_socket_fd(sock_fd));

            let closed = restrict_internet().expect("restrict_internet succeeds");
            assert!(closed >= 1);
            assert!(!fd_is_open(sock_fd), "inherited socket must be closed");

            // Non-AF_UNIX sockets must be rejected with ENETUNREACH.
            let inet_fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) };
            assert_eq!(inet_fd, -1, "AF_INET socket must be blocked by seccomp");
            assert_eq!(
                std::io::Error::last_os_error().raw_os_error(),
                Some(libc::ENETUNREACH)
            );

            // AF_UNIX sockets must remain permitted for local IPC (Wayland/PipeWire).
            let pair = UnixStream::pair();
            assert!(pair.is_ok(), "AF_UNIX socketpair must remain allowed");
            return;
        }

        let (sock_a, _sock_b) = UnixStream::pair().expect("create unix socket pair");
        let sock_fd = sock_a.as_raw_fd();
        clear_cloexec(sock_fd);

        let status = Command::new(std::env::current_exe().expect("current_exe"))
            .args([
                "--exact",
                "offline::tests::restrict_internet_closes_socket_and_blocks_inet_while_allowing_unix",
                "--nocapture",
            ])
            .env("SHIRAZ_TEST_OFFLINE_SOCK_FD", sock_fd.to_string())
            .status()
            .expect("spawn child test");
        assert!(status.success(), "child test failed with status {status}");
    }

    #[cfg(unix)]
    #[test]
    fn fallback_scan_skips_stdio_fds() {
        use std::process::Command;

        if std::env::var("SHIRAZ_TEST_FALLBACK_CHILD").is_ok() {
            let _ = close_inherited_sockets_fallback(None).expect("fallback scan");
            for fd in 0..=2 {
                let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
                assert!(flags >= 0, "stdio fd {fd} must not be closed");
            }
            return;
        }

        let status = Command::new(std::env::current_exe().expect("current_exe"))
            .args([
                "--exact",
                "offline::tests::fallback_scan_skips_stdio_fds",
                "--nocapture",
            ])
            .env("SHIRAZ_TEST_FALLBACK_CHILD", "1")
            .status()
            .expect("spawn child test");
        assert!(status.success(), "child test failed with status {status}");
    }
}
