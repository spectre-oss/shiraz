// SPDX-License-Identifier: GPL-3.0-only
//! Exercise the installed filter in a disposable process. The only reachable
//! test endpoint is a listener opened by the parent on the loopback interface.
#![cfg(all(
    target_os = "linux",
    any(target_arch = "aarch64", target_arch = "x86_64")
))]
#![forbid(unsafe_code)]

use shiraz_sandbox::linux_seccomp::{PrivateSockets, apply_private_seccomp};
use std::net::{Ipv4Addr, TcpListener, TcpStream, UdpSocket};
use std::os::unix::net::{UnixDatagram, UnixStream};
use std::os::unix::process::CommandExt;
use std::process::Command;

#[test]
fn isolated_socket_policy() {
    const CHILD: &str = "SHIRAZ_TEST_SOCKET_POLICY";
    if let Ok(mode) = std::env::var(CHILD) {
        let (mode, port) = mode.split_once('/').unwrap();
        let endpoint = (Ipv4Addr::LOCALHOST, port.parse::<u16>().unwrap());
        let online = mode == "ip";
        let policy = if online {
            PrivateSockets::IpOnly
        } else {
            PrivateSockets::PairsOnly
        };
        apply_private_seccomp(policy).unwrap();
        // A subprocess can run, but cannot leave the supervisor's group.
        let mut helper = Command::new(std::env::current_exe().unwrap());
        helper.arg("--list");
        assert!(helper.output().unwrap().status.success());
        assert_eq!(
            helper.process_group(0).spawn().unwrap_err().raw_os_error(),
            Some(libc::EPERM)
        );
        assert_eq!(TcpStream::connect(endpoint).is_ok(), online);
        assert_eq!(UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).is_ok(), online);
        // Keep internal channels, reject new local sockets and TCP listeners.
        UnixStream::pair().unwrap();
        UnixDatagram::pair().unwrap();
        assert_eq!(
            UnixDatagram::unbound().unwrap_err().raw_os_error(),
            Some(libc::ENETUNREACH)
        );
        assert_eq!(
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                .unwrap_err()
                .raw_os_error(),
            Some(libc::ENETUNREACH)
        );
        return;
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    for mode in ["offline", "ip"] {
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "isolated_socket_policy"])
            .env(CHILD, format!("{mode}/{port}"))
            .status()
            .unwrap();
        assert!(status.success(), "failed socket policy {mode}");
    }
}
